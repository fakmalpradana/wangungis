//! Moving some corners of a closed solid, folding the faces that stop being
//! flat. The kernel accepts a solid that crosses itself or is inside out, so
//! this module is the only guard against both (see `tools/SPEC.md`).
//!
//! The checks run on a 1 um integer grid with exact `i128` predicates. The
//! positions handed back are the `f64` ones; the grid never leaves here.

use std::collections::{BTreeMap, BTreeSet};

use kernel::{
    Document, FaceId, ImportNode, ImportScene, MeshExtra, MeshRecipe, NO_MATERIAL, NodeId, Object,
    Point3, Vec3, VertexId,
};

use super::IN_PLANE;

#[cfg(test)]
mod tests;

/// The reshaped solid as plain polygons: outer rings (counter-clockwise seen
/// from outside), their holes, and the face each one came from.
#[derive(Debug, Clone)]
pub(crate) struct Mesh {
    pub positions: Vec<Point3>,
    pub faces: Vec<Vec<usize>>,
    pub holes: Vec<Vec<Vec<usize>>>,
    /// The face of the old solid each face came from.
    pub from: Vec<FaceId>,
}

/// Why a move was refused. Nothing is changed: the module only reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeformError {
    /// A moved corner would come closer than 1 mm to another one.
    Collapsed,
    /// The solid would cross or touch itself, or turn inside out.
    Crossing,
    /// Nothing could be decided: bad input, more than one shell, coordinates
    /// beyond the exact range, or a face that could not be triangulated.
    Failed,
}

use DeformError::{Collapsed, Crossing, Failed};

/// Grid units per metre.
const GRID_PER_M: f64 = 1e6;
/// Widest extent (grid units, per axis, old and new shape together) checked:
/// 4,294 m. A difference of two coordinates is then at most 2^32, `orient3d`
/// and each volume term at most 6 * 2^96 < 2^99, so 2^28 terms still sum in
/// `i128`; Newell sums (2^65 per corner) fit too.
const MAX_SPAN: i64 = 1 << 32;
/// Most corners checked, which keeps the triangles well under 2^28.
const MAX_CORNERS: usize = 1 << 24;

type Grid = [i64; 3];
type Ring = Vec<usize>;
type Tri = [usize; 3];

/// A face of the result: its outer ring then its holes, and the triangles that
/// cover exactly it.
struct Piece {
    from: FaceId,
    rings: Vec<Ring>,
    tris: Vec<Tri>,
    changed: bool,
}

fn sub(a: Grid, b: Grid) -> [i128; 3] {
    [0, 1, 2].map(|k| i128::from(a[k]) - i128::from(b[k]))
}

fn cross(a: [i128; 3], b: [i128; 3]) -> [i128; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [i128; 3], b: [i128; 3]) -> i128 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Newell normal (twice the area vector) of a ring.
fn newell(g: &[Grid], ring: &[usize]) -> [i128; 3] {
    let mut n = [0; 3];
    for k in 1..ring.len().saturating_sub(1) {
        let c = cross(sub(g[ring[k]], g[ring[0]]), sub(g[ring[k + 1]], g[ring[0]]));
        for (s, v) in n.iter_mut().zip(c) {
            *s += v;
        }
    }
    n
}

/// The 2D view of a plane: its normal's dominant axis dropped, mirrored if
/// needed so that what runs counter-clockwise about the normal stays so.
#[derive(Clone, Copy)]
struct View {
    u: usize,
    v: usize,
}

impl View {
    /// `None`: the normal is zero.
    fn of(n: [i128; 3]) -> Option<View> {
        let a = (0..3).max_by_key(|&k| n[k].abs()).unwrap_or(2);
        let (u, v) = ((a + 1) % 3, (a + 2) % 3);
        match n[a].signum() {
            1 => Some(View { u, v }),
            -1 => Some(View { u: v, v: u }),
            _ => None,
        }
    }

    fn point(self, p: Grid) -> [i128; 2] {
        [i128::from(p[self.u]), i128::from(p[self.v])]
    }

    fn ring(self, g: &[Grid], ring: &[usize]) -> Vec<[i128; 2]> {
        ring.iter().map(|&i| self.point(g[i])).collect()
    }
}

fn turn(a: [i128; 2], b: [i128; 2], c: [i128; 2]) -> i128 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn orient2(a: [i128; 2], b: [i128; 2], c: [i128; 2]) -> i128 {
    turn(a, b, c).signum()
}

/// Twice the signed area of a ring.
fn area2(r: &[[i128; 2]]) -> i128 {
    (1..r.len().saturating_sub(1))
        .map(|k| turn(r[0], r[k], r[k + 1]))
        .sum()
}

/// `c`, collinear with `a`-`b`, lies between them, ends included.
fn within(a: [i128; 2], b: [i128; 2], c: [i128; 2]) -> bool {
    (0..2).all(|k| a[k].min(b[k]) <= c[k] && c[k] <= a[k].max(b[k]))
}

/// Segments `a`-`b` and `c`-`d` share a point.
fn segments_meet(a: [i128; 2], b: [i128; 2], c: [i128; 2], d: [i128; 2]) -> bool {
    let (o1, o2, o3, o4) = (
        orient2(a, b, c),
        orient2(a, b, d),
        orient2(c, d, a),
        orient2(c, d, b),
    );
    (o1 * o2 < 0 && o3 * o4 < 0)
        || (o1 == 0 && within(a, b, c))
        || (o2 == 0 && within(a, b, d))
        || (o3 == 0 && within(c, d, a))
        || (o4 == 0 && within(c, d, b))
}

/// `p`, not on the ring, lies inside it (even-odd).
fn inside_ring(p: [i128; 2], ring: &[[i128; 2]]) -> bool {
    let mut inside = false;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        if (a[1] > p[1]) != (b[1] > p[1]) && (orient2(a, b, p) > 0) == (b[1] > a[1]) {
            inside = !inside;
        }
    }
    inside
}

/// The rings bound one polygon: each simple, the holes running the other way,
/// strictly inside the outer ring and apart from each other.
fn simple_polygon(g: &[Grid], rings: &[Ring]) -> bool {
    let Some(view) = rings.first().and_then(|r| View::of(newell(g, r))) else {
        return false;
    };
    let q: Vec<_> = rings.iter().map(|r| view.ring(g, r)).collect();
    let edge = |r: &[[i128; 2]], e: usize| (r[e], r[(e + 1) % r.len()]);
    for (i, a) in q.iter().enumerate() {
        let n = a.len();
        if n < 3 || area2(a).signum() != if i == 0 { 1 } else { -1 } {
            return false;
        }
        for e in 0..n {
            let ((p, s), t) = (edge(a, e), a[(e + 2) % n]);
            // A repeated point, or the next edge doubling back over this one.
            let back = (s[0] - p[0]) * (t[0] - s[0]) + (s[1] - p[1]) * (t[1] - s[1]) < 0;
            if p == s || (back && orient2(p, s, t) == 0) {
                return false;
            }
            let itself = (e + 2..n)
                .filter(|&f| !(e == 0 && f == n - 1))
                .map(|f| edge(a, f));
            let others = q[i + 1..]
                .iter()
                .flat_map(|b| (0..b.len()).map(move |f| edge(b, f)));
            if itself.chain(others).any(|(c, d)| segments_meet(p, s, c, d)) {
                return false;
            }
        }
    }
    // No two rings meet, so one point of a hole places all of it.
    (1..q.len()).all(|i| {
        inside_ring(q[i][0], &q[0]) && (1..q.len()).all(|j| i == j || !inside_ring(q[i][0], &q[j]))
    })
}

/// Every corner of `corners` is within `IN_PLANE` of one plane: the one through
/// three corners far apart. Stricter than a best fit, so it errs to folding.
fn flat(p: &[Point3], corners: &[usize]) -> bool {
    let farthest = |score: &dyn Fn(Point3) -> f64| {
        corners
            .iter()
            .map(|&i| p[i])
            .max_by(|&a, &b| score(a).total_cmp(&score(b)))
    };
    let Some(a) = corners.first().map(|&i| p[i]) else {
        return true;
    };
    let Some(b) = farthest(&|x| (x - a).length()) else {
        return true;
    };
    let Some(c) = farthest(&|x| (x - a).cross(b - a).length()) else {
        return true;
    };
    let normal = (b - a).cross(c - a);
    // All on one line.
    if normal.length() <= IN_PLANE * (b - a).length() {
        return true;
    }
    normal
        .normalized()
        .is_ok_and(|n| corners.iter().all(|&i| (p[i] - a).dot(n).abs() <= IN_PLANE))
}

fn edges_of(ring: &[usize]) -> impl Iterator<Item = (usize, usize)> + '_ {
    (0..ring.len()).map(|k| (ring[k], ring[(k + 1) % ring.len()]))
}

/// Which group each item is in, items with a common edge being in one.
fn joined(items: impl Iterator<Item = Vec<(usize, usize)>>) -> Vec<usize> {
    fn find(root: &mut [usize], mut x: usize) -> usize {
        while root[x] != x {
            root[x] = root[root[x]];
            x = root[x];
        }
        x
    }
    let mut root = Vec::new();
    let mut seen = BTreeMap::new();
    for (i, edges) in items.enumerate() {
        root.push(i);
        for (a, b) in edges {
            if let Some(j) = seen.insert((a.min(b), a.max(b)), i) {
                let (x, y) = (find(&mut root, i), find(&mut root, j));
                root[x] = y;
            }
        }
    }
    (0..root.len()).map(|i| find(&mut root, i)).collect()
}

/// The directed edges left once opposite pairs cancel: the outline of `tris`.
/// `None`: an edge is run twice the same way.
fn outline(tris: &[Tri]) -> Option<BTreeSet<(usize, usize)>> {
    let mut edges = BTreeSet::new();
    if !tris
        .iter()
        .flat_map(|t| edges_of(t))
        .all(|e| edges.insert(e))
    {
        return None;
    }
    Some(
        edges
            .iter()
            .copied()
            .filter(|&(a, b)| !edges.contains(&(b, a)))
            .collect(),
    )
}

/// Makes `tris` conform to `rings`: flips the diagonal under every triangle
/// that has no area as seen along the face (the ear clipper can leave one over
/// collinear corners, which the neighbouring face does not have), then checks
/// that the triangles' outline is exactly the rings.
fn conform(
    p: &[Point3],
    g: &[Grid],
    rings: &[Ring],
    mut tris: Vec<Tri>,
) -> Result<Vec<Tri>, DeformError> {
    let view = View::of(newell(g, &rings[0])).ok_or(Failed)?;
    let area = |t: Tri| area2(&view.ring(g, &t));
    // The longest edge of `t`, as the corner it starts at.
    let longest = |t: Tri| {
        let length = |k: usize| (p[t[(k + 1) % 3]] - p[t[k]]).length();
        (0..3)
            .max_by(|&a, &b| length(a).total_cmp(&length(b)))
            .unwrap_or(0)
    };
    let mut flips = tris.len().saturating_mul(tris.len());
    'again: loop {
        for i in 0..tris.len() {
            let t = tris[i];
            // c-a is the longest edge, b the corner between them.
            let k = longest(t);
            let (c, a, b) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
            // No area, or so little that rounding to the grid picked its sign.
            let base = p[a] - p[c];
            let thin = area(t) <= 0 || base.cross(p[b] - p[c]).length() <= IN_PLANE * base.length();
            if !thin {
                continue;
            }
            let other = tris.iter().enumerate().find_map(|(j, u)| {
                (0..3)
                    .find(|&m| u[m] == a && u[(m + 1) % 3] == c)
                    .map(|m| (j, u[(m + 2) % 3]))
            });
            let Some((j, d)) = other else {
                // A thin face of the solid itself: nothing to flip with.
                if area(t) > 0 {
                    continue;
                }
                return Err(Failed);
            };
            flips = flips.checked_sub(1).ok_or(Failed)?;
            tris[i] = [a, b, d];
            tris[j] = [b, c, d];
            continue 'again;
        }
        break;
    }
    let wanted: BTreeSet<(usize, usize)> = rings.iter().flat_map(|r| edges_of(r)).collect();
    if outline(&tris) != Some(wanted) {
        return Err(Failed);
    }
    Ok(tris)
}

fn key(p: Point3) -> [u64; 3] {
    // Adding zero turns -0.0 into 0.0.
    [p.x, p.y, p.z].map(|c| (c + 0.0).to_bits())
}

/// The kernel's triangles of every face of `object`, as corners: `corner` gives
/// the corner at a position of a face.
fn triangles(
    object: &Object,
    corner: impl Fn(FaceId, [u64; 3]) -> Option<usize>,
) -> Result<BTreeMap<FaceId, Vec<Tri>>, DeformError> {
    let (soup, faces) = tessellate::export_triangles_with_faces(object, 0).map_err(|_| Failed)?;
    let mut out: BTreeMap<FaceId, Vec<Tri>> = BTreeMap::new();
    for (c, &face) in soup.chunks_exact(9).zip(&faces) {
        let at = |k: usize| corner(face, key(Point3::new(c[k], c[k + 1], c[k + 2]))).ok_or(Failed);
        out.entry(face).or_default().push([at(0)?, at(3)?, at(6)?]);
    }
    Ok(out)
}

/// Fresh triangles for the flat polygon `rings` at `p`.
fn retriangulate(p: &[Point3], g: &[Grid], rings: &[Ring]) -> Result<Vec<Tri>, DeformError> {
    let corners: Vec<usize> = rings.concat();
    if rings.len() == 1 && corners.len() == 3 {
        return Ok(vec![[corners[0], corners[1], corners[2]]]);
    }
    let local: BTreeMap<usize, usize> = corners.iter().copied().zip(0..).collect();
    let at: BTreeMap<[u64; 3], usize> = corners.iter().map(|&i| (key(p[i]), i)).collect();
    let positions: Vec<Point3> = corners.iter().map(|&i| p[i]).collect();
    let mut own: Vec<Ring> = rings
        .iter()
        .map(|r| r.iter().map(|i| local[i]).collect())
        .collect();
    let holes = own.split_off(1);
    let object = surface(&positions, &own, &[holes]).ok_or(Failed)?;
    let tris = triangles(&object, |_, k| at.get(&k).copied())?
        .into_values()
        .flatten()
        .collect();
    conform(p, g, rings, tris)
}

/// The boundary of a connected group of triangles as outer ring and holes.
/// `None`: it is not that simple, keep the triangles.
fn traced(g: &[Grid], view: View, tris: &[Tri]) -> Option<Vec<Ring>> {
    let mut next = BTreeMap::new();
    for (a, b) in outline(tris)? {
        if next.insert(a, b).is_some() {
            return None;
        }
    }
    let (mut outer, mut holes) = (Vec::new(), Vec::new());
    while let Some((start, mut at)) = next.pop_first() {
        let mut ring = vec![start];
        while at != start {
            ring.push(at);
            at = next.remove(&at)?;
        }
        if area2(&view.ring(g, &ring)) > 0 {
            outer.push(ring);
        } else {
            holes.push(ring);
        }
    }
    (outer.len() == 1).then(|| {
        outer.append(&mut holes);
        outer
    })
}

/// The solid before and after the move, corner by corner.
struct Shape {
    old: Vec<Point3>,
    new: Vec<Point3>,
    old_grid: Vec<Grid>,
    new_grid: Vec<Grid>,
    moved: Vec<bool>,
}

impl Shape {
    /// A changed face that is still flat: simple, and triangulated anew. Which
    /// way it faces needs no check of its own: a closed surface that does not
    /// meet itself and has a positive volume faces outward everywhere.
    fn flat_piece(&self, from: FaceId, rings: Vec<Ring>) -> Result<Piece, DeformError> {
        if !simple_polygon(&self.new_grid, &rings) {
            return Err(Crossing);
        }
        let tris = retriangulate(&self.new, &self.new_grid, &rings)?;
        Ok(Piece {
            from,
            rings,
            tris,
            changed: true,
        })
    }

    /// A piece of a folded face; a triangle with a moved corner may have lost
    /// its area.
    fn triangle(&self, from: FaceId, t: Tri) -> Result<Piece, DeformError> {
        let rings = vec![t.to_vec()];
        if !simple_polygon(&self.new_grid, &rings) {
            return Err(Crossing);
        }
        Ok(Piece {
            from,
            rings,
            tris: vec![t],
            changed: true,
        })
    }

    /// Cuts the one moved corner off its face, if it is convex and its triangle
    /// is empty, leaving the rest one flat face. `None`: not such a face.
    fn ear(&self, from: FaceId, rings: &[Ring]) -> Result<Option<[Piece; 2]>, DeformError> {
        let mut found = None;
        for (r, ring) in rings.iter().enumerate() {
            for (k, &v) in ring.iter().enumerate() {
                if self.moved[v] && found.replace((r, k)).is_some() {
                    return Ok(None);
                }
            }
        }
        let Some((r, k)) = found else {
            return Ok(None);
        };
        let (ring, n) = (&rings[r], rings[r].len());
        if n <= 3 {
            return Ok(None);
        }
        let tri = [ring[(k + n - 1) % n], ring[k], ring[(k + 1) % n]];
        let view = View::of(newell(&self.old_grid, &rings[0])).ok_or(Failed)?;
        let [a, b, c] = tri.map(|i| view.point(self.old_grid[i]));
        let empty = rings
            .iter()
            .flatten()
            .filter(|i| !tri.contains(i))
            .all(|&i| {
                let q = view.point(self.old_grid[i]);
                orient2(a, b, q) < 0 || orient2(b, c, q) < 0 || orient2(c, a, q) < 0
            });
        if orient2(a, b, c) <= 0 || !empty {
            return Ok(None);
        }
        let mut rest = rings.to_vec();
        rest[r].remove(k);
        if !flat(&self.new, &rest.concat()) {
            return Ok(None);
        }
        Ok(Some([
            self.flat_piece(from, rest)?,
            self.triangle(from, tri)?,
        ]))
    }

    /// Folds a face along the triangles it had before the move: those that
    /// stay put are joined again.
    fn fold(
        &self,
        from: FaceId,
        rings: &[Ring],
        tris: Vec<Tri>,
    ) -> Result<Vec<Piece>, DeformError> {
        let view = View::of(newell(&self.old_grid, &rings[0])).ok_or(Failed)?;
        let (mut single, still): (Vec<Tri>, Vec<Tri>) = tris
            .into_iter()
            .partition(|t| t.iter().any(|&i| self.moved[i]));
        let mut groups: BTreeMap<usize, Vec<Tri>> = BTreeMap::new();
        let ids = joined(still.iter().map(|t| edges_of(t).collect()));
        for (id, t) in ids.into_iter().zip(still) {
            groups.entry(id).or_default().push(t);
        }
        let mut out = Vec::new();
        for group in groups.into_values() {
            match traced(&self.old_grid, view, &group) {
                // Flat already, unless the face was a warped import.
                Some(rings) if flat(&self.new, &rings.concat()) => out.push(Piece {
                    from,
                    rings,
                    tris: group,
                    changed: true,
                }),
                _ => single.extend(group),
            }
        }
        for t in single {
            out.push(self.triangle(from, t)?);
        }
        Ok(out)
    }
}

/// Every directed edge of the faces is run once, and its reverse once.
fn closed(pieces: &[Piece]) -> bool {
    let mut edges = BTreeSet::new();
    let once = pieces
        .iter()
        .flat_map(|p| &p.rings)
        .flat_map(|r| edges_of(r))
        .all(|e| edges.insert(e));
    once && edges.iter().all(|&(a, b)| edges.contains(&(b, a)))
}

/// Segment `p`-`q` and the closed triangle `t` share a point.
fn segment_meets_triangle(g: &[Grid], p: usize, q: usize, t: Tri) -> bool {
    let [a, b, c] = t.map(|i| g[i]);
    let (p, q) = (g[p], g[q]);
    let n = cross(sub(b, a), sub(c, a));
    let (sp, sq) = (dot(n, sub(p, a)).signum(), dot(n, sub(q, a)).signum());
    if sp * sq > 0 {
        return false;
    }
    if sp == 0 && sq == 0 {
        let Some(view) = View::of(n) else {
            // A triangle without area cannot pass `conform` or the ring
            // checks; call it a contact rather than guess.
            return true;
        };
        let t = [a, b, c].map(|x| view.point(x));
        let (p, q) = (view.point(p), view.point(q));
        let inside = |x| (0..3).all(|k| orient2(t[k], t[(k + 1) % 3], x) >= 0);
        return inside(p) || inside(q) || (0..3).any(|k| segments_meet(p, q, t[k], t[(k + 1) % 3]));
    }
    // The line meets the plane once, inside the triangle if it passes every
    // edge on the same side.
    let side = |x, y| dot(cross(sub(q, p), sub(x, p)), sub(y, p)).signum();
    let s = [side(a, b), side(b, c), side(c, a)];
    s.iter().all(|&v| v >= 0) || s.iter().all(|&v| v <= 0)
}

/// Two triangles of the surface meet anywhere but in the corners or the edge
/// they share.
fn triangles_cross(g: &[Grid], a: Tri, b: Tri) -> bool {
    let shared: Vec<usize> = a.iter().copied().filter(|i| b.contains(i)).collect();
    let pairs = [(a, b), (b, a)];
    match shared[..] {
        [] => pairs
            .iter()
            .any(|&(x, y)| edges_of(&x).any(|(p, q)| segment_meets_triangle(g, p, q, y))),
        // Beyond the shared corner they meet only if an opposite edge does.
        [s] => pairs.iter().any(|&(x, y)| {
            edges_of(&x).any(|(p, q)| p != s && q != s && segment_meets_triangle(g, p, q, y))
        }),
        [u, v] => {
            // Planes that differ meet in the shared edge alone. In one plane
            // they overlap when the third corners are on the same side.
            let third = |t: Tri| t.into_iter().find(|&i| i != u && i != v);
            let (Some(x), Some(y)) = (third(a), third(b)) else {
                return true;
            };
            let n = cross(sub(g[v], g[u]), sub(g[x], g[u]));
            if dot(n, sub(g[y], g[u])) != 0 {
                return false;
            }
            let Some(view) = View::of(n) else {
                return true;
            };
            let [u, v, x, y] = [u, v, x, y].map(|i| view.point(g[i]));
            // Zero is a triangle without area: a contact, whichever comes first.
            orient2(u, v, x) * orient2(u, v, y) >= 0
        }
        // The same three corners twice.
        _ => true,
    }
}

/// Some triangle of a changed face meets the surface where it should not.
fn crosses(g: &[Grid], pieces: &[Piece]) -> bool {
    let bounds = |t: Tri| {
        [0, 1, 2].map(|k| {
            let [a, b, c] = t.map(|i| g[i][k]);
            (a.min(b).min(c), a.max(b).max(c))
        })
    };
    // ponytail: every changed triangle against every other, after a box test;
    // a tree over the boxes if a solid with many thousands of faces stalls.
    let all: Vec<_> = pieces
        .iter()
        .flat_map(|p| p.tris.iter().map(move |&t| (t, bounds(t), p.changed)))
        .collect();
    all.iter().enumerate().any(|(i, &(a, x, changed))| {
        changed
            && all.iter().enumerate().any(|(j, &(b, y, other))| {
                // A pair of changed triangles is tested once.
                i != j
                    && !(other && j < i)
                    && (0..3).all(|k| x[k].0 <= y[k].1 && y[k].0 <= x[k].1)
                    && triangles_cross(g, a, b)
            })
    })
}

/// Six times the signed volume.
fn volume6(g: &[Grid], pieces: &[Piece]) -> i128 {
    let from_first = |i: usize| sub(g[i], g[0]);
    pieces
        .iter()
        .flat_map(|p| &p.tris)
        .map(|&[a, b, c]| dot(from_first(a), cross(from_first(b), from_first(c))))
        .sum()
}

/// The corners on the grid. `None`: beyond [`MAX_SPAN`] taken together.
fn on_grid(old: &[Point3], new: &[Point3]) -> Option<(Vec<Grid>, Vec<Grid>)> {
    let mut lo = [i64::MAX; 3];
    let mut hi = [i64::MIN; 3];
    let mut round = |p: &Point3| {
        let mut out = [0; 3];
        for (k, c) in [p.x, p.y, p.z].into_iter().enumerate() {
            let v = (c * GRID_PER_M).round();
            // Far inside `i64`; also false for what is not finite.
            if v.is_nan() || v.abs() > 1e18 {
                return None;
            }
            out[k] = v as i64;
            lo[k] = lo[k].min(out[k]);
            hi[k] = hi[k].max(out[k]);
        }
        Some(out)
    };
    let old = old.iter().map(&mut round).collect::<Option<Vec<_>>>()?;
    let new = new.iter().map(&mut round).collect::<Option<Vec<_>>>()?;
    (0..3)
        .all(|k| i128::from(hi[k]) - i128::from(lo[k]) <= i128::from(MAX_SPAN))
        .then_some((old, new))
}

fn mesh_of(positions: Vec<Point3>, faces: impl IntoIterator<Item = (FaceId, Vec<Ring>)>) -> Mesh {
    let mut out = Mesh {
        positions,
        faces: Vec::new(),
        holes: Vec::new(),
        from: Vec::new(),
    };
    for (from, mut rings) in faces {
        out.from.push(from);
        out.holes.push(rings.split_off(1));
        out.faces.append(&mut rings);
    }
    out
}

/// The solid `object` as plain polygons, nothing changed.
pub(crate) fn mesh_from(object: &Object) -> Result<Mesh, DeformError> {
    let index: BTreeMap<VertexId, usize> = object.vertices().keys().zip(0..).collect();
    let ring = |l| -> Ring {
        object
            .loop_half_edges(l)
            .map(|h| index[&object.half_edges()[h].origin])
            .collect()
    };
    let faces = object.faces().iter().map(|(id, f)| {
        let loops = std::iter::once(f.outer_loop).chain(f.inner_loops.iter().copied());
        (id, loops.map(ring).collect())
    });
    let positions = object.vertices().values().map(|v| v.position).collect();
    let mesh = mesh_of(positions, faces);
    if mesh.faces.is_empty() {
        return Err(Failed);
    }
    Ok(mesh)
}

/// The outer ring of each face of `mesh`, then its holes.
fn rings_of(mesh: &Mesh) -> impl Iterator<Item = Vec<Ring>> + '_ {
    mesh.faces.iter().zip(&mesh.holes).map(|(outer, holes)| {
        std::iter::once(outer)
            .chain(holes)
            .cloned()
            .collect::<Vec<_>>()
    })
}

/// ponytail: one shell only. A void or a second lump would also need the
/// nesting of the shells checked.
fn one_shell(mesh: &Mesh) -> Result<(), DeformError> {
    let shell =
        joined(rings_of(mesh).map(|rings| rings.iter().flat_map(|r| edges_of(r)).collect()));
    if mesh.faces.is_empty()
        || mesh.positions.len() > MAX_CORNERS
        || shell.iter().any(|&s| s != shell[0])
    {
        return Err(Failed);
    }
    Ok(())
}

/// Closed, not meeting itself where it should not, and facing outward.
fn sound(g: &[Grid], pieces: &[Piece]) -> Result<(), DeformError> {
    if !closed(pieces) {
        return Err(Failed);
    }
    // ponytail: a solid already pinched at a point or an edge cannot have the
    // pinched faces moved: telling an old contact from a new one would hide a
    // real crossing.
    if crosses(g, pieces) || volume6(g, pieces) <= 0 {
        return Err(Crossing);
    }
    Ok(())
}

/// The triangles of each face of `mesh`, every one of them counted as changed.
fn pieces_of(mesh: &Mesh) -> Result<(Vec<Grid>, Vec<Piece>), DeformError> {
    one_shell(mesh)?;
    let (grid, _) = on_grid(&mesh.positions, &[]).ok_or(Failed)?;
    let pieces = rings_of(mesh)
        .zip(&mesh.from)
        .map(|(rings, &from)| {
            if !simple_polygon(&grid, &rings) {
                return Err(Crossing);
            }
            let tris = retriangulate(&mesh.positions, &grid, &rings)?;
            Ok(Piece {
                from,
                rings,
                tris,
                changed: true,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok((grid, pieces))
}

/// The corner triangles that cover each face of `mesh`, in face order.
pub(crate) fn face_triangles(mesh: &Mesh) -> Result<Vec<Vec<[usize; 3]>>, DeformError> {
    Ok(pieces_of(mesh)?.1.into_iter().map(|p| p.tris).collect())
}

/// `mesh` is one closed shell of positive volume that does not meet itself.
pub(crate) fn check(mesh: &Mesh) -> Result<(), DeformError> {
    let (grid, pieces) = pieces_of(mesh)?;
    sound(&grid, &pieces)
}

/// Moves the corners `moved` of the closed solid `object` by `delta`. A face
/// that stops being flat is folded; a result that crosses, touches or collapses
/// onto itself is refused.
pub(crate) fn deform(
    object: &Object,
    moved: &BTreeSet<VertexId>,
    delta: Vec3,
) -> Result<Mesh, DeformError> {
    let step = [delta.x, delta.y, delta.z];
    if !step.iter().all(|c| c.is_finite())
        || moved.is_empty()
        || !moved.iter().all(|&v| object.vertices().contains_key(v))
    {
        return Err(Failed);
    }
    let mesh = mesh_from(object)?;
    if step.iter().all(|c| c.abs() <= 0.0) {
        return Ok(mesh);
    }

    let moved: Vec<bool> = object
        .vertices()
        .keys()
        .map(|v| moved.contains(&v))
        .collect();
    let old = mesh.positions.clone();
    let new: Vec<Point3> = old
        .iter()
        .zip(&moved)
        .map(|(&p, &m)| if m { p + delta } else { p })
        .collect();
    // ponytail: every moved corner against every corner; sort along one axis
    // if a move of thousands of corners stalls.
    let near = |i: usize| {
        new.iter()
            .enumerate()
            .any(|(j, &q)| j != i && (new[i] - q).length() < kernel::tol::IMPORT_PLANE_DIST)
    };
    if (0..new.len()).any(|i| moved[i] && near(i)) {
        return Err(Collapsed);
    }

    one_shell(&mesh)?;
    let faces: Vec<(FaceId, Vec<Ring>)> = mesh.from.iter().copied().zip(rings_of(&mesh)).collect();

    let (old_grid, new_grid) = on_grid(&old, &new).ok_or(Failed)?;
    let shape = Shape {
        old,
        new,
        old_grid,
        new_grid,
        moved,
    };
    let at: BTreeMap<(FaceId, [u64; 3]), usize> = faces
        .iter()
        .flat_map(|(id, rings)| {
            let old = &shape.old;
            rings
                .iter()
                .flatten()
                .map(move |&i| ((*id, key(old[i])), i))
        })
        .collect();
    let mut before = triangles(object, |f, k| at.get(&(f, k)).copied())?;

    let mut pieces = Vec::new();
    for (id, rings) in &faces {
        let id = *id;
        let corners = rings.concat();
        let count = corners.iter().filter(|&&i| shape.moved[i]).count();
        let tris = before.remove(&id).ok_or(Failed)?;
        if count == corners.len() {
            // Carried along whole: the shape is what it was, but the grid may
            // round it otherwise.
            let tris = conform(&shape.new, &shape.new_grid, rings, tris)?;
            pieces.push(Piece {
                from: id,
                rings: rings.clone(),
                tris,
                changed: true,
            });
            continue;
        }
        let tris = || conform(&shape.old, &shape.old_grid, rings, tris);
        if count == 0 {
            pieces.push(Piece {
                from: id,
                rings: rings.clone(),
                tris: tris()?,
                changed: false,
            });
        } else if flat(&shape.new, &corners) {
            pieces.push(shape.flat_piece(id, rings.clone())?);
        } else if let Some(cut) = shape.ear(id, rings)? {
            pieces.extend(cut);
        } else {
            pieces.extend(shape.fold(id, rings, tris()?)?);
        }
    }
    // Two faces may have folded along the same diagonal, which `closed` sees.
    sound(&shape.new_grid, &pieces)?;
    Ok(mesh_of(
        shape.new,
        pieces.into_iter().map(|p| (p.from, p.rings)),
    ))
}

/// The kernel object of `faces` and their `holes`, open or closed, built the way
/// an import builds it (the only public way to a face with holes). `None`: the
/// kernel refused the mesh.
pub(crate) fn surface(
    positions: &[Point3],
    faces: &[Vec<usize>],
    holes: &[Vec<Vec<usize>>],
) -> Option<Object> {
    let n = faces.len();
    let recipe = MeshRecipe {
        name: String::new(),
        positions: positions.to_vec(),
        faces: faces.to_vec(),
        face_materials: vec![NO_MATERIAL; n],
        face_uv_frames: vec![None; n],
        face_holes: holes.to_vec(),
        base_material: NO_MATERIAL,
        tags: Vec::new(),
        extra: MeshExtra {
            key: Some(0),
            ..MeshExtra::default()
        },
    };
    let scene = ImportScene {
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
    let mut doc = Document::new();
    let (report, _) = doc.ingest(scene, Vec::new()).ok()?;
    match report.keys.get(&0)?.first()? {
        NodeId::Object(id) => doc.object(*id).cloned(),
        _ => None,
    }
}
