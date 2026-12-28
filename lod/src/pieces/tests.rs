//! Random footprints, cuts and planes. The volume of every solid is compared
//! with an integral of the roof height made without the builder: the outline
//! is clipped by each part and by the region where each plane is the lowest.

use std::collections::HashMap;

use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, TestRng, TestRunner};

use super::{
    Border, Borders, Cell, Edges, GRID, Plan, RoofPiece, absorb_thin, build, crosses, dissolve,
    to_grid,
};
use crate::{Polyhedron, RECT_TOL_M, RoofError, V2, seg_dist};

/// Sutherland-Hodgman against the half-plane `f >= 0` (`f > 0` if `strict`).
fn clipped(poly: &[V2], f: &dyn Fn(V2) -> f64, strict: bool) -> Vec<V2> {
    let keep = |v: f64| if strict { v > 0.0 } else { v >= 0.0 };
    let mut out = Vec::new();
    for k in 0..poly.len() {
        let (a, b) = (poly[k], poly[(k + 1) % poly.len()]);
        let (fa, fb) = (f(a), f(b));
        if keep(fa) {
            out.push(a);
        }
        if keep(fa) != keep(fb) {
            let t = fa / (fa - fb);
            out.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
        }
    }
    out
}

/// Signed integral of `z - base` over a polygon: a linear height integrates to
/// its value at the centroid times the area.
fn integral(poly: &[V2], z: [f64; 3], base: f64) -> f64 {
    let Some(&o) = poly.first() else {
        return 0.0;
    };
    let (mut area, mut mx, mut my) = (0.0, 0.0, 0.0);
    for k in 0..poly.len() {
        let (p, q) = (poly[k], poly[(k + 1) % poly.len()]);
        let (a, b) = ([p[0] - o[0], p[1] - o[1]], [q[0] - o[0], q[1] - o[1]]);
        let w = (a[0] * b[1] - a[1] * b[0]) / 2.0;
        area += w;
        mx += w * (a[0] + b[0]) / 3.0;
        my += w * (a[1] + b[1]) / 3.0;
    }
    area * (z[0] + z[1] * o[0] + z[2] * o[1] - base) + z[1] * mx + z[2] * my
}

fn shoelace(r: &[V2]) -> f64 {
    integral(r, [1.0, 0.0, 0.0], 0.0)
}

/// The volume under the roof, for parts that do not overlap.
fn roof_volume(rings: &[Vec<V2>], base: f64, pieces: &[RoofPiece]) -> f64 {
    let mut total = 0.0;
    for piece in pieces {
        for (r, ring) in rings.iter().enumerate() {
            let mut inside = ring.clone();
            for k in 0..4 {
                let (a, b) = (piece.quad[k], piece.quad[(k + 1) % 4]);
                let f = move |p: V2| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
                inside = clipped(&inside, &f, false);
            }
            for (i, z) in piece.planes.iter().enumerate() {
                let mut low = inside.clone();
                for (j, q) in piece.planes.iter().enumerate() {
                    if i != j {
                        let f = |p: V2| q[0] - z[0] + (q[1] - z[1]) * p[0] + (q[2] - z[2]) * p[1];
                        // Equal planes count once.
                        low = clipped(&low, &f, j < i);
                    }
                }
                // Outer rings add, courtyards subtract, however they wind.
                let sign = shoelace(ring).signum() * if r == 0 { 1.0 } else { -1.0 };
                total += sign * integral(&low, *z, base);
            }
        }
    }
    total
}

fn volume(p: &Polyhedron) -> f64 {
    let o = p.positions[0];
    let mut six = 0.0;
    for (f, holes) in p.faces.iter().zip(&p.face_holes) {
        for lp in std::iter::once(f).chain(holes) {
            for k in 1..lp.len() - 1 {
                let [a, b, c] = [lp[0], lp[k], lp[k + 1]].map(|i| {
                    let q = p.positions[i];
                    [q[0] - o[0], q[1] - o[1], q[2] - o[2]]
                });
                six += a[0] * (b[1] * c[2] - b[2] * c[1])
                    + a[1] * (b[2] * c[0] - b[0] * c[2])
                    + a[2] * (b[0] * c[1] - b[1] * c[0]);
            }
        }
    }
    six / 6.0
}

/// Closed and planar, checked apart from the builder's own validator.
fn check(p: &Polyhedron) {
    let mut edges: HashMap<(usize, usize), u32> = HashMap::new();
    for (f, holes) in p.faces.iter().zip(&p.face_holes) {
        let mut n = [0.0; 3];
        let o = p.positions[f[0]];
        let rel = |i: usize| {
            let q = p.positions[i];
            [q[0] - o[0], q[1] - o[1], q[2] - o[2]]
        };
        for lp in std::iter::once(f).chain(holes) {
            for k in 0..lp.len() {
                let (i, j) = (lp[k], lp[(k + 1) % lp.len()]);
                *edges.entry((i, j)).or_default() += 1;
                let (a, b) = (rel(i), rel(j));
                n[0] += (a[1] - b[1]) * (a[2] + b[2]);
                n[1] += (a[2] - b[2]) * (a[0] + b[0]);
                n[2] += (a[0] - b[0]) * (a[1] + b[1]);
            }
        }
        let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        for &i in std::iter::once(f).chain(holes).flatten() {
            let a = rel(i);
            let off = (a[0] * n[0] + a[1] * n[1] + a[2] * n[2]).abs() / l;
            assert!(off <= 2.0 * crate::PLANE_TOL_M, "not planar by {off}");
        }
    }
    for (&(a, b), &n) in &edges {
        assert_eq!((n, edges.get(&(b, a))), (1, Some(&1)), "edge {a} {b}");
    }
}

type P3 = [f64; 3];

fn minus(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot3(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Unit Newell normal of a face, about its first point.
fn normal(p: &Polyhedron, i: usize) -> P3 {
    let o = p.positions[p.faces[i][0]];
    let mut n = [0.0; 3];
    for lp in std::iter::once(&p.faces[i]).chain(&p.face_holes[i]) {
        for k in 0..lp.len() {
            let a = minus(p.positions[lp[k]], o);
            let b = minus(p.positions[lp[(k + 1) % lp.len()]], o);
            n[0] += (a[1] - b[1]) * (a[2] + b[2]);
            n[1] += (a[2] - b[2]) * (a[0] + b[0]);
            n[2] += (a[0] - b[0]) * (a[1] + b[1]);
        }
    }
    let l = dot3(n, n).sqrt();
    n.map(|c| c / l)
}

/// The two axes to keep when a face with normal `n` is looked at flat.
fn axes(n: P3) -> (usize, usize) {
    let drop = (0..3)
        .max_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs()))
        .unwrap();
    ((drop + 1) % 3, (drop + 2) % 3)
}

/// Even-odd over all loops of face `i`, on the axes `(u, v)`.
fn in_face(p: &Polyhedron, i: usize, q: P3, (u, v): (usize, usize)) -> bool {
    let mut odd = false;
    for lp in std::iter::once(&p.faces[i]).chain(&p.face_holes[i]) {
        for k in 0..lp.len() {
            let (a, b) = (p.positions[lp[k]], p.positions[lp[(k + 1) % lp.len()]]);
            if (a[v] > q[v]) != (b[v] > q[v])
                && a[u] + (q[v] - a[v]) / (b[v] - a[v]) * (b[u] - a[u]) > q[u]
            {
                odd = !odd;
            }
        }
    }
    odd
}

/// No point lies on an edge or inside the area of a face it is not a corner
/// of, and no face's boundary crosses itself.
fn check_apart(p: &Polyhedron) {
    for i in 0..p.faces.len() {
        let loops: Vec<&Vec<usize>> = std::iter::once(&p.faces[i])
            .chain(&p.face_holes[i])
            .collect();
        let n = normal(p, i);
        let ax = axes(n);
        let edges: Vec<(usize, usize)> = loops
            .iter()
            .flat_map(|l| (0..l.len()).map(move |k| (l[k], l[(k + 1) % l.len()])))
            .collect();
        let side = |a: usize, b: usize, c: usize| {
            let [a, b, c] = [a, b, c].map(|x| p.positions[x]);
            let (u, v) = ax;
            (b[u] - a[u]) * (c[v] - a[v]) - (b[v] - a[v]) * (c[u] - a[u])
        };
        for &(a, b) in &edges {
            for &(c, d) in &edges {
                let shared = a == c || a == d || b == c || b == d;
                assert!(
                    shared
                        || side(a, b, c) * side(a, b, d) >= 0.0
                        || side(c, d, a) * side(c, d, b) >= 0.0,
                    "face {i} crosses itself"
                );
            }
        }
        let c0 = p.positions[p.faces[i][0]];
        for (v, &q) in p.positions.iter().enumerate() {
            if loops.iter().any(|l| l.contains(&v)) || dot3(minus(q, c0), n).abs() > RECT_TOL_M {
                continue;
            }
            let mut near = f64::INFINITY;
            for &(a, b) in &edges {
                let (a, b) = (p.positions[a], p.positions[b]);
                let ab = minus(b, a);
                let t = (dot3(minus(q, a), ab) / dot3(ab, ab)).clamp(0.0, 1.0);
                let off = minus(minus(q, a), ab.map(|c| c * t));
                near = near.min(dot3(off, off).sqrt());
            }
            assert!(near > RECT_TOL_M, "point {q:?} on an edge of face {i}");
            // A hair past an edge is not inside.
            assert!(
                near <= 2.0 * RECT_TOL_M || !in_face(p, i, q, ax),
                "point {q:?} inside face {i}"
            );
        }
    }
}

/// The height the parts say at `p`, if `p` is over 1 cm from every part side.
fn said(pieces: &[RoofPiece], p: V2) -> Option<f64> {
    let mut found = None;
    for piece in pieces {
        let q = piece.quad;
        if (0..4).any(|k| seg_dist(p, q[k], q[(k + 1) % 4]) < 0.01) {
            return None;
        }
        let inside = (0..4).all(|k| {
            let (a, b) = (q[k], q[(k + 1) % 4]);
            (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) > 0.0
        });
        if inside && found.is_none() {
            found = Some(
                piece
                    .planes
                    .iter()
                    .map(|z| z[0] + z[1] * p[0] + z[2] * p[1])
                    .fold(f64::INFINITY, f64::min),
            );
        }
    }
    found
}

/// The roof of the solid is where the parts say, at random plan points.
fn check_heights(p: &Polyhedron, rings: &[Vec<V2>], pieces: &[RoofPiece]) {
    let all = || rings.iter().flatten();
    let lo: V2 = std::array::from_fn(|k| all().map(|q| q[k]).fold(f64::INFINITY, f64::min));
    let hi: V2 = std::array::from_fn(|k| all().map(|q| q[k]).fold(f64::NEG_INFINITY, f64::max));
    let roofs: Vec<(usize, P3)> = (0..p.faces.len())
        .map(|i| (i, normal(p, i)))
        .filter(|f| f.1[2] > 0.1)
        .collect();
    for k in 0..200 {
        // A fixed scatter (the golden ratio and its square).
        let f = [0.618_034, 0.381_966_7].map(|g: f64| (f64::from(k) * g + 0.5 * g).fract());
        let q: V2 = std::array::from_fn(|k| lo[k] + f[k] * (hi[k] - lo[k]));
        let in_rings = crate::fit::inside(rings, q)
            && rings
                .iter()
                .all(|r| (0..r.len()).all(|k| seg_dist(q, r[k], r[(k + 1) % r.len()]) > 0.01));
        let Some(want) = said(pieces, q).filter(|_| in_rings) else {
            continue;
        };
        let got: Vec<f64> = roofs
            .iter()
            .filter(|&&(i, _)| in_face(p, i, [q[0], q[1], 0.0], (0, 1)))
            .map(|&(i, n)| {
                let o = p.positions[p.faces[i][0]];
                o[2] - (n[0] * (q[0] - o[0]) + n[1] * (q[1] - o[1])) / n[2]
            })
            .collect();
        assert!(
            got.len() == 1 && (got[0] - want).abs() < 1e-4,
            "at {q:?}: {got:?}, want {want}"
        );
    }
}

/// Far under every plane, so that no random roof reaches the ground.
const BASE: f64 = -200.0;

#[derive(Debug, Clone)]
struct Case {
    rings: Vec<Vec<V2>>,
    pieces: Vec<RoofPiece>,
}

fn footprint() -> impl Strategy<Value = Vec<Vec<V2>>> {
    let size = (8.0..30.0f64, 8.0..30.0f64, 0.2..0.45f64, 0.55..0.8f64);
    (0..6usize, size, prop::collection::vec(0.35..1.0f64, 10)).prop_map(
        |(shape, (w, h, a, b), star)| {
            let (x1, x2, y1, y2) = (w * a, w * b, h * a, h * b);
            let outer = match shape {
                0 => vec![[0.0, 0.0], [w, 0.0], [w, y1], [x1, y1], [x1, h], [0.0, h]],
                1 => vec![
                    [x1, 0.0],
                    [x2, 0.0],
                    [x2, y1],
                    [w, y1],
                    [w, h],
                    [0.0, h],
                    [0.0, y1],
                    [x1, y1],
                ],
                2 => vec![
                    [0.0, 0.0],
                    [w, 0.0],
                    [w, h],
                    [x2, h],
                    [x2, y1],
                    [x1, y1],
                    [x1, h],
                    [0.0, h],
                ],
                3 => vec![
                    [x1, 0.0],
                    [x2, 0.0],
                    [x2, y1],
                    [w, y1],
                    [w, y2],
                    [x2, y2],
                    [x2, h],
                    [x1, h],
                    [x1, y2],
                    [0.0, y2],
                    [0.0, y1],
                    [x1, y1],
                ],
                4 => (0..star.len())
                    .map(|k| {
                        let t = k as f64 / star.len() as f64 * std::f64::consts::TAU;
                        [
                            w / 2.0 * (1.0 + star[k] * t.cos()),
                            h / 2.0 * (1.0 + star[k] * t.sin()),
                        ]
                    })
                    .collect(),
                _ => vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]],
            };
            let mut rings = vec![outer];
            if shape == 5 {
                rings.push(vec![[x1, y1], [x2, y1], [x2, y2], [x1, y2]]);
            }
            rings
        },
    )
}

/// Guillotine cuts of the box, each leaf as `(lo, hi)`.
fn leaves(lo: V2, hi: V2, cuts: &[(usize, bool, f64)]) -> Vec<(V2, V2)> {
    let mut out = vec![(lo, hi)];
    for &(which, along_y, at) in cuts {
        let i = which % out.len();
        let (lo, hi) = out[i];
        let k = usize::from(along_y);
        let c = lo[k] + at * (hi[k] - lo[k]);
        let (mut a, mut b) = (hi, lo);
        (a[k], b[k]) = (c, c);
        out[i] = (lo, a);
        out.push((b, hi));
    }
    out
}

/// Flat, shed, gable or hip planes over a leaf.
fn planes(lo: V2, hi: V2, kind: usize, z: f64, s: f64, t: f64) -> Vec<[f64; 3]> {
    let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    // Rising with slope `s` from the middle of the leaf in direction `d`.
    let plane = |d: V2, s: f64, rise: f64| {
        [
            z + rise - s * (d[0] * mid[0] + d[1] * mid[1]),
            s * d[0],
            s * d[1],
        ]
    };
    let gable = [plane([1.0, 0.0], s, 0.0), plane([-1.0, 0.0], s, 0.0)];
    match kind {
        0 => vec![[z, 0.0, 0.0]],
        1 => vec![plane([t.signum(), 0.0], s, 0.0)],
        2 => gable.to_vec(),
        _ => [
            gable.to_vec(),
            vec![plane([0.0, 1.0], s, t), plane([0.0, -1.0], s, t)],
        ]
        .concat(),
    }
}

fn case() -> impl Strategy<Value = Case> {
    let cuts = prop::collection::vec((0..8usize, any::<bool>(), 0.2..0.8f64), 0..5);
    let roofs = prop::collection::vec((0..4usize, 0.0..6.0f64, 0.05..2.0f64, -2.0..2.0f64), 5);
    let pose = (0.0..6.3f64, -1000.0..1000.0f64, -1000.0..1000.0f64);
    (footprint(), cuts, roofs, pose).prop_map(|(rings, cuts, roofs, (turn, x, y))| {
        let (s, c) = turn.sin_cos();
        let pose = |p: V2| [x + p[0] * c - p[1] * s, y + p[0] * s + p[1] * c];
        let pieces = leaves([-1.0, -1.0], [31.0, 31.0], &cuts)
            .into_iter()
            .zip(roofs)
            .map(|((lo, hi), (kind, z, slope, t))| {
                let quad = [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]].map(pose);
                // The planes are made before the pose, then turned with it.
                let planes = planes(lo, hi, kind, z, slope, t)
                    .iter()
                    .map(|q| {
                        let (gx, gy) = (q[1] * c - q[2] * s, q[1] * s + q[2] * c);
                        [q[0] - gx * x - gy * y, gx, gy]
                    })
                    .collect();
                RoofPiece { quad, planes }
            })
            .collect();
        let rings = rings
            .iter()
            .map(|r| r.iter().map(|&p| pose(p)).collect())
            .collect();
        Case { rings, pieces }
    })
}

/// Over a fixed seed: every solid returned is closed, planar and has the
/// right volume; at least 95 % of the cases give one.
#[test]
fn random_cases_are_closed_and_have_the_integral_volume() {
    // 64 like the other property tests, unless PROPTEST_CASES says otherwise.
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(64u32);
    let mut runner = TestRunner::new_with_rng(
        Config::default(),
        TestRng::deterministic_rng(Config::default().rng_algorithm),
    );
    let strategy = case();
    let (mut built, mut exact_built) = (0u32, 0u32);
    let mut refused: HashMap<String, u32> = HashMap::new();
    for n in 0..cases {
        let Case { rings, pieces } = strategy.new_tree(&mut runner).unwrap().current();
        let want = roof_volume(&rings, BASE, &pieces);
        let tol = 1e-4f64.max(1e-6 * want);
        // Roof heights of the unmerged solid, for the bound below.
        let mut heights: Vec<f64> = Vec::new();
        match build(&rings, BASE, &pieces, false) {
            Ok((p, _)) => {
                heights.extend(roof(&p));
                exact_built += 1;
                check(&p);
                check_apart(&p);
                check_heights(&p, &rings, &pieces);
                let got = volume(&p);
                assert!((got - want).abs() <= tol, "case {n}: {got} vs {want}");
            }
            Err(e) => *refused.entry(format!("exact {e:?}")).or_default() += 1,
        }
        match build(&rings, BASE, &pieces, true) {
            Ok((p, moved)) => {
                built += 1;
                check(&p);
                check_apart(&p);
                // Thin cells that changed plane have another height.
                if moved == 0.0 {
                    check_heights(&p, &rings, &pieces);
                }
                heights.extend(roof(&p));
                let range = heights.iter().fold(f64::NEG_INFINITY, |m, &v| m.max(v))
                    - heights.iter().fold(f64::INFINITY, |m, &v| m.min(v));
                let (got, bound) = (volume(&p), moved * range + tol);
                assert!(
                    (got - want).abs() <= bound,
                    "case {n}: {got} vs {want}, {moved}"
                );
            }
            Err(e) => *refused.entry(format!("merged {e:?}")).or_default() += 1,
        }
    }
    println!("{cases} cases: {built} built, {exact_built} without merging; refused {refused:?}");
    assert!(built * 100 >= cases * 95, "{built} of {cases}: {refused:?}");
}

/// Heights of the points above the ground.
fn roof(p: &Polyhedron) -> impl Iterator<Item = f64> + '_ {
    p.positions.iter().map(|q| q[2]).filter(|&z| z > BASE)
}

const T: f64 = RECT_TOL_M;

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> [V2; 4] {
    [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

fn part(quad: [V2; 4], plane: [f64; 3]) -> RoofPiece {
    RoofPiece {
        quad,
        planes: vec![plane],
    }
}

/// Parts that meet in the ways cuts of a box never do: heights that cross
/// within a tolerance of a seam's end, a part touching an outline side at a
/// corner, and a part side a hair off another.
fn joint() -> impl Strategy<Value = Case> {
    let seam = (2.0..8.0f64, 1.0..3.0f64, 0.5..3.0f64, -3.0..3.0f64).prop_map(|(c, s, u, k)| {
        let end = 40.0;
        vec![
            part(rect(0.0, 0.0, c, 10.0), [end + 10.0 * s, 0.0, -s]),
            // Ends `k` tolerances over the other at y = 10.
            part(rect(c, 0.0, 10.0, 10.0), [end + k * T - 10.0 * u, 0.0, u]),
        ]
    });
    let diamond = (3.0..7.0f64, 0.5..2.5f64, 1.0..9.0f64).prop_map(|(x, r, z)| {
        let quad = [[x, 0.0], [x + r, r], [x, 2.0 * r], [x - r, r]];
        vec![
            part(quad, [z, 0.0, 0.0]),
            part(rect(0.0, 0.0, 10.0, 10.0), [10.0, 0.0, 0.0]),
        ]
    });
    let hair = (3.0..6.0f64, 1.05..3.0f64, 1.0..4.0f64).prop_map(|(c, k, y)| {
        vec![
            part(rect(0.0, 0.0, c, 10.0), [10.0, 0.0, 0.0]),
            part(rect(c + k * T, y, c + 3.0, y + 2.0), [7.0, 0.0, 0.0]),
            part(rect(c, 0.0, 10.0, 10.0), [4.0, 0.0, 0.0]),
        ]
    });
    let pose = (0.0..6.3f64, -100.0..100.0f64, -100.0..100.0f64);
    let outline = prop::bool::ANY;
    (prop_oneof![seam, diamond, hair], pose, outline).prop_map(
        |(mut pieces, (turn, x, y), step)| {
            let (s, c) = turn.sin_cos();
            let pose = |p: V2| [x + p[0] * c - p[1] * s, y + p[0] * s + p[1] * c];
            for piece in &mut pieces {
                piece.quad = piece.quad.map(pose);
                for q in &mut piece.planes {
                    let (gx, gy) = (q[1] * c - q[2] * s, q[1] * s + q[2] * c);
                    *q = [q[0] - gx * x - gy * y, gx, gy];
                }
            }
            // A rectangle, or one with a small step in its right side.
            let ring = if step {
                vec![
                    [0.0, 0.0],
                    [9.0, 0.0],
                    [9.0, 5.0],
                    [10.0, 5.0],
                    [10.0, 10.0],
                    [0.0, 10.0],
                ]
            } else {
                vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]
            };
            let rings = vec![ring.into_iter().map(pose).collect()];
            Case { rings, pieces }
        },
    )
}

/// Refusing is fine here; a solid that is returned has to be right.
#[test]
fn random_joints_are_sound() {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(64u32)
        .max(256);
    let mut runner = TestRunner::new_with_rng(
        Config::default(),
        TestRng::deterministic_rng(Config::default().rng_algorithm),
    );
    let strategy = joint();
    let mut built = 0u32;
    for _ in 0..cases {
        let Case { rings, pieces } = strategy.new_tree(&mut runner).unwrap().current();
        if let Ok((p, moved)) = build(&rings, 0.0, &pieces, true) {
            built += 1;
            check(&p);
            check_apart(&p);
            if moved == 0.0 {
                check_heights(&p, &rings, &pieces);
            }
        }
    }
    assert!(built * 3 >= cases, "{built} of {cases}");
}

fn square() -> Vec<Vec<V2>> {
    vec![rect(0.0, 0.0, 10.0, 10.0).to_vec()]
}

/// A solid that is right, or a refusal.
fn sound_or_invalid(rings: &[Vec<V2>], pieces: &[RoofPiece]) {
    match build(rings, 0.0, pieces, true) {
        Ok((p, _)) => {
            check(&p);
            check_apart(&p);
        }
        Err(e) => assert_eq!(e, RoofError::Invalid),
    }
}

#[test]
fn heights_that_swap_within_a_tolerance_of_a_corner() {
    let rings = vec![rect(0.0, 0.0, 4.0, 4.0).to_vec()];
    let pieces = [
        part(rect(0.0, 0.0, 2.0, 4.0), [10.0, 0.0, -1.5]),
        part(rect(2.0, 0.0, 4.0, 4.0), [2.0 + 1.5 * T, 0.0, 0.5]),
    ];
    sound_or_invalid(&rings, &pieces);
}

#[test]
fn heights_that_swap_when_a_third_part_takes_the_point() {
    let rings = vec![rect(0.0, 0.0, 4.0, 6.0).to_vec()];
    let pieces = [
        part(rect(0.0, 0.0, 2.0, 4.0), [10.0, 0.0, -1.5]),
        part(rect(2.0, 0.0, 4.0, 4.0), [2.0 + 0.9 * T, 0.0, 0.5]),
        part(rect(0.0, 4.0, 4.0, 6.0), [4.0 - 0.5 * T, 0.0, 0.0]),
    ];
    sound_or_invalid(&rings, &pieces);
}

#[test]
fn a_lower_part_touching_an_outline_side_at_a_corner() {
    let pieces = [
        part(
            [[5.0, 0.0], [7.0, 2.0], [5.0, 4.0], [3.0, 2.0]],
            [5.0, 0.0, 0.0],
        ),
        part(rect(0.0, 0.0, 10.0, 10.0), [10.0, 0.0, 0.0]),
    ];
    assert_eq!(
        build(&square(), 0.0, &pieces, true),
        Err(RoofError::Invalid)
    );
}

#[test]
fn a_courtyard_corner_on_or_almost_on_the_outline() {
    let whole = [part(rect(0.0, 0.0, 10.0, 10.0), [5.0, 0.0, 0.0])];
    for y in [0.0, 1e-6, T + 1e-9, T + 1.8e-9] {
        let mut rings = square();
        rings.push(vec![[4.0, 4.0], [6.0, 4.0], [5.0, y]]);
        assert_eq!(
            build(&rings, 0.0, &whole, true),
            Err(RoofError::NotSimple),
            "{y}"
        );
    }
}

#[test]
fn edges_that_cross_on_the_grid_only_are_split() {
    let low = 1.326 / GRID;
    for y in [low, low + 1e-16] {
        let xy: Vec<V2> = vec![
            [0.0, 0.49 / GRID],
            [1000.0, 1.51 / GRID],
            [100.0, 0.51 / GRID],
            [900.0, y],
        ];
        let mut plan = Plan {
            grid: xy.iter().map(|&p| to_grid(p)).collect(),
            xy,
            rings: Vec::new(),
            sides: Vec::new(),
        };
        let g = plan.grid.clone();
        assert!(crosses(g[0], g[1], g[2], g[3]));
        let edges = Edges::from([((0, 1), None), ((2, 3), None)]);
        let edges = plan.noded(edges).expect("noded");
        assert!(
            plan.xy
                .iter()
                .all(|p| p[0].abs() <= 1000.0 && p[1].abs() <= 1.0)
        );
        let g = &plan.grid;
        for &(a, b) in edges.keys() {
            for &(c, d) in edges.keys() {
                assert!(!crosses(g[a], g[b], g[c], g[d]), "{a} {b} crosses {c} {d}");
            }
        }
    }
}

#[test]
fn a_part_a_hair_off_an_earlier_one_does_not_lose_its_cell() {
    let rings = vec![vec![
        [0.0, 0.0],
        [9.0, 0.0],
        [9.0, 5.0],
        [9.1, 5.0],
        [9.1, 10.0],
        [0.0, 10.0],
    ]];
    let pieces = [
        part(rect(0.0, 0.0, 5.0, 10.0), [10.0, 0.0, 0.0]),
        part(rect(5.0 + 1.5 * T, 4.0, 8.0, 6.0), [7.0, 0.0, 0.0]),
        part(rect(5.0, 0.0, 9.1, 10.0), [4.0, 0.0, 0.0]),
    ];
    let (p, _) = build(&rings, 0.0, &pieces, true).expect("solid");
    check_heights(&p, &rings, &pieces);
    assert!((volume(&p) - 680.0).abs() < 1e-3, "{}", volume(&p));
}

#[test]
fn the_probe_of_a_thin_triangle_is_inside_it() {
    for k in 0..6300 {
        let (s, c) = (f64::from(k) * 0.001).sin_cos();
        let xy: Vec<V2> = [[0.0, 0.0], [10.0, 0.0], [5.0, 0.1]]
            .map(|p: V2| [p[0] * c - p[1] * s, p[0] * s + p[1] * c])
            .to_vec();
        let plan = Plan {
            grid: xy.iter().map(|&p| to_grid(p)).collect(),
            xy: xy.clone(),
            rings: Vec::new(),
            sides: Vec::new(),
        };
        let edges = Edges::from([((0, 1), None), ((1, 2), None), ((0, 2), None)]);
        let q = plan.probe(&[0, 1, 2], &edges).expect("probe");
        assert!(crate::fit::inside(&[xy], q), "angle {k}: {q:?}");
    }
}

#[test]
fn planes_that_nearly_meet_in_one_point() {
    let pieces = [RoofPiece {
        quad: rect(-1.0, -1.0, 11.0, 11.0),
        planes: vec![
            [10.0, 0.05, 0.0],
            [10.25 - 0.25 * T, 0.0, 0.0],
            [10.0, 0.0, 0.05],
            [10.75, -0.05, -0.05],
        ],
    }];
    let (p, _) = build(&square(), 0.0, &pieces, true).expect("solid");
    check(&p);
    check_apart(&p);
    check_heights(&p, &square(), &pieces);
}

#[test]
fn a_dissolved_chain_does_not_drift() {
    let xy: Vec<V2> = [0.0, 0.9, 2.7, 7.2, 16.2, 34.2, 70.2]
        .iter()
        .zip([0.0, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0])
        .map(|(&y, x)| [x, y * T])
        .collect();
    let plan = Plan {
        grid: xy.iter().map(|&p| to_grid(p)).collect(),
        xy: xy.clone(),
        rings: Vec::new(),
        sides: Vec::new(),
    };
    let edge = Border {
        left: Some(0),
        right: Some(1),
        side: None,
    };
    let mut borders: Borders = (0..xy.len() - 1).map(|i| ((i, i + 1), edge)).collect();
    dissolve(&plan, &mut borders, &[[5.0, 0.0, 0.0], [3.0, 0.0, 0.0]]);
    for &p in &xy {
        let off = borders
            .keys()
            .map(|&(a, b)| seg_dist(p, xy[a], xy[b]))
            .fold(f64::INFINITY, f64::min);
        assert!(off <= T, "{p:?} is {off} off");
    }
}

#[test]
fn a_cell_absorbed_twice_counts_once() {
    let xs = [0.0, 0.1, 0.25, 10.25];
    let xy: Vec<V2> = xs.iter().flat_map(|&x| [[x, 0.0], [x, 1.0]]).collect();
    let plan = Plan {
        grid: xy.iter().map(|&p| to_grid(p)).collect(),
        xy,
        rings: Vec::new(),
        sides: Vec::new(),
    };
    let cells: Vec<Cell> = (0..3)
        .map(|i| Cell {
            outer: vec![2 * i, 2 * i + 2, 2 * i + 3, 2 * i + 1],
            holes: Vec::new(),
            probe: [0.0, 0.0],
        })
        .collect();
    let mut label = vec![0, 1, 2];
    let moved = absorb_thin(&plan, &cells, &mut label);
    assert_eq!(label, [2, 2, 2]);
    assert!((moved - 0.25).abs() < 1e-6, "{moved}");
}
