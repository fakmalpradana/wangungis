//! Roofs over any simple footprint, courtyards included (ADR-016): the hip
//! roof is the straight skeleton lifted by time, the gable roof is the hip
//! with its triangular ends turned into vertical gables, the shed roof is one
//! plane, the flat roof is a prism. Every result is checked by [`validate`]
//! before it leaves the crate.

use std::collections::HashMap;

use geo_straight_skeleton::{Skeleton, SkeletonError};

use crate::{
    MIN_FACE_AREA_M2, MIN_SIDE_M, PLANE_TOL_M, Polyhedron, RECT_TOL_M, RoofError, RoofKind, V2,
    cross, dot, heights_ok, len, rectangle_of, roof_solid, sub,
};

type P3 = [f64; 3];

/// The rings of a footprint, cleaned and oriented (outer counter-clockwise,
/// holes clockwise, so the interior is on the left of every edge), as one
/// list of points. A face of the skeleton and a wall use the same point
/// numbers.
struct Layout {
    pts: Vec<V2>,
    /// The point after `i` in its own ring.
    next: Vec<usize>,
    /// `(start, end)` of each ring in `pts`; ring 0 is the outer one.
    rings: Vec<(usize, usize)>,
}

impl Layout {
    fn ring(&self, r: usize) -> Vec<V2> {
        let (s, e) = self.rings[r];
        self.pts[s..e].to_vec()
    }
}

/// `ring` without a repeated closing point, repeated points, and points that
/// lie on the segment between their neighbours. A point that is collinear but
/// outside that segment (a spike) stays, so the skeleton rejects the ring.
fn clean_ring(ring: &[V2]) -> Result<Vec<V2>, RoofError> {
    if ring.iter().flatten().any(|c| !c.is_finite()) {
        return Err(RoofError::NotSimple);
    }
    let mut pts = ring.to_vec();
    loop {
        let n = pts.len();
        if n < 3 {
            return Err(RoofError::NotSimple);
        }
        let drop = (0..n).find(|&k| {
            let (a, p, b) = (pts[(k + n - 1) % n], pts[k], pts[(k + 1) % n]);
            if len(sub(p, a)) <= RECT_TOL_M {
                return true;
            }
            let ab = sub(b, a);
            let l = len(ab);
            l > RECT_TOL_M
                && (cross(ab, sub(p, a)) / l).abs() <= RECT_TOL_M
                && dot(sub(p, a), ab) > 0.0
                && dot(sub(b, p), ab) > 0.0
        });
        match drop {
            Some(k) => {
                pts.remove(k);
            }
            None => return Ok(pts),
        }
    }
}

fn layout(rings: &[Vec<V2>]) -> Result<Layout, RoofError> {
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
            len(sub(c[(k + 1) % n], c[k])).is_nan() || len(sub(c[(k + 1) % n], c[k])) < MIN_SIDE_M
        }) {
            return Err(RoofError::NotSimple);
        }
        let s = l.pts.len();
        l.next.extend((0..n).map(|k| s + (k + 1) % n));
        l.pts.extend(c);
        l.rings.push((s, s + n));
    }
    // Rings that touch at a corner are weakly simple to the skeleton but would
    // make duplicate solid points.
    let mut order: Vec<usize> = (0..l.pts.len()).collect();
    order.sort_by(|&a, &b| l.pts[a][0].total_cmp(&l.pts[b][0]));
    for (w, &a) in order.iter().enumerate() {
        for &b in &order[w + 1..] {
            if l.pts[b][0] - l.pts[a][0] > RECT_TOL_M {
                break;
            }
            if len(sub(l.pts[a], l.pts[b])) <= RECT_TOL_M {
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

    fn finish(self) -> Polyhedron {
        Polyhedron {
            positions: self.positions,
            faces: self.faces,
            face_holes: self.holes,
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
    let (lo, hi) = d[..m]
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
            (lo.min(v), hi.max(v))
        });
    let span = hi - lo;
    if span.is_nan() || span < MIN_SIDE_M {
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
}

impl Hip<'_> {
    fn z(&self, time: f64) -> f64 {
        self.eave_z + time / self.time_max * self.ridge_h
    }

    /// The hip roof with the given ends turned into gables.
    fn build(&self, gables: &[Gable]) -> Polyhedron {
        let n = self.l.pts.len();
        let tops = vec![self.eave_z; n];
        let walls: HashMap<usize, usize> = gables.iter().map(|g| (g.tri, n + g.apex)).collect();
        let mut s = shell(self.l, self.base_z, &tops, &walls);
        // Skeleton vertex `v` (input points first) is solid point `n + v`.
        s.positions.extend(
            self.sk.vertices[n..]
                .iter()
                .map(|v| [v[0], v[1], self.z(v[2])]),
        );
        for g in gables {
            s.positions[n + g.apex] = g.peak;
        }
        for (k, f) in self.sk.faces.iter().enumerate() {
            if gables.iter().all(|g| g.tri != k) {
                s.face(f.vertices.iter().map(|&v| n + v).collect());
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
        for f in &sk.faces {
            for &v in &f.vertices {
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
        for (k, f) in sk.faces.iter().enumerate() {
            let [b, apex, a] = f.vertices[..] else {
                continue;
            };
            if apex < n || a >= n || b >= n || owners[apex] != 3 {
                continue;
            }
            // The ridge end shared by the two neighbours.
            let mut ridge = None;
            let mut ok = true;
            for (o, g) in sk.faces.iter().enumerate() {
                if o == k || !g.vertices.contains(&apex) {
                    continue;
                }
                let m = g.vertices.len();
                let at = g.vertices.iter().position(|&v| v == apex).unwrap_or(0);
                let around = [g.vertices[(at + m - 1) % m], g.vertices[(at + 1) % m]];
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
) -> Result<Polyhedron, RoofError> {
    if !heights_ok(base_z, eave_z, kind, ridge_h) {
        return Err(RoofError::BadHeight);
    }
    if let [outer] = rings
        && let Some(rect) = rectangle_of(outer)
    {
        return roof_solid(rect, base_z, eave_z, kind, ridge_h);
    }
    let l = layout(rings)?;
    let cleaned: Vec<Vec<V2>> = (0..l.rings.len()).map(|r| l.ring(r)).collect();
    // Also the simplicity check of every kind.
    let sk = Skeleton::build(&cleaned).map_err(skeleton_error)?;
    let n = l.pts.len();
    if sk.faces.len() != n
        || sk
            .faces
            .iter()
            .enumerate()
            .any(|(k, f)| f.edge != (k, l.next[k]) || f.vertices.len() < 3)
    {
        return Err(RoofError::Skeleton);
    }
    let solid = match kind {
        RoofKind::Flat => capped(&l, shell(&l, base_z, &vec![eave_z; n], &HashMap::new())).finish(),
        RoofKind::Shed => shed(&l, base_z, eave_z, ridge_h)?.finish(),
        RoofKind::Hip | RoofKind::Gable => {
            let time_max = sk.vertices.iter().map(|v| v[2]).fold(0.0, f64::max);
            if time_max.is_nan() || time_max <= MIN_SIDE_M {
                return Err(RoofError::Skeleton);
            }
            let hip = Hip {
                l: &l,
                sk: &sk,
                base_z,
                eave_z,
                ridge_h,
                time_max,
            };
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

/// The SPEC invariants: every loop has distinct points, every directed edge is
/// used once and its reverse once, faces are planar (holes included) and not
/// degenerate, no unused or duplicate points, positive volume.
fn validate(p: &Polyhedron) -> Result<(), RoofError> {
    let np = p.positions.len();
    if p.faces.len() != p.face_holes.len()
        || np < 4
        || p.positions.iter().flatten().any(|c| !c.is_finite())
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
                let (a, b) = (at(lp[k]), at(lp[(k + 1) % m]));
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
        let twice_area = dot3(normal, normal).sqrt();
        if twice_area.is_nan() || twice_area < 2.0 * MIN_FACE_AREA_M2 {
            return Err(RoofError::Invalid);
        }
        let unit = [
            normal[0] / twice_area,
            normal[1] / twice_area,
            normal[2] / twice_area,
        ];
        let c0 = at(outer[0]);
        let flat = loops
            .iter()
            .flat_map(|lp| lp.iter())
            .all(|&i| dot3(sub3(at(i), c0), unit).abs() <= PLANE_TOL_M);
        if !flat {
            return Err(RoofError::Invalid);
        }
    }
    if edges
        .iter()
        .any(|(&(a, b), &c)| c != 1 || edges.get(&(b, a)) != Some(&1))
        || used.contains(&false)
        || six_volume.is_nan()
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
