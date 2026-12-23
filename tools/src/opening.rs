//! A window or door as a rectangular recess in a flat vertical wall of a
//! closed solid, and its removal. Pure geometry on [`Mesh`].

use kernel::{Point3, Vec3};
use wangungis_lod::MIN_SIDE_M;
use wangungis_lod::semantics::WALL_MAX_Z;

use super::IN_PLANE;
use super::deform::{Mesh, check, face_triangles};

mod scene;
pub(crate) use scene::curved;
pub use scene::{OpeningKind, OpeningRef, OpeningSpec};
#[cfg(test)]
mod tests;

/// The frame of a wall: `u` level, `inward` into the solid.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Wall {
    pub origin: Point3,
    pub u: Vec3,
    pub inward: Vec3,
}

/// A rectangle on a wall, in metres in its frame; `z` is absolute in the tile.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Recess {
    pub u0: f64,
    pub u1: f64,
    pub z0: f64,
    pub z1: f64,
    pub depth: f64,
    /// Open downwards: `z0` is the wall's lowest point.
    pub notch: bool,
}

/// Why a recess was refused; where several apply, the first listed wins,
/// after `Failed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecessError {
    NotAWall,
    TooSmall,
    Outside,
    Base,
    TooClose,
    NotAnOpening,
    Failed,
}

use RecessError::{Base, Failed, NotAWall, NotAnOpening, Outside, TooClose, TooSmall};

impl Wall {
    /// `p` as (along the wall, up, into the solid).
    pub(crate) fn local(&self, p: Point3) -> [f64; 3] {
        let d = p - self.origin;
        [d.dot(self.u), p.z, d.dot(self.inward)]
    }

    /// The point of the wall plane at `u` and height `z`.
    pub(crate) fn point(&self, u: f64, z: f64) -> Point3 {
        let p = self.origin + self.u * u;
        Point3::new(p.x, p.y, z)
    }
}

/// Twice the area vector of a ring.
fn newell(mesh: &Mesh, ring: &[usize]) -> Vec3 {
    let a = mesh.positions[ring[0]];
    (1..ring.len().saturating_sub(1)).fold(Vec3::new(0.0, 0.0, 0.0), |n, k| {
        n + (mesh.positions[ring[k]] - a).cross(mesh.positions[ring[k + 1]] - a)
    })
}

/// Every corner of `face`, holes included.
pub(crate) fn corners(mesh: &Mesh, face: usize) -> impl Iterator<Item = Point3> + '_ {
    std::iter::once(&mesh.faces[face])
        .chain(&mesh.holes[face])
        .flatten()
        .map(|&i| mesh.positions[i])
}

pub(crate) fn lowest(mesh: &Mesh, face: usize) -> f64 {
    corners(mesh, face)
        .map(|p| p.z)
        .fold(f64::INFINITY, f64::min)
}

/// The frame of `face`. Its origin is level with zero, at the wall's end of
/// smallest `u`, so that a cut does not move it.
pub(crate) fn wall(mesh: &Mesh, face: usize) -> Result<Wall, RecessError> {
    let finite = |p: &Point3| p.x.is_finite() && p.y.is_finite() && p.z.is_finite();
    if face >= mesh.faces.len() || !mesh.positions.iter().all(finite) {
        return Err(Failed);
    }
    let n = newell(mesh, &mesh.faces[face])
        .normalized()
        .map_err(|_| NotAWall)?;
    if n.z.abs() > WALL_MAX_Z {
        return Err(NotAWall);
    }
    let out = Vec3::new(n.x, n.y, 0.0)
        .normalized()
        .map_err(|_| NotAWall)?;
    let u = Vec3::new(-out.y, out.x, 0.0);
    let start = mesh.positions[mesh.faces[face][0]];
    let (mut near, mut far, mut left) = (0.0_f64, 0.0_f64, 0.0_f64);
    for p in corners(mesh, face) {
        let d = p - start;
        near = near.min(d.dot(out));
        far = far.max(d.dot(out));
        left = left.min(d.dot(u));
    }
    // The angle of the normal alone lets a tall wall lean by micrometres.
    if far - near > 2.0 * IN_PLANE {
        return Err(NotAWall);
    }
    let origin = start + u * left + out * (0.5 * (near + far));
    Ok(Wall {
        origin: Point3::new(origin.x, origin.y, 0.0),
        u,
        inward: out * -1.0,
    })
}

/// The segment `a`-`b` passes through the inside of the box `lo`..`hi`.
fn enters(a: [f64; 2], b: [f64; 2], lo: [f64; 2], hi: [f64; 2]) -> bool {
    let (mut from, mut to) = (0.0_f64, 1.0_f64);
    for k in 0..2 {
        let d = b[k] - a[k];
        if d.abs() <= 0.0 {
            if a[k] <= lo[k] || a[k] >= hi[k] {
                return false;
            }
        } else {
            let (s, t) = ((lo[k] - a[k]) / d, (hi[k] - a[k]) / d);
            from = from.max(s.min(t));
            to = to.min(s.max(t));
        }
    }
    from < to
}

/// Distance between the box `lo`..`hi` and a segment that does not enter it.
fn distance(a: [f64; 2], b: [f64; 2], lo: [f64; 2], hi: [f64; 2]) -> f64 {
    let to_box = |p: [f64; 2]| {
        let d = [0, 1].map(|k| (lo[k] - p[k]).max(p[k] - hi[k]).max(0.0));
        d[0].hypot(d[1])
    };
    let ab = [b[0] - a[0], b[1] - a[1]];
    let length2 = ab[0] * ab[0] + ab[1] * ab[1];
    let to_segment = |p: [f64; 2]| {
        let t = ((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / length2;
        let t = if length2 > 0.0 {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        (p[0] - a[0] - t * ab[0]).hypot(p[1] - a[1] - t * ab[1])
    };
    [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]]
        .into_iter()
        .map(to_segment)
        .fold(to_box(a).min(to_box(b)), f64::min)
}

/// Separating axes: triangle `t` and the box `lo`..`hi` share a point.
fn meets_box(t: [[f64; 3]; 3], lo: [f64; 3], hi: [f64; 3]) -> bool {
    let half = [0, 1, 2].map(|k| 0.5 * (hi[k] - lo[k]));
    let t = t.map(|p| [0, 1, 2].map(|k| p[k] - 0.5 * (hi[k] + lo[k])));
    let v = t.map(|p| Vec3::new(p[0], p[1], p[2]));
    let box_axes = [
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
    ];
    let edges = [v[1] - v[0], v[2] - v[1], v[0] - v[2]];
    let crossed = box_axes
        .iter()
        .flat_map(|&a| edges.iter().map(move |&e| a.cross(e)));
    box_axes
        .into_iter()
        .chain(std::iter::once(edges[0].cross(edges[1])))
        .chain(crossed)
        .all(|axis| {
            let reach = half[0] * axis.x.abs() + half[1] * axis.y.abs() + half[2] * axis.z.abs();
            let [a, b, c] = v.map(|p| p.dot(axis));
            a.min(b).min(c) <= reach && a.max(b).max(c) >= -reach
        })
}

fn edges_of(ring: &[usize]) -> impl Iterator<Item = (usize, usize)> + '_ {
    (0..ring.len()).map(|k| (ring[k], ring[(k + 1) % ring.len()]))
}

/// The face and ring (0 the outer one) that run from `a` to `b`, and where.
fn running(mesh: &Mesh, a: usize, b: usize) -> Option<(usize, usize, usize)> {
    (0..mesh.faces.len()).find_map(|f| {
        std::iter::once(&mesh.faces[f])
            .chain(&mesh.holes[f])
            .enumerate()
            .find_map(|(r, ring)| Some((f, r, edges_of(ring).position(|e| e == (a, b))?)))
    })
}

fn ring_mut(mesh: &mut Mesh, face: usize, ring: usize) -> &mut Vec<usize> {
    match ring {
        0 => &mut mesh.faces[face],
        r => &mut mesh.holes[face][r - 1],
    }
}

/// `ring`, read round from somewhere, begins with `run`.
fn holds(ring: &[usize], run: &[usize]) -> bool {
    ring.len() >= run.len()
        && (0..ring.len()).any(|s| (0..run.len()).all(|k| ring[(s + k) % ring.len()] == run[k]))
}

/// The bottom edge under a notch: the face that has it, in which ring, the
/// wall's two corners at its ends, and the face below.
struct Sill {
    a: usize,
    b: usize,
    below: (usize, usize),
}

/// The level edge of the wall's lowest height that spans `u0`..`u1` and has a
/// level face looking down on its other side.
fn sill(mesh: &Mesh, w: &Wall, face: usize, low: f64, u0: f64, u1: f64) -> Option<Sill> {
    let level = |i: usize| (mesh.positions[i].z - low).abs() <= IN_PLANE;
    let u = |i: usize| w.local(mesh.positions[i])[0];
    let (a, b) = edges_of(&mesh.faces[face])
        .find(|&(a, b)| level(a) && level(b) && u(a) <= u0 && u(b) >= u1)?;
    let (below, ring, _) = running(mesh, b, a)?;
    let flat = corners(mesh, below).all(|p| (p.z - low).abs() <= IN_PLANE);
    (flat && newell(mesh, &mesh.faces[below]).z < 0.0).then_some(Sill {
        a,
        b,
        below: (below, ring),
    })
}

/// The wall with the recess `r` cut into `face`. The new faces are appended:
/// the back, then the sides (sill, right, top, left; a notch has no sill).
pub(crate) fn cut(mesh: &Mesh, face: usize, r: &Recess) -> Result<Mesh, RecessError> {
    let mut cutter = Cutter::new(mesh.clone());
    cutter.cut(face, r)?;
    cutter.finish()
}

/// Many recesses cut one after another into one mesh: each is tested against
/// what is there as [`cut`] tests it, and the mesh as a whole once, at the end.
pub(crate) struct Cutter {
    pub mesh: Mesh,
    /// The corner triangles of each face, holes not yet cut out of those of a
    /// wall cut here: more is refused near them, never less.
    tris: Option<Vec<Vec<[Point3; 3]>>>,
}

impl Cutter {
    pub fn new(mesh: Mesh) -> Self {
        Cutter { mesh, tris: None }
    }

    /// The mesh, if it is still one sound closed solid.
    pub fn finish(self) -> Result<Mesh, RecessError> {
        // The last word on crossing, whatever the tests in `cut` let through.
        check(&self.mesh).map_err(|_| Failed)?;
        Ok(self.mesh)
    }

    /// [`cut`] without the check of the whole mesh. A refusal changes nothing,
    /// but [`Failed`] may leave the mesh broken.
    pub fn cut(&mut self, face: usize, r: &Recess) -> Result<(), RecessError> {
        if ![r.u0, r.u1, r.z0, r.z1, r.depth]
            .iter()
            .all(|v| v.is_finite())
        {
            return Err(Failed);
        }
        let mesh = &self.mesh;
        let w = wall(mesh, face)?;
        if [r.u1 - r.u0, r.z1 - r.z0, r.depth]
            .iter()
            .any(|&side| side < MIN_SIDE_M)
        {
            return Err(TooSmall);
        }

        // Inside the outline: no edge runs through the rectangle, and its middle
        // is inside (even-odd, so holes count as outside).
        let at = |i: usize| {
            let [u, z, _] = w.local(mesh.positions[i]);
            [u, z]
        };
        let edges: Vec<(usize, usize)> = std::iter::once(&mesh.faces[face])
            .chain(&mesh.holes[face])
            .flat_map(|ring| edges_of(ring))
            .collect();
        let (lo, hi) = ([r.u0, r.z0], [r.u1, r.z1]);
        let shrunk = (lo.map(|v| v + IN_PLANE), hi.map(|v| v - IN_PLANE));
        let mid = [0.5 * (r.u0 + r.u1), 0.5 * (r.z0 + r.z1)];
        let mut inside = false;
        for &(a, b) in &edges {
            let (a, b) = (at(a), at(b));
            if enters(a, b, shrunk.0, shrunk.1) {
                return Err(Outside);
            }
            if (a[1] > mid[1]) != (b[1] > mid[1])
                && mid[0] < a[0] + (mid[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
            {
                inside = !inside;
            }
        }
        if !inside {
            return Err(Outside);
        }

        let low = lowest(mesh, face);
        let sill = if r.notch {
            // Exactly: the lowest height is used as is, so no new one is made.
            if (r.z0 - low).abs() > 0.0 {
                return Err(Base);
            }
            Some(sill(mesh, &w, face, low, r.u0, r.u1).ok_or(Base)?)
        } else {
            None
        };
        let cut_edge = sill.as_ref().map(|s| (s.a, s.b));
        if edges
            .iter()
            .any(|&(a, b)| Some((a, b)) != cut_edge && distance(at(a), at(b), lo, hi) < MIN_SIDE_M)
        {
            return Err(TooClose);
        }

        // No other face near the recess. Out of the wall, and under a notch, the
        // box is widened only enough not to miss a face that touches it.
        let under = if r.notch { IN_PLANE } else { MIN_SIDE_M };
        let near = (
            [r.u0 - MIN_SIDE_M, r.z0 - under, -IN_PLANE],
            [r.u1 + MIN_SIDE_M, r.z1 + MIN_SIDE_M, r.depth + MIN_SIDE_M],
        );
        let below = sill.as_ref().map(|s| s.below.0);
        if self.tris.is_none() {
            let corners = |tris: Vec<[usize; 3]>| {
                tris.into_iter()
                    .map(|t| t.map(|i| mesh.positions[i]))
                    .collect()
            };
            let all = face_triangles(mesh).map_err(|_| Failed)?;
            self.tris = Some(all.into_iter().map(corners).collect());
        }
        let tris = self.tris.as_ref().ok_or(Failed)?;
        if tris.iter().enumerate().any(|(f, tris)| {
            f != face
                && Some(f) != below
                && tris
                    .iter()
                    .any(|t| meets_box(t.map(|p| w.local(p)), near.0, near.1))
        }) {
            return Err(TooClose);
        }

        let out = &mut self.mesh;
        // Corners: front then back, each counter-clockwise from outside, starting
        // at the low `u` end of the sill.
        let first = out.positions.len();
        let front = [0, 1, 2, 3].map(|k| first + k);
        let back = [0, 1, 2, 3].map(|k| first + 4 + k);
        let mut points =
            [(r.u0, r.z0), (r.u1, r.z0), (r.u1, r.z1), (r.u0, r.z1)].map(|(u, z)| w.point(u, z));
        if let Some(s) = &sill {
            // On the edge's own line, so that the wall stays closed to the floor.
            let (a, b) = (out.positions[s.a], out.positions[s.b]);
            let (ua, ub) = (w.local(a)[0], w.local(b)[0]);
            for (k, u) in [(0, r.u0), (1, r.u1)] {
                let t = (u - ua) / (ub - ua);
                points[k] = a + (b - a) * t;
            }
        }
        out.positions.extend(points);
        out.positions.extend(points.map(|p| p + w.inward * r.depth));

        let [f0, f1, f2, f3] = front;
        let [b0, b1, ..] = back;
        match &sill {
            None => out.holes[face].push(vec![f0, f3, f2, f1]),
            Some(s) => {
                let (_, _, i) = running(out, s.a, s.b).ok_or(Failed)?;
                out.faces[face].splice(i + 1..i + 1, [f0, f3, f2, f1]);
                let (f, ring) = s.below;
                let (_, _, i) = running(out, s.b, s.a).ok_or(Failed)?;
                ring_mut(out, f, ring).splice(i + 1..i + 1, [f1, b1, b0, f0]);
            }
        }
        let sides = (usize::from(r.notch)..4).map(|k| {
            let n = (k + 1) % 4;
            vec![front[k], front[n], back[n], back[k]]
        });
        let from = out.from[face];
        for new in std::iter::once(back.to_vec()).chain(sides) {
            if let Some(tris) = &mut self.tris {
                let p = |k: usize| out.positions[new[k]];
                tris.push(vec![[p(0), p(1), p(2)], [p(0), p(2), p(3)]]);
            }
            out.faces.push(new);
            out.holes.push(Vec::new());
            out.from.push(from);
        }
        Ok(())
    }
}

/// An existing recess: what [`cut`] added, found again from its back face.
struct Opening {
    wall: usize,
    recess: Recess,
    /// The back and the sides.
    faces: Vec<usize>,
    /// The eight corners [`cut`] added.
    points: Vec<usize>,
    /// The face a notch is cut out of, below.
    below: Option<usize>,
}

fn opening(mesh: &Mesh, back: usize) -> Option<Opening> {
    let back_frame = wall(mesh, back).ok()?;
    if !mesh.holes[back].is_empty() {
        return None;
    }
    let b: [usize; 4] = mesh.faces[back].as_slice().try_into().ok()?;

    // The sill is the back's lowest edge; the other three have a side quad.
    let z = |i: usize| mesh.positions[b[i % 4]].z;
    let s = (0..4).min_by(|&i, &j| (z(i) + z(i + 1)).total_cmp(&(z(j) + z(j + 1))))?;
    // From the low `u` end of the sill, as `cut` numbers them.
    let b: [usize; 4] = std::array::from_fn(|k| b[(s + k) % 4]);
    let side = |k: usize| -> Option<(usize, [usize; 2])> {
        let n = (k + 1) % 4;
        let (f, ring, at) = running(mesh, b[n], b[k])?;
        let quad = &mesh.faces[f];
        (ring == 0 && quad.len() == 4 && mesh.holes[f].is_empty())
            .then(|| (f, [quad[(at + 2) % 4], quad[(at + 3) % 4]]))
    };
    let (right, [f1, f2]) = side(1)?;
    let (top, [g2, f3]) = side(2)?;
    let (left, [g3, f0]) = side(3)?;
    if f2 != g2 || f3 != g3 {
        return None;
    }
    let front = [f0, f1, f2, f3];

    // The wall runs every front edge of the sides the other way.
    let (face, _, _) = running(mesh, f3, f2)?;
    let w = wall(mesh, face).ok()?;
    if back_frame.inward.dot(w.inward) <= 0.0 {
        return None;
    }
    let low = lowest(mesh, face);
    let at_back = b.map(|i| w.local(mesh.positions[i]));
    let [u0, z0, depth] = at_back[0];
    let [u1, z1, _] = at_back[2];
    let notch = z0 - low <= IN_PLANE;
    let z0 = if notch { low } else { z0 };
    let wanted = [[u0, z0], [u1, z0], [u1, z1], [u0, z1]];
    let near = |x: f64, y: f64| (x - y).abs() <= IN_PLANE;
    let square = at_back
        .iter()
        .zip(front)
        .zip(wanted)
        .all(|((q, f), [u, z])| {
            let p = w.local(mesh.positions[f]);
            near(q[0], u)
                && near(q[1], z)
                && near(q[2], depth)
                && near(p[0], u)
                && near(p[1], z)
                && near(p[2], 0.0)
        });
    if !square || depth < MIN_SIDE_M - IN_PLANE || u1 <= u0 || z1 <= z0 {
        return None;
    }

    let mut faces = vec![back, right, top, left];
    let below = if notch {
        let (below, ring, _) = running(mesh, f1, b[1])?;
        let under = match ring {
            0 => &mesh.faces[below],
            r => &mesh.holes[below][r - 1],
        };
        // The wall and the face below meet in the same two corners `a`, `b`,
        // or filling would not give one straight edge back.
        let ring = &mesh.faces[face];
        let i = ring.iter().position(|&v| v == f0)?;
        let (a, z) = (
            ring[(i + ring.len() - 1) % ring.len()],
            ring[(i + 4) % ring.len()],
        );
        // Looking down, as `sill` asks: a terrace below is no floor.
        let level = corners(mesh, below).all(|p| near(p.z, low))
            && newell(mesh, &mesh.faces[below]).z < 0.0;
        if !level
            || !holds(ring, &[a, f0, f3, f2, f1, z])
            || !holds(under, &[z, f1, b[1], b[0], f0, a])
        {
            return None;
        }
        Some(below)
    } else {
        let (sill, [h0, h1]) = side(0)?;
        let hole = mesh.holes[face]
            .iter()
            .any(|h| h.len() == 4 && holds(h, &[f0, f3, f2, f1]));
        if h0 != f0 || h1 != f1 || !hole {
            return None;
        }
        faces.push(sill);
        None
    };
    if faces.contains(&face) || below.is_some_and(|f| faces.contains(&f) || f == face) {
        return None;
    }
    Some(Opening {
        wall: face,
        recess: Recess {
            u0,
            u1,
            z0,
            z1,
            depth,
            notch,
        },
        faces,
        points: front.into_iter().chain(b).collect(),
        below,
    })
}

/// The back and the sides of the recess behind `back`.
pub(crate) fn recess_faces(mesh: &Mesh, back: usize) -> Option<Vec<usize>> {
    opening(mesh, back).map(|o| o.faces)
}

/// The wall face and size of the recess whose back face is `back`.
pub(crate) fn find(mesh: &Mesh, back: usize) -> Option<(usize, Recess)> {
    let found = opening(mesh, back)?;
    Some((found.wall, found.recess))
}

/// Undoes [`cut`]: the faces and corners of the recess behind `back` go.
pub(crate) fn fill(mesh: &Mesh, back: usize) -> Result<Mesh, RecessError> {
    let out = fill_unchecked(mesh, back)?;
    check(&out).map_err(|_| Failed)?;
    Ok(out)
}

/// [`fill`] without the check of the whole mesh, for filling many in a row.
pub(crate) fn fill_unchecked(mesh: &Mesh, back: usize) -> Result<Mesh, RecessError> {
    let found = opening(mesh, back).ok_or(NotAnOpening)?;
    let added = |i: &usize| found.points.contains(i);
    let mut out = mesh.clone();
    out.holes[found.wall].retain(|h| !h.iter().all(added));
    if let Some(below) = found.below {
        out.faces[found.wall].retain(|i| !added(i));
        out.faces[below].retain(|i| !added(i));
        for hole in &mut out.holes[below] {
            hole.retain(|i| !added(i));
        }
    }
    let mut gone = found.faces.clone();
    gone.sort_unstable();
    for &f in gone.iter().rev() {
        out.faces.remove(f);
        out.holes.remove(f);
        out.from.remove(f);
    }

    // Close up the corner numbers; anything still using one of the eight means
    // the recess was built on since.
    let mut next = 0;
    let index: Vec<Option<usize>> = (0..out.positions.len())
        .map(|i| {
            (!added(&i)).then(|| {
                next += 1;
                next - 1
            })
        })
        .collect();
    for ring in out.faces.iter_mut().chain(out.holes.iter_mut().flatten()) {
        for i in ring {
            *i = index[*i].ok_or(NotAnOpening)?;
        }
    }
    let mut keep = index.iter();
    out.positions
        .retain(|_| keep.next().is_some_and(Option::is_some));
    Ok(out)
}
