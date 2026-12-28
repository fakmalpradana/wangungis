//! `roof_solid_pieces` and `fit_roof_pieces`: hand-written joints between
//! parts, garbage input, determinism and fits to synthetic points.

use std::collections::HashMap;

use proptest::prelude::*;
use wangungis_lod::{
    FitError, PiecesFit, Polyhedron, RoofError, RoofKind, RoofPiece, fit_roof_pieces,
    roof_solid_pieces,
};

type V2 = [f64; 2];

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> [V2; 4] {
    [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

fn flat(quad: [V2; 4], z: f64) -> RoofPiece {
    RoofPiece {
        quad,
        planes: vec![[z, 0.0, 0.0]],
    }
}

fn square() -> Vec<Vec<V2>> {
    vec![rect(0.0, 0.0, 10.0, 10.0).to_vec()]
}

fn l_shape() -> Vec<Vec<V2>> {
    vec![vec![
        [0.0, 0.0],
        [10.0, 0.0],
        [10.0, 4.0],
        [4.0, 4.0],
        [4.0, 8.0],
        [0.0, 8.0],
    ]]
}

/// Checks the solid is closed and returns its volume.
fn volume(p: &Polyhedron) -> f64 {
    let mut edges: HashMap<(usize, usize), u32> = HashMap::new();
    let mut six = 0.0;
    for (f, holes) in p.faces.iter().zip(&p.face_holes) {
        for lp in std::iter::once(f).chain(holes) {
            for k in 0..lp.len() {
                *edges.entry((lp[k], lp[(k + 1) % lp.len()])).or_default() += 1;
            }
            for k in 1..lp.len() - 1 {
                let [a, b, c] = [lp[0], lp[k], lp[k + 1]].map(|i| p.positions[i]);
                six += a[0] * (b[1] * c[2] - b[2] * c[1])
                    + a[1] * (b[2] * c[0] - b[0] * c[2])
                    + a[2] * (b[0] * c[1] - b[1] * c[0]);
            }
        }
    }
    for (&(a, b), &n) in &edges {
        assert_eq!((n, edges.get(&(b, a))), (1, Some(&1)), "edge {a} {b}");
    }
    six / 6.0
}

#[track_caller]
fn solid(rings: &[Vec<V2>], pieces: &[RoofPiece], want: f64) -> Polyhedron {
    let p = roof_solid_pieces(rings, 0.0, pieces).expect("solid");
    let got = volume(&p);
    assert!((got - want).abs() < 1e-4, "volume {got}, want {want}");
    p
}

#[test]
fn equal_planes_make_one_face_and_no_wall() {
    let pieces = [
        flat(rect(0.0, 0.0, 4.0, 10.0), 3.0),
        flat(rect(4.0, 0.0, 10.0, 10.0), 3.0),
    ];
    let p = solid(&square(), &pieces, 300.0);
    assert_eq!((p.faces.len(), p.positions.len()), (6, 8));
}

#[test]
fn a_step_has_one_wall_and_one_outer_wall_per_side() {
    let pieces = [
        flat(rect(0.0, 0.0, 4.0, 10.0), 3.0),
        flat(rect(4.0, 0.0, 10.0, 10.0), 5.0),
    ];
    let p = solid(&square(), &pieces, 420.0);
    // Ground, two roofs, four outer walls, the step.
    assert_eq!(p.faces.len(), 8);
    for corner in &square()[0] {
        assert!(p.positions.contains(&[corner[0], corner[1], 0.0]));
    }
}

#[test]
fn parts_on_or_almost_on_outline_sides() {
    for off in [0.0, 1e-9, -1e-9, 4e-7, -4e-7] {
        let pieces = [
            flat(rect(off, off, 4.0, 10.0 + off), 3.0),
            flat(rect(4.0 + off, -off, 10.0 - off, 10.0), 5.0),
        ];
        let p = solid(&square(), &pieces, 420.0);
        assert_eq!(p.faces.len(), 8, "off {off}");
    }
}

#[test]
fn a_cut_through_outline_corners() {
    let pieces = [
        flat(rect(-1.0, -1.0, 4.0, 9.0), 3.0),
        flat(rect(4.0, -1.0, 11.0, 9.0), 5.0),
    ];
    solid(&l_shape(), &pieces, 216.0);
    // Two parts on either side of the square's diagonal.
    let below = [[-5.0, -5.0], [5.0, -15.0], [20.0, 0.0], [10.0, 10.0]];
    let above = [[-5.0, -5.0], [15.0, 15.0], [5.0, 25.0], [-15.0, 5.0]];
    solid(&square(), &[flat(below, 3.0), flat(above, 5.0)], 400.0);
}

#[test]
fn two_cuts_crossing_at_a_corner() {
    let pieces = [
        flat(rect(-1.0, -1.0, 4.0, 4.0), 6.0),
        flat(rect(4.0, -1.0, 11.0, 4.0), 4.0),
        flat(rect(-1.0, 4.0, 4.0, 9.0), 5.0),
        flat(rect(4.0, 4.0, 11.0, 9.0), 3.0),
    ];
    solid(&l_shape(), &pieces, 96.0 + 96.0 + 80.0);
    // Four heights around one point inside.
    let quadrants = |z: [f64; 4]| {
        [
            flat(rect(0.0, 0.0, 5.0, 5.0), z[0]),
            flat(rect(5.0, 0.0, 10.0, 5.0), z[1]),
            flat(rect(5.0, 5.0, 10.0, 10.0), z[2]),
            flat(rect(0.0, 5.0, 5.0, 10.0), z[3]),
        ]
    };
    solid(&square(), &quadrants([3.0, 4.0, 5.0, 6.0]), 450.0);
    // Two higher blocks that touch along a vertical line only are no solid.
    assert_eq!(
        roof_solid_pieces(&square(), 0.0, &quadrants([5.0, 3.0, 5.0, 3.0])),
        Err(RoofError::Invalid)
    );
}

#[test]
fn a_ridge_ending_on_a_cut() {
    let gable = RoofPiece {
        quad: rect(0.0, 0.0, 5.0, 10.0),
        planes: vec![[3.0, 0.0, 0.5], [8.0, 0.0, -0.5]],
    };
    for (z, want) in [(3.0, 362.5), (5.5, 487.5), (7.0, 562.5)] {
        solid(
            &square(),
            &[gable.clone(), flat(rect(5.0, 0.0, 10.0, 10.0), z)],
            want,
        );
    }
}

#[test]
fn heights_crossing_along_a_cut_flip_the_wall() {
    let slope = |x0, x1, z, s| RoofPiece {
        quad: rect(x0, 0.0, x1, 10.0),
        planes: vec![[z, 0.0, s]],
    };
    let p = solid(
        &square(),
        &[slope(0.0, 5.0, 3.0, 0.4), slope(5.0, 10.0, 7.0, -0.4)],
        500.0,
    );
    // Two triangles, meeting in one point.
    let walls = p
        .faces
        .iter()
        .filter(|f| f.iter().all(|&i| (p.positions[i][0] - 5.0).abs() < 1e-9))
        .count();
    assert_eq!(walls, 2);
}

#[test]
fn courtyard_and_large_coordinates() {
    let (x, y) = (500_000.0, 9_300_000.0);
    let ring = |r: [V2; 4]| r.to_vec();
    let rings = vec![
        ring(rect(x, y, x + 10.0, y + 10.0)),
        ring(rect(x + 3.0, y + 3.0, x + 7.0, y + 7.0)),
    ];
    let pieces = [
        flat(rect(x - 1.0, y - 1.0, x + 5.0, y + 11.0), 3.0),
        flat(rect(x + 5.0, y - 1.0, x + 11.0, y + 11.0), 5.0),
    ];
    // Rounding at these coordinates is fine for the builder, not for a volume
    // taken about the world origin: move the solid back first.
    let mut p = roof_solid_pieces(&rings, 0.0, &pieces).expect("solid");
    for q in &mut p.positions {
        (q[0], q[1]) = (q[0] - x, q[1] - y);
    }
    assert!((volume(&p) - 84.0 * 4.0).abs() < 1e-4);
}

#[test]
fn bad_input_is_refused() {
    let whole = [flat(rect(0.0, 0.0, 10.0, 10.0), 3.0)];
    let build = |rings: &[Vec<V2>], pieces: &[RoofPiece]| roof_solid_pieces(rings, 0.0, pieces);
    let half = [flat(rect(0.0, 0.0, 5.0, 10.0), 3.0)];
    assert_eq!(build(&square(), &half), Err(RoofError::Invalid));
    assert_eq!(build(&square(), &[]), Err(RoofError::Invalid));
    assert_eq!(build(&[], &whole), Err(RoofError::NotSimple));
    let bow = vec![vec![[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 8.0]]];
    assert_eq!(build(&bow, &whole), Err(RoofError::NotSimple));
    let outside = vec![square()[0].clone(), rect(20.0, 0.0, 22.0, 2.0).to_vec()];
    assert_eq!(build(&outside, &whole), Err(RoofError::NotSimple));
    let huge = vec![rect(0.0, 0.0, 1e6, 10.0).to_vec()];
    assert_eq!(build(&huge, &whole), Err(RoofError::NotSimple));
    let low = [flat(rect(0.0, 0.0, 10.0, 10.0), -1.0)];
    assert_eq!(build(&square(), &low), Err(RoofError::BadHeight));
    let nan = [flat(rect(0.0, 0.0, 10.0, 10.0), f64::NAN)];
    assert_eq!(build(&square(), &nan), Err(RoofError::Invalid));
    let line = [flat(rect(0.0, 0.0, 10.0, 0.0), 3.0)];
    assert_eq!(build(&square(), &line), Err(RoofError::Invalid));
}

#[test]
fn the_same_input_gives_the_same_solid() {
    let pieces = [
        RoofPiece {
            quad: rect(-1.0, -1.0, 6.3, 9.0),
            planes: vec![[3.0, 0.2, 0.5], [7.0, 0.0, -0.5], [4.5, 0.0, 0.0]],
        },
        flat(rect(6.3, -1.0, 11.0, 9.0), 4.0),
    ];
    let a = roof_solid_pieces(&l_shape(), 0.0, &pieces).unwrap();
    assert_eq!(a, roof_solid_pieces(&l_shape(), 0.0, &pieces).unwrap());
    for k in 1..6 {
        let mut turned = l_shape();
        turned[0].rotate_left(k);
        let b = roof_solid_pieces(&turned, 0.0, &pieces).unwrap();
        assert!((volume(&a) - volume(&b)).abs() < 1e-6);
    }
}

fn wild() -> impl Strategy<Value = f64> {
    prop_oneof![
        4 => -10.0..10.0f64,
        4 => (-3..4i32).prop_map(f64::from),
        1 => prop::sample::select(vec![
            f64::NAN, f64::INFINITY, -f64::INFINITY, 1e308, -1e308, 1e9, 1e-9, 0.0,
        ]),
    ]
}

fn wild_point() -> impl Strategy<Value = V2> {
    [wild(), wild()]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn garbage_does_not_panic(
        rings in prop::collection::vec(prop::collection::vec(wild_point(), 0..7), 0..3),
        base in wild(),
        parts in prop::collection::vec(
            ([wild_point(), wild_point(), wild_point(), wild_point()],
             prop::collection::vec([wild(), wild(), wild()], 0..4)),
            0..4,
        ),
        points in prop::collection::vec([wild(), wild(), wild()], 0..40),
    ) {
        let pieces: Vec<RoofPiece> = parts
            .into_iter()
            .map(|(quad, planes)| RoofPiece { quad, planes })
            .collect();
        let _ = roof_solid_pieces(&rings, base, &pieces);
        // The same parts over a sound footprint.
        let _ = roof_solid_pieces(&square(), base, &pieces);
        let _ = fit_roof_pieces(&rings, base, &points, |_| true);
    }
}

/// Points every `step` m over the footprint, at the height `z` gives.
fn cloud(rings: &[Vec<V2>], step: f64, z: impl Fn(f64, f64) -> f64) -> Vec<[f64; 3]> {
    let inside = |p: V2| {
        let mut odd = false;
        for r in rings {
            for k in 0..r.len() {
                let (a, b) = (r[k], r[(k + 1) % r.len()]);
                if (a[1] > p[1]) != (b[1] > p[1])
                    && a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) > p[0]
                {
                    odd = !odd;
                }
            }
        }
        odd
    };
    let all = rings.iter().flatten();
    let (w, h) = all.fold((0.0f64, 0.0f64), |m, p| (m.0.max(p[0]), m.1.max(p[1])));
    (0..(h / step) as usize)
        .flat_map(|j| (0..(w / step) as usize).map(move |i| (i, j)))
        .map(|(i, j)| [(i as f64 + 0.5) * step, (j as f64 + 0.5) * step])
        .filter(|&p| inside(p))
        .map(|p| [p[0], p[1], z(p[0], p[1])])
        .collect()
}

fn fit(rings: &[Vec<V2>], points: &[[f64; 3]]) -> PiecesFit {
    let f = fit_roof_pieces(rings, 0.0, points, |_| true).expect("fit");
    volume(&f.solid);
    f
}

fn blocks() -> (Vec<Vec<V2>>, Vec<[f64; 3]>) {
    let rings = vec![rect(0.0, 0.0, 16.0, 8.0).to_vec()];
    let points = cloud(&rings, 0.25, |x, _| if x < 7.0 { 3.0 } else { 6.0 });
    (rings, points)
}

#[test]
fn two_flat_blocks() {
    let (rings, points) = blocks();
    let f = fit(&rings, &points);
    assert_eq!((f.pieces.len(), f.kind), (2, None));
    assert!(f.median < 0.01 && f.p90 < 0.01, "{} {}", f.median, f.p90);
    assert_eq!(f.points, points.len());
    assert_eq!(f, fit(&rings, &points), "deterministic");
}

#[test]
fn an_l_with_two_gables() {
    let rings = vec![vec![
        [0.0, 0.0],
        [16.0, 0.0],
        [16.0, 6.0],
        [6.0, 6.0],
        [6.0, 16.0],
        [0.0, 16.0],
    ]];
    let points = cloud(&rings, 0.25, |x, y| {
        if y < 6.0 && x >= 6.0 {
            5.0 - 0.6 * (y - 3.0).abs()
        } else {
            6.0 - 0.6 * (x - 3.0).abs()
        }
    });
    let f = fit(&rings, &points);
    assert!(f.pieces.len() >= 2, "{}", f.pieces.len());
    assert!(f.median < 0.02 && f.p90 < 0.1, "{} {}", f.median, f.p90);
}

#[test]
fn a_gable_off_centre_is_one_part() {
    let rings = vec![rect(0.0, 0.0, 12.0, 8.0).to_vec()];
    let points = cloud(&rings, 0.25, |_, y| {
        if y < 3.0 {
            3.0 + 0.8 * y
        } else {
            5.4 - 0.4 * (y - 3.0)
        }
    });
    let f = fit(&rings, &points);
    assert_eq!((f.pieces.len(), f.kind), (1, Some(RoofKind::Gable)));
    assert!(f.median < 0.01, "{}", f.median);
}

#[test]
fn noise_and_outliers() {
    let rings = vec![rect(0.0, 0.0, 12.0, 8.0).to_vec()];
    let mut seed = 7u64;
    let mut random = move || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as f64 / f64::from(1u32 << 31)
    };
    let points: Vec<[f64; 3]> = cloud(&rings, 0.2, |_, y| 5.0 - 0.5 * (y - 4.0).abs())
        .into_iter()
        .map(|p| {
            let noise = if random() < 0.1 {
                6.0 * random() - 3.0
            } else {
                0.1 * (random() - 0.5)
            };
            [p[0], p[1], p[2] + noise]
        })
        .collect();
    let f = fit(&rings, &points);
    assert!(
        f.median < 0.08,
        "{} with {} parts",
        f.median,
        f.pieces.len()
    );
}

#[test]
fn refusals() {
    let (rings, points) = blocks();
    assert_eq!(
        fit_roof_pieces(&rings, 0.0, &points[..19], |_| true),
        Err(FitError::TooFewPoints)
    );
    assert_eq!(
        fit_roof_pieces(&rings, 0.0, &points[..64], |_| true),
        Err(FitError::LowCoverage)
    );
    let mut tried = 0;
    let none = fit_roof_pieces(&rings, 0.0, &points, |_| {
        tried += 1;
        false
    });
    assert_eq!(none, Err(FitError::NoFit));
    assert!(tried > 1, "{tried}");
    let mut left = 3;
    let mut seen = Vec::new();
    fit_roof_pieces(&rings, 0.0, &points, |p| {
        seen.push(p.clone());
        left -= 1;
        left < 0
    })
    .expect("fourth try");
    assert_eq!(seen.len(), 4);
    assert_ne!(seen[0], seen[1], "a nudge changes the solid");
}

#[test]
fn a_footprint_out_of_bounds_is_no_fit() {
    for size in [2000.0, 1e12] {
        let rings = vec![rect(0.0, 0.0, size, size).to_vec()];
        let points = vec![[1.0, 1.0, 5.0]; 100];
        assert_eq!(
            fit_roof_pieces(&rings, 0.0, &points, |_| true),
            Err(FitError::NoFit),
            "{size}"
        );
    }
}

#[test]
fn one_large_building_finishes() {
    // A comb of 16 teeth: 64 corners, under 1,000 m2, teeth of three heights.
    let mut ring = vec![[0.0, 0.0], [48.0, 0.0]];
    for k in (0..16).rev() {
        let x = 3.0 * f64::from(k);
        let h = 20.0 + f64::from(k % 3);
        ring.extend([[x + 3.0, h], [x + 1.0, h]]);
        ring.extend([[x + 1.0, 12.0], [x, 12.0]]);
    }
    // The last tooth is flush with the left side.
    let h = ring[ring.len() - 3][1];
    ring.truncate(ring.len() - 3);
    ring.push([0.0, h]);
    let rings = vec![ring];
    let height = |x: f64, y: f64| {
        if y > 12.0 {
            4.0 + (x / 3.0).floor() % 3.0
        } else {
            8.0 - 0.3 * (y - 6.0).abs()
        }
    };
    let all = cloud(&rings, 0.11, height);
    let points: Vec<[f64; 3]> = (0..50_000).map(|k| all[k * all.len() / 50_000]).collect();
    let start = std::time::Instant::now();
    let f = fit(&rings, &points);
    println!(
        "{} corners, {} points: {} parts, median {:.3}, p90 {:.3}, {:?}",
        rings[0].len(),
        f.points,
        f.pieces.len(),
        f.median,
        f.p90,
        start.elapsed()
    );
}

/// The same joint with a step of 1.5 tolerances, which is near the wall's own
/// top edge: a corner of a lower part on an outline side.
#[test]
fn a_hair_lower_part_touching_a_side_at_a_corner_is_refused() {
    let diamond = [[5.0, 0.0], [8.0, 3.0], [5.0, 6.0], [2.0, 3.0]];
    for step in [1.5e-6, 1e-3, 1.0] {
        let pieces = [
            flat(diamond, 10.0 - step),
            flat(rect(-1.0, -1.0, 11.0, 11.0), 10.0),
        ];
        assert_eq!(
            roof_solid_pieces(&square(), 0.0, &pieces),
            Err(RoofError::Invalid),
            "{step}"
        );
    }
}
