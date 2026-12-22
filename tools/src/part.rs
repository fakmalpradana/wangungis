//! Parts of a 2D drawing: a corner, a line or a region that Move takes along,
//! with what is attached following. Solids have no parts yet.

use std::collections::BTreeSet;

use inference::{CrossedEdge, SnapKind};
use kernel::{Point3, SketchId, SketchVertexId, Transform, Vec3, tol};
use wangungis_scene::project::TileKey;

use crate::tool::MIN_LEN;
use crate::{
    EditError, Hit, IN_PLANE, MAX_PREVIEW_LINES, Scene, check_reach, drawable, offset, on_segment,
    onset, shape_err,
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

impl Scene {
    /// The corner, line or region of a drawing under `hit`, as the snap itself
    /// names it. `None` over a solid, a drawing out of reach, or nothing.
    pub fn part_at(&self, hit: &Hit) -> Option<PartRef> {
        if hit.snap.source.is_some() || self.check_tile(hit.tile).is_err() {
            return None;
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

    /// The normal of the plane `p` moves in.
    pub(crate) fn part_normal(&self, p: &PartRef) -> Option<Vec3> {
        Some(self.part_vertices(p)?.0.plane().normal())
    }

    /// Whether `hit` is on what moving `p` would carry along, which it must not
    /// snap to: its moved corners, its moving lines, and what they bound. The
    /// still ends of those lines, and whatever only lies on them (the origin, a
    /// guide, a cloud point, another drawing), are not.
    pub(crate) fn on_part(&self, p: &PartRef, hit: &Hit) -> bool {
        let PartOwner::Sketch(id) = p.owner else {
            return false;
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

    /// Moves a corner, line or region of a drawing by `delta`, kept on the
    /// drawing's plane; what is attached follows. One undo step.
    pub fn move_part(&mut self, p: &PartRef, delta: Vec3) -> Result<(), EditError> {
        // ponytail: solids get parts with `deform`, a later task.
        let PartOwner::Sketch(id) = p.owner else {
            return Err(EditError::OutOfScope);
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
            return self.redraw(p.tile, plane, &old, &new);
        }
        self.record(p.tile);
        Ok(())
    }

    /// One draft that takes the lines `old` away and draws `new`.
    fn redraw(
        &mut self,
        key: TileKey,
        plane: kernel::Plane,
        old: &[(Point3, Point3)],
        new: &[(Point3, Point3)],
    ) -> Result<(), EditError> {
        // The draft also holds the edges of solids on the plane. Those are not
        // the drawing's to remove.
        let doc = self.project.tiles.get(&key);
        let solid: Vec<(Point3, Point3)> = doc.map_or_else(Vec::new, |doc| {
            drawable(doc, plane)
                .into_iter()
                .filter_map(|o| doc.object(o))
                .flat_map(|obj| obj.edges().keys().filter_map(|e| obj.edge_endpoints(e)))
                .collect()
        });
        // ponytail: a curve among the redrawn lines comes back as plain lines;
        // only a whole island keeps its curves. Redraw per chain if it matters.
        self.run_draft(key, plane, "move", |sk| {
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
            Ok(false)
        })?;
        Ok(())
    }
}
