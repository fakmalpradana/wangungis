//! Roofs over any simple footprint, courtyards included (ADR-016): the hip
//! roof is the straight skeleton lifted by time, the gable roof is the hip
//! with its triangular ends turned into vertical gables, the shed roof is one
//! plane, the flat roof is a prism. Every result is checked by [`validate`]
//! before it leaves the crate.

use std::collections::HashMap;

use geo_straight_skeleton::{Skeleton, SkeletonError};

use crate::{
    MIN_FACE_AREA_M2, MIN_SIDE_M, PLANE_TOL_M, Polyhedron, RECT_TOL_M, RoofError, RoofKind, V2,
    cross, dot, heights_ok, len, near_rectangle, rectangle_of, roof_solid_turned, seg_dist,
    semantics::{GROUND_COS, ROOF_BUILD_MIN_Z, WALL_MAX_Z},
    simplify_ring, sub,
};

type P3 = [f64; 3];

/// The rings of a footprint, cleaned and oriented (outer counter-clockwise,
/// holes clockwise, so the interior is on the left of every edge), as one
/// list of points. A face of the skeleton and a wall use the same point
/// numbers.
pub(crate) struct Layout {
    pub(crate) pts: Vec<V2>,
    /// The point after `i` in its own ring.
    pub(crate) next: Vec<usize>,
    /// `(start, end)` of each ring in `pts`; ring 0 is the outer one.
    pub(crate) rings: Vec<(usize, usize)>,
}

impl Layout {
    pub(crate) fn ring(&self, r: usize) -> Vec<V2> {
        let (s, e) = self.rings[r];
        self.pts[s..e].to_vec()
    }
}

/// `ring` cleaned by [`simplify_ring`], or `NotSimple` if it is not finite or
/// has under three points left.
fn clean_ring(ring: &[V2]) -> Result<Vec<V2>, RoofError> {
    if ring.iter().flatten().any(|c| !c.is_finite()) {
        return Err(RoofError::NotSimple);
    }
    let pts = simplify_ring(ring);
    if pts.len() < 3 {
        return Err(RoofError::NotSimple);
    }
    Ok(pts)
}

pub(crate) fn layout(rings: &[Vec<V2>]) -> Result<Layout, RoofError> {
    if rings.is_empty() {
        return Err(RoofError::NotSimple);
    }
    let mut l = Layout {
        pts: Vec::new(),
        next: Vec::new(),
        rings: Vec::new(),
    };
    for (r, ring) in rings.iter().enumerate() {
        let mut c = clean_ring(ring)?;
        let area2: f64 = (0..c.len())
            .map(|k| cross(sub(c[k], c[0]), sub(c[(k + 1) % c.len()], c[0])))
            .sum();
        if !area2.is_finite() {
            return Err(RoofError::NotSimple);
        }
        let ccw = if area2 > 0.0 {
            true
        } else if area2 < 0.0 {
            false
        } else {
            return Err(RoofError::NotSimple);
        };
        if ccw != (r == 0) {
            c.reverse();
        }
        let n = c.len();
        if (0..n).any(|k| {
            let e = len(sub(c[(k + 1) % n], c[k]));
            !e.is_finite() || e < MIN_SIDE_M
        }) {
            return Err(RoofError::NotSimple);
        }
        let s = l.pts.len();
        l.next.extend((0..n).map(|k| s + (k + 1) % n));
        l.pts.extend(c);
        l.rings.push((s, s + n));
    }
    // Rings that touch at a corner, or a corner on another edge, are weakly
    // simple to the skeleton but would make duplicate points or T-junctions in
    // the solid: refuse any corner within `RECT_TOL_M` of a non-incident edge.
    // ponytail: all pairs, O(n^2); fine to a few thousand corners (about
    // 25 million distance tests at 5,000), the ceiling for a building.
    for i in 0..l.pts.len() {
        for j in 0..l.pts.len() {
            let k = l.next[j];
            if j != i && k != i && seg_dist(l.pts[i], l.pts[j], l.pts[k]) <= RECT_TOL_M {
                return Err(RoofError::NotSimple);
            }
        }
    }
    Ok(l)
}

fn skeleton_error(e: SkeletonError) -> RoofError {
    match e {
        SkeletonError::Numerical => RoofError::Skeleton,
        _ => RoofError::NotSimple,
    }
}

/// A solid under construction. `holes` runs parallel to `faces`.
struct Solid {
    positions: Vec<P3>,
    faces: Vec<Vec<usize>>,
    holes: Vec<Vec<Vec<usize>>>,
}

impl Solid {
    fn face(&mut self, f: Vec<usize>) {
        self.faces.push(f);
        self.holes.push(Vec::new());
    }

    fn holed(&mut self, f: Vec<usize>, h: Vec<Vec<usize>>) {
        self.faces.push(f);
        self.holes.push(h);
    }

    /// The polyhedron without the points no face uses.
    fn finish(self) -> Polyhedron {
        let mut used = vec![false; self.positions.len()];
        for lp in self.faces.iter().chain(self.holes.iter().flatten()) {
            for &i in lp {
                used[i] = true;
            }
        }
        let mut new_index = vec![usize::MAX; used.len()];
        let mut positions = Vec::new();
        for (i, p) in self.positions.iter().enumerate() {
            if used[i] {
                new_index[i] = positions.len();
                positions.push(*p);
            }
        }
        let map = |lp: &Vec<usize>| lp.iter().map(|&i| new_index[i]).collect::<Vec<_>>();
        Polyhedron {
            positions,
            faces: self.faces.iter().map(map).collect(),
            face_holes: self
                .holes
                .iter()
                .map(|h| h.iter().map(map).collect())
                .collect(),
        }
    }
}

/// Points `0..n` at `base_z`, points `n..2n` at `tops[i]`, the bottom face
/// (with the courtyards as holes) and a wall over every ring edge. `gable`
/// maps an edge (by its first point) to the point that peaks its wall.
fn shell(l: &Layout, base_z: f64, tops: &[f64], gable: &HashMap<usize, usize>) -> Solid {
    let n = l.pts.len();
    let mut positions: Vec<P3> = l.pts.iter().map(|p| [p[0], p[1], base_z]).collect();
    positions.extend(l.pts.iter().zip(tops).map(|(p, &z)| [p[0], p[1], z]));
    let mut s = Solid {
        positions,
        faces: Vec::new(),
        holes: Vec::new(),
    };
    let (s0, e0) = l.rings[0];
    let holes = l.rings[1..]
        .iter()
        .map(|&(s, e)| (s..e).rev().collect())
        .collect();
    s.holed((s0..e0).rev().collect(), holes);
    for i in 0..n {
        let j = l.next[i];
        let mut f = vec![i, j, n + j];
        if let Some(&peak) = gable.get(&i) {
            f.push(peak);
        }
        f.push(n + i);
        s.face(f);
    }
    s
}

/// Closes a [`shell`] with one top face over the whole footprint.
fn capped(l: &Layout, mut s: Solid) -> Solid {
    let n = l.pts.len();
    let (s0, e0) = l.rings[0];
    let holes = l.rings[1..]
        .iter()
        .map(|&(s, e)| (n + s..n + e).collect())
        .collect();
    s.holed((n + s0..n + e0).collect(), holes);
    s
}

/// One plane rising from the longest edge of the outer ring (to the lowest
/// point of the ring, if that edge is not on the convex hull) to `ridge_h` at
/// the farthest point.
fn shed(l: &Layout, base_z: f64, eave_z: f64, ridge_h: f64) -> Result<Solid, RoofError> {
    let (s0, e0) = l.rings[0];
    let m = e0 - s0;
    let outer = &l.pts[s0..e0];
    let mut longest = 0;
    for k in 1..m {
        if len(sub(outer[(k + 1) % m], outer[k]))
            > len(sub(outer[(longest + 1) % m], outer[longest]))
        {
            longest = k;
        }
    }
    let (a, b) = (outer[longest], outer[(longest + 1) % m]);
    let u = sub(b, a);
    let lu = len(u);
    // Left of a counter-clockwise edge: into the footprint.
    let inward = [-u[1] / lu, u[0] / lu];
    let d: Vec<f64> = l.pts.iter().map(|&p| dot(sub(p, a), inward)).collect();
    if d.iter().any(|v| !v.is_finite()) {
        return Err(RoofError::Invalid);
    }
    let (lo, hi) = d[..m]
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
            (lo.min(v), hi.max(v))
        });
    let span = hi - lo;
    if !span.is_finite() || span < MIN_SIDE_M {
        return Err(RoofError::Invalid);
    }
    let tops: Vec<f64> = d
        .iter()
        .map(|&v| eave_z + ridge_h * ((v - lo) / span).clamp(0.0, 1.0))
        .collect();
    Ok(capped(l, shell(l, base_z, &tops, &HashMap::new())))
}

/// A hip end turned into a gable: the triangular roof face over edge `tri`
/// becomes wall, and its apex (skeleton vertex `apex`) moves to `peak`.
#[derive(Clone)]
struct Gable {
    tri: usize,
    apex: usize,
    peak: P3,
}

struct Hip<'a> {
    l: &'a Layout,
    sk: &'a Skeleton,
    base_z: f64,
    eave_z: f64,
    ridge_h: f64,
    time_max: f64,
    /// Roof face of every edge, in skeleton vertex numbers with welded
    /// vertices replaced by their representative and repeats removed; empty
    /// if the face collapsed.
    roof: Vec<Vec<usize>>,
}

impl<'a> Hip<'a> {
    fn new(
        l: &'a Layout,
        sk: &'a Skeleton,
        base_z: f64,
        eave_z: f64,
        ridge_h: f64,
        time_max: f64,
    ) -> Self {
        let mut hip = Hip {
            l,
            sk,
            base_z,
            eave_z,
            ridge_h,
            time_max,
            roof: Vec::new(),
        };
        // Skeleton nodes that rounding left within `RECT_TOL_M` (in 3D) of an
        // earlier one are one node: a near-symmetric footprint has them.
        let (n, m) = (l.pts.len(), sk.vertices.len());
        let at = |v: usize| -> P3 {
            [
                sk.vertices[v][0],
                sk.vertices[v][1],
                hip.z(sk.vertices[v][2]),
            ]
        };
        let mut rep: Vec<usize> = (0..m).collect();
        let mut order: Vec<usize> = (n..m).collect();
        order.sort_by(|&a, &b| sk.vertices[a][0].total_cmp(&sk.vertices[b][0]));
        for (w, &a) in order.iter().enumerate() {
            if rep[a] != a {
                continue;
            }
            for &b in &order[w + 1..] {
                if sk.vertices[b][0] - sk.vertices[a][0] > RECT_TOL_M {
                    break;
                }
                let d = sub3(at(a), at(b));
                if rep[b] == b && dot3(d, d).sqrt() <= RECT_TOL_M {
                    rep[b] = a;
                }
            }
        }
        hip.roof = sk
            .faces
            .iter()
            .map(|f| {
                let mut v: Vec<usize> = f.vertices.iter().map(|&v| rep[v]).collect();
                v.dedup();
                while v.len() > 1 && v[0] == v[v.len() - 1] {
                    v.pop();
                }
                if v.len() < 3 { Vec::new() } else { v }
            })
            .collect();
        hip
    }

    fn z(&self, time: f64) -> f64 {
        self.eave_z + time / self.time_max * self.ridge_h
    }

    /// The hip roof with the given ends turned into gables.
    fn build(&self, gables: &[Gable]) -> Polyhedron {
        let n = self.l.pts.len();
        let tops = vec![self.eave_z; n];
        let walls: HashMap<usize, usize> = gables.iter().map(|g| (g.tri, n + g.apex)).collect();
        let mut s = shell(self.l, self.base_z, &tops, &walls);
        // Skeleton vertex `v` (input points first) is solid point `n + v`;
        // vertices no face uses are dropped by `finish`.
        s.positions.extend(
            self.sk.vertices[n..]
                .iter()
                .map(|v| [v[0], v[1], self.z(v[2])]),
        );
        for g in gables {
            s.positions[n + g.apex] = g.peak;
        }
        for (k, f) in self.roof.iter().enumerate() {
            if !f.is_empty() && gables.iter().all(|g| g.tri != k) {
                s.face(f.iter().map(|&v| n + v).collect());
            }
        }
        s.finish()
    }

    /// Every hip end that can be a gable. A triangular roof face whose apex is
    /// a skeleton node of degree 3 (the triangle and its two neighbours, both
    /// with more than three corners) and whose third arc leads to another
    /// skeleton node (the ridge) is a candidate. The apex slides outward along
    /// the ridge line, the line where the two neighbouring roof planes meet,
    /// to the vertical plane of the triangle's footprint edge. That needs a
    /// ridge that crosses the plane in front of the apex, lands on the edge at
    /// least [`MIN_SIDE_M`] from both ends, and stands at least [`MIN_SIDE_M`]
    /// over the eave there, and no higher than the ridge height (a ridge that
    /// climbs towards the end would overshoot it).
    fn candidates(&self) -> Vec<Gable> {
        let n = self.l.pts.len();
        let sk = self.sk;
        let mut owners = vec![0usize; sk.vertices.len()];
        for f in &self.roof {
            for &v in f {
                owners[v] += 1;
            }
        }
        let p3 = |v: usize| -> P3 {
            [
                sk.vertices[v][0],
                sk.vertices[v][1],
                self.z(sk.vertices[v][2]),
            ]
        };
        let mut out = Vec::new();
        for (k, f) in self.roof.iter().enumerate() {
            let [b, apex, a] = f[..] else {
                continue;
            };
            if apex < n || a >= n || b >= n || owners[apex] != 3 {
                continue;
            }
            // The ridge end shared by the two neighbours.
            let mut ridge = None;
            let mut ok = true;
            for (o, g) in self.roof.iter().enumerate() {
                if o == k || !g.contains(&apex) {
                    continue;
                }
                let m = g.len();
                let at = g.iter().position(|&v| v == apex).unwrap_or(0);
                let around = [g[(at + m - 1) % m], g[(at + 1) % m]];
                let far: Vec<usize> = around.into_iter().filter(|&v| v != a && v != b).collect();
                match far[..] {
                    [x] if m > 3 && (ridge.is_none() || ridge == Some(x)) => ridge = Some(x),
                    _ => ok = false,
                }
            }
            let Some(x) = ridge.filter(|&x| ok && x >= n) else {
                continue;
            };
            let (pa, pb) = (self.l.pts[a], self.l.pts[b]);
            let e = sub(pb, pa);
            let (apex3, x3) = (p3(apex), p3(x));
            let d = [apex3[0] - x3[0], apex3[1] - x3[1], apex3[2] - x3[2]];
            let denom = cross([d[0], d[1]], e);
            if len([d[0], d[1]]).is_nan()
                || len([d[0], d[1]]) <= RECT_TOL_M
                || denom.abs() <= RECT_TOL_M * len([d[0], d[1]]) * len(e)
            {
                continue;
            }
            let s = cross(sub(pa, [apex3[0], apex3[1]]), e) / denom;
            let peak = [
                apex3[0] + s * d[0],
                apex3[1] + s * d[1],
                apex3[2] + s * d[2],
            ];
            let along = dot(sub([peak[0], peak[1]], pa), e) / len(e);
            if s > 0.0
                && along >= MIN_SIDE_M
                && len(e) - along >= MIN_SIDE_M
                && peak[2] - self.eave_z >= MIN_SIDE_M
                && peak[2] <= self.eave_z + self.ridge_h + RECT_TOL_M
            {
                out.push(Gable { tri: k, apex, peak });
            }
        }
        out
    }
}

/// [`crate::roof_solid`] for any simple footprint: `rings[0]` is the outer
/// ring, the others are courtyards (holes). See the crate SPEC.
pub fn roof_solid_polygon(
    rings: &[Vec<[f64; 2]>],
    base_z: f64,
    eave_z: f64,
    kind: RoofKind,
    ridge_h: f64,
    overhang: f64,
) -> Result<Polyhedron, RoofError> {
    roof_solid_polygon_turned(rings, base_z, eave_z, kind, ridge_h, overhang, 0)
}

/// [`roof_solid_polygon`] with the roof turned as [`crate::roof_solid_turned`]
/// does it; `turn` counts only on a footprint that is one rectangle.
pub fn roof_solid_polygon_turned(
    rings: &[Vec<[f64; 2]>],
    base_z: f64,
    eave_z: f64,
    kind: RoofKind,
    ridge_h: f64,
    overhang: f64,
    turn: u8,
) -> Result<Polyhedron, RoofError> {
    if !heights_ok(base_z, eave_z, kind, ridge_h) {
        return Err(RoofError::BadHeight);
    }
    if !crate::overhang_ok(overhang) {
        return Err(RoofError::BadOverhang);
    }
    if let [outer] = rings {
        // A flat roof needs no rectangle, so it keeps the exact footprint.
        let rect = if kind == RoofKind::Flat {
            rectangle_of(outer)
        } else {
            near_rectangle(outer)
        };
        if let Some(rect) = rect {
            // `roof_solid_turned` validates its result.
            return roof_solid_turned(rect, base_z, eave_z, kind, ridge_h, overhang, turn);
        }
    }
    if kind == RoofKind::Mansard || overhang > 0.0 {
        // Before the skeleton, so a skeleton failure never hides this answer.
        return Err(RoofError::RectangleOnly);
    }
    let l = layout(rings)?;
    let cleaned: Vec<Vec<V2>> = (0..l.rings.len()).map(|r| l.ring(r)).collect();
    // Also the simplicity check of every kind.
    let sk = Skeleton::build(&cleaned).map_err(skeleton_error)?;
    let n = l.pts.len();
    let faces: Vec<((usize, usize), &[usize])> = sk
        .faces
        .iter()
        .map(|f| (f.edge, f.vertices.as_slice()))
        .collect();
    let time_max = skeleton_time_max(&l.next, &sk.vertices, &faces).ok_or(RoofError::Skeleton)?;
    let solid = match kind {
        RoofKind::Flat => capped(&l, shell(&l, base_z, &vec![eave_z; n], &HashMap::new())).finish(),
        RoofKind::Shed => shed(&l, base_z, eave_z, ridge_h)?.finish(),
        RoofKind::Mansard => unreachable!("returned above"),
        RoofKind::Hip | RoofKind::Gable => {
            if time_max <= RECT_TOL_M {
                return Err(RoofError::Skeleton);
            }
            let hip = Hip::new(&l, &sk, base_z, eave_z, ridge_h, time_max);
            let plain = hip.build(&[]);
            validate(&plain)?;
            if kind == RoofKind::Hip {
                plain
            } else {
                // One end at a time, so an end that would spoil the solid
                // stays a hip end.
                let mut taken: Vec<Gable> = Vec::new();
                for g in hip.candidates() {
                    taken.push(g);
                    if validate(&hip.build(&taken)).is_err() {
                        taken.pop();
                    }
                }
                hip.build(&taken)
            }
        }
    };
    validate(&solid)?;
    Ok(solid)
}

/// The largest skeleton time, if the skeleton fits the footprint: one face
/// per edge in the edge's own order, three or more corners per face, every
/// index in range, at least the input points as vertices, and all times
/// finite and not negative. `None` otherwise, so nothing indexes out of range.
fn skeleton_time_max(
    next: &[usize],
    vertices: &[[f64; 3]],
    faces: &[((usize, usize), &[usize])],
) -> Option<f64> {
    let n = next.len();
    let fits = vertices.len() >= n
        && faces.len() == n
        && faces.iter().enumerate().all(|(k, (edge, f))| {
            *edge == (k, next[k]) && f.len() >= 3 && f.iter().all(|&v| v < vertices.len())
        })
        && vertices.iter().all(|v| v[2].is_finite() && v[2] >= 0.0);
    fits.then(|| vertices.iter().map(|v| v[2]).fold(0.0, f64::max))
}

fn sub3(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot3(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: P3, b: P3) -> P3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// [`validate_closed`] plus what a roof solid must be: every face ground, a
/// vertical wall or a roof not too steep, with at least one ground and one
/// roof face.
pub(crate) fn validate(p: &Polyhedron) -> Result<(), RoofError> {
    let (mut has_ground, mut has_roof) = (false, false);
    let low = p.positions.iter().fold(f64::INFINITY, |m, q| m.min(q[2]));
    validate_closed(p, |unit, outer| {
        // Semantics: ground, a vertical wall, or a roof not steeper than the
        // builders allow. Between wall and roof is a roof that is too steep.
        // `z` is finite here: the face area was.
        let z = unit[2];
        let fine = !(-GROUND_COS..ROOF_BUILD_MIN_Z).contains(&z) || z.abs() <= WALL_MAX_Z;
        // Ground only: the soffit of an overhang looks down too, but sits
        // above the lowest point.
        has_ground |= z < -GROUND_COS
            && outer
                .iter()
                .all(|&i| p.positions[i][2] - low <= crate::semantics::GROUND_LEVEL_M);
        has_roof |= z >= ROOF_BUILD_MIN_Z;
        match (fine, z > 0.0) {
            (true, _) => Ok(()),
            (false, true) => Err(RoofError::TooSteep),
            (false, false) => Err(RoofError::Invalid),
        }
    })?;
    // A ridge so high that every roof face is within `WALL_MAX_Z` of
    // vertical passes the per-face check as "wall": no roof is left.
    if !has_ground {
        return Err(RoofError::Invalid);
    }
    if !has_roof {
        return Err(RoofError::TooSteep);
    }
    Ok(())
}

/// The SPEC invariants: every loop has distinct points, every directed edge is
/// used once and its reverse once, faces are planar (holes included) and not
/// degenerate, no unused or duplicate points, positive volume.
pub(crate) fn validate_closed(
    p: &Polyhedron,
    mut face_check: impl FnMut(P3, &[usize]) -> Result<(), RoofError>,
) -> Result<(), RoofError> {
    let np = p.positions.len();
    if p.faces.len() != p.face_holes.len()
        || np < 4
        || p.positions.iter().flatten().any(|c| !c.is_finite())
    {
        return Err(RoofError::Invalid);
    }
    // Indices in range before anything indexes with them.
    if p.faces
        .iter()
        .chain(p.face_holes.iter().flatten())
        .any(|lp| lp.is_empty() || lp.iter().any(|&i| i >= np))
    {
        return Err(RoofError::Invalid);
    }
    let at = |i: usize| p.positions[i];
    let origin = at(0);
    let mut used = vec![false; np];
    let mut edges: HashMap<(usize, usize), u32> = HashMap::new();
    let mut six_volume = 0.0;
    for (outer, holes) in p.faces.iter().zip(&p.face_holes) {
        let loops: Vec<&Vec<usize>> = std::iter::once(outer).chain(holes).collect();
        let mut normal = [0.0; 3];
        // Sums relative to a point of the face, not to the world origin.
        let c0 = at(outer[0]);
        for lp in &loops {
            let m = lp.len();
            let mut sorted = (*lp).clone();
            sorted.sort_unstable();
            sorted.dedup();
            if m < 3 || sorted.len() != m || sorted[m - 1] >= np {
                return Err(RoofError::Invalid);
            }
            for k in 0..m {
                used[lp[k]] = true;
                *edges.entry((lp[k], lp[(k + 1) % m])).or_default() += 1;
                // Newell's vector: twice the area, signed by the winding.
                let (a, b) = (sub3(at(lp[k]), c0), sub3(at(lp[(k + 1) % m]), c0));
                normal[0] += (a[1] - b[1]) * (a[2] + b[2]);
                normal[1] += (a[2] - b[2]) * (a[0] + b[0]);
                normal[2] += (a[0] - b[0]) * (a[1] + b[1]);
            }
            for k in 1..m - 1 {
                let (a, b, c) = (
                    sub3(at(lp[0]), origin),
                    sub3(at(lp[k]), origin),
                    sub3(at(lp[k + 1]), origin),
                );
                six_volume += dot3(a, cross3(b, c));
            }
        }
        let twice_area = normal[0].hypot(normal[1]).hypot(normal[2]);
        if !twice_area.is_finite() || twice_area < 2.0 * MIN_FACE_AREA_M2 {
            return Err(RoofError::Invalid);
        }
        let unit = [
            normal[0] / twice_area,
            normal[1] / twice_area,
            normal[2] / twice_area,
        ];
        let flat = loops
            .iter()
            .flat_map(|lp| lp.iter())
            .all(|&i| dot3(sub3(at(i), c0), unit).abs() <= PLANE_TOL_M);
        if !flat {
            return Err(RoofError::Invalid);
        }
        face_check(unit, outer)?;
    }
    if edges
        .iter()
        .any(|(&(a, b), &c)| c != 1 || edges.get(&(b, a)) != Some(&1))
        || used.contains(&false)
        || !six_volume.is_finite()
        || six_volume <= 0.0
    {
        return Err(RoofError::Invalid);
    }
    let mut order: Vec<usize> = (0..np).collect();
    order.sort_by(|&a, &b| at(a)[0].total_cmp(&at(b)[0]));
    for (w, &a) in order.iter().enumerate() {
        for &b in &order[w + 1..] {
            if at(b)[0] - at(a)[0] > RECT_TOL_M {
                break;
            }
            let d = sub3(at(a), at(b));
            if dot3(d, d).sqrt() <= RECT_TOL_M {
                return Err(RoofError::Invalid);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cube of side `side`, outward, from `Polyhedron` faces.
    fn cube(side: f64, lift: f64) -> Polyhedron {
        let s = side;
        let mut positions = vec![
            [0.0, 0.0, 0.0],
            [s, 0.0, 0.0],
            [s, s, 0.0],
            [0.0, s, 0.0],
            [0.0, 0.0, s],
            [s, 0.0, s],
            [s, s, s],
            [0.0, s, s],
        ];
        positions[6][2] += lift;
        let faces = vec![
            vec![0, 3, 2, 1],
            vec![4, 5, 6, 7],
            vec![0, 1, 5, 4],
            vec![1, 2, 6, 5],
            vec![2, 3, 7, 6],
            vec![3, 0, 4, 7],
        ];
        let face_holes = vec![Vec::new(); 6];
        Polyhedron {
            positions,
            faces,
            face_holes,
        }
    }

    #[test]
    fn validate_checks_planarity_at_huge_scale() {
        // 4: |normal|^2 overflows to infinity at 1e90; the check must still run.
        assert_eq!(validate(&cube(1e90, 0.0)), Ok(()));
        assert_eq!(validate(&cube(1e90, 1e88)), Err(RoofError::Invalid));
        // Not finite volume.
        assert_eq!(validate(&cube(1e110, 0.0)), Err(RoofError::Invalid));
        assert_eq!(validate(&cube(2.0, 0.0)), Ok(()));
        assert_eq!(validate(&cube(2.0, 1e-3)), Err(RoofError::Invalid));
    }

    #[test]
    fn a_skeleton_that_does_not_fit_is_refused_without_panic() {
        // 8: too few vertices, a face index out of range, a wrong edge, a bad time.
        let next = [1usize, 2, 0];
        let good_v = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.3, 0.3, 0.2],
        ];
        let f0: &[usize] = &[1, 3, 0];
        let f1: &[usize] = &[2, 3, 1];
        let f2: &[usize] = &[0, 3, 2];
        let faces = [((0, 1), f0), ((1, 2), f1), ((2, 0), f2)];
        assert_eq!(skeleton_time_max(&next, &good_v, &faces), Some(0.2));
        assert_eq!(skeleton_time_max(&next, &good_v[..2], &faces), None);
        let far: &[usize] = &[1, 9, 0];
        let bad = [((0, 1), far), ((1, 2), f1), ((2, 0), f2)];
        assert_eq!(skeleton_time_max(&next, &good_v, &bad), None);
        let wrong = [((0, 2), f0), ((1, 2), f1), ((2, 0), f2)];
        assert_eq!(skeleton_time_max(&next, &good_v, &wrong), None);
        assert_eq!(skeleton_time_max(&next, &good_v, &faces[..2]), None);
        // 6: NaN, infinite and negative times.
        for t in [f64::NAN, f64::INFINITY, -0.1] {
            let mut v = good_v;
            v[3][2] = t;
            assert_eq!(skeleton_time_max(&next, &v, &faces), None, "{t}");
        }
    }

    #[test]
    fn cleaning_a_finely_split_bowed_edge_does_not_drift() {
        // 12: 1000 points on an edge with 1 mm of sag. Dropping them one by one
        // would walk the edge away; every original point must stay within
        // RECT_TOL_M of the cleaned ring.
        let mut ring: Vec<V2> = (0..=1000)
            .map(|k| {
                let x = k as f64 / 100.0;
                [x, 1e-3 * (x * (10.0 - x)) / 25.0]
            })
            .collect();
        ring.extend([[10.0, 5.0], [0.0, 5.0]]);
        let cleaned = clean_ring(&ring).unwrap();
        assert!(cleaned.len() > 6, "the bow is kept: {}", cleaned.len());
        let near = |p: V2| {
            (0..cleaned.len())
                .map(|k| seg_dist(p, cleaned[k], cleaned[(k + 1) % cleaned.len()]))
                .fold(f64::INFINITY, f64::min)
        };
        assert!(ring.iter().all(|&p| near(p) <= RECT_TOL_M));
        // A straight edge with a point on it still loses the point.
        let straight = [[0.0, 0.0], [5.0, 0.0], [10.0, 0.0], [10.0, 5.0], [0.0, 5.0]];
        assert_eq!(clean_ring(&straight).unwrap().len(), 4);
    }

    #[test]
    fn point_zero_keeps_its_place() {
        // 11: a repeated closing point is dropped, not point 0.
        let closed = [[0.0, 0.0], [6.0, 0.0], [6.0, 4.0], [0.0, 4.0], [0.0, 0.0]];
        assert_eq!(clean_ring(&closed).unwrap()[0], [0.0, 0.0]);
        assert_eq!(clean_ring(&closed).unwrap().len(), 4);
    }
}
