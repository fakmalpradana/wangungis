//! Editing layer of WangunGIS: everything a tool needs, without GPU or UI.
//!
//! A [`Scene`] wraps a [`Project`] of kernel tiles and answers in project-local
//! coordinates. Hew's `InferenceScene` works per `Document` (object ids are only
//! unique there) and rebuilds whole after any change, which stalls on a dense
//! 1 km tile. So each tile is sharded into cells of [`CELL_M`], indexed only
//! when a ray first passes near them; results are merged across cells by the
//! same priority Hew uses inside one scene.

mod building;
mod crossing;
pub use building::PartPlace;
mod deform;
mod facade;
pub use facade::{FacadePlan, FacadeSpec};
mod generalize;
mod lods;
pub use lods::BuildingLods;
mod opening;
pub use opening::{OpeningKind, OpeningRef, OpeningSpec};
mod part;
pub use part::{PartKind, PartOwner, PartRef};
mod pull;
pub use pull::{Changed, Pull, PullPreview};
mod rooffit;
mod section;
pub use rooffit::{BestRoof, LEAST_EAVE_M, NotParts, RoofPrism};
mod texture;
pub use texture::TexturePosition;
pub mod tool;
pub mod vcb;

pub use kernel::BooleanOp;
pub use wangungis_lod::{
    Leaf, Panes, Part, PiecesFit, Polyhedron, ROOF_PARTS, RoofFit, RoofKind, Section,
};
pub use wangungis_scene::project::Section as SectionPlane;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::num::NonZeroU32;

use inference::{
    ApertureMode, Axis, FacePolicy, InferenceScene, PickRay, RANK_TIE_FRACTION, Snap, SnapKind,
    SnapLock, SnapQuery, SnapSource, rank_distance_bucket,
};
use kernel::{
    AttrTarget, AttrValue, Document, EntityRef, ImportAttrTarget, ImportNode, ImportScene,
    KernelOp, Material, MeshExtra, MeshRecipe, NO_MATERIAL, NodeId, ObjectId, Plane, Point3, Rgba8,
    SketchId, SketchIslandId, SketchRegionId, Transform, Vec3,
};
use wangungis_i18n::{t, tf};
use wangungis_lod::Surface;
use wangungis_pointcloud::CloudSet;
use wangungis_scene::project::{
    Project, ProjectError, TileKey, def_placements_shown, horizontal_reach, node_points,
    node_visible,
};
use wangungis_scene::{KERNEL_FRAME_BOUND_M, PROJECT_BOUND_M, ProjectOrigin, check_local};

/// Edge of an inference cell (m). An edit rebuilds only the cells a ray then
/// touches: ±110 objects each on a dense city, against ±2,800 in a whole tile.
pub const CELL_M: f64 = 200.0;

/// A half space: a point on its plane and the normal into it, project-local.
pub type HalfSpace = (Point3, Vec3);

/// A tool's reach around the pick ray: Hew's [`SnapQuery::aperture`] with what it
/// means. A bare number is a cone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aperture {
    /// Half-angle (rad) of a cone, or radius (m) of a cylinder.
    pub size: f64,
    pub mode: ApertureMode,
}

impl From<f64> for Aperture {
    fn from(size: f64) -> Self {
        Aperture {
            size,
            mode: ApertureMode::Cone,
        }
    }
}

impl Aperture {
    /// How far off the ray from `origin` along the unit `dir` the point is, in the
    /// unit of `size`; `None` past `size`.
    pub(crate) fn off(self, origin: Point3, dir: Vec3, point: Point3) -> Option<f64> {
        let to = point - origin;
        let across = to.cross(dir).length();
        let off = match self.mode {
            ApertureMode::Cone => across.atan2(to.dot(dir)),
            ApertureMode::Cylinder if to.dot(dir) < 0.0 => return None,
            ApertureMode::Cylinder => across,
        };
        (off <= self.size).then_some(off)
    }

    /// The world size of the reach at `depth` along the ray.
    pub(crate) fn at(self, depth: f64) -> f64 {
        match self.mode {
            ApertureMode::Cone => depth * self.size,
            ApertureMode::Cylinder => self.size,
        }
    }
}

/// Whether `p` is inside or on every one of `volume`.
fn inside(volume: &[HalfSpace], p: Point3) -> bool {
    volume.iter().all(|(o, n)| {
        let d = (p - *o).dot(*n);
        d.is_finite() && d >= 0.0
    })
}

/// Whether some piece of the segment `a`-`b` lies in `volume` (Cyrus-Beck).
fn reaches(volume: &[HalfSpace], a: Point3, b: Point3) -> bool {
    let (mut from, mut to) = (0.0_f64, 1.0_f64);
    for (o, n) in volume {
        let (da, db) = ((a - *o).dot(*n), (b - *o).dot(*n));
        // NaN compares false with everything, which would read as inside.
        if !da.is_finite() || !db.is_finite() || (da < 0.0 && db < 0.0) {
            return false;
        }
        if da < 0.0 {
            from = from.max(da / (da - db));
        } else if db < 0.0 {
            to = to.min(da / (da - db));
        }
    }
    from <= to
}

/// The visible edges under `node`, tile-local.
fn shown_edges(doc: &Document, node: NodeId) -> Vec<(Point3, Point3)> {
    let mut edges = Vec::new();
    let mut push = |o: ObjectId, t: Transform| {
        let Some(obj) = doc.object(o) else { return };
        edges.extend(obj.edges().keys().filter_map(|e| {
            let (a, b) = obj.edge_endpoints(e)?;
            Some((t.apply_point(a), t.apply_point(b)))
        }));
    };
    for o in doc.leaf_objects_under(node) {
        if node_visible(doc, NodeId::Object(o)) {
            push(o, Transform::IDENTITY);
        }
    }
    for inst in doc.leaf_instances_under(node) {
        let (Some(def), Some(pose)) = (doc.instance_def(inst), doc.instance_pose(inst)) else {
            continue;
        };
        if !node_visible(doc, NodeId::Instance(inst)) {
            continue;
        }
        let shown = def_placements_shown(doc, def);
        for ((member, local), shown) in doc.expanded_def_placements(def).into_iter().zip(shown) {
            if shown {
                push(member, local.then(&pose));
            }
        }
    }
    edges
}

/// Why an edit was refused. The project is unchanged whenever one is returned.
#[derive(Debug, Clone, PartialEq)]
pub enum EditError {
    /// The result would reach `reach_m` from the center of `tile`.
    OutOfTile { tile: TileKey, reach_m: f64 },
    /// A point lies outside the project bound.
    OutOfProject,
    /// The kernel refused the operation.
    Kernel(String),
    /// Not supported yet (e.g. editing inside a component). Holds the catalog key
    /// of what is not supported, so that it reads in the language of the moment.
    Unsupported(&'static str),
    /// Input that is not usable. Holds the catalog key of the whole sentence.
    Refused(&'static str),
    /// Geometry outside what is open for editing.
    OutOfScope,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::OutOfTile { reach_m, .. } => f.write_str(&tf(
                "error.out_of_tile",
                &[
                    &format!("{reach_m:.0}"),
                    &format!("{KERNEL_FRAME_BOUND_M:.0}"),
                ],
            )),
            EditError::OutOfProject => f.write_str(&tf(
                "error.out_of_project",
                &[&format!("{PROJECT_BOUND_M:.0}")],
            )),
            EditError::Kernel(e) => f.write_str(&tf("error.kernel", &[e])),
            EditError::Unsupported(key) => f.write_str(&tf("error.unsupported", &[&t(key)])),
            EditError::Refused(key) => f.write_str(t(key)),
            EditError::OutOfScope => f.write_str(t("error.out_of_scope")),
        }
    }
}

impl From<ProjectError> for EditError {
    fn from(e: ProjectError) -> Self {
        match e {
            ProjectError::Origin(_) => EditError::OutOfProject,
            other => EditError::Kernel(format!("{other:?}")),
        }
    }
}

fn kernel_err<E: fmt::Debug>(e: E) -> EditError {
    let text = format!("{e:?}");
    if text.contains("ExplodeSessionScope") {
        return EditError::OutOfScope;
    }
    EditError::Kernel(text)
}

/// A move of a drawing that Hew cannot draw reads as one sentence, not as
/// Hew's own words.
fn shape_err(e: kernel::DocumentError) -> EditError {
    match e {
        kernel::DocumentError::Sketch(_) => EditError::Unsupported("error.part_shape"),
        other => kernel_err(other),
    }
}

/// A visible top-level solid of the tile (no group member, no definition member,
/// not hidden by a user or a tag, not an operand an earlier boolean consumed).
fn combinable(doc: &Document, object: ObjectId) -> bool {
    let node = NodeId::Object(object);
    doc.is_world_object(object) && doc.node_parent(node).is_none() && node_visible(doc, node)
}

/// `Ok(z-span)` when `obj` is exactly one closed manifold solid. A result that
/// is not a sound solid is `error.boolean_failed`; one solid with a cavity, or
/// several solids or shells (a pinch included), is `error.boolean_pieces`.
fn single_solid(obj: &kernel::Object) -> Result<f64, EditError> {
    use kernel::health::{Verdict, diagnose};
    use kernel::topo::WatertightState;
    if obj.watertight() != WatertightState::Watertight
        || obj.validate().is_err()
        || diagnose(obj).verdict != Verdict::Solid
    {
        return Err(EditError::Unsupported("error.boolean_failed"));
    }
    // `split_solids` keeps a cavity with its host, so the shells are counted too.
    if obj.split_solids().len() != 1 || obj.split_connected_components().len() != 1 {
        return Err(EditError::Unsupported("error.boolean_pieces"));
    }
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for face in obj.faces().values() {
        for p in obj.loop_positions(face.outer_loop) {
            lo = lo.min(p.z);
            hi = hi.max(p.z);
        }
    }
    Ok(hi - lo)
}

/// The kernel's refusal of a boolean, as the catalog key that says why.
fn boolean_err(e: kernel::DocumentError) -> EditError {
    use kernel::{BooleanError as B, DocumentError as D, Operand};
    EditError::Unsupported(match e {
        D::Boolean(B::OperandNotSolid { which: Operand::A }) => "error.boolean_not_solid_a",
        D::Boolean(B::OperandNotSolid { which: Operand::B }) => "error.boolean_not_solid_b",
        D::Boolean(B::EmptyResult) => "error.boolean_empty",
        D::Boolean(B::NothingRemoved) => "error.boolean_nothing",
        D::Boolean(B::DegenerateContact) => "error.boolean_contact",
        D::GroupedOperand | D::UnknownObject => "error.boolean_operand",
        _ => "error.boolean_failed",
    })
}

fn node_kind(node: NodeId) -> &'static str {
    match node {
        NodeId::Object(_) => t("outline.object"),
        NodeId::Group(_) => t("outline.group"),
        NodeId::Instance(_) => t("outline.component"),
    }
}

/// The translated kind of a library part.
fn part_kind_name(doc: &Document, i: kernel::InstanceId) -> Option<&'static str> {
    Some(t(
        match building::part_name(doc, kernel::EntityRef::Instance(i))? {
            "window_frame" => "part.window_frame",
            "door_leaf" => "part.door_leaf",
            "balcony" => "part.balcony",
            "canopy" => "part.canopy",
            "sill" => "part.sill",
            "cornice" => "part.cornice",
            "column" => "part.column",
            _ => return None,
        },
    ))
}

/// The name given to `node` itself.
fn own_name(doc: &Document, node: NodeId) -> Option<&str> {
    match node {
        NodeId::Object(o) => doc.object_name(o),
        NodeId::Group(g) => doc.group_name(g),
        NodeId::Instance(i) => doc.instance_name(i),
    }
}

fn tag_path(name: &str) -> Result<Vec<String>, EditError> {
    let path: Vec<String> = name.split('/').map(str::trim).map(str::to_owned).collect();
    if path.is_empty() || path.iter().any(String::is_empty) {
        Err(EditError::Unsupported("error.tag_empty"))
    } else {
        Ok(path)
    }
}

/// Whether `node` may be edited now: a direct member of the open session, or
/// with none open, top-level. What sits inside a group or component needs
/// entering first.
fn in_scope(doc: &Document, node: NodeId) -> bool {
    match doc.session_direct_members() {
        Some(members) => members.contains(&node),
        None => doc.node_parent(node).is_none(),
    }
}

/// [`in_scope`] for the solid a pick landed on.
fn source_in_scope(doc: &Document, source: SnapSource) -> bool {
    source.instance.is_none() && in_scope(doc, NodeId::Object(source.object))
}

/// Whether Hew's drafting takes `q` for the plane `p`. Its own test is private,
/// and this has to say the same: same-facing and coincident.
fn planes_coincide(p: &Plane, q: &Plane) -> bool {
    let anchor = Point3::ORIGIN + p.normal() * (-p.signed_distance(Point3::ORIGIN));
    (p.normal() - q.normal()).length() < kernel::tol::NORMAL_DIRECTION
        && q.signed_distance(anchor).abs() <= kernel::tol::PLANE_DIST
}

/// The smallest region of `sk` holding `at`.
fn smallest_region(
    sk: &kernel::Sketch,
    at: Point3,
) -> Result<Option<SketchRegionId>, kernel::SketchError> {
    let mut best = None;
    for (id, r) in sk.regions().iter() {
        if !r.faceless && sk.region_contains_point(id, at)? {
            let area = sk.region_area(id)?;
            if best.is_none_or(|(_, b)| area < b) {
                best = Some((id, area));
            }
        }
    }
    Ok(best.map(|(id, _)| id))
}

/// The smallest solid face on `plane` holding `at`: its area, and its rings
/// drawn aside with the region of them that is the face. A hole is not the face.
fn face_at(
    doc: &Document,
    plane: Plane,
    at: Point3,
) -> Result<Option<(f64, kernel::Sketch, SketchRegionId)>, kernel::SketchError> {
    let mut best: Option<(f64, kernel::Sketch, SketchRegionId)> = None;
    for object in drawable(doc, plane)
        .into_iter()
        .filter_map(|o| doc.object(o))
    {
        'faces: for face in object.faces().values() {
            if !planes_coincide(&plane, &face.plane) {
                continue;
            }
            let ring = |l| -> Result<kernel::Sketch, kernel::SketchError> {
                let p: Vec<Point3> = object.loop_positions(l).collect();
                let mut sk = kernel::Sketch::on_plane(plane);
                for k in 0..p.len() {
                    sk.add_segment(p[k], p[(k + 1) % p.len()])?;
                }
                Ok(sk)
            };
            for &hole in &face.inner_loops {
                if smallest_region(&ring(hole)?, at)?.is_some() {
                    continue 'faces;
                }
            }
            let mut sk = ring(face.outer_loop)?;
            for &hole in &face.inner_loops {
                let p: Vec<Point3> = object.loop_positions(hole).collect();
                for k in 0..p.len() {
                    sk.add_segment(p[k], p[(k + 1) % p.len()])?;
                }
            }
            let Some(region) = smallest_region(&sk, at)? else {
                continue;
            };
            let area = sk.region_area(region)?;
            if best.as_ref().is_none_or(|b| area < b.0) {
                best = Some((area, sk, region));
            }
        }
    }
    Ok(best)
}

/// The tile-local ends of the edge `snap` names. `at`, on that edge, tells the
/// placements of a component apart.
fn edge_ends(doc: &Document, snap: &Snap, at: Point3) -> Option<(Point3, Point3)> {
    if let Some((sketch, edge)) = snap.sketch_source {
        let sk = doc.sketch(sketch)?;
        let e = sk.edges().get(edge)?;
        return Some((sk.vertices()[e.from].position, sk.vertices()[e.to].position));
    }
    let source = snap.source?;
    let inference::ElementRef::Edge(edge) = source.element else {
        return None;
    };
    let (a, b) = doc.object(source.object)?.edge_endpoints(edge)?;
    let Some(inst) = source.instance else {
        return Some((a, b));
    };
    let pose = doc.instance_pose(inst)?;
    doc.expanded_def_placements(doc.instance_def(inst)?)
        .into_iter()
        .filter(|(m, _)| *m == source.object)
        .map(|(_, local)| {
            let t = local.then(&pose);
            (t.apply_point(a), t.apply_point(b))
        })
        .find(|&(a, b)| on_segment(at, a, b))
}

/// Whether `p` lies on the segment `a`–`b`.
fn on_segment(p: Point3, a: Point3, b: Point3) -> bool {
    let (u, v) = (b - a, p - a);
    let t = (v.dot(u) / u.dot(u)).clamp(0.0, 1.0);
    (v - u * t).length() <= IN_PLANE
}

/// Two segments of `plane` share a point: an end of one lies on the other, or
/// they cross.
// ponytail: plain floats for the crossing; near-parallel is caught by the ends.
fn segments_touch(plane: Plane, (a, b): (Point3, Point3), (c, d): (Point3, Point3)) -> bool {
    let side = |p: Point3, q: Point3, r: Point3| (q - p).cross(r - p).dot(plane.normal());
    on_segment(a, c, d)
        || on_segment(b, c, d)
        || on_segment(c, a, b)
        || on_segment(d, a, b)
        || (side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0)
}

/// Refuses tile-local points of `key` past the tile or project bound.
fn check_reach(key: TileKey, points: impl IntoIterator<Item = Point3>) -> Result<(), EditError> {
    let c = key.center();
    for p in points {
        let reach_m = p.x.hypot(p.y);
        if reach_m > KERNEL_FRAME_BOUND_M {
            return Err(EditError::OutOfTile { tile: key, reach_m });
        }
        let q = onset(p, c);
        check_local([q.x, q.y, q.z]).map_err(|_| EditError::OutOfProject)?;
    }
    Ok(())
}

/// [`check_reach`] in 3D, as for a footprint prism: also refuses a height past
/// the kernel's frame.
fn check_reach_3d(key: TileKey, points: &[Point3]) -> Result<(), EditError> {
    let c = key.center();
    for p in points {
        check_local([p.x + c[0], p.y + c[1], p.z + c[2]]).map_err(|_| EditError::OutOfProject)?;
        let reach_m = p.x.hypot(p.y).hypot(p.z);
        if reach_m > KERNEL_FRAME_BOUND_M {
            return Err(EditError::OutOfTile { tile: key, reach_m });
        }
    }
    Ok(())
}

/// A ring as the set of its positions, bit for bit.
fn ring_key(ring: impl IntoIterator<Item = Point3>) -> Vec<[u64; 3]> {
    let mut key: Vec<_> = ring
        .into_iter()
        // Adding zero turns -0.0 into 0.0.
        .map(|p| [p.x, p.y, p.z].map(|c| (c + 0.0).to_bits()))
        .collect();
    key.sort_unstable();
    key
}

/// A face as its outer ring, then its holes in a fixed order.
fn face_key(mut rings: Vec<Vec<[u64; 3]>>) -> Vec<Vec<[u64; 3]>> {
    if let Some(holes) = rings.get_mut(1..) {
        holes.sort_unstable();
    }
    rings
}

/// The face of `object` for every face of `recipe`, in the recipe's order.
/// `None`: the kernel did not build exactly those faces.
fn built_faces(object: &kernel::Object, recipe: &MeshRecipe) -> Option<Vec<kernel::FaceId>> {
    if object.faces().len() != recipe.faces.len() {
        return None;
    }
    let mut built: BTreeMap<_, _> = object
        .faces()
        .iter()
        .map(|(id, f)| {
            let loops = std::iter::once(f.outer_loop).chain(f.inner_loops.iter().copied());
            let rings = loops.map(|l| ring_key(object.loop_positions(l))).collect();
            (face_key(rings), id)
        })
        .collect();
    recipe
        .faces
        .iter()
        .enumerate()
        .map(|(i, outer)| {
            let holes = recipe.face_holes.get(i).into_iter().flatten();
            let rings = std::iter::once(outer)
                .chain(holes)
                .map(|r| ring_key(r.iter().filter_map(|&v| recipe.positions.get(v).copied())))
                .collect();
            built.remove(&face_key(rings))
        })
        .collect()
}

/// The solids on `plane` that a drawing may split.
fn drawable(doc: &Document, plane: Plane) -> Vec<ObjectId> {
    let mut objects = doc.drawable_objects_on_plane(plane, None);
    // Nor a hidden one, such as another LOD in the same place.
    objects.retain(|o| {
        let node = NodeId::Object(*o);
        in_scope(doc, node) && node_visible(doc, node)
    });
    objects
}

/// A snap in project-local coordinates, and the tile whose geometry produced
/// it: `snap.source` and the sketch ids in `snap` are valid in that tile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub tile: TileKey,
    pub snap: Snap,
    /// It is a point of this point cloud, not geometry. `snap.kind` is `Endpoint`,
    /// as Hew's list has nothing else for an exact spot.
    pub cloud: Option<u32>,
}

/// Rings of a footprint, outer first, as `[x, y]` points.
type Rings = Vec<Vec<[f64; 2]>>;

/// A prism's tile and its rings in that tile's frame, or why it is refused.
/// Nothing in the document is touched.
fn prism_local(prism: &Prism) -> Result<(TileKey, Rings), EditError> {
    let rings = std::iter::once(&prism.outer).chain(&prism.holes);
    if prism.outer.len() < 3 || prism.holes.iter().any(|h| h.len() < 3) {
        return Err(EditError::Kernel("a footprint ring needs 3 points".into()));
    }
    if !prism.height.is_finite() || prism.height <= 0.0 {
        return Err(EditError::Kernel("footprint height must be > 0".into()));
    }
    if prism.height > PROJECT_BOUND_M {
        return Err(EditError::OutOfProject);
    }
    if prism
        .attrs
        .iter()
        .any(|(k, v)| k.is_empty() || v.validate().is_err())
    {
        return Err(EditError::Kernel("bad footprint attribute".into()));
    }
    for p in rings.clone().flatten() {
        check_local([p[0], p[1], 0.0]).map_err(|_| EditError::OutOfProject)?;
    }
    let (lo, hi) = prism
        .outer
        .iter()
        .fold(([f64::MAX; 2], [f64::MIN; 2]), |(lo, hi), p| {
            (
                [lo[0].min(p[0]), lo[1].min(p[1])],
                [hi[0].max(p[0]), hi[1].max(p[1])],
            )
        });
    let key = TileKey::of([(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0]);
    let c = key.center();
    let mut local = Vec::with_capacity(1 + prism.holes.len());
    for ring in rings {
        let mut out = Vec::with_capacity(ring.len());
        for p in ring {
            // The top of the solid counts too: reach in 3D.
            let reach_m = (p[0] - c[0]).hypot(p[1] - c[1]).hypot(prism.height);
            if reach_m > KERNEL_FRAME_BOUND_M {
                return Err(EditError::OutOfTile { tile: key, reach_m });
            }
            out.push([p[0] - c[0], p[1] - c[1]]);
        }
        local.push(out);
    }
    Ok((key, local))
}

/// Area of a ring, shifted to its first point so that big coordinates do not
/// cancel.
fn ring_area(ring: &[[f64; 2]]) -> f64 {
    let o = ring[0];
    let n = ring.len();
    (0..n)
        .map(|k| {
            let (a, b) = (ring[k], ring[(k + 1) % n]);
            (a[0] - o[0]) * (b[1] - o[1]) - (b[0] - o[0]) * (a[1] - o[1])
        })
        .sum::<f64>()
        / 2.0
}

/// Builds the prism in a scratch document (so that nothing already drawn in
/// the tile can join its outline and no outline stays behind), then grafts it
/// into `doc` as ONE undo step. `rings` are tile-local, outer first. Returns
/// the Hew steps taken. On any refusal `doc` is as it was.
fn extrude_prism(
    doc: &mut Document,
    rings: &Rings,
    prism: &Prism,
    rolled_back: &mut bool,
) -> Result<u32, EditError> {
    let mut item = Document::new();
    let plane =
        Plane::from_point_normal(Point3::ORIGIN, Vec3::new(0.0, 0.0, 1.0)).map_err(kernel_err)?;
    let sketch = item.add_sketch(plane);
    let sk = item.sketch_mut(sketch).ok_or(EditError::OutOfScope)?;
    for ring in rings {
        for (k, a) in ring.iter().enumerate() {
            let b = ring[(k + 1) % ring.len()];
            sk.add_segment(Point3::new(a[0], a[1], 0.0), Point3::new(b[0], b[1], 0.0))
                .map_err(kernel_err)?;
        }
    }
    let regions = item.extrudable_regions(sketch).map_err(kernel_err)?;
    // One face, with exactly the courtyards asked for: anything else is a
    // ring crossing itself or another.
    let mut holed = regions.iter().filter(|r| {
        item.sketch(sketch)
            .and_then(|sk| sk.regions().get(**r))
            .is_some_and(|r| r.holes.len() == prism.holes.len())
    });
    let region = match (holed.next(), holed.next()) {
        (Some(r), None) if regions.len() == 1 + prism.holes.len() => *r,
        _ => return Err(EditError::Kernel("footprint rings cross or touch".into())),
    };
    // Ring 0 must be the face's outer loop: a "hole" that encloses the outer
    // ring would otherwise be extruded the wrong way round.
    let profile = item
        .sketch(sketch)
        .and_then(|sk| sk.profile(region).ok())
        .ok_or_else(|| EditError::Kernel("footprint region has no profile".into()))?;
    let flat: Vec<[f64; 2]> = profile.outer().iter().map(|p| [p.x, p.y]).collect();
    let (want, got) = (ring_area(&rings[0]).abs(), ring_area(&flat).abs());
    if (want - got).abs() > want * 1e-6 {
        return Err(EditError::Kernel(
            "a footprint hole encloses the outer ring".into(),
        ));
    }
    let (object, _) = item
        .extrude_region(sketch, region, prism.height)
        .map_err(kernel_err)?;
    for (key, value) in &prism.attrs {
        item.attr_set(
            kernel::AttrTarget::Entity(kernel::EntityRef::Object(object)),
            wangungis_scene::NS,
            key,
            value.clone(),
        )
        .map_err(kernel_err)?;
    }
    let before = doc.undo_depth();
    let options = kernel::InsertOptions {
        pose: Transform::IDENTITY,
        provenance: None,
        origin: None,
        drawing: kernel::DrawingInsert::Skip,
        hidden_objects: Default::default(),
    };
    if let Err(e) = doc.insert_document(&item, &options) {
        *rolled_back |= doc.undo_depth() > before;
        for _ in before..doc.undo_depth() {
            doc.undo().map_err(kernel_err)?;
        }
        return Err(kernel_err(e));
    }
    Ok((doc.undo_depth() - before) as u32)
}

/// Hew's import recipe for one terrain patch, or why it is refused. Nothing in
/// the document is touched.
fn terrain_scene(patch: &TerrainPatch) -> Result<ImportScene, EditError> {
    if patch.triangles.is_empty() {
        return Err(EditError::Kernel("terrain patch has no triangle".into()));
    }
    let c = patch.tile.center();
    for p in &patch.positions {
        if p.iter().any(|v| !v.is_finite()) {
            return Err(EditError::Kernel("terrain point is not finite".into()));
        }
        check_local([p[0] + c[0], p[1] + c[1], p[2]]).map_err(|_| EditError::OutOfProject)?;
        let reach_m = p[0].hypot(p[1]);
        if reach_m > KERNEL_FRAME_BOUND_M {
            return Err(EditError::OutOfTile {
                tile: patch.tile,
                reach_m,
            });
        }
    }
    if patch
        .triangles
        .iter()
        .flatten()
        .any(|&k| k as usize >= patch.positions.len())
    {
        return Err(EditError::Kernel(
            "terrain triangle index out of range".into(),
        ));
    }
    let faces: Vec<Vec<usize>> = patch
        .triangles
        .iter()
        .map(|t| t.iter().map(|&k| k as usize).collect())
        .collect();
    let n = faces.len();
    let recipe = MeshRecipe {
        name: "Terrain".into(),
        positions: patch
            .positions
            .iter()
            .map(|p| Point3::new(p[0], p[1], p[2]))
            .collect(),
        faces,
        face_materials: vec![NO_MATERIAL; n],
        face_uv_frames: vec![None; n],
        face_holes: vec![Vec::new(); n],
        base_material: NO_MATERIAL,
        tags: Vec::new(),
        extra: MeshExtra {
            key: Some(0),
            ..MeshExtra::default()
        },
    };
    let mut scene = ImportScene {
        geo: None,
        materials: Vec::new(),
        defs: Vec::new(),
        roots: vec![ImportNode::Mesh(recipe)],
        guides: Vec::new(),
        tags: Vec::new(),
        camera: None,
        scenes: Vec::new(),
        section: None,
        view_style: None,
        extra: Default::default(),
    };
    let class = [("class".to_string(), AttrValue::Text("Terrain".into()))];
    scene.extra.attrs.push((
        ImportAttrTarget::Node(0),
        [(wangungis_scene::NS.to_string(), class.into_iter().collect())]
            .into_iter()
            .collect(),
    ));
    Ok(scene)
}

/// An upright prism read from `object`: the rings of its top face (the outer
/// ring first, then the courtyards) as tile-local corners, and the bottom and
/// top heights. `None` unless the object is one closed shell with exactly one
/// horizontal bottom face and one horizontal top face, both with the same
/// outline (outer ring and holes), and all else vertical.
/// The common height of all `loops`' points: `None` if one is not finite or
/// they differ by more than `RECT_TOL_M`.
fn level(loops: &[Vec<kernel::Point3>]) -> Option<f64> {
    let zs: Vec<f64> = loops.iter().flatten().map(|p| p.z).collect();
    if zs.is_empty() || zs.iter().any(|z| !z.is_finite()) {
        return None;
    }
    let (lo, hi) = zs
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &z| {
            (a.min(z), b.max(z))
        });
    (hi - lo <= wangungis_lod::RECT_TOL_M).then_some(lo + (hi - lo) / 2.0)
}

/// Whether `bottom` is `top` seen from below: as many loops, the outer one
/// (first) with the outer one and the holes one to one, each pair the same
/// corners in the same cyclic order (either direction), all within
/// `RECT_TOL_M` in plan.
fn same_outline(top: &[Vec<kernel::Point3>], bottom: &[Vec<kernel::Point3>]) -> bool {
    let near = |a: &kernel::Point3, b: &kernel::Point3| {
        (a.x - b.x).hypot(a.y - b.y) <= wangungis_lod::RECT_TOL_M
    };
    let same_loop = |t: &Vec<kernel::Point3>, b: &Vec<kernel::Point3>| {
        let m = t.len();
        m == b.len()
            && [true, false].into_iter().any(|forward| {
                (0..m).any(|shift| {
                    (0..m).all(|i| {
                        let j = if forward { shift + i } else { shift + m - i } % m;
                        near(&t[i], &b[j])
                    })
                })
            })
    };
    if top.len() != bottom.len() || top.is_empty() {
        return false;
    }
    if !same_loop(&top[0], &bottom[0]) {
        return false;
    }
    // Holes in any order, but one to one.
    let mut free: Vec<&Vec<kernel::Point3>> = bottom[1..].iter().collect();
    top[1..].iter().all(|t| {
        free.iter()
            .position(|b| same_loop(t, b))
            .map(|at| free.swap_remove(at))
            .is_some()
    })
}

/// Rings (outer first), bottom height, top height of an upright prism.
type PrismRings = (Vec<Vec<[f64; 2]>>, f64, f64);

fn prism_of(doc: &Document, object: ObjectId) -> Option<PrismRings> {
    let obj = doc.object(object)?;
    if obj.watertight() != kernel::WatertightState::Watertight || obj.shells().len() != 1 {
        return None;
    }
    let tol = kernel::tol::NORMAL_DIRECTION;
    let (mut top, mut bottom) = (None, None);
    for face in obj.faces().values() {
        let n = face.plane.normal();
        // Horizontal by the sideways part of the normal (linear in the tilt),
        // not by 1 - z (quadratic, lets a visible tilt through).
        let flat = n.x.hypot(n.y) <= tol;
        let slot = if flat && n.z > 0.0 {
            &mut top
        } else if flat && n.z < 0.0 {
            &mut bottom
        } else if n.z.abs() <= tol {
            continue;
        } else {
            return None;
        };
        if slot.replace(face).is_some() {
            return None;
        }
    }
    let (top, bottom) = (top?, bottom?);
    let loops = |face: &kernel::topo::Face| -> Vec<Vec<kernel::Point3>> {
        std::iter::once(face.outer_loop)
            .chain(face.inner_loops.iter().copied())
            .map(|l| obj.loop_positions(l).collect())
            .collect()
    };
    let (top_loops, bottom_loops) = (loops(top), loops(bottom));
    let (z_top, z_bottom) = (level(&top_loops)?, level(&bottom_loops)?);
    (z_top > z_bottom).then_some(())?;
    same_outline(&top_loops, &bottom_loops).then_some(())?;
    let rings = top_loops
        .iter()
        .map(|l| l.iter().map(|p| [p.x, p.y]).collect())
        .collect();
    Some((rings, z_bottom, z_top))
}

/// Hew's import recipe for one roofed solid: `poly` as one mesh object, with
/// the old object's attributes (plus `wangungis.roof` = `roof`, and
/// `wangungis.roof_overhang` when `overhang` is above 0), tags and name.
fn roof_scene(
    poly: &wangungis_lod::Polyhedron,
    roof: &str,
    overhang: f64,
    attrs: kernel::AttrDict,
    tags: Vec<Vec<String>>,
) -> ImportScene {
    let mut attrs = attrs;
    let ns = attrs.entry(wangungis_scene::NS.to_string()).or_default();
    ns.insert("roof".into(), AttrValue::Text(roof.into()));
    ns.insert("lod".into(), AttrValue::Int(2));
    ns.remove("roof_overhang");
    if overhang > 0.0 {
        ns.insert("roof_overhang".into(), AttrValue::Float(overhang));
    }
    poly_scene(poly, "Roof", attrs, tags)
}

/// Hew's import recipe for `poly` as one mesh object with `attrs` and `tags`.
fn poly_scene(
    poly: &wangungis_lod::Polyhedron,
    name: &str,
    attrs: kernel::AttrDict,
    tags: Vec<Vec<String>>,
) -> ImportScene {
    let n = poly.faces.len();
    let recipe = MeshRecipe {
        name: name.into(),
        positions: poly
            .positions
            .iter()
            .map(|p| Point3::new(p[0], p[1], p[2]))
            .collect(),
        faces: poly.faces.clone(),
        face_materials: vec![NO_MATERIAL; n],
        face_uv_frames: vec![None; n],
        face_holes: poly.face_holes.clone(),
        base_material: NO_MATERIAL,
        tags,
        extra: MeshExtra {
            key: Some(0),
            ..MeshExtra::default()
        },
    };
    let mut scene = ImportScene {
        geo: None,
        materials: Vec::new(),
        defs: Vec::new(),
        roots: vec![ImportNode::Mesh(recipe)],
        guides: Vec::new(),
        tags: Vec::new(),
        camera: None,
        scenes: Vec::new(),
        section: None,
        view_style: None,
        extra: Default::default(),
    };
    scene.extra.attrs.push((ImportAttrTarget::Node(0), attrs));
    scene
}

fn check_roof_reach(key: TileKey, poly: &wangungis_lod::Polyhedron) -> Result<(), EditError> {
    let points: Vec<Point3> = poly
        .positions
        .iter()
        .map(|p| Point3::new(p[0], p[1], p[2]))
        .collect();
    check_reach_3d(key, &points)
}

/// Puts `poly` in `doc`, the tile `key`, as a roof of several parts is put.
/// Whether it can be: in reach, and built by Hew as one closed solid with those
/// faces.
fn roof_builds(doc: &mut Document, key: TileKey, poly: &wangungis_lod::Polyhedron) -> bool {
    let scene = roof_scene(
        poly,
        wangungis_lod::ROOF_PARTS,
        0.0,
        Default::default(),
        Vec::new(),
    );
    check_roof_reach(key, poly).is_ok() && add_solid(doc, None, scene).is_ok()
}

/// Puts the one mesh of `scene` into `doc` as a top-level solid named `name`
/// (or not named). It must come out as one closed solid with exactly the faces
/// asked for, which are returned in the recipe's order.
fn add_solid(
    doc: &mut Document,
    name: Option<String>,
    scene: ImportScene,
) -> Result<(ObjectId, Vec<kernel::FaceId>), EditError> {
    let Some(ImportNode::Mesh(recipe)) = scene.roots.first() else {
        return Err(EditError::Kernel("no mesh to build".into()));
    };
    // Kept: `ingest` takes the scene.
    let asked = MeshRecipe {
        name: String::new(),
        positions: recipe.positions.clone(),
        faces: recipe.faces.clone(),
        face_materials: Vec::new(),
        face_uv_frames: Vec::new(),
        face_holes: recipe.face_holes.clone(),
        base_material: NO_MATERIAL,
        tags: Vec::new(),
        extra: MeshExtra::default(),
    };
    let (report, _) = doc.ingest(scene, Vec::new()).map_err(kernel_err)?;
    let refused = || {
        EditError::Kernel(report.skipped.first().map_or_else(
            || "not built as one closed solid".into(),
            |s| s.reason.clone(),
        ))
    };
    let made = match report.keys.get(&0).map(Vec::as_slice) {
        Some([NodeId::Object(id)])
            if report.objects_created == 1
                && report.watertight == 1
                && report.skipped.is_empty() =>
        {
            *id
        }
        _ => return Err(refused()),
    };
    let faces = doc
        .object(made)
        .and_then(|o| built_faces(o, &asked))
        .ok_or_else(refused)?;
    // Hew names an imported object after its recipe; put the old name (or
    // none) back.
    if doc.object_name(made) != name.as_deref() {
        doc.set_node_name(NodeId::Object(made), name)
            .map_err(kernel_err)?;
    }
    Ok((made, faces))
}

/// Namespace and key of a tag's colour, as text `#rrggbb`.
const COLOR_ATTR: (&str, &str) = ("wangungis", "color");

fn tag_target(path: &[String]) -> AttrTarget {
    AttrTarget::Entity(EntityRef::Tag(path.to_vec()))
}

/// The stored colour value of `path` in `doc`, readable or not.
fn tag_attr(doc: &Document, path: &[String]) -> Option<AttrValue> {
    // `Err` is a tag the tile does not know.
    let dict = doc.attr_get(&tag_target(path)).ok()??;
    dict.get(COLOR_ATTR.0)?.get(COLOR_ATTR.1).cloned()
}

fn decode_color(value: &AttrValue) -> Option<[u8; 3]> {
    let AttrValue::Text(text) = value else {
        return None;
    };
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(hex, 16).ok()?;
    let [_, r, g, b] = n.to_be_bytes();
    Some([r, g, b])
}

/// One Hew step: writes the colour, or removes it, which the tile must have.
fn put_tag_color(
    doc: &mut Document,
    path: &[String],
    value: Option<AttrValue>,
) -> Result<kernel::DocChange, kernel::DocumentError> {
    let (ns, key) = COLOR_ATTR;
    match value {
        Some(value) => {
            // Hew writes only on a tag the document knows. Its visibility stays.
            doc.set_tag_hidden(path.to_vec(), doc.tag_hidden(path));
            doc.attr_set(tag_target(path), ns, key, value)
        }
        None => doc.attr_delete(tag_target(path), ns, Some(key)),
    }
}

/// One entry of the project's undo history.
#[derive(Debug, Clone, PartialEq)]
enum Step {
    /// An edit: its tile, and how many Hew steps it took.
    Edit(TileKey, u32),
    /// One edit that reached several tiles ([`Scene::add_footprints`],
    /// [`Scene::add_terrain`]): each
    /// tile with the Hew steps it took, in the order they were made.
    Batch(Vec<(TileKey, u32)>),
    /// A point cloud moved. It lives outside every document.
    Cloud {
        id: u32,
        from: [f64; 3],
        to: [f64; 3],
    },
}

/// One line of the Outliner.
#[derive(Debug, Clone, PartialEq)]
pub struct OutlineRow {
    pub tile: TileKey,
    pub node: NodeId,
    /// The top-level node it sits under, itself if it is one.
    pub top: NodeId,
    pub depth: usize,
    pub name: String,
    pub kind: &'static str,
    pub has_children: bool,
    /// Hidden by the user, not by a tag.
    pub hidden: bool,
    pub expanded: bool,
}

/// What the Paint Bucket puts on: a flat color, or an image ([`Paint::texture`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Paint {
    pub name: String,
    pub color: Rgba8,
    pub texture: Option<kernel::Texture>,
}

/// The color a labelled face has when no paint is on it.
fn label_color(kind: Surface) -> Rgba8 {
    match kind {
        Surface::Window => Rgba8::rgb(0x9f, 0xc5, 0xe8),
        Surface::Door => Rgba8::rgb(0x8b, 0x5e, 0x3c),
        // A recess side looks like any unpainted wall.
        _ => tessellate::DEFAULT_MATERIAL_RGBA,
    }
}

/// The label on a face, from the name of its material.
fn face_label(doc: &Document, object: ObjectId, face: kernel::FaceId) -> Option<Surface> {
    let material = doc.face_material(object, face)?;
    Surface::from_label(&doc.material(material)?.name)
}

/// The color a face shows: its own paint, else its object's.
fn material_color(doc: &Document, object: ObjectId, face: kernel::FaceId) -> Rgba8 {
    let base = doc.object(object).and_then(|o| o.default_material());
    doc.face_material(object, face)
        .or(base)
        .and_then(|m| doc.material(m))
        .map_or(tessellate::DEFAULT_MATERIAL_RGBA, |m| m.color)
}

/// How a face looks, for one that has to be painted the same.
struct Look {
    color: Rgba8,
    texture: Option<kernel::Texture>,
    /// Where the image sits, for a face of the same direction.
    frame: Option<kernel::UvFrame>,
}

fn look(doc: &Document, object: ObjectId, face: kernel::FaceId) -> Look {
    let base = doc.object(object).and_then(|o| o.default_material());
    let texture = doc
        .face_material(object, face)
        .or(base)
        .and_then(|m| doc.material(m))
        .and_then(|m| m.texture.clone());
    Look {
        color: material_color(doc, object, face),
        frame: texture
            .as_ref()
            .and_then(|_| doc.face_uv_frame(object, face).flatten()),
        texture,
    }
}

/// The palette material of `color` and `texture` with the label of `label`, or
/// with none: a color alone never gives or takes one. Added as `name` if there
/// is none yet.
fn palette(
    doc: &mut Document,
    name: &str,
    color: Rgba8,
    texture: Option<&kernel::Texture>,
    label: Option<Surface>,
) -> kernel::MaterialId {
    let same = doc
        .materials()
        .iter()
        .find(|(_, m)| {
            m.color == color
                && m.texture.as_ref() == texture
                && Surface::from_label(&m.name) == label
        })
        .map(|(id, _)| id);
    same.unwrap_or_else(|| {
        doc.add_material(Material {
            pbr: None,
            name: name.to_owned(),
            color,
            texture: texture.cloned(),
        })
    })
}

/// [`palette`] for the label of `kind`.
fn material_for(doc: &mut Document, kind: Surface, color: Rgba8) -> kernel::MaterialId {
    palette(
        doc,
        kind.label().unwrap_or_default(),
        color,
        None,
        Some(kind),
    )
}

/// [`material_for`] keeping the image of `look`.
fn material_like(doc: &mut Document, kind: Surface, look: &Look) -> kernel::MaterialId {
    let name = kind.label().unwrap_or_default();
    palette(doc, name, look.color, look.texture.as_ref(), Some(kind))
}

/// A face under a ray: `source` is valid in `tile`, `depth` is the distance
/// along the ray (m).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceHit {
    pub tile: TileKey,
    pub source: SnapSource,
    pub depth: f64,
}

/// One building footprint to extrude: a base polygon on z = 0 with `holes`
/// (courtyards, through the whole height) and a `height` up. Project-local
/// meters. Winding does not matter; it is normalized.
#[derive(Debug, Clone, PartialEq)]
pub struct Prism {
    pub outer: Vec<[f64; 2]>,
    pub holes: Vec<Vec<[f64; 2]>>,
    pub height: f64,
    /// Written on the new object under namespace `wangungis`. Keys are the
    /// caller's choice.
    pub attrs: Vec<(String, kernel::AttrValue)>,
}

/// What [`Scene::add_footprints`] did.
#[derive(Debug, Clone, PartialEq)]
pub struct FootprintReport {
    pub added: usize,
    /// Index into the input and why that prism was refused.
    pub failed: Vec<(usize, EditError)>,
}

/// One tile's share of a terrain surface: what `wangungis_io::terrain` gives.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainPatch {
    pub tile: TileKey,
    /// Relative to `tile.center()`, z relative to the project origin's z.
    pub positions: Vec<[f64; 3]>,
    /// Indices into `positions`, counter-clockwise seen from +Z.
    pub triangles: Vec<[u32; 3]>,
}

/// What [`Scene::add_terrain`] did.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainReport {
    /// Triangles that are now in the project.
    pub triangles: usize,
    /// Index into the input and why that patch was refused. Its triangles are
    /// not in `triangles`.
    pub failed: Vec<(usize, EditError)>,
}

/// What [`Scene::draw`] did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drawn {
    pub tile: TileKey,
    /// The free sketch written, if the drawing did not all land on faces.
    pub sketch: Option<SketchId>,
    /// A new region closed, on a sketch or as a split of a face.
    pub closed: bool,
}

/// What Move can pick up. Coordinates are tile-local.
#[derive(Debug, Clone, PartialEq)]
pub enum Movable {
    /// A whole top-level object, group or component instance.
    Node { tile: TileKey, node: NodeId },
    /// A connected drawing on a free sketch. `segments` outlives the id:
    /// drafting a copy rewrites the sketch.
    Island {
        tile: TileKey,
        sketch: SketchId,
        island: SketchIslandId,
        segments: Vec<(Point3, Point3)>,
    },
}

impl Movable {
    pub fn tile(&self) -> TileKey {
        match self {
            Movable::Node { tile, .. } | Movable::Island { tile, .. } => *tile,
        }
    }
}

/// What [`Scene::mirror`] reflects: what Move would pick up, or what Select had
/// picked.
#[derive(Debug, Clone, PartialEq)]
pub enum Selection {
    One(Movable),
    Nodes(TileKey, Vec<NodeId>),
}

/// What the Eraser would remove at a snap.
#[derive(Debug, Clone, PartialEq)]
pub enum Erasable {
    /// A whole top-level solid: its edge is no drawing, so nothing less is valid.
    Node { tile: TileKey, node: NodeId },
    /// A drawn line, free or dividing a solid's face. Tile-local.
    Line {
        tile: TileKey,
        plane: Plane,
        a: Point3,
        b: Point3,
    },
}

/// How far (m) either way from its origin a guide line is drawn and snapped to.
pub(crate) const GUIDE_REACH_M: f64 = 200.0;
/// Half-size (m) of the cross drawn for a guide point.
const GUIDE_CROSS_M: f64 = 0.25;

/// Lines drawn for a picked object at most. Past this the preview is partial,
/// never the edit.
const MAX_PREVIEW_LINES: usize = 5_000;
/// A displacement this short (m) along a sketch's normal keeps it on its plane.
const IN_PLANE: f64 = 1e-6;

/// One shard of a tile: what it holds, tile-local bounds to reject rays cheaply,
/// and its index once a ray has needed it.
#[derive(Default)]
struct Cell {
    nodes: Vec<NodeId>,
    sketches: Vec<SketchId>,
    guides: Vec<kernel::GuideId>,
    lo: Option<[f64; 3]>,
    hi: [f64; 3],
    scene: Option<InferenceScene>,
    /// The index as the last section plane to reach into this cell left it.
    cut: Option<Box<section::CutCell>>,
}

impl Cell {
    /// Where the bounds lie against `h` (tile-local): `Some(true)` wholly
    /// visible, `Some(false)` wholly removed, `None` both.
    fn side(&self, h: HalfSpace) -> Option<bool> {
        let lo = self.lo?;
        let at = |top: bool| {
            let p: [f64; 3] = std::array::from_fn(|k| {
                let n = [h.1.x, h.1.y, h.1.z][k];
                if (n > 0.0) == top { self.hi[k] } else { lo[k] }
            });
            Point3::new(p[0], p[1], p[2])
        };
        if section::visible(h, at(false)) {
            Some(true)
        } else if section::visible(h, at(true)) {
            None
        } else {
            Some(false)
        }
    }

    fn extend(&mut self, points: impl IntoIterator<Item = Point3>) {
        for p in points {
            let q = [p.x, p.y, p.z];
            match &mut self.lo {
                None => {
                    self.lo = Some(q);
                    self.hi = q;
                }
                Some(lo) => {
                    for k in 0..3 {
                        lo[k] = lo[k].min(q[k]);
                        self.hi[k] = self.hi[k].max(q[k]);
                    }
                }
            }
        }
    }

    /// Whether the tile-local unit ray passes near the bounds: within the
    /// height range, close enough in plan view for a pick cone of `cone_tan`
    /// (tangent of its half-angle) to reach, measured at the bounds' far side.
    fn near(&self, origin: Point3, dir: Vec3, [cone_tan, radius]: [f64; 2]) -> bool {
        let Some(lo) = self.lo else { return false };
        let hi = self.hi;
        let c = [
            (lo[0] + hi[0]) / 2.0,
            (lo[1] + hi[1]) / 2.0,
            (lo[2] + hi[2]) / 2.0,
        ];
        let half = (hi[0] - lo[0]).hypot(hi[1] - lo[1]).hypot(hi[2] - lo[2]) / 2.0;
        let dist = (origin.x - c[0])
            .hypot(origin.y - c[1])
            .hypot(origin.z - c[2]);
        let m = cone_tan * (dist + half) + radius + 1e-3;
        // Ray span inside the height range.
        // A parallel ray may start any distance behind the model: no fixed end.
        let (mut t0, mut t1) = (0.0f64, dist + half + m);
        if dir.z.abs() > 1e-12 {
            let a = (lo[2] - m - origin.z) / dir.z;
            let b = (hi[2] + m - origin.z) / dir.z;
            t0 = t0.max(a.min(b));
            t1 = t1.min(a.max(b));
        } else if origin.z < lo[2] - m || origin.z > hi[2] + m {
            return false;
        }
        if t0 > t1 {
            return false;
        }
        // Closest approach of that span to the center, in plan view.
        let d2 = dir.x * dir.x + dir.y * dir.y;
        let (vx, vy) = (c[0] - origin.x, c[1] - origin.y);
        let t = if d2 > 0.0 {
            ((vx * dir.x + vy * dir.y) / d2).clamp(t0, t1)
        } else {
            t0
        };
        let gap = (vx - t * dir.x).hypot(vy - t * dir.y);
        gap <= (hi[0] - lo[0]).hypot(hi[1] - lo[1]) / 2.0 + m
    }
}

/// A tile's cells, by index on the [`CELL_M`] grid of the tile frame.
type Cells = BTreeMap<(i32, i32), Cell>;

pub struct Scene {
    project: Project,
    /// Dropped when the tile changes; rebuilt on the next ray near it.
    cells: BTreeMap<TileKey, Cells>,
    /// No geometry: answers pure-direction snaps (project axes, axis locks).
    base: InferenceScene,
    /// The view's face style, as every cell's scene gets it.
    face_policy: FacePolicy,
    /// Set only inside [`Scene::snap_whole`].
    whole: bool,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// A cloud changed place since [`Scene::take_clouds_moved`] last asked.
    clouds_moved: bool,
    dirty: BTreeSet<TileKey>,
    /// The drawing that belongs to the open session. Hew does not say for a
    /// group, except by closing it on a copy, so this is kept across hovers.
    open_sketches: Vec<SketchId>,
    /// The project's point clouds. Never edited, never in the file.
    pub clouds: CloudSet,
    /// Set on the Push/Pull preview's copy when the next edit cannot leave the
    /// kernel frame, so that [`Scene::guard_reach`] need not look at every point.
    within_reach: bool,
    /// Set on the Push/Pull preview's copy. It holds one tile, so there are no
    /// tags hidden elsewhere to follow, and finding that out walks every node.
    /// What the open group owns is not asked anew after an edit either.
    trial: bool,
}

/// The sketches an open session owns. Costs a copy of the tile for a group.
// ponytail: once per edit in a session; incremental if big tiles feel it.
fn open_sketches(doc: &Document) -> Vec<SketchId> {
    // Innermost only: closing the frames around a group too would pack it away.
    if let Some(group) = doc.group_session_group() {
        let mut closed = doc.clone();
        return match closed.close_innermost_session() {
            Ok(_) => closed.group_member_sketches(group),
            Err(_) => Vec::new(),
        };
    }
    doc.explode_session_sketches().unwrap_or_default()
}

fn offset(p: Point3, c: [f64; 3]) -> Point3 {
    Point3::new(p.x - c[0], p.y - c[1], p.z - c[2])
}

fn onset(p: Point3, c: [f64; 3]) -> Point3 {
    Point3::new(p.x + c[0], p.y + c[1], p.z + c[2])
}

/// The plane of the two faces `edge` divides, when they lie on one plane facing
/// the same way: such an edge is drawing, any other holds the solid together.
fn dividing_plane(object: &kernel::Object, edge: kernel::EdgeId) -> Option<Plane> {
    let he = object.half_edges().values().find(|h| h.edge == edge)?;
    let twin = &object.half_edges()[he.twin?];
    let (f, g) = (
        object.loops()[he.loop_id].face,
        object.loops()[twin.loop_id].face,
    );
    let (p, q) = (object.faces()[f].plane, object.faces()[g].plane);
    let same = f != g
        && p.normal().dot(q.normal()) > 1.0 - IN_PLANE
        && p.signed_distance(q.point()).abs() <= IN_PLANE;
    same.then_some(p)
}

/// The reflection about the plane through `center` perpendicular to `axis`.
pub(crate) fn mirroring_about(center: Point3, axis: Axis) -> Transform {
    let to = center - Point3::ORIGIN;
    let factors = match axis {
        Axis::X => Vec3::new(-1.0, 1.0, 1.0),
        Axis::Y => Vec3::new(1.0, -1.0, 1.0),
        Axis::Z => Vec3::new(1.0, 1.0, -1.0),
    };
    Transform::translation(-to)
        .then(&Transform::scale(factors))
        .then(&Transform::translation(to))
}

/// `t`, given in project-local coordinates, as seen from a tile centered at `c`.
fn tile_transform(t: &Transform, c: [f64; 3]) -> Transform {
    let to = Vec3::new(c[0], c[1], c[2]);
    Transform::translation(to)
        .then(t)
        .then(&Transform::translation(-to))
}

fn shifted_plane(plane: Plane, c: [f64; 3]) -> Result<Plane, kernel::MathError> {
    Plane::from_point_normal(offset(plane.point(), c), plane.normal())
}

/// The cell holding `points`, by the center of their plan bounds, with its
/// bounds grown to cover them. `None` for no points.
fn place(cells: &mut Cells, points: Vec<Point3>) -> Option<&mut Cell> {
    let (first, rest) = points.split_first()?;
    let (mut lo, mut hi) = ([first.x, first.y], [first.x, first.y]);
    for p in rest {
        lo = [lo[0].min(p.x), lo[1].min(p.y)];
        hi = [hi[0].max(p.x), hi[1].max(p.y)];
    }
    let at = |k: usize| ((lo[k] + hi[k]) / 2.0 / CELL_M).floor() as i32;
    let cell = cells.entry((at(0), at(1))).or_default();
    cell.extend(points);
    Some(cell)
}

/// Sorts a tile's visible nodes and sketches into cells. Nothing is indexed yet.
fn partition(doc: &Document) -> Cells {
    let mut cells = Cells::new();
    for node in doc.top_level_nodes() {
        if node_visible(doc, node)
            && let Some(cell) = place(&mut cells, node_points(doc, node))
        {
            cell.nodes.push(node);
        }
    }
    for id in doc.visible_sketch_ids() {
        let Some(sk) = doc.sketch(id) else { continue };
        let points = sk
            .edges()
            .values()
            .flat_map(|e| [e.from, e.to])
            .map(|v| sk.vertices()[v].position)
            .collect();
        if let Some(cell) = place(&mut cells, points) {
            cell.sketches.push(id);
        }
    }
    for id in doc.guide_ids() {
        if !doc.guide_shown(id) {
            continue;
        }
        let Some(guide) = doc.guide(id) else { continue };
        if let Some(cell) = place(&mut cells, guide_extent(guide)) {
            cell.guides.push(id);
        }
    }
    cells
}

/// The two ends of what is drawn and snapped to for `guide`.
fn guide_extent(guide: &kernel::Guide) -> Vec<Point3> {
    match guide {
        kernel::Guide::Line {
            origin, direction, ..
        } => vec![
            *origin - *direction * GUIDE_REACH_M,
            *origin + *direction * GUIDE_REACH_M,
        ],
        kernel::Guide::Point { position } => vec![*position],
    }
}

/// Everything drawn connected to `path`, as a Follow Me route.
fn follow_route(
    doc: &Document,
    path: (SketchId, kernel::SketchEdgeId),
) -> Result<kernel::FollowMePath, EditError> {
    let sk = doc
        .sketch(path.0)
        .ok_or(EditError::Kernel(t("error.sketch_missing").into()))?;
    let island = sk
        .island_of_edge(path.1)
        .and_then(|i| sk.islands().get(i))
        .ok_or(EditError::Kernel(t("error.line_missing").into()))?;
    Ok(kernel::FollowMePath::SketchEdges {
        sketch: path.0,
        edges: island.edges.clone(),
    })
}

/// The inference over one cell. Project axes are the base scene's job.
fn build_cell(doc: &Document, cell: &Cell) -> InferenceScene {
    let mut s = InferenceScene::new();
    s.set_axes_enabled(false);
    for &node in &cell.nodes {
        for o in doc.leaf_objects_under(node) {
            if let Some(obj) = doc.object(o)
                && node_visible(doc, NodeId::Object(o))
            {
                s.add_object(o, obj, &Transform::IDENTITY);
            }
        }
        for inst in doc.leaf_instances_under(node) {
            let (Some(def), Some(pose)) = (doc.instance_def(inst), doc.instance_pose(inst)) else {
                continue;
            };
            if !node_visible(doc, NodeId::Instance(inst)) {
                continue;
            }
            let shown = def_placements_shown(doc, def);
            for ((m, local), shown) in doc.expanded_def_placements(def).into_iter().zip(shown) {
                if shown && let Some(obj) = doc.object(m) {
                    if !s.has_def_member(m) {
                        s.set_def_member(m, obj);
                    }
                    s.add_placement(inst, m, &local.then(&pose));
                }
            }
        }
    }
    for &id in &cell.sketches {
        let Some(sk) = doc.sketch(id) else { continue };
        let pos = |v: kernel::SketchVertexId| sk.vertices()[v].position;
        let edges: Vec<_> = sk
            .edges()
            .iter()
            .map(|(e, edge)| (e, edge.curve, pos(edge.from), pos(edge.to)))
            .collect();
        s.add_sketch_edges(id, &edges);
        let mut seen = BTreeSet::new();
        let verts: Vec<_> = sk
            .edges()
            .values()
            .flat_map(|e| [e.from, e.to])
            .filter(|v| seen.insert(*v))
            .map(|v| (v, pos(v)))
            .collect();
        s.add_sketch_vertices(id, &verts);
        let faces: Vec<_> = sk
            .regions()
            .iter()
            .filter(|(_, r)| !r.faceless)
            .map(|(rid, r)| inference::SketchRegionFace {
                region: rid,
                plane: sk.plane(),
                boundary: r.outer.iter().map(|v| pos(*v)).collect(),
                holes: r
                    .holes
                    .iter()
                    .map(|h| h.iter().map(|v| pos(*v)).collect())
                    .collect(),
            })
            .collect();
        s.add_sketch_faces(id, &faces);
    }
    for &id in &cell.guides {
        if let Some(guide) = doc.guide(id) {
            s.add_guide(id, guide);
        }
    }
    s
}

/// Builds what the plane leaves of a cell, unless it is already that.
fn refresh_cut(doc: &Document, cell: &mut Cell, h: HalfSpace, policy: FacePolicy) {
    if cell.cut.as_ref().is_none_or(|c| c.plane != h) {
        let mut part = section::build_cut_cell(doc, cell, h);
        part.scene.set_face_policy(policy);
        cell.cut = Some(Box::new(part));
    }
}

impl Scene {
    pub fn new(project: Project) -> Self {
        Scene {
            project,
            cells: BTreeMap::new(),
            base: InferenceScene::new(),
            face_policy: FacePolicy::default(),
            whole: false,
            undo: Vec::new(),
            redo: Vec::new(),
            clouds_moved: false,
            dirty: BTreeSet::new(),
            open_sketches: Vec::new(),
            clouds: CloudSet::default(),
            within_reach: false,
            trial: false,
        }
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    /// Whether faces hide what is behind them, and whether they can be picked:
    /// Hew's rule per cell, and the same across cells. Indexes stay as they are.
    pub fn set_face_policy(&mut self, policy: FacePolicy) {
        self.face_policy = policy;
        for cell in self.cells.values_mut().flat_map(Cells::values_mut) {
            if let Some(scene) = &mut cell.scene {
                scene.set_face_policy(policy);
            }
            if let Some(cut) = &mut cell.cut {
                cut.scene.set_face_policy(policy);
            }
        }
    }

    /// The side of the section plane that shows: a point on the plane and the
    /// unit normal into it, project-local. `None` while nothing is cut. Picking,
    /// snapping and box selection all ask this.
    pub fn cut(&self) -> Option<HalfSpace> {
        let s = self.project.section().filter(|s| s.active && !self.whole)?;
        let [x, y, z] = s.point;
        let [i, j, k] = s.normal;
        Some((Point3::new(x, y, z), Vec3::new(-i, -j, -k)))
    }

    /// [`Scene::snap`] on the model as if nothing were cut: what a dragged
    /// section plane takes its distance from, so that it cannot stick to its
    /// own outline.
    pub(crate) fn snap_whole(&mut self, query: &SnapQuery) -> Option<Hit> {
        self.whole = true;
        let hit = self.snap(query);
        self.whole = false;
        hit
    }

    /// The unit normal of the face `hit` names, project-local; `at` tells the
    /// placements of a component apart. Its sign is not to be relied on: a mirrored
    /// placement turns it. `None` for a cut fill.
    pub(crate) fn face_normal(&self, hit: &FaceHit, at: Point3) -> Option<Vec3> {
        let inference::ElementRef::Face(id) = hit.source.element else {
            return None;
        };
        let doc = self.project.tiles.get(&hit.tile)?;
        let object = doc.object(hit.source.object)?;
        let face = object.faces().get(id)?;
        let Some(inst) = hit.source.instance else {
            return Some(face.plane.normal());
        };
        let at = offset(at, hit.tile.center());
        let pose = doc.instance_pose(inst)?;
        doc.expanded_def_placements(doc.instance_def(inst)?)
            .into_iter()
            .filter(|(m, _)| *m == hit.source.object)
            .filter_map(|(_, local)| {
                let t = local.then(&pose);
                let ring: Vec<_> = object
                    .loop_positions(face.outer_loop)
                    .map(|p| t.apply_point(p))
                    .collect();
                let n = section::newell(&ring)?;
                let near = (at - ring[0]).dot(n).abs() <= 1e-3;
                // Another placement's plane may run through `at` too.
                near.then(|| (section::within(n, &section::closed(&ring), at), n))
            })
            .max_by_key(|(on, _)| *on)
            .map(|(_, n)| n)
    }

    /// Sets, changes or removes the project's CRS and origin
    /// ([`Project::set_origin`]): geometry stays, no undo step.
    pub fn set_origin(&mut self, origin: Option<ProjectOrigin>) -> Result<(), EditError> {
        self.project.set_origin(origin).map_err(EditError::from)
    }

    /// Places, moves or removes the section plane. View state: no undo step.
    pub fn set_section(&mut self, section: Option<SectionPlane>) -> Result<(), EditError> {
        self.project.set_section(section).map_err(EditError::from)
    }

    /// Where the plane runs across the faces of solids, project-local: what a
    /// view without the fill draws.
    pub fn cut_outline(&mut self) -> Vec<(Point3, Point3)> {
        let Some(cut) = self.cut() else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        for (&key, doc) in &self.project.tiles {
            let c = key.center();
            let h = (offset(cut.0, c), cut.1);
            for cell in self
                .cells
                .entry(key)
                .or_insert_with(|| partition(doc))
                .values_mut()
            {
                if cell.side(h) == Some(false) {
                    continue;
                }
                if cell.side(h).is_none() {
                    refresh_cut(doc, cell, h, self.face_policy);
                    let part = cell.cut.as_ref().expect("just built");
                    lines.extend(
                        part.outline
                            .iter()
                            .map(|(a, b)| (onset(*a, c), onset(*b, c))),
                    );
                }
            }
        }
        lines
    }

    /// The box around everything that is indexed or in a cloud, project-local.
    pub fn model_bounds(&mut self) -> Option<([f64; 3], [f64; 3])> {
        let mut all = self.clouds.bounds();
        for (&key, doc) in &self.project.tiles {
            let c = key.center();
            let cells = self.cells.entry(key).or_insert_with(|| partition(doc));
            for cell in cells.values() {
                let Some(lo) = cell.lo else { continue };
                let (lo, hi) = (
                    std::array::from_fn(|k| lo[k] + c[k]),
                    std::array::from_fn(|k| cell.hi[k] + c[k]),
                );
                all = Some(all.map_or((lo, hi), |(a, b): ([f64; 3], [f64; 3])| {
                    (
                        std::array::from_fn(|k| a[k].min(lo[k])),
                        std::array::from_fn(|k| b[k].max(hi[k])),
                    )
                }));
            }
        }
        all
    }

    /// Tiles changed since the last call, for the renderer to rebuild.
    pub fn take_dirty(&mut self) -> BTreeSet<TileKey> {
        std::mem::take(&mut self.dirty)
    }

    /// Every tag in the project, sorted by its slash-separated path, with whether
    /// it is hidden and its colour. Walks every node: call it when something
    /// changed, not every frame.
    pub fn tags(&self) -> Vec<(String, bool, Option<[u8; 3]>)> {
        let mut tags = BTreeMap::<Vec<String>, bool>::new();
        for doc in self.project.tiles.values() {
            for (path, hidden) in doc.tag_meta() {
                tags.entry(path.to_vec())
                    .and_modify(|h| *h |= hidden)
                    .or_insert(hidden);
            }
            // Repeats are harmless, and a dedup here would be quadratic in a city.
            let mut nodes: Vec<NodeId> = doc
                .live_object_ids()
                .into_iter()
                .map(NodeId::Object)
                .chain(doc.group_ids().into_iter().map(NodeId::Group))
                .chain(doc.instance_ids().into_iter().map(NodeId::Instance))
                .collect();
            for component in doc.component_ids() {
                nodes.extend(doc.def_member_nodes(component).unwrap_or_default());
            }
            let mut at = 0;
            while at < nodes.len() {
                if let NodeId::Group(group) = nodes[at] {
                    nodes.extend(doc.group_members(group).unwrap_or_default());
                }
                at += 1;
            }
            for node in nodes {
                for path in doc.node_tags(node) {
                    let hidden = doc.tag_hidden(path);
                    tags.entry(path.clone())
                        .and_modify(|h| *h |= hidden)
                        .or_insert(hidden);
                }
            }
        }
        let colors = self.tag_colors();
        tags.into_iter()
            .map(|(path, hidden)| {
                let color = colors.get(&path).copied();
                (path.join("/"), hidden, color)
            })
            .collect()
    }

    /// The colour of each tag that has one. Where tiles differ, as in a file
    /// from elsewhere, the first tile in key order wins.
    pub fn tag_colors(&self) -> BTreeMap<Vec<String>, [u8; 3]> {
        let mut colors = BTreeMap::new();
        for doc in self.project.tiles.values() {
            for (path, _) in doc.tag_meta() {
                if let Some(color) = tag_attr(doc, path).and_then(|v| decode_color(&v)) {
                    colors.entry(path.to_vec()).or_insert(color);
                }
            }
        }
        colors
    }

    /// Gives a tag a colour, or takes it away with `None`, in every tile. One
    /// project undo step; none when every tile already has that value.
    pub fn set_tag_color(&mut self, name: &str, color: Option<[u8; 3]>) -> Result<(), EditError> {
        if self.session().is_some() {
            return Err(EditError::OutOfScope);
        }
        let path = tag_path(name)?;
        let value = color.map(|[r, g, b]| AttrValue::Text(format!("#{r:02x}{g:02x}{b:02x}")));
        let mut steps: Vec<(TileKey, u32)> = Vec::new();
        let tiles: Vec<_> = self.project.tiles.keys().copied().collect();
        for tile in tiles {
            let doc = self.project.tiles.get_mut(&tile).expect("listed tile");
            if tag_attr(doc, &path) == value {
                continue;
            }
            if let Err(e) = put_tag_color(doc, &path, value.clone()) {
                for (tile, _) in steps.into_iter().rev() {
                    let doc = self.project.tiles.get_mut(&tile).expect("changed tile");
                    doc.undo().map_err(kernel_err)?;
                }
                self.redo.clear();
                return Err(kernel_err(e));
            }
            steps.push((tile, 1));
        }
        if steps.is_empty() {
            return Ok(());
        }
        for &(tile, _) in &steps {
            self.touch(tile);
        }
        self.undo.push(Step::Batch(steps));
        self.redo.clear();
        Ok(())
    }

    /// Sets tag visibility in every tile. This is view state, not undoable.
    pub fn set_tag_hidden(&mut self, name: &str, hidden: bool) -> Result<(), EditError> {
        let path = tag_path(name)?;
        let tiles: Vec<_> = self.project.tiles.keys().copied().collect();
        for tile in tiles {
            self.project
                .tiles
                .get_mut(&tile)
                .expect("listed tile")
                .set_tag_hidden(path.clone(), hidden);
            self.touch(tile);
        }
        Ok(())
    }

    /// Gives one tag to selected nodes as one project undo step.
    pub fn tag_nodes(
        &mut self,
        tile: TileKey,
        nodes: &[NodeId],
        name: &str,
    ) -> Result<(), EditError> {
        self.edit_node_tag(tile, nodes, name, true)
    }

    /// Takes one tag from selected nodes as one project undo step.
    pub fn untag_nodes(
        &mut self,
        tile: TileKey,
        nodes: &[NodeId],
        name: &str,
    ) -> Result<(), EditError> {
        self.edit_node_tag(tile, nodes, name, false)
    }

    fn edit_node_tag(
        &mut self,
        tile: TileKey,
        nodes: &[NodeId],
        name: &str,
        add: bool,
    ) -> Result<(), EditError> {
        self.check_nodes(tile, nodes)?;
        let path = tag_path(name)?;
        let doc = self.project.tile_mut(tile)?;
        let mut made = 0;
        for &node in nodes {
            let has = doc.node_tags(node).contains(&path);
            let result = if add {
                doc.add_node_tag(node, path.clone())
            } else {
                doc.remove_node_tag(node, &path)
            };
            if let Err(e) = result {
                for _ in 0..made {
                    doc.undo().map_err(kernel_err)?;
                }
                self.redo.clear();
                return Err(kernel_err(e));
            }
            if has != add {
                made += 1;
            }
        }
        if made > 0 {
            self.record_steps(tile, made);
        }
        Ok(())
    }

    /// Renames a tag across every tile, one project undo step per changed tile.
    pub fn rename_tag(&mut self, old: &str, new: &str) -> Result<(), EditError> {
        if self.session().is_some() {
            return Err(EditError::OutOfScope);
        }
        let old = tag_path(old)?;
        let new = tag_path(new)?;
        self.edit_project_tags(|doc| doc.rename_tag(&old, new.clone()))
    }

    /// Deletes a tag across every tile, one project undo step per changed tile.
    pub fn delete_tag(&mut self, name: &str) -> Result<(), EditError> {
        if self.session().is_some() {
            return Err(EditError::OutOfScope);
        }
        let path = tag_path(name)?;
        self.edit_project_tags(|doc| doc.delete_tag(&path))
    }

    fn edit_project_tags(
        &mut self,
        mut edit: impl FnMut(&mut Document) -> Result<kernel::DocChange, kernel::DocumentError>,
    ) -> Result<(), EditError> {
        let tiles: Vec<_> = self.project.tiles.keys().copied().collect();
        let mut changed = Vec::new();
        for tile in tiles {
            let doc = self.project.tiles.get_mut(&tile).expect("listed tile");
            let before = doc.save();
            if let Err(e) = edit(doc) {
                for tile in changed.into_iter().rev() {
                    self.project
                        .tiles
                        .get_mut(&tile)
                        .expect("changed tile")
                        .undo()
                        .map_err(kernel_err)?;
                }
                self.redo.clear();
                return Err(kernel_err(e));
            }
            if doc.save() != before {
                changed.push(tile);
            }
        }
        for tile in changed {
            self.record(tile);
        }
        Ok(())
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// How many steps there are to undo.
    pub(crate) fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Tiles whose geometry can lie near the ray in plan view.
    fn tiles_near(&self, ray: &PickRay, [cone_tan, radius]: [f64; 2]) -> Vec<TileKey> {
        let o = [ray.origin.x, ray.origin.y];
        let d = [ray.direction.x, ray.direction.y];
        let dd = d[0] * d[0] + d[1] * d[1];
        self.project
            .tiles
            .keys()
            .copied()
            .filter(|key| {
                let c = key.center();
                let v = [c[0] - o[0], c[1] - o[1]];
                let t = if dd > 0.0 {
                    ((v[0] * d[0] + v[1] * d[1]) / dd).max(0.0)
                } else {
                    0.0
                };
                let gap = (v[0] - t * d[0]).hypot(v[1] - t * d[1]);
                let far = v[0].hypot(v[1]).hypot(ray.origin.z) + KERNEL_FRAME_BOUND_M;
                gap <= KERNEL_FRAME_BOUND_M + cone_tan * far + radius
            })
            .collect()
    }

    /// Runs `visit` on every cell near the unit ray, indexing it first if
    /// needed. `visit` gets the tile, the cell's index, and with `snapping` what
    /// the section plane left of a cell it reaches into. Cells wholly removed are
    /// passed over; without `snapping` the others are indexed whole, for rays
    /// that are clipped instead.
    fn for_cells_near(
        &mut self,
        ray: &PickRay,
        spread: [f64; 2],
        snapping: bool,
        mut visit: impl FnMut(TileKey, &InferenceScene, Option<&section::CutCell>),
    ) {
        let policy = self.face_policy;
        let cut = self.cut();
        for key in self.tiles_near(ray, spread) {
            let doc = &self.project.tiles[&key];
            let origin = offset(ray.origin, key.center());
            let cells = self.cells.entry(key).or_insert_with(|| partition(doc));
            for cell in cells.values_mut() {
                if cell.near(origin, ray.direction, spread) {
                    let h = cut.map(|(o, n)| (offset(o, key.center()), n));
                    let side = h.map_or(Some(true), |h| cell.side(h));
                    if side == Some(false) {
                        continue;
                    }
                    if let (true, None, Some(h)) = (snapping, side, h) {
                        refresh_cut(doc, cell, h, policy);
                        let part = cell.cut.as_deref().expect("just built");
                        visit(key, &part.scene, Some(part));
                        continue;
                    }
                    if cell.scene.is_none() {
                        let mut scene = build_cell(doc, cell);
                        scene.set_face_policy(policy);
                        cell.scene = Some(scene);
                    }
                    visit(key, cell.scene.as_ref().expect("just built"), None);
                }
            }
        }
    }

    /// Hew's snap resolve across tiles. `query` is project-local; its aperture is a
    /// cone (perspective) or a cylinder (parallel).
    ///
    /// Each cell's answer is already right about that cell; what crosses cells
    /// is the choice between answers and occlusion. Answers rank as Hew ranks
    /// inside one scene (group, then weighted angle — in a cylinder, distance to
    /// the ray — in ties of one pixel, then kind, then depth),
    /// except that Hew's "reach never steals" guard is not visible from outside.
    pub fn snap(&mut self, query: &SnapQuery) -> Option<Hit> {
        let dir = query.ray.direction.normalized().ok()?;
        let ray = PickRay {
            origin: query.ray.origin,
            direction: dir,
        };
        let reach = SnapKind::ALL
            .iter()
            .map(|k| query.weights.reach(*k, 1.0))
            .fold(1.0, f64::max);
        let parallel = query.aperture_mode == ApertureMode::Cylinder;
        // The widest reach: [cone tangent, cylinder radius], one of them zero.
        let widest = query.aperture * reach;
        let spread = if parallel {
            [0.0, widest]
        } else if widest < 1.5 {
            [widest.tan(), 0.0]
        } else {
            // Past 1.5 rad the cone is nearly a half-space: rule nothing out.
            [f64::INFINITY, 0.0]
        };
        // What a candidate is off the ray by, as Hew measures it.
        let off = move |to: Vec3| {
            let across = to.cross(dir).length();
            if parallel {
                across
            } else {
                across.atan2(to.dot(dir))
            }
        };

        let mut found: Vec<(u8, f64, f64, Hit, Point3)> = Vec::new();
        // Hew ignores a lock without an anchor.
        let locked = query.lock.is_some() && query.anchor.is_some();
        let offer = |found: &mut Vec<_>, key: TileKey, mut snap: Snap| {
            let c = key.center();
            snap.position = onset(snap.position, c);
            snap.projected_from = snap.projected_from.map(|p| onset(p, c));
            // Under a lock the position is on the line; what the cursor aimed
            // at is where it was projected from.
            let aim = snap.projected_from.unwrap_or(snap.position);
            let to = aim - ray.origin;
            let depth = to.dot(dir);
            let angle = off(to) / query.weights.weight(snap.kind);
            // Every scene answers a lock with its bare line when it has nothing:
            // that answer must not beat real geometry from another cell.
            // Doubled, to leave a rank between Hew's for a point cloud's point.
            let rank = if locked && snap.projected_from.is_none() {
                u8::MAX
            } else {
                snap.kind.rank_group() * 2
            };
            let hit = Hit {
                tile: key,
                snap,
                cloud: None,
            };
            found.push((rank, angle, depth, hit, aim));
        };
        let unit = SnapQuery { ray, ..*query };
        // The answers without the lock, for the crossings: a lock culls a line
        // it runs along, and hides the direction of the others. Without the
        // anchor too: its axes are only offered when nothing is locked.
        let mut unlocked = Vec::new();
        if let Some(snap) = self.base.resolve(&unit) {
            offer(&mut found, TileKey::ORIGIN, snap);
        }
        if locked
            && let Some(snap) = self.base.resolve(&SnapQuery {
                lock: None,
                anchor: None,
                ..unit
            })
        {
            offer(&mut unlocked, TileKey::ORIGIN, snap);
        }
        self.for_cells_near(&ray, spread, true, |key, scene, part| {
            let c = key.center();
            // A cut cell's answers come without provenance, and its stand-in
            // faces are no targets: the clipped face pick answers for those.
            let named = |mut snap: Snap| {
                let Some(part) = part else {
                    return Some(snap);
                };
                if snap
                    .sketch_region_source
                    .is_some_and(|s| s.0 == SketchId::default())
                {
                    if !locked {
                        return None;
                    }
                    // Only a point to project on the locked line, nobody's face.
                    snap.sketch_region_source = None;
                    return Some(snap);
                }
                if snap.source.is_none()
                    && snap.sketch_source.is_none()
                    && snap.sketch_region_source.is_none()
                {
                    let p = snap.position;
                    snap.source = part
                        .edges
                        .iter()
                        .find(|e| on_segment(p, e.0, e.1))
                        .map(|e| e.2);
                }
                Some(snap)
            };
            let plane = query
                .constraint_plane
                .and_then(|p| shifted_plane(p, c).ok());
            let local = SnapQuery {
                ray: PickRay {
                    origin: offset(ray.origin, c),
                    direction: dir,
                },
                anchor: query.anchor.map(|a| offset(a, c)),
                constraint_plane: plane,
                ..*query
            };
            if let Some(snap) = scene.resolve(&local).and_then(named) {
                offer(&mut found, key, snap);
            }
            if locked
                && let Some(snap) = scene
                    .resolve(&SnapQuery {
                        lock: None,
                        anchor: None,
                        ..local
                    })
                    .and_then(named)
            {
                offer(&mut unlocked, key, snap);
            }
        });
        let mut lines: Vec<_> = if locked { &unlocked } else { &found }.iter().collect();
        // In angle order, so a crossing names its nearer line first.
        lines.sort_by(|a, b| a.1.total_cmp(&b.1));
        let answers: Vec<&Hit> = lines.iter().map(|f| &f.3).collect();
        for hit in crossing::crossings(&self.project, query, &answers) {
            // Already project-local.
            offer(&mut found, TileKey::ORIGIN, hit.snap);
            if let Some(last) = found.last_mut() {
                last.3.tile = hit.tile;
            }
        }
        // Faces the cut went through, and its fill, are not in the cut index.
        if self.cut().is_some()
            && !locked
            && query.constraint_plane.is_none()
            && let Some(face) = self.pick_face(&ray)
        {
            let c = face.tile.center();
            let position = ray.origin + dir * face.depth;
            offer(
                &mut found,
                face.tile,
                Snap {
                    position: offset(position, c),
                    kind: SnapKind::OnFace,
                    source: Some(face.source),
                    sketch_source: None,
                    sketch_region_source: None,
                    sketch_curve_source: None,
                    direction: None,
                    projected_from: None,
                    crossed_edge: None,
                    pierced_face: None,
                    meeting_line: None,
                },
            );
        }
        if let Some(hit) = self.cloud_snap(&unit) {
            let aim = hit.snap.projected_from.unwrap_or(hit.snap.position);
            let to = aim - ray.origin;
            let depth = to.dot(dir);
            let angle = off(to);
            // Geometry on the model outranks it, down to edges. Faces do not: a
            // face behind the cloud would take the point away from under the ray.
            found.push((
                SnapKind::OnFace.rank_group() * 2 - 1,
                angle,
                depth,
                hit,
                aim,
            ));
        }
        found.sort_by(|a, b| {
            let bucket = |d: f64| rank_distance_bucket(d, query.aperture * RANK_TIE_FRACTION);
            a.0.cmp(&b.0)
                .then(bucket(a.1).cmp(&bucket(b.1)))
                .then(a.3.snap.kind.cmp(&b.3.snap.kind))
                .then(a.2.total_cmp(&b.2))
        });
        let cut = self.cut();
        for (rank, _, _, mut hit, aim) in found {
            // Axes, crossings: whatever else aims at the removed side.
            if rank != u8::MAX && cut.is_some_and(|h| !section::visible(h, aim)) {
                continue;
            }
            // In parallel there is no one eye: the point is seen from straight
            // behind it.
            let from = if parallel {
                aim - dir * (aim - ray.origin).dot(dir)
            } else {
                ray.origin
            };
            let free = query.see_through_points || rank == u8::MAX || !self.is_occluded(from, aim);
            if free {
                // Where two faces meet Hew names either: take the one aimed at.
                if hit.snap.meeting_line.is_some()
                    && let Some(face) = self.pick_face(&ray)
                    && matches!(face.source.element, inference::ElementRef::Face(_))
                {
                    hit.tile = face.tile;
                    hit.snap.source = Some(face.source);
                    hit.snap.sketch_region_source = None;
                }
                return Some(hit);
            }
        }
        None
    }

    /// The cloud's point under a ray, whatever else is there.
    pub fn cloud_under(&self, ray: PickRay, aperture: impl Into<Aperture>) -> Option<Hit> {
        let aperture = aperture.into();
        let unit = PickRay {
            origin: ray.origin,
            direction: ray.direction.normalized().ok()?,
        };
        self.cloud_snap(&SnapQuery {
            ray: unit,
            anchor: None,
            lock: None,
            aperture: aperture.size,
            aperture_mode: aperture.mode,
            constraint_plane: None,
            weights: inference::SnapWeights::default(),
            soft_axis_aperture_scale: None,
            off_plane_points: false,
            see_through_points: false,
        })
    }

    /// The cloud's point under a unit ray. Under a lock or on a drawing plane it
    /// lands on that line or plane, and says where it came from.
    fn cloud_snap(&self, query: &SnapQuery) -> Option<Hit> {
        let o = query.ray.origin;
        let d = query.ray.direction;
        let (o, d) = ([o.x, o.y, o.z], [d.x, d.y, d.z]);
        let cut = self.cut();
        let keep =
            |p: [f64; 3]| cut.is_none_or(|h| section::visible(h, Point3::new(p[0], p[1], p[2])));
        let (id, at) = self.clouds.pick_where(
            o,
            d,
            query.aperture,
            query.aperture_mode == ApertureMode::Cylinder,
            &keep,
        )?;
        let point = Point3::new(at[0], at[1], at[2]);
        let on_line = match (query.lock, query.anchor) {
            (Some(lock), Some(anchor)) => {
                let along = match lock {
                    SnapLock::Axis(axis) => axis.unit(),
                    SnapLock::Direction(v) => v.normalized().ok()?,
                };
                Some(anchor + along * (point - anchor).dot(along))
            }
            _ => None,
        };
        let on_plane = query
            .constraint_plane
            .map(|p| point - p.normal() * p.signed_distance(point));
        let position = on_line.or(on_plane).unwrap_or(point);
        Some(Hit {
            tile: TileKey::of([position.x, position.y]),
            snap: Snap {
                position,
                kind: SnapKind::Endpoint,
                source: None,
                sketch_source: None,
                sketch_region_source: None,
                sketch_curve_source: None,
                direction: None,
                projected_from: (position != point).then_some(point),
                crossed_edge: None,
                pierced_face: None,
                meeting_line: None,
            },
            cloud: Some(id),
        })
    }

    /// Whether a solid face in any cell stands between `eye` and `point`. Each
    /// cell judges its own faces too, but a face in another cell it cannot see.
    // ponytail: sketch regions do not occlude across cells; they are flat
    // drawings on the way to becoming solids.
    fn is_occluded(&mut self, eye: Point3, point: Point3) -> bool {
        if !self.face_policy.occludes() {
            return false;
        }
        let to = point - eye;
        let dist = to.length();
        let Ok(direction) = to.normalized() else {
            return false;
        };
        let ray = PickRay {
            origin: eye,
            direction,
        };
        self.nearest_face(&ray, false)
            .is_some_and(|f| f.depth < dist - (1e-6 * dist).max(1e-3))
    }

    /// `geometry`: also the faces that are no pick targets.
    ///
    /// Under a section plane only the visible span of the ray counts, and where
    /// the ray comes through the plane inside a closed solid, that solid's cut
    /// fill is the hit.
    fn nearest_face(&mut self, ray: &PickRay, geometry: bool) -> Option<FaceHit> {
        let cut = self.cut();
        let (from, to) = match cut {
            Some(h) => section::span(h, ray.origin, ray.direction)?,
            None => (0.0, f64::INFINITY),
        };
        let start = ray.origin + ray.direction * from;
        let mut best: Option<FaceHit> = None;
        self.for_cells_near(ray, [0.0, 0.0], false, |key, scene, _| {
            let local = PickRay {
                origin: offset(start, key.center()),
                direction: ray.direction,
            };
            let hit = if geometry {
                scene.pick_face_geometry_from(&local, &|_| None)
            } else {
                scene.pick_face(&local)
            };
            if let Some((source, depth)) = hit
                && from + depth <= to
                && best.is_none_or(|b| from + depth < b.depth)
            {
                best = Some(FaceHit {
                    tile: key,
                    source,
                    depth: from + depth,
                });
            }
        });
        let targets = geometry || self.face_policy.faces_are_targets();
        // A face lying in the plane is itself, not the fill: measured across the
        // plane, as a low ray takes a long way through the tolerance.
        let beyond = best.is_none_or(|b| {
            cut.is_none_or(|(_, n)| {
                (b.depth - from) * ray.direction.dot(n) > 2.0 * section::CUT_ON_M
            })
        });
        if let Some((o, n)) = cut
            && from > 0.0
            && targets
            && beyond
        {
            // On the plane itself, not the tolerance short of it.
            let on = from - (start - o).dot(n) / ray.direction.dot(n);
            let q = ray.origin + ray.direction * on;
            let mut cap = None;
            self.for_cells_near(ray, [0.0, 0.0], true, |key, _, part| {
                if cap.is_none() {
                    cap = part
                        .and_then(|p| p.cap_at(offset(q, key.center())))
                        .map(|source| FaceHit {
                            tile: key,
                            source,
                            depth: on,
                        });
                }
            });
            best = cap.or(best);
        }
        best
    }

    /// How far along a project-local ray the nearest solid face is, whether or
    /// not faces can be picked: for the camera, which zooms towards it.
    pub fn surface_depth(&mut self, ray: &PickRay) -> Option<f64> {
        let unit = PickRay {
            origin: ray.origin,
            direction: ray.direction.normalized().ok()?,
        };
        self.nearest_face(&unit, true).map(|f| f.depth)
    }

    /// The nearest solid face under a project-local ray, whatever it belongs to.
    /// `None` while faces are no targets ([`FacePolicy::Absent`]).
    pub fn pick_face(&mut self, ray: &PickRay) -> Option<FaceHit> {
        let unit = PickRay {
            origin: ray.origin,
            direction: ray.direction.normalized().ok()?,
        };
        self.nearest_face(&unit, false)
    }

    /// [`Scene::pick_face`], when that face may be edited now. A face that may
    /// not still hides what is behind it.
    pub fn editable_face(&mut self, ray: &PickRay) -> Option<FaceHit> {
        let hit = self.pick_face(ray)?;
        self.check_tile(hit.tile).ok()?;
        let doc = self.project.tiles.get(&hit.tile)?;
        source_in_scope(doc, hit.source).then_some(hit)
    }

    /// The open editing session: its tile, and what was entered, outermost first.
    pub fn session(&self) -> Option<(TileKey, Vec<NodeId>)> {
        self.project.tiles.iter().find_map(|(key, doc)| {
            let stack = doc.session_stack();
            (!stack.is_empty()).then_some((*key, stack))
        })
    }

    /// A name for `node`, for telling the user what is open.
    pub fn node_name(&self, tile: TileKey, node: NodeId) -> String {
        let doc = self.project.tiles.get(&tile);
        let named = doc.and_then(|doc| {
            own_name(doc, node).or_else(|| match node {
                NodeId::Instance(i) => {
                    part_kind_name(doc, i).or_else(|| doc.component_name(doc.instance_def(i)?))
                }
                _ => None,
            })
        });
        named.map_or_else(|| node_kind(node).into(), Into::into)
    }

    /// The project as the Outliner lists it: top-level nodes, and under them the
    /// members of the groups in `expanded`. Walks every top-level node, so call
    /// it when something changed, not every frame.
    pub fn outline_rows(&self, expanded: &BTreeSet<(TileKey, NodeId)>) -> Vec<OutlineRow> {
        let mut rows = Vec::new();
        for (&tile, doc) in &self.project.tiles {
            for top in doc.top_level_nodes() {
                self.push_outline(&mut rows, doc, tile, (top, top), 0, expanded);
            }
        }
        rows
    }

    fn push_outline(
        &self,
        rows: &mut Vec<OutlineRow>,
        doc: &Document,
        tile: TileKey,
        (top, node): (NodeId, NodeId),
        depth: usize,
        expanded: &BTreeSet<(TileKey, NodeId)>,
    ) {
        let children = match node {
            NodeId::Group(g) => doc.group_members(g).unwrap_or_default(),
            _ => Vec::new(),
        };
        let open = expanded.contains(&(tile, node));
        rows.push(OutlineRow {
            tile,
            node,
            top,
            depth,
            name: self.node_name(tile, node),
            kind: node_kind(node),
            has_children: !children.is_empty(),
            hidden: doc.node_user_hidden(node),
            expanded: open,
        });
        if open {
            for child in children {
                self.push_outline(rows, doc, tile, (top, child), depth + 1, expanded);
            }
        }
    }

    /// Hides or shows a node. View state, not undoable, like a tag's.
    pub fn set_node_hidden(&mut self, tile: TileKey, node: NodeId, hidden: bool) {
        if let Some(doc) = self.project.tiles.get_mut(&tile) {
            doc.set_node_user_hidden(node, hidden);
            self.touch(tile);
        }
    }

    /// Names a node, one undo step; a blank name clears it. The same name again
    /// is no step, as Hew records none.
    pub fn rename_node(
        &mut self,
        tile: TileKey,
        node: NodeId,
        name: &str,
    ) -> Result<(), EditError> {
        self.check_nodes(tile, &[node])?;
        let name = name.trim();
        let name = (!name.is_empty()).then(|| name.to_owned());
        let doc = self.project.tile_mut(tile)?;
        if own_name(doc, node) == name.as_deref() {
            return Ok(());
        }
        doc.set_node_name(node, name).map_err(kernel_err)?;
        self.record(tile);
        Ok(())
    }

    /// Whether `node` may be picked and edited now.
    pub fn node_in_scope(&self, tile: TileKey, node: NodeId) -> bool {
        self.check_nodes(tile, &[node]).is_ok() && self.project.tiles.contains_key(&tile)
    }

    /// Opens a group or component for editing in place, as one undo step. Its
    /// members become editable and everything else does not, until
    /// [`Scene::leave`]. The other instances of a component stay and follow each edit;
    /// like the rest outside, they are snapped to but not selected or edited.
    pub fn enter(&mut self, tile: TileKey, node: NodeId) -> Result<(), EditError> {
        self.check_tile(tile)?;
        let doc = self.project.tile_mut(tile)?;
        if !in_scope(doc, node) {
            return Err(EditError::OutOfScope);
        }
        match node {
            NodeId::Group(g) => doc.open_group_session(g),
            NodeId::Instance(i) => doc.open_explode_session(i),
            NodeId::Object(_) => {
                return Err(EditError::Unsupported("error.object_no_contents"));
            }
        }
        .map_err(kernel_err)?;
        self.record(tile);
        Ok(())
    }

    /// Closes the innermost open group or component, as one undo step. `false`
    /// when none is open.
    pub fn leave(&mut self) -> Result<bool, EditError> {
        let Some((tile, _)) = self.session() else {
            return Ok(false);
        };
        let doc = self.project.tile_mut(tile)?;
        doc.close_innermost_session().map_err(kernel_err)?;
        lods::surface(doc);
        self.record(tile);
        Ok(true)
    }

    /// Whether a drawing may be edited now: the open session's own, or with
    /// none open, one that sits in no group.
    pub fn sketch_editable(&self, key: TileKey, sketch: SketchId) -> bool {
        if self.check_tile(key).is_err() {
            return false;
        }
        self.project.tiles.get(&key).is_some_and(|doc| {
            if let Some(owner) = doc.sketch_owner_object(sketch) {
                in_scope(doc, NodeId::Object(owner))
            } else if doc.session_stack().is_empty() {
                doc.sketch_owner_group(sketch).is_none()
            } else {
                // Not a group's inside the open one: that is across a boundary too.
                self.open_sketches.contains(&sketch)
                    && doc
                        .sketch_owner_group(sketch)
                        .is_none_or(|g| doc.group_session_group() == Some(g))
            }
        })
    }

    /// Whether Hew's drafting on `plane` would take in drawing of another scope.
    /// It merges every sketch on a plane into one, a group's own among them, and
    /// closing a session folds in only sketches it created, so such a draft could
    /// change the other side. Editing there goes through one drawing alone.
    fn mixed(&self, key: TileKey, plane: Plane) -> bool {
        let Some(doc) = self.project.tiles.get(&key) else {
            return false;
        };
        doc.sketch_ids().into_iter().any(|id| {
            !self.sketch_editable(key, id)
                && doc.sketch_owner_object(id).is_none()
                && doc.draft_scope_holds_sketch(id)
                && doc
                    .sketch(id)
                    .is_some_and(|sk| !sk.detached() && planes_coincide(&plane, &sk.plane()))
        })
    }

    /// The open scope's separate (Hew "detached") drawings on `plane`. Found in
    /// the document each time, so it follows undo, delete and grouping.
    fn separate_on(&self, key: TileKey, plane: Plane) -> Vec<SketchId> {
        let Some(doc) = self.project.tiles.get(&key) else {
            return Vec::new();
        };
        let mut out = doc.visible_sketch_ids();
        out.retain(|&id| {
            self.sketch_editable(key, id)
                && doc
                    .sketch(id)
                    .is_some_and(|sk| sk.detached() && planes_coincide(&plane, &sk.plane()))
        });
        out
    }

    /// Edits the drawing `sketch` alone: no other drawing or solid on its plane
    /// takes part. `false` when nothing changed, and then Hew records no step.
    fn edit_sketch(
        doc: &mut Document,
        sketch: SketchId,
        edit: impl FnOnce(&mut kernel::Sketch) -> Result<(), kernel::SketchError>,
    ) -> Result<bool, kernel::DocumentError> {
        doc.begin_sketch_gesture(sketch)?;
        let done = doc
            .sketch_mut(sketch)
            .ok_or(kernel::DocumentError::UnknownSketch)
            .and_then(|sk| {
                // All or nothing: a refused edit must not leave half of itself.
                let mut work = sk.clone();
                edit(&mut work).map_err(kernel::DocumentError::Sketch)?;
                *sk = work;
                Ok(())
            });
        match done {
            Ok(()) => Ok(!doc.end_sketch_gesture(sketch)?.sketches_touched.is_empty()),
            Err(e) => {
                doc.cancel_sketch_gesture();
                Err(e)
            }
        }
    }

    fn check_sketch(&self, key: TileKey, sketch: SketchId) -> Result<(), EditError> {
        if self.sketch_editable(key, sketch) {
            Ok(())
        } else {
            Err(EditError::OutOfScope)
        }
    }

    /// Refuses edits in any tile but the one with the open session.
    fn check_tile(&self, key: TileKey) -> Result<(), EditError> {
        match self.session() {
            Some((open, _)) if open != key => Err(EditError::OutOfScope),
            _ => Ok(()),
        }
    }

    /// Refuses nodes outside the open scope.
    fn check_nodes(&self, key: TileKey, nodes: &[NodeId]) -> Result<(), EditError> {
        self.check_tile(key)?;
        match self.project.tiles.get(&key) {
            Some(doc) if !nodes.iter().all(|n| in_scope(doc, *n)) => Err(EditError::OutOfScope),
            _ => Ok(()),
        }
    }

    /// Refuses a solid outside the open scope.
    fn check_source(&self, key: TileKey, source: SnapSource) -> Result<(), EditError> {
        match self.project.tiles.get(&key) {
            Some(doc) if !source_in_scope(doc, source) => Err(EditError::OutOfScope),
            _ => Ok(()),
        }
    }

    /// A solid face's plane and outer boundary, project-local. `None` for a
    /// stale id, a non-face element, or a face inside a component.
    pub fn face_shape(&self, key: TileKey, source: SnapSource) -> Option<(Plane, Vec<Point3>)> {
        let inference::ElementRef::Face(face) = source.element else {
            return None;
        };
        if source.instance.is_some() {
            return None;
        }
        let object = self.project.tiles.get(&key)?.object(source.object)?;
        let f = object.faces().get(face)?;
        let c = key.center();
        let up = |p: Point3| Point3::new(p.x + c[0], p.y + c[1], p.z + c[2]);
        let plane = Plane::from_point_normal(up(f.plane.point()), f.plane.normal()).ok()?;
        Some((plane, object.loop_positions(f.outer_loop).map(up).collect()))
    }

    /// A sketch region's plane and outer boundary, project-local.
    pub fn region_shape(
        &self,
        key: TileKey,
        sketch: SketchId,
        region: SketchRegionId,
    ) -> Option<(Plane, Vec<Point3>)> {
        let sk = self.project.tiles.get(&key)?.sketch(sketch)?;
        let r = sk.regions().get(region)?;
        let c = key.center();
        let up = |p: Point3| Point3::new(p.x + c[0], p.y + c[1], p.z + c[2]);
        let plane = Plane::from_point_normal(up(sk.plane().point()), sk.plane().normal()).ok()?;
        Some((
            plane,
            r.outer
                .iter()
                .map(|v| up(sk.vertices()[*v].position))
                .collect(),
        ))
    }

    /// How many extrudable regions `sketch` has.
    pub fn region_count(&self, key: TileKey, sketch: SketchId) -> usize {
        self.project
            .tiles
            .get(&key)
            .and_then(|d| d.extrudable_regions(sketch).ok())
            .map_or(0, |r| r.len())
    }

    /// Lines to highlight a picked target, project-local.
    pub fn outline(&self, target: tool::Target) -> Vec<(Point3, Point3)> {
        let closed = |shape: Option<(Plane, Vec<Point3>)>| {
            shape.map_or_else(Vec::new, |(_, p)| {
                (0..p.len()).map(|k| (p[k], p[(k + 1) % p.len()])).collect()
            })
        };
        match target {
            tool::Target::Region {
                tile,
                sketch,
                region,
            } => closed(self.region_shape(tile, sketch, region)),
            tool::Target::Solid { tile, source } => match source.element {
                inference::ElementRef::Face(_) => closed(self.face_shape(tile, source)),
                inference::ElementRef::Edge(edge) if source.instance.is_none() => {
                    let c = tile.center();
                    let up = |p: Point3| Point3::new(p.x + c[0], p.y + c[1], p.z + c[2]);
                    self.project
                        .tiles
                        .get(&tile)
                        .and_then(|d| d.object(source.object))
                        .and_then(|o| o.edge_endpoints(edge))
                        .map_or_else(Vec::new, |(a, b)| vec![(up(a), up(b))])
                }
                _ => Vec::new(),
            },
        }
    }

    /// Records a finished edit on `key` as one project undo step.
    fn record(&mut self, key: TileKey) {
        self.record_steps(key, 1);
    }

    /// Records `steps` Hew steps on `key` as one project undo step.
    fn record_steps(&mut self, key: TileKey, steps: u32) {
        let steps = steps + self.sync_tags(key);
        self.undo.push(Step::Edit(key, steps));
        self.redo.clear();
        self.touch(key);
    }

    /// New geometry in `key` follows the tags hidden and coloured elsewhere.
    /// Returns the Hew steps this added to `key`: a colour is undoable.
    fn sync_tags(&mut self, key: TileKey) -> u32 {
        if self.trial {
            return 0;
        }
        let hidden: Vec<Vec<String>> = self
            .project
            .tiles
            .values()
            .flat_map(|doc| {
                doc.tag_meta()
                    .filter(|(_, hidden)| *hidden)
                    .map(|(p, _)| p.to_vec())
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if !hidden.is_empty() {
            let doc = self.project.tiles.get_mut(&key).expect("edited tile");
            for path in hidden {
                if !doc.tag_hidden(&path) {
                    doc.set_tag_hidden(path, true);
                }
            }
        }
        // Not inside an open group: closing it folds Hew's history. `leave`
        // records again once it is closed.
        if !self.project.tiles[&key].session_stack().is_empty() {
            return 0;
        }
        let colors = self.tag_colors();
        let doc = self.project.tiles.get_mut(&key).expect("edited tile");
        let mut steps = 0;
        for (path, [r, g, b]) in colors {
            // A value of the tile's own stays, also one that cannot be read.
            if tag_attr(doc, &path).is_none() {
                let value = AttrValue::Text(format!("#{r:02x}{g:02x}{b:02x}"));
                // Refused only for a tag Hew has frozen: the tile stays without.
                if put_tag_color(doc, &path, Some(value)).is_ok() {
                    steps += 1;
                }
            }
        }
        steps
    }

    fn touch(&mut self, key: TileKey) {
        self.cells.remove(&key);
        self.dirty.insert(key);
        if self.trial {
            // A pull adds no drawing to the open group, and asking copies the tile.
            return;
        }
        self.open_sketches = self
            .session()
            .and_then(|(open, _)| self.project.tiles.get(&open))
            .map(open_sketches)
            .unwrap_or_default();
    }

    /// Draws `segments` (project-local, on `plane`) as ONE undo step through
    /// Hew's drafting engine: whatever is drawn on that plane joins up, so a
    /// shape on a solid's face splits the face, and lines meeting free drawing
    /// connect to it. `tile`: where the plane's drawing lives, or `None` for
    /// the tile of the first point. Refused edits leave nothing behind.
    pub fn draw(
        &mut self,
        tile: Option<TileKey>,
        plane: Plane,
        segments: &[(Point3, Point3)],
    ) -> Result<Drawn, EditError> {
        let first = segments
            .first()
            .ok_or(EditError::Unsupported("error.empty_drawing"))?
            .0;
        let key = tile.unwrap_or_else(|| TileKey::of([first.x, first.y]));
        let c = key.center();
        let mut local = Vec::with_capacity(segments.len());
        for (a, b) in segments {
            for p in [a, b] {
                check_local([p.x, p.y, p.z]).map_err(|_| EditError::OutOfProject)?;
                let reach_m = (p.x - c[0]).hypot(p.y - c[1]);
                if reach_m > KERNEL_FRAME_BOUND_M {
                    return Err(EditError::OutOfTile { tile: key, reach_m });
                }
            }
            local.push((offset(*a, c), offset(*b, c)));
        }
        let plane = shifted_plane(plane, c).map_err(kernel_err)?;
        self.run_draft(key, plane, "draw", &local, |sk| {
            let mut closed = false;
            for (a, b) in &local {
                closed |= !sk.add_segment(*a, *b)?.regions_created.is_empty();
            }
            Ok(closed)
        })
    }

    /// One draft on tile `key` as one undo step. `plane` is tile-local; `edit`
    /// answers whether a region closed. `lines` are what it draws. Where
    /// the plane also holds another scope's drawing ([`Scene::mixed`]), or the
    /// new lines meet a separate drawing, the draft is that drawing alone.
    fn run_draft(
        &mut self,
        key: TileKey,
        plane: Plane,
        label: &str,
        lines: &[(Point3, Point3)],
        edit: impl FnOnce(&mut kernel::Sketch) -> Result<bool, kernel::SketchError>,
    ) -> Result<Drawn, EditError> {
        let existed = self.project.tiles.contains_key(&key);
        self.check_tile(key)?;
        let mixed = self.mixed(key, plane);
        let separate = self.separate_on(key, plane);
        let met = separate.iter().copied().find(|&id| {
            let sk = self.project.tiles[&key].sketch(id).expect("just listed");
            sk.edges().values().any(|e| {
                let (a, b) = (sk.vertices()[e.from].position, sk.vertices()[e.to].position);
                lines.iter().any(|&l| segments_touch(plane, l, (a, b)))
            })
        });
        let own = met.or_else(|| separate.first().copied().filter(|_| mixed));
        let doc = self.project.tile_mut(key)?;
        let mut closed = false;
        let run = |sk: &mut kernel::Sketch| {
            closed = edit(sk)?;
            Ok(())
        };
        let drafted = match own {
            Some(id) => doc.draft_detached(id, label, run),
            None if mixed => doc.draft_detached_new(plane, None, label, run),
            None => {
                let objects = drawable(doc, plane);
                doc.draft(plane, None, &objects, label, run)
            }
        };
        let report = match drafted {
            Ok((report, _)) => report,
            Err(e) => {
                if !existed {
                    self.project.tiles.remove(&key);
                }
                return Err(if label == "move" {
                    shape_err(e)
                } else {
                    kernel_err(e)
                });
            }
        };
        // Segments lying on existing edges change nothing: Hew records no step,
        // so neither may the project.
        if !report.objects.is_empty() || !report.sketches.is_empty() {
            self.record(key);
        }
        Ok(Drawn {
            tile: key,
            sketch: report.sketches.last().copied(),
            closed,
        })
    }

    /// Draws a circle, polygon or arc (`points`, project-local, in order; closed
    /// back to the first when `closed`) on the circle at `center`, as one curve
    /// and one undo step.
    pub fn draw_curve(
        &mut self,
        tile: TileKey,
        plane: Plane,
        points: &[Point3],
        closed: bool,
        center: Point3,
        kind: kernel::SketchCurveKind,
    ) -> Result<Drawn, EditError> {
        let c = tile.center();
        let radius = (points.first().copied().unwrap_or(center) - center).length();
        let mut local = Vec::with_capacity(points.len());
        for p in points {
            check_local([p.x, p.y, p.z]).map_err(|_| EditError::OutOfProject)?;
            let reach_m = (p.x - c[0]).hypot(p.y - c[1]);
            if reach_m > KERNEL_FRAME_BOUND_M {
                return Err(EditError::OutOfTile { tile, reach_m });
            }
            local.push(offset(*p, c));
        }
        let plane = shifted_plane(plane, c).map_err(kernel_err)?;
        let geom = kernel::CurveGeom {
            center: offset(center, c),
            radius,
        };
        let n = local.len();
        let spans = if closed { n } else { n.saturating_sub(1) };
        let chords: Vec<_> = (0..spans).map(|k| (local[k], local[(k + 1) % n])).collect();
        self.run_draft(tile, plane, "curve", &chords, |sk| {
            sk.begin_curve_with_kind(geom, kind)?;
            let mut made = false;
            let mut result = Ok(());
            for k in 0..spans {
                match sk.add_segment(local[k], local[(k + 1) % n]) {
                    Ok(added) => made |= !added.regions_created.is_empty(),
                    Err(e) => {
                        result = Err(e);
                        break;
                    }
                }
            }
            sk.end_curve();
            result.map(|()| made)
        })
    }

    /// Offsets the region or face holding `at` by `distance`, as one undo step.
    /// Positive is outward. Project-local.
    pub fn offset(
        &mut self,
        tile: TileKey,
        plane: Plane,
        at: Point3,
        distance: f64,
    ) -> Result<Drawn, EditError> {
        Self::check_distance(distance)?;
        let c = tile.center();
        let plane = shifted_plane(plane, c).map_err(kernel_err)?;
        let at = offset(at, c);
        let at = at - plane.normal() * plane.signed_distance(at);
        self.check_tile(tile)?;
        let separate = self.separate_on(tile, plane);
        let mixed = self.mixed(tile, plane);
        // Without a drawing of its own to mind, the plane draft below does it.
        if let Some(doc) = self
            .project
            .tiles
            .get(&tile)
            .filter(|_| mixed || !separate.is_empty())
        {
            // The smallest shape holding `at` is offset, whichever drawing or
            // solid face it belongs to.
            let mut own = doc.visible_sketch_ids();
            own.retain(|&id| self.sketch_editable(tile, id));
            let mut drawn: Option<(f64, SketchId)> = None;
            for id in own {
                let Some(sk) = doc.sketch(id) else { continue };
                if !planes_coincide(&plane, &sk.plane()) {
                    continue;
                }
                let Some(region) = smallest_region(sk, at).map_err(kernel_err)? else {
                    continue;
                };
                let area = sk.region_area(region).map_err(kernel_err)?;
                if drawn.is_none_or(|(best, _)| area < best) {
                    drawn = Some((area, id));
                }
            }
            let face = face_at(doc, plane, at).map_err(kernel_err)?;
            let drawn = drawn.filter(|d| face.as_ref().is_none_or(|f| d.0 <= f.0));
            // Alone when a plane draft would not take that drawing in, or would
            // take another scope's in too.
            if let Some((_, id)) = drawn.filter(|d| mixed || separate.contains(&d.1)) {
                let doc = self.project.tile_mut(tile)?;
                let changed = Self::edit_sketch(doc, id, |sk| {
                    let region =
                        smallest_region(sk, at)?.ok_or(kernel::SketchError::UnknownRegion)?;
                    sk.offset_region(region, distance).map(|_| ())
                })
                .map_err(kernel_err)?;
                if changed {
                    self.record(tile);
                }
                return Ok(Drawn {
                    tile,
                    sketch: Some(id),
                    closed: true,
                });
            }
            if mixed {
                // A solid's face: the ring is worked out aside and drawn apart.
                let (_, mut aside, region) = face
                    .ok_or(kernel::SketchError::UnknownRegion)
                    .map_err(kernel_err)?;
                let added = aside.offset_region(region, distance).map_err(kernel_err)?;
                let ring: Vec<(Point3, Point3)> = added
                    .new_edges
                    .iter()
                    .filter_map(|&e| aside.edges().get(e))
                    .map(|e| {
                        let v = aside.vertices();
                        (v[e.from].position, v[e.to].position)
                    })
                    .collect();
                return self.run_draft(tile, plane, "offset", &ring, |sk| {
                    let mut made = false;
                    for (a, b) in &ring {
                        made |= !sk.add_segment(*a, *b)?.regions_created.is_empty();
                    }
                    Ok(made)
                });
            }
        }
        self.run_draft(tile, plane, "offset", &[], |sk| {
            let region = smallest_region(sk, at)?.ok_or(kernel::SketchError::UnknownRegion)?;
            sk.offset_region(region, distance)?;
            Ok(true)
        })
    }

    /// The nodes in scope and visible that `volume` takes, by tile. With
    /// `crossing`, one edge reaching into it is enough; otherwise every corner
    /// must be inside.
    // ponytail: only edges count, so a volume wholly inside one face, touching no
    // edge, takes nothing; test faces too if users miss it.
    pub fn nodes_in(&self, volume: &[HalfSpace], crossing: bool) -> BTreeMap<TileKey, Vec<NodeId>> {
        let mut found = BTreeMap::new();
        let cut = self.cut();
        for (&tile, doc) in &self.project.tiles {
            if self.check_tile(tile).is_err() {
                continue;
            }
            let c = tile.center();
            let mut nodes = doc
                .session_direct_members()
                .unwrap_or_else(|| doc.top_level_nodes());
            nodes.retain(|&node| {
                if !node_visible(doc, node) {
                    return false;
                }
                // Under a section plane, only what it leaves counts.
                let edges: Vec<_> = shown_edges(doc, node)
                    .iter()
                    .map(|(a, b)| (onset(*a, c), onset(*b, c)))
                    .filter_map(|(a, b)| match cut {
                        Some(h) => section::clip(h, a, b),
                        None => Some((a, b)),
                    })
                    .collect();
                let mut edges = edges.into_iter();
                if crossing {
                    edges.any(|(a, b)| reaches(volume, a, b))
                } else {
                    edges.len() > 0 && edges.all(|(a, b)| inside(volume, a) && inside(volume, b))
                }
            });
            if !nodes.is_empty() {
                found.insert(tile, nodes);
            }
        }
        found
    }

    /// What Move would pick up at `hit`: the top-level node of a solid, or the
    /// connected drawing of a sketch. `None` over nothing movable.
    pub fn movable_at(&self, hit: &Hit) -> Option<Movable> {
        self.check_tile(hit.tile).ok()?;
        let doc = self.project.tiles.get(&hit.tile)?;
        let tile = hit.tile;
        if let Some(source) = hit.snap.source {
            let node = doc
                .top_level_nodes()
                .into_iter()
                .find(|n| match source.instance {
                    Some(inst) => doc.leaf_instances_under(*n).contains(&inst),
                    None => doc.leaf_objects_under(*n).contains(&source.object),
                })
                .filter(|n| in_scope(doc, *n))?;
            return Some(Movable::Node { tile, node });
        }
        let at = offset(hit.snap.position, tile.center());
        let on_sketch = |sketch: SketchId| -> Option<kernel::SketchEdgeId> {
            let sk = doc.sketch(sketch)?;
            if let Some((_, edge)) = hit.snap.sketch_source.filter(|s| s.0 == sketch) {
                return Some(edge);
            }
            let corner = match hit.snap.sketch_region_source.filter(|s| s.0 == sketch) {
                Some((_, region)) => *sk.regions().get(region)?.outer.first()?,
                // A corner comes with no provenance: find it by position.
                None if hit.snap.kind == SnapKind::Endpoint => {
                    sk.vertices()
                        .iter()
                        .find(|(_, v)| (v.position - at).length() <= IN_PLANE)?
                        .0
                }
                None => return None,
            };
            sk.edges()
                .iter()
                .find(|(_, e)| e.from == corner || e.to == corner)
                .map(|(id, _)| id)
        };
        let (sketch, edge) = doc
            .visible_sketch_ids()
            .into_iter()
            .filter(|s| self.sketch_editable(tile, *s))
            .find_map(|s| on_sketch(s).map(|e| (s, e)))?;
        let sk = doc.sketch(sketch)?;
        let island = sk.island_of_edge(edge)?;
        let segments = sk.islands().get(island)?.edges.iter().map(|e| {
            let e = &sk.edges()[*e];
            (sk.vertices()[e.from].position, sk.vertices()[e.to].position)
        });
        Some(Movable::Island {
            tile,
            sketch,
            island,
            segments: segments.collect(),
        })
    }

    /// The center of `m`'s bounds, project-local: the pivot for scaling.
    pub fn movable_center(&self, m: &Movable) -> Option<Point3> {
        let (lo, hi) = self.selection_bounds(&Selection::One(m.clone()))?;
        Some(lo + (hi - lo) * 0.5)
    }

    /// The edges of `m`, project-local, for the preview.
    pub fn movable_lines(&self, m: &Movable) -> Vec<(Point3, Point3)> {
        let c = m.tile().center();
        let Some(doc) = self.project.tiles.get(&m.tile()) else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        match m {
            Movable::Island { segments, .. } => lines.extend(segments.iter().copied()),
            Movable::Node { node, .. } => {
                let mut push = |o: ObjectId, t: Transform| {
                    let Some(obj) = doc.object(o) else { return };
                    lines.extend(obj.edges().keys().filter_map(|e| {
                        let (a, b) = obj.edge_endpoints(e)?;
                        Some((t.apply_point(a), t.apply_point(b)))
                    }));
                };
                // Not the other LODs of a building; all of a hidden node.
                let all = !node_visible(doc, *node);
                for o in doc.leaf_objects_under(*node) {
                    if all || node_visible(doc, NodeId::Object(o)) {
                        push(o, Transform::IDENTITY);
                    }
                }
                for inst in doc.leaf_instances_under(*node) {
                    if !all && !node_visible(doc, NodeId::Instance(inst)) {
                        continue;
                    }
                    let (Some(def), Some(pose)) = (doc.instance_def(inst), doc.instance_pose(inst))
                    else {
                        continue;
                    };
                    let shown = def_placements_shown(doc, def);
                    for ((member, local), shown) in
                        doc.expanded_def_placements(def).into_iter().zip(shown)
                    {
                        if all || shown {
                            push(member, local.then(&pose));
                        }
                    }
                }
            }
        }
        lines.truncate(MAX_PREVIEW_LINES);
        lines
            .into_iter()
            .map(|(a, b)| (onset(a, c), onset(b, c)))
            .collect()
    }

    /// What the Eraser would remove at `hit`: only edges count, as faces belong
    /// to their edges. `None` over a face, a corner, or nothing.
    pub fn erasable_at(&self, hit: &Hit) -> Option<Erasable> {
        self.check_tile(hit.tile).ok()?;
        let tile = hit.tile;
        let doc = self.project.tiles.get(&tile)?;
        if let Some((sketch, edge)) = hit.snap.sketch_source {
            if !self.sketch_editable(tile, sketch) {
                return None;
            }
            let sk = doc.sketch(sketch)?;
            let e = sk.edges().get(edge)?;
            return Some(Erasable::Line {
                tile,
                plane: sk.plane(),
                a: sk.vertices()[e.from].position,
                b: sk.vertices()[e.to].position,
            });
        }
        let source = hit.snap.source?;
        let inference::ElementRef::Edge(edge) = source.element else {
            return None;
        };
        let node = |doc: &Document| {
            doc.top_level_nodes()
                .into_iter()
                .find(|n| match source.instance {
                    Some(inst) => doc.leaf_instances_under(*n).contains(&inst),
                    None => doc.leaf_objects_under(*n).contains(&source.object),
                })
        };
        if source_in_scope(doc, source) {
            let object = doc.object(source.object)?;
            let (a, b) = object.edge_endpoints(edge)?;
            if let Some(plane) = dividing_plane(object, edge) {
                return Some(Erasable::Line { tile, plane, a, b });
            }
        }
        Some(Erasable::Node {
            tile,
            node: node(doc).filter(|n| in_scope(doc, *n))?,
        })
    }

    /// Lines to highlight what would be erased, project-local.
    pub fn erasable_lines(&self, e: &Erasable) -> Vec<(Point3, Point3)> {
        match e {
            Erasable::Node { tile, node } => self.movable_lines(&Movable::Node {
                tile: *tile,
                node: *node,
            }),
            Erasable::Line { tile, a, b, .. } => {
                let c = tile.center();
                vec![(onset(*a, c), onset(*b, c))]
            }
        }
    }

    /// Removes `e` as one undo step. A line's faces fall with it: a loop it
    /// closed opens, and on a solid the two faces it divided merge.
    pub fn erase(&mut self, e: &Erasable) -> Result<(), EditError> {
        match e {
            Erasable::Node { tile, node } => {
                self.check_nodes(*tile, &[*node])?;
                let doc = self.project.tile_mut(*tile)?;
                doc.delete_node(*node).map_err(kernel_err)?;
                self.record(*tile);
            }
            Erasable::Line { tile, plane, a, b } => {
                self.check_tile(*tile)?;
                self.erase_line(*tile, *plane, *a, *b)?;
            }
        }
        Ok(())
    }

    fn erase_line(
        &mut self,
        tile: TileKey,
        plane: Plane,
        a: Point3,
        b: Point3,
    ) -> Result<(), EditError> {
        // Drafting may have split it where other drawing meets it.
        let pieces = |sk: &kernel::Sketch| -> Vec<kernel::SketchEdgeId> {
            let on = |p: Point3| on_segment(p, a, b);
            sk.edges()
                .iter()
                .filter(|(_, e)| {
                    let (p, q) = (sk.vertices()[e.from].position, sk.vertices()[e.to].position);
                    on(p) && on(q)
                })
                .map(|(id, _)| id)
                .collect()
        };
        let remove = |sk: &mut kernel::Sketch| {
            for piece in pieces(sk) {
                sk.remove_edge(piece)?;
            }
            Ok(())
        };
        let mixed = self.mixed(tile, plane);
        let separate = self.separate_on(tile, plane);
        let Some(doc) = self.project.tiles.get(&tile) else {
            return Ok(());
        };
        let mut holding = doc.visible_sketch_ids();
        holding.retain(|&id| {
            self.sketch_editable(tile, id)
                && doc.sketch(id).is_some_and(|sk| {
                    planes_coincide(&plane, &sk.plane()) && !pieces(sk).is_empty()
                })
        });
        if mixed || holding.iter().any(|id| separate.contains(id)) {
            if holding.is_empty() {
                // A solid's own edge: only a draft of the whole plane removes
                // it, and that would rewrite the other scope's drawing.
                return Err(EditError::Unsupported("error.erase_across_group"));
            }
            let doc = self.project.tile_mut(tile)?;
            let mut made = 0;
            let mut done = Ok(());
            for id in holding {
                match Self::edit_sketch(doc, id, remove) {
                    Ok(changed) => made += u32::from(changed),
                    // Recorded all the same: undo must know the ones before it.
                    Err(e) => {
                        done = Err(kernel_err(e));
                        break;
                    }
                }
            }
            if made > 0 {
                self.record_steps(tile, made);
            }
            return done;
        }
        let doc = self.project.tile_mut(tile)?;
        let objects = drawable(doc, plane);
        let (report, _) = doc
            .draft(plane, None, &objects, "erase", remove)
            .map_err(kernel_err)?;
        if !report.objects.is_empty() || !report.sketches.is_empty() {
            self.record(tile);
        }
        Ok(())
    }

    /// Refuses a transform whose `count`th power carries `m` past the tile or
    /// project bound, or any power on the way. `step` is project-local.
    fn check_moved(&self, m: &Movable, step: &Transform, count: u32) -> Result<(), EditError> {
        let key = m.tile();
        match m {
            Movable::Node { node, .. } => self.check_nodes(key, &[*node])?,
            Movable::Island { sketch, .. } => self.check_sketch(key, *sketch)?,
        }
        let doc = self
            .project
            .tiles
            .get(&key)
            .ok_or(EditError::Kernel(t("error.tile_missing").into()))?;
        let mut points: Vec<Point3> = match m {
            Movable::Node { node, .. } => node_points(doc, *node),
            Movable::Island { segments, .. } => {
                segments.iter().flat_map(|(a, b)| [*a, *b]).collect()
            }
        };
        let local = tile_transform(step, key.center());
        for _ in 0..count {
            for p in &mut points {
                *p = local.apply_point(*p);
            }
            check_reach(key, points.iter().copied())?;
        }
        Ok(())
    }

    /// [`Scene::check_moved`] for every node of a list, which it returns without
    /// repeats.
    fn check_moved_nodes(
        &self,
        tile: TileKey,
        nodes: &[NodeId],
        step: &Transform,
        count: u32,
    ) -> Result<Vec<NodeId>, EditError> {
        let mut once = Vec::with_capacity(nodes.len());
        for &node in nodes {
            if !once.contains(&node) {
                self.check_moved(&Movable::Node { tile, node }, step, count)?;
                once.push(node);
            }
        }
        Ok(once)
    }

    /// Applies `t` (project-local) to several nodes of `tile` as one undo step.
    pub fn transform_nodes(
        &mut self,
        tile: TileKey,
        nodes: &[NodeId],
        t: &Transform,
    ) -> Result<(), EditError> {
        let nodes = self.check_moved_nodes(tile, nodes, t, 1)?;
        if nodes.is_empty() {
            return Ok(());
        }
        let local = tile_transform(t, tile.center());
        self.project
            .tile_mut(tile)?
            .transform_selection(&nodes, &[], &local)
            .map_err(kernel_err)?;
        self.record(tile);
        Ok(())
    }

    /// Makes `count` copies of several nodes, each `step` past the last, as one
    /// undo step.
    pub(crate) fn copy_nodes(
        &mut self,
        tile: TileKey,
        nodes: &[NodeId],
        step: &Transform,
        count: NonZeroU32,
    ) -> Result<(), EditError> {
        let nodes = self.check_moved_nodes(tile, nodes, step, count.get())?;
        if nodes.is_empty() {
            return Ok(());
        }
        let local = tile_transform(step, tile.center());
        let doc = self.project.tile_mut(tile)?;
        let (copies, _) = doc
            .duplicate_nodes_array(&nodes, &local, count, kernel::LinkPolicy::Independent)
            .map_err(kernel_err)?;
        lods::keep_hidden(doc, &nodes, &copies);
        self.record(tile);
        Ok(())
    }

    /// [`Scene::respace_copy`] for [`Scene::copy_nodes`].
    pub(crate) fn respace_nodes(
        &mut self,
        tile: TileKey,
        nodes: &[NodeId],
        step: &Transform,
        count: NonZeroU32,
    ) -> Result<(), EditError> {
        // With nothing to copy, `undo` would take back an unrelated edit.
        if self
            .check_moved_nodes(tile, nodes, step, count.get())?
            .is_empty()
        {
            return Ok(());
        }
        self.undo()?;
        let made = self.copy_nodes(tile, nodes, step, count);
        if made.is_err() {
            self.redo()?;
        }
        made
    }

    /// Applies `t` (project-local) to `m` as one undo step. It stays in its
    /// tile, up to the kernel frame bound.
    pub fn transform(&mut self, m: &Movable, t: &Transform) -> Result<(), EditError> {
        self.check_moved(m, t, 1)?;
        self.check_tile(m.tile())?;
        let local = tile_transform(t, m.tile().center());
        let doc = self.project.tile_mut(m.tile())?;
        match m {
            Movable::Node { node, .. } => doc
                .transform_selection(&[*node], &[], &local)
                .map_err(kernel_err)?,
            Movable::Island { sketch, island, .. } => doc
                .transform_sketch_island(*sketch, *island, &local)
                .map_err(kernel_err)?,
        };
        self.record(m.tile());
        Ok(())
    }

    /// Reflects `what` across the plane through `at` (project-local)
    /// perpendicular to `axis`, or leaves it and makes a reflected copy. One undo
    /// step. A building is not turned upside down.
    pub fn mirror(
        &mut self,
        what: &Selection,
        at: Point3,
        axis: Axis,
        copy: bool,
    ) -> Result<(), EditError> {
        let t = mirroring_about(at, axis);
        let one;
        let (tile, nodes) = match what {
            Selection::Nodes(tile, nodes) => (*tile, nodes.as_slice()),
            Selection::One(Movable::Node { tile, node }) => {
                one = [*node];
                (*tile, &one[..])
            }
            Selection::One(drawing) if copy => return self.copy(drawing, &t, NonZeroU32::MIN),
            Selection::One(drawing) => return self.transform(drawing, &t),
        };
        if axis == Axis::Z
            && let Some(doc) = self.project.tiles.get(&tile)
            && (lods::session_in_building(doc) || nodes.iter().any(|&n| lods::built(doc, n)))
        {
            return Err(EditError::Unsupported("error.mirror_building_z"));
        }
        if copy {
            self.copy_nodes(tile, nodes, &t, NonZeroU32::MIN)
        } else {
            self.transform_nodes(tile, nodes, &t)
        }
    }

    /// The bounds of `what`, project-local.
    pub fn selection_bounds(&self, what: &Selection) -> Option<(Point3, Point3)> {
        let tile = match what {
            Selection::One(m) => m.tile(),
            Selection::Nodes(tile, _) => *tile,
        };
        let doc = self.project.tiles.get(&tile)?;
        let points: Vec<Point3> = match what {
            Selection::One(Movable::Node { node, .. }) => node_points(doc, *node),
            Selection::One(Movable::Island { segments, .. }) => {
                segments.iter().flat_map(|(a, b)| [*a, *b]).collect()
            }
            Selection::Nodes(_, nodes) => nodes.iter().flat_map(|&n| node_points(doc, n)).collect(),
        };
        let (first, rest) = points.split_first()?;
        let (mut lo, mut hi) = (*first, *first);
        for p in rest {
            lo = Point3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
            hi = Point3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
        }
        Some((onset(lo, tile.center()), onset(hi, tile.center())))
    }

    /// Makes `count` copies of `m`, each `step` (project-local) past the last.
    /// One undo step.
    pub fn copy(
        &mut self,
        m: &Movable,
        step: &Transform,
        count: NonZeroU32,
    ) -> Result<(), EditError> {
        self.check_moved(m, step, count.get())?;
        let key = m.tile();
        let local = tile_transform(step, key.center());
        self.check_tile(key)?;
        let doc = self.project.tile_mut(key)?;
        match m {
            Movable::Node { node, .. } => {
                let (copies, _) = doc
                    .duplicate_nodes_array(&[*node], &local, count, kernel::LinkPolicy::Independent)
                    .map_err(kernel_err)?;
                lods::keep_hidden(doc, &[*node], &copies);
                self.record(key);
            }
            Movable::Island {
                sketch,
                island,
                segments,
                ..
            } => {
                let plane = doc
                    .sketch(*sketch)
                    .ok_or(EditError::Kernel(t("error.sketch_missing").into()))?
                    .plane();
                // Every copy of every point on the plane: the kernel can draft them.
                let stays = {
                    let mut placed: Vec<Point3> =
                        segments.iter().flat_map(|(a, b)| [*a, *b]).collect();
                    (0..count.get()).all(|_| {
                        placed.iter_mut().all(|p| {
                            *p = local.apply_point(*p);
                            plane.signed_distance(*p).abs() <= IN_PLANE
                        })
                    })
                };
                if stays {
                    // One draft: the copies join the drawing and undo together.
                    let add = |sk: &mut kernel::Sketch| {
                        let mut placed = segments.clone();
                        for _ in 0..count.get() {
                            for (a, b) in &mut placed {
                                *a = local.apply_point(*a);
                                *b = local.apply_point(*b);
                                sk.add_segment(*a, *b)?;
                            }
                        }
                        Ok(())
                    };
                    let alone = doc.sketch(*sketch).is_some_and(|sk| sk.detached());
                    if alone || self.mixed(key, plane) {
                        let doc = self.project.tile_mut(key)?;
                        if Self::edit_sketch(doc, *sketch, add).map_err(kernel_err)? {
                            self.record(key);
                        }
                    } else {
                        self.run_draft(key, plane, "copy", &[], |sk| add(sk).map(|()| false))?;
                    }
                } else {
                    // Hew takes one step per copy: the project counts them as one.
                    let mut t = Transform::IDENTITY;
                    let mut made = 0;
                    for _ in 0..count.get() {
                        t = t.then(&local);
                        if let Err(e) = doc.copy_sketch_islands(*sketch, &[*island], &t) {
                            for _ in 0..made {
                                doc.undo().map_err(kernel_err)?;
                            }
                            return Err(kernel_err(e));
                        }
                        made += 1;
                    }
                    self.record_steps(key, made);
                }
            }
        }
        Ok(())
    }

    /// Replaces the copy just made (the last undo step) by `count` copies at
    /// `step`, so copy-then-array is a single step. On refusal the first copy
    /// stays as it was.
    pub fn respace_copy(
        &mut self,
        m: &Movable,
        step: &Transform,
        count: NonZeroU32,
    ) -> Result<(), EditError> {
        self.check_moved(m, step, count.get())?;
        self.undo()?;
        let made = self.copy(m, step, count);
        if made.is_err() {
            self.redo()?;
        }
        made
    }

    /// Adds a construction point, as one undo step.
    pub fn add_guide_point(&mut self, at: Point3) -> Result<(), EditError> {
        let (tile, local) = self.guide_home(at)?;
        self.check_tile(tile)?;
        self.project
            .tile_mut(tile)?
            .add_guide_point(local)
            .map_err(kernel_err)?;
        self.record(tile);
        Ok(())
    }

    /// Adds a construction line through `at`, as one undo step.
    pub fn add_guide_line(&mut self, at: Point3, direction: Vec3) -> Result<(), EditError> {
        let (tile, local) = self.guide_home(at)?;
        self.check_tile(tile)?;
        self.project
            .tile_mut(tile)?
            .add_guide_line(local, direction)
            .map_err(kernel_err)?;
        self.record(tile);
        Ok(())
    }

    fn guide_home(&self, at: Point3) -> Result<(TileKey, Point3), EditError> {
        check_local([at.x, at.y, at.z]).map_err(|_| EditError::OutOfProject)?;
        let tile = TileKey::of([at.x, at.y]);
        Ok((tile, offset(at, tile.center())))
    }

    /// Removes every construction line and point, one undo step per tile.
    pub fn delete_guides(&mut self) -> Result<(), EditError> {
        // Guides of every tile go, and only the session's tile may change.
        if self.session().is_some() {
            return Err(EditError::OutOfScope);
        }
        let tiles: Vec<TileKey> = self
            .project
            .tiles
            .iter()
            .filter(|(_, d)| !d.guide_ids().is_empty())
            .map(|(k, _)| *k)
            .collect();
        for tile in tiles {
            self.project
                .tile_mut(tile)?
                .delete_all_guides()
                .map_err(kernel_err)?;
            self.record(tile);
        }
        Ok(())
    }

    /// Lines to draw for the construction geometry, project-local.
    pub fn guide_lines(&self) -> Vec<(Point3, Point3)> {
        let mut out = Vec::new();
        for (key, doc) in &self.project.tiles {
            let c = key.center();
            for id in doc.guide_ids() {
                if !doc.guide_shown(id) {
                    continue;
                }
                let Some(guide) = doc.guide(id) else { continue };
                match guide {
                    kernel::Guide::Line { .. } => {
                        let ends = guide_extent(guide);
                        out.push((onset(ends[0], c), onset(ends[1], c)));
                    }
                    kernel::Guide::Point { position } => {
                        let p = onset(*position, c);
                        for u in [
                            Vec3::new(GUIDE_CROSS_M, 0.0, 0.0),
                            Vec3::new(0.0, GUIDE_CROSS_M, 0.0),
                            Vec3::new(0.0, 0.0, GUIDE_CROSS_M),
                        ] {
                            out.push((p - u, p + u));
                        }
                    }
                }
            }
        }
        out
    }

    /// The direction of the edge under `hit`, when it lies on one: solid or
    /// drawn. `None` on a corner, a face or a guide.
    pub fn edge_direction(&self, hit: &Hit) -> Option<Vec3> {
        let doc = self.project.tiles.get(&hit.tile)?;
        let at = hit.snap.projected_from.unwrap_or(hit.snap.position);
        let (a, b) = edge_ends(doc, &hit.snap, offset(at, hit.tile.center()))?;
        (b - a).normalized().ok()
    }

    /// Sweeps a region along the drawing connected to `path_edge`, into a solid.
    /// Both must lie in `tile`. One undo step.
    pub fn follow_me(
        &mut self,
        tile: TileKey,
        profile: (SketchId, SketchRegionId),
        path: (SketchId, kernel::SketchEdgeId),
    ) -> Result<(), EditError> {
        self.check_tile(tile)?;
        self.check_sketch(tile, profile.0)?;
        self.check_sketch(tile, path.0)?;
        let doc = self.project.tile_mut(tile)?;
        let route = follow_route(doc, path)?;
        doc.follow_me(profile.0, profile.1, &route)
            .map_err(kernel_err)?;
        self.guard_reach(tile)?;
        self.record(tile);
        Ok(())
    }

    /// Sweeps a solid's face along the drawing connected to `path_edge`, merging
    /// the result with that solid when they touch. One undo step.
    pub fn follow_me_face(
        &mut self,
        tile: TileKey,
        source: SnapSource,
        path: (SketchId, kernel::SketchEdgeId),
    ) -> Result<(), EditError> {
        self.check_source(tile, source)?;
        self.check_sketch(tile, path.0)?;
        let inference::ElementRef::Face(face) = source.element else {
            return Err(EditError::Unsupported("error.follow_face_only"));
        };
        self.check_tile(tile)?;
        let doc = self.project.tile_mut(tile)?;
        let route = follow_route(doc, path)?;
        doc.follow_me_face(source.object, face, &route, None)
            .map_err(kernel_err)?;
        self.guard_reach(tile)?;
        self.record(tile);
        Ok(())
    }

    /// Groups `nodes`, top-level nodes of one tile, as one undo step. Returns
    /// the group.
    pub fn group(&mut self, tile: TileKey, nodes: &[NodeId]) -> Result<NodeId, EditError> {
        self.check_nodes(tile, nodes)?;
        let (group, _) = self
            .project
            .tile_mut(tile)?
            .group_nodes(nodes)
            .map_err(kernel_err)?;
        self.record(tile);
        Ok(NodeId::Group(group))
    }

    /// Turns `nodes`, top-level nodes of one tile, into one instance of a new
    /// component, as one undo step. Returns the instance.
    pub fn make_component(&mut self, tile: TileKey, nodes: &[NodeId]) -> Result<NodeId, EditError> {
        self.check_nodes(tile, nodes)?;
        let (_, instance, _) = self
            .project
            .tile_mut(tile)?
            .make_component(nodes)
            .map_err(kernel_err)?;
        self.record(tile);
        Ok(NodeId::Instance(instance))
    }

    /// Dissolves the groups and explodes the component instances among `nodes`
    /// back into what they hold, as one undo step. Plain objects are left alone;
    /// with nothing else, that is refused. On refusal nothing changes.
    pub fn dissolve(&mut self, tile: TileKey, nodes: &[NodeId]) -> Result<(), EditError> {
        self.check_nodes(tile, nodes)?;
        let doc = self.project.tile_mut(tile)?;
        let mut made = 0;
        for node in nodes {
            let done = match *node {
                NodeId::Group(g) => doc.ungroup(g).map(|_| ()),
                NodeId::Instance(i) => doc.explode_instance(i).map(|_| ()),
                NodeId::Object(_) => continue,
            };
            if let Err(e) = done {
                for _ in 0..made {
                    doc.undo().map_err(kernel_err)?;
                }
                return Err(kernel_err(e));
            }
            made += 1;
        }
        if made == 0 {
            return Err(EditError::Unsupported("error.not_group_or_component"));
        }
        self.record_steps(tile, made);
        Ok(())
    }

    /// Deletes top-level `nodes` of one tile, as one undo step.
    pub fn delete_nodes(&mut self, tile: TileKey, nodes: &[NodeId]) -> Result<(), EditError> {
        self.check_nodes(tile, nodes)?;
        self.project
            .tile_mut(tile)?
            .delete_selection(nodes, &[], &[])
            .map_err(kernel_err)?;
        self.record(tile);
        Ok(())
    }

    /// Undoes the op just applied when it pushed the tile past the kernel
    /// frame bound.
    fn guard_reach(&mut self, key: TileKey) -> Result<(), EditError> {
        if self.within_reach {
            return Ok(());
        }
        let doc = self.project.tile_mut(key)?;
        let reach_m = horizontal_reach(doc);
        if reach_m > KERNEL_FRAME_BOUND_M {
            doc.undo().map_err(kernel_err)?;
            // The op wiped the document's redo and the undo left itself there:
            // redoing from here would bring the refused edit back.
            self.redo.clear();
            return Err(EditError::OutOfTile { tile: key, reach_m });
        }
        Ok(())
    }

    fn check_distance(distance: f64) -> Result<(), EditError> {
        if distance.is_finite() && distance.abs() <= PROJECT_BOUND_M {
            Ok(())
        } else {
            Err(EditError::OutOfProject)
        }
    }

    /// Extrudes a closed sketch region along the sketch normal.
    pub fn extrude(
        &mut self,
        key: TileKey,
        sketch: SketchId,
        region: SketchRegionId,
        distance: f64,
    ) -> Result<ObjectId, EditError> {
        Self::check_distance(distance)?;
        self.check_sketch(key, sketch)?;
        self.check_tile(key)?;
        let doc = self.project.tile_mut(key)?;
        let (object, _) = doc
            .extrude_region(sketch, region, distance)
            .map_err(kernel_err)?;
        self.guard_reach(key)?;
        self.record(key);
        Ok(object)
    }

    /// Extrudes every prism from z = 0 up to its height as its own top-level
    /// solid, in the tile that holds its bounding-box center, and writes its
    /// `attrs` under namespace `wangungis`. The whole call is ONE undo step,
    /// across any number of tiles. A prism that is refused is rolled back
    /// completely and listed in `failed`; the others go on. Nothing added
    /// means no undo step. Refused whole while a group or component is open.
    pub fn add_footprints(&mut self, prisms: &[Prism]) -> Result<FootprintReport, EditError> {
        if self.session().is_some() {
            return Err(EditError::OutOfScope);
        }
        let mut report = FootprintReport {
            added: 0,
            failed: Vec::new(),
        };
        let mut steps: BTreeMap<TileKey, u32> = BTreeMap::new();
        let mut created: BTreeSet<TileKey> = BTreeSet::new();
        let mut rolled_back = false;
        for (index, prism) in prisms.iter().enumerate() {
            let (key, local) = match prism_local(prism) {
                Ok(p) => p,
                Err(e) => {
                    report.failed.push((index, e));
                    continue;
                }
            };
            let existed = self.project.tiles.contains_key(&key);
            // No `?`: an early return would strand earlier prisms without an undo step.
            let doc = match self.project.tile_mut(key) {
                Ok(doc) => doc,
                Err(e) => {
                    report.failed.push((index, e.into()));
                    continue;
                }
            };
            if !existed {
                created.insert(key);
            }
            match extrude_prism(doc, &local, prism, &mut rolled_back) {
                Ok(n) => {
                    *steps.entry(key).or_default() += n;
                    report.added += 1;
                }
                Err(e) => report.failed.push((index, e)),
            }
        }
        // A tile made for a prism that then failed stays out of the project.
        for key in created {
            if !steps.contains_key(&key) {
                self.project.tiles.remove(&key);
            }
        }
        if rolled_back {
            // A rollback leaves its undone entries on the tile document's redo
            // stack, above any entry the user undid before. Keep the project's
            // redo in step with it: gone.
            self.redo.clear();
        }
        if steps.is_empty() {
            return Ok(report);
        }
        for (&key, n) in &mut steps {
            *n += self.sync_tags(key);
            self.touch(key);
        }
        self.undo.push(Step::Batch(steps.into_iter().collect()));
        self.redo.clear();
        Ok(report)
    }

    /// Adds each patch as ONE open surface object (class `Terrain`, namespace
    /// `wangungis`) in its tile, through Hew's importer. The whole call is ONE
    /// undo step across tiles. A patch that is refused (no triangle, an index
    /// out of range, a value that is not finite, a point past
    /// `PROJECT_BOUND_M` or more than `KERNEL_FRAME_BOUND_M` from the tile
    /// center, or a mesh Hew refuses) is rolled back completely and listed in
    /// `failed`; the others go on. Nothing added means no undo step. Refused
    /// whole while a group or component is open.
    pub fn add_terrain(&mut self, patches: &[TerrainPatch]) -> Result<TerrainReport, EditError> {
        if self.session().is_some() {
            return Err(EditError::OutOfScope);
        }
        let mut report = TerrainReport {
            triangles: 0,
            failed: Vec::new(),
        };
        let mut steps: Vec<(TileKey, u32)> = Vec::new();
        let mut created: BTreeSet<TileKey> = BTreeSet::new();
        let mut rolled_back = false;
        for (index, patch) in patches.iter().enumerate() {
            let scene = match terrain_scene(patch) {
                Ok(scene) => scene,
                Err(e) => {
                    report.failed.push((index, e));
                    continue;
                }
            };
            let existed = self.project.tiles.contains_key(&patch.tile);
            let doc = match self.project.tile_mut(patch.tile) {
                Ok(doc) => doc,
                Err(e) => {
                    report.failed.push((index, e.into()));
                    continue;
                }
            };
            if !existed {
                created.insert(patch.tile);
            }
            let before = doc.undo_depth();
            let made = match doc.ingest(scene, Vec::new()) {
                Ok((r, _)) if r.objects_created == 1 => Ok(()),
                Ok((r, _)) => Err(EditError::Kernel(
                    r.skipped
                        .first()
                        .map_or("terrain was not built".into(), |s| s.reason.clone()),
                )),
                Err(e) => Err(kernel_err(e)),
            };
            let n = doc.undo_depth() - before;
            match made {
                Ok(()) => {
                    steps.push((patch.tile, n as u32));
                    report.triangles += patch.triangles.len();
                }
                Err(e) => {
                    rolled_back |= n > 0;
                    for _ in 0..n {
                        doc.undo().map_err(kernel_err)?;
                    }
                    report.failed.push((index, e));
                }
            }
        }
        for key in created {
            if !steps.iter().any(|(k, _)| *k == key) {
                self.project.tiles.remove(&key);
            }
        }
        if rolled_back {
            // See `add_footprints`: the rollback leaves entries on the tile's redo stack.
            self.redo.clear();
        }
        if steps.is_empty() {
            return Ok(report);
        }
        // Once per tile: a second patch there finds the colours already in.
        for (key, n) in &mut steps {
            *n += self.sync_tags(*key);
            self.touch(*key);
        }
        self.undo.push(Step::Batch(steps));
        self.redo.clear();
        Ok(report)
    }

    /// Replaces the upright prism `object` (a top-level solid of `key`: one
    /// horizontal top face and one horizontal bottom face with the same outline,
    /// courtyards included, all else vertical) by a solid with the same walls up
    /// to the top face and a roof of `kind` on it. Any simple outline works
    /// (L, T, U, courtyards): see `wangungis_lod::roof_solid_polygon`. `ridge_h` is the height of the highest point over
    /// the old top (ignored for a flat roof). The new solid keeps the old
    /// object's `wangungis` attributes, tags and name, and gets `wangungis.roof`
    /// = the kind (and `wangungis.roof_overhang` = `overhang` metres when above
    /// 0; rectangles only, see `wangungis_lod::roof_solid`); face paint is not kept. ONE undo step; a refusal changes
    /// nothing and records nothing. Refused while a group or component is open.
    pub fn apply_roof(
        &mut self,
        key: TileKey,
        object: ObjectId,
        kind: RoofKind,
        ridge_h: f64,
        overhang: f64,
    ) -> Result<ObjectId, EditError> {
        if kind != RoofKind::Flat && !(ridge_h.is_finite() && ridge_h > 0.0) {
            return Err(EditError::Unsupported("error.roof_height"));
        }
        let prism = self.roofable(key, object)?;
        self.roof_on(key, object, prism, (kind, 0), ridge_h, overhang)
    }

    /// The rings, bottom and top of `object`, if [`Scene::apply_roof`] may roof it.
    fn roofable(&self, key: TileKey, object: ObjectId) -> Result<PrismRings, EditError> {
        let node = NodeId::Object(object);
        if self.in_building(key, object) {
            return Err(EditError::Unsupported("error.roof_in_building"));
        }
        if self.session().is_some() {
            return Err(EditError::OutOfScope);
        }
        self.check_nodes(key, &[node])?;
        let doc = self.project.tiles.get(&key).ok_or(EditError::OutOfScope)?;
        if !doc.top_level_nodes().contains(&node) || !node_visible(doc, node) {
            return Err(EditError::OutOfScope);
        }
        prism_of(doc, object).ok_or_else(|| {
            let open = |f| {
                matches!(
                    face_label(doc, object, f),
                    Some(Surface::Window | Surface::Door)
                )
            };
            let has_openings = doc
                .object(object)
                .is_some_and(|o| o.faces().keys().any(open));
            EditError::Unsupported(if has_openings {
                "error.roof_has_openings"
            } else {
                "error.roof_not_box"
            })
        })
    }

    /// Puts the roofed solid over `rings`, walls from `z_bottom` to `z_top`, in
    /// the place of `object`: ONE undo step.
    fn roof_on(
        &mut self,
        key: TileKey,
        object: ObjectId,
        (rings, z_bottom, z_top): PrismRings,
        (kind, turn): (RoofKind, u8),
        ridge_h: f64,
        overhang: f64,
    ) -> Result<ObjectId, EditError> {
        let poly = wangungis_lod::roof_solid_polygon_turned(
            &rings, z_bottom, z_top, kind, ridge_h, overhang, turn,
        )
        .map_err(|e| {
            EditError::Unsupported(match e {
                wangungis_lod::RoofError::BadHeight => "error.roof_height",
                wangungis_lod::RoofError::TooSteep => "error.roof_steep",
                wangungis_lod::RoofError::RectangleOnly => "error.roof_rect_only",
                wangungis_lod::RoofError::BadOverhang => "error.roof_overhang",
                _ => "error.roof_footprint",
            })
        })?;
        self.put_roof(key, object, &poly, kind.as_str(), overhang)
    }

    /// Puts the roofed solid `poly` (tile-local) in the place of `object`, with
    /// `wangungis.roof` = `roof`: ONE undo step.
    fn put_roof(
        &mut self,
        key: TileKey,
        object: ObjectId,
        poly: &wangungis_lod::Polyhedron,
        roof: &str,
        overhang: f64,
    ) -> Result<ObjectId, EditError> {
        let node = NodeId::Object(object);
        check_roof_reach(key, poly)?;
        let doc = self.project.tiles.get(&key).ok_or(EditError::OutOfScope)?;
        let attrs = doc
            .attr_get(&kernel::AttrTarget::Entity(kernel::EntityRef::Object(
                object,
            )))
            .ok()
            .flatten()
            .cloned()
            .unwrap_or_default();
        let scene = roof_scene(poly, roof, overhang, attrs, doc.node_tags(node).to_vec());
        self.replace_solid(key, object, scene, |_, _, _| Ok(()))
    }

    /// Puts the one mesh of `scene` in the place of the solid `old`, with its
    /// name (or none), as ONE undo step. It must come out as one closed solid
    /// with exactly the faces asked for. `finish` gets the new solid and its
    /// faces in the recipe's order, while `old` is still there. On an error
    /// the document is as before, redo included.
    fn replace_solid(
        &mut self,
        key: TileKey,
        old: ObjectId,
        scene: ImportScene,
        finish: impl FnOnce(&mut Document, ObjectId, &[kernel::FaceId]) -> Result<(), EditError>,
    ) -> Result<ObjectId, EditError> {
        self.edit_parts(key, "Reshape", |doc| {
            let name = doc.object_name(old).map(str::to_owned);
            let (made, faces) = add_solid(doc, name, scene)?;
            // Back into the building group, before `finish` puts parts by it.
            if let Some(group) = doc.node_parent(NodeId::Object(old)) {
                doc.reparent_nodes(&[NodeId::Object(made)], Some(group))
                    .map_err(kernel_err)?;
            }
            finish(doc, made, &faces)?;
            doc.delete_selection(&[NodeId::Object(old)], &[], &[])
                .map_err(kernel_err)?;
            Ok(made)
        })
    }

    /// Whether `object` may be an operand of [`Scene::boolean`] now: a visible
    /// top-level solid of `tile`, with no group or component open.
    pub fn can_combine(&self, tile: TileKey, object: ObjectId) -> bool {
        self.session().is_none()
            && self
                .project
                .tiles
                .get(&tile)
                .is_some_and(|doc| combinable(doc, object))
    }

    /// Combines two top-level solids of one tile into ONE new solid
    /// (`Union`, `Subtract` = `a` minus `b`, `Intersect`) and hides the
    /// operands. The result must be a single closed solid: an empty result,
    /// separate pieces or an inner cavity are refused. It takes `a`'s
    /// attributes, tags and name, except `wangungis.roof` and `wangungis.roof_overhang` (the shape changed);
    /// `wangungis.height_m`, when `a` has it, becomes the result's z-span.
    /// ONE undo step; a refusal changes nothing and records nothing. The
    /// result is first built and checked on copies of the operands, so a
    /// refusal for the shape of the result never touches the document, the
    /// redo stack included. Refused while a group or component is open.
    pub fn boolean(
        &mut self,
        a: (TileKey, ObjectId),
        b: (TileKey, ObjectId),
        op: BooleanOp,
    ) -> Result<ObjectId, EditError> {
        if self.in_building(a.0, a.1) || self.in_building(b.0, b.1) {
            return Err(EditError::Unsupported("error.boolean_in_building"));
        }
        if self.session().is_some() {
            return Err(EditError::OutOfScope);
        }
        if a.0 != b.0 {
            return Err(EditError::Unsupported("error.boolean_tiles"));
        }
        if a.1 == b.1 {
            return Err(EditError::Unsupported("error.boolean_same"));
        }
        let key = a.0;
        let doc = self
            .project
            .tiles
            .get(&key)
            .ok_or(EditError::Unsupported("error.boolean_operand"))?;
        if !combinable(doc, a.1) || !combinable(doc, b.1) {
            return Err(EditError::Unsupported("error.boolean_operand"));
        }
        let first = NodeId::Object(a.1);
        let (Some(oa), Some(ob)) = (doc.object(a.1), doc.object(b.1)) else {
            return Err(EditError::Unsupported("error.boolean_operand"));
        };
        // The same steps as `Document::boolean`, on the operands as they are.
        let mut preview = kernel::Object::boolean(op, oa, ob, &Transform::IDENTITY)
            .map_err(|e| boolean_err(kernel::DocumentError::Boolean(e)))?;
        let keep: Vec<_> = oa
            .coplanar_edge_segments()
            .into_iter()
            .chain(ob.coplanar_edge_segments())
            .collect();
        preview.merge_coplanar_faces(&keep);
        single_solid(&preview)?;
        let attrs = doc
            .attr_get(&kernel::AttrTarget::Entity(kernel::EntityRef::Object(a.1)))
            .ok()
            .flatten()
            .cloned()
            .unwrap_or_default();
        let name = doc.object_name(a.1).map(str::to_owned);
        let tags = doc.node_tags(first).to_vec();

        // The tile exists (read above), so this changes nothing by itself.
        let doc = self.project.tile_mut(key)?;
        let before = doc.undo_depth();
        let built = (|| -> Result<ObjectId, EditError> {
            let (made, _) = doc.boolean(op, a.1, b.1).map_err(boolean_err)?;
            let node = NodeId::Object(made);
            // Defensive: the document's own result is the previewed one.
            let obj = doc
                .object(made)
                .ok_or(EditError::Unsupported("error.boolean_failed"))?;
            let z_span = single_solid(obj)?;
            let target = kernel::AttrTarget::Entity(kernel::EntityRef::Object(made));
            // Since v1.5 Hew hands the first operand's attributes on itself.
            for k in ["roof", "roof_overhang"] {
                let has = doc.attr_get(&target).map_err(kernel_err)?;
                if has
                    .and_then(|d| d.get(wangungis_scene::NS)?.get(k))
                    .is_some()
                {
                    doc.attr_delete(target.clone(), wangungis_scene::NS, Some(k))
                        .map_err(kernel_err)?;
                }
            }
            for (ns, entries) in &attrs {
                for (k, v) in entries {
                    let own = ns == wangungis_scene::NS;
                    if own && (k == "roof" || k == "roof_overhang") {
                        continue;
                    }
                    let v = if own && k == "height_m" {
                        AttrValue::Float(z_span)
                    } else {
                        v.clone()
                    };
                    doc.attr_set(target.clone(), ns, k, v).map_err(kernel_err)?;
                }
            }
            for path in tags {
                doc.add_node_tag(node, path).map_err(kernel_err)?;
            }
            if name.is_some() {
                doc.set_node_name(node, name).map_err(kernel_err)?;
            }
            Ok(made)
        })();
        let n = doc.undo_depth() - before;
        match built {
            // Hew keeps every undo step (no cap in `Document`), so the depth
            // difference is the step count; none would mean nothing to undo.
            Ok(made) if n > 0 => {
                self.record_steps(key, n as u32);
                Ok(made)
            }
            other => {
                if n > 0 {
                    // Only now was something changed: the rollback leaves
                    // entries on the tile's redo stack, so the project's own
                    // are dropped, as in `apply_roof`.
                    self.redo.clear();
                }
                for _ in 0..n {
                    doc.undo().map_err(kernel_err)?;
                }
                Err(other
                    .err()
                    .unwrap_or(EditError::Unsupported("error.boolean_failed")))
            }
        }
    }

    /// Pushes or pulls a solid's face. A push past the far wall cuts through.
    pub fn push_pull(
        &mut self,
        key: TileKey,
        source: SnapSource,
        distance: f64,
    ) -> Result<(), EditError> {
        Self::check_distance(distance)?;
        self.check_source(key, source)?;
        let inference::ElementRef::Face(face) = source.element else {
            return Err(EditError::Unsupported("error.pushpull_face_only"));
        };
        self.check_tile(key)?;
        let doc = self.project.tile_mut(key)?;
        let object = doc
            .object(source.object)
            .ok_or(EditError::Kernel(t("error.object_missing").into()))?;
        if object.push_pull_overshoots(face, distance) {
            doc.push_pull_through(source.object, face, distance)
                .map_err(kernel_err)?;
        } else {
            doc.apply_object_op(source.object, KernelOp::PushPull { face, distance })
                .map_err(kernel_err)?;
        }
        self.guard_reach(key)?;
        self.record(key);
        Ok(())
    }

    /// Extrudes a solid's face into a new solid, leaving this one as it is. The
    /// two share the face, which Hew's freely overlapping solids allow.
    pub fn extrude_face_new(
        &mut self,
        key: TileKey,
        source: SnapSource,
        distance: f64,
    ) -> Result<ObjectId, EditError> {
        Self::check_distance(distance)?;
        self.check_source(key, source)?;
        let inference::ElementRef::Face(face) = source.element else {
            return Err(EditError::Unsupported("error.pushpull_face_only"));
        };
        self.check_tile(key)?;
        let doc = self.project.tile_mut(key)?;
        let (object, _) = doc
            .extrude_face_as_new_object(source.object, face, distance)
            .map_err(kernel_err)?;
        self.guard_reach(key)?;
        self.record(key);
        Ok(object)
    }

    /// Pulls every target by `distance` along its own normal, as one undo step:
    /// solid faces and regions alike, all in one tile. With `keep`, solid faces
    /// leave as new solids. One refused means none move.
    pub fn push_pull_many(
        &mut self,
        targets: &[tool::Target],
        distance: f64,
        keep: bool,
    ) -> Result<(), EditError> {
        use tool::Target;
        let Some(tile) = targets.first().map(Target::tile) else {
            return Ok(());
        };
        if targets.iter().any(|t| t.tile() != tile) {
            return Err(EditError::Unsupported("error.pushpull_one_tile"));
        }
        let mark = self.undo.len();
        for target in targets {
            let done = match *target {
                Target::Region { .. } if keep => {
                    Err(EditError::Unsupported("error.new_solid_face_only"))
                }
                Target::Region {
                    tile,
                    sketch,
                    region,
                } => self.extrude(tile, sketch, region, distance).map(|_| ()),
                Target::Solid { tile, source } if keep => {
                    self.extrude_face_new(tile, source, distance).map(|_| ())
                }
                Target::Solid { tile, source } => self.push_pull(tile, source, distance),
            };
            if let Err(e) = done {
                if self.undo.len() > mark {
                    while self.undo.len() > mark {
                        self.undo()?;
                    }
                    // Hew's redo went with the first edit; ours must follow it.
                    self.redo.clear();
                }
                return Err(e);
            }
        }
        // Everything since the mark came from the loop above: edits on this tile.
        let steps = self
            .undo
            .split_off(mark)
            .iter()
            .map(|e| match e {
                Step::Edit(_, steps) => *steps,
                Step::Batch(_) | Step::Cloud { .. } => 0,
            })
            .sum();
        self.undo.push(Step::Edit(tile, steps));
        Ok(())
    }

    /// The face of `node` that looks along `normal`, furthest that way when it
    /// has several. Only a loose solid has one: a group or component is edited
    /// from inside.
    pub fn matching_face(&self, tile: TileKey, node: NodeId, normal: Vec3) -> Option<SnapSource> {
        let NodeId::Object(id) = node else {
            return None;
        };
        let object = self.project.tiles.get(&tile)?.object(id)?;
        object
            .faces()
            .iter()
            .filter(|(_, f)| (f.plane.normal() - normal).length() < kernel::tol::NORMAL_DIRECTION)
            .max_by(|(_, a), (_, b)| {
                let along = |p: Point3| (p - Point3::ORIGIN).dot(normal);
                along(a.plane.point()).total_cmp(&along(b.plane.point()))
            })
            .map(|(face, _)| SnapSource {
                object: id,
                element: inference::ElementRef::Face(face),
                instance: None,
            })
    }

    /// Paints a solid's face, or takes the paint off with `None`. One undo step,
    /// and none when the face already looks that way. A material belongs to one
    /// document, so each tile holds its own of the same color. It stays in the
    /// tile's palette after an undo, as Hew does not undo palette additions.
    ///
    /// A face whose material name is a label (`Surface::from_label`) keeps the
    /// name whatever is painted on it, as the name is what says it is a window,
    /// a door or the side of a recess.
    pub fn paint(
        &mut self,
        key: TileKey,
        source: SnapSource,
        paint: Option<&Paint>,
    ) -> Result<(), EditError> {
        self.check_source(key, source)?;
        let inference::ElementRef::Face(face) = source.element else {
            return Err(EditError::Unsupported("error.paint_face_only"));
        };
        self.check_tile(key)?;
        let texture = paint.and_then(|p| p.texture.as_ref());
        if let Some(image) = texture
            && !image.world_size.into_iter().all(texture::fits)
        {
            return Err(EditError::Refused("error.texture_size"));
        }
        let doc = self.project.tile_mut(key)?;
        let label = face_label(doc, source.object, face);
        let wanted = match label {
            Some(kind) => kind.label().map(|name| {
                let color = paint.map_or_else(|| label_color(kind), |p| p.color);
                (name.to_owned(), color)
            }),
            None => paint.map(|p| (p.name.clone(), p.color)),
        };
        let material = wanted.map(|(name, color)| palette(doc, &name, color, texture, label));
        let shown = doc
            .face_material(source.object, face)
            .or_else(|| doc.object(source.object).and_then(|o| o.default_material()));
        let had_image = shown
            .and_then(|m| doc.material(m))
            .is_some_and(|m| m.texture.is_some());
        let mut steps = 0;
        if doc.face_material(source.object, face) != material {
            doc.paint_face(source.object, face, material)
                .map_err(kernel_err)?;
            steps += 1;
            // A frame left over would misplace the object's own image, which a
            // face with no paint falls back to.
            if had_image
                && texture.is_none()
                && doc
                    .face_uv_frame(source.object, face)
                    .is_some_and(|f| f.is_some())
            {
                doc.set_face_uv_frame(source.object, face, None)
                    .map_err(kernel_err)?;
                steps += 1;
            }
        } else if texture.is_none()
            || doc
                .face_uv_frame(source.object, face)
                .is_some_and(|f| f.is_some())
        {
            return Ok(());
        }
        // A new image starts upright: a held position is measured in the old one's size.
        if let Some(texture) = texture
            && let Some(normal) = texture::normal_of(doc, source.object, face)
        {
            let frame = texture::upright(normal, texture.world_size);
            // The size is checked above, so the frame is a sound one.
            doc.set_face_uv_frame(source.object, face, Some(frame))
                .map_err(kernel_err)?;
            steps += 1;
        }
        self.record_steps(key, steps);
        Ok(())
    }

    /// Puts a point cloud at `to` from its place in the LAS, as one undo step. `from`
    /// is where the step goes back to: a gesture has moved it along the way.
    pub fn move_cloud(&mut self, id: u32, from: [f64; 3], to: [f64; 3]) -> Result<(), EditError> {
        if !to
            .iter()
            .all(|v| v.is_finite() && v.abs() <= PROJECT_BOUND_M)
        {
            return Err(EditError::Unsupported("error.cloud_too_far"));
        }
        if self.clouds.offset_of(id).is_none() {
            return Err(EditError::Unsupported("error.cloud_removed"));
        }
        self.clouds.set_offset(id, to);
        self.undo.push(Step::Cloud { id, from, to });
        self.redo.clear();
        self.clouds_moved = true;
        Ok(())
    }

    /// Whether a cloud changed place since the last call, as its offset is saved.
    pub fn take_clouds_moved(&mut self) -> bool {
        std::mem::take(&mut self.clouds_moved)
    }

    /// Takes off steps of clouds no longer in the project: they have nothing to do.
    fn drop_gone_clouds(stack: &mut Vec<Step>, clouds: &CloudSet) {
        while let Some(Step::Cloud { id, .. }) = stack.last() {
            if clouds.offset_of(*id).is_some() {
                return;
            }
            stack.pop();
        }
    }

    /// Undoes the latest edit, in whichever tile it happened. `None` also when it
    /// moved a point cloud, which belongs to no tile.
    pub fn undo(&mut self) -> Result<Option<TileKey>, EditError> {
        Self::drop_gone_clouds(&mut self.undo, &self.clouds);
        let Some(step) = self.undo.last().cloned() else {
            return Ok(None);
        };
        let key = match &step {
            Step::Edit(key, steps) => {
                let doc = self.project.tile_mut(*key)?;
                let before = lods::state(doc);
                for _ in 0..*steps {
                    doc.undo().map_err(kernel_err)?;
                }
                lods::settle(doc, before);
                Some(*key)
            }
            Step::Batch(tiles) => {
                for (key, steps) in tiles.iter().rev() {
                    let doc = self.project.tile_mut(*key)?;
                    let before = lods::state(doc);
                    for _ in 0..*steps {
                        doc.undo().map_err(kernel_err)?;
                    }
                    lods::settle(doc, before);
                    self.touch(*key);
                }
                tiles.first().map(|(key, _)| *key)
            }
            Step::Cloud { id, from, .. } => {
                self.clouds.set_offset(*id, *from);
                self.clouds_moved = true;
                None
            }
        };
        self.undo.pop();
        self.redo.push(step);
        if let Some(key) = key {
            self.touch(key);
        }
        Ok(key)
    }

    /// Redoes the latest undone edit.
    pub fn redo(&mut self) -> Result<Option<TileKey>, EditError> {
        Self::drop_gone_clouds(&mut self.redo, &self.clouds);
        let Some(step) = self.redo.last().cloned() else {
            return Ok(None);
        };
        let key = match &step {
            Step::Edit(key, steps) => {
                let doc = self.project.tile_mut(*key)?;
                let before = lods::state(doc);
                for _ in 0..*steps {
                    doc.redo().map_err(kernel_err)?;
                }
                lods::settle(doc, before);
                Some(*key)
            }
            Step::Batch(tiles) => {
                for (key, steps) in tiles {
                    let doc = self.project.tile_mut(*key)?;
                    let before = lods::state(doc);
                    for _ in 0..*steps {
                        doc.redo().map_err(kernel_err)?;
                    }
                    lods::settle(doc, before);
                    self.touch(*key);
                }
                tiles.first().map(|(key, _)| *key)
            }
            Step::Cloud { id, to, .. } => {
                self.clouds.set_offset(*id, *to);
                self.clouds_moved = true;
                None
            }
        };
        self.redo.pop();
        self.undo.push(step);
        if let Some(key) = key {
            self.touch(key);
        }
        Ok(key)
    }
}

#[cfg(test)]
mod prism_tests {
    use super::{level, same_outline};
    use kernel::Point3;

    fn ring(pts: &[[f64; 2]], z: f64) -> Vec<Point3> {
        pts.iter().map(|p| Point3::new(p[0], p[1], z)).collect()
    }

    const BOX: [[f64; 2]; 4] = [[0.0, 0.0], [10.0, 0.0], [10.0, 5.0], [0.0, 5.0]];
    const HOLE: [[f64; 2]; 4] = [[2.0, 1.0], [2.0, 3.0], [4.0, 3.0], [4.0, 1.0]];

    #[test]
    fn level_refuses_nan_and_infinite_heights() {
        let mut top = ring(&BOX, 5.0);
        assert_eq!(level(&[top.clone()]), Some(5.0));
        top[3].z = f64::NAN;
        assert_eq!(level(&[top.clone()]), None);
        top[3].z = f64::INFINITY;
        assert_eq!(level(&[top]), None);
        assert_eq!(level(&[]), None);
        // Midpoint without overflow, and a spread over the tolerance.
        let wide = ring(&BOX, 5.0);
        assert!((level(&[wide]).unwrap() - 5.0).abs() < 1e-12);
        let mut tilted = ring(&BOX, 5.0);
        tilted[0].z = 5.1;
        assert_eq!(level(&[tilted]), None);
        let huge = vec![
            Point3::new(0.0, 0.0, 1.7e308),
            Point3::new(1.0, 0.0, 1.7e308),
            Point3::new(1.0, 1.0, 1.7e308),
        ];
        assert_eq!(level(&[huge]), Some(1.7e308));
    }

    #[test]
    fn the_same_outline_matches_in_any_rotation_and_direction() {
        let top = vec![ring(&BOX, 10.0), ring(&HOLE, 10.0)];
        assert!(same_outline(&top, &[ring(&BOX, 0.0), ring(&HOLE, 0.0)]));
        let mut turned = BOX;
        turned.rotate_left(2);
        let mut back = HOLE;
        back.reverse();
        assert!(same_outline(&top, &[ring(&turned, 0.0), ring(&back, 0.0)]));
    }

    #[test]
    fn a_different_outline_is_not_the_same() {
        let top = vec![ring(&BOX, 10.0), ring(&HOLE, 10.0)];
        // Fewer or more loops below, with or without matching ones.
        assert!(!same_outline(&top, &[ring(&BOX, 0.0)]));
        let extra = [[6.0, 1.0], [6.0, 3.0], [8.0, 3.0], [8.0, 1.0]];
        assert!(!same_outline(
            &top,
            &[ring(&BOX, 0.0), ring(&HOLE, 0.0), ring(&extra, 0.0)]
        ));
        assert!(!same_outline(
            &[ring(&BOX, 10.0)],
            &[ring(&BOX, 0.0), ring(&HOLE, 0.0)]
        ));
        // A hole where the outer ring should be.
        assert!(!same_outline(&top, &[ring(&HOLE, 0.0), ring(&BOX, 0.0)]));
        // The same corners in another cyclic order.
        let crossed = [BOX[0], BOX[2], BOX[1], BOX[3]];
        assert!(!same_outline(&[ring(&BOX, 10.0)], &[ring(&crossed, 0.0)]));
        // A bowed bottom edge: a corner of the top near two bottom corners,
        // one bottom corner 2 cm off every top corner.
        let top5 = ring(
            &[
                [0.0, 0.0],
                [0.0, 5e-7],
                [10.0, 0.0],
                [10.0, 5.0],
                [0.0, 5.0],
            ],
            10.0,
        );
        let bottom5 = ring(
            &[
                [0.0, 0.0],
                [10.0, 0.0],
                [10.0, 5.0],
                [5.0, 5.02],
                [0.0, 5.0],
            ],
            0.0,
        );
        assert!(!same_outline(&[top5], &[bottom5]));
        assert!(!same_outline(&[], &[]));
    }
}

#[cfg(test)]
mod replace_tests {
    use super::*;

    /// A failure after `ingest` cannot be provoked from outside: inject one.
    #[test]
    fn a_failure_after_ingest_changes_nothing() {
        let origin = wangungis_scene::ProjectOrigin {
            epsg: 32749,
            origin: [430_000.0, 9_150_000.0, 0.0],
        };
        let mut s = Scene::new(Project::new(Some(origin)).unwrap());
        let prism = Prism {
            outer: vec![[10.0, 10.0], [14.0, 10.0], [14.0, 13.0], [10.0, 13.0]],
            holes: vec![],
            height: 3.0,
            attrs: vec![],
        };
        s.add_footprints(std::slice::from_ref(&prism)).unwrap();
        s.add_footprints(&[Prism {
            outer: prism.outer.iter().map(|p| [p[0] + 10.0, p[1]]).collect(),
            ..prism
        }])
        .unwrap();
        let (&key, doc) = s.project.tiles.iter().next().unwrap();
        let old = doc.visible_object_ids()[0];
        s.undo().unwrap();
        let before = s.project.save();
        let rings = prism_of(&s.project.tiles[&key], old).unwrap();
        let poly =
            wangungis_lod::roof_solid_polygon(&rings.0, rings.1, rings.2, RoofKind::Flat, 0.0, 0.0)
                .unwrap();
        let scene = roof_scene(&poly, "flat", 0.0, Default::default(), Vec::new());
        let failed = s.replace_solid(key, old, scene, |_, _, _| Err(EditError::OutOfProject));
        assert_eq!(failed, Err(EditError::OutOfProject));
        assert_eq!(s.project.save(), before);
        assert!(s.can_redo());
        s.redo().unwrap();
        assert_eq!(s.project.tiles[&key].visible_object_ids().len(), 2);
    }
}
