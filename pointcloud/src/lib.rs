//! LAS and LAZ point clouds cached as shuffled spatial chunks. No GPU code here.

mod laz;
mod set;

pub use set::{
    Area, AreaPoints, CLASS_COLORS, ChangedChunk, Cloud, CloudSet, ColorMode, DrawChunk,
    MAX_CHUNK_POINTS, MAX_DRAW_BUDGET, MAX_POINT_SIZE, MIN_DRAW_BUDGET, MIN_POINT_SIZE, SavedCloud,
    SavedClouds, Slice, View, box_in_view, class_color, saved_clouds_path,
};

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use bytemuck::{Pod, Zeroable};
use las::{PointData, PointDataBuilder, Reader};
use serde::{Deserialize, Serialize};
use wangungis_geo::{Crs, Transformer};

// The last digit is the cache format version. 2: `CloudInfo.source_epsg`, and
// coordinates in the target CRS of the import. 3: the LAS class in `pos[3]`.
const MAGIC: &[u8; 8] = b"WPCLOUD3";
const HEADER_SIZE: u64 = 16;
const POINT_SIZE: u64 = std::mem::size_of::<CloudPoint>() as u64;
const BATCH: u64 = 65_536;
/// A batch is also at most this many bytes: the header names the record length, and
/// the reader allocates a whole batch before it reads.
const BATCH_BYTES: u64 = 16 * 1024 * 1024;
const TARGET_CHUNK: u64 = 100_000;
// Vec growth can double capacity, so flush data at half the allocation ceiling.
const BUFFER_FLUSH: usize = 32 * 1024 * 1024;

/// One point as it sits on disk and in a vertex buffer.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
pub struct CloudPoint {
    /// x, y, z from the chunk's `min` across its `size`, 0..=65535. The fourth is the
    /// LAS classification (0..=255): vertex formats have no three-part u16.
    pub pos: [u16; 4],
    pub color: [u8; 4],
}

/// One cell of the grid. World coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ChunkInfo {
    /// True bounds of the points in it.
    pub min: [f64; 3],
    pub size: [f64; 3],
    pub count: u64,
    /// Where its points start in the file, in bytes.
    pub offset: u64,
}

impl ChunkInfo {
    /// A point's world position.
    pub fn world(&self, p: &CloudPoint) -> [f64; 3] {
        std::array::from_fn(|k| self.min[k] + self.size[k] * f64::from(p.pos[k]) / 65535.0)
    }
}

/// What a cache holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudInfo {
    /// The CRS of the stored coordinates: the import's target when the points were
    /// reprojected, else the LAS's own. `None`: the LAS named no CRS, or none with an
    /// EPSG code, and nothing was reprojected.
    pub epsg: Option<u32>,
    /// The LAS's own CRS, before any reprojection. `None` as for `epsg`.
    pub source_epsg: Option<u32>,
    pub points: u64,
    pub min: [f64; 3],
    pub max: [f64; 3],
    pub chunks: Vec<ChunkInfo>,
    /// Points per LAS class present.
    #[serde(default)]
    pub classes: BTreeMap<u8, u64>,
}

#[derive(Debug)]
pub enum ImportError {
    /// Not a LAS or LAZ file this reader understands, or a damaged one.
    Las(String),
    NoPoints,
    /// Fewer points than the header promises.
    Truncated {
        expected: u64,
        got: u64,
    },
    /// Coordinates that are not finite numbers.
    BadCoordinates,
    Cancelled,
    Io(std::io::Error),
    /// The cache file is not one this code wrote, or is damaged.
    BadCache(String),
    /// The reader panicked on this file.
    Panicked,
    /// The points could not be moved to the target CRS, or the LAS's CRS is no
    /// usable one. Carries the reason.
    Reproject(String),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use wangungis_i18n::{t, tf};
        f.write_str(&match self {
            Self::Las(e) => tf("error.las_unreadable", &[e]),
            Self::NoPoints => t("error.las_empty").into(),
            Self::Truncated { expected, got } => tf("error.las_truncated", &[got, expected]),
            Self::BadCoordinates => t("error.las_bad_coords").into(),
            Self::Cancelled => t("error.import_cancelled").into(),
            Self::Io(e) => tf("error.cloud_io", &[e]),
            Self::BadCache(_) => t("error.cloud_cache").into(),
            Self::Panicked => t("error.las_panicked").into(),
            Self::Reproject(e) => tf("error.las_reproject", &[e]),
        })
    }
}

impl std::error::Error for ImportError {}
impl From<std::io::Error> for ImportError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

/// Which pass an import is in.
pub const PHASE_SCAN: u8 = 0;
pub const PHASE_WRITE: u8 = 1;
pub const PHASE_SHUFFLE: u8 = 2;

/// Shared with the thread running an import.
#[derive(Debug, Default)]
pub struct Progress {
    pub phase: AtomicU8,
    /// Of `total`, in points for all phases.
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
}

/// Where the cache of `source` belongs in `cache_dir`. The EPSG of the import's
/// target is part of the name: one LAS in two project CRSs has two caches.
pub fn cache_path(
    source: &Path,
    cache_dir: &Path,
    target_epsg: Option<u32>,
) -> std::io::Result<PathBuf> {
    let canonical = source.canonicalize()?;
    let metadata = canonical.metadata()?;
    let mut hasher = DefaultHasher::new();
    canonical.hash(&mut hasher);
    target_epsg.hash(&mut hasher);
    metadata.len().hash(&mut hasher);
    metadata.modified()?.hash(&mut hasher);
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("cloud");
    Ok(cache_dir.join(format!("{stem}-{:016x}.wpc", hasher.finish())))
}

/// How long an import's temp file may sit untouched before it counts as left
/// behind by a killed process.
pub const STALE_TEMP: Duration = Duration::from_secs(24 * 3600);

/// Deletes the least recently used caches in `cache_dir` until the rest fit in
/// `max_bytes`, and temp files of imports dead for over [`STALE_TEMP`].
/// Never touches `keep`, other files, or subfolders. Returns the bytes freed.
pub fn prune_cache(cache_dir: &Path, max_bytes: u64, keep: &[PathBuf]) -> std::io::Result<u64> {
    let entries = match fs::read_dir(cache_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let now = SystemTime::now();
    let mut freed = 0;
    let mut total = 0;
    let mut deletable = Vec::new();
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = cache_dir.join(&name);
        if !meta.is_file() {
            continue;
        }
        if name.ends_with(".wpc") {
            total += meta.len();
            if !keep.contains(&path) {
                deletable.push((modified, meta.len(), path));
            }
        } else if name.ends_with(".tmp")
            && name.contains(".wpc.")
            && now
                .duration_since(modified)
                .is_ok_and(|age| age > STALE_TEMP)
            && fs::remove_file(&path).is_ok()
        {
            freed += meta.len();
        }
    }
    deletable.sort();
    for (_, len, path) in deletable {
        if total <= max_bytes {
            break;
        }
        // Skipped when it cannot go, e.g. open in another instance on Windows.
        if fs::remove_file(path).is_ok() {
            total -= len;
            freed += len;
        }
    }
    Ok(freed)
}

#[derive(Clone, Copy)]
struct CellStats {
    count: u64,
    min: [f64; 3],
    max: [f64; 3],
}
struct Scan {
    expected: u64,
    points: u64,
    side: u32,
    header_min: [f64; 2],
    header_max: [f64; 2],
    min: [f64; 3],
    max: [f64; 3],
    color_max: u16,
    has_color: bool,
    epsg: Option<u32>,
    source_epsg: Option<u32>,
    /// Moves X, Y from the LAS's CRS to the target's, in both passes.
    tr: Option<Transformer>,
    cells: BTreeMap<u32, CellStats>,
    classes: BTreeMap<u8, u64>,
}

fn set_progress(p: &Progress, phase: u8, total: u64) {
    p.phase.store(phase, Ordering::Relaxed);
    p.total.store(total, Ordering::Relaxed);
    p.done.store(0, Ordering::Relaxed);
}
fn cancelled(p: &Progress) -> Result<(), ImportError> {
    if p.cancel.load(Ordering::Relaxed) {
        Err(ImportError::Cancelled)
    } else {
        Ok(())
    }
}
fn las_error(e: las::Error) -> ImportError {
    ImportError::Las(e.to_string())
}

/// The one way in to a LAS or LAZ: every pass goes through the LAZ check.
fn open_source(source: &Path) -> Result<Reader, ImportError> {
    laz::check(source)?;
    Reader::from_path(source).map_err(las_error)
}

/// Points to read at a time.
fn batch_len(reader: &Reader) -> u64 {
    let record = u64::from(reader.header().point_format().len()).max(1);
    (BATCH_BYTES / record).clamp(1, BATCH)
}

fn cell_index(x: f64, y: f64, scan: &Scan) -> u32 {
    fn axis(v: f64, min: f64, max: f64, side: u32) -> u32 {
        if max <= min {
            return 0;
        }
        (((v - min) / (max - min) * f64::from(side)).floor())
            .max(0.0)
            .min(f64::from(side - 1)) as u32
    }
    axis(x, scan.header_min[0], scan.header_max[0], scan.side)
        + axis(y, scan.header_min[1], scan.header_max[1], scan.side) * scan.side
}

/// What a LAS says about itself, without reading its points.
#[derive(Debug, Clone)]
pub struct LasHeader {
    /// The LAS's CRS. `None`: it names none, or one that could not be built
    /// (`crs_error` then says why).
    pub crs: Option<Crs>,
    pub crs_error: Option<String>,
    /// From the LAS header, in its own CRS.
    pub min: [f64; 3],
    pub max: [f64; 3],
    pub points: u64,
}

/// Whether points in `las` must be moved to reach `target`: unless both are the same
/// EPSG code. A CRS without a code is always moved.
pub fn needs_reprojection(las: &Crs, target: &Crs) -> bool {
    !matches!((las.epsg(), target.epsg()), (Some(a), Some(b)) if a == b)
}

/// The CRS of a LAS: the WKT record when there is one (mandatory from LAS 1.4 on), else
/// the GeoKeys. The first that builds wins; if none does, the first reason.
/// GeoKeys: a projected code; a user-defined one (32767) is an error, never a guess
/// from the geographic key. The geographic code counts only when the model type is not
/// projected and no projected key is given.
// ponytail: WKT is trusted over the GeoKeys when both exist; ceiling = a file whose two
// records disagree.
fn read_crs(reader: &Reader) -> (Option<Crs>, Option<String>) {
    use wangungis_geo::CrsError::Unparseable;
    let header = reader.header();
    let mut candidates = Vec::new();
    if let Some(bytes) = header.get_wkt_crs_bytes() {
        candidates.push(match std::str::from_utf8(bytes) {
            // WKT is NUL-terminated in some writers.
            Ok(text) => Crs::from_wkt(text.trim_end_matches('\0')),
            Err(_) => Err(Unparseable("WKT is not UTF-8".to_string())),
        });
    }
    match header.get_geotiff_crs() {
        Err(e) => candidates.push(Err(Unparseable(format!("unreadable GeoKeys: {e}")))),
        Ok(None) => {}
        Ok(Some(keys)) => {
            let code = |v: u16, what: &str| match v {
                32767 => Err(Unparseable(format!(
                    "user-defined {what} CRS in the GeoKeys"
                ))),
                v => Crs::from_epsg(u32::from(v)),
            };
            let projected = keys.get_projected_crs_geo_key_value().filter(|&v| v != 0);
            let geodetic = keys.get_geodetic_crs_geo_key_value().filter(|&v| v != 0);
            if let Some(v) = projected {
                candidates.push(code(v, "projected"));
            } else if keys.get_gt_model_type_geo_key_value() == Some(1) {
                candidates.push(Err(Unparseable(
                    "projected model without a ProjectedCRSGeoKey".to_string(),
                )));
            } else if let Some(v) = geodetic {
                candidates.push(code(v, "geographic"));
            }
        }
    }
    let mut error = None;
    for candidate in candidates {
        match candidate {
            Ok(crs) => return (Some(crs), None),
            Err(e) => {
                error.get_or_insert(e.to_string());
            }
        }
    }
    (None, error)
}

fn header_of(reader: &Reader) -> Result<LasHeader, ImportError> {
    if reader.header().number_of_points() == 0 {
        return Err(ImportError::NoPoints);
    }
    let bounds = reader.header().bounds();
    let min = [bounds.min.x, bounds.min.y, bounds.min.z];
    let max = [bounds.max.x, bounds.max.y, bounds.max.z];
    if min.iter().chain(&max).any(|v| !v.is_finite()) {
        return Err(ImportError::BadCoordinates);
    }
    let (crs, crs_error) = read_crs(reader);
    Ok(LasHeader {
        crs,
        crs_error,
        min,
        max,
        points: reader.header().number_of_points(),
    })
}

/// The CRS and bounds the LAS header gives, and its point count. Reads no points.
pub fn read_header(source: &Path) -> Result<LasHeader, ImportError> {
    std::panic::catch_unwind(|| {
        let reader = open_source(source)?;
        header_of(&reader)
    })
    .unwrap_or(Err(ImportError::Panicked))
}

/// X, Y of the header box moved to the target CRS, as the box of a 9 x 9 sample of it.
// ponytail: a sample, not the exact image of the box. Points outside it land in the
// edge cells, which costs only an uneven grid.
fn target_grid(
    tr: &Transformer,
    min: [f64; 2],
    max: [f64; 2],
) -> Result<([f64; 2], [f64; 2]), ImportError> {
    const N: usize = 9;
    let mut grid = Vec::with_capacity(N * N);
    for i in 0..N {
        for j in 0..N {
            let (u, v) = (i as f64 / (N - 1) as f64, j as f64 / (N - 1) as f64);
            // Not `min + (max - min) * u`: the difference can overflow.
            grid.push([
                min[0] * (1.0 - u) + max[0] * u,
                min[1] * (1.0 - v) + max[1] * v,
            ]);
        }
    }
    tr.transform(&mut grid)
        .map_err(|e| ImportError::Reproject(e.to_string()))?;
    if grid.iter().flatten().any(|v| !v.is_finite()) {
        return Err(ImportError::Reproject(
            "the header box does not transform to finite coordinates".to_string(),
        ));
    }
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for p in &grid {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    Ok((lo, hi))
}

/// One batch's X, Y, in the target CRS when `tr` is given.
fn batch_xy(
    data: &PointData,
    tr: Option<&Transformer>,
    xy: &mut Vec<[f64; 2]>,
) -> Result<(), ImportError> {
    xy.clear();
    xy.extend(data.x().zip(data.y()).map(|(x, y)| [x, y]));
    if let Some(tr) = tr {
        if xy.iter().flatten().any(|v| !v.is_finite()) {
            return Err(ImportError::BadCoordinates);
        }
        tr.transform(xy)
            .map_err(|e| ImportError::Reproject(e.to_string()))?;
    }
    Ok(())
}

fn scan_source(source: &Path, target: Option<&Crs>, p: &Progress) -> Result<Scan, ImportError> {
    cancelled(p)?;
    // The cache name is keyed by the target's EPSG, so a target must have one.
    if target.is_some_and(|t| t.epsg().is_none()) {
        return Err(ImportError::Reproject(
            "the target CRS has no EPSG code".to_string(),
        ));
    }
    let mut reader = open_source(source)?;
    let expected = reader.header().number_of_points();
    set_progress(p, PHASE_SCAN, expected);
    let las = header_of(&reader)?;
    let (tr, epsg) = match (target, &las.crs) {
        (Some(_), _) if las.crs_error.is_some() => {
            let why = las.crs_error.unwrap_or_default();
            return Err(ImportError::Reproject(why));
        }
        (Some(to), Some(from)) if needs_reprojection(from, to) => {
            (Some(Transformer::new(from, to)), to.epsg())
        }
        _ => (None, las.crs.as_ref().and_then(Crs::epsg)),
    };
    let mut header_min = [las.min[0], las.min[1]];
    let mut header_max = [las.max[0], las.max[1]];
    if let Some(tr) = &tr {
        (header_min, header_max) = target_grid(tr, header_min, header_max)?;
    }
    let side = ((expected.div_ceil(TARGET_CHUNK) as f64).sqrt().ceil() as u32).clamp(1, 4096);
    let mut scan = Scan {
        expected,
        points: 0,
        side,
        header_min,
        header_max,
        min: [f64::INFINITY; 3],
        max: [f64::NEG_INFINITY; 3],
        color_max: 0,
        has_color: reader.header().point_format().has_color,
        epsg,
        source_epsg: las.crs.as_ref().and_then(Crs::epsg),
        tr,
        cells: BTreeMap::new(),
        classes: BTreeMap::new(),
    };
    let mut data = PointDataBuilder::new().for_header(reader.header()).build();
    let batch = batch_len(&reader);
    let mut xy = Vec::new();
    loop {
        cancelled(p)?;
        let count = match reader.fill_points(batch, &mut data) {
            Ok(n) => n,
            Err(_) if scan.points < expected => {
                return Err(ImportError::Truncated {
                    expected,
                    got: scan.points,
                });
            }
            Err(e) => return Err(las_error(e)),
        };
        if count == 0 {
            break;
        }
        batch_xy(&data, scan.tr.as_ref(), &mut xy)?;
        let colors: Vec<_> = data.rgb().map(|it| it.collect()).unwrap_or_default();
        for class in data.classification() {
            *scan.classes.entry(class).or_insert(0) += 1;
        }
        for (i, (&[x, y], z)) in xy.iter().zip(data.z()).enumerate() {
            if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                return Err(ImportError::BadCoordinates);
            }
            let xyz = [x, y, z];
            for (k, &value) in xyz.iter().enumerate() {
                scan.min[k] = scan.min[k].min(value);
                scan.max[k] = scan.max[k].max(value);
            }
            let index = cell_index(x, y, &scan);
            let cell = scan.cells.entry(index).or_insert(CellStats {
                count: 0,
                min: [f64::INFINITY; 3],
                max: [f64::NEG_INFINITY; 3],
            });
            cell.count += 1;
            for (k, &value) in xyz.iter().enumerate() {
                cell.min[k] = cell.min[k].min(value);
                cell.max[k] = cell.max[k].max(value);
            }
            if let Some(&(r, g, b)) = colors.get(i) {
                scan.color_max = scan.color_max.max(r).max(g).max(b);
            }
        }
        scan.points += count;
        p.done.store(scan.points, Ordering::Relaxed);
    }
    if scan.points == 0 {
        return Err(ImportError::NoPoints);
    }
    if scan.points < expected {
        return Err(ImportError::Truncated {
            expected,
            got: scan.points,
        });
    }
    Ok(scan)
}

fn quantize(v: f64, min: f64, size: f64) -> u16 {
    if size == 0.0 {
        0
    } else {
        ((v - min) / size * 65535.0).round().clamp(0.0, 65535.0) as u16
    }
}
fn elevation_color(z: f64, min: f64, max: f64) -> [u8; 4] {
    let t = if max == min {
        0.5
    } else {
        ((z - min) / (max - min)).clamp(0.0, 1.0)
    };
    let (r, g, b) = if t <= 0.5 {
        (0.0, t * 2.0, 1.0 - t * 2.0)
    } else {
        ((t - 0.5) * 2.0, (1.0 - t) * 2.0, 0.0)
    };
    [
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
        255,
    ]
}

fn flush(
    file: &mut File,
    buffers: &mut [Vec<CloudPoint>],
    cursors: &mut [u64],
) -> Result<(), ImportError> {
    for (buffer, cursor) in buffers.iter_mut().zip(cursors) {
        if buffer.is_empty() {
            continue;
        }
        file.seek(SeekFrom::Start(*cursor))?;
        file.write_all(bytemuck::cast_slice(buffer))?;
        *cursor += buffer.len() as u64 * POINT_SIZE;
        *buffer = Vec::new();
    }
    Ok(())
}

fn write_points(
    source: &Path,
    file: &mut File,
    scan: &Scan,
    chunks: &[ChunkInfo],
    p: &Progress,
) -> Result<(), ImportError> {
    set_progress(p, PHASE_WRITE, scan.points);
    let mut reader = open_source(source)?;
    let mut data = PointDataBuilder::new().for_header(reader.header()).build();
    let batch = batch_len(&reader);
    let lookup: HashMap<u32, usize> = scan
        .cells
        .keys()
        .enumerate()
        .map(|(i, &key)| (key, i))
        .collect();
    let mut buffers = vec![Vec::new(); chunks.len()];
    let mut cursors: Vec<_> = chunks.iter().map(|chunk| chunk.offset).collect();
    let mut buffered = 0;
    let mut done = 0;
    let mut xy = Vec::new();
    loop {
        cancelled(p)?;
        let count = reader.fill_points(batch, &mut data).map_err(las_error)?;
        if count == 0 {
            break;
        }
        batch_xy(&data, scan.tr.as_ref(), &mut xy)?;
        let colors: Vec<_> = data.rgb().map(|it| it.collect()).unwrap_or_default();
        let classes: Vec<u8> = data.classification().collect();
        for (i, (&[x, y], z)) in xy.iter().zip(data.z()).enumerate() {
            let ci = lookup[&cell_index(x, y, scan)];
            let chunk = chunks[ci];
            let color = if scan.has_color && scan.color_max > 0 {
                let (r, g, b) = colors[i];
                let cvt = |v: u16| {
                    if scan.color_max > 255 {
                        (v >> 8) as u8
                    } else {
                        v as u8
                    }
                };
                [cvt(r), cvt(g), cvt(b), 255]
            } else {
                elevation_color(z, scan.min[2], scan.max[2])
            };
            buffers[ci].push(CloudPoint {
                pos: [
                    quantize(x, chunk.min[0], chunk.size[0]),
                    quantize(y, chunk.min[1], chunk.size[1]),
                    quantize(z, chunk.min[2], chunk.size[2]),
                    u16::from(classes[i]),
                ],
                color,
            });
            buffered += std::mem::size_of::<CloudPoint>();
            if buffered >= BUFFER_FLUSH {
                flush(file, &mut buffers, &mut cursors)?;
                buffered = 0;
            }
        }
        done += count;
        p.done.store(done, Ordering::Relaxed);
    }
    flush(file, &mut buffers, &mut cursors)?;
    if done < scan.expected {
        return Err(ImportError::Truncated {
            expected: scan.expected,
            got: done,
        });
    }
    Ok(())
}

struct SplitMix64(u64);
impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }
}
fn shuffle(
    file: &mut File,
    chunks: &[ChunkInfo],
    points: u64,
    p: &Progress,
) -> Result<(), ImportError> {
    set_progress(p, PHASE_SHUFFLE, points);
    let mut done = 0;
    for (index, chunk) in chunks.iter().enumerate() {
        cancelled(p)?;
        let count = usize::try_from(chunk.count).map_err(|_| bad_cache("Chunk terlalu besar."))?;
        let mut values = vec![CloudPoint::zeroed(); count];
        file.seek(SeekFrom::Start(chunk.offset))?;
        file.read_exact(bytemuck::cast_slice_mut(&mut values))?;
        let mut rng = SplitMix64(index as u64);
        for i in (1..values.len()).rev() {
            if i % BATCH as usize == 0 {
                cancelled(p)?;
            }
            let j = (rng.next() % (i as u64 + 1)) as usize;
            values.swap(i, j);
        }
        file.seek(SeekFrom::Start(chunk.offset))?;
        file.write_all(bytemuck::cast_slice(&values))?;
        done += chunk.count;
        p.done.store(done, Ordering::Relaxed);
    }
    Ok(())
}

fn import_inner(
    source: &Path,
    cache: &Path,
    temp: &Path,
    target: Option<&Crs>,
    p: &Progress,
    temp_created: &AtomicBool,
) -> Result<(), ImportError> {
    if let Some(parent) = cache.parent().filter(|path| !path.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let scan = scan_source(source, target, p)?;
    cancelled(p)?;
    let mut offset = HEADER_SIZE;
    let mut chunks = Vec::with_capacity(scan.cells.len());
    for cell in scan.cells.values() {
        chunks.push(ChunkInfo {
            min: cell.min,
            size: std::array::from_fn(|k| cell.max[k] - cell.min[k]),
            count: cell.count,
            offset,
        });
        offset = offset
            .checked_add(
                cell.count
                    .checked_mul(POINT_SIZE)
                    .ok_or_else(|| bad_cache("Ukuran titik meluap."))?,
            )
            .ok_or_else(|| bad_cache("Ukuran cache meluap."))?;
    }
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(temp)?;
    temp_created.store(true, Ordering::Relaxed);
    file.write_all(MAGIC)?;
    file.write_all(&0_u64.to_le_bytes())?;
    file.set_len(offset)?;
    write_points(source, &mut file, &scan, &chunks, p)?;
    shuffle(&mut file, &chunks, scan.points, p)?;
    let info = CloudInfo {
        epsg: scan.epsg,
        source_epsg: scan.source_epsg,
        points: scan.points,
        min: scan.min,
        max: scan.max,
        chunks,
        classes: scan.classes,
    };
    let table = serde_json::to_vec(&info).map_err(|e| bad_cache(e.to_string()))?;
    file.seek(SeekFrom::Start(offset))?;
    file.write_all(&table)?;
    file.seek(SeekFrom::Start(8))?;
    file.write_all(&offset.to_le_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(temp, cache)?;
    Ok(())
}

/// Builds the cache at `cache` from the LAS or LAZ at `source`. With a `target`, X and Y of a
/// LAS whose CRS differs (see [`needs_reprojection`]) are moved to it, in the grid,
/// the bounds and the stored positions alike; Z is not touched (v0.2 rule). A LAS
/// without a CRS is never moved. The cache name should carry the target's EPSG
/// ([`cache_path`]).
pub fn import_las(
    source: &Path,
    cache: &Path,
    target: Option<&Crs>,
    progress: &Progress,
) -> Result<(), ImportError> {
    let name = cache
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or("cache.wpc");
    let temp = cache.with_file_name(format!("{name}.{}.tmp", std::process::id()));
    let temp_created = AtomicBool::new(false);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        import_inner(source, cache, &temp, target, progress, &temp_created)
    }));
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => {
            if temp_created.load(Ordering::Relaxed) {
                let _ = fs::remove_file(&temp);
            }
            Err(e)
        }
        Err(_) => {
            if temp_created.load(Ordering::Relaxed) {
                let _ = fs::remove_file(&temp);
            }
            Err(ImportError::Panicked)
        }
    }
}

/// An open cache.
#[derive(Debug)]
pub struct CloudFile {
    pub info: CloudInfo,
    /// The cache it was opened from, for a second reader of the same points.
    path: PathBuf,
    file: File,
}
fn bad_cache(message: impl Into<String>) -> ImportError {
    ImportError::BadCache(message.into())
}

impl CloudFile {
    /// Checks the file before trusting any of it.
    pub fn open(cache: &Path) -> Result<Self, ImportError> {
        let mut file = File::open(cache)?;
        let length = file.metadata()?.len();
        if length < HEADER_SIZE {
            return Err(bad_cache("Header cache tidak lengkap."));
        }
        let mut header = [0_u8; 16];
        file.read_exact(&mut header)?;
        if &header[..8] != MAGIC {
            return Err(bad_cache("Magic cache salah."));
        }
        let table_offset = u64::from_le_bytes(
            header[8..]
                .try_into()
                .map_err(|_| bad_cache("Header cache salah."))?,
        );
        if !(HEADER_SIZE..=length).contains(&table_offset) {
            return Err(bad_cache("Offset tabel di luar berkas."));
        }
        let table_len = usize::try_from(length - table_offset)
            .map_err(|_| bad_cache("Tabel terlalu besar."))?;
        let max_table = (table_offset - HEADER_SIZE)
            .checked_mul(32)
            .and_then(|size| size.checked_add(4096))
            .ok_or_else(|| bad_cache("Tabel terlalu besar."))?;
        if table_len as u64 > max_table {
            return Err(bad_cache("Tabel terlalu besar."));
        }
        let mut table = Vec::new();
        table
            .try_reserve_exact(table_len)
            .map_err(|_| bad_cache("Tabel terlalu besar."))?;
        table.resize(table_len, 0);
        file.seek(SeekFrom::Start(table_offset))?;
        file.read_exact(&mut table)?;
        let info: CloudInfo =
            serde_json::from_slice(&table).map_err(|e| bad_cache(e.to_string()))?;
        if info.min.iter().chain(&info.max).any(|v| !v.is_finite()) {
            return Err(bad_cache("Batas cloud tidak finite."));
        }
        if info.points == 0 || info.chunks.is_empty() || (0..3).any(|k| info.min[k] > info.max[k]) {
            return Err(bad_cache("Batas atau jumlah cloud tidak valid."));
        }
        let expected = HEADER_SIZE
            .checked_add(
                info.points
                    .checked_mul(POINT_SIZE)
                    .ok_or_else(|| bad_cache("Jumlah titik meluap."))?,
            )
            .ok_or_else(|| bad_cache("Ukuran titik meluap."))?;
        if expected != table_offset {
            return Err(bad_cache("Offset tabel tidak cocok dengan jumlah titik."));
        }
        let mut ranges = Vec::new();
        ranges
            .try_reserve_exact(info.chunks.len())
            .map_err(|_| bad_cache("Jumlah chunk terlalu besar."))?;
        let mut sum = 0_u64;
        for chunk in &info.chunks {
            if chunk.count == 0 {
                return Err(bad_cache("Chunk kosong tidak valid."));
            }
            if chunk.min.iter().any(|v| !v.is_finite())
                || chunk.size.iter().any(|v| !v.is_finite() || *v < 0.0)
            {
                return Err(bad_cache("Batas chunk tidak valid."));
            }
            let end = chunk
                .offset
                .checked_add(
                    chunk
                        .count
                        .checked_mul(POINT_SIZE)
                        .ok_or_else(|| bad_cache("Ukuran chunk meluap."))?,
                )
                .ok_or_else(|| bad_cache("Offset chunk meluap."))?;
            if chunk.offset < HEADER_SIZE || end > table_offset {
                return Err(bad_cache("Chunk di luar area titik."));
            }
            ranges.push((chunk.offset, end));
            sum = sum
                .checked_add(chunk.count)
                .ok_or_else(|| bad_cache("Jumlah titik meluap."))?;
        }
        ranges.sort_unstable();
        if ranges.windows(2).any(|pair| pair[0].1 > pair[1].0) {
            return Err(bad_cache("Chunk saling tumpang tindih."));
        }
        if sum != info.points {
            return Err(bad_cache("Jumlah titik chunk tidak cocok."));
        }
        Ok(Self {
            info,
            path: cache.to_owned(),
            file,
        })
    }

    /// Points `start..start + count` of a chunk, cut off at its end.
    pub fn read(
        &mut self,
        chunk: usize,
        start: u64,
        count: u64,
    ) -> Result<Vec<CloudPoint>, ImportError> {
        let info = self
            .info
            .chunks
            .get(chunk)
            .ok_or_else(|| bad_cache("Indeks chunk tidak dikenal."))?;
        if start >= info.count || count == 0 {
            return Ok(Vec::new());
        }
        let count = count.min(info.count - start);
        let count =
            usize::try_from(count).map_err(|_| bad_cache("Permintaan baca terlalu besar."))?;
        let mut points = Vec::new();
        points
            .try_reserve_exact(count)
            .map_err(|_| bad_cache("Permintaan baca terlalu besar."))?;
        points.resize(count, CloudPoint::zeroed());
        let offset = info
            .offset
            .checked_add(
                start
                    .checked_mul(POINT_SIZE)
                    .ok_or_else(|| bad_cache("Offset baca meluap."))?,
            )
            .ok_or_else(|| bad_cache("Offset baca meluap."))?;
        self.file.seek(SeekFrom::Start(offset))?;
        self.file
            .read_exact(bytemuck::cast_slice_mut(&mut points))?;
        Ok(points)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_record_shortens_the_batch() {
        for (extra, want) in [(0, BATCH), (60_000, BATCH_BYTES / 60_020)] {
            let mut builder = las::Builder::from((1, 2));
            builder.point_format.extra_bytes = extra;
            let mut bytes = std::io::Cursor::new(Vec::new());
            builder.into_header().unwrap().write_to(&mut bytes).unwrap();
            bytes.set_position(0);
            let reader = Reader::new(bytes).unwrap();
            assert_eq!(batch_len(&reader), want);
        }
    }
}
