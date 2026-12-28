//! CityJSON 1.1 and 2.0 reading, without UI or project. See `io/SPEC.md`.
//!
//! Two steps, like [`crate::footprint`]. [`read_cityjson`] gives the buildings
//! in the file's own coordinates; [`CityModel::to_local`] moves them to
//! project-local meters and splits the faces the kernel would refuse as not
//! flat. A file is untrusted: it is refused whole when it is broken, and a
//! geometry that cannot be drawn is kept as it is ([`RawGeometry`]).

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;

use kernel::{Plane, Point3, tol::IMPORT_PLANE_DIST, triangulate::triangulate_face};
use serde::de::{DeserializeSeed, Error as _, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use wangungis_geo::{Crs, Transformer};
use wangungis_scene::{ProjectOrigin, check_local};

use crate::val3d;

/// What a file may hold before it is refused. JSON nesting is limited by
/// `serde_json` itself (128).
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub bytes: usize,
    pub vertices: usize,
    pub objects: usize,
    /// Corners of one face, holes included. A solid with a larger face is kept
    /// raw: the checks and the triangulation are quadratic in it.
    pub face_corners: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            bytes: 1_000_000_000,
            vertices: 10_000_000,
            objects: 200_000,
            face_corners: 4_000,
        }
    }
}

/// Largest sum of the squared corner counts of the faces of one solid (16 faces
/// of the largest size, or 10,000 faces of 160 corners), so one solid cannot
/// keep the reader busy for minutes between two looks at `cancelled`.
const SOLID_COST: u64 = 1 << 28;
/// Largest |file integer| taken: exact in `f64`.
const MAX_INT: i64 = 1 << 53;
/// Vertices between two looks at `cancelled`.
const VERTEX_STEP: usize = 1 << 16;
/// City objects between two looks at `cancelled`.
const OBJECT_STEP: usize = 1_000;

#[derive(Debug, Clone, PartialEq)]
pub enum CityJsonError {
    Cancelled,
    /// Over a [`Limits`] value; names it.
    TooLarge(&'static str),
    /// Not JSON, nested too deep, or a member of the wrong shape.
    Json(String),
    /// The root `type` found instead of `CityJSON`.
    NotCityJson(String),
    /// The `version` found.
    Version(String),
    /// CityJSONSeq: more than one JSON value.
    Sequence,
    NoTransform,
    /// An index, number or member that breaks the file.
    Broken(String),
    /// `parents` form a loop; names one object of it.
    Cycle(String),
    /// [`CityModel::to_local`] without a CRS of the file.
    NoCrs,
    /// [`CityModel::to_local`] into a CRS that is not projected in meters.
    ProjectCrs(String),
}

impl fmt::Display for CityJsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled"),
            Self::TooLarge(what) => write!(f, "file is over the limit of {what}"),
            Self::Json(e) => write!(f, "cannot read the JSON: {e}"),
            Self::NotCityJson(found) => write!(f, "not a CityJSON file: type is {found}"),
            Self::Version(found) => {
                write!(
                    f,
                    "CityJSON version {found} is not supported (1.1 and 2.0 are)"
                )
            }
            Self::Sequence => f.write_str("CityJSON text sequences are not supported"),
            Self::NoTransform => f.write_str("CityJSON file without a transform"),
            Self::Broken(why) => write!(f, "broken file: {why}"),
            Self::Cycle(id) => write!(f, "broken file: parents of {id} form a loop"),
            Self::NoCrs => f.write_str("the file's CRS is not known"),
            Self::ProjectCrs(name) => write!(f, "{name} is not a projected CRS in meters"),
        }
    }
}

impl std::error::Error for CityJsonError {}

/// What the file holds, in the file's own coordinates (transform applied).
#[derive(Debug, Clone)]
pub struct CityModel {
    /// From `metadata.referenceSystem`; may be compound (EPSG:7415). The caller
    /// sets it when the file has none. See [`CityModel::project_crs`].
    pub crs: Option<Crs>,
    /// Why a stated reference system gave no `crs`.
    pub crs_error: Option<String>,
    /// In the order of their `Building` (or orphan part) in the file.
    pub buildings: Vec<CityBuilding>,
    pub report: ReadReport,
    /// Lowest and highest corner of the solids.
    pub bounds: Option<([f64; 3], [f64; 3])>,
}

/// A `Building` or a `BuildingPart`.
#[derive(Debug, Clone, PartialEq)]
pub struct CityBuilding {
    pub id: String,
    pub attrs: Map<String, Value>,
    pub solids: Vec<CitySolid>,
    pub raw: Vec<RawGeometry>,
    /// All parts under a building, at any depth, in file order. A part has
    /// none. A part without solids is data of its building.
    pub parts: Vec<CityBuilding>,
}

/// A `Solid` of one shell, closed, with no degenerate face.
#[derive(Debug, Clone, PartialEq)]
pub struct CitySolid {
    pub lod: String,
    /// Each distinct corner once.
    pub positions: Vec<[f64; 3]>,
    /// The faces of the file, in its order.
    pub faces: Vec<CityFace>,
    /// The semantic surfaces of the file, `parent` and `children` as data.
    pub surfaces: Vec<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CityFace {
    /// Outer ring, then holes: indices into `positions`, as in the file.
    pub rings: Vec<Vec<usize>>,
    /// Index into [`CitySolid::surfaces`].
    pub surface: Option<usize>,
    /// Empty for a face to draw from its rings. [`CityModel::to_local`] fills
    /// it for a face that is not flat: draw these instead, as one group.
    pub triangles: Vec<[usize; 3]>,
}

/// A geometry that is not drawn, kept to be written back: the geometry object
/// (`type`, `lod`, `boundaries`, `semantics`) with its own vertices.
#[derive(Debug, Clone, PartialEq)]
pub struct RawGeometry {
    pub geometry: Value,
    pub vertices: Vec<[f64; 3]>,
}

/// What was not taken as it was.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReadReport {
    /// Ids of the buildings that are not in the model.
    pub skipped_buildings: Vec<(String, Skip)>,
    /// City objects of other types, by type.
    pub skipped_objects: BTreeMap<String, usize>,
    /// By geometry type; also `material`, `texture` and `address`, which are dropped.
    pub skipped_geometries: BTreeMap<String, usize>,
    /// Solids of LOD 1 to 3 kept raw, by the id of their object.
    pub raw_solids: Vec<(String, RawWhy)>,
    /// Parts without a building above them, taken as buildings.
    pub orphans: Vec<String>,
    /// Objects where `parents` and `children` disagree; `parents` was followed.
    pub mismatched: Vec<String>,
    /// Parts of parts, moved up to their building.
    pub flattened: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// Neither the building nor a part of it has a solid that can be drawn.
    NoSolid,
    /// A corner is beyond the project bound.
    OutOfProject,
    /// The CRS transform failed.
    Transform,
}

impl fmt::Display for Skip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoSolid => "no solid that can be drawn",
            Self::OutOfProject => "outside the project bound",
            Self::Transform => "coordinates cannot be transformed",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawWhy {
    InnerShells,
    /// A ring of under 3 corners.
    ShortRing,
    /// The val3dity code of the first problem [`val3d::check`] found.
    Invalid(u16),
    /// Over [`Limits::face_corners`] or too costly or too wide to check.
    TooComplex,
    /// A face that is not flat could not be split, or has no plane.
    Unsplittable,
}

impl fmt::Display for RawWhy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InnerShells => f.write_str("solid with inner shells"),
            Self::ShortRing => f.write_str("ring of under 3 corners"),
            Self::Invalid(code) => write!(f, "invalid solid (val3dity code {code})"),
            Self::TooComplex => f.write_str("solid too large to check"),
            Self::Unsplittable => f.write_str("face that cannot be made flat"),
        }
    }
}

/// Buildings in project-local meters.
#[derive(Debug, Clone)]
pub struct LocalCity {
    pub buildings: Vec<CityBuilding>,
    pub report: ReadReport,
}

// ------------------------------------------------------------------- parsing

#[derive(Default)]
struct Root {
    kind: Option<Value>,
    version: Option<Value>,
    has_transform: bool,
    transform: Value,
    metadata: Value,
    objects: Vec<(String, Value)>,
    vertices: Vec<[i64; 3]>,
}

/// The root object. `full` off: only `type`, `version` and whether there is a
/// `transform`, with nothing else kept.
struct Parse<'a> {
    full: bool,
    limits: &'a Limits,
    cancelled: &'a dyn Fn() -> bool,
    /// Why a visitor stopped, when it was not the JSON.
    stop: &'a Cell<Option<CityJsonError>>,
}

impl Parse<'_> {
    fn stop<E: serde::de::Error>(&self, why: CityJsonError) -> E {
        self.stop.set(Some(why));
        E::custom("stopped")
    }
}

impl<'de> DeserializeSeed<'de> for &Parse<'_> {
    type Value = Root;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Root, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for &Parse<'_> {
    type Value = Root;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a CityJSON object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Root, A::Error> {
        let mut root = Root::default();
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "type" => root.kind = Some(map.next_value()?),
                "version" => root.version = Some(map.next_value()?),
                "transform" => {
                    root.has_transform = true;
                    root.transform = map.next_value()?;
                }
                "metadata" if self.full => root.metadata = map.next_value()?,
                "CityObjects" if self.full => root.objects = map.next_value_seed(Objects(self))?,
                "vertices" if self.full => root.vertices = map.next_value_seed(Vertices(self))?,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(root)
    }
}

struct Objects<'a, 'b>(&'a Parse<'b>);

impl<'de> DeserializeSeed<'de> for Objects<'_, '_> {
    type Value = Vec<(String, Value)>;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Objects<'_, '_> {
    type Value = Vec<(String, Value)>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("the CityObjects object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut out = Vec::new();
        while let Some(id) = map.next_key::<String>()? {
            if out.len() >= self.0.limits.objects {
                return Err(self.0.stop(CityJsonError::TooLarge("city objects")));
            }
            if out.len().is_multiple_of(OBJECT_STEP) && (self.0.cancelled)() {
                return Err(self.0.stop(CityJsonError::Cancelled));
            }
            out.push((id, map.next_value()?));
        }
        Ok(out)
    }
}

struct Vertices<'a, 'b>(&'a Parse<'b>);

impl<'de> DeserializeSeed<'de> for Vertices<'_, '_> {
    type Value = Vec<[i64; 3]>;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Vertices<'_, '_> {
    type Value = Vec<[i64; 3]>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("the vertices array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut out = Vec::new();
        while let Some(v) = seq.next_element::<[i64; 3]>()? {
            if out.len() >= self.0.limits.vertices {
                return Err(self.0.stop(CityJsonError::TooLarge("vertices")));
            }
            if out.len().is_multiple_of(VERTEX_STEP) && (self.0.cancelled)() {
                return Err(self.0.stop(CityJsonError::Cancelled));
            }
            if v.iter().any(|c| !(-MAX_INT..=MAX_INT).contains(c)) {
                return Err(A::Error::custom("vertex coordinate too large"));
            }
            out.push(v);
        }
        Ok(out)
    }
}

/// One pass over `bytes`. `Sequence` when a `CityJSON` value is followed by more.
fn parse(
    bytes: &[u8],
    full: bool,
    limits: &Limits,
    cancelled: &dyn Fn() -> bool,
) -> Result<Root, CityJsonError> {
    let stop = Cell::new(None);
    let seed = Parse {
        full,
        limits,
        cancelled,
        stop: &stop,
    };
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let fail = |e: serde_json::Error| stop.take().unwrap_or(CityJsonError::Json(e.to_string()));
    let root = seed.deserialize(&mut de).map_err(fail)?;
    if let Err(e) = de.end() {
        return Err(if root.kind.as_ref().is_some_and(|k| k == "CityJSON") {
            CityJsonError::Sequence
        } else {
            CityJsonError::Json(e.to_string())
        });
    }
    Ok(root)
}

/// `value` as it is named in an error.
fn found(value: Option<&Value>) -> String {
    match value {
        None => "missing".into(),
        Some(Value::String(s)) => s.chars().take(40).collect(),
        Some(v) => v.to_string().chars().take(40).collect(),
    }
}

// ----------------------------------------------------------------------- CRS

/// The CRS of a `referenceSystem`, or why there is none.
fn reference_system(metadata: &Value) -> (Option<Crs>, Option<String>) {
    let Some(value) = metadata.get("referenceSystem").filter(|v| !v.is_null()) else {
        return (None, None);
    };
    let name = found(Some(value));
    let lower = value.as_str().unwrap_or("").trim().to_ascii_lowercase();
    // `.../def/crs/EPSG/0/7415` or `urn:ogc:def:crs:EPSG::7415`.
    let (authority, code) = if let Some((_, rest)) = lower.split_once("/def/crs/") {
        let mut p = rest.split('/');
        (p.next(), p.nth(1).filter(|_| p.next().is_none()))
    } else if let Some(rest) = lower.strip_prefix("urn:ogc:def:crs:") {
        let mut p = rest.split(':');
        (p.next(), p.nth(1).filter(|_| p.next().is_none()))
    } else {
        (None, None)
    };
    match (authority, code) {
        (Some("ogc"), Some("crs84")) => (Some(Crs::wgs84()), None),
        (Some("epsg"), Some(code)) => match code.parse::<u32>() {
            Ok(code) => match Crs::from_epsg(code) {
                Ok(crs) => (Some(crs), None),
                Err(e) => (None, Some(format!("{name}: {e}"))),
            },
            Err(_) => (None, Some(format!("unrecognized CRS name {name:?}"))),
        },
        _ => (None, Some(format!("unrecognized CRS name {name:?}"))),
    }
}

/// The horizontal part of a compound EPSG code: the `PROJCS` (or `GEOGCS`) of
/// its WKT, when that states its own code. `None` for any other code.
fn horizontal(code: u32) -> Option<Crs> {
    let wkt = Crs::epsg_wkt(code)?;
    if !wkt.starts_with("COMPD_CS") {
        return None;
    }
    let start = wkt.find("PROJCS[").or_else(|| wkt.find("GEOGCS["))?;
    let (mut depth, mut quoted) = (0u32, false);
    for (i, c) in wkt[start..].char_indices() {
        match c {
            '"' => quoted = !quoted,
            '[' if !quoted => depth += 1,
            ']' if !quoted => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    let part = Crs::from_wkt(&wkt[start..=start + i]).ok()?;
                    // Only a code from the table, never a converted WKT.
                    return part.epsg().map(|_| part);
                }
            }
            _ => {}
        }
    }
    None
}

impl CityModel {
    /// The CRS a project can take from this file: `crs`, or the horizontal part
    /// of a compound one, when it is projected in meters. `None`: the user picks.
    pub fn project_crs(&self) -> Option<Crs> {
        let crs = self.crs.as_ref()?;
        let flat = match crs.epsg().and_then(horizontal) {
            Some(part) => part,
            // A compound code whose horizontal part is unknown is not offered.
            None if crs
                .epsg()
                .and_then(Crs::epsg_wkt)
                .is_some_and(|w| w.starts_with("COMPD_CS")) =>
            {
                return None;
            }
            None => crs.clone(),
        };
        flat.is_projected_metric().then_some(flat)
    }
}

// ------------------------------------------------------------------- reading

pub fn read_cityjson(
    bytes: &[u8],
    cancelled: &dyn Fn() -> bool,
) -> Result<CityModel, CityJsonError> {
    read_with_limits(bytes, &Limits::default(), cancelled)
}

/// [`read_cityjson`] with other limits, for tests.
#[doc(hidden)]
pub fn read_with_limits(
    bytes: &[u8],
    limits: &Limits,
    cancelled: &dyn Fn() -> bool,
) -> Result<CityModel, CityJsonError> {
    if bytes.len() > limits.bytes {
        return Err(CityJsonError::TooLarge("bytes"));
    }
    let head = parse(bytes, false, limits, cancelled)?;
    if head.kind.as_ref().is_none_or(|k| k != "CityJSON") {
        return Err(CityJsonError::NotCityJson(found(head.kind.as_ref())));
    }
    if !matches!(
        head.version.as_ref().and_then(Value::as_str),
        Some("1.1" | "2.0")
    ) {
        return Err(CityJsonError::Version(found(head.version.as_ref())));
    }
    if !head.has_transform {
        return Err(CityJsonError::NoTransform);
    }
    let root = parse(bytes, true, limits, cancelled)?;
    let triple = |name: &str| -> Result<[f64; 3], CityJsonError> {
        root.transform
            .get(name)
            .and_then(Value::as_array)
            .filter(|a| a.len() == 3)
            .and_then(|a| Some([a[0].as_f64()?, a[1].as_f64()?, a[2].as_f64()?]))
            .ok_or_else(|| CityJsonError::Broken(format!("transform.{name} is not 3 numbers")))
    };
    let (scale, translate) = (triple("scale")?, triple("translate")?);
    if scale.contains(&0.0) {
        return Err(CityJsonError::Broken("transform.scale has a zero".into()));
    }
    let (crs, crs_error) = reference_system(&root.metadata);
    let mut reader = Reader {
        vertices: &root.vertices,
        scale,
        translate,
        limits,
        cancelled,
        report: ReadReport::default(),
        solids: 0,
    };
    let buildings = reader.buildings(root.objects)?;
    let report = reader.report;
    let mut bounds: Option<([f64; 3], [f64; 3])> = None;
    for p in buildings
        .iter()
        .flat_map(|b| std::iter::once(b).chain(&b.parts))
        .flat_map(|b| &b.solids)
        .flat_map(|s| &s.positions)
    {
        let (lo, hi) = bounds.get_or_insert((*p, *p));
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    Ok(CityModel {
        crs,
        crs_error,
        buildings,
        report,
        bounds,
    })
}

struct Reader<'a> {
    vertices: &'a [[i64; 3]],
    scale: [f64; 3],
    translate: [f64; 3],
    limits: &'a Limits,
    cancelled: &'a dyn Fn() -> bool,
    report: ReadReport,
    /// Geometries read, for `cancelled`.
    solids: usize,
}

/// The vertices one geometry uses, each distinct point once.
#[derive(Default)]
struct Local {
    at: HashMap<[i64; 3], usize>,
    ints: Vec<[i64; 3]>,
}

/// `boundaries` of `depth` nested arrays with its indices renumbered into `local`.
fn renumber(
    value: &Value,
    depth: u32,
    vertices: &[[i64; 3]],
    local: &mut Local,
) -> Result<Value, CityJsonError> {
    if depth == 0 {
        let v = value
            .as_u64()
            .and_then(|i| vertices.get(usize::try_from(i).ok()?))
            .ok_or_else(|| CityJsonError::Broken(format!("vertex index {}", found(Some(value)))))?;
        let next = local.ints.len();
        let at = *local.at.entry(*v).or_insert(next);
        if at == next {
            local.ints.push(*v);
        }
        return Ok(at.into());
    }
    let items = value
        .as_array()
        .ok_or_else(|| CityJsonError::Broken("boundaries of the wrong depth".into()))?;
    items
        .iter()
        .map(|v| renumber(v, depth - 1, vertices, local))
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Array)
}

/// `values` has one entry per item of `boundaries`, `nest` lists above the faces,
/// and every index points into `count` surfaces. Any level may be null.
fn check_values(
    values: &Value,
    boundaries: &Value,
    nest: u32,
    count: usize,
) -> Result<(), CityJsonError> {
    match (values, boundaries) {
        (Value::Null, _) => Ok(()),
        (Value::Array(a), Value::Array(b)) if nest > 0 && a.len() == b.len() => a
            .iter()
            .zip(b)
            .try_for_each(|(v, b)| check_values(v, b, nest - 1, count)),
        _ if nest > 0 => Err(CityJsonError::Broken(
            "semantic values do not match the faces".into(),
        )),
        (v, _) if v.as_u64().is_some_and(|i| i < count as u64) => Ok(()),
        (v, _) => Err(CityJsonError::Broken(format!(
            "semantic surface index {}",
            found(Some(v))
        ))),
    }
}

/// `semantics` as surfaces and `values`, checked against `boundaries`.
fn semantics<'a>(
    value: &'a Value,
    boundaries: &Value,
    nest: u32,
) -> Result<(&'a [Value], &'a Value), CityJsonError> {
    let broken = || CityJsonError::Broken("semantics without surfaces and values".into());
    let surfaces = value
        .get("surfaces")
        .and_then(Value::as_array)
        .filter(|s| s.iter().all(Value::is_object))
        .ok_or_else(broken)?;
    let values = value.get("values").ok_or_else(broken)?;
    check_values(values, boundaries, nest, surfaces.len())?;
    Ok((surfaces, values))
}

/// The surface of each of the `faces` faces of a one-shell solid.
fn face_surfaces(values: &Value, faces: usize) -> Result<Vec<Option<usize>>, CityJsonError> {
    let broken = || CityJsonError::Broken("semantic values do not match the faces".into());
    let shell = match values {
        Value::Null => &Value::Null,
        Value::Array(shells) if shells.len() == 1 => &shells[0],
        _ => return Err(broken()),
    };
    match shell {
        Value::Null => Ok(vec![None; faces]),
        Value::Array(a) if a.len() == faces => a
            .iter()
            .map(|v| match v {
                Value::Null => Ok(None),
                v => v.as_u64().map(|i| Some(i as usize)).ok_or_else(broken),
            })
            .collect(),
        _ => Err(broken()),
    }
}

/// Whether val3dity's ring, polygon and shell rules hold, planarity aside (a
/// face that is not flat is split later). `ints` are file integers.
fn validate(faces: &[CityFace], ints: &[[i64; 3]], limits: &Limits) -> Result<(), RawWhy> {
    let mut cost = 0u64;
    for f in faces {
        if f.rings.is_empty() || f.rings.iter().any(|r| r.len() < 3) {
            return Err(RawWhy::ShortRing);
        }
        let n: usize = f.rings.iter().map(Vec::len).sum();
        if n > limits.face_corners {
            return Err(RawWhy::TooComplex);
        }
        cost = cost.saturating_add((n as u64).pow(2));
    }
    if cost > SOLID_COST {
        return Err(RawWhy::TooComplex);
    }
    let grid: Vec<Vec<Vec<[i64; 3]>>> = faces
        .iter()
        .map(|f| {
            f.rings
                .iter()
                .map(|r| r.iter().map(|&i| ints[i]).collect())
                .collect()
        })
        .collect();
    // Scale 0: no distance from a plane is ever over the limit (203).
    match val3d::check(&grid, 0.0) {
        Err(val3d::TooLarge) => Err(RawWhy::TooComplex),
        Ok(issues) => issues
            .first()
            .map_or(Ok(()), |i| Err(RawWhy::Invalid(i.code))),
    }
}

impl Reader<'_> {
    fn count(map: &mut BTreeMap<String, usize>, kind: &str) {
        *map.entry(kind.to_owned()).or_default() += 1;
    }

    /// One geometry of the building or part `id`.
    fn geometry(
        &mut self,
        id: &str,
        g: &Value,
        solids: &mut Vec<CitySolid>,
        raw: &mut Vec<RawGeometry>,
    ) -> Result<(), CityJsonError> {
        if self.solids.is_multiple_of(OBJECT_STEP) && (self.cancelled)() {
            return Err(CityJsonError::Cancelled);
        }
        self.solids += 1;
        let kind = g.get("type").and_then(Value::as_str).unwrap_or("unknown");
        let depth = match kind {
            "Solid" => 4,
            "MultiSurface" | "CompositeSurface" => 3,
            _ => {
                Self::count(&mut self.report.skipped_geometries, kind);
                return Ok(());
            }
        };
        for dropped in ["material", "texture"] {
            if g.get(dropped).is_some() {
                Self::count(&mut self.report.skipped_geometries, dropped);
            }
        }
        // Old files write the LOD as a number.
        let lod = match g.get("lod") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        let mut local = Local::default();
        let boundaries = renumber(
            g.get("boundaries").unwrap_or(&Value::Null),
            depth,
            self.vertices,
            &mut local,
        )?;
        let sem = match g.get("semantics").filter(|s| !s.is_null()) {
            Some(s) => Some(semantics(s, &boundaries, depth - 2)?),
            None => None,
        };
        let positions = local
            .ints
            .iter()
            .map(|v| {
                let p = [0, 1, 2].map(|k| v[k] as f64 * self.scale[k] + self.translate[k]);
                p.iter()
                    .all(|c| c.is_finite())
                    .then_some(p)
                    .ok_or_else(|| CityJsonError::Broken("coordinate is not finite".into()))
            })
            .collect::<Result<Vec<_>, _>>()?;

        let drawn = kind == "Solid" && matches!(lod.split('.').next(), Some("1" | "2" | "3"));
        if drawn {
            let shells = boundaries.as_array().map_or(&[][..], Vec::as_slice);
            let why = if let [shell] = shells {
                let index = |v: &Value| v.as_u64().unwrap_or(0) as usize;
                let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
                let mut faces: Vec<CityFace> = list(shell)
                    .iter()
                    .map(|face| CityFace {
                        rings: list(face)
                            .iter()
                            .map(|r| list(r).iter().map(index).collect())
                            .collect(),
                        surface: None,
                        triangles: Vec::new(),
                    })
                    .collect();
                if let Some((_, values)) = sem {
                    let of = face_surfaces(values, faces.len())?;
                    for (f, s) in faces.iter_mut().zip(of) {
                        f.surface = s;
                    }
                }
                // With the signs of the scale, so a mirroring transform turns
                // the rings as it does in the world.
                let signed: Vec<[i64; 3]> = local
                    .ints
                    .iter()
                    .map(|v| [0, 1, 2].map(|k| v[k] * self.scale[k].signum() as i64))
                    .collect();
                match validate(&faces, &signed, self.limits) {
                    Ok(()) => {
                        let surfaces = sem.map_or(&[][..], |(s, _)| s);
                        solids.push(CitySolid {
                            lod,
                            positions,
                            faces,
                            surfaces: surfaces
                                .iter()
                                .filter_map(|s| s.as_object().cloned())
                                .collect(),
                        });
                        return Ok(());
                    }
                    Err(why) => why,
                }
            } else {
                RawWhy::InnerShells
            };
            self.report.raw_solids.push((id.to_owned(), why));
        }
        let mut geometry = Map::new();
        geometry.insert("type".into(), kind.into());
        geometry.insert("lod".into(), lod.into());
        geometry.insert("boundaries".into(), boundaries);
        if let Some(s) = g.get("semantics").filter(|s| !s.is_null()) {
            geometry.insert("semantics".into(), s.clone());
        }
        raw.push(RawGeometry {
            geometry: geometry.into(),
            vertices: positions,
        });
        Ok(())
    }

    fn object(&mut self, id: String, mut value: Value) -> Result<CityBuilding, CityJsonError> {
        let attrs = match value.get_mut("attributes").map(Value::take) {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(m)) => m,
            Some(_) => {
                return Err(CityJsonError::Broken(format!(
                    "attributes of {id} are not an object"
                )));
            }
        };
        if value.get("address").is_some() {
            Self::count(&mut self.report.skipped_geometries, "address");
        }
        let (mut solids, mut raw) = (Vec::new(), Vec::new());
        match value.get("geometry") {
            None | Some(Value::Null) => {}
            Some(Value::Array(list)) => {
                for g in list {
                    self.geometry(&id, g, &mut solids, &mut raw)?;
                }
            }
            Some(_) => {
                return Err(CityJsonError::Broken(format!(
                    "geometry of {id} is not a list"
                )));
            }
        }
        Ok(CityBuilding {
            id,
            attrs,
            solids,
            raw,
            parts: Vec::new(),
        })
    }

    fn buildings(
        &mut self,
        objects: Vec<(String, Value)>,
    ) -> Result<Vec<CityBuilding>, CityJsonError> {
        let mut index = HashMap::with_capacity(objects.len());
        for (i, (id, value)) in objects.iter().enumerate() {
            if index.insert(id.as_str(), i).is_some() {
                return Err(CityJsonError::Broken(format!("two city objects {id}")));
            }
            if !value.is_object() {
                return Err(CityJsonError::Broken(format!("{id} is not an object")));
            }
        }
        let kind = |i: usize| objects[i].1.get("type").and_then(Value::as_str);
        let links = |i: usize, name: &str| -> Vec<&str> {
            let list = objects[i].1.get(name).and_then(Value::as_array);
            list.into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect()
        };
        let parents: Vec<Vec<usize>> = (0..objects.len())
            .map(|i| {
                links(i, "parents")
                    .iter()
                    .filter_map(|p| index.get(p).copied())
                    .collect()
            })
            .collect();

        // Parents must not loop: a walk with its own stack, 1 = on the path.
        let mut state = vec![0u8; objects.len()];
        for start in 0..objects.len() {
            let mut stack = vec![(start, 0)];
            while let Some((i, next)) = stack.pop() {
                if next == 0 {
                    if state[i] == 2 {
                        continue;
                    }
                    state[i] = 1;
                }
                if let Some(&p) = parents[i].get(next) {
                    stack.push((i, next + 1));
                    match state[p] {
                        0 => stack.push((p, 0)),
                        1 => return Err(CityJsonError::Cycle(objects[p].0.clone())),
                        _ => {}
                    }
                } else {
                    state[i] = 2;
                }
            }
        }

        // `parents` and `children` that disagree.
        let children: Vec<HashSet<&str>> = (0..objects.len())
            .map(|i| links(i, "children").into_iter().collect())
            .collect();
        let mut mismatched = BTreeSet::new();
        let mut declared: HashSet<(usize, usize)> = HashSet::new();
        for (i, list) in parents.iter().enumerate() {
            let part = kind(i) == Some("BuildingPart");
            if part && list.len() != links(i, "parents").len() {
                mismatched.insert(i);
            }
            for &p in list {
                declared.insert((p, i));
                if part && !children[p].contains(objects[i].0.as_str()) {
                    mismatched.insert(i);
                }
            }
        }
        // Only what buildings list: a group of another type need not be named back.
        let built = |i: usize| matches!(kind(i), Some("Building" | "BuildingPart"));
        for (i, list) in children.iter().enumerate().filter(|(i, _)| built(*i)) {
            for c in list {
                if index.get(c).is_none_or(|&c| !declared.contains(&(i, c))) {
                    mismatched.insert(i);
                }
            }
        }
        self.report.mismatched = mismatched.iter().map(|&i| objects[i].0.clone()).collect();

        // The building each part belongs to: the first `Building` up its first
        // parents, else the highest part on the way. Remembered, so that a long
        // chain is walked once; `Some(None)`: neither at or above that object.
        let is_part = |i: usize| kind(i) == Some("BuildingPart");
        let mut top: Vec<Option<Option<usize>>> = vec![None; objects.len()];
        for start in 0..objects.len() {
            if !is_part(start) {
                continue;
            }
            let mut path = Vec::new();
            let mut at = start;
            let above = loop {
                if let Some(t) = top[at] {
                    break t;
                }
                if kind(at) == Some("Building") {
                    break Some(at);
                }
                path.push(at);
                match parents[at].first() {
                    Some(&p) => at = p,
                    None => break None,
                }
            };
            // From the top down: what is above the highest part has none, so
            // that other parts below it are not taken for its parts.
            let mut above = above;
            for &i in path.iter().rev() {
                above = above.or(is_part(i).then_some(i));
                top[i] = Some(above);
            }
        }
        let top: Vec<Option<usize>> = top.into_iter().map(Option::flatten).collect();
        // Parts of parts: those whose direct parent is a part.
        self.report.flattened = (0..objects.len())
            .filter(|&i| is_part(i) && parents[i].first().is_some_and(|&p| is_part(p)))
            .count();
        let kinds: Vec<Option<String>> = (0..objects.len())
            .map(|i| kind(i).map(str::to_owned))
            .collect();
        drop(index);
        drop(children);

        // Buildings in file order, each with its parts in file order.
        let mut place = vec![usize::MAX; objects.len()];
        let mut heads = Vec::new();
        for (i, k) in kinds.iter().enumerate() {
            let orphan = k.as_deref() == Some("BuildingPart") && top[i] == Some(i);
            if k.as_deref() == Some("Building") || orphan {
                place[i] = heads.len();
                heads.push(i);
                if orphan {
                    self.report.orphans.push(objects[i].0.clone());
                }
            }
        }
        let mut main: Vec<Option<CityBuilding>> = heads.iter().map(|_| None).collect();
        let mut parts: Vec<Vec<CityBuilding>> = heads.iter().map(|_| Vec::new()).collect();
        for (i, (id, value)) in objects.into_iter().enumerate() {
            match kinds[i].as_deref() {
                Some("Building" | "BuildingPart") => {}
                other => {
                    Self::count(&mut self.report.skipped_objects, other.unwrap_or("unknown"));
                    continue;
                }
            }
            let object = self.object(id, value)?;
            if place[i] != usize::MAX {
                main[place[i]] = Some(object);
            } else if let Some(t) = top[i] {
                parts[place[t]].push(object);
            }
        }
        let mut out = Vec::new();
        for (b, p) in main.into_iter().zip(parts) {
            let Some(mut b) = b else { continue };
            b.parts = p;
            if b.solids.is_empty() && b.parts.iter().all(|p| p.solids.is_empty()) {
                self.report.skipped_buildings.push((b.id, Skip::NoSolid));
            } else {
                out.push(b);
            }
        }
        Ok(out)
    }
}

// ------------------------------------------------------------------- placing

impl CityModel {
    /// The model in meters from `origin`, in the project CRS `crs`. x and y are
    /// transformed (not at all when `crs` is the file's horizontal CRS), z is
    /// only moved, never datum-converted. A building with a corner beyond the
    /// project bound is left out and reported. Faces the kernel would refuse as
    /// not flat get `triangles`.
    pub fn to_local(
        self,
        crs: &Crs,
        origin: &ProjectOrigin,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<LocalCity, CityJsonError> {
        let from = self.crs.as_ref().ok_or(CityJsonError::NoCrs)?;
        if !crs.is_projected_metric() {
            return Err(CityJsonError::ProjectCrs(crs.name().to_owned()));
        }
        let flat = from.epsg().and_then(horizontal);
        let code = flat.as_ref().unwrap_or(from).epsg();
        let same = code.is_some() && code == crs.epsg();
        let transformer = (!same).then(|| Transformer::new(from, crs));
        let mut report = self.report;
        let mut buildings = Vec::with_capacity(self.buildings.len());
        for (n, mut b) in self.buildings.into_iter().enumerate() {
            if n.is_multiple_of(256) && cancelled() {
                return Err(CityJsonError::Cancelled);
            }
            match place(&mut b, transformer.as_ref(), origin.origin) {
                Err(why) => report.skipped_buildings.push((b.id, why)),
                Ok(()) => {
                    let own = (&b.id, &mut b.solids, &mut b.raw);
                    let parts = b
                        .parts
                        .iter_mut()
                        .map(|p| (&p.id, &mut p.solids, &mut p.raw));
                    for (id, solids, raw) in std::iter::once(own).chain(parts) {
                        let mut kept = Vec::with_capacity(solids.len());
                        for mut s in solids.drain(..) {
                            if cancelled() {
                                return Err(CityJsonError::Cancelled);
                            }
                            if split(&mut s) {
                                kept.push(s);
                            } else {
                                report.raw_solids.push((id.clone(), RawWhy::Unsplittable));
                                raw.push(s.into_raw());
                            }
                        }
                        *solids = kept;
                    }
                    if b.solids.is_empty() && b.parts.iter().all(|p| p.solids.is_empty()) {
                        report.skipped_buildings.push((b.id, Skip::NoSolid));
                    } else {
                        buildings.push(b);
                    }
                }
            }
        }
        Ok(LocalCity { buildings, report })
    }
}

/// Moves every vertex of `b` and its parts.
fn place(
    b: &mut CityBuilding,
    transformer: Option<&Transformer>,
    origin: [f64; 3],
) -> Result<(), Skip> {
    let lists = std::iter::once((&mut b.solids, &mut b.raw))
        .chain(b.parts.iter_mut().map(|p| (&mut p.solids, &mut p.raw)))
        .flat_map(|(solids, raw)| {
            solids
                .iter_mut()
                .map(|s| &mut s.positions)
                .chain(raw.iter_mut().map(|r| &mut r.vertices))
        });
    for points in lists {
        if let Some(t) = transformer {
            let mut xy: Vec<[f64; 2]> = points.iter().map(|p| [p[0], p[1]]).collect();
            t.transform(&mut xy).map_err(|_| Skip::Transform)?;
            for (p, q) in points.iter_mut().zip(xy) {
                (p[0], p[1]) = (q[0], q[1]);
            }
        }
        for p in points.iter_mut() {
            *p = [0, 1, 2].map(|k| p[k] - origin[k]);
            check_local(*p).map_err(|_| Skip::OutOfProject)?;
        }
    }
    Ok(())
}

/// Gives `triangles` to every face that is farther than [`IMPORT_PLANE_DIST`]
/// from its plane. `false`: a face has no plane, or cannot be split into sound
/// triangles that keep the shell as it is.
fn split(solid: &mut CitySolid) -> bool {
    let point = |i: usize| {
        let p = solid.positions[i];
        Point3::new(p[0], p[1], p[2])
    };
    // Directed edges of what will be drawn, each at most once: a diagonal along
    // an edge elsewhere would give that edge a third face.
    let mut edges = HashSet::new();
    for face in &mut solid.faces {
        let rings: Vec<Vec<Point3>> = face
            .rings
            .iter()
            .map(|r| r.iter().map(|&i| point(i)).collect())
            .collect();
        let Ok(plane) = Plane::from_polygon(&rings[0]) else {
            return false;
        };
        let flat = rings
            .iter()
            .flatten()
            .all(|&p| plane.signed_distance(p).abs() <= IMPORT_PLANE_DIST);
        if flat {
            for r in &face.rings {
                for k in 0..r.len() {
                    if !edges.insert((r[k], r[(k + 1) % r.len()])) {
                        return false;
                    }
                }
            }
            continue;
        }
        let Ok(triangles) = triangulate_face(&rings[0], &rings[1..], plane.normal()) else {
            return false;
        };
        let corners = face.rings.concat();
        if triangles.len() + 2 != corners.len() + 2 * (rings.len() - 1) {
            return false;
        }
        // The triangles' outline must be the face's rings, edge for edge.
        let mut open = HashSet::new();
        for t in &triangles {
            let t = t.map(|k| corners[k]);
            if Plane::from_polygon(&t.map(point)).is_err() {
                return false;
            }
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                if !edges.insert((a, b)) {
                    return false;
                }
                if !open.remove(&(b, a)) {
                    open.insert((a, b));
                }
            }
            face.triangles.push(t);
        }
        let ring_edges = face
            .rings
            .iter()
            .flat_map(|r| (0..r.len()).map(move |k| (r[k], r[(k + 1) % r.len()])));
        let mut n = 0;
        for e in ring_edges {
            if !open.contains(&e) {
                return false;
            }
            n += 1;
        }
        if n != open.len() {
            return false;
        }
    }
    true
}

impl CitySolid {
    /// The solid as a geometry to keep and write back, for one the kernel
    /// refuses. `triangles` are dropped: the faces of the file are written.
    pub fn into_raw(self) -> RawGeometry {
        let surface = |f: &CityFace| f.surface.map_or(Value::Null, Value::from);
        let mut geometry = Map::new();
        geometry.insert("type".into(), "Solid".into());
        geometry.insert("lod".into(), self.lod.into());
        let shell: Vec<Value> = self
            .faces
            .iter()
            .map(|f| serde_json::json!(f.rings))
            .collect();
        geometry.insert("boundaries".into(), Value::Array(vec![shell.into()]));
        if !self.surfaces.is_empty() {
            let values: Vec<Value> = self.faces.iter().map(surface).collect();
            geometry.insert(
                "semantics".into(),
                serde_json::json!({ "surfaces": self.surfaces, "values": [values] }),
            );
        }
        RawGeometry {
            geometry: geometry.into(),
            vertices: self.positions,
        }
    }
}
