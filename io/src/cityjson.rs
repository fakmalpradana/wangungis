//! CityJSON 2.0 export, LOD1 to LOD3. One `Solid` per visible Hew solid; see `io/SPEC.md`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use kernel::{AttrTarget, AttrValue, Document, EntityRef, NodeId, Object, ObjectId, Transform};
use serde_json::{Map, Value, json};
use wangungis_geo::{Crs, Transformer};
use wangungis_lod::{RoofKind, Surface, classify, classify_at, lod_of};
use wangungis_scene::NS;
use wangungis_scene::project::{Project, TileKey, node_visible};

use crate::ExportError;
use crate::val3d::{self, Issue, normal, sub, volume6};

/// Vertex grid of the file: 1 mm.
pub(crate) const SCALE: f64 = 0.001;
/// Largest distance (grid units, so mm) of a face vertex from its outer ring's plane.
/// val3dity's own limit is 1 cm.
const PLANAR_TOL: f64 = 1.0;
/// Largest grid coordinate: far inside `i64` and exact in `f64`.
const MAX_GRID: f64 = 1e13;
/// Largest |coordinate| (m) accepted, before and after reprojection.
const MAX_COORD_M: f64 = 1e9;

/// What an export wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CityJsonReport {
    /// CityObjects written.
    pub objects: usize,
    /// Solids left out: open shells, several shells, or geometry that collapsed on the 1 mm grid.
    pub skipped: usize,
    /// The ids of those solids, as the file would have named them.
    pub skipped_ids: Vec<String>,
}

type Ring = Vec<[f64; 3]>;

/// One Hew solid in project-CRS coordinates: faces, each as outer ring then holes.
struct Raw {
    tile: TileKey,
    /// The top-level node it sits under.
    node: NodeId,
    index: usize,
    /// Every face, even of an open or multi-shell object (the checker looks at those too).
    faces: Vec<Vec<Ring>>,
    /// The kind each face is labelled as, in the order of `faces`.
    labels: Vec<Option<Surface>>,
    /// Closed, one shell: the only kind the export writes.
    solid: bool,
    attrs: BTreeMap<String, AttrValue>,
}

/// What [`walk`] shows for each solid.
struct Visit<'a> {
    tile: TileKey,
    doc: &'a Document,
    /// Project-CRS position of the tile's centre.
    base: [f64; 3],
    /// Order in its tile.
    index: usize,
    id: ObjectId,
    obj: &'a Object,
    pose: Option<&'a Transform>,
    chain: &'a [EntityRef],
    top: NodeId,
}

/// Same walk as the OBJ writer: visible top-level nodes, their world objects and
/// instance members (with pose).
fn walk(project: &Project, mut visit: impl FnMut(Visit)) {
    let o = project.origin.map_or([0.0; 3], |o| o.origin);
    for (key, doc) in &project.tiles {
        let closed = doc.session_closed();
        let doc: &Document = &closed;
        let c = key.center();
        let base = [o[0] + c[0], o[1] + c[1], o[2] + c[2]];
        let mut index = 0;
        let mut add = |id, obj: &Object, pose: Option<&Transform>, chain: &[EntityRef], top| {
            visit(Visit {
                tile: *key,
                doc,
                base,
                index,
                id,
                obj,
                pose,
                chain,
                top,
            });
            index += 1;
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
                    add(
                        id,
                        obj,
                        None,
                        &[EntityRef::Object(id), entity.clone()],
                        node,
                    );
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
                            member,
                            obj,
                            Some(&local.then(&pose)),
                            &[
                                EntityRef::Object(member),
                                EntityRef::Instance(inst),
                                entity.clone(),
                            ],
                            node,
                        );
                    }
                }
            }
        }
    }
}

fn collect(project: &Project) -> Vec<Raw> {
    let mut out = Vec::new();
    walk(project, |v| {
        out.push(Raw {
            tile: v.tile,
            node: v.top,
            index: v.index,
            faces: faces_of(v.obj, v.pose, v.base),
            labels: labels_of(v.doc, v.id, v.obj),
            solid: v.obj.watertight() == kernel::WatertightState::Watertight
                && v.obj.shells().len() == 1,
            attrs: wg_attrs(v.doc, v.chain),
        });
    });
    out
}

/// How many solids a check would look at: the walk without building any geometry.
pub fn solid_count(project: &Project) -> usize {
    let mut n = 0;
    walk(project, |_| n += 1);
    n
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

/// Face loops of an object, placed.
fn faces_of(obj: &Object, pose: Option<&Transform>, base: [f64; 3]) -> Vec<Vec<Ring>> {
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
    obj.faces()
        .values()
        .map(|f| {
            std::iter::once(f.outer_loop)
                .chain(f.inner_loops.iter().copied())
                .map(ring)
                .collect()
        })
        .collect()
}

/// The kind each face is labelled as by its material's name, in [`faces_of`]'s order.
fn labels_of(doc: &Document, id: ObjectId, obj: &Object) -> Vec<Option<Surface>> {
    obj.faces()
        .keys()
        .map(|f| {
            let material = doc.material(doc.face_material(id, f)?)?;
            Surface::from_label(&material.name)
        })
        .collect()
}

/// A solid on the 1 mm grid: faces of rings of integer vertices.
struct Quant {
    faces: Vec<Vec<Vec<[i64; 3]>>>,
}

/// Rounds every vertex to the grid and drops consecutive repeats, the closing one
/// included. `None`: a vertex is off the grid. Rings may still be too short.
fn snap(faces: &[Vec<Ring>], translate: [f64; 3]) -> Option<Vec<Vec<Vec<[i64; 3]>>>> {
    let mut out = Vec::with_capacity(faces.len());
    for face in faces {
        let mut rings = Vec::with_capacity(face.len());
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
            rings.push(r);
        }
        out.push(rings);
    }
    Some(out)
}

/// What the exporter accepts: [`snap`], then the stricter rules val3dity does not have.
fn quantize(faces: &[Vec<Ring>], translate: [f64; 3]) -> Option<Quant> {
    let snapped = snap(faces, translate)?;
    if !val3d::within_limits(&snapped) {
        return None;
    }
    for rings in &snapped {
        let mut in_face = BTreeSet::new();
        for r in rings {
            if r.len() < 3 || normal(r) == [0; 3] {
                return None;
            }
            // A ring that touches itself, or a hole that touches another ring.
            let mut own = BTreeSet::new();
            for p in r {
                if !own.insert(*p) || in_face.contains(p) {
                    return None;
                }
            }
            in_face.extend(own);
        }
        if !face_ok(rings) {
            return None;
        }
    }
    // Outward orientation: the signed volume must be positive.
    (volume6(&snapped) > 0).then_some(Quant { faces: snapped })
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

/// The surface kind of a ring from its exact normal; `None` for a zero normal.
fn surface(ring: &[[i64; 3]]) -> Option<Surface> {
    classify(normal(ring).map(|c| c as f64))
}

/// The id the file gives a solid, before a suffix makes it unique.
fn base_id(r: &Raw) -> String {
    match r.attrs.get("id") {
        Some(AttrValue::Text(s)) if !s.is_empty() => s.clone(),
        Some(AttrValue::Int(i)) => i.to_string(),
        _ => format!("wg-{}-{}-{}", r.tile.i, r.tile.j, r.index),
    }
}

fn roof_attr(attrs: &BTreeMap<String, AttrValue>) -> Option<&str> {
    match attrs.get("roof") {
        Some(AttrValue::Text(t)) => Some(t.as_str()),
        _ => None,
    }
}

fn lod_level(attrs: &BTreeMap<String, AttrValue>) -> u8 {
    let explicit = match attrs.get("lod") {
        Some(AttrValue::Int(i)) => Some(*i),
        _ => None,
    };
    lod_of(explicit, roof_attr(attrs))
}

/// Lowest corner, rounded: the grid origin when the project has none.
fn min_corner<'a>(raw: impl Iterator<Item = &'a Raw>) -> [f64; 3] {
    let mut lo = [f64::INFINITY; 3];
    for p in raw.flat_map(|r| r.faces.iter().flatten().flatten()) {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
        }
    }
    lo.map(f64::round)
}

/// The grid origin of a project without one, as the export finds it: from the
/// solids it writes, so an open object far away cannot move it. Only when there
/// is no solid at all, from everything.
fn grid_origin(raw: &[Raw]) -> [f64; 3] {
    if raw.iter().any(|r| r.solid) {
        min_corner(raw.iter().filter(|r| r.solid))
    } else {
        min_corner(raw.iter())
    }
}

/// The solid as the file would hold it, with each face's surface kind; `None`:
/// the exporter leaves it out.
fn exported_form(r: &Raw, translate: [f64; 3]) -> Option<(Quant, Vec<Surface>)> {
    if !r.solid {
        return None;
    }
    let q = quantize(&r.faces, translate)?;
    // Only a solid roofed with an eave overhang has an outer ceiling; any
    // other solid keeps the plain rule, so a stepped bottom stays ground.
    let overhang = matches!(r.attrs.get("roof_overhang"), Some(AttrValue::Float(o)) if *o > 0.0);
    let z_min = |face: &[Vec<[i64; 3]>]| face[0].iter().map(|p| p[2]).min().unwrap_or(0);
    let low = q.faces.iter().map(|f| z_min(f)).min().unwrap_or(0);
    debug_assert_eq!(q.faces.len(), r.labels.len());
    let kinds = q
        .faces
        .iter()
        .zip(&r.labels)
        .map(|(face, label)| {
            if label.is_some() {
                *label
            } else if overhang {
                let n = normal(&face[0]).map(|c| c as f64);
                // Integer difference first: no rounding at the 1 mm boundary.
                classify_at(n, (z_min(face) - low) as f64 * SCALE, 0.0)
            } else {
                surface(&face[0])
            }
        })
        .collect::<Option<Vec<Surface>>>()?;
    Some((q, kinds))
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

fn is_opening(kind: Surface) -> bool {
    matches!(kind, Surface::Window | Surface::Door)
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

pub(crate) fn unique(used: &mut BTreeSet<String>, base: String) -> String {
    let mut key = base.clone();
    let mut n = 2;
    while !used.insert(key.clone()) {
        key = format!("{base}-{n}");
        n += 1;
    }
    key
}

/// One exported solid, as both writers (CityJSON, CityGML) see it.
pub(crate) struct PObject {
    /// Unique among the objects of the file.
    pub id: String,
    pub building: bool,
    /// 1, 2 or 3.
    pub lod: u8,
    /// Faces: outer ring then holes, integer 1 mm grid vertices.
    pub faces: Vec<Vec<Vec<[i64; 3]>>>,
    /// Surface kind of each face.
    pub kinds: Vec<Surface>,
    /// What CityJSON writes as `attributes`, `roofType` and `measuredHeight` included.
    pub attrs: Map<String, Value>,
    /// The CityGML code behind `attrs["roofType"]`, when the object has a roof kind.
    pub roof_type: Option<&'static str>,
}

/// What an export writes, before any format: the same solids, ids, lod, grid vertices
/// and semantics for every writer.
pub(crate) struct Prepared {
    /// The EPSG code the file states.
    pub epsg: Option<u32>,
    /// Grid origin: real = translate + grid * [`SCALE`].
    pub translate: [f64; 3],
    pub objects: Vec<PObject>,
    pub skipped_ids: Vec<String>,
    /// `[min x, y, z, max x, y, z]`, rounded outward to 0.1 mm.
    pub extent: Vec<f64>,
}

impl Prepared {
    pub(crate) fn report(&self) -> CityJsonReport {
        CityJsonReport {
            objects: self.objects.len(),
            skipped: self.skipped_ids.len(),
            skipped_ids: self.skipped_ids.clone(),
        }
    }
}

/// `project` as CityJSON 2.0. `target`: a projected, metric CRS with an EPSG code,
/// to write in instead of the project's; needs a project origin.
pub fn export_cityjson(project: &Project, target: Option<&Crs>) -> Result<Vec<u8>, ExportError> {
    export_cityjson_report(project, target).map(|(bytes, _)| bytes)
}

/// The solids an export writes, and the grid they sit on.
pub(crate) fn prepare(project: &Project, target: Option<&Crs>) -> Result<Prepared, ExportError> {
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

    let mut raw = collect(project);
    if raw.is_empty() {
        return Err(ExportError::NothingToExport);
    }
    // Open and multi-shell objects are never written (the checker looks at them).
    let mut skipped_ids: Vec<String> = raw.iter().filter(|r| !r.solid).map(base_id).collect();
    raw.retain(|r| r.solid);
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
        (None, _) => min_corner(raw.iter()),
    };

    let mut used = BTreeSet::new();
    let mut objects = Vec::new();
    for r in &raw {
        let Some((q, kinds)) = exported_form(r, translate) else {
            skipped_ids.push(base_id(r));
            continue;
        };
        // A window or a door makes a LOD 3 building, whatever the attributes say.
        let open = kinds.iter().any(|&k| is_opening(k));
        let building = open || is_building(&r.attrs);
        let roof = roof_attr(&r.attrs);
        let roof_type = if building {
            roof.and_then(RoofKind::parse)
                .map(RoofKind::citygml_roof_type)
        } else {
            None
        };
        let mut attrs = attributes(&r.attrs, building);
        if let Some(code) = roof_type {
            attrs.insert("roofType".to_owned(), json!(code));
        }
        objects.push(PObject {
            id: unique(&mut used, base_id(r)),
            building,
            lod: if open { 3 } else { lod_level(&r.attrs) },
            faces: q.faces,
            kinds,
            attrs,
            roof_type,
        });
    }
    if objects.is_empty() {
        return Err(ExportError::Degenerate);
    }

    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for v in objects
        .iter()
        .flat_map(|o| o.faces.iter().flatten().flatten())
    {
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
    Ok(Prepared {
        epsg,
        translate,
        objects,
        skipped_ids,
        extent,
    })
}

/// One surface per kind in use, in fixed order, then one per window and door face,
/// each a child of the wall surface when there is one.
fn semantics(of_face: &[Surface]) -> Value {
    let used: BTreeSet<Surface> = of_face.iter().copied().collect();
    let kinds: Vec<Surface> = used.into_iter().filter(|&k| !is_opening(k)).collect();
    let wall = kinds.iter().position(|&k| k == Surface::Wall);
    let mut surfaces: Vec<Value> = kinds
        .iter()
        .map(|k| json!({"type": k.cityjson_type()}))
        .collect();
    let mut children = Vec::new();
    let values: Vec<usize> = of_face
        .iter()
        .map(|&v| {
            if !is_opening(v) {
                return kinds.iter().position(|&k| k == v).unwrap_or(0);
            }
            let mut surface = json!({"type": v.cityjson_type()});
            if let Some(wall) = wall {
                surface["parent"] = json!(wall);
                children.push(surfaces.len());
            }
            surfaces.push(surface);
            surfaces.len() - 1
        })
        .collect();
    if let Some(wall) = wall.filter(|_| !children.is_empty()) {
        surfaces[wall]["children"] = json!(children);
    }
    json!({"surfaces": surfaces, "values": [values]})
}

/// [`export_cityjson`] and what it left out.
pub fn export_cityjson_report(
    project: &Project,
    target: Option<&Crs>,
) -> Result<(Vec<u8>, CityJsonReport), ExportError> {
    let p = prepare(project, target)?;
    let mut vertices: Vec<[i64; 3]> = Vec::new();
    let mut index: HashMap<[i64; 3], usize> = HashMap::new();
    let mut objects = Map::new();
    for o in &p.objects {
        let boundaries: Vec<Vec<Vec<usize>>> = o
            .faces
            .iter()
            .map(|face| {
                face.iter()
                    .map(|ring| {
                        ring.iter()
                            .map(|v| {
                                *index.entry(*v).or_insert_with(|| {
                                    vertices.push(*v);
                                    vertices.len() - 1
                                })
                            })
                            .collect()
                    })
                    .collect()
            })
            .collect();
        let mut geometry =
            json!({"type": "Solid", "lod": o.lod.to_string(), "boundaries": [boundaries]});
        if o.building {
            geometry["semantics"] = semantics(&o.kinds);
        }
        let mut object = json!({
            "type": if o.building { "Building" } else { "GenericCityObject" },
            "geometry": [geometry],
        });
        if !o.attrs.is_empty() {
            object["attributes"] = Value::Object(o.attrs.clone());
        }
        objects.insert(o.id.clone(), object);
    }

    let mut metadata = json!({"geographicalExtent": p.extent});
    if let Some(code) = p.epsg {
        metadata["referenceSystem"] =
            json!(format!("https://www.opengis.net/def/crs/EPSG/0/{code}"));
    }
    let doc = json!({
        "type": "CityJSON",
        "version": "2.0",
        "transform": {"scale": [SCALE, SCALE, SCALE], "translate": p.translate},
        "metadata": metadata,
        "CityObjects": objects,
        "vertices": vertices,
    });
    let bytes = serde_json::to_vec(&doc).map_err(|e| ExportError::Crs(e.to_string()))?;
    Ok((bytes, p.report()))
}

/// Something worth a look that is not a geometry error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warning {
    /// LOD 2 by its attributes, yet no face reads as a roof.
    NoRoofSurface,
    /// Too wide or too many vertices to check exactly (see [`val3d::MAX_SPAN`]), or
    /// off the 1 mm grid: not checked, not exported.
    TooLarge,
}

/// A solid with something to report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolidCheck {
    pub tile: TileKey,
    /// The top-level node to select.
    pub node: NodeId,
    /// The id an export gives it.
    pub id: String,
    pub issues: Vec<Issue>,
    /// An export would write it: the exporter is stricter than the checker.
    pub exported: bool,
    pub warnings: Vec<Warning>,
}

/// What [`validate_project`] looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validation {
    /// Solids looked at, open ones included.
    pub checked: usize,
    /// Only those with issues, warnings, or left out of an export.
    pub problems: Vec<SolidCheck>,
}

fn warnings(attrs: &BTreeMap<String, AttrValue>, kinds: &[Surface]) -> Vec<Warning> {
    if lod_level(attrs) == 2 && !kinds.contains(&Surface::Roof) {
        vec![Warning::NoRoofSurface]
    } else {
        Vec::new()
    }
}

/// Runs [`val3d::check`] on every visible solid, open ones included, on the same
/// 1 mm grid the CityJSON export uses, and notes which ones the export would leave
/// out. No app solid reports 102: the shared snap drops consecutive repeats exactly
/// as the export does, so the repeat is never seen (val3dity never sees it either).
pub fn validate_project(project: &Project) -> Validation {
    let raw = collect(project);
    let translate = project
        .origin
        .map_or_else(|| grid_origin(&raw), |o| o.origin);
    let mut used = BTreeSet::new();
    let mut problems = Vec::new();
    for r in &raw {
        let form = exported_form(r, translate);
        let id = match form {
            Some(_) => unique(&mut used, base_id(r)),
            None => base_id(r),
        };
        let mut warnings = form
            .as_ref()
            .map_or_else(Vec::new, |(_, k)| warnings(&r.attrs, k));
        // The checker sees every object, open or not: the exporter's rules stay
        // stricter, `exported` says which side it landed on.
        let issues = match snap(&r.faces, translate) {
            Some(g) => val3d::check(&g, SCALE).unwrap_or_else(|_| {
                warnings.push(Warning::TooLarge);
                Vec::new()
            }),
            None => {
                warnings.push(Warning::TooLarge);
                Vec::new()
            }
        };
        if !issues.is_empty() || !warnings.is_empty() || form.is_none() {
            problems.push(SolidCheck {
                tile: r.tile,
                node: r.node,
                id,
                issues,
                exported: form.is_some(),
                warnings,
            });
        }
    }
    Validation {
        checked: raw.len(),
        problems,
    }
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
    fn an_object_without_faces_is_checked_and_is_301() {
        let g = snap(&[], [0.0; 3]).unwrap();
        assert_eq!(
            val3d::check(&g, SCALE),
            Ok(vec![Issue {
                code: 301,
                face: None
            }])
        );
    }

    #[test]
    fn a_far_open_object_does_not_move_the_grid_of_the_solids() {
        let solid = |x: f64| Raw {
            tile: TileKey::ORIGIN,
            node: NodeId::Object(Default::default()),
            index: 0,
            faces: vec![vec![vec![[x, 0.0, 0.0]]]],
            labels: vec![None],
            solid: true,
            attrs: BTreeMap::new(),
        };
        let mut open = solid(-9.0e6);
        open.solid = false;
        let raw = vec![open, solid(5.0)];
        assert_eq!(grid_origin(&raw)[0], 5.0);
        assert_eq!(grid_origin(&raw[..1])[0], -9.0e6);
    }

    #[test]
    fn a_roofed_solid_without_a_roof_face_is_warned() {
        let mut attrs = BTreeMap::new();
        attrs.insert("roof".to_owned(), AttrValue::Text("gable".into()));
        assert_eq!(
            warnings(&attrs, &[Surface::Wall, Surface::Ground]),
            [Warning::NoRoofSurface]
        );
        assert!(warnings(&attrs, &[Surface::Wall, Surface::Roof]).is_empty());
        // LOD 1: no roof is expected.
        assert!(warnings(&BTreeMap::new(), &[Surface::Wall]).is_empty());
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
