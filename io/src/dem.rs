//! GeoTIFF DEM to terrain mesh (ADR-012).
//!
//! Two steps, as for footprints. [`read_geotiff`] gives the raster exactly as
//! the file has it, in the file's CRS. [`terrain`] then samples it, moves it
//! to project-local meters and cuts it into per-tile triangle patches.
//! Nothing is guessed or clipped: a file whose georeference cannot be told is
//! refused, a CRS that cannot be built is reported, and a DEM that does not
//! fit the project is refused whole.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;

use tiff::ColorType;
use tiff::decoder::{Decoder, DecodingResult, Limits};
use tiff::tags::Tag;
use wangungis_geo::{Crs, Transformer};
use wangungis_scene::project::TileKey;
use wangungis_scene::{ProjectOrigin, check_local};

/// A DEM with more pixels than this is refused (`TooLarge`), before any
/// pixel is read: a hostile header can claim 4e9 x 4e9. 100 million pixels is
/// 10,000 x 10,000, a 1 m DEM of 10 km x 10 km. Reading it needs about 12
/// bytes per pixel at its peak (the decoded raster, then the `f64` copy).
pub const MAX_DEM_PIXELS: usize = 100_000_000;

/// A triangle smaller than this (m²) is dropped. 1e-6 m² is 1 mm x 1 mm: it
/// only catches a grid that collapsed (two samples on one point), never a
/// real surface. Hew merges vertices within 1e-9 m and refuses a face it
/// cannot fit a plane to, so such a sliver would sink the whole patch.
pub const MIN_TRIANGLE_AREA_M2: f64 = 1e-6;

/// Default triangle budget for [`auto_step`]. Measured in `tools`
/// (`tests/terrain.rs`, release): see `io/SPEC.md`.
pub const DEM_MAX_TRIANGLES: usize = 500_000;

/// A single-band raster with its georeference.
#[derive(Debug, Clone)]
pub struct Dem {
    pub width: u32,
    pub height: u32,
    /// Row-major, row 0 first as in the file. `NaN` = no data (the file's
    /// nodata value, or a value that is not finite).
    pub values: Vec<f64>,
    /// GDAL-style geotransform of the pixel CENTERS: pixel (col, row) is at
    /// x = t0 + col*t1 + row*t2, y = t3 + col*t4 + row*t5. `PixelIsArea`
    /// files are shifted by half a pixel to get here.
    pub transform: [f64; 6],
    /// The file's CRS, when it says one and it can be built.
    pub crs: Option<Crs>,
    /// Why `crs` is `None`, when the file does name one. `None` with no
    /// error: the file names none.
    pub crs_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DemError {
    /// The file cannot be opened, or is not a readable TIFF.
    Unreadable(String),
    /// No usable georeference: neither one tiepoint with a pixel scale, nor a
    /// model transformation, or values that make no sense.
    NotGeoreferenced,
    /// More than one band, or a sample type this reader does not take.
    Unsupported(String),
    /// More than [`MAX_DEM_PIXELS`] pixels.
    TooLarge,
    /// A source CRS that is neither projected in meters nor geographic, a
    /// project CRS that is not projected in meters, or a failed transform.
    Crs(String),
    /// A valid sample lies outside the project bound (±`PROJECT_BOUND_M`).
    OutOfProject,
}

impl fmt::Display for DemError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DemError::Unreadable(e) => write!(f, "cannot read the file: {e}"),
            DemError::NotGeoreferenced => f.write_str("the file has no usable georeference"),
            DemError::Unsupported(e) => write!(f, "not supported: {e}"),
            DemError::TooLarge => write!(f, "more than {MAX_DEM_PIXELS} pixels"),
            DemError::Crs(e) => write!(f, "CRS problem: {e}"),
            DemError::OutOfProject => f.write_str("the DEM reaches beyond the project bound"),
        }
    }
}

impl std::error::Error for DemError {}

fn unreadable(e: tiff::TiffError) -> DemError {
    DemError::Unreadable(e.to_string())
}

/// Reads a single-band GeoTIFF (stripped or tiled; uncompressed, deflate or LZW).
///
/// Tags read: ModelPixelScale (33550) with one ModelTiepoint (33922), or
/// ModelTransformation (34264), which alone may rotate or shear; GeoKeyDirectory
/// (34735) for GTRasterType (1025: PixelIsArea, the default, or PixelIsPoint),
/// ProjectedCSType (3072) or else GeographicType (2048); GDAL_NODATA (42113).
/// A user-defined CRS (32767) gives `crs: None` with a reason.
///
/// Sample types u8, u16, i16, u32, i32, f32 and f64 become `f64`. A sample is
/// `NaN` when it is not finite or equals the file's nodata value, compared
/// exactly after the value is brought to the sample type (as GDAL does: for a
/// f32 raster the nodata is rounded to f32 first). A nodata text that is not a
/// number is `Unreadable`. A DEM that declares no nodata keeps all its values.
pub fn read_geotiff(path: &Path) -> Result<Dem, DemError> {
    let file = File::open(path).map_err(|e| DemError::Unreadable(e.to_string()))?;
    read_geotiff_from(BufReader::new(file))
}

/// [`read_geotiff`] on any reader.
pub fn read_geotiff_from<R: Read + Seek>(reader: R) -> Result<Dem, DemError> {
    let mut d = Decoder::new(reader).map_err(unreadable)?;
    let (width, height) = d.dimensions().map_err(unreadable)?;
    if u64::from(width) * u64::from(height) > MAX_DEM_PIXELS as u64 {
        return Err(DemError::TooLarge);
    }
    match d.colortype().map_err(unreadable)? {
        ColorType::Gray(_) => {}
        other => {
            return Err(DemError::Unsupported(format!(
                "only single-band rasters are read, found {other:?}"
            )));
        }
    }
    let mut floats = |tag| -> Result<Option<Vec<f64>>, DemError> {
        match d.find_tag(tag).map_err(unreadable)? {
            Some(v) => v.into_f64_vec().map(Some).map_err(unreadable),
            None => Ok(None),
        }
    };
    let scale = floats(Tag::ModelPixelScaleTag)?;
    let tie = floats(Tag::ModelTiepointTag)?;
    let matrix = floats(Tag::ModelTransformationTag)?;
    let keys = match d.find_tag(Tag::GeoKeyDirectoryTag).map_err(unreadable)? {
        Some(v) => v.into_u16_vec().map_err(unreadable)?,
        None => Vec::new(),
    };
    let nodata = match d.find_tag(Tag::GdalNodata).map_err(unreadable)? {
        Some(v) => {
            let text = v.into_string().map_err(unreadable)?;
            let text = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
            if text.is_empty() {
                None
            } else {
                Some(text.parse::<f64>().map_err(|_| {
                    DemError::Unreadable(format!("GDAL_NODATA is not a number: {text}"))
                })?)
            }
        }
        None => None,
    };
    let geo = geo_keys(&keys)?;
    let half = match geo.raster_type {
        None | Some(1) => 0.5,
        Some(2) => 0.0,
        Some(other) => {
            return Err(DemError::Unsupported(format!("GTRasterTypeGeoKey {other}")));
        }
    };
    let transform = geotransform(scale.as_deref(), tie.as_deref(), matrix.as_deref(), half)?;

    // Bounded by the checked pixel count: a tile or strip claiming more than
    // the whole raster could hold, or a decompression bomb, errors out.
    let buffer = (u64::from(width) * u64::from(height) * 8 + (1 << 20)) as usize;
    let mut limits = Limits::default();
    limits.decoding_buffer_size = buffer;
    limits.intermediate_buffer_size = buffer;
    limits.ifd_value_size = 1 << 20;
    let mut d = d.with_limits(limits);
    let image = d.read_image().map_err(unreadable)?;
    let values = match image {
        DecodingResult::U8(v) => lift(&v, nodata),
        DecodingResult::U16(v) => lift(&v, nodata),
        DecodingResult::I16(v) => lift(&v, nodata),
        DecodingResult::U32(v) => lift(&v, nodata),
        DecodingResult::I32(v) => lift(&v, nodata),
        DecodingResult::F32(v) => lift(&v, nodata.map(|n| f64::from(n as f32))),
        DecodingResult::F64(v) => lift(&v, nodata),
        _ => return Err(DemError::Unsupported("sample type".into())),
    };
    if values.len() as u64 != u64::from(width) * u64::from(height) {
        return Err(DemError::Unreadable(
            "pixel count differs from the size".into(),
        ));
    }
    let (crs, crs_error) = geo.crs;
    Ok(Dem {
        width,
        height,
        values,
        transform,
        crs,
        crs_error,
    })
}

/// Samples to `f64`, with `NaN` for non-finite values and for `nodata`.
fn lift<T: Copy + Into<f64>>(v: &[T], nodata: Option<f64>) -> Vec<f64> {
    v.iter()
        .map(|&x| {
            let x: f64 = x.into();
            if x.is_finite() && nodata != Some(x) {
                x
            } else {
                f64::NAN
            }
        })
        .collect()
}

struct GeoKeys {
    raster_type: Option<u16>,
    crs: (Option<Crs>, Option<String>),
}

/// The keys of a GeoKeyDirectory that this reader uses. Only short values
/// (`tiffTagLocation` 0) are read.
fn geo_keys(dir: &[u16]) -> Result<GeoKeys, DemError> {
    let mut raster_type = None;
    let (mut model, mut projected, mut geographic) = (None, None, None);
    if !dir.is_empty() {
        let count = dir.get(3).map_or(usize::MAX, |&n| usize::from(n));
        let entries = dir.get(4..).unwrap_or(&[]);
        if entries.len() / 4 < count {
            return Err(DemError::Unreadable("GeoKeyDirectory is truncated".into()));
        }
        for e in entries.chunks_exact(4).take(count) {
            if e[1] != 0 || e[2] != 1 {
                continue;
            }
            match e[0] {
                1024 => model = Some(e[3]),
                1025 => raster_type = Some(e[3]),
                3072 if e[3] != 0 => projected = Some(e[3]),
                2048 if e[3] != 0 => geographic = Some(e[3]),
                _ => {}
            }
        }
    }
    let epsg = |code: u16| match Crs::from_epsg(u32::from(code)) {
        Ok(c) => (Some(c), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let user = |what: &str| (None, Some(format!("the CRS is {what}, not an EPSG code")));
    // GTModelType 1 (projected) never falls back to the geographic key; 3
    // (geocentric) and 32767 (user-defined) have no usable CRS.
    let crs = match (model, projected, geographic) {
        (Some(1), Some(code), _) if code != 32767 => epsg(code),
        (Some(1), ..) => user("a user-defined or unspecified projected CRS"),
        (Some(3 | 32767), ..) => user("geocentric or user-defined"),
        (_, Some(32767), _) | (_, None, Some(32767)) => user("user-defined"),
        (_, Some(code), _) | (_, None, Some(code)) => epsg(code),
        (_, None, None) => (None, None),
    };
    Ok(GeoKeys { raster_type, crs })
}

/// Pixel-center geotransform. `half` is 0.5 for PixelIsArea, 0 for PixelIsPoint.
fn geotransform(
    scale: Option<&[f64]>,
    tie: Option<&[f64]>,
    matrix: Option<&[f64]>,
    half: f64,
) -> Result<[f64; 6], DemError> {
    let t = match (scale, tie, matrix) {
        (Some(s), Some(t), None) if s.len() == 3 && t.len() == 6 => {
            let (sx, sy) = (s[0], s[1]);
            [
                t[3] + (half - t[0]) * sx,
                sx,
                0.0,
                t[4] - (half - t[1]) * sy,
                0.0,
                -sy,
            ]
        }
        (None, None, Some(m)) if m.len() == 16 => [
            (m[0] + m[1]) * half + m[3],
            m[0],
            m[1],
            (m[4] + m[5]) * half + m[7],
            m[4],
            m[5],
        ],
        _ => return Err(DemError::NotGeoreferenced),
    };
    // A usable map from pixels to the plane: finite, and not singular.
    let det = t[1] * t[5] - t[2] * t[4];
    let ok = t.iter().all(|v| v.is_finite()) && det.is_finite() && det != 0.0;
    if ok {
        Ok(t)
    } else {
        Err(DemError::NotGeoreferenced)
    }
}

/// A triangle patch inside one tile.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainPatch {
    pub tile: TileKey,
    /// Relative to `tile.center()`; z is relative to the project origin's z.
    pub positions: Vec<[f64; 3]>,
    /// Counter-clockwise seen from +Z.
    pub triangles: Vec<[u32; 3]>,
}

/// How many rows or columns [`samples`] gives for `n`.
fn sample_count(n: usize, step: usize) -> usize {
    if n <= 1 {
        n
    } else {
        (n - 1).div_ceil(step) + 1
    }
}

/// Row or column numbers taken every `step`, and always the last.
fn samples(n: usize, step: usize) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).step_by(step).collect();
    if n > 0 && v.last() != Some(&(n - 1)) {
        v.push(n - 1);
    }
    v
}

fn triangle_count(w: usize, h: usize, step: usize) -> usize {
    let (cols, rows) = (sample_count(w, step), sample_count(h, step));
    2usize
        .saturating_mul(cols.saturating_sub(1))
        .saturating_mul(rows.saturating_sub(1))
}

/// The smallest `step` (>= 1) for which [`terrain`] gives at most
/// `max_triangles` triangles with every cell valid. When even the coarsest
/// grid (one cell) is over, that coarsest step.
pub fn auto_step(dem: &Dem, max_triangles: usize) -> usize {
    let (w, h) = (dem.width as usize, dem.height as usize);
    let coarsest = w.max(h).max(2) - 1;
    (1..coarsest)
        .find(|&s| triangle_count(w, h, s) <= max_triangles)
        .unwrap_or(coarsest)
}

/// Terrain triangles for `dem` in the project's frame, cut per tile.
///
/// Every `step`-th row and column is sampled (0 counts as 1), and always the
/// last, so the edge is kept. The valid samples go through ONE transformer
/// from `from` to the project CRS (none when the EPSG codes are equal), minus
/// the origin; z is the value minus the origin's z. No vertical datum change.
/// `from` may be projected in meters or geographic.
///
/// A grid cell with four valid corners is cut along the corner (row, col) to
/// (row+1, col+1) into two triangles; with three valid corners it is the one
/// triangle through them; otherwise nothing. Each triangle winds
/// counter-clockwise seen from +Z whatever the geotransform does to the axes,
/// and is dropped under [`MIN_TRIANGLE_AREA_M2`]. It belongs to the tile of
/// its centroid; each patch holds its own copies of the vertices. Patches
/// come in tile order. Nothing valid gives an empty list.
///
/// A valid sample outside ±`PROJECT_BOUND_M` refuses the whole DEM
/// (`OutOfProject`). It is never clipped.
pub fn terrain(
    dem: &Dem,
    from: &Crs,
    origin: &ProjectOrigin,
    step: usize,
) -> Result<Vec<TerrainPatch>, DemError> {
    let to = Crs::from_epsg(origin.epsg)
        .ok()
        .filter(Crs::is_projected_metric)
        .ok_or_else(|| DemError::Crs("the project CRS is not projected in meters".into()))?;
    if !(from.is_projected_metric() || from.is_geographic()) {
        return Err(DemError::Crs(
            "the DEM CRS is neither projected in meters nor geographic".into(),
        ));
    }
    let step = step.max(1);
    let (w, h) = (dem.width as usize, dem.height as usize);
    if w.checked_mul(h) != Some(dem.values.len()) {
        return Err(DemError::Unreadable(
            "pixel count differs from the size".into(),
        ));
    }
    let (gw, gh) = (sample_count(w, step), sample_count(h, step));
    if gw < 2 || gh < 2 {
        return Ok(Vec::new());
    }
    // u32::MAX marks "no vertex" in the grid, so no vertex index may reach it.
    if gw.checked_mul(gh).is_none_or(|n| n >= u32::MAX as usize) {
        return Err(DemError::TooLarge);
    }
    let (cols, rows) = (samples(w, step), samples(h, step));
    let t = &dem.transform;
    let mut pts: Vec<[f64; 2]> = Vec::new();
    let mut z: Vec<f64> = Vec::new();
    let mut grid = vec![u32::MAX; gw * gh];
    for (j, &r) in rows.iter().enumerate() {
        for (i, &c) in cols.iter().enumerate() {
            let v = dem.values[r * w + c];
            if v.is_finite() {
                let (c, r) = (c as f64, r as f64);
                grid[j * gw + i] = pts.len() as u32;
                pts.push([t[0] + c * t[1] + r * t[2], t[3] + c * t[4] + r * t[5]]);
                z.push(v);
            }
        }
    }
    let same = from.epsg().is_some() && from.epsg() == to.epsg();
    if !same {
        Transformer::new(from, &to)
            .transform(&mut pts)
            .map_err(|e| DemError::Crs(e.to_string()))?;
    }
    for (p, z) in pts.iter_mut().zip(&mut z) {
        p[0] -= origin.origin[0];
        p[1] -= origin.origin[1];
        *z -= origin.origin[2];
        check_local([p[0], p[1], *z]).map_err(|_| DemError::OutOfProject)?;
    }

    // Per tile: the patch, and where each global vertex went in it.
    let mut tiles: BTreeMap<TileKey, (TerrainPatch, HashMap<u32, u32>)> = BTreeMap::new();
    let mut add = |a: u32, b: u32, c: u32| {
        let [pa, pb, pc] = [a, b, c].map(|k| pts[k as usize]);
        let area = ((pb[0] - pa[0]) * (pc[1] - pa[1]) - (pb[1] - pa[1]) * (pc[0] - pa[0])) / 2.0;
        if area.abs() < MIN_TRIANGLE_AREA_M2 {
            return;
        }
        let (b, c) = if area < 0.0 { (c, b) } else { (b, c) };
        let tile = TileKey::of([(pa[0] + pb[0] + pc[0]) / 3.0, (pa[1] + pb[1] + pc[1]) / 3.0]);
        let (patch, map) = tiles.entry(tile).or_insert_with(|| {
            let patch = TerrainPatch {
                tile,
                positions: Vec::new(),
                triangles: Vec::new(),
            };
            (patch, HashMap::new())
        });
        let c0 = tile.center();
        let mut local = [0u32; 3];
        for (slot, k) in local.iter_mut().zip([a, b, c]) {
            *slot = *map.entry(k).or_insert_with(|| {
                let p = pts[k as usize];
                patch
                    .positions
                    .push([p[0] - c0[0], p[1] - c0[1], z[k as usize]]);
                (patch.positions.len() - 1) as u32
            });
        }
        patch.triangles.push(local);
    };
    for j in 0..gh - 1 {
        for i in 0..gw - 1 {
            let at = |dj: usize, di: usize| {
                let k = grid[(j + dj) * gw + i + di];
                (k != u32::MAX).then_some(k)
            };
            match (at(0, 0), at(0, 1), at(1, 1), at(1, 0)) {
                (Some(a), Some(b), Some(c), Some(d)) => {
                    add(a, b, c);
                    add(a, c, d);
                }
                (Some(a), Some(b), Some(c), None) => add(a, b, c),
                (Some(a), Some(b), None, Some(d)) => add(a, b, d),
                (Some(a), None, Some(c), Some(d)) => add(a, c, d),
                (None, Some(b), Some(c), Some(d)) => add(b, c, d),
                _ => {}
            }
        }
    }
    Ok(tiles.into_values().map(|(patch, _)| patch).collect())
}

#[cfg(test)]
mod tests;
