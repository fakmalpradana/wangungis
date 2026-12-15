//! Reprojection of X, Y at import, and the CRS a LAS names (M3).

use std::fs;
use std::path::{Path, PathBuf};

use las::{Builder, Point, Reader, Version, Vlr, Writer};
use wangungis_geo::{Crs, Transformer};
use wangungis_pointcloud::{
    CloudFile, ImportError, Progress, cache_path, import_las, needs_reprojection, read_header,
};

fn temp_dir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "wangungis-reproject-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

/// How a test LAS names its CRS.
enum Tag<'a> {
    Nothing,
    Wkt(&'a str),
    /// GeoKey directory entries as (key id, value).
    Keys(&'a [(u16, u16)]),
    /// Both records.
    Both(&'a [(u16, u16)], &'a str),
}

fn write_las(path: &Path, points: &[[f64; 3]], scale: f64, offset: [f64; 2], tag: Tag) {
    let mut builder = Builder::from(Version::new(1, 4));
    for (t, off) in [
        (&mut builder.transforms.x, offset[0]),
        (&mut builder.transforms.y, offset[1]),
        (&mut builder.transforms.z, 0.0),
    ] {
        t.scale = scale;
        t.offset = off;
    }
    builder.transforms.z.scale = 0.001;
    let (keys, wkt) = match tag {
        Tag::Nothing => (None, None),
        Tag::Wkt(w) => (None, Some(w)),
        Tag::Keys(k) => (Some(k), None),
        Tag::Both(k, w) => (Some(k), Some(w)),
    };
    if let Some(keys) = keys {
        let mut data = Vec::new();
        for v in [1_u16, 1, 0, keys.len() as u16] {
            data.extend(v.to_le_bytes());
        }
        for &(id, value) in keys {
            for v in [id, 0, 1, value] {
                data.extend(v.to_le_bytes());
            }
        }
        builder.vlrs.push(Vlr {
            user_id: "LASF_Projection".into(),
            record_id: 34735,
            description: String::new(),
            data,
        });
    }
    let mut header = builder.into_header().unwrap();
    if let Some(wkt) = wkt {
        header.set_wkt_crs(wkt.as_bytes().to_vec()).unwrap();
    }
    let mut writer = Writer::from_path(path, header).unwrap();
    for p in points {
        writer
            .write_point(Point {
                x: p[0],
                y: p[1],
                z: p[2],
                ..Point::default()
            })
            .unwrap();
    }
    writer.close().unwrap();
}

/// A 40 x 40 grid, about 2.7 m apart, around Yogyakarta.
fn yogya_degrees() -> Vec<[f64; 3]> {
    let mut points = Vec::new();
    for i in 0..40 {
        for j in 0..40 {
            points.push([
                110.36 + f64::from(i) * 2.5e-4,
                -7.81 + f64::from(j) * 2.5e-4,
                f64::from(i + j),
            ]);
        }
    }
    points
}

/// The points of a LAS as it stores them, after the scale rounding.
fn read_back(path: &Path) -> Vec<[f64; 3]> {
    let data = Reader::from_path(path).unwrap().read_all().unwrap();
    data.x()
        .zip(data.y())
        .zip(data.z())
        .map(|((x, y), z)| [x, y, z])
        .collect()
}

/// Every point of a cache with the slack its quantisation allows (metres): in X, Y
/// together (plus 1 cm) and in Z (half a step of the chunk's own Z span).
fn cached(cache: &Path) -> (CloudFile, Vec<([f64; 3], f64, f64)>) {
    let mut file = CloudFile::open(cache).unwrap();
    let mut all = Vec::new();
    for i in 0..file.info.chunks.len() {
        let chunk = file.info.chunks[i];
        let half = |k: usize| chunk.size[k] / 65535.0 / 2.0;
        let slack = 0.01 + half(0).hypot(half(1));
        let slack_z = half(2) + 1e-9;
        for p in file.read(i, 0, chunk.count).unwrap() {
            all.push((chunk.world(&p), slack, slack_z));
        }
    }
    (file, all)
}

/// The worst XY distance between the cache and `want`. Every cached point takes the
/// nearest wanted point not taken yet, within its slack, in Z within Z's own.
fn worst_error(got: &[([f64; 3], f64, f64)], want: &[[f64; 3]]) -> f64 {
    assert_eq!(got.len(), want.len());
    let mut used = vec![false; want.len()];
    let mut worst = 0.0_f64;
    for (g, slack, slack_z) in got {
        let (i, d) = want
            .iter()
            .enumerate()
            .filter(|(i, _)| !used[*i])
            .map(|(i, w)| (i, (g[0] - w[0]).hypot(g[1] - w[1])))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        used[i] = true;
        let w = want[i];
        assert!(d <= *slack, "{g:?} is {d} m from {w:?}, slack {slack}");
        assert!(
            (g[2] - w[2]).abs() <= *slack_z,
            "z moved: {g:?} vs {w:?}, slack {slack_z}"
        );
        worst = worst.max(d);
    }
    assert!(used.iter().all(|&u| u), "every wanted point is taken once");
    worst
}

fn expected(from: &Crs, to: &Crs, points: &[[f64; 3]]) -> Vec<[f64; 3]> {
    let mut xy: Vec<[f64; 2]> = points.iter().map(|p| [p[0], p[1]]).collect();
    Transformer::new(from, to).transform(&mut xy).unwrap();
    xy.iter()
        .zip(points)
        .map(|(a, p)| [a[0], a[1], p[2]])
        .collect()
}

fn crs(code: u32) -> Crs {
    Crs::from_epsg(code).unwrap()
}

fn import(source: &Path, dir: &Path, target: Option<&Crs>) -> PathBuf {
    let cache = cache_path(source, dir, target.and_then(Crs::epsg)).unwrap();
    import_las(source, &cache, target, &Progress::default()).unwrap();
    cache
}

/// UTM 49S as WKT without an authority on the outer node.
const WKT_NO_CODE: &str = "PROJCS[\"WGS 84 / UTM zone 49S\",GEOGCS[\"WGS 84\",DATUM[\"WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563]],PRIMEM[\"Greenwich\",0],UNIT[\"degree\",0.0174532925199433]],PROJECTION[\"Transverse_Mercator\"],PARAMETER[\"latitude_of_origin\",0],PARAMETER[\"central_meridian\",111],PARAMETER[\"scale_factor\",0.9996],PARAMETER[\"false_easting\",500000],PARAMETER[\"false_northing\",10000000],UNIT[\"metre\",1]]";

const WKT_4326: &str = "GEOGCS[\"WGS 84\",DATUM[\"WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563,AUTHORITY[\"EPSG\",\"7030\"]],AUTHORITY[\"EPSG\",\"6326\"]],PRIMEM[\"Greenwich\",0],UNIT[\"degree\",0.0174532925199433],AUTHORITY[\"EPSG\",\"4326\"]]";

#[test]
fn a_geographic_las_is_reprojected_to_utm() {
    let dir = temp_dir("a");
    let source = dir.join("yogya.las");
    write_las(
        &source,
        &yogya_degrees(),
        1e-7,
        [110.0, -8.0],
        Tag::Wkt(WKT_4326),
    );
    let want = expected(&crs(4326), &crs(32749), &read_back(&source));
    let cache = import(&source, &dir, Some(&crs(32749)));
    let (file, got) = cached(&cache);
    assert_eq!(file.info.epsg, Some(32749));
    assert_eq!(file.info.source_epsg, Some(4326));
    let worst = worst_error(&got, &want);
    eprintln!(
        "(a) 4326 -> 32749: worst error {worst:.6} m over {} points",
        got.len()
    );
    // The cloud's bounds are in the target CRS too.
    assert!(
        (4.0e5..5.0e5).contains(&file.info.min[0]),
        "{:?}",
        file.info.min
    );
    assert!(
        (9.0e6..9.2e6).contains(&file.info.min[1]),
        "{:?}",
        file.info.min
    );
    for chunk in &file.info.chunks {
        assert!((4.0e5..5.0e5).contains(&chunk.min[0]));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_utm_las_crosses_to_the_next_zone() {
    let dir = temp_dir("b");
    let source = dir.join("zone.las");
    let utm49 = crs(32749);
    let mut xy: Vec<[f64; 2]> = yogya_degrees().iter().map(|p| [p[0], p[1]]).collect();
    Transformer::new(&crs(4326), &utm49)
        .transform(&mut xy)
        .unwrap();
    let points: Vec<[f64; 3]> = xy
        .iter()
        .enumerate()
        .map(|(i, p)| [p[0], p[1], i as f64])
        .collect();
    write_las(
        &source,
        &points,
        0.001,
        [400_000.0, 9_000_000.0],
        Tag::Keys(&[(1024, 1), (3072, 32749)]),
    );
    let want = expected(&utm49, &crs(32748), &read_back(&source));
    let cache = import(&source, &dir, Some(&crs(32748)));
    let (file, got) = cached(&cache);
    assert_eq!(file.info.epsg, Some(32748));
    assert_eq!(file.info.source_epsg, Some(32749));
    let worst = worst_error(&got, &want);
    eprintln!(
        "(b) 32749 -> 32748: worst error {worst:.6} m over {} points",
        got.len()
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn no_target_and_the_same_crs_leave_coordinates_alone() {
    let dir = temp_dir("c");
    let source = dir.join("same.las");
    let utm = crs(32749);
    let mut xy: Vec<[f64; 2]> = yogya_degrees().iter().map(|p| [p[0], p[1]]).collect();
    Transformer::new(&crs(4326), &utm)
        .transform(&mut xy)
        .unwrap();
    let points: Vec<[f64; 3]> = xy.iter().map(|p| [p[0], p[1], 5.0]).collect();
    write_las(
        &source,
        &points,
        0.001,
        [400_000.0, 9_000_000.0],
        Tag::Wkt("PROJCS[\"x\",AUTHORITY[\"EPSG\",\"32749\"]]"),
    );
    let want = read_back(&source);
    for target in [None, Some(utm)] {
        let cache = import(&source, &dir, target.as_ref());
        let (file, got) = cached(&cache);
        assert_eq!(
            (file.info.epsg, file.info.source_epsg),
            (Some(32749), Some(32749))
        );
        assert!(worst_error(&got, &want) <= 0.02);
    }
    // A LAS with no CRS is never moved, whatever the target.
    let bare = dir.join("bare.las");
    write_las(
        &bare,
        &points,
        0.001,
        [400_000.0, 9_000_000.0],
        Tag::Nothing,
    );
    let cache = import(&bare, &dir, Some(&crs(32748)));
    let (file, got) = cached(&cache);
    assert_eq!((file.info.epsg, file.info.source_epsg), (None, None));
    assert!(worst_error(&got, &read_back(&bare)) <= 0.02);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_top_level_authority_of_a_wkt_wins() {
    let dir = temp_dir("d");
    let source = dir.join("wkt.las");
    let point = [[110.36, -7.8, 1.0]];
    let epsg_of = |wkt: &str| {
        write_las(&source, &point, 1e-7, [110.0, -8.0], Tag::Wkt(wkt));
        read_header(&source).unwrap().crs.and_then(|c| c.epsg())
    };
    // WKT1 with authorities on the datum, the spheroid and the base CRS.
    let wkt1 = "PROJCS[\"WGS 84 / UTM zone 49S\",GEOGCS[\"WGS 84\",DATUM[\"WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563,AUTHORITY[\"EPSG\",\"7030\"]],AUTHORITY[\"EPSG\",\"6326\"]],PRIMEM[\"Greenwich\",0],UNIT[\"degree\",0.0174532925199433],AUTHORITY[\"EPSG\",\"4326\"]],PROJECTION[\"Transverse_Mercator\"],PARAMETER[\"latitude_of_origin\",0],PARAMETER[\"central_meridian\",111],PARAMETER[\"scale_factor\",0.9996],PARAMETER[\"false_easting\",500000],PARAMETER[\"false_northing\",10000000],UNIT[\"metre\",1,AUTHORITY[\"EPSG\",\"9001\"]],AUTHORITY[\"EPSG\",\"32749\"]]";
    assert_eq!(epsg_of(wkt1), Some(32749));
    // Here the inner code is last in the text, and the outer node's is the CRS's.
    let wkt2 = "PROJCRS[\"WGS 84 / UTM zone 48S\",BASEGEOGCRS[\"WGS 84\",DATUM[\"World Geodetic System 1984\",ELLIPSOID[\"WGS 84\",6378137,298.257223563]],ID[\"EPSG\",4326]],CONVERSION[\"UTM zone 48S\",METHOD[\"Transverse Mercator\"]],CS[Cartesian,2],ID[\"EPSG\",32748]]";
    assert_eq!(epsg_of(wkt2), Some(32748));
    assert_eq!(epsg_of(WKT_4326), Some(4326));
    // The outer code comes first, inner ones after it: a parser that keeps the last
    // authority would answer 4326.
    let outer_first = "PROJCRS[\"x\",ID[\"EPSG\",32748],BASEGEOGCRS[\"WGS 84\",DATUM[\"World Geodetic System 1984\",ELLIPSOID[\"WGS 84\",6378137,298.257223563]],ID[\"EPSG\",4326]],CONVERSION[\"UTM zone 48S\",METHOD[\"Transverse Mercator\"]],CS[Cartesian,2]]";
    assert_eq!(epsg_of(outer_first), Some(32748));
    let outer_first1 = wkt1
        .replace(",AUTHORITY[\"EPSG\",\"32749\"]]", "]")
        .replacen("GEOGCS[", "AUTHORITY[\"EPSG\",\"32748\"],GEOGCS[", 1);
    assert_eq!(epsg_of(&outer_first1), Some(32748));
    // No code on the outer node, though inner ones have: it is no EPSG CRS, and the
    // WKT itself is what builds it.
    let no_outer = wkt1.replace(",AUTHORITY[\"EPSG\",\"32749\"]]", "]");
    assert_eq!(epsg_of(&no_outer), None);
    write_las(&source, &point, 1e-7, [110.0, -8.0], Tag::Wkt(&no_outer));
    let header = read_header(&source).unwrap();
    let built = header
        .crs
        .unwrap_or_else(|| panic!("{:?}", header.crs_error));
    assert!(built.is_projected_metric());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_geographic_geokey_is_detected_when_no_projected_one_is() {
    let dir = temp_dir("e");
    let source = dir.join("keys.las");
    let point = [[110.36, -7.8, 1.0]];
    for keys in [
        &[(1024_u16, 2_u16), (2048, 4326)][..],
        // A projected key that is omitted (0) does not hide the geographic one.
        &[(1024, 2), (3072, 0), (2048, 4326)][..],
    ] {
        write_las(&source, &point, 1e-7, [110.0, -8.0], Tag::Keys(keys));
        let header = read_header(&source).unwrap();
        let crs = header.crs.expect("a CRS");
        assert_eq!(crs.epsg(), Some(4326));
        assert!(crs.is_geographic());
        assert_eq!(header.crs_error, None);
    }
    // The projected one wins over the geographic one.
    write_las(
        &source,
        &point,
        1e-7,
        [110.0, -8.0],
        Tag::Keys(&[(2048, 4326), (3072, 32749)]),
    );
    assert_eq!(
        read_header(&source).unwrap().crs.unwrap().epsg(),
        Some(32749)
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_user_defined_projected_geokey_is_never_guessed_from_the_geographic_one() {
    let dir = temp_dir("e2");
    let source = dir.join("user.las");
    let point = [[110.36, -7.8, 1.0]];
    let keys = &[(1024_u16, 1_u16), (3072, 32767), (2048, 4326)][..];
    write_las(&source, &point, 1e-7, [110.0, -8.0], Tag::Keys(keys));
    let header = read_header(&source).unwrap();
    assert!(header.crs.is_none(), "{header:?}");
    assert!(
        header
            .crs_error
            .as_deref()
            .unwrap()
            .contains("user-defined")
    );
    // Nor when the model says projected and the projected key is missing.
    write_las(
        &source,
        &point,
        1e-7,
        [110.0, -8.0],
        Tag::Keys(&[(1024, 1), (2048, 4326)]),
    );
    let header = read_header(&source).unwrap();
    assert!(
        header.crs.is_none() && header.crs_error.is_some(),
        "{header:?}"
    );
    // A WKT that builds still wins over the same keys.
    write_las(
        &source,
        &point,
        1e-7,
        [110.0, -8.0],
        Tag::Both(keys, "PROJCS[\"x\",AUTHORITY[\"EPSG\",\"32749\"]]"),
    );
    let header = read_header(&source).unwrap();
    assert_eq!(header.crs.unwrap().epsg(), Some(32749));
    assert_eq!(header.crs_error, None);
    // A WKT that does not build leaves the keys' error.
    write_las(
        &source,
        &point,
        1e-7,
        [110.0, -8.0],
        Tag::Both(keys, "nonsense"),
    );
    let header = read_header(&source).unwrap();
    assert!(
        header.crs.is_none() && header.crs_error.is_some(),
        "{header:?}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_target_without_an_epsg_code_is_refused() {
    let dir = temp_dir("t");
    let source = dir.join("a.las");
    write_las(
        &source,
        &yogya_degrees(),
        1e-7,
        [110.0, -8.0],
        Tag::Wkt(WKT_4326),
    );
    let no_code = Crs::from_wkt(WKT_NO_CODE).unwrap();
    assert_eq!(no_code.epsg(), None);
    let out = dir.join("a.wpc");
    let err = import_las(&source, &out, Some(&no_code), &Progress::default()).unwrap_err();
    assert!(matches!(err, ImportError::Reproject(_)), "{err:?}");
    assert!(!out.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_cache_name_depends_on_the_target() {
    let dir = temp_dir("f");
    let source = dir.join("a.las");
    write_las(
        &source,
        &[[110.36, -7.8, 1.0]],
        1e-7,
        [110.0, -8.0],
        Tag::Nothing,
    );
    let none = cache_path(&source, &dir, None).unwrap();
    let a = cache_path(&source, &dir, Some(32749)).unwrap();
    let b = cache_path(&source, &dir, Some(32748)).unwrap();
    assert!(none != a && a != b && none != b);
    assert_eq!(a, cache_path(&source, &dir, Some(32749)).unwrap());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_failed_transform_leaves_nothing_behind() {
    let dir = temp_dir("g");
    let cache = dir.join("cache");
    // Latitude 95 does not exist.
    let source = dir.join("bad.las");
    let mut points = yogya_degrees();
    points.push([110.36, 95.0, 1.0]);
    write_las(&source, &points, 1e-7, [110.0, -8.0], Tag::Wkt(WKT_4326));
    let target = crs(32749);
    let out = cache.join("bad.wpc");
    let err = import_las(&source, &out, Some(&target), &Progress::default()).unwrap_err();
    assert!(matches!(err, ImportError::Reproject(_)), "{err:?}");
    assert!(!out.exists());
    let leftovers = fs::read_dir(&cache).map(|d| d.count()).unwrap_or(0);
    assert_eq!(leftovers, 0, "no temp file");
    // Valid header bounds, one impossible point: the grid passes, and the point batch
    // fails. The writer computes the bounds itself, so patch Max Y (byte 195 of the
    // header) back to a real latitude.
    let sneaky = dir.join("sneaky.las");
    write_las(&sneaky, &points, 1e-7, [110.0, -8.0], Tag::Wkt(WKT_4326));
    let mut bytes = fs::read(&sneaky).unwrap();
    bytes[195..203].copy_from_slice(&(-7.80_f64).to_le_bytes());
    fs::write(&sneaky, bytes).unwrap();
    let header = read_header(&sneaky).unwrap();
    assert!(header.max[1] < 0.0, "{header:?}");
    let out = cache.join("sneaky.wpc");
    let err = import_las(&sneaky, &out, Some(&target), &Progress::default()).unwrap_err();
    assert!(matches!(err, ImportError::Reproject(_)), "{err:?}");
    assert!(!out.exists());
    assert_eq!(fs::read_dir(&cache).map(|d| d.count()).unwrap_or(0), 0);
    // A CRS that cannot be built is no reason to guess: with a target it is an error,
    // without one the LAS imports as it stands.
    let odd = dir.join("odd.las");
    write_las(
        &odd,
        &yogya_degrees(),
        1e-7,
        [110.0, -8.0],
        Tag::Wkt("PROJCS[\"uji\",AUTHORITY[\"EPSG\",\"65000\"]]"),
    );
    let header = read_header(&odd).unwrap();
    assert!(
        header.crs.is_none() && header.crs_error.is_some(),
        "{header:?}"
    );
    let out = cache.join("odd.wpc");
    let err = import_las(&odd, &out, Some(&target), &Progress::default()).unwrap_err();
    assert!(matches!(err, ImportError::Reproject(_)), "{err:?}");
    assert_eq!(fs::read_dir(&cache).map(|d| d.count()).unwrap_or(0), 0);
    import_las(&odd, &out, None, &Progress::default()).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_header_agrees_with_the_import() {
    let dir = temp_dir("h");
    let source = dir.join("h.las");
    write_las(
        &source,
        &yogya_degrees(),
        1e-7,
        [110.0, -8.0],
        Tag::Wkt(WKT_4326),
    );
    let header = read_header(&source).unwrap();
    assert_eq!(header.points, 1600);
    assert_eq!(header.crs.as_ref().and_then(Crs::epsg), Some(4326));
    let cache = import(&source, &dir, None);
    let file = CloudFile::open(&cache).unwrap();
    assert_eq!(file.info.points, header.points);
    for k in 0..3 {
        assert!((file.info.min[k] - header.min[k]).abs() < 1e-3, "{k}");
        assert!((file.info.max[k] - header.max[k]).abs() < 1e-3, "{k}");
    }
    assert!(needs_reprojection(&crs(4326), &crs(32749)));
    assert!(!needs_reprojection(&crs(32749), &crs(32749)));
    // A missing or damaged file is an error, not a panic.
    assert!(read_header(&dir.join("nope.las")).is_err());
    fs::write(dir.join("junk.las"), b"not a las").unwrap();
    assert!(read_header(&dir.join("junk.las")).is_err());
    fs::remove_dir_all(dir).unwrap();
}
