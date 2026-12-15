//! `roof_solid_polygon`: L, T, U, H, plus and star footprints, courtyards.
//! Closed, planar, outward solids with volumes checked on their own.

use geo_straight_skeleton::Skeleton;
use proptest::prelude::*;
use std::collections::HashMap;
use wangungis_lod::{
    PLANE_TOL_M, Polyhedron, RoofError, RoofKind, Surface, classify, newell_normal, rectangle_of,
    roof_solid, roof_solid_polygon, semantics::ROOF_BUILD_MIN_Z,
};

type P3 = [f64; 3];
type V2 = [f64; 2];

const ALL: [RoofKind; 4] = [
    RoofKind::Flat,
    RoofKind::Shed,
    RoofKind::Gable,
    RoofKind::Hip,
];

fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: P3, b: P3) -> P3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Loops of a face: the outer one, then its holes.
fn loops(p: &Polyhedron, i: usize) -> Vec<&Vec<usize>> {
    std::iter::once(&p.faces[i])
        .chain(&p.face_holes[i])
        .collect()
}

/// Newell vector (twice the area vector) of a face with its holes.
fn newell(p: &Polyhedron, i: usize) -> P3 {
    let mut n = [0.0; 3];
    for lp in loops(p, i) {
        for k in 0..lp.len() {
            let (a, b) = (p.positions[lp[k]], p.positions[lp[(k + 1) % lp.len()]]);
            n[0] += (a[1] - b[1]) * (a[2] + b[2]);
            n[1] += (a[2] - b[2]) * (a[0] + b[0]);
            n[2] += (a[0] - b[0]) * (a[1] + b[1]);
        }
    }
    n
}

/// Volume by the divergence theorem, with the first point as origin; holes
/// are loops of opposite winding and count negative.
fn volume(p: &Polyhedron) -> f64 {
    let o = p.positions[0];
    let mut six = 0.0;
    for i in 0..p.faces.len() {
        for lp in loops(p, i) {
            for k in 1..lp.len() - 1 {
                let (a, b, c) = (
                    sub(p.positions[lp[0]], o),
                    sub(p.positions[lp[k]], o),
                    sub(p.positions[lp[k + 1]], o),
                );
                six += dot(a, cross(b, c));
            }
        }
    }
    six / 6.0
}

/// Closed, manifold, planar, no degenerate face, no duplicate or unused point,
/// positive volume. Panics with a reason otherwise.
fn check_solid(p: &Polyhedron) {
    assert_eq!(p.faces.len(), p.face_holes.len());
    let mut edges: HashMap<(usize, usize), u32> = HashMap::new();
    let mut used = vec![false; p.positions.len()];
    for i in 0..p.faces.len() {
        for lp in loops(p, i) {
            let mut distinct = (*lp).clone();
            distinct.sort_unstable();
            distinct.dedup();
            assert!(lp.len() >= 3 && distinct.len() == lp.len(), "loop {lp:?}");
            for k in 0..lp.len() {
                used[lp[k]] = true;
                *edges.entry((lp[k], lp[(k + 1) % lp.len()])).or_default() += 1;
            }
        }
        let n = newell(p, i);
        let twice = dot(n, n).sqrt();
        assert!(twice > 2e-6, "degenerate face {i}: {twice}");
        let unit = [n[0] / twice, n[1] / twice, n[2] / twice];
        let c0 = p.positions[p.faces[i][0]];
        for lp in loops(p, i) {
            for &q in lp {
                let off = dot(sub(p.positions[q], c0), unit).abs();
                assert!(off <= PLANE_TOL_M, "face {i} off its plane by {off}");
            }
        }
    }
    for (&(a, b), &n) in &edges {
        assert_eq!(n, 1, "edge {a}->{b} used {n} times");
        assert_eq!(edges.get(&(b, a)), Some(&1), "edge {a}->{b} has no mate");
    }
    assert!(used.iter().all(|&u| u), "unused point");
    for i in 0..p.positions.len() {
        for j in 0..i {
            assert_ne!(p.positions[i], p.positions[j], "duplicate point");
        }
    }
    assert!(volume(p) > 0.0, "volume {}", volume(p));
}

fn shoelace(r: &[V2]) -> f64 {
    (0..r.len())
        .map(|k| {
            let (a, b) = (r[k], r[(k + 1) % r.len()]);
            a[0] * b[1] - a[1] * b[0]
        })
        .sum::<f64>()
        / 2.0
}

/// Area of the footprint (outer minus holes) and its centroid.
fn area_centroid(rings: &[Vec<V2>]) -> (f64, V2) {
    let (mut area, mut cx, mut cy) = (0.0, 0.0, 0.0);
    for (k, r) in rings.iter().enumerate() {
        let sign = if k == 0 { 1.0 } else { -1.0 };
        let a = shoelace(r).abs();
        let (mut rx, mut ry, mut a6) = (0.0, 0.0, 0.0);
        for j in 0..r.len() {
            let (p, q) = (r[j], r[(j + 1) % r.len()]);
            let w = p[0] * q[1] - q[0] * p[1];
            rx += (p[0] + q[0]) * w;
            ry += (p[1] + q[1]) * w;
            a6 += w;
        }
        // Centroid of this ring; the sign of the ring's winding cancels.
        let (gx, gy) = (rx / (3.0 * a6), ry / (3.0 * a6));
        area += sign * a;
        cx += sign * a * gx;
        cy += sign * a * gy;
    }
    (area, [cx / area, cy / area])
}

/// Roof volume of a hip roof by integrating the skeleton's offset areas.
fn hip_roof_volume(rings: &[Vec<V2>], ridge_h: f64) -> f64 {
    let sk = Skeleton::build(rings).unwrap();
    let tmax = sk.vertices.iter().map(|v| v[2]).fold(0.0, f64::max);
    let area = |t: f64| -> f64 {
        match sk.offset(t) {
            Ok(rs) => rs.iter().map(|r| shoelace(r)).sum(),
            Err(_) => {
                assert!(t >= tmax * (1.0 - 1e-9), "offset({t}) failed, tmax {tmax}");
                0.0
            }
        }
    };
    let steps = 200;
    let h = tmax / steps as f64;
    let mut sum = area(0.0) + area(tmax);
    for k in 1..steps {
        sum += area(k as f64 * h) * if k % 2 == 1 { 4.0 } else { 2.0 };
    }
    ridge_h / tmax * sum * h / 3.0
}

fn max_z(p: &Polyhedron) -> f64 {
    p.positions
        .iter()
        .map(|q| q[2])
        .fold(f64::NEG_INFINITY, f64::max)
}

fn min_z(p: &Polyhedron) -> f64 {
    p.positions
        .iter()
        .map(|q| q[2])
        .fold(f64::INFINITY, f64::min)
}

/// Faces whose normal is horizontal and that have a point over the eave: the
/// gable walls.
fn gable_walls(p: &Polyhedron, eave: f64) -> Vec<usize> {
    (0..p.faces.len())
        .filter(|&i| {
            let n = newell(p, i);
            let len = dot(n, n).sqrt();
            n[2].abs() <= 1e-9 * len && p.faces[i].iter().any(|&q| p.positions[q][2] > eave + 1e-6)
        })
        .collect()
}

/// Checks everything that holds for any footprint and kind. `rings` are the
/// input rings.
fn check_roof(p: &Polyhedron, rings: &[Vec<V2>], kind: RoofKind, base: f64, eave: f64, ridge: f64) {
    check_solid(p);
    assert!((min_z(p) - base).abs() <= 1e-9, "bottom");
    let (area, centroid) = area_centroid(rings);
    let prism = area * (eave - base);
    let v = volume(p);
    let tol = |want: f64| 1e-6 * want.abs().max(1.0);
    match kind {
        RoofKind::Flat => {
            assert!((max_z(p) - eave).abs() <= 1e-9);
            assert!((v - prism).abs() <= tol(prism), "flat {v} vs {prism}");
        }
        RoofKind::Shed => {
            assert!((max_z(p) - (eave + ridge)).abs() <= 1e-9, "shed top");
            // Linear plane: volume over the footprint is area times the
            // height at the centroid.
            let (a, b) = longest_edge(&rings[0]);
            let u = [b[0] - a[0], b[1] - a[1]];
            let l = u[0].hypot(u[1]);
            // The ring may be wound either way; the plane rises into the
            // footprint.
            let side = if shoelace(&rings[0]) > 0.0 { 1.0 } else { -1.0 };
            let inward = [-u[1] / l * side, u[0] / l * side];
            let d = |q: V2| (q[0] - a[0]) * inward[0] + (q[1] - a[1]) * inward[1];
            let lo = rings[0].iter().map(|&q| d(q)).fold(f64::INFINITY, f64::min);
            let hi = rings[0]
                .iter()
                .map(|&q| d(q))
                .fold(f64::NEG_INFINITY, f64::max);
            let want = prism + area * ridge * (d(centroid) - lo) / (hi - lo);
            assert!((v - want).abs() <= tol(want), "shed {v} vs {want}");
        }
        RoofKind::Hip => {
            assert!((max_z(p) - (eave + ridge)).abs() <= 1e-9, "hip top");
            let want = prism + hip_roof_volume(rings, ridge);
            assert!(
                (v - want).abs() <= 1e-3 * want,
                "hip {v} vs integral {want}"
            );
        }
        RoofKind::Gable => {
            assert!((max_z(p) - (eave + ridge)).abs() <= 1e-9, "gable top");
            // A gable only adds to the hip.
            let hip = prism + hip_roof_volume(rings, ridge);
            assert!(v >= hip * (1.0 - 1e-3), "gable {v} under hip {hip}");
        }
        RoofKind::Mansard => unreachable!("mansard is rectangle-only, see roof.rs"),
    }
    if kind != RoofKind::Flat {
        let up = (0..p.faces.len()).any(|i| {
            let n = newell(p, i);
            n[2] > 1e-6 * dot(n, n).sqrt()
        });
        assert!(up, "no sloped roof face");
    }
}

fn longest_edge(r: &[V2]) -> (V2, V2) {
    let mut best = (r[0], r[1 % r.len()]);
    let mut best_len = -1.0;
    for k in 0..r.len() {
        let (a, b) = (r[k], r[(k + 1) % r.len()]);
        let l = (b[0] - a[0]).hypot(b[1] - a[1]);
        if l > best_len {
            best_len = l;
            best = (a, b);
        }
    }
    best
}

fn place(shape: &[V2], angle: f64, at: V2) -> Vec<V2> {
    let (s, k) = angle.sin_cos();
    shape
        .iter()
        .map(|p| [at[0] + p[0] * k - p[1] * s, at[1] + p[0] * s + p[1] * k])
        .collect()
}

// Rectilinear shapes, counter-clockwise, from the origin.

fn l_shape(w: f64, h: f64, a: f64, b: f64) -> Vec<V2> {
    vec![[0.0, 0.0], [w, 0.0], [w, a], [b, a], [b, h], [0.0, h]]
}

fn t_shape(w: f64, a: f64, stem: f64, x0: f64, h1: f64) -> Vec<V2> {
    vec![
        [x0, 0.0],
        [x0 + stem, 0.0],
        [x0 + stem, h1],
        [w, h1],
        [w, h1 + a],
        [0.0, h1 + a],
        [0.0, h1],
        [x0, h1],
    ]
}

fn u_shape(w: f64, h: f64, a: f64, p1: f64, p2: f64) -> Vec<V2> {
    vec![
        [0.0, 0.0],
        [w, 0.0],
        [w, h],
        [w - p2, h],
        [w - p2, a],
        [p1, a],
        [p1, h],
        [0.0, h],
    ]
}

fn h_shape(w: f64, h: f64, p: f64, y0: f64, c: f64) -> Vec<V2> {
    vec![
        [0.0, 0.0],
        [p, 0.0],
        [p, y0],
        [w - p, y0],
        [w - p, 0.0],
        [w, 0.0],
        [w, h],
        [w - p, h],
        [w - p, y0 + c],
        [p, y0 + c],
        [p, h],
        [0.0, h],
    ]
}

fn plus_shape(arm: f64, w: f64) -> Vec<V2> {
    let (a, b) = (arm, arm + w);
    let c = arm + w + arm;
    vec![
        [a, 0.0],
        [b, 0.0],
        [b, a],
        [c, a],
        [c, b],
        [b, b],
        [b, c],
        [a, c],
        [a, b],
        [0.0, b],
        [0.0, a],
        [a, a],
    ]
}

/// A star-shaped simple polygon: one corner in every angular sector, so the
/// corners stay in order around the middle.
fn star(radii: &[f64], jitter: &[f64]) -> Vec<V2> {
    let n = radii.len();
    (0..n)
        .map(|k| {
            let ang = std::f64::consts::TAU * (k as f64 + 0.6 * jitter[k]) / n as f64;
            [radii[k] * ang.cos(), radii[k] * ang.sin()]
        })
        .collect()
}

fn pose() -> impl Strategy<Value = (f64, V2)> {
    (
        0.0..std::f64::consts::TAU,
        (-2000.0..2000.0f64, -2000.0..2000.0f64),
    )
        .prop_map(|(a, (x, y))| (a, [x, y]))
}

fn rectilinear() -> impl Strategy<Value = Vec<V2>> {
    prop_oneof![
        (2.0..10.0f64, 2.0..10.0f64, 2.0..30.0f64, 2.0..30.0f64)
            .prop_map(|(a, b, dw, dh)| l_shape(b + dw, a + dh, a, b)),
        (
            3.0..12.0f64,
            2.0..8.0f64,
            2.0..8.0f64,
            1.0..20.0f64,
            0.0..1.0f64
        )
            .prop_map(|(w, a, stem, h1, f)| {
                let w = w + stem + 2.0;
                let x0 = 1.0 + f * (w - stem - 2.0);
                t_shape(w, a, stem, x0, h1 + 1.0)
            }),
        (
            2.0..8.0f64,
            2.0..8.0f64,
            2.0..8.0f64,
            2.0..8.0f64,
            1.0..20.0f64
        )
            .prop_map(|(p1, p2, a, g, dh)| {
                let w = p1 + p2 + g;
                u_shape(w, a + 1.0 + dh, a, p1, p2)
            }),
        (
            2.0..6.0f64,
            3.0..12.0f64,
            1.0..6.0f64,
            2.0..6.0f64,
            2.0..10.0f64
        )
            .prop_map(|(p, gap, y0, c, up)| {
                let h = y0 + c + up;
                h_shape(2.0 * p + gap, h, p, y0, c)
            }),
        (2.0..12.0f64, 2.0..8.0f64).prop_map(|(arm, w)| plus_shape(arm, w)),
    ]
}

fn stars() -> impl Strategy<Value = Vec<V2>> {
    (5usize..=12).prop_flat_map(|n| {
        (
            proptest::collection::vec(4.0..20.0f64, n),
            proptest::collection::vec(0.0..1.0f64, n),
        )
            .prop_map(|(r, j)| star(&r, &j))
    })
}

fn courtyards() -> impl Strategy<Value = Vec<Vec<V2>>> {
    (
        8.0..40.0f64,
        8.0..40.0f64,
        2.0..6.0f64,
        2.0..6.0f64,
        2.0..6.0f64,
        2.0..6.0f64,
    )
        .prop_map(|(w, h, l, r, b, t)| {
            let outer = vec![
                [0.0, 0.0],
                [w + l + r, 0.0],
                [w + l + r, h + b + t],
                [0.0, h + b + t],
            ];
            // Clockwise hole, margins l, r, b, t.
            let hole = vec![[l, b], [l, b + h], [l + w, b + h], [l + w, b]];
            vec![outer, hole]
        })
}

fn heights() -> impl Strategy<Value = (f64, f64, f64)> {
    (-50.0..50.0f64, 1.0..30.0f64, 0.5..15.0f64)
}

/// Slope (rise over run) of every face of a hip or gable roof: ridge height
/// over the skeleton's largest time. 80 degrees is a slope of 5.67.
fn hip_slope(rings: &[Vec<V2>], ridge_h: f64) -> f64 {
    let sk = Skeleton::build(rings).unwrap();
    ridge_h / sk.vertices.iter().map(|v| v[2]).fold(0.0, f64::max)
}

/// Slope (rise over run) of the steepest roof face: the shed plane rises
/// `ridge` over the footprint's extent across the longest edge; hip and gable
/// faces all have `ridge` over the skeleton's largest time. Flat has none.
fn slope(rings: &[Vec<V2>], kind: RoofKind, ridge: f64) -> Option<f64> {
    match kind {
        RoofKind::Flat => None,
        RoofKind::Shed => {
            let (a, b) = longest_edge(&rings[0]);
            let u = [b[0] - a[0], b[1] - a[1]];
            let l = u[0].hypot(u[1]);
            let side = if shoelace(&rings[0]) > 0.0 { 1.0 } else { -1.0 };
            let inward = [-u[1] / l * side, u[0] / l * side];
            let d = |q: &V2| (q[0] - a[0]) * inward[0] + (q[1] - a[1]) * inward[1];
            let lo = rings[0].iter().map(d).fold(f64::INFINITY, f64::min);
            let hi = rings[0].iter().map(d).fold(f64::NEG_INFINITY, f64::max);
            Some(ridge / (hi - lo))
        }
        RoofKind::Hip | RoofKind::Gable => Some(hip_slope(rings, ridge)),
        RoofKind::Mansard => unreachable!("mansard is rectangle-only"),
    }
}

/// tan 80 degrees is 5.6713. Under this a roof must build; over it, refused.
const OK_SLOPE: f64 = 5.6;

/// The roof, or `None` when it is refused as too steep. Flat is never too
/// steep; any other kind only when its slope is over [`OK_SLOPE`]; at or
/// under it the roof must build. No other error is ever right.
fn build(
    rings: &[Vec<V2>],
    base: f64,
    eave: f64,
    kind: RoofKind,
    ridge: f64,
) -> Option<Polyhedron> {
    let s = slope(rings, kind, ridge);
    match roof_solid_polygon(rings, base, eave, kind, ridge, 0.0) {
        Ok(p) => Some(p),
        Err(RoofError::TooSteep) => {
            assert!(
                s.is_some_and(|s| s > OK_SLOPE),
                "{kind:?} refused at slope {s:?} on {rings:?}"
            );
            None
        }
        Err(e) => panic!("{kind:?} on {rings:?}: {e:?}"),
    }
}

fn run(rings: &[Vec<V2>], base: f64, h: f64, ridge: f64) {
    for kind in ALL {
        if let Some(p) = build(rings, base, base + h, kind, ridge) {
            check_roof(&p, rings, kind, base, base + h, ridge);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn rectilinear_footprints(shape in rectilinear(), (ang, at) in pose(), (base, h, ridge) in heights()) {
        run(&[place(&shape, ang, at)], base, h, ridge);
    }

    #[test]
    fn star_footprints(shape in stars(), (ang, at) in pose(), (base, h, ridge) in heights()) {
        run(&[place(&shape, ang, at)], base, h, ridge);
    }

    #[test]
    fn rectangles_with_a_courtyard(rings in courtyards(), (ang, at) in pose(), (base, h, ridge) in heights()) {
        let rings: Vec<Vec<V2>> = rings.iter().map(|r| place(r, ang, at)).collect();
        run(&rings, base, h, ridge);
    }

    #[test]
    fn the_winding_of_the_input_does_not_matter(
        shape in rectilinear(),
        (ang, at) in pose(),
        flip in any::<bool>(),
        shift in 0usize..12,
    ) {
        let mut ring = place(&shape, ang, at);
        let want = roof_solid_polygon(std::slice::from_ref(&ring), 0.0, 3.0, RoofKind::Hip, 2.0, 0.0).unwrap();
        if flip {
            ring.reverse();
        }
        let shift = shift % ring.len();
        ring.rotate_left(shift);
        let got = roof_solid_polygon(&[ring], 0.0, 3.0, RoofKind::Hip, 2.0, 0.0).unwrap();
        check_solid(&got);
        prop_assert!((volume(&got) - volume(&want)).abs() <= 1e-6 * volume(&want));
    }

    #[test]
    fn l_shapes_get_vertical_gables_up_to_the_ridge(
        a in 2.0..10.0f64,
        b in 2.0..10.0f64,
        dw in 2.0..30.0f64,
        dh in 2.0..30.0f64,
        (ang, at) in pose(),
        (base, h, ridge) in heights(),
    ) {
        let ring = place(&l_shape(b + dw, a + dh, a, b), ang, at);
        let eave = base + h;
        let Some(p) = build(&[ring], base, eave, RoofKind::Gable, ridge) else {
            return Ok(());
        };
        let walls = gable_walls(&p, eave);
        // Both arm ends are gables, and the wider arm's reach the ridge.
        prop_assert_eq!(walls.len(), 2, "gable walls");
        let top = walls
            .iter()
            .flat_map(|&i| p.faces[i].iter().map(|&q| p.positions[q][2]))
            .fold(f64::NEG_INFINITY, f64::max);
        if (a - b).abs() > 1e-3 {
            prop_assert!((top - (eave + ridge)).abs() <= 1e-6, "top {top} vs {}", eave + ridge);
        }
    }
}

#[test]
fn l_shape_hip_has_the_hand_computed_nodes_and_volume() {
    // Arms 4 m wide: the ridge nodes (2,2), (8,2), (2,8) are 2 m from the
    // eave, the highest point, so they sit at the full ridge height.
    let ring = l_shape(10.0, 10.0, 4.0, 4.0);
    let p = roof_solid_polygon(
        std::slice::from_ref(&ring),
        0.0,
        4.0,
        RoofKind::Hip,
        3.0,
        0.0,
    )
    .unwrap();
    check_solid(&p);
    assert_eq!(p.positions.len(), 6 + 6 + 3);
    assert_eq!(p.faces.len(), 1 + 6 + 6);
    let nodes: Vec<P3> = p.positions[12..].to_vec();
    for want in [[2.0, 2.0, 7.0], [8.0, 2.0, 7.0], [2.0, 8.0, 7.0]] {
        assert!(
            nodes
                .iter()
                .any(|q| (0..3).all(|k| (q[k] - want[k]).abs() < 1e-9)),
            "node {want:?} in {nodes:?}"
        );
    }
    // Area 64, walls 4 m, roof 1.5 * integral (4 - 2t)(16 - 2t) dt = 88.
    assert!((volume(&p) - (64.0 * 4.0 + 88.0)).abs() < 1e-9);
    // Gable: each end gains 4 m^3, and its two ends go vertical.
    let g = roof_solid_polygon(&[ring], 0.0, 4.0, RoofKind::Gable, 3.0, 0.0).unwrap();
    check_solid(&g);
    assert!((volume(&g) - (64.0 * 4.0 + 88.0 + 8.0)).abs() < 1e-9);
    assert_eq!(gable_walls(&g, 4.0).len(), 2);
    assert!(g.positions.iter().any(|q| (q[0] - 10.0).abs() < 1e-9
        && (q[1] - 2.0).abs() < 1e-9
        && (q[2] - 7.0).abs() < 1e-9));
}

#[test]
fn t_shape_gable_has_three_gable_walls() {
    // Bar 12 x 4 on a stem 4 wide: three free ends.
    let ring = t_shape(12.0, 4.0, 4.0, 4.0, 6.0);
    let p = roof_solid_polygon(
        std::slice::from_ref(&ring),
        0.0,
        3.0,
        RoofKind::Gable,
        2.0,
        0.0,
    )
    .unwrap();
    check_solid(&p);
    let walls = gable_walls(&p, 3.0);
    assert_eq!(walls.len(), 3);
    for &i in &walls {
        assert_eq!(p.faces[i].len(), 5, "a gable wall is a pentagon");
    }
    let hip = roof_solid_polygon(&[ring], 0.0, 3.0, RoofKind::Hip, 2.0, 0.0).unwrap();
    assert!(volume(&p) > volume(&hip));
}

#[test]
fn a_gable_end_that_cannot_be_vertical_stays_hip() {
    // A taper, 2 m wide at x = 0 and 10 m at x = 30. The ridge climbs towards
    // the wide end, so a vertical wall there would peak above the ridge
    // height: that end stays a hip end. The narrow end becomes a gable.
    let ring = vec![[0.0, 0.0], [30.0, 0.0], [30.0, 12.0], [0.0, 2.0]];
    let p = roof_solid_polygon(
        std::slice::from_ref(&ring),
        0.0,
        3.0,
        RoofKind::Gable,
        2.0,
        0.0,
    )
    .unwrap();
    check_roof(
        &p,
        std::slice::from_ref(&ring),
        RoofKind::Gable,
        0.0,
        3.0,
        2.0,
    );
    let walls = gable_walls(&p, 3.0);
    assert_eq!(walls.len(), 1, "{walls:?}");
    assert!(
        p.faces[walls[0]].iter().all(|&q| p.positions[q][0] < 1e-9),
        "the gable is at the narrow end"
    );
    // One face fewer than the hip: only the narrow end lost its triangle.
    let hip = roof_solid_polygon(&[ring], 0.0, 3.0, RoofKind::Hip, 2.0, 0.0).unwrap();
    assert_eq!(p.faces.len() + 1, hip.faces.len());
}

#[test]
fn a_footprint_with_a_courtyard_is_one_solid_with_holed_faces() {
    let outer = vec![[0.0, 0.0], [20.0, 0.0], [20.0, 16.0], [0.0, 16.0]];
    let hole = vec![[6.0, 5.0], [6.0, 11.0], [14.0, 11.0], [14.0, 5.0]];
    let rings = [outer, hole];
    let flat = roof_solid_polygon(&rings, 0.0, 3.0, RoofKind::Flat, 0.0, 0.0).unwrap();
    check_solid(&flat);
    let holed = flat.face_holes.iter().filter(|h| !h.is_empty()).count();
    assert_eq!(holed, 2, "bottom and top carry the courtyard");
    assert!((volume(&flat) - (320.0 - 48.0) * 3.0).abs() < 1e-9);
    assert_eq!(flat.faces.len(), 2 + 8);
    for kind in [RoofKind::Shed, RoofKind::Gable, RoofKind::Hip] {
        let p = roof_solid_polygon(&rings, 0.0, 3.0, kind, 2.0, 0.0).unwrap();
        check_roof(&p, &rings, kind, 0.0, 3.0, 2.0);
    }
    // Hip: one roof face per edge and only the bottom carries the hole.
    let hip = roof_solid_polygon(&rings, 0.0, 3.0, RoofKind::Hip, 2.0, 0.0).unwrap();
    assert_eq!(hip.faces.len(), 1 + 8 + 8);
    assert_eq!(hip.face_holes.iter().filter(|h| !h.is_empty()).count(), 1);
}

#[test]
fn refused_footprints_return_errors() {
    let bowtie = vec![[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]];
    for kind in ALL {
        assert_eq!(
            roof_solid_polygon(std::slice::from_ref(&bowtie), 0.0, 3.0, kind, 2.0, 0.0),
            Err(RoofError::NotSimple),
            "{kind:?}"
        );
    }
    let l = l_shape(10.0, 10.0, 4.0, 4.0);
    // A hole poking out of the outer ring, a hole in a hole, two rings that
    // touch at a corner.
    let out = vec![[8.0, 1.0], [12.0, 1.0], [12.0, 3.0], [8.0, 3.0]];
    assert_eq!(
        roof_solid_polygon(&[l.clone(), out], 0.0, 3.0, RoofKind::Hip, 2.0, 0.0),
        Err(RoofError::NotSimple)
    );
    let touch = vec![[0.0, 0.0], [3.0, 1.0], [1.0, 3.0]];
    assert_eq!(
        roof_solid_polygon(&[l.clone(), touch], 0.0, 3.0, RoofKind::Hip, 2.0, 0.0),
        Err(RoofError::NotSimple)
    );
    // Too few points, zero area, not finite, an edge under 1 cm.
    for ring in [
        vec![[0.0, 0.0], [1.0, 0.0]],
        vec![[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]],
        vec![[0.0, 0.0], [f64::NAN, 0.0], [1.0, 1.0]],
        vec![[0.0, 0.0], [10.0, 0.0], [10.0, 0.005], [5.0, 8.0]],
    ] {
        assert_eq!(
            roof_solid_polygon(&[ring], 0.0, 3.0, RoofKind::Flat, 0.0, 0.0),
            Err(RoofError::NotSimple)
        );
    }
    assert_eq!(
        roof_solid_polygon(&[], 0.0, 3.0, RoofKind::Flat, 0.0, 0.0),
        Err(RoofError::NotSimple)
    );
    // Heights.
    assert_eq!(
        roof_solid_polygon(std::slice::from_ref(&l), 3.0, 3.0, RoofKind::Flat, 0.0, 0.0),
        Err(RoofError::BadHeight)
    );
    assert_eq!(
        roof_solid_polygon(std::slice::from_ref(&l), 0.0, 3.0, RoofKind::Hip, 0.0, 0.0),
        Err(RoofError::BadHeight)
    );
    assert_eq!(
        roof_solid_polygon(&[l], 0.0, 3.0, RoofKind::Gable, f64::NAN, 0.0),
        Err(RoofError::BadHeight)
    );
}

#[test]
fn a_rectangle_without_holes_is_the_m1_solid() {
    let rect = [[3.0, 1.0], [15.0, 2.0], [14.0, 7.0], [2.0, 6.0]];
    let ring: Vec<V2> = rect.to_vec();
    assert!(
        rectangle_of(&ring).is_none(),
        "not a right-angled test case"
    );
    let rect = [[0.0, 0.0], [12.0, 0.0], [12.0, 5.0], [0.0, 5.0]];
    for kind in ALL {
        assert_eq!(
            roof_solid_polygon(&[rect.to_vec()], 0.0, 3.0, kind, 2.0, 0.0),
            roof_solid(rect, 0.0, 3.0, kind, 2.0, 0.0)
        );
    }
}

#[test]
fn a_nearly_rectangular_footprint_takes_the_general_path() {
    // 1 mm off a rectangle: not a rectangle for `rectangle_of`, so the
    // skeleton builds it, and the volume is that of the 12 x 5 formulas.
    let ring = vec![[0.0, 0.0], [12.0, 0.0], [12.0, 5.0], [0.001, 5.0]];
    assert!(rectangle_of(&ring).is_none());
    let (l, w, h, r) = (12.0, 5.0, 3.0, 2.0);
    for (kind, want) in [
        (RoofKind::Flat, l * w * h),
        (RoofKind::Shed, l * w * (h + r / 2.0)),
        (RoofKind::Gable, l * w * h + l * w * r / 2.0),
        (RoofKind::Hip, l * w * h + r * w * (3.0 * l - w) / 6.0),
    ] {
        let p = roof_solid_polygon(std::slice::from_ref(&ring), 0.0, h, kind, r, 0.0).unwrap();
        check_roof(&p, std::slice::from_ref(&ring), kind, 0.0, h, r);
        assert!((volume(&p) - want).abs() <= 2e-3 * want, "{kind:?}");
    }
}

// Review findings, one regression test each.

#[test]
fn a_ring_that_backtracks_or_has_a_spike_is_not_a_rectangle() {
    // 1: edge-aligned backtracking and an edge-aligned spike.
    let back = vec![
        [0.0, 0.0],
        [7.0, 0.0],
        [3.0, 0.0],
        [10.0, 0.0],
        [10.0, 5.0],
        [0.0, 5.0],
    ];
    let spike = vec![
        [0.0, 0.0],
        [10.0, 0.0],
        [10.0, 5.0],
        [10.0, 2.0],
        [10.0, 5.0],
        [0.0, 5.0],
    ];
    for ring in [back, spike] {
        assert_eq!(rectangle_of(&ring), None);
        for kind in ALL {
            let r = roof_solid_polygon(std::slice::from_ref(&ring), 0.0, 3.0, kind, 2.0, 0.0);
            assert!(r.is_err(), "{kind:?}: {r:?}");
        }
    }
}

#[test]
fn heights_that_make_slivers_or_overflow_are_refused() {
    // 2: a wall of 1e-9 m, a ridge lost in rounding, an overflowing wall.
    let rect = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 5.0], [0.0, 5.0]];
    let l = l_shape(10.0, 10.0, 4.0, 4.0);
    for ring in [&rect, &l] {
        let one = std::slice::from_ref(ring);
        assert_eq!(
            roof_solid_polygon(one, 0.0, 1e-9, RoofKind::Flat, 0.0, 0.0),
            Err(RoofError::BadHeight)
        );
        for kind in [RoofKind::Shed, RoofKind::Gable, RoofKind::Hip] {
            assert_eq!(
                roof_solid_polygon(one, 0.0, 1e16, kind, 0.5, 0.0),
                Err(RoofError::BadHeight),
                "{kind:?}"
            );
        }
        assert_eq!(
            roof_solid_polygon(one, -1e308, 1e308, RoofKind::Flat, 0.0, 0.0),
            Err(RoofError::BadHeight)
        );
    }
    let r = [[0.0, 0.0], [10.0, 0.0], [10.0, 5.0], [0.0, 5.0]];
    assert_eq!(
        roof_solid(r, 0.0, 1e16, RoofKind::Gable, 0.5, 0.0),
        Err(RoofError::BadHeight)
    );
    assert_eq!(
        roof_solid(r, 0.0, 1e-9, RoofKind::Flat, 0.0, 0.0),
        Err(RoofError::BadHeight)
    );
}

#[test]
fn a_near_symmetric_l_welds_its_ridge_nodes() {
    // 5: the arm widths differ by 5e-7 m, so two skeleton nodes are 4e-7 m apart.
    let ring = vec![
        [0.0, 0.0],
        [10.0, 0.0],
        [10.0, 4.0],
        [4.000_000_5, 4.0],
        [4.000_000_5, 10.0],
        [0.0, 10.0],
    ];
    for kind in [RoofKind::Hip, RoofKind::Gable] {
        let p = roof_solid_polygon(std::slice::from_ref(&ring), 0.0, 3.0, kind, 2.0, 0.0).unwrap();
        check_roof(&p, std::slice::from_ref(&ring), kind, 0.0, 3.0, 2.0);
    }
    // Rotated and moved, the same.
    let moved = place(&ring, 0.7, [1234.5, -987.6]);
    for kind in [RoofKind::Hip, RoofKind::Gable] {
        let p = roof_solid_polygon(std::slice::from_ref(&moved), 0.0, 3.0, kind, 2.0, 0.0).unwrap();
        check_solid(&p);
    }
}

#[test]
fn narrow_footprints_still_get_hip_and_gable_roofs() {
    // 6: ridge time 0.01 m, and a 3 cm triangle.
    let narrow = vec![
        [0.0, 0.0],
        [1.0, 0.0],
        [1.0, 0.02],
        [0.02, 0.02],
        [0.02, 1.0],
        [0.0, 1.0],
    ];
    let tri = vec![[0.0, 0.0], [0.03, 0.0], [0.015, 0.025_980_762]];
    for ring in [narrow, tri] {
        for kind in [RoofKind::Hip, RoofKind::Gable] {
            let one = std::slice::from_ref(&ring);
            let p = roof_solid_polygon(one, 0.0, 3.0, kind, 0.02, 0.0).unwrap();
            check_solid(&p);
            // A 1 m ridge over a 1 cm run is steeper than 80 degrees.
            assert_eq!(
                roof_solid_polygon(one, 0.0, 3.0, kind, 1.0, 0.0),
                Err(RoofError::TooSteep)
            );
        }
    }
}

#[test]
fn infinite_edges_are_not_simple() {
    // 9: finite corners, an edge of infinite length.
    let ring = vec![
        [0.0, 0.0],
        [1e308, 0.0],
        [1e308, 5.0],
        [-1e308, 5.0],
        [-1e308, 2.5],
    ];
    for kind in ALL {
        assert_eq!(
            roof_solid_polygon(std::slice::from_ref(&ring), 0.0, 3.0, kind, 2.0, 0.0),
            Err(RoofError::NotSimple),
            "{kind:?}"
        );
    }
}

#[test]
fn a_far_away_footprint_validates() {
    // 10: Newell sums at 1e9 m from the origin.
    let ring = place(&l_shape(4.0, 4.0, 1.5, 1.5), 0.0, [1.0e12, 1.0e12]);
    for kind in ALL {
        let p = roof_solid_polygon(std::slice::from_ref(&ring), 0.0, 3.0, kind, 1.0, 0.0).unwrap();
        check_solid(&p);
    }
}

#[test]
fn a_repeated_closing_point_does_not_turn_the_roof() {
    // 11: closed or not, the first edge stays the first edge.
    let square = vec![[0.0, 0.0], [6.0, 0.0], [6.0, 6.0], [0.0, 6.0]];
    let l = l_shape(10.0, 10.0, 4.0, 4.0);
    for open in [square, l] {
        let mut closed = open.clone();
        closed.push(open[0]);
        for kind in ALL {
            assert_eq!(
                roof_solid_polygon(std::slice::from_ref(&closed), 0.0, 3.0, kind, 2.0, 0.0),
                roof_solid_polygon(std::slice::from_ref(&open), 0.0, 3.0, kind, 2.0, 0.0),
                "{kind:?}"
            );
        }
    }
}

#[test]
fn a_hole_corner_on_an_outer_edge_is_not_simple() {
    // 13: the hole's corner (5, 0) lies on the middle of the outer bottom edge.
    let outer = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
    let hole = vec![[5.0, 0.0], [7.0, 3.0], [3.0, 3.0]];
    for kind in ALL {
        assert_eq!(
            roof_solid_polygon(&[outer.clone(), hole.clone()], 0.0, 3.0, kind, 2.0, 0.0),
            Err(RoofError::NotSimple),
            "{kind:?}"
        );
    }
}

// Surface semantics: every face of every built solid is ground, wall or roof,
// and a roof steeper than 80 degrees is refused, never built.

fn assert_all_classified(p: &Polyhedron) {
    let (mut ground, mut roof) = (0, 0);
    for f in &p.faces {
        let ring: Vec<P3> = f.iter().map(|&i| p.positions[i]).collect();
        let n = newell_normal(&ring);
        let kind = classify(n).expect("face has a surface kind");
        let z = n[2] / n.iter().map(|c| c * c).sum::<f64>().sqrt();
        if kind == Surface::Roof {
            assert!(z >= ROOF_BUILD_MIN_Z, "roof face z {z}");
        }
        ground += usize::from(kind == Surface::Ground);
        roof += usize::from(kind == Surface::Roof);
    }
    assert!(ground >= 1 && roof >= 1, "ground {ground}, roof {roof}");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn every_face_of_a_built_roof_has_a_surface_kind(
        shape in rectilinear(),
        rings in courtyards(),
        (l, w) in (3.0..40.0f64, 1.0..20.0f64),
        (ang, at) in pose(),
        h in 1.0..30.0f64,
        ridge in 0.01..60.0f64,
    ) {
        let rect = place(&[[0.0, 0.0], [l, 0.0], [l, w], [0.0, w]], ang, at);
        let courtyard: Vec<Vec<V2>> = rings.iter().map(|r| place(r, ang, at)).collect();
        let footprints = [vec![rect], vec![place(&shape, ang, at)], courtyard];
        for rings in &footprints {
            for kind in ALL {
                if let Some(p) = build(rings, 0.0, h, kind, ridge) {
                    assert_all_classified(&p);
                }
            }
        }
    }

    #[test]
    fn a_gable_on_a_rectangle_is_refused_exactly_when_too_steep(
        (l, w) in (6.0..40.0f64, 1.0..5.0f64),
        (ang, at) in pose(),
        steep in any::<bool>(),
        f in 0.1..1.0f64,
    ) {
        // Slope = ridge over half the width; 80 degrees is 5.67.
        let ridge = if steep { 6.0 + f } else { 5.0 * f } * w / 2.0;
        let rect = place(&[[0.0, 0.0], [l, 0.0], [l, w], [0.0, w]], ang, at);
        let got = roof_solid_polygon(&[rect], 0.0, 3.0, RoofKind::Gable, ridge.max(0.011), 0.0);
        if steep {
            prop_assert_eq!(got, Err(RoofError::TooSteep));
        } else {
            assert_all_classified(&got.unwrap());
        }
    }
}

#[test]
fn a_10_by_6_rectangle_builds_up_to_80_degrees_and_refuses_beyond() {
    let rect = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 6.0], [0.0, 6.0]];
    let one = std::slice::from_ref(&rect);
    let ok = roof_solid_polygon(one, 0.0, 3.0, RoofKind::Gable, 2.5, 0.0).unwrap();
    assert_all_classified(&ok);
    // Gable and hip rise over half the short side (3 m), shed over all of it
    // (6 m). tan 80 degrees is 5.6713.
    for (kind, run) in [
        (RoofKind::Gable, 3.0),
        (RoofKind::Hip, 3.0),
        (RoofKind::Shed, 6.0),
    ] {
        let at = |slope: f64| roof_solid_polygon(one, 0.0, 3.0, kind, slope * run, 0.0);
        assert_all_classified(&at(5.6).unwrap());
        assert_eq!(at(5.75).map(|_| ()), Err(RoofError::TooSteep), "{kind:?}");
        assert_eq!(
            at(100.0 / run).map(|_| ()),
            Err(RoofError::TooSteep),
            "{kind:?}"
        );
    }
    // Flat has no ridge to be steep.
    assert!(roof_solid_polygon(one, 0.0, 3.0, RoofKind::Flat, 100.0, 0.0).is_ok());
}

#[test]
fn an_absurdly_steep_ridge_is_too_steep_not_a_roofless_solid() {
    // Every roof face would be within WALL_MAX_Z of vertical.
    let rect = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 6.0], [0.0, 6.0]];
    let strip = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 0.02], [0.0, 0.02]];
    let l = vec![
        [0.0, 0.0],
        [10.0, 0.0],
        [10.0, 4.0],
        [4.0, 4.0],
        [4.0, 10.0],
        [0.0, 10.0],
    ];
    for kind in [RoofKind::Gable, RoofKind::Hip, RoofKind::Shed] {
        for (ring, ridge) in [(&rect, 1e7), (&strip, 1e5), (&l, 1e7)] {
            assert_eq!(
                roof_solid_polygon(std::slice::from_ref(ring), 0.0, 3.0, kind, ridge, 0.0)
                    .map(|_| ()),
                Err(RoofError::TooSteep),
                "{kind:?} {ridge}"
            );
        }
    }
}

#[test]
fn mansard_needs_a_rectangle() {
    let l = vec![
        [0.0, 0.0],
        [8.0, 0.0],
        [8.0, 4.0],
        [4.0, 4.0],
        [4.0, 8.0],
        [0.0, 8.0],
    ];
    assert_eq!(
        roof_solid_polygon(&[l], 0.0, 3.0, RoofKind::Mansard, 2.0, 0.0),
        Err(wangungis_lod::RoofError::RectangleOnly)
    );
    let rect = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 4.0], [0.0, 4.0]];
    // A rectangle with a courtyard is not a plain rectangle either.
    let court = vec![[4.0, 1.0], [4.0, 3.0], [6.0, 3.0], [6.0, 1.0]];
    assert_eq!(
        roof_solid_polygon(
            &[rect.clone(), court],
            0.0,
            3.0,
            RoofKind::Mansard,
            1.0,
            0.0
        ),
        Err(wangungis_lod::RoofError::RectangleOnly)
    );
    assert!(roof_solid_polygon(&[rect], 0.0, 3.0, RoofKind::Mansard, 1.0, 0.0).is_ok());
}

#[test]
fn overhang_needs_a_single_rectangle() {
    let l: Vec<[f64; 2]> = vec![
        [0.0, 0.0],
        [10.0, 0.0],
        [10.0, 4.0],
        [4.0, 4.0],
        [4.0, 8.0],
        [0.0, 8.0],
    ];
    assert_eq!(
        roof_solid_polygon(
            std::slice::from_ref(&l),
            0.0,
            3.0,
            RoofKind::Gable,
            2.0,
            0.5
        ),
        Err(RoofError::RectangleOnly)
    );
    assert_eq!(
        roof_solid_polygon(
            std::slice::from_ref(&l),
            0.0,
            3.0,
            RoofKind::Gable,
            2.0,
            -1.0
        ),
        Err(RoofError::BadOverhang)
    );
    let r = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 4.0], [0.0, 4.0]];
    assert!(roof_solid_polygon(&[r], 0.0, 3.0, RoofKind::Gable, 2.0, 0.5).is_ok());
}
