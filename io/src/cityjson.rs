//! CityJSON 2.0 export, LOD1 and LOD2. One `Solid` per visible Hew solid; see `io/SPEC.md`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use kernel::{AttrTarget, AttrValue, Document, EntityRef, NodeId, Object, Transform};
use serde_json::{Map, Value, json};
use wangungis_geo::{Crs, Transformer};
use wangungis_lod::{RoofKind, Surface, classify, lod_of};
use wangungis_scene::NS;
use wangungis_scene::project::{Project, TileKey, node_visible};

use crate::ExportError;

/// Vertex grid of the file: 1 mm.
const SCALE: f64 = 0.001;
/// Largest distance (grid units, so mm) of a face vertex from its outer ring's plane.
/// val3dity's own limit is 1 cm.
const PLANAR_TOL: f64 = 1.0;
/// Largest grid coordinate: far inside `i64` and exact in `f64`.
const MAX_GRID: f64 = 1e13;
/// Largest |coordinate| (m) accepted, before and after reprojection.
const MAX_COORD_M: f64 = 1e9;

/// What an export wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CityJsonReport {
    /// CityObjects written.
    pub objects: usize,
    /// Solids left out: open shells, several shells, or geometry that collapsed on the 1 mm grid.
    pub skipped: usize,
}

type Ring = Vec<[f64; 3]>;

/// One Hew solid in project-CRS coordinates: faces, each as outer ring then holes.
struct Raw {
    tile: TileKey,
    index: usize,
    faces: Vec<Vec<Ring>>,
    attrs: BTreeMap<String, AttrValue>,
}

/// Same walk as the OBJ writer: visible top-level nodes, their world objects and
/// instance members (with pose).
fn collect(project: &Project) -> (Vec<Raw>, usize) {
    let mut out = Vec::new();
    let mut skipped = 0;
    let o = project.origin.map_or([0.0; 3], |o| o.origin);
    for (key, doc) in &project.tiles {
        let closed = doc.session_closed();
        let doc: &Document = &closed;
        let c = key.center();
        let base = [o[0] + c[0], o[1] + c[1], o[2] + c[2]];
        let mut index = 0;
        let mut add = |obj: &Object, pose: Option<&Transform>, chain: &[EntityRef]| {
            let n = index;
            index += 1;
            match faces_of(obj, pose, base) {
                Some(faces) => out.push(Raw {
                    tile: *key,
                    index: n,
                    faces,
                    attrs: wg_attrs(doc, chain),
                }),
                None => skipped += 1,
            }
        };
        for node in doc.top_level_nodes() {
            if !node_visible(doc, node) {
                continue;
            }
            let entity = match node {
                NodeId::Object(i) => EntityRef::Object(i),
                NodeId::Group(i) => EntityRef::Group(i),
                NodeId::Instance(i) => EntityRef::Instance(i),
            };
            for id in doc.leaf_objects_under(node) {
                if node_visible(doc, NodeId::Object(id))
                    && let Some(obj) = doc.object(id)
                {
                    add(obj, None, &[EntityRef::Object(id), entity.clone()]);
                }
            }
            for inst in doc.leaf_instances_under(node) {
                let (Some(def), Some(pose)) = (doc.instance_def(inst), doc.instance_pose(inst))
                else {
                    continue;
                };
                if !node_visible(doc, NodeId::Instance(inst)) {
                    continue;
                }
                let shown = doc.expanded_def_placements_shown(def);
                for ((member, local), shown) in
                    doc.expanded_def_placements(def).into_iter().zip(shown)
                {
                    if shown && let Some(obj) = doc.object(member) {
                        add(
                            obj,
                            Some(&local.then(&pose)),
                            &[
                                EntityRef::Object(member),
                                EntityRef::Instance(inst),
                                entity.clone(),
                            ],
                        );
                    }
                }
            }
        }
    }
    (out, skipped)
}

/// The `wangungis` attributes of the first of `entities` that has any.
fn wg_attrs(doc: &Document, entities: &[EntityRef]) -> BTreeMap<String, AttrValue> {
    for e in entities {
        if let Ok(Some(dict)) = doc.attr_get(&AttrTarget::Entity(e.clone()))
            && let Some(ns) = dict.get(NS)
            && !ns.is_empty()
        {
            return ns.clone();
        }
    }
    BTreeMap::new()
}

/// Face loops of a closed single-shell object, placed. `None`: not a solid we write.
fn faces_of(obj: &Object, pose: Option<&Transform>, base: [f64; 3]) -> Option<Vec<Vec<Ring>>> {
    if obj.watertight() != kernel::WatertightState::Watertight || obj.shells().len() != 1 {
        return None;
    }
    // A mirroring pose turns the loops inside out unless the order flips.
    let mirrored = pose.is_some_and(|t| t.determinant() < 0.0);
    let ring = |l| {
        let mut r: Ring = obj
            .loop_positions(l)
            .map(|p| {
                let q = pose.map_or(p, |t| t.apply_point(p));
                [q.x + base[0], q.y + base[1], q.z + base[2]]
            })
            .collect();
        if mirrored {
            r.reverse();
        }
        r
    };
    Some(
        obj.faces()
            .values()
            .map(|f| {
                std::iter::once(f.outer_loop)
                    .chain(f.inner_loops.iter().copied())
                    .map(ring)
                    .collect()
            })
            .collect(),
    )
}

/// A solid on the 1 mm grid: faces of rings of integer vertices.
struct Quant {
    faces: Vec<Vec<Vec<[i64; 3]>>>,
}

fn quantize(faces: &[Vec<Ring>], translate: [f64; 3]) -> Option<Quant> {
    let mut out = Vec::with_capacity(faces.len());
    for face in faces {
        let mut rings: Vec<Vec<[i64; 3]>> = Vec::with_capacity(face.len());
        let mut in_face = BTreeSet::new();
        for ring in face {
            let mut r: Vec<[i64; 3]> = Vec::with_capacity(ring.len());
            for p in ring {
                let mut q = [0i64; 3];
                for k in 0..3 {
                    let c = ((p[k] - translate[k]) / SCALE).round();
                    // No saturating cast: a vertex off the grid refuses the solid.
                    if !c.is_finite() || c.abs() > MAX_GRID {
                        return None;
                    }
                    q[k] = c as i64;
                }
                if r.last() != Some(&q) {
                    r.push(q);
                }
            }
            if r.len() > 1 && r.first() == r.last() {
                r.pop();
            }
            if r.len() < 3 || normal(&r) == [0; 3] {
                return None;
            }
            // A ring that touches itself, or a hole that touches another ring.
            let mut own = BTreeSet::new();
            for p in &r {
                if !own.insert(*p) || in_face.contains(p) {
                    return None;
                }
            }
            in_face.extend(own);
            rings.push(r);
        }
        if !face_ok(&rings) {
            return None;
        }
        out.push(rings);
    }
    // Outward orientation: the signed volume must be positive.
    (volume6(&out) > 0).then_some(Quant { faces: out })
}

/// Holes run against the outer ring, and the face is flat to [`PLANAR_TOL`].
fn face_ok(rings: &[Vec<[i64; 3]>]) -> bool {
    let n = normal(&rings[0]);
    let nf = n.map(|c| c as f64);
    let len = nf.iter().map(|c| c * c).sum::<f64>().sqrt();
    for hole in &rings[1..] {
        let h = normal(hole).map(|c| c as f64);
        if h[0] * nf[0] + h[1] * nf[1] + h[2] * nf[2] >= 0.0 {
            return false;
        }
    }
    let p0 = rings[0][0];
    rings.iter().flatten().all(|&p| {
        let d = sub(p, p0);
        let dist = (d[0] as f64 * nf[0] + d[1] as f64 * nf[1] + d[2] as f64 * nf[2]) / len;
        dist.abs() <= PLANAR_TOL
    })
}

fn sub(a: [i64; 3], b: [i64; 3]) -> [i128; 3] {
    [0, 1, 2].map(|k| i128::from(a[k]) - i128::from(b[k]))
}

fn cross(a: [i128; 3], b: [i128; 3]) -> [i128; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Newell normal (twice the area vector) of a ring, exact.
fn normal(r: &[[i64; 3]]) -> [i128; 3] {
    let mut n = [0i128; 3];
    for k in 0..r.len() {
        let c = cross(sub(r[k], r[0]), sub(r[(k + 1) % r.len()], r[0]));
        for (s, v) in n.iter_mut().zip(c) {
            *s += v;
        }
    }
    n
}

/// Six times the signed volume, exact, in mm^3. Hole rings run the other way
/// and so subtract.
fn volume6(faces: &[Vec<Vec<[i64; 3]>>]) -> i128 {
    let Some(&origin) = faces.first().and_then(|f| f[0].first()) else {
        return 0;
    };
    let mut v = 0;
    for ring in faces.iter().flatten() {
        let p0 = sub(ring[0], origin);
        for k in 1..ring.len() - 1 {
            let (a, b) = (sub(ring[k], origin), sub(ring[k + 1], origin));
            let c = cross(a, b);
            v += p0[0] * c[0] + p0[1] * c[1] + p0[2] * c[2];
        }
    }
    v
}

/// The surface kind of a ring from its exact normal; `None` for a zero normal.
fn surface(ring: &[[i64; 3]]) -> Option<Surface> {
    classify(normal(ring).map(|c| c as f64))
}

fn attr_json(v: &AttrValue) -> Value {
    match v {
        AttrValue::Null => Value::Null,
        AttrValue::Bool(b) => json!(b),
        AttrValue::Int(i) => json!(i),
        AttrValue::Float(f) => serde_json::Number::from_f64(*f).map_or(Value::Null, Value::Number),
        AttrValue::Text(s) => json!(s),
        AttrValue::List(l) => Value::Array(l.iter().map(attr_json).collect()),
        AttrValue::Map(m) => {
            Value::Object(m.iter().map(|(k, v)| (k.clone(), attr_json(v))).collect())
        }
    }
}

fn is_building(attrs: &BTreeMap<String, AttrValue>) -> bool {
    matches!(attrs.get("class"), Some(AttrValue::Text(c)) if c == "Building")
}

/// `{name: value}` for the CityObject; `lod`, `class`, `id` stay out.
fn attributes(attrs: &BTreeMap<String, AttrValue>, building: bool) -> Map<String, Value> {
    let mut out = Map::new();
    for (k, v) in attrs {
        if let Some(name) = k.strip_prefix("attr.") {
            out.insert(name.to_owned(), attr_json(v));
        }
    }
    if let Some(h) = attrs.get("height_m") {
        let h = attr_json(h);
        if !building {
            out.insert("height_m".to_owned(), h);
        } else if h.is_number() {
            out.insert("measuredHeight".to_owned(), h);
        }
    }
    out
}

fn unique(used: &mut BTreeSet<String>, base: String) -> String {
    let mut key = base.clone();
    let mut n = 2;
    while !used.insert(key.clone()) {
        key = format!("{base}-{n}");
        n += 1;
    }
    key
}

/// `project` as CityJSON 2.0. `target`: a projected, metric CRS with an EPSG code,
/// to write in instead of the project's; needs a project origin.
pub fn export_cityjson(project: &Project, target: Option<&Crs>) -> Result<Vec<u8>, ExportError> {
    export_cityjson_report(project, target).map(|(bytes, _)| bytes)
}

/// [`export_cityjson`] and what it left out.
pub fn export_cityjson_report(
    project: &Project,
    target: Option<&Crs>,
) -> Result<(Vec<u8>, CityJsonReport), ExportError> {
    let crs_err = |e: &dyn std::fmt::Display| ExportError::Crs(e.to_string());
    let mut epsg = project.origin.map(|o| o.epsg);
    let mut transformer = None;
    if let Some(target) = target {
        let origin = project.origin.ok_or(ExportError::NoProjectCrs)?;
        let code = target
            .epsg()
            .filter(|_| target.is_projected_metric())
            .ok_or_else(|| ExportError::Crs("target must be a projected metric EPSG CRS".into()))?;
        if code != origin.epsg {
            let from = Crs::from_epsg(origin.epsg).map_err(|e| crs_err(&e))?;
            transformer = Some(Transformer::new(&from, target));
        }
        epsg = Some(code);
    }

    let (mut raw, mut skipped) = collect(project);
    if raw.is_empty() {
        return Err(if skipped > 0 {
            ExportError::Degenerate
        } else {
            ExportError::NothingToExport
        });
    }
    if let Some(t) = &transformer {
        for ring in raw.iter_mut().flat_map(|r| r.faces.iter_mut().flatten()) {
            let mut xy: Vec<[f64; 2]> = ring.iter().map(|p| [p[0], p[1]]).collect();
            t.transform(&mut xy).map_err(|e| crs_err(&e))?;
            for (p, q) in ring.iter_mut().zip(xy) {
                p[0] = q[0];
                p[1] = q[1];
            }
        }
    }

    let sane = |c: f64| c.is_finite() && c.abs() <= MAX_COORD_M;
    if !raw
        .iter()
        .flat_map(|r| r.faces.iter().flatten().flatten())
        .all(|p| p.iter().all(|&c| sane(c)))
        || !project
            .origin
            .is_none_or(|o| o.origin.iter().all(|&c| sane(c)))
    {
        return Err(ExportError::BadCoordinate);
    }

    let translate = match (project.origin, &transformer) {
        (Some(o), Some(t)) => {
            let mut xy = [[o.origin[0], o.origin[1]]];
            t.transform(&mut xy).map_err(|e| crs_err(&e))?;
            if !sane(xy[0][0]) || !sane(xy[0][1]) {
                return Err(ExportError::BadCoordinate);
            }
            [xy[0][0].round(), xy[0][1].round(), o.origin[2]]
        }
        (Some(o), None) => o.origin,
        (None, _) => {
            let mut lo = [f64::INFINITY; 3];
            for p in raw.iter().flat_map(|r| r.faces.iter().flatten().flatten()) {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                }
            }
            lo.map(f64::round)
        }
    };

    let mut vertices: Vec<[i64; 3]> = Vec::new();
    let mut index: HashMap<[i64; 3], usize> = HashMap::new();
    let mut used = BTreeSet::new();
    let mut objects = Map::new();
    for r in &raw {
        let Some(q) = quantize(&r.faces, translate) else {
            skipped += 1;
            continue;
        };
        let building = is_building(&r.attrs);
        let Some(kinds_of_faces) = q
            .faces
            .iter()
            .map(|face| surface(&face[0]))
            .collect::<Option<Vec<Surface>>>()
        else {
            skipped += 1;
            continue;
        };
        let mut boundaries = Vec::with_capacity(q.faces.len());
        for face in &q.faces {
            let rings: Vec<Vec<usize>> = face
                .iter()
                .map(|ring| {
                    ring.iter()
                        .map(|p| {
                            *index.entry(*p).or_insert_with(|| {
                                vertices.push(*p);
                                vertices.len() - 1
                            })
                        })
                        .collect()
                })
                .collect();
            boundaries.push(rings);
        }
        let roof = match r.attrs.get("roof") {
            Some(AttrValue::Text(t)) => Some(t.as_str()),
            _ => None,
        };
        let explicit = match r.attrs.get("lod") {
            Some(AttrValue::Int(i)) => Some(*i),
            _ => None,
        };
        let lod = lod_of(explicit, roof).to_string();
        let mut geometry = json!({"type": "Solid", "lod": lod, "boundaries": [boundaries]});
        if building {
            // Only the kinds in use, in fixed order, so every listed surface is used.
            let kinds: BTreeSet<Surface> = kinds_of_faces.iter().copied().collect();
            let kinds: Vec<Surface> = kinds.into_iter().collect();
            let surfaces: Vec<Value> = kinds
                .iter()
                .map(|k| json!({"type": k.cityjson_type()}))
                .collect();
            let values: Vec<usize> = kinds_of_faces
                .iter()
                .map(|v| kinds.iter().position(|k| k == v).unwrap_or(0))
                .collect();
            geometry["semantics"] = json!({"surfaces": surfaces, "values": [values]});
        }
        let base = match r.attrs.get("id") {
            Some(AttrValue::Text(s)) if !s.is_empty() => s.clone(),
            Some(AttrValue::Int(i)) => i.to_string(),
            _ => format!("wg-{}-{}-{}", r.tile.i, r.tile.j, r.index),
        };
        let mut object = json!({
            "type": if building { "Building" } else { "GenericCityObject" },
            "geometry": [geometry],
        });
        let mut attrs = attributes(&r.attrs, building);
        if building && let Some(kind) = roof.and_then(RoofKind::parse) {
            attrs.insert("roofType".to_owned(), json!(kind.citygml_roof_type()));
        }
        if !attrs.is_empty() {
            object["attributes"] = Value::Object(attrs);
        }
        objects.insert(unique(&mut used, base), object);
    }
    if objects.is_empty() {
        return Err(ExportError::Degenerate);
    }

    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for v in &vertices {
        for k in 0..3 {
            let x = translate[k] + v[k] as f64 * SCALE;
            lo[k] = lo[k].min(x);
            hi[k] = hi[k].max(x);
        }
    }
    // Rounded outward, so the box always holds every vertex.
    let extent: Vec<f64> = lo
        .iter()
        .map(|x| (x * 1e4).floor() / 1e4)
        .chain(hi.iter().map(|x| (x * 1e4).ceil() / 1e4))
        .collect();
    let mut metadata = json!({"geographicalExtent": extent});
    if let Some(code) = epsg {
        metadata["referenceSystem"] =
            json!(format!("https://www.opengis.net/def/crs/EPSG/0/{code}"));
    }
    let count = objects.len();
    let doc = json!({
        "type": "CityJSON",
        "version": "2.0",
        "transform": {"scale": [SCALE, SCALE, SCALE], "translate": translate},
        "metadata": metadata,
        "CityObjects": objects,
        "vertices": vertices,
    });
    let bytes = serde_json::to_vec(&doc).map_err(|e| crs_err(&e))?;
    Ok((
        bytes,
        CityJsonReport {
            objects: count,
            skipped,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(n: [i64; 3]) -> Option<Surface> {
        classify(n.map(|c| c as f64))
    }

    #[test]
    fn a_ring_without_area_has_no_surface() {
        assert_eq!(surface(&[[0, 0, 0], [1000, 0, 0], [2000, 0, 0]]), None);
        assert_eq!(surface(&[[5, 5, 5], [5, 5, 5], [5, 5, 5]]), None);
        assert_eq!(
            surface(&[[0, 0, 0], [1000, 0, 0], [1000, 1000, 0]]),
            Some(Surface::Roof)
        );
    }

    #[test]
    fn classify_by_normal() {
        assert_eq!(kind([0, 0, -5]), Some(Surface::Ground), "down: ground");
        assert_eq!(kind([0, 0, 5]), Some(Surface::Roof), "flat roof");
        assert_eq!(kind([3, 0, 4]), Some(Surface::Roof), "sloped roof, z = 0.8");
        assert_eq!(
            kind([99, 0, 11]),
            Some(Surface::Roof),
            "shallow, z just above 0.1"
        );
        assert_eq!(
            kind([100, 0, 5]),
            Some(Surface::Wall),
            "almost vertical wall"
        );
        assert_eq!(kind([5, 0, 0]), Some(Surface::Wall), "wall");
        assert_eq!(
            kind([3, 0, -4]),
            Some(Surface::Wall),
            "overhang is no ground"
        );
        assert_eq!(kind([0, 0, 0]), None, "zero normal");
    }
}
