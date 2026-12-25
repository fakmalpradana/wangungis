//! Windows and doors as edits of a [`Scene`].

use std::collections::BTreeSet;

use inference::{ApertureMode, ElementRef, PickRay};
use kernel::{Document, FaceId, Object, ObjectId, Point3, Rgba8, Vec3};
use wangungis_lod::Surface;
use wangungis_scene::project::TileKey;

use super::{Recess, RecessError, Wall, corners, cut, fill, find, lowest, opening, wall};
use crate::building::{self, PartOp, Source};
use crate::deform::{Mesh, mesh_from};
use crate::lods;
use crate::part::{move_scene, repaint};
use crate::tool::MIN_LEN;
use crate::{
    Aperture, EditError, FaceHit, IN_PLANE, Look, Scene, check_reach_3d, face_label, label_color,
    look, material_like, texture::paint_new,
};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpeningKind {
    Window,
    Door,
}

impl OpeningKind {
    fn surface(self) -> Surface {
        match self {
            OpeningKind::Window => Surface::Window,
            OpeningKind::Door => Surface::Door,
        }
    }
}

/// The size and paint of an opening, in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpeningSpec {
    pub kind: OpeningKind,
    pub width: f64,
    pub height: f64,
    /// Over the lowest point of the wall; exactly 0 cuts down to the floor.
    pub sill: f64,
    pub depth: f64,
    /// `None`: the default color of the kind.
    pub color: Option<Rgba8>,
}

impl OpeningSpec {
    /// The starting size, unpainted.
    pub fn new(kind: OpeningKind) -> Self {
        let (width, height, sill) = match kind {
            OpeningKind::Window => (1.2, 1.2, 0.9),
            OpeningKind::Door => (0.9, 2.1, 0.0),
        };
        Self {
            kind,
            width,
            height,
            sill,
            depth: 0.10,
            color: None,
        }
    }
}

/// An opening, valid until its solid changes. `at` is its middle on the plane of
/// the wall, tile-local.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpeningRef {
    pub tile: TileKey,
    pub object: ObjectId,
    pub back: FaceId,
    pub wall: FaceId,
    pub at: Point3,
    pub spec: OpeningSpec,
}

const CHANGED: EditError = EditError::Unsupported("error.opening_changed");

fn refusal(e: RecessError) -> EditError {
    EditError::Unsupported(match e {
        RecessError::NotAWall => "error.opening_wall",
        RecessError::Outside => "error.opening_outside",
        RecessError::TooSmall => "error.opening_small",
        RecessError::Base => "error.opening_base",
        RecessError::NotAnOpening => "error.opening_changed",
        RecessError::TooClose | RecessError::Failed => "error.opening_close",
    })
}

/// A face that belongs to a curved surface, which [`Mesh`] does not tell.
pub(crate) fn curved(object: &Object, face: FaceId) -> bool {
    let Some(f) = object.faces().get(face) else {
        return false;
    };
    f.surface.is_some()
        || std::iter::once(f.outer_loop)
            .chain(f.inner_loops.iter().copied())
            .flat_map(|l| object.loop_half_edges(l))
            .any(|h| object.edges()[object.half_edges()[h].edge].soft)
}

/// The mesh of `object`, the index of its face `id` there, and that wall's frame.
fn wall_of(object: &Object, id: FaceId) -> Result<(Mesh, usize, Wall), EditError> {
    if object.faces().get(id).is_none() {
        return Err(CHANGED);
    }
    if curved(object, id) {
        return Err(refusal(RecessError::NotAWall));
    }
    let mesh = mesh_from(object).map_err(|_| refusal(RecessError::NotAWall))?;
    let at = mesh.from.iter().position(|&f| f == id).ok_or(CHANGED)?;
    let frame = wall(&mesh, at).map_err(refusal)?;
    Ok((mesh, at, frame))
}

/// Cuts the opening of `spec` into `mesh`, level at `at`. The sill is `sill`,
/// else what puts the middle at `at`.
fn cut_at(
    mesh: &Mesh,
    face: usize,
    frame: &Wall,
    tile: TileKey,
    at: Point3,
    spec: &OpeningSpec,
    sill: Option<f64>,
) -> Result<(Mesh, [Point3; 4]), EditError> {
    let low = lowest(mesh, face);
    let measured = sill.is_none();
    let mut sill = sill.unwrap_or(at.z - 0.5 * spec.height - low);
    // A measured sill carries the rounding of the point it came from.
    if measured && sill.abs() <= IN_PLANE {
        sill = 0.0;
    }
    let um = frame.local(at)[0];
    let notch = sill.abs() <= 0.0;
    let z0 = if notch { low } else { low + sill };
    let r = Recess {
        u0: um - 0.5 * spec.width,
        u1: um + 0.5 * spec.width,
        z0,
        z1: z0 + spec.height,
        depth: spec.depth,
        notch,
    };
    // Before the reach check, which would call NaN out of the project.
    if ![r.u0, r.u1, r.z0, r.z1, r.depth]
        .iter()
        .all(|v| v.is_finite())
    {
        return Err(refusal(RecessError::TooSmall));
    }
    if sill < 0.0 {
        return Err(refusal(RecessError::Outside));
    }
    let corners: Vec<Point3> = [(r.u0, r.z0), (r.u1, r.z0), (r.u1, r.z1), (r.u0, r.z1)]
        .into_iter()
        .flat_map(|(u, z)| {
            let p = frame.point(u, z);
            [p, p + frame.inward * r.depth]
        })
        .collect();
    check_reach_3d(tile, &corners)?;
    let cut = cut(mesh, face, &r).map_err(refusal)?;
    // Every other one is on the wall itself.
    Ok((cut, std::array::from_fn(|k| corners[2 * k])))
}

/// The opening whose back face is `back`: a labelled, rectangular recess.
fn opening_ref(doc: &Document, tile: TileKey, id: ObjectId, back: FaceId) -> Option<OpeningRef> {
    let object = doc.object(id)?;
    let kind = match face_label(doc, id, back)? {
        Surface::Window => OpeningKind::Window,
        Surface::Door => OpeningKind::Door,
        _ => return None,
    };
    let mesh = mesh_from(object).ok()?;
    let at = mesh.from.iter().position(|&f| f == back)?;
    let (face, r) = find(&mesh, at)?;
    let frame = wall(&mesh, face).ok()?;
    let Look { color, texture, .. } = look(doc, id, back);
    Some(OpeningRef {
        tile,
        object: id,
        back,
        wall: mesh.from[face],
        at: frame.point(0.5 * (r.u0 + r.u1), 0.5 * (r.z0 + r.z1)),
        spec: OpeningSpec {
            kind,
            width: r.u1 - r.u0,
            height: r.z1 - r.z0,
            sill: r.z0 - lowest(&mesh, face),
            depth: r.depth,
            // The spec holds no image: a textured back keeps its own on a move.
            color: (texture.is_none() && color != label_color(kind.surface())).then_some(color),
        },
    })
}

/// The paint of the back and of the sides.
type Paints = (Look, Look);

/// What `o` is painted with, to go on a copy: its images start upright there.
fn paint_on(object: &Object, doc: &Document, o: &OpeningRef) -> Result<Paints, EditError> {
    let mesh = mesh_from(object).map_err(|_| CHANGED)?;
    let back = mesh.from.iter().position(|&f| f == o.back).ok_or(CHANGED)?;
    let top = opening(&mesh, back).ok_or(CHANGED)?.faces[2];
    let upright = |face| Look {
        frame: None,
        ..look(doc, o.object, face)
    };
    Ok((upright(o.back), upright(mesh.from[top])))
}

/// The middle of the sideways span of a wall.
fn middle(mesh: &Mesh, face: usize, frame: &Wall) -> f64 {
    let (low, high) = corners(mesh, face)
        .map(|p| frame.local(p)[0])
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), u| {
            (a.min(u), b.max(u))
        });
    0.5 * (low + high)
}

/// A wall face as parts are placed on it: from `low` to `high` along `u`, from
/// `origin`, which is level with zero.
pub(crate) struct WallSpan {
    pub origin: Point3,
    pub u: Vec3,
    pub outward: Vec3,
    pub low: f64,
    pub high: f64,
}

/// The middle of four corners.
fn middle_of(c: &[Point3; 4]) -> Point3 {
    let sum = c
        .iter()
        .fold(Vec3::new(0.0, 0.0, 0.0), |s, p| s + (*p - Point3::ORIGIN));
    Point3::ORIGIN + sum * 0.25
}

/// The openings in the wall `face`, by their back faces.
fn recesses<'a>(
    doc: &'a Document,
    object: ObjectId,
    mesh: &'a Mesh,
    face: usize,
) -> impl Iterator<Item = (FaceId, Recess)> + 'a {
    mesh.from.iter().enumerate().filter_map(move |(back, &id)| {
        matches!(
            face_label(doc, object, id),
            Some(Surface::Window | Surface::Door)
        )
        .then(|| find(mesh, back).filter(|f| f.0 == face))
        .flatten()
        .map(|f| (id, f.1))
    })
}

/// Where the middle of an opening `width` wide lines up with `r`: middle on
/// middle, left side on left side, right on right.
fn beside(r: &Recess, width: f64) -> [f64; 3] {
    [0.5 * (r.u0 + r.u1), r.u0 + 0.5 * width, r.u1 - 0.5 * width]
}

/// A frame or leaf for the openings being made: its source, the pose it has in
/// the opening it is copied from, and its tags.
type NewPart = (Source, Option<kernel::Transform>, Vec<Vec<String>>);

/// What to paint the recesses just cut: they are the last faces of the mesh.
struct Fresh {
    /// Index of each back face, and how many sides follow it: 3 for a notch.
    backs: Vec<(usize, usize)>,
    kind: Surface,
    back: Look,
    side: Look,
}

impl Scene {
    /// Cuts an opening into `wall`: level at `at`, its height from `spec.sill`.
    /// One undo step.
    pub fn add_opening(
        &mut self,
        tile: TileKey,
        object: ObjectId,
        wall: FaceId,
        at: Point3,
        spec: OpeningSpec,
    ) -> Result<OpeningRef, EditError> {
        self.insert(
            (tile, object, wall),
            &[at],
            spec,
            Some(spec.sill),
            Vec::new(),
            None,
        )?
        .pop()
        .ok_or(CHANGED)
    }

    /// Several of the same opening in one wall, as ONE undo step; one refused is
    /// all refused. Each sill comes from the height of its point, as in
    /// [`Scene::move_opening`].
    #[cfg(test)]
    pub(crate) fn add_openings(
        &mut self,
        tile: TileKey,
        object: ObjectId,
        wall: FaceId,
        at: &[Point3],
        spec: OpeningSpec,
    ) -> Result<Vec<OpeningRef>, EditError> {
        self.insert((tile, object, wall), at, spec, None, Vec::new(), None)
    }

    /// Copies of `from` in its wall, their middles at `at` and their sills from
    /// there, or `sill`; each gets the like of the frame or leaf in `from`. ONE
    /// undo step, as [`Scene::add_openings`].
    pub(crate) fn copy_openings(
        &mut self,
        from: &OpeningRef,
        at: &[Point3],
        sill: Option<f64>,
    ) -> Result<Vec<OpeningRef>, EditError> {
        let (object, doc, now) = self.recognised(from)?;
        let inward = self.wall_inward(&now).ok_or(CHANGED)?;
        let paint = paint_on(object, doc, &now)?;
        let parts = building::copies_of(doc, &now, inward)
            .into_iter()
            .map(|(def, pose, tags)| (Source::Same(def), Some(pose), tags))
            .collect();
        let spec = OpeningSpec {
            sill: sill.unwrap_or(from.spec.sill),
            ..from.spec
        };
        let target = (now.tile, now.object, now.wall);
        self.insert(target, at, spec, sill, parts, Some(paint))
    }

    /// Moves `o` within its wall, its middle to `at`. One undo step.
    pub fn move_opening(&mut self, o: &OpeningRef, at: Point3) -> Result<OpeningRef, EditError> {
        self.place_opening(o, at, None)
    }

    /// [`Scene::move_opening`] with the sill given, when it was snapped to.
    pub(crate) fn place_opening(
        &mut self,
        o: &OpeningRef,
        at: Point3,
        sill: Option<f64>,
    ) -> Result<OpeningRef, EditError> {
        let (object, doc, now) = self.recognised(o)?;
        // Only the part along the wall moves anything. NaN is never close; it is
        // refused below.
        let off = object.faces()[now.wall].plane.normal();
        let by = at - now.at;
        if (by - off * by.dot(off)).length() < MIN_LEN {
            return Ok(now);
        }
        let mesh = mesh_from(object).map_err(|_| CHANGED)?;
        let back = mesh
            .from
            .iter()
            .position(|&f| f == now.back)
            .ok_or(CHANGED)?;
        let top = opening(&mesh, back).ok_or(CHANGED)?.faces[2];
        let side = Look {
            frame: None,
            ..look(doc, o.object, mesh.from[top])
        };
        let filled = fill(&mesh, back).map_err(refusal)?;
        let face = filled
            .from
            .iter()
            .position(|&f| f == now.wall)
            .ok_or(CHANGED)?;
        let frame = wall(&filled, face).map_err(refusal)?;
        let (moved, outline) = cut_at(&filled, face, &frame, o.tile, at, &now.spec, sill)?;
        // The frame or leaf goes as far as the opening does.
        let by = middle_of(&outline) - now.at;
        let ops = building::parts_in(doc, &now, frame.inward)
            .into_iter()
            .map(|i| PartOp::Shift(i, by))
            .collect();
        let first = filled.faces.len();
        let fresh = Fresh {
            backs: vec![(first, moved.faces.len() - first - 1)],
            kind: now.spec.kind.surface(),
            back: look(doc, o.object, now.back),
            side,
        };
        self.reshape(o.tile, o.object, moved, Some(fresh), ops)?
            .pop()
            .ok_or(CHANGED)
    }

    /// Fills the recess of `o` in. One undo step.
    pub fn remove_opening(&mut self, o: &OpeningRef) -> Result<(), EditError> {
        let (object, doc, now) = self.recognised(o)?;
        let inward = self.wall_inward(&now).ok_or(CHANGED)?;
        let ops = building::parts_in(doc, &now, inward)
            .into_iter()
            .map(PartOp::Delete)
            .collect();
        let mesh = mesh_from(object).map_err(|_| CHANGED)?;
        let back = mesh
            .from
            .iter()
            .position(|&f| f == now.back)
            .ok_or(CHANGED)?;
        let filled = fill(&mesh, back).map_err(refusal)?;
        self.reshape(o.tile, o.object, filled, None, ops)?;
        Ok(())
    }

    /// The opening whose back face `hit` is on. `None` inside a component that
    /// is not open, where the ref would not know its placement.
    pub fn opening_at(&self, hit: &FaceHit) -> Option<OpeningRef> {
        let ElementRef::Face(face) = hit.source.element else {
            return None;
        };
        if hit.source.instance.is_some() {
            return None;
        }
        let doc = self.project.tiles.get(&hit.tile)?;
        opening_ref(doc, hit.tile, hit.source.object, face)
    }

    /// `o` as it is now; `None` once an edit, an undo or a redo has made the
    /// ref stale, or where openings cannot be edited.
    pub fn opening_now(&self, o: &OpeningRef) -> Option<OpeningRef> {
        self.recognised(o).ok().map(|r| r.2)
    }

    /// The frame of the wall `o` is in, tile-local.
    fn frame_of(&self, o: &OpeningRef) -> Option<Wall> {
        let (object, ..) = self.recognised(o).ok()?;
        wall_of(object, o.wall).ok().map(|w| w.2)
    }

    /// The edges of the recess of `o`, project-local.
    pub(crate) fn opening_lines(&self, o: &OpeningRef) -> Vec<(Point3, Point3)> {
        let Some(frame) = self.frame_of(o) else {
            return Vec::new();
        };
        let c = o.tile.center();
        let um = frame.local(o.at)[0];
        let (w, h) = (0.5 * o.spec.width, 0.5 * o.spec.height);
        let front = [(-w, -h), (w, -h), (w, h), (-w, h)].map(|(du, dz)| {
            let p = frame.point(um + du, o.at.z + dz);
            Point3::new(p.x + c[0], p.y + c[1], p.z + c[2])
        });
        let back = front.map(|p| p + frame.inward * o.spec.depth);
        (0..4)
            .flat_map(|k| {
                let n = (k + 1) % 4;
                [
                    (front[k], front[n]),
                    (back[k], back[n]),
                    (front[k], back[k]),
                ]
            })
            .collect()
    }

    /// The wall face `face` of `object`, if it is flat and vertical.
    pub(crate) fn wall_span(&self, object: &Object, face: FaceId) -> Option<WallSpan> {
        let (mesh, at, frame) = wall_of(object, face).ok()?;
        let (low, high) = corners(&mesh, at)
            .map(|p| frame.local(p)[0])
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), u| {
                (a.min(u), b.max(u))
            });
        Some(WallSpan {
            origin: frame.origin,
            u: frame.u,
            outward: frame.inward * -1.0,
            low,
            high,
        })
    }

    /// The level unit vector square to the wall of `o`, into the solid.
    pub(crate) fn wall_inward(&self, o: &OpeningRef) -> Option<Vec3> {
        self.frame_of(o).map(|w| w.inward)
    }

    /// The part of `d` along the wall of `o`.
    pub(crate) fn along_wall(&self, o: &OpeningRef, d: Vec3) -> Option<Vec3> {
        let n = self.wall_inward(o)?;
        Some(d - n * d.dot(n))
    }

    /// Whether `p` (project-local) is on the recess of `o`.
    pub(crate) fn on_opening(&self, o: &OpeningRef, p: Point3) -> bool {
        let Some(frame) = self.frame_of(o) else {
            return false;
        };
        let c = o.tile.center();
        let p = Point3::new(p.x - c[0], p.y - c[1], p.z - c[2]);
        let u = frame.local(p)[0] - frame.local(o.at)[0];
        let deep = (p - o.at).dot(frame.inward);
        u.abs() <= 0.5 * o.spec.width + IN_PLANE
            && (p.z - o.at.z).abs() <= 0.5 * o.spec.height + IN_PLANE
            && deep >= -IN_PLANE
            && deep <= o.spec.depth + IN_PLANE
    }

    /// Where `o`, dragged to `to`, lines up with its wall: sideways with the
    /// middle of the wall, or its middle or a side with that of an opening;
    /// upright with a sill, its own among them unless locked upright; each when the eye of `ray`
    /// sees it within `aperture`, or in parallel when it looks that near along `ray`. Returns the middle and
    /// the sill snapped to. `moving` leaves `o` itself out. Tile-local.
    pub(crate) fn drag_snaps(
        &self,
        o: &OpeningRef,
        to: Point3,
        moving: bool,
        (sideways, upright): (bool, bool),
        ray: &PickRay,
        aperture: Aperture,
    ) -> (Point3, Option<f64>) {
        let none = (to, None);
        let Ok((object, doc, _)) = self.recognised(o) else {
            return none;
        };
        let Ok((mesh, face, frame)) = wall_of(object, o.wall) else {
            return none;
        };
        let low = lowest(&mesh, face);
        let mut us = vec![middle(&mesh, face, &frame)];
        let mut sills = Vec::new();
        for (id, r) in recesses(doc, o.object, &mesh, face) {
            let own = id == o.back;
            // A door dragged along by hand stays on the floor.
            if !own || sideways {
                sills.push(r.z0 - low);
            }
            if !(own && moving) {
                us.extend(beside(&r, o.spec.width));
            }
        }
        // The line of sight through `to`.
        let sight = match aperture.mode {
            ApertureMode::Cone => to - ray.origin,
            ApertureMode::Cylinder => ray.direction,
        };
        let Ok(sight) = sight.normalized() else {
            return none;
        };
        let from = match aperture.mode {
            ApertureMode::Cone => ray.origin,
            ApertureMode::Cylinder => to,
        };
        // `from` is `to` itself in parallel: only the way off the line counts.
        let off = |p: Point3| {
            let v = p - from;
            let across = v.cross(sight).length();
            match aperture.mode {
                ApertureMode::Cone => across.atan2(v.dot(sight)),
                ApertureMode::Cylinder => across,
            }
        };
        let um = frame.local(to)[0];
        let u = us
            .into_iter()
            .filter(|_| sideways)
            .map(|u| (off(frame.point(u, to.z)), u))
            .filter(|m| m.0 <= aperture.size)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(um, |m| m.1);
        let over = 0.5 * o.spec.height;
        let sill = sills
            .into_iter()
            .filter(|_| upright)
            .map(|s| (off(frame.point(um, low + s + over)), s))
            .filter(|m| m.0 <= aperture.size)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|m| m.1);
        (frame.point(u, sill.map_or(to.z, |s| low + s + over)), sill)
    }

    /// Replaces the one copy of `from` just made (the last undo step) by `count`
    /// copies, each `step` further, as that same step. On refusal the first copy
    /// stays. Returns the first.
    pub(crate) fn respace_opening(
        &mut self,
        from: &OpeningRef,
        step: Vec3,
        count: u32,
    ) -> Result<OpeningRef, EditError> {
        let at: Vec<Point3> = (1..=count).map(|k| from.at + step * f64::from(k)).collect();
        self.undo()?;
        let made = self
            .copy_openings(from, &at, None)
            .and_then(|made| made.first().copied().ok_or(CHANGED));
        if made.is_err() {
            self.redo()?;
        }
        made
    }

    /// The solid `id`, if openings may be edited in it now.
    pub(crate) fn openable(&self, tile: TileKey, id: ObjectId) -> Result<&Object, EditError> {
        self.check_tile(tile)?;
        let doc = self.project.tiles.get(&tile).ok_or(EditError::OutOfScope)?;
        if doc.object(id).is_none() {
            return Err(CHANGED);
        }
        self.reshapable_in(tile, id, true).map_err(|e| match e {
            EditError::Unsupported("error.move_in_component") => {
                EditError::Unsupported("error.opening_in_component")
            }
            EditError::Unsupported(_) => refusal(RecessError::NotAWall),
            other => other,
        })
    }

    /// `o` as it is now, with its solid.
    fn recognised(&self, o: &OpeningRef) -> Result<(&Object, &Document, OpeningRef), EditError> {
        let object = self.openable(o.tile, o.object)?;
        let doc = self.project.tiles.get(&o.tile).ok_or(CHANGED)?;
        let now = opening_ref(doc, o.tile, o.object, o.back)
            .filter(|now| now.wall == o.wall)
            .ok_or(CHANGED)?;
        Ok((object, doc, now))
    }

    fn insert(
        &mut self,
        (tile, id, wall): (TileKey, ObjectId, FaceId),
        at: &[Point3],
        spec: OpeningSpec,
        sill: Option<f64>,
        parts: Vec<NewPart>,
        paint: Option<Paints>,
    ) -> Result<Vec<OpeningRef>, EditError> {
        let (mesh, mut fresh, outlines) = self.planned(tile, id, wall, at, spec, sill)?;
        if let Some((back, side)) = paint {
            (fresh.back, fresh.side) = (back, side);
        }
        if fresh.backs.is_empty() {
            return Ok(Vec::new());
        }
        let mut ops = Vec::new();
        if !parts.is_empty() {
            let object = self.openable(tile, id)?;
            let inward = wall_of(object, wall)?.2.inward;
            for outline in &outlines {
                let o = OpeningRef {
                    tile,
                    object: id,
                    back: wall,
                    wall,
                    at: middle_of(outline),
                    spec,
                };
                for (source, pose, tags) in &parts {
                    let tags = tags.clone();
                    ops.push(match (source, pose) {
                        (Source::Same(def), Some(pose)) => {
                            building::move_in(*def, *pose, &o, inward, tags)
                        }
                        (Source::Same(def), None) => {
                            building::put_in(Source::Same(*def), &o, inward, tags)?
                        }
                        (Source::New(part), _) => {
                            building::put_in(building::refit(*part, &o)?, &o, inward, tags)?
                        }
                    });
                }
            }
        }
        self.reshape(tile, id, mesh, Some(fresh), ops)
    }

    /// The solid with the openings cut, not yet put in the project, and the
    /// corners of each on the wall: every check of [`Scene::insert`].
    fn planned(
        &self,
        tile: TileKey,
        id: ObjectId,
        wall: FaceId,
        at: &[Point3],
        spec: OpeningSpec,
        sill: Option<f64>,
    ) -> Result<(Mesh, Fresh, Vec<[Point3; 4]>), EditError> {
        let object = self.openable(tile, id)?;
        self.check_highest_lod(tile, id)?;
        let doc = self.project.tiles.get(&tile).ok_or(CHANGED)?;
        // The back or a side of another opening is no wall.
        if face_label(doc, id, wall).is_some() {
            return Err(refusal(RecessError::NotAWall));
        }
        let (mut mesh, face, frame) = wall_of(object, wall)?;
        let kind = spec.kind.surface();
        let mut fresh = Fresh {
            backs: Vec::new(),
            kind,
            back: Look {
                color: spec.color.unwrap_or_else(|| label_color(kind)),
                texture: None,
                frame: None,
            },
            side: Look {
                frame: None,
                ..look(doc, id, wall)
            },
        };
        let mut outlines = Vec::new();
        for &p in at {
            let before = mesh.faces.len();
            let outline;
            (mesh, outline) = cut_at(&mesh, face, &frame, tile, p, &spec, sill)?;
            fresh.backs.push((before, mesh.faces.len() - before - 1));
            outlines.push(outline);
        }
        Ok((mesh, fresh, outlines))
    }

    /// The corners on the wall of the opening [`Scene::add_opening`] would make
    /// with the same arguments, or why it would not. Tile-local.
    pub(crate) fn opening_outline(
        &self,
        tile: TileKey,
        object: ObjectId,
        wall: FaceId,
        at: Point3,
        spec: OpeningSpec,
    ) -> Result<[Point3; 4], EditError> {
        let (_, _, outlines) = self.planned(tile, object, wall, &[at], spec, Some(spec.sill))?;
        outlines.first().copied().ok_or(CHANGED)
    }

    /// Where on `wall` an opening aimed at `at` may be drawn to, sideways only:
    /// level with `point`, then level with the middle of the wall, or its middle
    /// or a side, `width` apart, with that of another opening in it, the nearest that `ray` passes within `aperture`.
    /// Tile-local.
    pub(crate) fn opening_snaps(
        &self,
        (tile, object, wall): (TileKey, ObjectId, FaceId),
        at: Point3,
        point: Option<Point3>,
        width: f64,
        ray: &PickRay,
        aperture: Aperture,
    ) -> [Option<Point3>; 2] {
        let none = [None, None];
        let Some(doc) = self.project.tiles.get(&tile) else {
            return none;
        };
        let Some(Ok((mesh, face, frame))) = doc.object(object).map(|o| wall_of(o, wall)) else {
            return none;
        };
        let level = |u: f64| frame.point(u, at.z);
        let mut marks = vec![middle(&mesh, face, &frame)];
        for (_, r) in recesses(doc, object, &mesh, face) {
            marks.extend(beside(&r, width));
        }
        let near = ray.direction.normalized().ok().and_then(|dir| {
            marks
                .into_iter()
                .filter_map(|u| Some((aperture.off(ray.origin, dir, level(u))?, level(u))))
                .min_by(|a, b| a.0.total_cmp(&b.0))
        });
        [point.map(|p| level(frame.local(p)[0])), near.map(|m| m.1)]
    }

    /// Whether `o` is still what the last of `depth` undo steps made, so that
    /// [`Scene::resize_opening`] takes back nothing else.
    pub(crate) fn just_made(&self, o: &OpeningRef, depth: usize) -> bool {
        self.undo_depth() == depth && self.recognised(o).is_ok()
    }

    /// [`Scene::respace_copy`] for the opening just made: takes it back and adds
    /// `spec` to the wall as it was, as the same one undo step.
    pub(crate) fn resize_opening(
        &mut self,
        old: &OpeningRef,
        (tile, object, wall): (TileKey, ObjectId, FaceId),
        at: Point3,
        spec: OpeningSpec,
    ) -> Result<OpeningRef, EditError> {
        // A frame or leaf in it is built again to the new size.
        let (solid, doc, now) = self.recognised(old)?;
        let inward = self.wall_inward(&now).ok_or(CHANGED)?;
        // Read before the undo takes it away. Another color asked for wins.
        let paint = if spec.color == now.spec.color {
            Some(paint_on(solid, doc, &now)?)
        } else {
            None
        };
        let parts = building::builds_in(doc, &now, inward)
            .into_iter()
            .map(|(part, tags)| (Source::New(part), None, tags))
            .collect();
        self.undo()?;
        let made = self
            .insert(
                (tile, object, wall),
                &[at],
                spec,
                Some(spec.sill),
                parts,
                paint,
            )
            .and_then(|mut made| made.pop().ok_or(CHANGED));
        if made.is_err() {
            self.redo()?;
        }
        made
    }

    /// Puts `mesh` in the place of the solid `old`, one undo step, and paints
    /// and reads back what is `fresh` in it.
    fn reshape(
        &mut self,
        tile: TileKey,
        old: ObjectId,
        mesh: Mesh,
        fresh: Option<Fresh>,
        parts: Vec<PartOp>,
    ) -> Result<Vec<OpeningRef>, EditError> {
        let doc = self.project.tiles.get(&tile).ok_or(CHANGED)?;
        let object = doc.object(old).ok_or(CHANGED)?;
        // One that would not be known again, before anything reaches the palette.
        if let Some(fresh) = &fresh
            && fresh.backs.iter().any(|&(b, _)| find(&mesh, b).is_none())
        {
            return Err(refusal(RecessError::Failed));
        }
        let from = mesh.from.clone();
        let still = Vec3::new(0.0, 0.0, 0.0);
        let scene = move_scene(doc, old, object, &BTreeSet::new(), still, mesh, false);
        let mut out = Vec::new();
        self.replace_solid(tile, old, scene, |doc, made, faces| {
            repaint(doc, old, made, faces, &from)?;
            building::apply(doc, made, parts)?;
            let Some(fresh) = fresh else {
                return Ok(());
            };
            lods::raise_to_lod3(doc, made)?;
            // Looked up here, so that a refusal leaves the palette alone.
            let back = material_like(doc, fresh.kind, &fresh.back);
            let side = material_like(doc, Surface::Wall, &fresh.side);
            let paint = |doc: &mut Document, f: usize, m, frame| {
                paint_new(doc, made, faces[f], m, frame).map_err(|_| refusal(RecessError::Failed))
            };
            for &(b, sides) in &fresh.backs {
                paint(doc, b, back, fresh.back.frame)?;
                for f in b + 1..=b + sides {
                    paint(doc, f, side, None)?;
                }
            }
            for &(b, _) in &fresh.backs {
                out.push(opening_ref(doc, tile, made, faces[b]).ok_or(CHANGED)?);
            }
            Ok(())
        })
        .map_err(|e| match e {
            EditError::Kernel(_) | EditError::Unsupported("error.move_failed") => {
                refusal(RecessError::Failed)
            }
            other => other,
        })?;
        Ok(out)
    }
}
