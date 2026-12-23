//! A facade: rows of windows, and a door, on the walls of a solid (spec v0.4
//! LOD3, section 2).

use std::collections::BTreeSet;

use kernel::{Document, FaceId, ObjectId, Point3, Rgba8, Vec3};
use wangungis_lod::{MIN_SIDE_M, Surface};
use wangungis_scene::project::TileKey;

use crate::deform::{Mesh, mesh_from};
use crate::lods::raise_to_lod3;
use crate::opening::{
    Cutter, Recess, RecessError, Wall, corners, curved, find, lowest, recess_faces, wall,
};
use crate::part::{move_scene, repaint};
use crate::{
    EditError, IN_PLANE, Look, OpeningKind, OpeningSpec, Scene, check_reach_3d, face_label,
    label_color, look, material_for, material_like, texture::paint_new,
};

/// The most openings one command makes.
const LIMIT: f64 = 5000.0;

/// The layout of a facade, in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FacadeSpec {
    pub floor_height: f64,
    /// The window of every floor; its sill is over the floor.
    pub window: OpeningSpec,
    /// The least wall between two windows.
    pub gap: f64,
    /// Wall left at both ends.
    pub margin: f64,
    /// In the middle of the clicked wall.
    pub door: Option<OpeningSpec>,
}

/// What [`Scene::add_facade`] makes, or would.
#[derive(Debug, Clone, PartialEq)]
pub struct FacadePlan {
    /// Floors of the clicked wall.
    pub floors: usize,
    /// Openings, the door among them.
    pub made: usize,
    /// Those that do not fit: outside the wall or too close to another opening.
    pub skipped: usize,
    /// The outline of each on its wall, project-local.
    pub lines: Vec<(Point3, Point3)>,
}

const NONE: EditError = EditError::Unsupported("error.facade_none");
const NOT_A_WALL: EditError = EditError::Unsupported("error.opening_wall");
const BROKEN: EditError = EditError::Unsupported("error.opening_close");

/// One opening cut: where its faces are in the mesh and how to paint them.
struct New {
    back: usize,
    sides: usize,
    kind: Surface,
    color: Rgba8,
    side: Look,
}

/// A wall as the layout sees it.
struct Flat {
    face: usize,
    id: FaceId,
    frame: Wall,
    /// Its lowest point, and its sideways span.
    low: f64,
    u: [f64; 2],
    /// From `low` to the lowest of its top edges.
    height: f64,
}

fn check(spec: &FacadeSpec) -> Result<(), EditError> {
    let openings = [Some(spec.window), spec.door];
    let all = openings
        .iter()
        .flatten()
        .flat_map(|o| [o.width, o.height, o.sill, o.depth])
        .chain([spec.floor_height, spec.gap, spec.margin]);
    if !all.clone().all(f64::is_finite)
        || spec.floor_height <= 0.0
        || spec.gap < 0.0
        || spec.margin < 0.0
        || openings.iter().flatten().any(|o| o.sill < 0.0)
    {
        return Err(EditError::Unsupported("error.facade_value"));
    }
    for o in openings.iter().flatten() {
        if o.width.min(o.height).min(o.depth) < MIN_SIDE_M {
            return Err(EditError::Unsupported("error.opening_small"));
        }
        if o.sill + o.height > spec.floor_height - MIN_SIDE_M {
            return Err(EditError::Unsupported("error.facade_floor"));
        }
    }
    Ok(())
}

fn flat(mesh: &Mesh, face: usize) -> Option<Flat> {
    let frame = wall(mesh, face).ok()?;
    let low = lowest(mesh, face);
    let u = corners(mesh, face)
        .map(|p| frame.local(p)[0])
        .fold([f64::INFINITY, f64::NEG_INFINITY], |[a, b], u| {
            [a.min(u), b.max(u)]
        });
    let ring: Vec<[f64; 3]> = mesh.faces[face]
        .iter()
        .map(|&i| frame.local(mesh.positions[i]))
        .collect();
    let edges = || (0..ring.len()).map(|k| (ring[k], ring[(k + 1) % ring.len()]));
    // Counter-clockwise seen from outside, or the other way about: a top edge
    // is one with the wall under it.
    let area: f64 = edges().map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum();
    let top = edges()
        .filter(|(a, b)| (b[0] - a[0]) * area.signum() < -IN_PLANE)
        .map(|(a, b)| a[1].min(b[1]))
        .fold(f64::INFINITY, f64::min);
    top.is_finite().then_some(Flat {
        face,
        id: mesh.from[face],
        frame,
        low,
        u,
        height: top - low,
    })
}

impl Flat {
    fn floors(&self, spec: &FacadeSpec) -> f64 {
        ((self.height + IN_PLANE) / spec.floor_height)
            .floor()
            .max(1.0)
    }

    /// Windows in one row, and the left side of the first and the step to the
    /// next.
    fn columns(&self, spec: &FacadeSpec) -> (f64, f64, f64) {
        let (w, gap) = (spec.window.width, spec.gap);
        let free = self.u[1] - self.u[0] - 2.0 * spec.margin;
        let k = ((free + gap + IN_PLANE) / (w + gap)).floor().max(0.0);
        if k > 1.0 {
            let between = (free - k * w) / (k - 1.0);
            (k, self.u[0] + spec.margin, w + between)
        } else {
            (k, 0.5 * (self.u[0] + self.u[1] - w), 0.0)
        }
    }
}

impl Scene {
    /// What [`Scene::add_facade`] would make with the same arguments, or why it
    /// would not. Changes nothing.
    pub fn plan_facade(
        &self,
        tile: TileKey,
        object: ObjectId,
        wall: FaceId,
        spec: &FacadeSpec,
        all_walls: bool,
    ) -> Result<FacadePlan, EditError> {
        Ok(self.laid_out(tile, object, wall, spec, all_walls)?.2)
    }

    /// Cuts the facade of `spec` into `wall`, or with `all_walls` into every
    /// flat vertical wall of its solid; the door only into `wall`. Openings that
    /// do not fit are left out. One undo step.
    pub fn add_facade(
        &mut self,
        tile: TileKey,
        object: ObjectId,
        wall: FaceId,
        spec: &FacadeSpec,
        all_walls: bool,
    ) -> Result<FacadePlan, EditError> {
        let (cutter, new, plan) = self.laid_out(tile, object, wall, spec, all_walls)?;
        let mesh = cutter.finish().map_err(|_| BROKEN)?;
        // One that would not be known again, before anything reaches the palette.
        if new.iter().any(|n| find(&mesh, n.back).is_none()) {
            return Err(BROKEN);
        }
        let doc = self.project.tiles.get(&tile).ok_or(NOT_A_WALL)?;
        let solid = doc.object(object).ok_or(NOT_A_WALL)?;
        let from = mesh.from.clone();
        let still = Vec3::new(0.0, 0.0, 0.0);
        let scene = move_scene(doc, object, solid, &BTreeSet::new(), still, mesh, false);
        self.replace_solid(tile, object, scene, |doc, made, faces| {
            repaint(doc, object, made, faces, &from)?;
            raise_to_lod3(doc, made)?;
            let paint = |doc: &mut Document, f: usize, m| {
                paint_new(doc, made, faces[f], m, None).map_err(|_| BROKEN)
            };
            for n in &new {
                let back = material_for(doc, n.kind, n.color);
                let side = material_like(doc, Surface::Wall, &n.side);
                paint(doc, n.back, back)?;
                for f in n.back + 1..=n.back + n.sides {
                    paint(doc, f, side)?;
                }
            }
            Ok(())
        })
        .map_err(|e| match e {
            EditError::Kernel(_) => BROKEN,
            other => other,
        })?;
        Ok(plan)
    }

    /// The walls of `object` the facade goes on, the clicked one first.
    fn facade_walls(
        &self,
        tile: TileKey,
        object: ObjectId,
        clicked: FaceId,
        all_walls: bool,
    ) -> Result<(Mesh, Vec<Flat>), EditError> {
        let solid = self.openable(tile, object)?;
        self.check_highest_lod(tile, object)?;
        let doc = self.project.tiles.get(&tile).ok_or(NOT_A_WALL)?;
        if solid.faces().get(clicked).is_none() {
            return Err(EditError::Unsupported("error.opening_changed"));
        }
        let mesh = mesh_from(solid).map_err(|_| NOT_A_WALL)?;
        let labelled = |id| matches!(face_label(doc, object, id), Some(s) if s != Surface::Wall);
        // The sides of an opening are upright too, but no walls.
        let mut reveals = BTreeSet::new();
        for (back, &id) in mesh.from.iter().enumerate() {
            if matches!(
                face_label(doc, object, id),
                Some(Surface::Window | Surface::Door)
            ) {
                reveals.extend(recess_faces(&mesh, back).unwrap_or_default());
            }
        }
        let plain = |face: usize| {
            let id = mesh.from[face];
            (!labelled(id) && !reveals.contains(&face) && !curved(solid, id))
                .then(|| flat(&mesh, face))
                .flatten()
        };
        let at = mesh.from.iter().position(|&f| f == clicked);
        let first = at.and_then(plain).ok_or(NOT_A_WALL)?;
        let clicked = first.face;
        let mut walls = vec![first];
        if all_walls {
            walls.extend(
                (0..mesh.faces.len())
                    .filter(|&f| f != clicked)
                    .filter_map(plain),
            );
        }
        Ok((mesh, walls))
    }

    /// Every opening cut, but the mesh not yet checked as a whole.
    fn laid_out(
        &self,
        tile: TileKey,
        object: ObjectId,
        clicked: FaceId,
        spec: &FacadeSpec,
        all_walls: bool,
    ) -> Result<(Cutter, Vec<New>, FacadePlan), EditError> {
        check(spec)?;
        let (mesh, walls) = self.facade_walls(tile, object, clicked, all_walls)?;
        let doc = self.project.tiles.get(&tile).ok_or(NOT_A_WALL)?;
        // Counted before any is laid out; in floats, which cannot overflow.
        let count: f64 = walls
            .iter()
            .map(|w| w.floors(spec) * w.columns(spec).0)
            .sum::<f64>()
            + f64::from(u8::from(spec.door.is_some()));
        if count > LIMIT {
            return Err(EditError::Unsupported("error.facade_limit"));
        }
        let mut cutter = Cutter::new(mesh);
        let mut new = Vec::new();
        let mut plan = FacadePlan {
            floors: walls[0].floors(spec) as usize,
            made: 0,
            skipped: 0,
            lines: Vec::new(),
        };
        let center = tile.center();
        let mut cut = |wall: &Flat,
                       (u0, floor): (f64, f64),
                       o: &OpeningSpec,
                       kind: OpeningKind|
         -> Result<(), EditError> {
            let notch = floor <= 0.0 && o.sill <= 0.0;
            let z0 = if notch {
                wall.low
            } else {
                wall.low + floor * spec.floor_height + o.sill
            };
            let r = Recess {
                u0,
                u1: u0 + o.width,
                z0,
                z1: z0 + o.height,
                depth: o.depth,
                notch,
            };
            let front = [(r.u0, r.z0), (r.u1, r.z0), (r.u1, r.z1), (r.u0, r.z1)]
                .map(|(u, z)| wall.frame.point(u, z));
            let back = front.map(|p| p + wall.frame.inward * r.depth);
            let all: Vec<Point3> = front.into_iter().chain(back).collect();
            check_reach_3d(tile, &all)?;
            let first = cutter.mesh.faces.len();
            match cutter.cut(wall.face, &r) {
                Ok(()) => {}
                Err(RecessError::Failed) => return Err(BROKEN),
                Err(_) => {
                    plan.skipped += 1;
                    return Ok(());
                }
            }
            plan.made += 1;
            let p = front.map(|p| Point3::new(p.x + center[0], p.y + center[1], p.z + center[2]));
            plan.lines.extend((0..4).map(|k| (p[k], p[(k + 1) % 4])));
            let kind = match kind {
                OpeningKind::Window => Surface::Window,
                OpeningKind::Door => Surface::Door,
            };
            new.push(New {
                back: first,
                sides: cutter.mesh.faces.len() - first - 1,
                kind,
                color: o.color.unwrap_or_else(|| label_color(kind)),
                side: Look {
                    frame: None,
                    ..look(doc, object, wall.id)
                },
            });
            Ok(())
        };
        // The door first: windows that would meet it are then left out.
        if let Some(door) = &spec.door {
            let w = &walls[0];
            let u0 = 0.5 * (w.u[0] + w.u[1] - door.width);
            cut(w, (u0, 0.0), door, OpeningKind::Door)?;
        }
        for w in &walls {
            let (k, first, step) = w.columns(spec);
            if k <= 0.0 {
                continue;
            }
            for floor in 0..w.floors(spec) as usize {
                for i in 0..k as usize {
                    let at = (first + step * i as f64, floor as f64);
                    cut(w, at, &spec.window, OpeningKind::Window)?;
                }
            }
        }
        if plan.made == 0 {
            return Err(NONE);
        }
        Ok((cutter, new, plan))
    }
}
