//! `fit_roof`: points sampled from a known roof give that roof back.

use proptest::prelude::*;
use wangungis_lod::{
    FitError, MAX_POINTS, Polyhedron, RoofFit, RoofKind, fit_roof, newell_normal,
    roof_solid_polygon, roof_solid_polygon_turned,
};

type V2 = [f64; 2];
type Rings = Vec<Vec<V2>>;

const BASE: f64 = 12.0;

/// Fixed pseudo-random numbers in 0..1.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn inside(rings: &[Vec<V2>], p: V2) -> bool {
    let mut n = 0;
    for r in rings {
        for k in 0..r.len() {
            let (a, b) = (r[k], r[(k + 1) % r.len()]);
            if (a[1] > p[1]) != (b[1] > p[1])
                && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
            {
                n += 1;
            }
        }
    }
    n % 2 == 1
}

/// Height of the highest up-facing face of the solid over `p`.
fn roof_z(s: &Polyhedron, p: V2) -> Option<f64> {
    s.faces
        .iter()
        .zip(&s.face_holes)
        .filter_map(|(f, holes)| {
            let ring: Vec<[f64; 3]> = f.iter().map(|&i| s.positions[i]).collect();
            let n = newell_normal(&ring);
            let loops: Rings = std::iter::once(f)
                .chain(holes)
                .map(|l| {
                    l.iter()
                        .map(|&i| [s.positions[i][0], s.positions[i][1]])
                        .collect()
                })
                .collect();
            let c = ring[0];
            (n[2] > 0.1 * n[0].hypot(n[1]) && inside(&loops, p))
                .then(|| c[2] - (n[0] * (p[0] - c[0]) + n[1] * (p[1] - c[1])) / n[2])
        })
        .reduce(f64::max)
}

/// `n` points spread over the footprint, on the roof, with `noise` m of
/// uniform noise (standard deviation) and a share of outliers: half trees
/// above, half ground hits below.
fn sample(
    s: &Polyhedron,
    rings: &Rings,
    n: usize,
    noise: f64,
    outliers: f64,
    seed: u64,
) -> Vec<[f64; 3]> {
    let mut rng = Lcg(seed);
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in &rings[0] {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let mut out = Vec::new();
    while out.len() < n {
        let p = [
            lo[0] + rng.next() * (hi[0] - lo[0]),
            lo[1] + rng.next() * (hi[1] - lo[1]),
        ];
        if !inside(rings, p) {
            continue;
        }
        let z = roof_z(s, p).expect("roof over the point");
        let z = if rng.next() < outliers {
            if rng.next() < 0.5 {
                z + 2.0 + 6.0 * rng.next()
            } else {
                BASE + 0.05 + 0.5 * rng.next()
            }
        } else {
            z + (rng.next() - 0.5) * noise * 12f64.sqrt()
        };
        out.push([p[0], p[1], z]);
    }
    out
}

/// `pts` turned by `angle` and moved by 1000 m and more.
fn place(pts: &[V2], angle: f64) -> Vec<V2> {
    let (s, c) = angle.sin_cos();
    pts.iter()
        .map(|p| [1000.0 + p[0] * c - p[1] * s, -2000.0 + p[0] * s + p[1] * c])
        .collect()
}

fn rect(l: f64, w: f64, angle: f64) -> Rings {
    vec![place(&[[0.0, 0.0], [l, 0.0], [l, w], [0.0, w]], angle)]
}

fn ell(l: f64, w: f64, angle: f64) -> Rings {
    vec![place(
        &[[0.0, 0.0], [l, 0.0], [l, w], [w, w], [w, l], [0.0, l]],
        angle,
    )]
}

fn round_trip(
    rings: &Rings,
    kind: RoofKind,
    eave: f64,
    ridge: f64,
    outliers: f64,
    tol: f64,
    seed: u64,
) {
    let s = roof_solid_polygon(rings, BASE, eave, kind, ridge, 0.0).expect("solid");
    let pts = sample(&s, rings, 1500, 0.02, outliers, seed);
    let fit: RoofFit = fit_roof(rings, BASE, &pts).expect("fit");
    let ridge = if kind == RoofKind::Flat { 0.0 } else { ridge };
    assert_eq!(fit.kind, kind, "{fit:?}");
    assert!((fit.eave_z - eave).abs() < tol, "eave {eave}: {fit:?}");
    assert!((fit.ridge_h - ridge).abs() < tol, "ridge {ridge}: {fit:?}");
    if outliers == 0.0 {
        assert!(fit.median < 0.03 && fit.rmse < 0.05, "{fit:?}");
    }
    assert!(fit.coverage > 0.9 && fit.points == 1500, "{fit:?}");
}

const ALL: [RoofKind; 5] = [
    RoofKind::Flat,
    RoofKind::Shed,
    RoofKind::Gable,
    RoofKind::Hip,
    RoofKind::Mansard,
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(8))]

    #[test]
    fn rectangles(
        l in 10.0..16.0f64, w in 6.0..9.0f64, angle in 0.0..std::f64::consts::TAU,
        eave in 15.0..20.0f64, ridge in 1.5..3.0f64, seed in any::<u64>(),
    ) {
        let rings = rect(l, w, angle);
        for kind in ALL {
            round_trip(&rings, kind, eave, ridge, 0.0, 0.05, seed);
            round_trip(&rings, kind, eave, ridge, 0.2, 0.10, seed);
        }
    }

    #[test]
    fn l_shapes(
        l in 12.0..16.0f64, w in 5.0..7.0f64, angle in 0.0..std::f64::consts::TAU,
        eave in 15.0..20.0f64, ridge in 1.5..3.0f64, seed in any::<u64>(),
    ) {
        let rings = ell(l, w, angle);
        for kind in [RoofKind::Hip, RoofKind::Gable] {
            round_trip(&rings, kind, eave, ridge, 0.0, 0.05, seed);
            round_trip(&rings, kind, eave, ridge, 0.2, 0.10, seed);
        }
    }
}

fn flat_points(rings: &Rings, z: f64, n: usize) -> Vec<[f64; 3]> {
    let s = roof_solid_polygon(rings, BASE, z, RoofKind::Flat, 0.0, 0.0).unwrap();
    sample(&s, rings, n, 0.02, 0.0, 7)
}

#[test]
fn too_few_and_ignored_points() {
    let rings = rect(10.0, 6.0, 0.3);
    let mut pts = flat_points(&rings, 16.0, 19);
    // None of these count: not finite, at the base, outside the footprint.
    let p = pts[0];
    pts.extend([
        [f64::NAN, p[1], p[2]],
        [p[0], p[1], f64::INFINITY],
        [p[0], p[1], BASE],
        [p[0] + 100.0, p[1], p[2]],
    ]);
    assert_eq!(fit_roof(&rings, BASE, &pts), Err(FitError::TooFewPoints));
    assert_eq!(fit_roof(&rings, BASE, &[]), Err(FitError::TooFewPoints));
    assert_eq!(fit_roof(&[], BASE, &pts), Err(FitError::TooFewPoints));
}

#[test]
fn low_coverage() {
    let rings = rect(20.0, 20.0, 0.0);
    let corner = rect(5.0, 5.0, 0.0);
    let pts = flat_points(&corner, 16.0, 500);
    assert_eq!(fit_roof(&rings, BASE, &pts), Err(FitError::LowCoverage));
}

#[test]
fn a_footprint_smaller_than_a_cell() {
    let rings = vec![vec![[0.0, 0.0], [0.4, 0.0], [0.4, 0.4], [0.0, 0.4]]];
    let fit = fit_roof(&rings, BASE, &flat_points(&rings, 16.0, 50)).unwrap();
    assert_eq!((fit.kind, fit.coverage), (RoofKind::Flat, 1.0));
}

#[test]
fn courtyard_and_nan_points_are_ignored() {
    let mut rings = rect(16.0, 12.0, 0.0);
    let hole = place(&[[5.0, 4.0], [11.0, 4.0], [11.0, 8.0], [5.0, 8.0]], 0.0);
    rings.push(hole.clone());
    let mut pts = flat_points(&rings, 16.0, 800);
    let clean = fit_roof(&rings, BASE, &pts).unwrap();
    assert_eq!(clean.kind, RoofKind::Flat);
    assert!((clean.eave_z - 16.0).abs() < 0.01 && clean.ridge_h == 0.0);
    // A tree in the courtyard, as many points as on the roof.
    pts.extend(flat_points(&vec![hole], 25.0, 800));
    pts.push([f64::NAN; 3]);
    assert_eq!(fit_roof(&rings, BASE, &pts).unwrap(), clean);
}

#[test]
fn a_shed_the_other_way_does_not_crash() {
    let rings = rect(12.0, 7.0, 0.0);
    let pts: Vec<[f64; 3]> = flat_points(&rings, 16.0, 800)
        .into_iter()
        // Rising along the long side: a shed turned three quarters.
        .map(|p| [p[0], p[1], p[2] + (p[0] - 1000.0) * 0.25])
        .collect();
    let fit = fit_roof(&rings, BASE, &pts).unwrap();
    assert_eq!((fit.kind, fit.turn), (RoofKind::Shed, 3), "{fit:?}");
    assert!(
        fit.median < 0.03 && (fit.ridge_h - 3.0).abs() < 0.05,
        "{fit:?}"
    );
}

#[test]
fn many_points_are_thinned_and_repeatable() {
    let rings = ell(14.0, 6.0, 0.5);
    let s = roof_solid_polygon(&rings, BASE, 16.0, RoofKind::Hip, 2.0, 0.0).unwrap();
    let pts = sample(&s, &rings, MAX_POINTS + 5000, 0.02, 0.1, 3);
    let fit = fit_roof(&rings, BASE, &pts).unwrap();
    assert_eq!((fit.kind, fit.points), (RoofKind::Hip, MAX_POINTS));
    assert_eq!(fit_roof(&rings, BASE, &pts).unwrap(), fit);
}

#[test]
#[cfg_attr(debug_assertions, ignore = "timing: release only")]
fn two_hundred_thousand_points_in_a_second() {
    let rings = ell(30.0, 12.0, 0.5);
    let s = roof_solid_polygon(&rings, BASE, 16.0, RoofKind::Gable, 3.0, 0.0).unwrap();
    let pts = sample(&s, &rings, 200_000, 0.02, 0.2, 5);
    let t = std::time::Instant::now();
    let fit = fit_roof(&rings, BASE, &pts).unwrap();
    let took = t.elapsed();
    println!("{took:?}");
    assert_eq!(fit.kind, RoofKind::Gable);
    assert!(took.as_secs_f64() < 1.0, "{took:?}");
}

#[test]
fn a_narrow_footprint_gets_a_pitched_roof() {
    // Too narrow for a ridge 1 m high.
    let rings = rect(10.0, 0.3, 0.4);
    let s = roof_solid_polygon(&rings, BASE, 16.0, RoofKind::Gable, 0.5, 0.0).unwrap();
    let pts = sample(&s, &rings, 500, 0.01, 0.0, 9);
    let fit = fit_roof(&rings, BASE, &pts).unwrap();
    assert_eq!(fit.kind, RoofKind::Gable, "{fit:?}");
    assert!((fit.ridge_h - 0.5).abs() < 0.05, "{fit:?}");
}

#[test]
fn a_footprint_half_a_cell_wide_counts_as_one_cell() {
    // The cell centres lie exactly on its right edge, which is outside.
    for rings in [
        vec![vec![[0.0, 0.0], [0.5, 0.0], [0.5, 10.0], [0.0, 10.0]]],
        vec![vec![[0.0, 0.0], [10.0, 0.0], [10.0, 0.5], [0.0, 0.5]]],
    ] {
        let fit = fit_roof(&rings, BASE, &flat_points(&rings, 16.0, 500)).unwrap();
        assert_eq!((fit.kind, fit.coverage), (RoofKind::Flat, 1.0));
    }
}

#[test]
fn a_fit_at_the_lowest_eave_or_ridge_can_be_built() {
    // 8 + 0.01 - 8 rounds to less than 0.01.
    let (rings, base) = (rect(10.0, 6.0, 0.0), 8.0);
    let slope = |p: V2| ((p[1] + 2000.0) / 3.0).min(2.0 - (p[1] + 2000.0) / 3.0);
    let points = |eave: f64, ridge: f64| -> Vec<[f64; 3]> {
        flat_points(&rings, 16.0, 1500)
            .into_iter()
            .map(|p| [p[0], p[1], eave + ridge * slope([p[0], p[1]])])
            .collect()
    };
    // The eave under the limit: points near it are dropped, the kind is not.
    let fit = fit_roof(&rings, base, &points(8.005, 2.0)).unwrap();
    assert_eq!(fit.kind, RoofKind::Gable, "{fit:?}");
    assert!(fit.eave_z - base >= wangungis_lod::MIN_SIDE_M, "{fit:?}");
    assert!((fit.ridge_h - 2.0).abs() < 0.02, "{fit:?}");
}

/// Points on a turned roof give the kind, turn and heights back.
fn turned_round_trip(rings: &Rings, kind: RoofKind, turn: u8, eave: f64, ridge: f64, seed: u64) {
    let s = roof_solid_polygon_turned(rings, BASE, eave, kind, ridge, 0.0, turn).expect("solid");
    for (outliers, tol) in [(0.0, 0.05), (0.2, 0.10)] {
        let pts = sample(&s, rings, 1500, 0.02, outliers, seed);
        let fit = fit_roof(rings, BASE, &pts).expect("fit");
        assert_eq!((fit.kind, fit.turn), (kind, turn), "{fit:?}");
        assert!((fit.eave_z - eave).abs() < tol, "eave {eave}: {fit:?}");
        assert!((fit.ridge_h - ridge).abs() < tol, "ridge {ridge}: {fit:?}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(8))]

    #[test]
    fn turned_gables_and_sheds(
        l in 10.0..16.0f64, w in 6.0..9.0f64, angle in 0.0..std::f64::consts::TAU,
        eave in 15.0..20.0f64, ridge in 1.5..3.0f64, seed in any::<u64>(),
    ) {
        let rings = rect(l, w, angle);
        for (kind, turns) in [(RoofKind::Gable, 2), (RoofKind::Shed, 4)] {
            for turn in 0..turns {
                turned_round_trip(&rings, kind, turn, eave, ridge, seed);
            }
        }
    }
}

#[test]
fn a_flat_roof_with_a_low_strip_is_not_a_mansard() {
    // 12 x 20 m, the 1.5 m along one long edge 0.25 m lower, 2 cm noise.
    let rings = rect(20.0, 12.0, 0.4);
    let (s, c) = 0.4f64.sin_cos();
    let pts: Vec<[f64; 3]> = flat_points(&rings, 16.0, 3000)
        .into_iter()
        .map(|p| {
            // Distance across the roof from the first long edge.
            let across = -(p[0] - 1000.0) * s + (p[1] + 2000.0) * c;
            [p[0], p[1], p[2] - if across < 1.5 { 0.25 } else { 0.0 }]
        })
        .collect();
    let fit = fit_roof(&rings, BASE, &pts).unwrap();
    assert_ne!(fit.kind, RoofKind::Mansard, "{fit:?}");
}

#[test]
fn a_shallow_but_true_mansard_is_still_a_mansard() {
    // Lower slope atan(0.7 * 1.5 / (0.15 * 8)) = 41 degrees.
    round_trip(
        &rect(14.0, 8.0, 1.1),
        RoofKind::Mansard,
        16.0,
        1.5,
        0.0,
        0.05,
        11,
    );
}

#[test]
fn a_mansard_starts_at_a_lower_slope_of_30_degrees() {
    let rings = rect(14.0, 8.0, 1.1);
    let kind_at = |deg: f64| {
        let ridge = deg.to_radians().tan() * 0.15 * 8.0 / 0.7;
        let made = roof_solid_polygon(&rings, BASE, 16.0, RoofKind::Mansard, ridge, 0.0).unwrap();
        fit_roof(&rings, BASE, &sample(&made, &rings, 3000, 0.005, 0.0, 5))
            .unwrap()
            .kind
    };
    assert_ne!(kind_at(28.0), RoofKind::Mansard);
    assert_eq!(kind_at(32.0), RoofKind::Mansard);
}

#[test]
fn a_footprint_that_is_no_rectangle_has_turn_0() {
    let rings = ell(14.0, 6.0, 0.5);
    let fit = fit_roof(&rings, BASE, &flat_points(&rings, 16.0, 800)).unwrap();
    assert_eq!(fit.turn, 0);
}
