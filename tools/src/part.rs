//! Parts of a 2D drawing or a solid: corners, lines or faces that Move takes
//! along, with what is attached following.

use std::collections::BTreeSet;

use inference::{CrossedEdge, ElementRef, SnapKind};
use kernel::{
    AttrTarget, Document, EntityRef, FaceId, ImportAttrTarget, ImportNode, ImportScene, MeshExtra,
    MeshRecipe, NO_MATERIAL, NodeId, ObjectId, Point3, SketchId, SketchVertexId, SurfaceRef,
    Transform, Vec3, VertexId, tol,
};
use wangungis_scene::project::{TileKey, node_visible};

use crate::building::see_through;
use crate::deform::{DeformError, Mesh, deform};
use crate::tool::MIN_LEN;
use crate::{
    EditError, Hit, IN_PLANE, MAX_PREVIEW_LINES, Scene, check_reach, check_reach_3d, drawable,
    in_scope, offset, on_segment, onset, shape_err,
};

#[derive(Debug, Clone, PartialEq)]
pub enum PartOwner {
    Solid(kernel::ObjectId),
    Sketch(SketchId),
}

#[derive(Debug, Clone, PartialEq)]
pub enum PartKind {
    Point,
    Edge,
    Face,
}

/// What Move takes of a drawing or solid. It holds tile-local points, not ids:
/// ids change with an edit.
#[derive(Debug, Clone, PartialEq)]
pub struct PartRef {
    pub tile: TileKey,
    pub owner: PartOwner,
    pub kind: PartKind,
    pub points: Vec<Point3>,
}

/// `delta` without its part square to `plane`.
fn flat(plane: kernel::Plane, delta: Vec3) -> Vec3 {
    let n = plane.normal();
    delta - n * delta.dot(n)
}

/// The vertices of `object` at `points`. `None`: a point has no vertex, or more
/// than one, or there are no points.
fn corners(object: &kernel::Object, points: &[Point3]) -> Option<BTreeSet<VertexId>> {
    // ponytail: every point against every vertex; sort if a move of thousands
    // of corners stalls.
    let found = points
        .iter()
        .map(|at| {
            let mut near = object
                .vertices()
                .iter()
                .filter(|(_, v)| (v.position - *at).length() <= IN_PLANE);
            match (near.next(), near.next()) {
                (Some((id, _)), None) => Some(id),
                _ => None,
            }
        })
        .collect::<Option<BTreeSet<_>>>()?;
    (!found.is_empty()).then_some(found)
}

/// Where the corners of `element` are: one for a vertex, two for an edge, and
/// every loop's for a face.
fn element_points(object: &kernel::Object, element: ElementRef) -> Option<Vec<Point3>> {
    match element {
        ElementRef::Vertex(v) => Some(vec![object.vertices().get(v)?.position]),
        ElementRef::Edge(e) => object.edge_endpoints(e).map(|(a, b)| vec![a, b]),
        ElementRef::Face(f) => {
            let face = object.faces().get(f)?;
            let loops = std::iter::once(face.outer_loop).chain(face.inner_loops.iter().copied());
            Some(loops.flat_map(|l| object.loop_positions(l)).collect())
        }
    }
}

/// Hew's import recipe for the reshaped solid `mesh`, which was `old` of `doc`:
/// its tags and attributes (with `drop_roof`, `wangungis.roof` aside, as the
/// shape is no longer that roof), and the soft edges, curves and curved surfaces, which the kernel
/// keeps where they still hold. Paint comes after, see [`repaint`].
// ponytail: Hew's import takes no polygon marks (`Edge::polygon`), and back
// paint only as new palette entries that undo would not take away. Both are
// lost; a kernel call that reshapes in place would keep them.
pub(crate) fn move_scene(
    doc: &Document,
    old: ObjectId,
    object: &kernel::Object,
    moved: &BTreeSet<VertexId>,
    delta: Vec3,
    mesh: Mesh,
    drop_roof: bool,
) -> ImportScene {
    let at = |v: VertexId| {
        let p = object.vertices()[v].position;
        if moved.contains(&v) { p + delta } else { p }
    };
    let mut extra = MeshExtra {
        key: Some(0),
        ..MeshExtra::default()
    };
    for (id, edge) in object.edges() {
        if !edge.soft && edge.curve.is_none() {
            continue;
        }
        let from = object.half_edges()[edge.half_edge];
        let ends = [from.origin, object.half_edges()[from.next].origin];
        let pair = ends.map(at);
        if edge.soft {
            extra.soft_edges.push(pair);
        }
        if let Some(mut curve) = object.edges()[id].curve {
            // A chord moved whole takes its circle along.
            if ends.iter().all(|v| moved.contains(v)) {
                curve.center = curve.center + delta;
            }
            extra.edge_curves.push((pair, curve));
        }
    }
    for surface in object.faces().values().filter_map(|f| f.surface) {
        // As it was, and as it is if it went along: a face takes what fits.
        let mut shifted = surface;
        let (SurfaceRef::Cylinder { axis_point: at, .. }
        | SurfaceRef::Sphere { center: at, .. }
        | SurfaceRef::Torus { center: at, .. }
        | SurfaceRef::Cone { apex: at, .. }) = &mut shifted;
        *at = *at + delta;
        for s in [surface, shifted] {
            if !extra.surfaces.contains(&s) {
                extra.surfaces.push(s);
            }
        }
    }
    let n = mesh.faces.len();
    let recipe = MeshRecipe {
        name: String::new(),
        positions: mesh.positions,
        faces: mesh.faces,
        face_materials: vec![NO_MATERIAL; n],
        face_uv_frames: vec![None; n],
        face_holes: mesh.holes,
        base_material: NO_MATERIAL,
        tags: doc.node_tags(NodeId::Object(old)).to_vec(),
        extra,
    };
    let mut attrs = doc
        .attr_get(&AttrTarget::Entity(EntityRef::Object(old)))
        .ok()
        .flatten()
        .cloned()
        .unwrap_or_default();
    if drop_roof && let Some(ns) = attrs.get_mut(wangungis_scene::NS) {
        ns.remove("roof");
        if ns.is_empty() {
            attrs.remove(wangungis_scene::NS);
        }
    }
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

/// Paints `made` as `old` was: each of its `faces` as the face of `old` it came
/// `from`, and the object itself. The drawings `old` owns go to `made`.
// ponytail: a texture stays put in space rather than moving with its face.
pub(crate) fn repaint(
    doc: &mut Document,
    old: ObjectId,
    made: ObjectId,
    faces: &[FaceId],
    from: &[FaceId],
) -> Result<(), EditError> {
    paint_like(doc, old, made, faces, from)?;
    let fail = |_| EditError::Unsupported("error.move_failed");
    for sketch in doc.object_owned_sketches(old) {
        // ponytail: a drawing whose face is gone becomes a drawing of its own
        // where it was, outside the open group if there is one.
        if doc.set_sketch_object_owner(sketch, Some(made)).is_err() {
            doc.set_sketch_object_owner(sketch, None).map_err(fail)?;
        }
    }
    Ok(())
}

/// The paint of [`repaint`] alone, for a copy that leaves `old` its drawings.
pub(crate) fn paint_like(
    doc: &mut Document,
    old: ObjectId,
    made: ObjectId,
    faces: &[FaceId],
    from: &[FaceId],
) -> Result<(), EditError> {
    let fail = |_| EditError::Unsupported("error.move_failed");
    let Some(object) = doc.object(old) else {
        return Err(EditError::OutOfScope);
    };
    let base = object.default_material();
    let looks: Vec<_> = from
        .iter()
        .map(|f| {
            let face = object.faces().get(*f);
            face.map_or((None, None), |f| (f.material, f.uv_frame))
        })
        .collect();
    if base.is_some() {
        doc.set_object_material(made, base).map_err(fail)?;
    }
    for (&face, (material, frame)) in faces.iter().zip(looks) {
        if material.is_some() {
            doc.paint_face(made, face, material).map_err(fail)?;
        }
        if frame.is_some() {
            doc.set_face_uv_frame(made, face, frame).map_err(fail)?;
        }
    }
    Ok(())
}

impl Scene {
    /// The solid `id`, if its shape can be changed now.
    pub(crate) fn reshapable(
        &self,
        tile: TileKey,
        id: ObjectId,
    ) -> Result<&kernel::Object, EditError> {
        self.reshapable_in(tile, id, false)
    }

    /// [`Scene::reshapable`]; with `through`, also a solid in closed building
    /// groups, for the opening and part tools.
    pub(crate) fn reshapable_in(
        &self,
        tile: TileKey,
        id: ObjectId,
        through: bool,
    ) -> Result<&kernel::Object, EditError> {
        self.check_tile(tile)?;
        let session = self.session();
        let doc = self.project.tiles.get(&tile).ok_or(EditError::OutOfScope)?;
        let node = NodeId::Object(id);
        let inside = through && see_through(doc, node);
        let listed = inside || session.is_some() || doc.top_level_nodes().contains(&node);
        let object = doc
            .object(id)
            .filter(|_| listed && (inside || in_scope(doc, node)) && node_visible(doc, node))
            .ok_or(EditError::OutOfScope)?;
        if object.watertight() != kernel::WatertightState::Watertight {
            return Err(EditError::Unsupported("error.move_failed"));
        }
        if session.is_some_and(|(_, open)| open.iter().any(|n| matches!(n, NodeId::Instance(_)))) {
            return Err(EditError::Unsupported("error.move_in_component"));
        }
        Ok(object)
    }

    /// The corner, edge or face of a solid that `hit` names. `None` where the
    /// whole thing is to move: an instance, a member of a closed group, an open
    /// surface, or a snap that names no element of its own (a center, a
    /// crossing of two edges).
    fn solid_part_at(&self, hit: &Hit) -> Option<PartRef> {
        let source = hit.snap.source.filter(|s| s.instance.is_none())?;
        let kind = match (hit.snap.kind, source.element) {
            (SnapKind::Endpoint, ElementRef::Vertex(_)) => PartKind::Point,
            (SnapKind::Midpoint | SnapKind::OnEdge, ElementRef::Edge(_)) => PartKind::Edge,
            // Where an axis or a guide crosses an edge is still on that edge.
            (SnapKind::Intersection, ElementRef::Edge(_)) if hit.snap.crossed_edge.is_none() => {
                PartKind::Edge
            }
            // Where two solids meet, the snap names the face the line lies on.
            (
                SnapKind::OnFace | SnapKind::OnIntersectionLine | SnapKind::Midpoint,
                ElementRef::Face(_),
            ) => PartKind::Face,
            _ => return None,
        };
        let object = self.reshapable(hit.tile, source.object).ok()?;
        Some(PartRef {
            tile: hit.tile,
            owner: PartOwner::Solid(source.object),
            kind,
            points: element_points(object, source.element)?,
        })
    }

    /// The corner, line or face of a solid, or the corner, line or region of a
    /// drawing, under `hit`, as the snap itself names it. `None` over what
    /// only moves whole, what is out of reach, or nothing.
    pub fn part_at(&self, hit: &Hit) -> Option<PartRef> {
        if self.check_tile(hit.tile).is_err() {
            return None;
        }
        if hit.snap.source.is_some() {
            return self.solid_part_at(hit);
        }
        let doc = self.project.tiles.get(&hit.tile)?;
        let tile = hit.tile;
        let at = offset(hit.snap.position, tile.center());
        let part = |sketch: SketchId, kind: PartKind, ids: Vec<SketchVertexId>| {
            let sk = doc.sketch(sketch)?;
            Some(PartRef {
                tile,
                owner: PartOwner::Sketch(sketch),
                kind,
                points: ids.iter().map(|v| sk.vertices()[*v].position).collect(),
            })
        };
        let visible = doc.visible_sketch_ids();
        let open = |s: SketchId| visible.contains(&s) && self.sketch_editable(tile, s);
        // A corner comes with no provenance: find it by position.
        if hit.snap.kind == SnapKind::Endpoint {
            let corner = visible.iter().copied().filter(|s| open(*s)).find_map(|s| {
                let mut all = doc.sketch(s)?.vertices().iter();
                let (v, _) = all.find(|(_, v)| (v.position - at).length() <= IN_PLANE)?;
                Some((s, v))
            });
            if let Some((sketch, v)) = corner {
                return part(sketch, PartKind::Point, vec![v]);
            }
        }
        if let Some((sketch, edge)) = hit.snap.sketch_source.filter(|s| open(s.0)) {
            let e = doc.sketch(sketch)?.edges().get(edge)?;
            return part(sketch, PartKind::Edge, vec![e.from, e.to]);
        }
        let (sketch, region) = hit.snap.sketch_region_source.filter(|s| open(s.0))?;
        let r = doc.sketch(sketch)?.regions().get(region)?;
        let ids: BTreeSet<SketchVertexId> = r
            .outer
            .iter()
            .chain(r.holes.iter().flatten())
            .copied()
            .collect();
        part(sketch, PartKind::Face, ids.into_iter().collect())
    }

    /// The drawing `p` is part of and its points there, found again by position.
    fn part_vertices(&self, p: &PartRef) -> Option<(&kernel::Sketch, BTreeSet<SketchVertexId>)> {
        let PartOwner::Sketch(id) = p.owner else {
            return None;
        };
        let doc = self.project.tiles.get(&p.tile)?;
        let sk = doc
            .sketch(id)
            .filter(|_| doc.visible_sketch_ids().contains(&id))?;
        let moved = p
            .points
            .iter()
            .map(|at| {
                sk.vertices()
                    .iter()
                    .find(|(_, v)| (v.position - *at).length() <= IN_PLANE)
                    .map(|(id, _)| id)
            })
            .collect::<Option<BTreeSet<_>>>()?;
        (!moved.is_empty()).then_some((sk, moved))
    }

    /// The lines of the part and those attached to it, once moved by `delta`;
    /// project-local.
    pub fn part_lines(&self, p: &PartRef, delta: Vec3) -> Vec<(Point3, Point3)> {
        if let PartOwner::Solid(id) = p.owner {
            return self.solid_lines(p, id, delta);
        }
        let Some((sk, moved)) = self.part_vertices(p) else {
            return Vec::new();
        };
        let d = flat(sk.plane(), delta);
        let c = p.tile.center();
        let at = |v: SketchVertexId| {
            let q = sk.vertices()[v].position;
            onset(if moved.contains(&v) { q + d } else { q }, c)
        };
        sk.edges()
            .values()
            .filter(|e| moved.contains(&e.from) || moved.contains(&e.to))
            .take(MAX_PREVIEW_LINES)
            .map(|e| (at(e.from), at(e.to)))
            .collect()
    }

    fn solid_lines(&self, p: &PartRef, id: ObjectId, delta: Vec3) -> Vec<(Point3, Point3)> {
        let object = self.project.tiles.get(&p.tile).and_then(|d| d.object(id));
        let Some((object, moved)) = object.and_then(|o| Some((o, corners(o, &p.points)?))) else {
            return Vec::new();
        };
        let c = p.tile.center();
        let at = |v: VertexId| {
            let q = object.vertices()[v].position;
            onset(if moved.contains(&v) { q + delta } else { q }, c)
        };
        object
            .edges()
            .values()
            .filter_map(|e| {
                let from = object.half_edges()[e.half_edge];
                let (a, b) = (from.origin, object.half_edges()[from.next].origin);
                (moved.contains(&a) || moved.contains(&b)).then(|| (at(a), at(b)))
            })
            .take(MAX_PREVIEW_LINES)
            .collect()
    }

    /// Reshapes the solid `id` by moving the corners of `p`, folding the faces
    /// that stop being flat. The solid is replaced by a new one with the same
    /// name, tags, attributes, paint and group. One undo step.
    fn move_solid(&mut self, p: &PartRef, id: ObjectId, delta: Vec3) -> Result<(), EditError> {
        let object = self.reshapable(p.tile, id)?;
        let doc = self
            .project
            .tiles
            .get(&p.tile)
            .ok_or(EditError::OutOfScope)?;
        let moved = corners(object, &p.points)
            .ok_or_else(|| EditError::Kernel(wangungis_i18n::t("error.object_missing").into()))?;
        if delta.length() < MIN_LEN {
            return Ok(());
        }
        let to: Vec<Point3> = moved
            .iter()
            .map(|v| object.vertices()[*v].position + delta)
            .collect();
        check_reach_3d(p.tile, &to)?;
        let mesh = deform(object, &moved, delta).map_err(|e| {
            EditError::Unsupported(match e {
                DeformError::Collapsed => "error.move_collapsed",
                DeformError::Crossing => "error.move_crossing",
                DeformError::Failed => "error.move_failed",
            })
        })?;
        let from = mesh.from.clone();
        let scene = move_scene(doc, id, object, &moved, delta, mesh, true);
        self.replace_solid(p.tile, id, scene, |doc, made, faces| {
            repaint(doc, id, made, faces, &from)
        })
        .map_err(|e| match e {
            EditError::Kernel(_) => EditError::Unsupported("error.move_failed"),
            other => other,
        })?;
        Ok(())
    }

    /// Refuses a click on part of a solid in an open component, which would
    /// otherwise lift the whole solid unasked.
    pub(crate) fn check_part_at(&self, hit: &Hit) -> Result<(), EditError> {
        let source = hit.snap.source.filter(|s| s.instance.is_none());
        match source.map(|s| self.reshapable(hit.tile, s.object)) {
            Some(Err(e @ EditError::Unsupported("error.move_in_component"))) => Err(e),
            _ => Ok(()),
        }
    }

    /// `d` without what leads off the plane of the drawing `p` is part of. A
    /// solid's part goes anywhere.
    pub(crate) fn along_part(&self, p: &PartRef, d: Vec3) -> Vec3 {
        match self.part_normal(p) {
            Some(n) if matches!(p.owner, PartOwner::Sketch(_)) => d - n * d.dot(n),
            _ => d,
        }
    }

    /// The normal of the plane `p` moves in when nothing holds it: its
    /// drawing's, or level for a part of a solid.
    pub(crate) fn part_normal(&self, p: &PartRef) -> Option<Vec3> {
        match p.owner {
            PartOwner::Solid(_) => Some(Vec3::new(0.0, 0.0, 1.0)),
            PartOwner::Sketch(_) => Some(self.part_vertices(p)?.0.plane().normal()),
        }
    }

    /// Whether `hit` names a corner of the solid `id`, or an edge or face with
    /// one, that moves with `p`.
    fn on_solid_part(&self, p: &PartRef, id: ObjectId, hit: &Hit) -> bool {
        let object = self.project.tiles.get(&p.tile).and_then(|d| d.object(id));
        let Some(object) = object.filter(|_| hit.tile == p.tile) else {
            return false;
        };
        let second = match hit.snap.crossed_edge {
            Some(CrossedEdge::Object(source)) => Some(source),
            _ => None,
        };
        hit.snap
            .source
            .into_iter()
            .chain(second)
            .filter(|s| s.object == id && s.instance.is_none())
            .filter_map(|s| element_points(object, s.element))
            .flatten()
            .any(|at| p.points.iter().any(|q| (*q - at).length() <= IN_PLANE))
    }

    /// Whether `hit` is on what moving `p` would carry along, which it must not
    /// snap to: its moved corners, its moving lines, and what they bound. The
    /// still ends of those lines, and whatever only lies on them (the origin, a
    /// guide, a cloud point, another drawing), are not.
    pub(crate) fn on_part(&self, p: &PartRef, hit: &Hit) -> bool {
        let id = match p.owner {
            PartOwner::Solid(id) => return self.on_solid_part(p, id, hit),
            PartOwner::Sketch(id) => id,
        };
        if hit.tile != p.tile || hit.cloud.is_some() || hit.snap.source.is_some() {
            return false;
        }
        let Some((sk, moved)) = self.part_vertices(p) else {
            return false;
        };
        let moving = |e: kernel::SketchEdgeId| {
            sk.edges()
                .get(e)
                .is_some_and(|e| moved.contains(&e.from) || moved.contains(&e.to))
        };
        let snap = &hit.snap;
        if let Some((s, edge)) = snap.sketch_source {
            let crosses = matches!(
                snap.crossed_edge,
                Some(CrossedEdge::Sketch(t, e)) if t == id && moving(e)
            );
            return crosses || (s == id && moving(edge));
        }
        if let Some((s, region)) = snap.sketch_region_source {
            return s == id
                && sk.regions().get(region).is_some_and(|r| {
                    let mut ids = r.outer.iter().chain(r.holes.iter().flatten());
                    ids.any(|v| moved.contains(v))
                });
        }
        if let Some((s, curve)) = snap.sketch_curve_source {
            return s == id
                && sk
                    .edges()
                    .keys()
                    .any(|e| sk.edge_curve(e) == Some(curve) && moving(e));
        }
        // A corner comes with no provenance. Under a lock its own place is
        // where the position was projected from.
        let own = snap.projected_from.unwrap_or(snap.position);
        let at = offset(own, p.tile.center());
        snap.kind == SnapKind::Endpoint
            && moved
                .iter()
                .any(|v| (sk.vertices()[*v].position - at).length() <= IN_PLANE)
    }

    /// Moves a part by `delta`; what is attached follows. A part of a drawing
    /// is kept on the drawing's plane. One undo step.
    pub fn move_part(&mut self, p: &PartRef, delta: Vec3) -> Result<(), EditError> {
        let id = match p.owner {
            PartOwner::Solid(id) => return self.move_solid(p, id, delta),
            PartOwner::Sketch(id) => id,
        };
        self.check_sketch(p.tile, id)?;
        let gone = || EditError::Kernel(wangungis_i18n::t("error.sketch_missing").into());
        let (sk, moved) = self.part_vertices(p).ok_or_else(gone)?;
        let plane = sk.plane();
        let d = flat(plane, delta);
        if delta.length() < MIN_LEN {
            return Ok(());
        }
        if d.length() < MIN_LEN {
            return Err(EditError::Unsupported("error.part_off_plane"));
        }
        // The drawing's own lines that touch the points, before and after.
        let mut old = Vec::new();
        let mut new = Vec::new();
        let mut islands = BTreeSet::new();
        let mut whole = true;
        for (edge, e) in sk.edges() {
            let ends = [e.from, e.to];
            if !ends.iter().any(|v| moved.contains(v)) {
                continue;
            }
            whole &= ends.iter().all(|v| moved.contains(v));
            islands.extend(sk.island_of_edge(edge));
            let [a, b] = ends.map(|v| sk.vertices()[v].position);
            let [to_a, to_b] = ends.map(|v| {
                let q = sk.vertices()[v].position;
                if moved.contains(&v) { q + d } else { q }
            });
            if (to_a - to_b).length() <= tol::POINT_MERGE {
                return Err(EditError::Unsupported("error.part_shape"));
            }
            old.push((a, b));
            new.push((to_a, to_b));
        }
        check_reach(p.tile, new.iter().flat_map(|(a, b)| [*a, *b]))?;
        if whole {
            // Nothing is left behind: the islands move as they are, curves too.
            let shift = Transform::translation(d);
            let islands: Vec<_> = islands.into_iter().collect();
            self.project
                .tile_mut(p.tile)?
                .transform_sketch_islands(id, &islands, &shift)
                .map_err(shape_err)?;
        } else if let (PartKind::Point, 1, Some(&v)) = (&p.kind, moved.len(), moved.first()) {
            let to = sk.vertices()[v].position + d;
            self.project
                .tile_mut(p.tile)?
                .move_sketch_vertex(id, v, to)
                .map_err(shape_err)?;
        } else {
            return self.redraw(p.tile, id, plane, &old, &new);
        }
        self.record(p.tile);
        Ok(())
    }

    /// One draft that takes the lines `old` away and draws `new`.
    fn redraw(
        &mut self,
        key: TileKey,
        id: SketchId,
        plane: kernel::Plane,
        old: &[(Point3, Point3)],
        new: &[(Point3, Point3)],
    ) -> Result<(), EditError> {
        // The draft also holds the edges of solids on the plane. Those are not
        // the drawing's to remove. A drawing redrawn alone holds none.
        let alone = self.mixed(key, plane)
            || self
                .project
                .tiles
                .get(&key)
                .and_then(|d| d.sketch(id))
                .is_some_and(|sk| sk.detached());
        let doc = self.project.tiles.get(&key).filter(|_| !alone);
        let solid: Vec<(Point3, Point3)> = doc.map_or_else(Vec::new, |doc| {
            drawable(doc, plane)
                .into_iter()
                .filter_map(|o| doc.object(o))
                .flat_map(|obj| obj.edges().keys().filter_map(|e| obj.edge_endpoints(e)))
                .collect()
        });
        // ponytail: a curve among the redrawn lines comes back as plain lines;
        // only a whole island keeps its curves. Redraw per chain if it matters.
        let edit = |sk: &mut kernel::Sketch| {
            let lies = |of: &[(Point3, Point3)], a, b| {
                of.iter()
                    .any(|(c, d)| on_segment(a, *c, *d) && on_segment(b, *c, *d))
            };
            // Drafting may have split them where other drawing meets them.
            let pieces: Vec<_> = sk
                .edges()
                .iter()
                .filter(|(_, e)| {
                    let (a, b) = (sk.vertices()[e.from].position, sk.vertices()[e.to].position);
                    lies(old, a, b) && !lies(&solid, a, b)
                })
                .map(|(id, _)| id)
                .collect();
            for piece in pieces {
                sk.remove_edge(piece)?;
            }
            for (a, b) in new {
                sk.add_segment(*a, *b)?;
            }
            Ok(())
        };
        if alone {
            let doc = self.project.tile_mut(key)?;
            if Scene::edit_sketch(doc, id, edit).map_err(shape_err)? {
                self.record(key);
            }
        } else {
            self.run_draft(key, plane, "move", &[], |sk| edit(sk).map(|()| false))?;
        }
        Ok(())
    }
}
