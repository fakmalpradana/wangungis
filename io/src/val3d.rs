//! Quick geometry check of one solid shell, in the spirit of val3dity: same error
//! codes, same hierarchy, exact integer predicates. See `io/SPEC.md`. It is a fast
//! subset: the CI run of the real val3dity on exported samples catches the rest.

use std::collections::{BTreeMap, BTreeSet};

/// val3dity's limit for a point's distance to its polygon's fitted plane (m).
const PLANAR_TOL_M: f64 = 0.01;

/// A problem found: a val3dity error code and the face (index into the input) it
/// is about, when one face is to blame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Issue {
    pub code: u16,
    pub face: Option<usize>,
}

fn issue(code: u16, face: Option<usize>) -> Issue {
    Issue { code, face }
}

pub(crate) fn sub(a: [i64; 3], b: [i64; 3]) -> [i128; 3] {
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
pub(crate) fn normal(r: &[[i64; 3]]) -> [i128; 3] {
    let mut n = [0i128; 3];
    for k in 0..r.len() {
        let c = cross(sub(r[k], r[0]), sub(r[(k + 1) % r.len()], r[0]));
        for (s, v) in n.iter_mut().zip(c) {
            *s += v;
        }
    }
    n
}

/// Six times the signed volume, exact. Hole rings run the other way and so
/// subtract. Relative to the first vertex, so only the solid's size matters:
/// products stay in `i128` up to about 1e12 grid units across.
pub(crate) fn volume6(faces: &[Vec<Vec<[i64; 3]>>]) -> i128 {
    let Some(&origin) = faces
        .first()
        .and_then(|f| f.first())
        .and_then(|r| r.first())
    else {
        return 0;
    };
    let mut v = 0;
    for ring in faces.iter().flatten().filter(|r| r.len() >= 3) {
        let p0 = sub(ring[0], origin);
        for k in 1..ring.len() - 1 {
            let (a, b) = (sub(ring[k], origin), sub(ring[k + 1], origin));
            let c = cross(a, b);
            v += p0[0] * c[0] + p0[1] * c[1] + p0[2] * c[2];
        }
    }
    v
}

/// Widest extent (grid units, per axis) [`check`] accepts: with it every product
/// in the exact predicates and the volume fits in `i128`, so nothing wraps.
pub const MAX_SPAN: i64 = 1 << 32;
/// Most vertices [`check`] accepts, so the sums of those products fit too.
pub const MAX_VERTICES: usize = 1 << 24;

/// The solid is beyond [`MAX_SPAN`] or [`MAX_VERTICES`]: nothing was checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooLarge;

/// `faces` is within [`MAX_SPAN`] and [`MAX_VERTICES`].
pub fn within_limits(faces: &[Vec<Vec<[i64; 3]>>]) -> bool {
    let mut lo = [i64::MAX; 3];
    let mut hi = [i64::MIN; 3];
    let mut n = 0usize;
    for p in faces.iter().flatten().flatten() {
        n += 1;
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    n <= MAX_VERTICES
        && (0..3).all(|k| n == 0 || i128::from(hi[k]) - i128::from(lo[k]) <= i128::from(MAX_SPAN))
}

/// Checks one solid shell: faces, each as outer ring then holes, of integer grid
/// vertices (`scale` metres per unit). Ring and polygon errors (1xx, 2xx) hide
/// shell errors (3xx), as in val3dity. `Ok` with no issue: nothing found. `Err`: too large to
/// check exactly (see [`MAX_SPAN`]); no code is guessed then.
pub fn check(faces: &[Vec<Vec<[i64; 3]>>], scale: f64) -> Result<Vec<Issue>, TooLarge> {
    if !within_limits(faces) {
        return Err(TooLarge);
    }
    let mut out = Vec::new();
    for (f, rings) in faces.iter().enumerate() {
        let before = out.len();
        if rings.is_empty() {
            out.push(issue(101, Some(f)));
        }
        for ring in rings {
            ring_issues(ring, f, &mut out);
        }
        if out.len() == before {
            polygon_issues(rings, f, scale, &mut out);
        }
    }
    if out.is_empty() {
        shell_issues(faces, &mut out);
    }
    Ok(out)
}

fn ring_issues(ring: &[[i64; 3]], f: usize, out: &mut Vec<Issue>) {
    let n = ring.len();
    if ring.iter().collect::<BTreeSet<_>>().len() < 3 {
        out.push(issue(101, Some(f)));
        return;
    }
    if (0..n).any(|i| ring[i] == ring[(i + 1) % n]) {
        out.push(issue(102, Some(f)));
    }
    let mut r = ring.to_vec();
    r.dedup();
    while r.first() == r.last() {
        r.pop();
    }
    if self_intersects(&r) {
        out.push(issue(104, Some(f)));
    }
}

/// The two axes left once the dominant axis of `n` is dropped, and that axis.
fn plane_axes(n: [i128; 3]) -> (usize, usize, usize) {
    let a = (0..3).max_by_key(|&k| n[k].abs()).unwrap_or(2);
    ((a + 1) % 3, (a + 2) % 3, a)
}

fn orient(a: [i128; 2], b: [i128; 2], c: [i128; 2]) -> i128 {
    ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).signum()
}

/// `c`, collinear with `a`-`b`, lies between them (ends included).
fn within(a: [i128; 2], b: [i128; 2], c: [i128; 2]) -> bool {
    (0..2).all(|k| a[k].min(b[k]) <= c[k] && c[k] <= a[k].max(b[k]))
}

/// Segments share a point: crossing, T-touch, or collinear overlap.
fn seg_hit(a: [i128; 2], b: [i128; 2], c: [i128; 2], d: [i128; 2]) -> bool {
    let (o1, o2, o3, o4) = (
        orient(a, b, c),
        orient(a, b, d),
        orient(c, d, a),
        orient(c, d, b),
    );
    (o1 * o2 < 0 && o3 * o4 < 0)
        || (o1 == 0 && within(a, b, c))
        || (o2 == 0 && within(a, b, d))
        || (o3 == 0 && within(c, d, a))
        || (o4 == 0 && within(c, d, b))
}

/// A ring (no consecutive repeats) that touches or crosses itself.
fn self_intersects(r: &[[i64; 3]]) -> bool {
    let nrm = normal(r);
    if r.iter().collect::<BTreeSet<_>>().len() != r.len() || nrm == [0; 3] {
        return true;
    }
    let (u, v, _) = plane_axes(nrm);
    // A step along the dropped axis (a ring a few mm off flat) is no edge in the
    // projection: collapse it, or its neighbours would seem to touch.
    let mut q: Vec<[i128; 2]> = r
        .iter()
        .map(|p| [i128::from(p[u]), i128::from(p[v])])
        .collect();
    q.dedup();
    while q.len() > 1 && q.first() == q.last() {
        q.pop();
    }
    let n = q.len();
    for i in 0..n {
        let (a, b, c) = (q[i], q[(i + 1) % n], q[(i + 2) % n]);
        // A spike: the next edge doubles back along this one.
        let dot = (b[0] - a[0]) * (c[0] - b[0]) + (b[1] - a[1]) * (c[1] - b[1]);
        if orient(a, b, c) == 0 && dot < 0 {
            return true;
        }
        for j in i + 2..n {
            if !(i == 0 && j == n - 1) && seg_hit(a, b, q[j], q[(j + 1) % n]) {
                return true;
            }
        }
    }
    false
}

/// Where `p` is against the 2D `ring`: -1 outside, 0 on it, 1 inside.
fn locate(p: [i128; 2], ring: &[[i128; 2]]) -> i32 {
    let mut inside = false;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        let o = orient(a, b, p);
        if o == 0 && within(a, b, p) {
            return 0;
        }
        if (a[1] > p[1]) != (b[1] > p[1]) && (o > 0) == (b[1] > a[1]) {
            inside = !inside;
        }
    }
    if inside { 1 } else { -1 }
}

/// The nearest vertex of the ring from `k` in direction `step` (1 or -1) that is
/// not at `k`'s own 2D point: a step along the dropped axis projects to nothing.
/// `None`: the whole ring projects to one point.
fn distinct_neighbour(r: &[[i128; 2]], k: usize, step: usize) -> Option<[i128; 2]> {
    (1..r.len())
        .map(|d| r[(k + d * step) % r.len()])
        .find(|&p| p != r[k])
}

/// Midpoints, doubled, of the pieces of edge `a`-`b` once cut at the vertices of
/// `ring` that lie on it: a piece may run through open air between them.
fn piece_midpoints(a: [i128; 2], b: [i128; 2], ring: &[[i128; 2]]) -> Vec<[i128; 2]> {
    let along = |w: [i128; 2]| (w[0] - a[0]) * (b[0] - a[0]) + (w[1] - a[1]) * (b[1] - a[1]);
    let mut cuts: Vec<[i128; 2]> = ring
        .iter()
        .copied()
        .filter(|&w| w != a && w != b && orient(a, b, w) == 0 && within(a, b, w))
        .collect();
    cuts.push(a);
    cuts.push(b);
    cuts.sort_by_key(|&w| along(w));
    cuts.windows(2)
        .map(|w| [w[0][0] + w[1][0], w[0][1] + w[1][1]])
        .collect()
}

/// Two edges cross, or lie along each other for more than a point. A single
/// shared point (a touch) is allowed between rings of one face.
fn seg_cross(a: [i128; 2], b: [i128; 2], c: [i128; 2], d: [i128; 2]) -> bool {
    let (o1, o2, o3, o4) = (
        orient(a, b, c),
        orient(a, b, d),
        orient(c, d, a),
        orient(c, d, b),
    );
    if o1 * o2 < 0 && o3 * o4 < 0 {
        return true;
    }
    if o1 == 0 && o2 == 0 {
        let k = usize::from(a[0] == b[0]);
        return a[k].min(b[k]).max(c[k].min(d[k])) < a[k].max(b[k]).min(c[k].max(d[k]));
    }
    false
}

/// Sign of the dot product of two exact normals; the sign from `f64` when the
/// exact product would overflow (it is then far from zero).
fn dot_sign(a: [i128; 3], b: [i128; 3]) -> i32 {
    let exact = (0..3).try_fold(0i128, |s, k| s.checked_add(a[k].checked_mul(b[k])?));
    match exact {
        Some(d) => d.signum() as i32,
        None => {
            let d: f64 = (0..3).map(|k| a[k] as f64 * b[k] as f64).sum();
            if d > 0.0 {
                1
            } else if d < 0.0 {
                -1
            } else {
                0
            }
        }
    }
}

fn polygon_issues(rings: &[Vec<[i64; 3]>], f: usize, scale: f64, out: &mut Vec<Issue>) {
    let n = normal(&rings[0]);
    let (u, v, _) = plane_axes(n);
    let q = |p: &[i64; 3]| [i128::from(p[u]), i128::from(p[v])];
    let q2: Vec<Vec<[i128; 2]>> = rings.iter().map(|r| r.iter().map(&q).collect()).collect();
    // Everything doubled too, so a piece's midpoint is a whole number.
    let d2: Vec<Vec<[i128; 2]>> = q2
        .iter()
        .map(|r| r.iter().map(|p| p.map(|c| 2 * c)).collect())
        .collect();
    let edge = |r: &[[i128; 2]], e: usize| (r[e], r[(e + 1) % r.len()]);
    let hit = |i: usize, j: usize| {
        (0..q2[i].len()).any(|e| {
            let (a, b) = edge(&q2[i], e);
            (0..q2[j].len()).any(|g| {
                let (c, d) = edge(&q2[j], g);
                seg_cross(a, b, c, d)
            })
        })
    };
    // Each hole against every other ring R: its vertices, and the midpoints of its
    // edges cut at R's vertices, are each inside R, on it, or outside. Both inside
    // and outside: the hole crosses R (201). Only outside or on, with something
    // outside, against the outline: 206. Only inside or on, with something inside,
    // against another hole: 207.
    let mut crossing = (0..rings.len()).any(|i| (i + 1..rings.len()).any(|j| hit(i, j)));
    let (mut outside, mut nested) = (false, false);
    for j in 1..rings.len() {
        for r in (0..rings.len()).filter(|&r| r != j) {
            let mut seen = [false; 3];
            let mut note = |l: i32| seen[(l + 1) as usize] = true;
            for &p in &q2[j] {
                note(locate(p.map(|c| 2 * c), &d2[r]));
            }
            for e in 0..q2[j].len() {
                let (a, b) = edge(&q2[j], e);
                for m in piece_midpoints(a, b, &q2[r]) {
                    note(locate(m, &d2[r]));
                }
            }
            if seen[0] && seen[2] {
                crossing = true;
            } else if r == 0 {
                outside |= seen[0];
            } else {
                nested |= seen[2];
            }
        }
    }
    // The same edge in two rings of the face, whatever its projection.
    let mut owner: BTreeMap<([i64; 3], [i64; 3]), usize> = BTreeMap::new();
    for (r, ring) in rings.iter().enumerate() {
        for e in 0..ring.len() {
            let (a, b) = (ring[e], ring[(e + 1) % ring.len()]);
            if owner
                .insert((a.min(b), a.max(b)), r)
                .is_some_and(|o| o != r)
            {
                crossing = true;
            }
        }
    }
    if crossing {
        out.push(issue(201, Some(f)));
    } else {
        // Rings that cross make "outside" and "nested" ambiguous: val3dity reports
        // the 201 alone.
        if nested {
            out.push(issue(207, Some(f)));
        }
        if outside {
            out.push(issue(206, Some(f)));
        }
    }
    let pts: Vec<[i64; 3]> = rings.iter().flatten().copied().collect();
    if max_plane_distance(&pts) * scale > PLANAR_TOL_M {
        out.push(issue(203, Some(f)));
    }
    for hole in rings.iter().skip(1) {
        if dot_sign(n, normal(hole)) > 0 {
            out.push(issue(208, Some(f)));
        }
    }
}

/// Largest distance (grid units) of a point to the least-squares plane through
/// all of them: the plane's normal is the covariance's smallest eigenvector.
fn max_plane_distance(pts: &[[i64; 3]]) -> f64 {
    let rel: Vec<[f64; 3]> = pts
        .iter()
        .map(|&p| sub(p, pts[0]).map(|c| c as f64))
        .collect();
    let k = rel.len() as f64;
    let mean = [0, 1, 2].map(|i| rel.iter().map(|p| p[i]).sum::<f64>() / k);
    let mut cov = [[0.0; 3]; 3];
    for p in &rel {
        for (i, row) in cov.iter_mut().enumerate() {
            for (j, c) in row.iter_mut().enumerate() {
                *c += (p[i] - mean[i]) * (p[j] - mean[j]);
            }
        }
    }
    let n = smallest_axis(cov);
    rel.iter()
        .map(|p| (0..3).map(|i| (p[i] - mean[i]) * n[i]).sum::<f64>().abs())
        .fold(0.0, f64::max)
}

/// Unit eigenvector of the smallest eigenvalue of a symmetric 3x3 (Jacobi).
fn smallest_axis(mut a: [[f64; 3]; 3]) -> [f64; 3] {
    let mut e = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let size: f64 = (0..3).map(|i| a[i][i].abs()).sum();
    for _ in 0..60 {
        let (p, q) = [(0, 1), (0, 2), (1, 2)]
            .into_iter()
            .max_by(|&(i, j), &(k, l)| a[i][j].abs().total_cmp(&a[k][l].abs()))
            .unwrap_or((0, 1));
        if a[p][q].abs() <= 1e-15 * size {
            break;
        }
        let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
        let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
        let c = 1.0 / (t * t + 1.0).sqrt();
        let s = t * c;
        for m in [&mut a, &mut e] {
            for row in m.iter_mut() {
                let (x, y) = (row[p], row[q]);
                row[p] = c * x - s * y;
                row[q] = s * x + c * y;
            }
        }
        let (rp, rq) = (a[p], a[q]);
        for (k, (&x, &y)) in rp.iter().zip(&rq).enumerate() {
            a[p][k] = c * x - s * y;
            a[q][k] = s * x + c * y;
        }
    }
    let i = (0..3)
        .min_by(|&i, &j| a[i][i].total_cmp(&a[j][j]))
        .unwrap_or(0);
    [e[0][i], e[1][i], e[2][i]]
}

fn find(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}

fn union(parent: &mut [usize], a: usize, b: usize) {
    let (a, b) = (find(parent, a), find(parent, b));
    parent[a] = b;
}

/// Shell errors, with ring and polygon errors out of the way. One issue per
/// code, stopping at the first code in the order 301, 302, 303, 305, 307; 307
/// names every face on a wrongly turned edge. Nothing here depends on hash order.
fn shell_issues(faces: &[Vec<Vec<[i64; 3]>>], out: &mut Vec<Issue>) {
    type Vertex = [i64; 3];
    if faces.len() < 4 {
        out.push(issue(301, None));
        return;
    }
    // Face, ring in it, edge (from vertex k to k + 1) and whether it runs low to high.
    type Use = (usize, usize, usize, bool);
    // A corner: vertex `i` of ring `r` of face `f`.
    type Corner = (Vertex, usize, usize, usize);
    let mut edges: BTreeMap<(Vertex, Vertex), Vec<Use>> = BTreeMap::new();
    // One fan node per face sector at a vertex, named by the corner whose outgoing
    // edge starts it (counter-clockwise, seen from the face's front).
    let mut fan: BTreeMap<Corner, usize> = BTreeMap::new();
    let mut corners: BTreeMap<(Vertex, usize), Vec<(usize, usize)>> = BTreeMap::new();
    for (f, rings) in faces.iter().enumerate() {
        for (r, ring) in rings.iter().enumerate() {
            for i in 0..ring.len() {
                let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                let (key, forward) = if a < b {
                    ((a, b), true)
                } else {
                    ((b, a), false)
                };
                edges.entry(key).or_default().push((f, r, i, forward));
                let next = fan.len();
                fan.entry((a, f, r, i)).or_insert(next);
                corners.entry((a, f)).or_default().push((r, i));
            }
        }
    }
    if edges.values().any(|u| u.len() == 1) {
        out.push(issue(302, None));
        return;
    }
    // Where a vertex occurs in several rings of one face (a hole touching the
    // outline), that face has several sectors there: each outgoing edge pairs with
    // the next edge counter-clockwise, which must be an incoming one. The incoming
    // edge's corner then belongs to the sector of that outgoing edge.
    let mut sector_of_in: BTreeMap<Corner, Corner> = BTreeMap::new();
    for (&(v, f), cs) in corners.iter().filter(|(_, c)| c.len() > 1) {
        let n = normal(&faces[f][0]);
        let (u, w, a) = plane_axes(n);
        let sign = n[a].signum();
        let pt = |p: Vertex| [i128::from(p[u]) * sign, i128::from(p[w])];
        let at = pt(v);
        let mut rays: Vec<([i128; 2], bool, Corner)> = Vec::new();
        for &(r, i) in cs {
            let proj: Vec<[i128; 2]> = faces[f][r].iter().map(|&p| pt(p)).collect();
            // A neighbour at the vertex's own 2D point (a step along the dropped
            // axis) gives no direction: the next one that differs does.
            for (forward, step) in [(true, 1), (false, proj.len() - 1)] {
                if let Some(p) = distinct_neighbour(&proj, i, step) {
                    rays.push(([p[0] - at[0], p[1] - at[1]], forward, (v, f, r, i)));
                }
            }
        }
        let half = |d: [i128; 2]| i32::from(d[1] < 0 || (d[1] == 0 && d[0] < 0));
        rays.sort_by(|x, y| {
            half(x.0).cmp(&half(y.0)).then_with(|| {
                let c = x.0[0] * y.0[1] - x.0[1] * y.0[0];
                0.cmp(&c)
            })
        });
        for p in 0..rays.len() {
            let next = &rays[(p + 1) % rays.len()];
            if rays[p].1 && !next.1 {
                sector_of_in.insert(next.2, rays[p].2);
            }
        }
    }
    // The fan node of edge use `u` at its end `v`.
    let node = |v: Vertex, u: &Use| {
        let (f, r, k, _) = *u;
        let ring = &faces[f][r];
        let c = if ring[k] == v {
            (v, f, r, k)
        } else {
            let c = (v, f, r, (k + 1) % ring.len());
            sector_of_in.get(&c).copied().unwrap_or(c)
        };
        fan[&c]
    };
    // Faces joined by shared edges; and, per vertex, the sectors joined around it.
    let mut faces_dsu: Vec<usize> = (0..faces.len()).collect();
    let mut fan_dsu: Vec<usize> = (0..fan.len()).collect();
    let mut over: Option<usize> = None;
    for (&(a, b), uses) in &edges {
        if uses.len() > 2 {
            let m = uses.iter().map(|u| u.0).min();
            over = over.into_iter().chain(m).min();
        }
        for u in &uses[1..] {
            union(&mut faces_dsu, uses[0].0, u.0);
            for v in [a, b] {
                union(&mut fan_dsu, node(v, &uses[0]), node(v, u));
            }
        }
    }
    // Per vertex: how many separate fans, and the lowest face index among them.
    let mut per_vertex: BTreeMap<Vertex, (BTreeSet<usize>, usize)> = BTreeMap::new();
    for (&(v, f, _, _), &n) in &fan {
        let r = find(&mut fan_dsu, n);
        let e = per_vertex.entry(v).or_insert((BTreeSet::new(), f));
        e.0.insert(r);
    }
    let pinched = per_vertex
        .values()
        .filter(|(roots, _)| roots.len() > 1)
        .map(|(_, f)| *f)
        .min();
    if over.is_some() || pinched.is_some() {
        let face = over.into_iter().chain(pinched).min();
        out.push(issue(303, face));
        return;
    }
    let first = find(&mut faces_dsu, 0);
    if (1..faces.len()).any(|f| find(&mut faces_dsu, f) != first) {
        out.push(issue(305, None));
        return;
    }
    let turned: BTreeSet<usize> = edges
        .values()
        .filter(|u| u[0].3 == u[1].3)
        .flat_map(|u| [u[0].0, u[1].0])
        .collect();
    out.extend(turned.into_iter().map(|f| issue(307, Some(f))));
    if out.is_empty() && volume6(faces) <= 0 {
        out.push(issue(307, None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Solid = Vec<Vec<Vec<[i64; 3]>>>;
    const S: i64 = 10_000;

    /// A cube of side `S` at `o`, faces outward.
    fn cube(o: [i64; 3]) -> Solid {
        let v = |x: i64, y: i64, z: i64| [o[0] + x * S, o[1] + y * S, o[2] + z * S];
        let p = [
            v(0, 0, 0),
            v(1, 0, 0),
            v(1, 1, 0),
            v(0, 1, 0),
            v(0, 0, 1),
            v(1, 0, 1),
            v(1, 1, 1),
            v(0, 1, 1),
        ];
        [
            [0, 3, 2, 1],
            [4, 5, 6, 7],
            [0, 1, 5, 4],
            [1, 2, 6, 5],
            [2, 3, 7, 6],
            [3, 0, 4, 7],
        ]
        .iter()
        .map(|f| vec![f.iter().map(|&i| p[i]).collect()])
        .collect()
    }

    fn codes(s: &Solid) -> Vec<u16> {
        check(s, 0.001).unwrap().iter().map(|i| i.code).collect()
    }

    /// Cube whose top face (index 1) has these z offsets in mm at its corners.
    fn bent_top(dz: [i64; 4]) -> Solid {
        let mut c = cube([0; 3]);
        // The side faces keep their planes: only z moves, and sides hold x or y fixed.
        for f in &mut c {
            for p in f.iter_mut().flatten() {
                if p[2] == S {
                    let k = match (p[0], p[1]) {
                        (0, 0) => 0,
                        (S, 0) => 1,
                        (S, S) => 2,
                        _ => 3,
                    };
                    p[2] += dz[k];
                }
            }
        }
        c
    }

    #[test]
    fn a_valid_cube_has_no_issue() {
        assert_eq!(codes(&cube([0; 3])), Vec::<u16>::new());
    }

    #[test]
    fn a_big_coordinate_cube_does_not_overflow() {
        let big = 600_000_000;
        assert_eq!(codes(&cube([big, big, big])), Vec::<u16>::new());
        let mut flipped = cube([big, big, big]);
        flipped.iter_mut().for_each(|f| f[0].reverse());
        assert_eq!(codes(&flipped), vec![307]);
    }

    #[test]
    fn a_ring_of_two_points_is_101_and_hides_shell_errors() {
        let mut c = cube([0; 3]);
        c[1][0].truncate(2);
        c.pop();
        assert_eq!(codes(&c), vec![101]);
    }

    #[test]
    fn a_repeated_point_is_102() {
        let mut c = cube([0; 3]);
        let p = c[1][0][1];
        c[1][0].insert(1, p);
        assert_eq!(codes(&c), vec![102]);
        // The closing point repeated.
        let mut c = cube([0; 3]);
        let p = c[1][0][0];
        c[1][0].push(p);
        assert_eq!(codes(&c), vec![102]);
    }

    #[test]
    fn a_bow_tie_is_104() {
        let mut c = cube([0; 3]);
        c[1][0].swap(1, 2);
        assert_eq!(codes(&c), vec![104]);
    }

    #[test]
    fn a_vertex_used_twice_in_a_ring_is_104() {
        // A figure eight: the top face pinched at its corner (S, S).
        let mut c = cube([0; 3]);
        let (a, b, d, e) = (c[1][0][0], c[1][0][1], c[1][0][2], c[1][0][3]);
        let m = [S / 2, S / 2, S];
        c[1][0] = vec![a, b, d, m, e, m];
        assert!(codes(&c).contains(&104));
    }

    #[test]
    fn a_t_touch_a_collinear_overlap_and_a_spike_are_104() {
        let top = |ring: Vec<[i64; 3]>| {
            let mut c = cube([0; 3]);
            c[1][0] = ring;
            codes(&c)
        };
        // A vertex (S/2, 0) on the interior of the non-adjacent edge A-B: distinct
        // vertices, so only the segment test can see it.
        let t = vec![[0, 0, S], [S, 0, S], [S, S, S], [S / 2, 0, S], [0, S, S]];
        assert!(top(t).contains(&104), "T-touch");
        // D-E lies along A-B, two edges apart.
        let o = vec![
            [0, 0, S],
            [S, 0, S],
            [S, S, S],
            [3 * S / 4, 0, S],
            [S / 4, 0, S],
            [0, S, S],
        ];
        assert!(top(o).contains(&104), "collinear overlap");
        let sp = vec![[0, 0, S], [2 * S, 0, S], [S, 0, S], [S, S, S], [0, S, S]];
        assert!(top(sp).contains(&104), "back along the first edge");
    }

    #[test]
    fn planarity_limit_is_one_centimetre() {
        assert_eq!(codes(&bent_top([15, -15, 15, -15])), vec![203]);
        assert_eq!(codes(&bent_top([5, -5, 5, -5])), Vec::<u16>::new());
        assert_eq!(codes(&bent_top([0, 0, 0, 40])), vec![203]);
        assert_eq!(codes(&bent_top([0, 0, 0, 39])), Vec::<u16>::new());
    }

    fn square(x: i64, y: i64, w: i64) -> Vec<[i64; 3]> {
        vec![[x, y, S], [x + w, y, S], [x + w, y + w, S], [x, y + w, S]]
    }

    #[test]
    fn a_hole_outside_is_206_and_one_turning_the_same_way_is_208() {
        let mut c = cube([0; 3]);
        let mut outside = square(2 * S, 2 * S, 1000);
        outside.reverse();
        c[1].push(outside);
        assert_eq!(codes(&c), vec![206]);
        let mut c = cube([0; 3]);
        c[1].push(square(2000, 2000, 1000));
        assert_eq!(codes(&c), vec![208]);
        // A proper hole is no ring error (the shell is then open at its rim: 302 is
        // not reported since the hole edges are open too, so only check ring level).
        let mut c = cube([0; 3]);
        let mut hole = square(2000, 2000, 1000);
        hole.reverse();
        c[1].push(hole);
        assert!(!codes(&c).iter().any(|&k| k < 300));
    }

    #[test]
    fn too_few_faces_and_open_shells() {
        let mut c = cube([0; 3]);
        c.truncate(3);
        assert!(codes(&c).contains(&301));
        let mut c = cube([0; 3]);
        c.pop();
        assert_eq!(codes(&c), vec![302]);
    }

    #[test]
    fn two_cubes_on_an_edge_are_303_and_apart_305() {
        let mut both = cube([0; 3]);
        both.extend(cube([S, S, 0]));
        assert_eq!(codes(&both), vec![303]);
        let mut apart = cube([0; 3]);
        apart.extend(cube([5 * S, 0, 0]));
        assert_eq!(codes(&apart), vec![305]);
    }

    #[test]
    fn a_turned_face_and_an_inside_out_solid_are_307() {
        let mut c = cube([0; 3]);
        c[1][0].reverse();
        let got = check(&c, 0.001).unwrap();
        assert!(got.iter().all(|i| i.code == 307 && i.face.is_some()));
        assert!(got.iter().any(|i| i.face == Some(1)));
        let mut inside_out = cube([0; 3]);
        inside_out.iter_mut().for_each(|f| f[0].reverse());
        assert!(codes(&inside_out).contains(&307));
    }

    #[test]
    fn polygon_errors_hide_shell_errors() {
        let mut c = cube([0; 3]);
        c[1][0].swap(1, 2);
        c.pop();
        assert_eq!(codes(&c), vec![104]);
    }

    #[test]
    fn an_empty_or_tiny_shell_is_301_not_a_panic() {
        assert_eq!(check(&[], 0.001), Ok(vec![issue(301, None)]));
        let mut c = cube([0; 3]);
        c.truncate(3);
        assert_eq!(codes(&c), vec![301]);
    }

    #[test]
    fn two_cubes_touching_at_a_vertex_are_303_alone() {
        let mut both = cube([0; 3]);
        both.extend(cube([S, S, S]));
        assert_eq!(codes(&both), vec![303]);
    }

    #[test]
    fn the_reported_face_does_not_depend_on_hash_order() {
        let mut both = cube([0; 3]);
        both.extend(cube([S, S, 0]));
        for _ in 0..20 {
            assert_eq!(check(&both, 0.001).unwrap(), vec![issue(303, Some(3))]);
        }
    }

    fn u_top() -> Vec<[i64; 3]> {
        let z = S;
        vec![
            [0, 0, z],
            [3 * S, 0, z],
            [3 * S, 2 * S, z],
            [2 * S, 2 * S, z],
            [2 * S, S, z],
            [S, S, z],
            [S, 2 * S, z],
            [0, 2 * S, z],
        ]
    }

    #[test]
    fn a_hole_bridging_a_notch_is_201_and_a_touch_is_not() {
        let mut face = vec![u_top()];
        // Both ends in the arms, the middle across the notch.
        face.push(vec![
            [S / 2, 3 * S / 2, S],
            [S / 2, 9 * S / 5, S],
            [5 * S / 2, 9 * S / 5, S],
            [5 * S / 2, 3 * S / 2, S],
        ]);
        let got = check(&[face.clone()], 0.001).unwrap();
        assert!(got.iter().any(|i| i.code == 201), "{got:?}");
        // A hole inside one arm, touching the outer ring at one point only.
        face[1] = vec![[S / 2, S / 2, S], [S / 2, S, S], [S, S / 2, S]];
        face[1].reverse();
        let got = check(&[face], 0.001).unwrap();
        assert!(!got.iter().any(|i| i.code == 201), "{got:?}");
    }

    #[test]
    fn two_holes_overlapping_along_an_edge_are_201() {
        let sq = |x: i64| {
            vec![
                [x, 2 * S, S],
                [x, 3 * S, S],
                [x + S, 3 * S, S],
                [x + S, 2 * S, S],
            ]
        };
        let mut c = cube([0; 3]);
        c[1][0] = vec![
            [0, 0, S],
            [10 * S, 0, S],
            [10 * S, 10 * S, S],
            [0, 10 * S, S],
        ];
        c[1].push(sq(S));
        c[1].push(sq(S + S / 2));
        assert!(codes(&c).contains(&201));
    }

    #[test]
    fn a_step_along_the_dropped_axis_is_no_104() {
        let mut c = cube([0; 3]);
        // (S, 0) twice, 5 mm apart in z: the same point seen from above.
        c[1][0] = vec![[0, 0, S], [S, 0, S], [S, 0, S + 5], [S, S, S], [0, S, S]];
        assert!(!codes(&c).contains(&104));
    }

    #[test]
    fn a_solid_with_a_through_hole_is_valid() {
        let (a, b) = (S / 4, 3 * S / 4);
        let mut c = cube([0; 3]);
        // Front (y = 0, index 2) and back (y = S, index 4) faces get the hole.
        c[2].push(vec![[a, 0, b], [b, 0, b], [b, 0, a], [a, 0, a]]);
        c[4].push(vec![[b, S, b], [a, S, b], [a, S, a], [b, S, a]]);
        c.push(vec![vec![[a, 0, a], [b, 0, a], [b, S, a], [a, S, a]]]);
        c.push(vec![vec![[a, 0, b], [a, S, b], [b, S, b], [b, 0, b]]]);
        c.push(vec![vec![[a, 0, a], [a, S, a], [a, S, b], [a, 0, b]]]);
        c.push(vec![vec![[b, 0, a], [b, 0, b], [b, S, b], [b, S, a]]]);
        assert_eq!(codes(&c), Vec::<u16>::new());
    }

    #[test]
    fn a_hole_turning_the_wrong_way_is_208_by_the_3d_normals() {
        // Same as a flat face, on the x = const plane: no single axis is assumed.
        let mut c = cube([0; 3]);
        c[5].push(vec![
            [0, 6 * S / 10, 2 * S / 10],
            [0, 2 * S / 10, 2 * S / 10],
            [0, 2 * S / 10, 5 * S / 10],
        ]);
        assert_eq!(codes(&c), vec![208]);
        c[5][1].reverse();
        assert!(!codes(&c).contains(&208));
    }

    #[test]
    fn a_solid_too_wide_is_refused_not_wrapped() {
        let mut c = cube([0; 3]);
        c[0][0][0][0] = -(1 << 40);
        assert_eq!(check(&c, 0.001), Err(TooLarge));
        assert!(within_limits(&cube([0; 3])));
    }

    #[test]
    fn a_hole_filling_a_notch_is_206_though_its_vertices_are_on_the_boundary() {
        // Corners of the U's notch and a point on its floor: every vertex touches the
        // outer ring, but the top edge crosses the open notch. val3dity: 206 alone.
        let hole = vec![[S, 2 * S, S], [2 * S, 2 * S, S], [3 * S / 2, S, S]];
        let got = check(&[vec![u_top(), hole]], 0.001).unwrap();
        assert_eq!(got, vec![issue(206, Some(0))]);
    }

    /// Top face z = S with the hole touching the outer ring at the front-top edge's
    /// midpoint `v`, and a pyramid dent under it with its apex inside the solid.
    fn dent() -> Solid {
        let (m, a, b, d) = (S / 2, S / 5, S / 2, S / 5);
        let v = [m, 0, S];
        let (p1, p2) = ([m - a, b, S], [m + a, b, S]);
        let apex = [m, b / 2, S - d];
        let mut c = cube([0; 3]);
        c[1][0].insert(1, v);
        c[2][0].insert(3, v);
        c[1].push(vec![v, p1, p2]);
        c.push(vec![vec![p1, v, apex]]);
        c.push(vec![vec![v, p2, apex]]);
        c.push(vec![vec![p2, p1, apex]]);
        c
    }

    #[test]
    fn a_dent_whose_hole_touches_the_outline_is_valid() {
        // val3dity agrees (checked 2026-12-15): the vertex has one fan.
        assert_eq!(codes(&dent()), Vec::<u16>::new());
    }

    /// Faces of a flat sphere: the plate `f` with a hole whose corner `v` lies on the
    /// outline, closed by `back` pieces. `split` joins the two sectors of `f` at `v`
    /// to one fan (false) or to two separate ones (true, a pinch).
    fn plate(pinch: bool) -> Solid {
        let p = |x: i64, y: i64| [x * 1000, y * 1000, 0];
        let (a, v, b, c, d) = (p(0, 0), p(5, 0), p(10, 0), p(10, 10), p(0, 10));
        let (p1, p2) = (p(3, 5), p(7, 5));
        let mut faces = vec![vec![vec![a, v, b, c, d], vec![v, p1, p2]]];
        if pinch {
            faces.push(vec![vec![b, v, p2, c]]);
            faces.push(vec![vec![p1, v, a, d]]);
            faces.push(vec![vec![d, c, p2, p1]]);
        } else {
            faces.push(vec![vec![v, p2, p1]]);
            faces.push(vec![vec![b, v, a, c]]);
            faces.push(vec![vec![a, d, c]]);
        }
        faces
    }

    #[test]
    fn two_sectors_of_one_face_in_separate_fans_are_303() {
        let mut out = Vec::new();
        shell_issues(&plate(false), &mut out);
        // Flat, so its volume is 0 and 307 follows; what matters is that it is no 303.
        assert!(
            out.iter().all(|i| i.code == 307),
            "one fan around v: {out:?}"
        );
        out.clear();
        shell_issues(&plate(true), &mut out);
        assert_eq!(out, vec![issue(303, Some(0))]);
    }

    #[test]
    fn a_hole_edge_through_outline_vertices_is_201() {
        // The hole's edge at y = 10 passes exactly through the notch's two top
        // corners and across the open notch between them. val3dity: 201.
        let k = |x: i64, y: i64| [x * 1000, y * 1000, 0];
        let outer = vec![
            k(0, 0),
            k(12, 0),
            k(12, 12),
            k(9, 10),
            k(8, 8),
            k(7, 10),
            k(0, 12),
        ];
        let hole = vec![k(1, 10), k(11, 10), k(6, 2)];
        let got = check(&[vec![outer.clone(), hole]], 0.001).unwrap();
        assert_eq!(got, vec![issue(201, Some(0))]);
        // A hole well below the notch: inside, fine.
        let low = vec![k(1, 5), k(11, 5), k(6, 1)];
        let got = check(&[vec![outer, low]], 0.001).unwrap();
        assert!(got.iter().all(|i| i.code >= 300), "{got:?}");
    }

    fn sq_face(holes: Vec<Vec<[i64; 3]>>) -> Vec<Vec<[i64; 3]>> {
        let k = |x: i64, y: i64| [x * 1000, y * 1000, 0];
        let mut rings = vec![vec![k(0, 0), k(10, 0), k(10, 10), k(0, 10)]];
        rings.extend(holes);
        rings
    }

    fn cw(pts: &[(i64, i64)]) -> Vec<[i64; 3]> {
        pts.iter().map(|&(x, y)| [x * 1000, y * 1000, 0]).collect()
    }

    #[test]
    fn a_hole_inside_a_hole_is_207() {
        // val3dity: 207 alone.
        let face = sq_face(vec![
            cw(&[(2, 2), (2, 8), (8, 8), (8, 2)]),
            cw(&[(4, 4), (4, 6), (6, 6), (6, 4)]),
        ]);
        assert_eq!(check(&[face], 0.001).unwrap(), vec![issue(207, Some(0))]);
    }

    #[test]
    fn holes_cutting_through_each_other_at_shared_vertices_are_201() {
        // The second hole's edge from (8, 5) to (2, 5) runs through the diamond,
        // ending on two of its vertices. val3dity: 201.
        let face = sq_face(vec![
            cw(&[(5, 2), (2, 5), (5, 8), (8, 5)]),
            cw(&[(2, 5), (5, 9), (8, 5)]),
        ]);
        assert_eq!(check(&[face], 0.001).unwrap(), vec![issue(201, Some(0))]);
        // Two holes side by side, sharing one vertex: allowed.
        let face = sq_face(vec![
            cw(&[(1, 1), (1, 4), (4, 4), (4, 1)]),
            cw(&[(4, 4), (4, 7), (7, 7), (7, 4)]),
        ]);
        let got = check(&[face], 0.001).unwrap();
        assert!(got.iter().all(|i| i.code >= 300), "{got:?}");
    }

    #[test]
    fn a_step_along_the_dropped_axis_next_to_a_touching_hole_is_no_trouble() {
        // The dent of `dent()`, with a second vertex 5 mm above the touching one: both
        // project to the same point from above. No panic, and still no pinch.
        let mut c = dent();
        let v = [S / 2, 0, S];
        let v2 = [S / 2, 0, S + 5];
        let at = c[1][0].iter().position(|&p| p == v).unwrap();
        c[1][0].insert(at + 1, v2);
        let at = c[2][0].iter().position(|&p| p == v).unwrap();
        c[2][0].insert(at, v2);
        let got = codes(&c);
        assert!(!got.contains(&303) && !got.contains(&104), "{got:?}");
    }

    #[test]
    fn neighbours_at_the_same_projected_point_are_skipped() {
        let r = [[0, 0], [0, 0], [5, 0], [5, 5]];
        assert_eq!(distinct_neighbour(&r, 0, 1), Some([5, 0]));
        assert_eq!(distinct_neighbour(&r, 1, r.len() - 1), Some([5, 5]));
        assert_eq!(distinct_neighbour(&[[1, 1], [1, 1]], 0, 1), None);
    }

    /// Outer ring counter-clockwise, holes clockwise, whatever order is given; metres
    /// scaled to mm, z = 0.
    fn flat(outer: &[(i64, i64)], holes: &[&[(i64, i64)]]) -> Vec<Vec<[i64; 3]>> {
        let area = |r: &[(i64, i64)]| {
            (0..r.len())
                .map(|i| r[i].0 * r[(i + 1) % r.len()].1 - r[(i + 1) % r.len()].0 * r[i].1)
                .sum::<i64>()
        };
        let ring = |r: &[(i64, i64)], ccw: bool| {
            let mut v: Vec<[i64; 3]> = r.iter().map(|&(x, y)| [x * 1000, y * 1000, 0]).collect();
            if (area(r) > 0) != ccw {
                v.reverse();
            }
            v
        };
        let mut rings = vec![ring(outer, true)];
        rings.extend(holes.iter().map(|h| ring(h, false)));
        rings
    }

    fn face_codes(face: Vec<Vec<[i64; 3]>>) -> Vec<u16> {
        let mut out = Vec::new();
        polygon_issues(&face, 0, 0.001, &mut out);
        out.iter().map(|i| i.code).collect()
    }

    const SQ: [(i64, i64); 4] = [(0, 0), (10, 0), (10, 10), (0, 10)];

    #[test]
    fn a_hole_touching_the_notch_corners_and_dipping_into_it_is_201() {
        // val3dity: 201.
        let u = [
            (0, 0),
            (30, 0),
            (30, 20),
            (20, 20),
            (20, 10),
            (10, 10),
            (10, 20),
            (0, 20),
        ];
        let hole = [(25, 5), (20, 10), (15, 18), (10, 10), (5, 5)];
        assert_eq!(face_codes(flat(&u, &[&hole])), vec![201]);
    }

    #[test]
    fn a_hole_inside_a_hole_touching_it_at_a_vertex_is_207() {
        // val3dity: 207.
        let a = [(2, 2), (2, 8), (8, 8), (8, 2)];
        let b = [(2, 2), (4, 7), (7, 4)];
        assert_eq!(face_codes(flat(&SQ, &[&a, &b])), vec![207]);
    }

    #[test]
    fn a_bar_across_a_u_shaped_hole_is_201_never_with_207() {
        // val3dity: 201.
        let big = [(0, 0), (40, 0), (40, 40), (0, 40)];
        let u = [
            (5, 5),
            (35, 5),
            (35, 25),
            (25, 25),
            (25, 15),
            (15, 15),
            (15, 25),
            (5, 25),
        ];
        let bar = [(8, 22), (8, 24), (32, 24), (32, 22)];
        assert_eq!(face_codes(flat(&big, &[&u, &bar])), vec![201]);
    }

    #[test]
    fn crossing_rings_hide_206_and_207() {
        // A hole sticking out of the outline with another hole inside it: val3dity
        // reports 201 alone.
        let a = [(2, 2), (12, 2), (12, 8), (2, 8)];
        let b = [(3, 3), (5, 3), (5, 5), (3, 5)];
        assert_eq!(face_codes(flat(&SQ, &[&a, &b])), vec![201]);
        // Two holes side by side sharing a whole edge: 201 too.
        let c = [(2, 2), (2, 5), (5, 5), (5, 2)];
        let d = [(2, 5), (2, 8), (5, 8), (5, 5)];
        assert_eq!(face_codes(flat(&SQ, &[&c, &d])), vec![201]);
    }

    #[test]
    fn a_hole_outside_the_outline_is_206_and_inside_it_nothing() {
        assert_eq!(
            face_codes(flat(&SQ, &[&[(12, 2), (14, 2), (14, 4), (12, 4)]])),
            vec![206]
        );
        assert_eq!(
            face_codes(flat(&SQ, &[&[(2, 2), (4, 2), (4, 4), (2, 4)]])),
            Vec::<u16>::new()
        );
    }

    #[test]
    fn an_edge_shared_by_two_rings_is_201_even_with_no_projected_length() {
        // The edge A-A' is 5 mm along the dropped axis: a point from above. Two
        // holes use it, and meet nowhere else.
        let z = 0;
        let a = [2000, 2000, z];
        let a2 = [2000, 2000, z + 5];
        let outer = vec![[0, 0, 0], [10000, 0, 0], [10000, 10000, 0], [0, 10000, 0]];
        let h1 = vec![a, a2, [4000, 4000, 0], [4000, 2000, 0]];
        let h2 = vec![a2, a, [500, 2000, 0], [1000, 4000, 0]];
        let got = face_codes(vec![outer.clone(), h1.clone(), h2]);
        assert!(got.contains(&201), "{got:?}");
        // Without the shared edge, the same two holes are fine.
        let h2 = vec![[1500, 2000, 0], [500, 2000, 0], [1000, 4000, 0]];
        let got = face_codes(vec![outer, h1, h2]);
        assert!(!got.contains(&201), "{got:?}");
    }
}
