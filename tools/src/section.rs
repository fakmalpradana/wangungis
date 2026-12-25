//! What the section plane does to picking and snapping: the one visible half
//! space, the ray's visible span, and the index of what a cut leaves.

use std::collections::BTreeSet;

use inference::{ElementRef, InferenceScene, SketchRegionFace, SnapSource};
use kernel::{Document, InstanceId, Object, ObjectId, Plane, Point3, Transform, Vec3};

use crate::{Cell, HalfSpace, def_placements_shown, guide_extent, node_visible};
use kernel::NodeId;

/// How far into the removed side a point still counts as on the plane (m): the
/// step a stored section point is rounded to, so a plane laid on a face keeps it.
pub(crate) const CUT_ON_M: f64 = 1e-6;

/// How far `p` is into the visible side.
fn depth_in((o, n): HalfSpace, p: Point3) -> f64 {
    (p - o).dot(n)
}

pub(crate) fn visible(h: HalfSpace, p: Point3) -> bool {
    depth_in(h, p) >= -CUT_ON_M
}

/// The part of the unit ray that is visible, as distances along it.
pub(crate) fn span(h: HalfSpace, origin: Point3, dir: Vec3) -> Option<(f64, f64)> {
    let at = depth_in(h, origin) + CUT_ON_M;
    let k = dir.dot(h.1);
    if k.abs() < 1e-12 {
        return (at >= 0.0).then_some((0.0, f64::INFINITY));
    }
    let t = -at / k;
    if k > 0.0 {
        Some((t.max(0.0), f64::INFINITY))
    } else {
        (t >= 0.0).then_some((0.0, t))
    }
}

/// The visible part of the segment `a`-`b`.
pub(crate) fn clip(h: HalfSpace, a: Point3, b: Point3) -> Option<(Point3, Point3)> {
    let (da, db) = (depth_in(h, a), depth_in(h, b));
    let cross = || a + (b - a) * (da / (da - db)).clamp(0.0, 1.0);
    match (da >= -CUT_ON_M, db >= -CUT_ON_M) {
        (true, true) => Some((a, b)),
        (true, false) => Some((a, cross())),
        (false, true) => Some((cross(), b)),
        (false, false) => None,
    }
}

/// The visible part of a ring (Sutherland-Hodgman against the one plane).
fn clip_ring(h: HalfSpace, ring: &[Point3]) -> Vec<Point3> {
    let mut out = Vec::new();
    for (k, &a) in ring.iter().enumerate() {
        let b = ring[(k + 1) % ring.len()];
        if visible(h, a) {
            out.push(a);
        }
        if visible(h, a) != visible(h, b)
            && let Some((p, q)) = clip(h, a, b)
        {
            out.push(if visible(h, a) { q } else { p });
        }
    }
    out
}

/// Where the plane runs across a face: the crossings of its rings, in order
/// along the common line, taken in pairs. What only touches the plane from the
/// removed side is not cut, so a corner on the plane counts as removed here.
fn face_cut(h: HalfSpace, rings: &[Vec<Point3>]) -> Vec<(Point3, Point3)> {
    let mut at = Vec::new();
    for ring in rings {
        for (k, &a) in ring.iter().enumerate() {
            let b = ring[(k + 1) % ring.len()];
            let (ka, kb) = (depth_in(h, a) > CUT_ON_M, depth_in(h, b) > CUT_ON_M);
            if ka != kb
                && let Some((p, q)) = clip(h, a, b)
            {
                at.push(if ka { q } else { p });
            }
        }
    }
    let Some(&first) = at.first() else {
        return Vec::new();
    };
    let far = at
        .iter()
        .copied()
        .max_by(|a, b| (*a - first).length().total_cmp(&(*b - first).length()))
        .unwrap_or(first);
    let along = far - first;
    at.sort_by(|a, b| (*a - first).dot(along).total_cmp(&(*b - first).dot(along)));
    at.chunks_exact(2)
        .map(|c| (c[0], c[1]))
        .filter(|(a, b)| (*b - *a).length() > kernel::tol::POINT_MERGE)
        .collect()
}

/// Two axes in the plane.
fn basis(n: Vec3) -> (Vec3, Vec3) {
    let aux = if n.z.abs() < 0.9 {
        Vec3::new(0.0, 0.0, 1.0)
    } else {
        Vec3::new(1.0, 0.0, 0.0)
    };
    let u = aux
        .cross(n)
        .normalized()
        .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
    (u, n.cross(u))
}

/// Even-odd: whether `q`, on the plane, is inside the closed `segments`.
pub(crate) fn within(n: Vec3, segments: &[(Point3, Point3)], q: Point3) -> bool {
    let (u, v) = basis(n);
    let mut inside = false;
    for &(a, b) in segments {
        let (a, b) = (a - q, b - q);
        let (ay, by) = (a.dot(v), b.dot(v));
        if (ay > 0.0) != (by > 0.0) {
            let x = a.dot(u) + (b.dot(u) - a.dot(u)) * (ay / (ay - by));
            inside ^= x > 0.0;
        }
    }
    inside
}

/// The outline chained into closed loops.
fn loops(segments: &[(Point3, Point3)]) -> Vec<Vec<Point3>> {
    let mut left = segments.to_vec();
    let mut out = Vec::new();
    while let Some((a, mut end)) = left.pop() {
        let mut ring = vec![a];
        while (end - a).length() > CUT_ON_M {
            ring.push(end);
            let Some(k) = left
                .iter()
                .position(|s| (s.0 - end).length() <= CUT_ON_M || (s.1 - end).length() <= CUT_ON_M)
            else {
                break;
            };
            let (p, q) = left.swap_remove(k);
            end = if (p - end).length() <= CUT_ON_M { q } else { p };
        }
        if ring.len() >= 3 {
            out.push(ring);
        }
    }
    out
}

/// A cell as a cut leaves it. Tile-local, as the cell's own index.
pub(crate) struct CutCell {
    pub plane: HalfSpace,
    pub scene: InferenceScene,
    /// What the transient segments came from: edges first, then the outline.
    pub edges: Vec<(Point3, Point3, SnapSource)>,
    /// Where the plane runs across faces.
    pub outline: Vec<(Point3, Point3)>,
    /// The cross-section of each closed solid cut: its stand-in source, which
    /// names a vertex so that no face tool takes it, and its outline.
    pub caps: Vec<(SnapSource, Vec<(Point3, Point3)>)>,
    faces: Vec<SketchRegionFace>,
}

impl CutCell {
    /// The solid whose cut fill covers `q`, a point on the plane.
    pub fn cap_at(&self, q: Point3) -> Option<SnapSource> {
        self.caps
            .iter()
            .find(|(_, segments)| within(self.plane.1, segments, q))
            .map(|c| c.0)
    }

    fn region(&mut self, plane: Plane, boundary: Vec<Point3>, holes: Vec<Vec<Point3>>) {
        if boundary.len() >= 3 {
            self.faces.push(SketchRegionFace {
                // The null key: no real region, so its answers are dropped.
                region: Default::default(),
                plane,
                boundary,
                holes,
            });
        }
    }

    /// One solid placement: whole, gone, or what is left of it.
    fn solid(&mut self, obj: &Object, id: ObjectId, instance: Option<InstanceId>, t: &Transform) {
        let h = self.plane;
        let points: Vec<Point3> = obj
            .vertices()
            .values()
            .map(|v| t.apply_point(v.position))
            .collect();
        if points.iter().all(|p| visible(h, *p)) {
            match instance {
                None => self.scene.add_object(id, obj, t),
                Some(inst) => {
                    if !self.scene.has_def_member(id) {
                        self.scene.set_def_member(id, obj);
                    }
                    self.scene.add_placement(inst, id, t);
                }
            }
            return;
        }
        if !points.iter().any(|p| visible(h, *p)) {
            return;
        }
        let source = |element| SnapSource {
            object: id,
            element,
            instance,
        };
        for e in obj.edges().keys() {
            let Some((a, b)) = obj.edge_endpoints(e) else {
                continue;
            };
            if let Some((a, b)) = clip(h, t.apply_point(a), t.apply_point(b)) {
                self.scene.add_transient_segment(a, b);
                self.edges.push((a, b, source(ElementRef::Edge(e))));
            }
        }
        let mut section = Vec::new();
        for (fid, f) in obj.faces() {
            let rings: Vec<Vec<Point3>> = std::iter::once(f.outer_loop)
                .chain(f.inner_loops.iter().copied())
                .map(|l| obj.loop_positions(l).map(|p| t.apply_point(p)).collect())
                .collect();
            let cut = face_cut(h, &rings);
            for &(a, b) in &cut {
                section.push((a, b, source(ElementRef::Face(fid))));
            }
            // Its visible part hides what is behind it.
            let mut left = rings.iter().map(|r| clip_ring(h, r));
            let outer = left.next().unwrap_or_default();
            if let Some(n) = newell(&outer)
                && let Ok(plane) = Plane::from_point_normal(outer[0], n)
            {
                let holes = left.filter(|r| r.len() >= 3).collect();
                self.region(plane, outer, holes);
            }
        }
        for &(a, b, s) in &section {
            self.scene.add_transient_segment(a, b);
            self.edges.push((a, b, s));
            self.outline.push((a, b));
        }
        if obj.watertight() == kernel::WatertightState::Watertight
            && !section.is_empty()
            && let Some(v) = obj.vertices().keys().next()
        {
            let segments: Vec<_> = section.iter().map(|s| (s.0, s.1)).collect();
            // The fill hides what is behind it: loops at an even depth are
            // outlines, the ones just inside them their holes.
            let rings = loops(&segments);
            let depth: Vec<usize> = rings
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    rings
                        .iter()
                        .enumerate()
                        .filter(|(j, o)| *j != i && within(h.1, &closed(o), r[0]))
                        .count()
                })
                .collect();
            if let Ok(plane) = Plane::from_point_normal(h.0, h.1) {
                for (i, r) in rings
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| depth[*i].is_multiple_of(2))
                {
                    let holes = rings
                        .iter()
                        .enumerate()
                        .filter(|(j, o)| depth[*j] == depth[i] + 1 && within(h.1, &closed(r), o[0]))
                        .map(|(_, o)| o.clone())
                        .collect();
                    self.region(plane, r.clone(), holes);
                }
            }
            self.caps.push((source(ElementRef::Vertex(v)), segments));
        }
    }
}

pub(crate) fn closed(ring: &[Point3]) -> Vec<(Point3, Point3)> {
    (0..ring.len())
        .map(|k| (ring[k], ring[(k + 1) % ring.len()]))
        .collect()
}

/// A ring's normal; `None` when it has no area.
pub(crate) fn newell(ring: &[Point3]) -> Option<Vec3> {
    let first = *ring.first()?;
    let mut n = Vec3::new(0.0, 0.0, 0.0);
    for (a, b) in closed(ring) {
        n = n + (a - first).cross(b - first);
    }
    n.normalized().ok()
}

/// [`crate::build_cell`] for a cell the plane reaches into. `h` is tile-local.
pub(crate) fn build_cut_cell(doc: &Document, cell: &Cell, h: HalfSpace) -> CutCell {
    let mut c = CutCell {
        plane: h,
        scene: InferenceScene::new(),
        edges: Vec::new(),
        outline: Vec::new(),
        caps: Vec::new(),
        faces: Vec::new(),
    };
    c.scene.set_axes_enabled(false);
    for &node in &cell.nodes {
        for o in doc.leaf_objects_under(node) {
            if let Some(obj) = doc.object(o)
                && node_visible(doc, NodeId::Object(o))
            {
                c.solid(obj, o, None, &Transform::IDENTITY);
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
                    c.solid(obj, m, Some(inst), &local.then(&pose));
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
            .filter_map(|(e, edge)| {
                let (a, b) = clip(h, pos(edge.from), pos(edge.to))?;
                Some((e, edge.curve, a, b))
            })
            .collect();
        c.scene.add_sketch_edges(id, &edges);
        let mut seen = BTreeSet::new();
        let verts: Vec<_> = sk
            .edges()
            .values()
            .flat_map(|e| [e.from, e.to])
            .filter(|v| seen.insert(*v) && visible(h, pos(*v)))
            .map(|v| (v, pos(v)))
            .collect();
        c.scene.add_sketch_vertices(id, &verts);
        let ring = |r: &[kernel::SketchVertexId]| {
            clip_ring(h, &r.iter().map(|v| pos(*v)).collect::<Vec<_>>())
        };
        let faces: Vec<_> = sk
            .regions()
            .iter()
            .filter(|(_, r)| !r.faceless)
            .map(|(rid, r)| SketchRegionFace {
                region: rid,
                plane: sk.plane(),
                boundary: ring(&r.outer),
                holes: r
                    .holes
                    .iter()
                    .map(|h| ring(h))
                    .filter(|h| h.len() >= 3)
                    .collect(),
            })
            .filter(|f| f.boundary.len() >= 3)
            .collect();
        c.scene.add_sketch_faces(id, &faces);
    }
    for &id in &cell.guides {
        match doc.guide(id) {
            Some(g @ kernel::Guide::Point { position }) if visible(h, *position) => {
                c.scene.add_guide(id, g);
            }
            Some(g @ kernel::Guide::Line { .. }) => {
                if let [a, b] = guide_extent(g)[..]
                    && let Some((a, b)) = clip(h, a, b)
                {
                    c.scene.add_transient_segment(a, b);
                }
            }
            _ => {}
        }
    }
    // All under the null sketch, in one call: a second call would replace them.
    c.scene.add_sketch_faces(Default::default(), &c.faces);
    c
}
