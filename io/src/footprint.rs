//! Building footprints from GeoJSON, Shapefile and DXF (ADR-012).
//!
//! Two steps. The `read_*` functions give footprints exactly as the file has
//! them, in the file's CRS, with the file's attributes. [`to_local`] then moves
//! them to project-local meters and cleans them. Nothing is guessed: a file
//! whose CRS cannot be told is reported (`Source::crs` is `None`), and a
//! footprint that cannot be placed is skipped with a reason, never clipped.

use std::fmt;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use dxf::Drawing;
use dxf::entities::EntityType;
use dxf::enums::Units;
use geojson::{GeoJson, GeometryValue, JsonObject, JsonValue};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::float::simplify::SimplifyShape;
use shapefile::dbase::{self, FieldValue};
use shapefile::{PolygonRing, Shape, ShapeReader};
use wangungis_geo::{Crs, Transformer};
use wangungis_scene::{PROJECT_BOUND_M, ProjectOrigin};

use crate::SEGMENTS_PER_TURN;

/// Two consecutive vertices closer than this (m) are one vertex. Hew merges
/// points within 1e-9 m (`scene` docs), which is below what a footprint can
/// mean: 1 mm is finer than any survey of a building edge, and keeps Hew from
/// getting two vertices that its tolerance would merge only sometimes.
pub const MIN_VERTEX_SPACING_M: f64 = 1e-3;

/// A ring enclosing less than this (m²) is dropped: an outer ring takes its
/// polygon with it, a hole is simply filled. 0.01 m² is 10 cm x 10 cm. Nothing
/// that small is a building or a courtyard, and slivers like it are what a
/// self-intersection cleanup leaves behind.
pub const MIN_RING_AREA_M2: f64 = 0.01;

/// An entity's extrusion direction counts as +Z or -Z when its x and y are
/// below this. CAD writes exactly (0, 0, ±1); 1e-9 only absorbs a text round
/// trip. A tilted plane is not a footprint and is skipped.
pub const DXF_AXIS_TOL: f64 = 1e-9;

/// An attribute value. A null or absent attribute is not stored at all.
#[derive(Debug, Clone, PartialEq)]
pub enum Field {
    Text(String),
    Number(f64),
    Bool(bool),
}

/// One polygon with its attributes. Rings carry no closing duplicate once
/// through [`to_local`]; before that they are as the file wrote them.
#[derive(Debug, Clone, PartialEq)]
pub struct Footprint {
    /// Counter-clockwise from +Z after [`to_local`].
    pub outer: Vec<[f64; 2]>,
    /// Clockwise from +Z after [`to_local`].
    pub holes: Vec<Vec<[f64; 2]>>,
    pub fields: Vec<(String, Field)>,
    /// Index of the feature (GeoJSON) or record (Shapefile) it came from. A
    /// multi-part feature gives several footprints with the same index.
    pub feature: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// The geometry is not a polygon (point, line, ...).
    NotPolygon,
    /// No geometry, or a polygon without rings.
    Empty,
    /// Too few points, or nothing above [`MIN_RING_AREA_M2`] is left.
    Degenerate,
    /// A vertex lies outside the project bound (±`PROJECT_BOUND_M`).
    OutOfProject,
    /// The CRS change failed, or gave a number that is not finite.
    Transform,
}

/// What a file holds, before it is placed in a project.
#[derive(Debug, Clone)]
pub struct Source {
    /// The file's CRS, when it says one and it can be built.
    pub crs: Option<Crs>,
    /// Why `crs` is `None`, when the file does name one. `None` with no error:
    /// the file names none (a Shapefile without `.prj`).
    pub crs_error: Option<String>,
    pub footprints: Vec<Footprint>,
    /// (feature index, why) for what is not a footprint.
    pub skipped: Vec<(usize, SkipReason)>,
    /// Every attribute name, in the order the file lists them (GeoJSON: the
    /// order of the property maps, which is alphabetical).
    pub field_names: Vec<String>,
    /// Meters per drawing unit, when the file says it (DXF `$INSUNITS`: inch,
    /// foot, mm, cm, m). `None` for the other formats and for a DXF that says
    /// nothing or says a unit this crate does not list. Not applied: see
    /// [`Source::scale`].
    pub unit_m: Option<f64>,
}

impl Source {
    /// Multiplies every coordinate by `factor` (a unit change, before [`to_local`]).
    pub fn scale(&mut self, factor: f64) {
        for f in &mut self.footprints {
            for p in f.outer.iter_mut().chain(f.holes.iter_mut().flatten()) {
                p[0] *= factor;
                p[1] *= factor;
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FootprintError {
    /// The file cannot be opened or read.
    Unreadable(String),
    /// The file is not valid GeoJSON or Shapefile.
    Parse(String),
}

impl fmt::Display for FootprintError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FootprintError::Unreadable(e) => write!(f, "cannot read the file: {e}"),
            FootprintError::Parse(e) => write!(f, "cannot parse the file: {e}"),
        }
    }
}

impl std::error::Error for FootprintError {}

// ------------------------------------------------------------------ GeoJSON

/// Reads GeoJSON: a FeatureCollection, a Feature, or a bare geometry.
///
/// CRS: RFC 7946 data is WGS 84 longitude/latitude. The 2008 form carries a
/// top-level `"crs"` member of type `name`, which QGIS and GDAL still write
/// for data that is not WGS 84: `urn:ogc:def:crs:EPSG::32749`, `EPSG:32749`,
/// `urn:ogc:def:crs:OGC:1.3:CRS84`. Those are honored. A `crs` that is null,
/// not of type `name`, or not an EPSG code or CRS84 gives `crs: None` and a
/// reason. EPSG:4326 stays longitude/latitude, as in GDAL.
pub fn read_geojson(bytes: &[u8]) -> Result<Source, FootprintError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|e| FootprintError::Parse(e.to_string()))?
        .trim_start_matches('\u{feff}');
    let parsed: GeoJson = text
        .parse()
        .map_err(|e: geojson::Error| FootprintError::Parse(e.to_string()))?;
    let mut src = Source {
        crs: None,
        crs_error: None,
        footprints: Vec::new(),
        skipped: Vec::new(),
        field_names: Vec::new(),
        unit_m: None,
    };
    let (crs, crs_error) = geojson_crs(match &parsed {
        GeoJson::Geometry(g) => g.foreign_members.as_ref(),
        GeoJson::Feature(f) => f.foreign_members.as_ref(),
        GeoJson::FeatureCollection(c) => c.foreign_members.as_ref(),
    });
    src.crs = crs;
    src.crs_error = crs_error;
    match &parsed {
        GeoJson::Geometry(g) => geojson_feature(&mut src, 0, Some(&g.value), None),
        GeoJson::Feature(f) => geojson_feature(
            &mut src,
            0,
            f.geometry.as_ref().map(|g| &g.value),
            f.properties.as_ref(),
        ),
        GeoJson::FeatureCollection(c) => {
            for (i, f) in c.features.iter().enumerate() {
                geojson_feature(
                    &mut src,
                    i,
                    f.geometry.as_ref().map(|g| &g.value),
                    f.properties.as_ref(),
                );
            }
        }
    }
    Ok(src)
}

fn geojson_crs(members: Option<&JsonObject>) -> (Option<Crs>, Option<String>) {
    let Some(crs) = members.and_then(|m| m.get("crs")) else {
        return (Some(Crs::wgs84()), None);
    };
    let name = (|| {
        let obj = crs.as_object()?;
        if obj.get("type")?.as_str()? != "name" {
            return None;
        }
        obj.get("properties")?.as_object()?.get("name")?.as_str()
    })();
    let Some(name) = name else {
        return (None, Some("unsupported \"crs\" member".to_string()));
    };
    let lower = name.trim().to_ascii_lowercase();
    let code = |t: &str| {
        (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
            .then(|| t.parse::<u32>().ok())
            .flatten()
    };
    if matches!(
        lower.as_str(),
        "crs84" | "urn:ogc:def:crs:ogc:1.3:crs84" | "urn:ogc:def:crs:ogc::crs84"
    ) {
        return (Some(Crs::wgs84()), None);
    }
    // `epsg:32749`, `urn:ogc:def:crs:epsg::32749`, `urn:ogc:def:crs:epsg:6.6:32749`:
    // the URN has exactly one version slot, which may be empty.
    let epsg = if let Some(rest) = lower.strip_prefix("epsg:") {
        code(rest)
    } else if let Some(rest) = lower.strip_prefix("urn:ogc:def:crs:epsg:") {
        rest.split_once(':')
            .filter(|(version, _)| !version.contains(':'))
            .and_then(|(_, c)| code(c))
    } else {
        None
    };
    match epsg {
        Some(4326) => (Some(Crs::wgs84()), None),
        Some(code) => match Crs::from_epsg(code) {
            Ok(crs) => (Some(crs), None),
            Err(e) => (None, Some(format!("{name}: {e}"))),
        },
        None => (None, Some(format!("unrecognized CRS name {name:?}"))),
    }
}

fn geojson_feature(
    src: &mut Source,
    feature: usize,
    geometry: Option<&GeometryValue>,
    properties: Option<&JsonObject>,
) {
    let mut polygons = Vec::new();
    let verdict = match geometry {
        None => Some(SkipReason::Empty),
        Some(g) => collect_polygons(g, &mut polygons),
    };
    if polygons.is_empty() {
        src.skipped
            .push((feature, verdict.unwrap_or(SkipReason::NotPolygon)));
        return;
    }
    let fields = properties.map(geojson_fields).unwrap_or_default();
    for (name, _) in &fields {
        if !src.field_names.contains(name) {
            src.field_names.push(name.clone());
        }
    }
    for rings in polygons {
        match rings {
            Some((outer, holes)) => src.footprints.push(Footprint {
                outer,
                holes,
                fields: fields.clone(),
                feature,
            }),
            None => src.skipped.push((feature, SkipReason::Degenerate)),
        }
    }
}

type Rings = (Vec<[f64; 2]>, Vec<Vec<[f64; 2]>>);

/// Polygons of `g`, `None` for one with a malformed position. The reason the
/// geometry gave none, when it gave none.
fn collect_polygons(g: &GeometryValue, out: &mut Vec<Option<Rings>>) -> Option<SkipReason> {
    fn ring(r: &[geojson::Position]) -> Option<Vec<[f64; 2]>> {
        r.iter()
            .map(|p| (p.len() >= 2).then(|| [p[0], p[1]]))
            .collect()
    }
    fn polygon(p: &[Vec<geojson::Position>]) -> Option<Option<Rings>> {
        let (first, rest) = p.split_first()?;
        Some((|| {
            let holes = rest.iter().map(|h| ring(h)).collect::<Option<Vec<_>>>()?;
            Some((ring(first)?, holes))
        })())
    }
    match g {
        GeometryValue::Polygon { coordinates } => match polygon(coordinates) {
            Some(p) => {
                out.push(p);
                None
            }
            None => Some(SkipReason::Empty),
        },
        GeometryValue::MultiPolygon { coordinates } => {
            let before = out.len();
            out.extend(coordinates.iter().filter_map(|p| polygon(p)));
            (out.len() == before).then_some(SkipReason::Empty)
        }
        GeometryValue::GeometryCollection { geometries } => {
            let before = out.len();
            let verdicts: Vec<_> = geometries
                .iter()
                .map(|g| collect_polygons(&g.value, out))
                .collect();
            if out.len() > before {
                None
            } else if verdicts.iter().all(|v| *v == Some(SkipReason::Empty)) {
                // No geometries, or only polygons without rings.
                Some(SkipReason::Empty)
            } else {
                Some(SkipReason::NotPolygon)
            }
        }
        _ => Some(SkipReason::NotPolygon),
    }
}

fn geojson_fields(properties: &JsonObject) -> Vec<(String, Field)> {
    properties
        .iter()
        .filter_map(|(k, v)| {
            let value = match v {
                JsonValue::Null => return None,
                JsonValue::Bool(b) => Field::Bool(*b),
                JsonValue::Number(n) => Field::Number(n.as_f64()?),
                JsonValue::String(s) => Field::Text(s.clone()),
                other => Field::Text(other.to_string()),
            };
            Some((k.clone(), value))
        })
        .collect()
}

// ---------------------------------------------------------------- Shapefile

/// Reads a Shapefile: `shp` and its siblings, whatever the case of their
/// extensions. `.dbf` gives the attributes (without it there are none),
/// `.prj` the CRS (without it `crs` and `crs_error` are both `None`; a `.prj`
/// that cannot be built gives `crs_error`). Polygon, PolygonZ and PolygonM
/// shapes are read; Z and M are dropped. One record is one footprint: its
/// first ring is `outer` and every other ring is in `holes`, whatever the
/// Outer/Inner tags say; [`to_local`] sorts out the nesting with the even-odd
/// rule. Records of any other shape type are skipped as `NotPolygon`. A `.dbf`
/// whose record count differs from the shape count is a `Parse` error.
pub fn read_shapefile(shp: &Path) -> Result<Source, FootprintError> {
    let mut reader = ShapeReader::from_path(shp).map_err(shapefile_error)?;
    let mut shapes = Vec::new();
    for shape in reader.iter_shapes() {
        shapes.push(shape.map_err(shapefile_error)?);
    }

    let (records, field_names) = match sibling(shp, "dbf") {
        None => (Vec::new(), Vec::new()),
        Some(path) => {
            let file = File::open(&path).map_err(|e| FootprintError::Unreadable(e.to_string()))?;
            let mut dbf = dbase::Reader::new(BufReader::new(file))
                .map_err(|e| FootprintError::Parse(e.to_string()))?;
            let names: Vec<String> = dbf.fields().iter().map(|f| f.name().to_string()).collect();
            let records = dbf
                .read()
                .map_err(|e| FootprintError::Parse(e.to_string()))?;
            if records.len() != shapes.len() {
                return Err(FootprintError::Parse(format!(
                    ".dbf has {} records for {} shapes",
                    records.len(),
                    shapes.len()
                )));
            }
            (records, names)
        }
    };

    let (crs, crs_error) = match sibling(shp, "prj") {
        None => (None, None),
        Some(path) => match std::fs::read(&path) {
            Err(e) => (None, Some(e.to_string())),
            Ok(bytes) => match std::str::from_utf8(&bytes) {
                Err(e) => (None, Some(e.to_string())),
                Ok(text) => match Crs::from_wkt(text.trim_start_matches('\u{feff}')) {
                    Ok(crs) => (Some(crs), None),
                    Err(e) => (None, Some(e.to_string())),
                },
            },
        },
    };

    let mut src = Source {
        crs,
        crs_error,
        footprints: Vec::new(),
        skipped: Vec::new(),
        field_names,
        unit_m: None,
    };
    for (i, shape) in shapes.iter().enumerate() {
        let rings = match shape {
            Shape::NullShape => {
                src.skipped.push((i, SkipReason::Empty));
                continue;
            }
            Shape::Polygon(p) => shape_rings(p.rings(), |p| [p.x, p.y]),
            Shape::PolygonZ(p) => shape_rings(p.rings(), |p| [p.x, p.y]),
            Shape::PolygonM(p) => shape_rings(p.rings(), |p| [p.x, p.y]),
            _ => {
                src.skipped.push((i, SkipReason::NotPolygon));
                continue;
            }
        };
        let Some((outer, holes)) = rings else {
            src.skipped.push((i, SkipReason::Empty));
            continue;
        };
        src.footprints.push(Footprint {
            outer,
            holes,
            fields: records.get(i).map(dbf_fields).unwrap_or_default(),
            feature: i,
        });
    }
    Ok(src)
}

fn shapefile_error(e: shapefile::Error) -> FootprintError {
    match e {
        shapefile::Error::IoError(e) => FootprintError::Unreadable(e.to_string()),
        other => FootprintError::Parse(other.to_string()),
    }
}

/// The file next to `path` with extension `ext`, in any case.
fn sibling(path: &Path, ext: &str) -> Option<PathBuf> {
    let exact = path.with_extension(ext);
    if exact.is_file() {
        return Some(exact);
    }
    let stem = path.file_stem()?;
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty());
    std::fs::read_dir(dir.unwrap_or(Path::new(".")))
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| {
            p.is_file()
                && p.file_stem() == Some(stem)
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        })
}

/// All rings of a record: the first as the outer, the rest as holes. The
/// Outer/Inner tags are not trusted (files in the wild wind rings the wrong
/// way); the even-odd fill of [`to_local`] settles which ring is a hole, which
/// an island, and which a second part.
fn shape_rings<P>(rings: &[PolygonRing<P>], xy: impl Fn(&P) -> [f64; 2]) -> Option<Rings> {
    let mut all = rings
        .iter()
        .map(|r| r.points().iter().map(&xy).collect::<Vec<_>>())
        .filter(|r| !r.is_empty());
    let outer = all.next()?;
    Some((outer, all.collect()))
}

fn dbf_fields(record: &dbase::Record) -> Vec<(String, Field)> {
    let mut out: Vec<(String, Field)> = record
        .as_ref()
        .iter()
        .filter_map(|(name, v)| {
            let value = match v {
                FieldValue::Character(Some(s)) | FieldValue::Memo(s) => {
                    Field::Text(s.trim().to_string())
                }
                FieldValue::Numeric(Some(n)) => Field::Number(*n),
                FieldValue::Float(Some(n)) => Field::Number(f64::from(*n)),
                FieldValue::Integer(n) => Field::Number(f64::from(*n)),
                FieldValue::Currency(n) | FieldValue::Double(n) => Field::Number(*n),
                FieldValue::Logical(Some(b)) => Field::Bool(*b),
                FieldValue::Date(Some(d)) => {
                    Field::Text(format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day()))
                }
                FieldValue::DateTime(dt) => {
                    let d = dt.date();
                    Field::Text(format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day()))
                }
                _ => return None,
            };
            Some((name.clone(), value))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

// ---------------------------------------------------------------------- DXF

/// Reads a DXF (ASCII or binary). Model-space entities only; each closed
/// `LWPOLYLINE`, closed 2D `POLYLINE` (closed flag, or last vertex on the
/// first) and `CIRCLE` is one footprint with an outer ring and no holes:
/// nested or overlapping closed polylines stay separate footprints. Bulges are
/// flattened with the export's density (48 segments per turn). Everything else
/// (lines, open polylines, arcs, splines, text, `INSERT`, hatches, 3D
/// polylines, meshes) is skipped as `NotPolygon`; fewer than 3 vertices is
/// `Degenerate`, none `Empty`. Coordinates are OCS: an extrusion of (0,0,-1)
/// mirrors x, any other non-+Z extrusion is skipped as `NotPolygon`.
/// Elevation is ignored. `feature` is the entity's index in the file's
/// entity list; paper-space entities are not footprints and not counted as
/// skipped. The one field is `layer`. A DXF has no CRS: `crs` and `crs_error`
/// are `None`. `unit_m` comes from `$INSUNITS`.
pub fn read_dxf(bytes: &[u8]) -> Result<Source, FootprintError> {
    // ponytail: the `dxf` crate can panic inside its dependencies (chrono, on a
    // damaged header date), and Rust gives no other way to keep our "never panics
    // on any bytes" contract. Ceiling: the default hook still prints the panic
    // message to stderr; an upstream fix would remove the need for this.
    let loaded = std::panic::catch_unwind(|| Drawing::load(&mut &*bytes))
        .map_err(|_| FootprintError::Parse("damaged DXF header".into()))?;
    let drawing = loaded.map_err(|e| FootprintError::Parse(e.to_string()))?;
    let mut src = Source {
        crs: None,
        crs_error: None,
        footprints: Vec::new(),
        skipped: Vec::new(),
        field_names: Vec::new(),
        unit_m: match drawing.header.default_drawing_units {
            Units::Inches => Some(0.0254),
            Units::Feet => Some(0.3048),
            Units::Millimeters => Some(0.001),
            Units::Centimeters => Some(0.01),
            Units::Meters => Some(1.0),
            _ => None,
        },
    };
    for (i, e) in drawing.entities().enumerate() {
        if e.common.is_in_paper_space {
            continue;
        }
        match dxf_ring(&e.specific) {
            Ok(outer) => {
                if src.field_names.is_empty() {
                    src.field_names.push("layer".to_string());
                }
                src.footprints.push(Footprint {
                    outer,
                    holes: Vec::new(),
                    fields: vec![("layer".to_string(), Field::Text(e.common.layer.clone()))],
                    feature: i,
                });
            }
            Err(why) => src.skipped.push((i, why)),
        }
    }
    Ok(src)
}

/// The ring of a closed polyline or circle, in WCS x/y.
fn dxf_ring(e: &EntityType) -> Result<Vec<[f64; 2]>, SkipReason> {
    // Polyline flags: 2 curve-fit, 4 spline-fit, 8 3D, 16 mesh, 32 mesh closed
    // in N, 64 polyface.
    const NOT_2D: i32 = 2 | 4 | 8 | 16 | 32 | 64;
    let (normal, ring) = match e {
        EntityType::LwPolyline(p) => {
            let v: Vec<_> = p.vertices.iter().map(|v| ([v.x, v.y], v.bulge)).collect();
            if !p.is_closed() && !dxf_last_on_first(&v) {
                return Err(SkipReason::NotPolygon);
            }
            (&p.extrusion_direction, dxf_flatten(v))
        }
        EntityType::Polyline(p) => {
            let v: Vec<_> = p
                .vertices()
                .map(|v| ([v.location.x, v.location.y], v.bulge))
                .collect();
            if p.flags & NOT_2D != 0 || (!p.is_closed() && !dxf_last_on_first(&v)) {
                return Err(SkipReason::NotPolygon);
            }
            (&p.normal, dxf_flatten(v))
        }
        EntityType::Circle(c) => {
            let n = SEGMENTS_PER_TURN as usize;
            let ring: Vec<[f64; 2]> = (0..n)
                .map(|k| {
                    let a = std::f64::consts::TAU * k as f64 / n as f64;
                    [
                        c.center.x + c.radius * a.cos(),
                        c.center.y + c.radius * a.sin(),
                    ]
                })
                .collect();
            let ok = c.center.x.is_finite()
                && c.center.y.is_finite()
                && c.radius.is_finite()
                && c.radius > 0.0
                && ring.iter().flatten().all(|v| v.is_finite());
            (&c.normal, ok.then_some(ring).ok_or(SkipReason::Degenerate))
        }
        _ => return Err(SkipReason::NotPolygon),
    };
    // Written so that a NaN component fails every bound and is rejected.
    let flat = normal.x.abs() <= DXF_AXIS_TOL
        && normal.y.abs() <= DXF_AXIS_TOL
        && (normal.z.abs() - 1.0).abs() <= DXF_AXIS_TOL;
    if !flat {
        return Err(SkipReason::NotPolygon);
    }
    let mut ring = ring?;
    if normal.z < 0.0 {
        // Arbitrary Axis Algorithm for (0,0,-1): Ax = (-1,0,0), Ay = (0,1,0).
        for p in &mut ring {
            p[0] = -p[0];
        }
    }
    Ok(ring)
}

/// Whether the last vertex repeats the first. Exact up to [`DXF_AXIS_TOL`]:
/// CAD writes the closing vertex as the same number, and a length in
/// millimeters or degrees is not comparable to a meter threshold before the
/// unit scale and the CRS change (`to_local` merges close vertices afterwards).
fn dxf_last_on_first(v: &[([f64; 2], f64)]) -> bool {
    match (v.first(), v.last()) {
        (Some(a), Some(b)) if v.len() > 1 => {
            (a.0[0] - b.0[0]).abs() <= DXF_AXIS_TOL && (a.0[1] - b.0[1]).abs() <= DXF_AXIS_TOL
        }
        _ => false,
    }
}

/// Vertices with bulges (the bulge of vertex k bends the edge to k+1, the last
/// one the closing edge) as a ring with every arc flattened. Closing
/// duplicates at the end are dropped. Two vertices with bulges are enough (a
/// donut is two half circles); fewer than 3 points after flattening is
/// `Degenerate`.
fn dxf_flatten(mut v: Vec<([f64; 2], f64)>) -> Result<Vec<[f64; 2]>, SkipReason> {
    if v.is_empty() {
        return Err(SkipReason::Empty);
    }
    if v.iter()
        .any(|(p, b)| !(p[0].is_finite() && p[1].is_finite() && b.is_finite()))
    {
        return Err(SkipReason::Degenerate);
    }
    while dxf_last_on_first(&v) {
        v.pop();
    }
    if v.len() < 2 {
        return Err(SkipReason::Degenerate);
    }
    let mut ring = Vec::with_capacity(v.len());
    for (k, &(a, bulge)) in v.iter().enumerate() {
        ring.push(a);
        let b = v[(k + 1) % v.len()].0;
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let chord = dx.hypot(dy);
        if !chord.is_finite() {
            return Err(SkipReason::Degenerate);
        }
        // Sweep, positive counter-clockwise.
        let sweep = 4.0 * bulge.atan();
        let n =
            (f64::from(SEGMENTS_PER_TURN) * sweep.abs() / std::f64::consts::TAU).ceil() as usize;
        // A straight edge, or no edge, has no arc points.
        if chord <= 0.0 || n < 2 {
            continue;
        }
        // The centre lies left of a counter-clockwise chord, (chord/2)/tan(sweep/2)
        // = chord(1-b^2)/(4b) away; exactly 0 for a half circle.
        let h = chord * (1.0 - bulge * bulge) / (4.0 * bulge);
        let c = [
            (a[0] + b[0]) / 2.0 - dy / chord * h,
            (a[1] + b[1]) / 2.0 + dx / chord * h,
        ];
        if !(c[0].is_finite() && c[1].is_finite()) {
            return Err(SkipReason::Degenerate);
        }
        for j in 1..n {
            let (s, co) = (sweep * j as f64 / n as f64).sin_cos();
            let (rx, ry) = (a[0] - c[0], a[1] - c[1]);
            let p = [c[0] + rx * co - ry * s, c[1] + rx * s + ry * co];
            if !(p[0].is_finite() && p[1].is_finite()) {
                return Err(SkipReason::Degenerate);
            }
            ring.push(p);
        }
    }
    if ring.len() < 3 {
        return Err(SkipReason::Degenerate);
    }
    Ok(ring)
}

// ------------------------------------------------------------------ project

/// Moves footprints from `from` into project-local meters and cleans them.
///
/// Every vertex goes through one CRS change (none when `from` and the project
/// share an EPSG code) and then loses the origin. A footprint with a vertex
/// that fails or is not finite is skipped as `Transform`; one with a vertex
/// beyond ±`PROJECT_BOUND_M` is skipped as `OutOfProject`, whole, never
/// clipped. A project CRS that is not projected in meters skips everything as
/// `Transform`. Cleaning happens in local meters, because the overlay engine
/// works on an integer grid fitted to the shape, which UTM magnitudes would
/// coarsen:
///
/// 1. Consecutive vertices closer than [`MIN_VERTEX_SPACING_M`], and a closing
///    duplicate, are merged.
/// 2. Self-intersections are resolved with the **even-odd** fill rule: area
///    covered an odd number of times is inside. The winding of the input then
///    does not matter, a bow-tie becomes its two triangles, and a hole is
///    whatever the outer ring covers twice.
/// 3. A polygon whose rings touch (a vertex used twice, or lying on another edge) is dropped, since
///    Hew takes no such solid. Rings under [`MIN_RING_AREA_M2`] go, the outer ring winds
///    counter-clockwise and holes clockwise, and the vertices are merged again.
///
/// One input can give several footprints (the two triangles of a bow-tie),
/// with the same fields and feature index. Nothing left is `Degenerate`. The
/// returned skips are new ones only, not those in `src.skipped`.
pub fn to_local(
    src: &Source,
    from: &Crs,
    origin: &ProjectOrigin,
) -> (Vec<Footprint>, Vec<(usize, SkipReason)>) {
    let mut kept = Vec::new();
    let mut skipped = Vec::new();
    let to = Crs::from_epsg(origin.epsg)
        .ok()
        .filter(Crs::is_projected_metric);
    let Some(to) = to else {
        skipped.extend(
            src.footprints
                .iter()
                .map(|f| (f.feature, SkipReason::Transform)),
        );
        return (kept, skipped);
    };
    let same = from.epsg().is_some() && from.epsg() == to.epsg();
    let transformer = Transformer::new(from, &to);
    for f in &src.footprints {
        match place(f, &transformer, same, origin) {
            Err(why) => skipped.push((f.feature, why)),
            Ok((outer, holes)) => {
                let polygons = clean(&outer, &holes);
                if polygons.is_empty() {
                    skipped.push((f.feature, SkipReason::Degenerate));
                }
                for (outer, holes) in polygons {
                    kept.push(Footprint {
                        outer,
                        holes,
                        fields: f.fields.clone(),
                        feature: f.feature,
                    });
                }
            }
        }
    }
    (kept, skipped)
}

fn place(
    f: &Footprint,
    transformer: &Transformer,
    same: bool,
    origin: &ProjectOrigin,
) -> Result<Rings, SkipReason> {
    let mut points: Vec<[f64; 2]> = f
        .outer
        .iter()
        .chain(f.holes.iter().flatten())
        .copied()
        .collect();
    if points.iter().flatten().any(|v| !v.is_finite()) {
        return Err(SkipReason::Transform);
    }
    if !same {
        transformer
            .transform(&mut points)
            .map_err(|_| SkipReason::Transform)?;
    }
    for p in &mut points {
        p[0] -= origin.origin[0];
        p[1] -= origin.origin[1];
        if !p[0].is_finite() || !p[1].is_finite() {
            return Err(SkipReason::Transform);
        }
    }
    if points.iter().flatten().any(|v| v.abs() > PROJECT_BOUND_M) {
        return Err(SkipReason::OutOfProject);
    }
    let mut rest = points.split_off(f.outer.len());
    let mut holes = Vec::with_capacity(f.holes.len());
    for h in &f.holes {
        let tail = rest.split_off(h.len());
        holes.push(std::mem::replace(&mut rest, tail));
    }
    Ok((points, holes))
}

/// Signed area, positive counter-clockwise.
fn signed_area(ring: &[[f64; 2]]) -> f64 {
    let Some(&o) = ring.first() else {
        return 0.0;
    };
    // Shifted to the first point: raw UTM products would cancel away digits.
    let n = ring.len();
    (0..n)
        .map(|k| {
            let (a, b) = (ring[k], ring[(k + 1) % n]);
            (a[0] - o[0]) * (b[1] - o[1]) - (b[0] - o[0]) * (a[1] - o[1])
        })
        .sum::<f64>()
        / 2.0
}

/// `ring` without consecutive vertices closer than [`MIN_VERTEX_SPACING_M`],
/// the closing one included.
fn merge_close(ring: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let near = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < MIN_VERTEX_SPACING_M;
    let mut out: Vec<[f64; 2]> = Vec::with_capacity(ring.len());
    for &p in ring {
        if out.last().is_none_or(|&q| !near(p, q)) {
            out.push(p);
        }
    }
    while out.len() > 1 && near(out[0], out[out.len() - 1]) {
        out.pop();
    }
    out
}

/// Above this many vertices in one shape the vertex-on-edge test is skipped
/// (it is quadratic); the repeated-vertex test still runs.
const TOUCH_SCAN_LIMIT: usize = 20_000;

/// Whether two rings, or a ring with itself, meet: a vertex used twice, or a
/// vertex lying on the inside of another edge (to 1e-9 m, far below
/// [`MIN_VERTEX_SPACING_M`]).
fn touching(rings: &[Vec<[f64; 2]>]) -> bool {
    let mut seen = std::collections::HashSet::new();
    if rings
        .iter()
        .flatten()
        .any(|p| !seen.insert((p[0].to_bits(), p[1].to_bits())))
    {
        return true;
    }
    let vertices: Vec<[f64; 2]> = rings.iter().flatten().copied().collect();
    if vertices.len() > TOUCH_SCAN_LIMIT {
        return false;
    }
    let edges: Vec<([f64; 2], [f64; 2])> = rings
        .iter()
        .flat_map(|r| (0..r.len()).map(move |k| (r[k], r[(k + 1) % r.len()])))
        .collect();
    const EPS: f64 = 1e-9;
    vertices.iter().any(|&p| {
        edges.iter().any(|&(a, b)| {
            if p[0] < a[0].min(b[0]) - EPS
                || p[0] > a[0].max(b[0]) + EPS
                || p[1] < a[1].min(b[1]) - EPS
                || p[1] > a[1].max(b[1]) + EPS
            {
                return false;
            }
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let t = ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy);
            t > 0.0 && t < 1.0 && (p[0] - (a[0] + t * dx)).hypot(p[1] - (a[1] + t * dy)) < EPS
        })
    })
}

/// How many times a shape is overlaid again after merging close vertices
/// changed it. Merging moves nothing by more than a millimeter, so one more pass
/// settles any real input; a shape still changing after this many is dropped.
const MAX_SETTLE_PASSES: u32 = 3;

/// Polygons (outer, holes) in local meters from one input, as described at
/// [`to_local`].
fn clean(outer: &[[f64; 2]], holes: &[Vec<[f64; 2]>]) -> Vec<Rings> {
    let outer = merge_close(outer);
    if outer.len() < 3 {
        return Vec::new();
    }
    let mut contours = vec![outer];
    contours.extend(
        holes
            .iter()
            .map(|h| merge_close(h))
            .filter(|h| h.len() >= 3),
    );
    let mut out = Vec::new();
    for shape in contours.simplify_shape(FillRule::EvenOdd) {
        settle(shape, MAX_SETTLE_PASSES, &mut out);
    }
    out
}

/// One overlay shape (its first ring the outer one) into `out`. Merging close
/// vertices can make rings touch or cross, so a shape that merging changed goes
/// through the overlay again.
fn settle(shape: Vec<Vec<[f64; 2]>>, passes: u32, out: &mut Vec<Rings>) {
    let mut changed = false;
    let merged: Vec<Vec<[f64; 2]>> = shape
        .iter()
        .map(|r| {
            let m = merge_close(r);
            changed |= m.len() != r.len();
            m
        })
        .collect();
    // The first ring is the outer one, or there is no polygon: a hole must
    // never be promoted.
    let Some(first) = merged.first() else {
        return;
    };
    if first.len() < 3 {
        return;
    }
    if changed {
        if passes == 0 {
            return;
        }
        let contours: Vec<_> = merged.into_iter().filter(|r| r.len() >= 3).collect();
        for shape in contours.simplify_shape(FillRule::EvenOdd) {
            settle(shape, passes - 1, out);
        }
        return;
    }
    // Rings that touch, at a shared vertex or a vertex on another edge, make
    // a solid Hew does not take: the polygon is dropped.
    if touching(&merged) {
        return;
    }
    let mut rings = merged.into_iter();
    let mut outer = rings.next().expect("checked above");
    if signed_area(&outer).abs() < MIN_RING_AREA_M2 {
        return;
    }
    if signed_area(&outer) < 0.0 {
        outer.reverse();
    }
    let holes = rings
        .filter(|h| h.len() >= 3 && signed_area(h).abs() >= MIN_RING_AREA_M2)
        .map(|mut h| {
            if signed_area(&h) > 0.0 {
                h.reverse();
            }
            h
        })
        .collect();
    out.push((outer, holes));
}

// ------------------------------------------------------------------- height

/// How a footprint gets its height (m).
#[derive(Debug, Clone, PartialEq)]
pub enum HeightRule {
    /// From the attribute `name` (exact name first, then any case). A number
    /// above 0, or text that reads as one (`.` or `,` as the decimal mark),
    /// is the height; anything else is `default`.
    Attr {
        name: String,
        default: f64,
    },
    Fixed(f64),
}

impl Footprint {
    /// The height under `rule`, and whether the default had to be used.
    pub fn height(&self, rule: &HeightRule) -> (f64, bool) {
        match rule {
            HeightRule::Fixed(h) => (*h, false),
            HeightRule::Attr { name, default } => {
                let field = self
                    .fields
                    .iter()
                    .find(|(k, _)| k == name)
                    .or_else(|| {
                        self.fields
                            .iter()
                            .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    })
                    .map(|(_, v)| v);
                let value = match field {
                    Some(Field::Number(n)) => Some(*n),
                    Some(Field::Text(t)) => t.trim().replace(',', ".").parse::<f64>().ok(),
                    _ => None,
                };
                match value {
                    Some(h) if h.is_finite() && h > 0.0 => (h, false),
                    _ => (*default, true),
                }
            }
        }
    }
}
