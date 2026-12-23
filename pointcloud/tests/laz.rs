//! LAZ goes the same way as LAS: same cache, and damaged files are refused (#64).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use las::point::{Classification, Format};
use las::{Builder, Color, Point, Version, Writer};
use proptest::prelude::*;
use wangungis_geo::Crs;
use wangungis_pointcloud::{CloudFile, ImportError, Progress, cache_path, import_las, read_header};

/// Two legacy formats and two 1.4 ones, with and without colour.
const FORMATS: [(u8, u8); 4] = [(2, 1), (2, 3), (4, 6), (4, 7)];

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        // A counter, not the clock: tests run side by side and share names.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "wangungis-laz-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn entries(&self) -> usize {
        fs::read_dir(&self.0).unwrap().count()
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// `count` points in UTM; the extension picks LAS or LAZ.
fn write(path: &Path, minor: u8, format: u8, count: u32) {
    let mut builder = Builder::from(Version::new(1, minor));
    builder.point_format = Format::new(format).unwrap();
    for t in [
        &mut builder.transforms.x,
        &mut builder.transforms.y,
        &mut builder.transforms.z,
    ] {
        t.scale = 0.001;
    }
    builder.transforms.x.offset = 430_000.0;
    builder.transforms.y.offset = 9_140_000.0;
    let mut writer = Writer::from_path(path, builder.into_header().unwrap()).unwrap();
    let (gps, color) = {
        let f = writer.header().point_format();
        (f.has_gps_time, f.has_color)
    };
    for i in 0..count {
        let mut point = Point {
            x: 430_000.0 + f64::from(i % 997) * 0.731,
            y: 9_140_000.0 + f64::from(i / 997) * 0.419,
            z: f64::from(i % 113) * 0.1,
            intensity: (i % 4000) as u16,
            classification: Classification::new([1, 2, 5, 6][i as usize % 4]).unwrap(),
            ..Point::default()
        };
        if gps {
            point.gps_time = Some(f64::from(i));
        }
        if color {
            point.color = Some(Color::new((i % 65_536) as u16, 514, 60_000));
        }
        writer.write_point(point).unwrap();
    }
    writer.close().unwrap();
}

/// The cache of `source`, as bytes: the import is deterministic, so two sources with
/// the same points give the same file.
fn cache_of(dir: &Dir, source: &Path, target: Option<&Crs>) -> (PathBuf, Vec<u8>) {
    let epsg = target.and_then(Crs::epsg);
    let cache = cache_path(source, &dir.join("cache"), epsg).unwrap();
    import_las(source, &cache, target, &Progress::default()).unwrap();
    let bytes = fs::read(&cache).unwrap();
    (cache, bytes)
}

fn is_compressed(path: &Path) -> bool {
    let reader = las::Reader::from_path(path).unwrap();
    reader.header().point_format().is_compressed
}

#[test]
fn a_laz_gives_the_same_cache_as_the_las() {
    // Three chunks of 50 000.
    const N: u32 = 120_011;
    for (minor, format) in FORMATS {
        let dir = Dir::new(&format!("same-{format}"));
        let (las, laz) = (dir.join("a.las"), dir.join("a.LAZ"));
        write(&las, minor, format, N);
        write(&laz, minor, format, N);
        assert!(!is_compressed(&las) && is_compressed(&laz));
        assert!(fs::metadata(&laz).unwrap().len() < fs::metadata(&las).unwrap().len() / 2);
        assert_eq!(read_header(&laz).unwrap().points, u64::from(N));
        let (cache, want) = cache_of(&dir, &las, None);
        let (other, got) = cache_of(&dir, &laz, None);
        assert_ne!(cache, other, "each source has its own cache");
        assert!(want == got, "format {format}: the caches differ");
        let info = CloudFile::open(&other).unwrap().info;
        assert_eq!(info.points, u64::from(N));
        assert_eq!(info.classes.len(), 4);
        assert_eq!(info.classes[&6], u64::from(N / 4));
    }
}

#[test]
fn a_laz_is_reprojected_like_the_las() {
    let dir = Dir::new("reproject");
    let (las, laz) = (dir.join("a.las"), dir.join("a.laz"));
    for path in [&las, &laz] {
        write(path, 4, 7, 2000);
        // GeoKeys: projected model, EPSG:32749.
        let mut data = Vec::new();
        for v in [1_u16, 1, 0, 2, 1024, 0, 1, 1, 3072, 0, 1, 32749] {
            data.extend(v.to_le_bytes());
        }
        let mut reader = las::Reader::from_path(path).unwrap();
        let mut builder = Builder::from(reader.header().clone());
        builder.vlrs.retain(|v| !las::laz::is_laszip_vlr(v));
        builder.vlrs.push(las::Vlr {
            user_id: "LASF_Projection".into(),
            record_id: 34735,
            description: String::new(),
            data,
        });
        let points: Vec<Point> = reader
            .read_all()
            .unwrap()
            .points()
            .map(|p| p.unwrap())
            .collect();
        let mut writer = Writer::from_path(path, builder.into_header().unwrap()).unwrap();
        for point in points {
            writer.write_point(point).unwrap();
        }
        writer.close().unwrap();
    }
    assert!(is_compressed(&laz));
    let target = Crs::from_epsg(32748).unwrap();
    let want = cache_of(&dir, &las, Some(&target)).1;
    let (cache, got) = cache_of(&dir, &laz, Some(&target));
    assert!(want == got);
    let info = CloudFile::open(&cache).unwrap().info;
    assert_eq!((info.source_epsg, info.epsg), (Some(32749), Some(32748)));
    assert!(info.min[0] > 1_000_000.0 - 500_000.0, "{:?}", info.min);
}

#[test]
fn cancel_leaves_no_cache() {
    let dir = Dir::new("cancel");
    let laz = dir.join("a.laz");
    write(&laz, 4, 7, 1000);
    let progress = Progress::default();
    progress.cancel.store(true, Ordering::Relaxed);
    assert!(matches!(
        import_las(&laz, &dir.join("a.wpc"), None, &progress),
        Err(ImportError::Cancelled)
    ));
    assert_eq!(dir.entries(), 1);
}

/// The same while points are being read: the loop between batches looks at the flag.
#[test]
fn cancel_while_reading_leaves_no_cache() {
    let dir = Dir::new("cancel-reading");
    let laz = dir.join("a.laz");
    write(&laz, 4, 7, 600_000);
    let progress = Progress::default();
    let result = std::thread::scope(|scope| {
        let import = scope.spawn(|| import_las(&laz, &dir.join("a.wpc"), None, &progress));
        while progress.done.load(Ordering::Relaxed) == 0 && !import.is_finished() {
            std::hint::spin_loop();
        }
        progress.cancel.store(true, Ordering::Relaxed);
        import.join().unwrap()
    });
    assert!(progress.done.load(Ordering::Relaxed) > 0);
    assert!(matches!(result, Err(ImportError::Cancelled)), "{result:?}");
    assert_eq!(dir.entries(), 1);
}

/// Chunks of their own sizes, as COPC writes them.
fn write_variable(path: &Path, las: &Path, chunks: &[usize]) {
    let mut reader = las::Reader::from_path(las).unwrap();
    let data = reader.read_all().unwrap();
    let mut builder = Builder::from(reader.header().clone());
    builder.point_format.is_compressed = true;
    let format = builder.point_format;
    let items =
        laz::LazItemRecordBuilder::default_for_point_format_id(format.to_u8().unwrap(), 0).unwrap();
    let vlr = laz::LazVlrBuilder::new(items)
        .with_variable_chunk_size()
        .build();
    let mut record = Vec::new();
    vlr.write_to(&mut record).unwrap();
    builder.vlrs.push(las::Vlr {
        user_id: laz::LazVlr::USER_ID.into(),
        record_id: laz::LazVlr::RECORD_ID,
        description: String::new(),
        data: record,
    });
    let mut header = builder.into_header().unwrap();
    header.clear();
    for point in data.points() {
        header.add_point(&point.unwrap());
    }
    let mut file = fs::File::create(path).unwrap();
    header.write_to(&mut file).unwrap();
    let mut out = laz::LasZipCompressor::new(file, vlr).unwrap();
    let len = usize::from(format.len());
    let mut raw = data.raw_bytes();
    for &n in chunks {
        let (chunk, rest) = raw.split_at(n * len);
        out.compress_many(chunk).unwrap();
        out.finish_current_chunk().unwrap();
        raw = rest;
    }
    assert!(raw.is_empty());
    out.done().unwrap();
}

#[test]
fn variable_chunks_read_like_the_las() {
    for (minor, format) in [(2, 3), (4, 7)] {
        let dir = Dir::new(&format!("variable-{format}"));
        let (las, laz) = (dir.join("a.las"), dir.join("a.laz"));
        write(&las, minor, format, 3000);
        write_variable(&laz, &las, &[7, 2000, 993]);
        assert!(is_compressed(&laz));
        assert!(cache_of(&dir, &las, None).1 == cache_of(&dir, &laz, None).1);
    }
}

/// Writes `bytes` as a LAZ and imports it. An error must leave nothing behind.
fn import_bytes(dir: &Dir, bytes: &[u8]) -> Result<u64, ImportError> {
    let laz = dir.join("bad.laz");
    fs::write(&laz, bytes).unwrap();
    let cache = dir.join("bad.wpc");
    let _ = fs::remove_file(&cache);
    let result = import_las(&laz, &cache, None, &Progress::default());
    let _ = read_header(&laz);
    match result {
        Ok(()) => Ok(CloudFile::open(&cache).unwrap().info.points),
        Err(e) => {
            assert_eq!(dir.entries(), 1, "half-written files after {e:?}");
            Err(e)
        }
    }
}

fn laz_bytes(minor: u8, format: u8, count: u32) -> Vec<u8> {
    let dir = Dir::new("source");
    let laz = dir.join("a.laz");
    write(&laz, minor, format, count);
    fs::read(laz).unwrap()
}

/// Where the points start and where the chunk table is.
fn layout(bytes: &[u8]) -> (usize, usize) {
    let start = u32::from_le_bytes(bytes[96..100].try_into().unwrap()) as usize;
    let table = i64::from_le_bytes(bytes[start..start + 8].try_into().unwrap());
    (start, table as usize)
}

fn patched(bytes: &[u8], at: usize, with: &[u8]) -> Vec<u8> {
    let mut out = bytes.to_vec();
    out[at..at + with.len()].copy_from_slice(with);
    out
}

#[test]
fn a_truncated_laz_is_an_error() {
    for (minor, format) in FORMATS {
        let bytes = laz_bytes(minor, format, 60_000);
        let (start, table) = layout(&bytes);
        let dir = Dir::new(&format!("cut-{format}"));
        assert_eq!(import_bytes(&dir, &bytes).unwrap(), 60_000);
        for cut in [
            0,
            100,
            start,
            start + 4,
            start + 8,
            start + 40,
            (start + table) / 2,
            table - 1,
            table,
            table + 4,
            table + 8,
        ] {
            let result = import_bytes(&dir, &bytes[..cut]);
            assert!(result.is_err(), "format {format} cut at {cut}: {result:?}");
            if cut >= start {
                // Not a bare read error: the message says the file is at fault.
                assert!(!matches!(result, Err(ImportError::Io(_))), "{result:?}");
            }
        }
        // The last byte of the table may be spare: then every point is still there.
        if let Ok(points) = import_bytes(&dir, &bytes[..bytes.len() - 1]) {
            assert_eq!(points, 60_000);
        }
    }
}

/// A writer that cannot seek back leaves -1 and puts the table's place at the end.
#[test]
fn a_streamed_laz_is_read() {
    for (minor, format) in FORMATS {
        let bytes = laz_bytes(minor, format, 1000);
        let (start, table) = layout(&bytes);
        let dir = Dir::new(&format!("streamed-{format}"));
        let mut streamed = patched(&bytes, start, &(-1_i64).to_le_bytes());
        streamed.extend_from_slice(&(table as i64).to_le_bytes());
        assert_eq!(import_bytes(&dir, &streamed).unwrap(), 1000);
    }
}

#[test]
fn a_header_claiming_more_points_is_an_error() {
    for (minor, format) in FORMATS {
        let bytes = laz_bytes(minor, format, 1000);
        let dir = Dir::new(&format!("claim-{format}"));
        // The legacy count is a u32 at 107; LAS 1.4 has a u64 at 247, read when the
        // legacy one is zero.
        let claim = |n: u64| {
            if minor == 4 {
                patched(&patched(&bytes, 107, &[0; 4]), 247, &n.to_le_bytes())
            } else {
                patched(&bytes, 107, &(n as u32).to_le_bytes())
            }
        };
        for n in [50_001, 4_000_000_000] {
            let result = import_bytes(&dir, &claim(n));
            assert!(
                matches!(result, Err(ImportError::Truncated { expected, .. }) if expected == n),
                "format {format}, {n}: {result:?}"
            );
        }
        // Layered chunks name their points, so even one too many is seen. Sequential
        // ones do not: within the last chunk the reader decodes on.
        if minor == 4 {
            assert!(import_bytes(&dir, &claim(1001)).is_err());
            // `las` multiplies this by the record length: a panic in debug, a wrap
            // in release. An error either way.
            assert!(import_bytes(&dir, &claim(u64::MAX / 2)).is_err());
        }
    }
}

#[test]
fn a_wrong_chunk_table_is_an_error() {
    for (minor, format) in FORMATS {
        let bytes = laz_bytes(minor, format, 120_000);
        let (start, table) = layout(&bytes);
        let dir = Dir::new(&format!("table-{format}"));
        let bad = [
            // Far more chunks than the file could hold: the reader would reserve them.
            patched(&bytes, table + 4, &u32::MAX.to_le_bytes()),
            patched(&bytes, table + 4, &1_u32.to_le_bytes()),
            patched(&bytes, table + 4, &0_u32.to_le_bytes()),
            patched(&bytes, table + 8, &[0xff; 6]),
            patched(&bytes, start, &(-1_i64).to_le_bytes()),
            patched(&bytes, start, &i64::MAX.to_le_bytes()),
            patched(&bytes, start, &(start as i64 + 9).to_le_bytes()),
        ];
        for (i, file) in bad.iter().enumerate() {
            let result = import_bytes(&dir, file);
            assert!(result.is_err(), "format {format}, case {i}: {result:?}");
        }
    }
}

#[test]
fn huge_layer_and_item_sizes_are_refused() {
    let bytes = laz_bytes(4, 7, 1000);
    let (start, _) = layout(&bytes);
    let dir = Dir::new("layers");
    // Offset, first point (36 bytes), its count, then ten layer sizes.
    for layer in 0..10 {
        let at = start + 8 + 36 + 4 + 4 * layer;
        let result = import_bytes(&dir, &patched(&bytes, at, &u32::MAX.to_le_bytes()));
        assert!(
            matches!(&result, Err(ImportError::Las(e)) if e.contains("layer")),
            "layer {layer}: {result:?}"
        );
    }
    // The laszip record ends with (type, size, version) of each item.
    let user = bytes
        .windows(14)
        .position(|w| w == b"laszip encoded")
        .unwrap();
    let record = user - 2 + 54;
    let item_size = record + 34 + 2;
    assert_eq!(bytes[item_size..item_size + 2], 30_u16.to_le_bytes());
    let result = import_bytes(&dir, &patched(&bytes, item_size, &u16::MAX.to_le_bytes()));
    assert!(result.is_err(), "{result:?}");
    // No items at all.
    let result = import_bytes(&dir, &patched(&bytes, record + 32, &[0, 0]));
    assert!(result.is_err(), "{result:?}");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    /// Damaged bytes anywhere give an answer: no panic out, no half-written cache.
    #[test]
    fn damaged_bytes_never_escape(
        which in 0..FORMATS.len(),
        hits in prop::collection::vec((0.0..1.0_f64, any::<u8>()), 1..24),
        header_too in any::<bool>(),
    ) {
        let (minor, format) = FORMATS[which];
        let mut bytes = laz_bytes(minor, format, 500);
        let from = if header_too { 100 } else { layout(&bytes).0 };
        for (at, value) in hits {
            let i = from + ((bytes.len() - from) as f64 * at) as usize;
            bytes[i] = value;
        }
        let dir = Dir::new("fuzz");
        let _ = import_bytes(&dir, &bytes);
    }
}
