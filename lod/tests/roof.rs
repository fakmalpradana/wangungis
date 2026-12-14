//! Roof solids: closed, planar, outward, with the volume the formula gives.

use proptest::prelude::*;
use std::collections::HashMap;
use wangungis_lod::{RoofKind, roof_solid};

type P3 = [f64; 3];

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

/// Newell normal (twice the area vector) of a face.
fn newell(pts: &[P3]) -> P3 {
    let mut n = [0.0; 3];
    for k in 0..pts.len() {
        let (a, b) = (pts[k], pts[(k + 1) % pts.len()]);
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    n
}

/// Volume by the divergence theorem, with the first vertex as origin.
fn volume(p: &wangungis_lod::Polyhedron) -> f64 {
    let o = p.positions[0];
    let mut six = 0.0;
    for f in &p.faces {
        for k in 1..f.len() - 1 {
            let (a, b, c) = (
                sub(p.positions[f[0]], o),
                sub(p.positions[f[k]], o),
                sub(p.positions[f[k + 1]], o),
            );
            six += dot(a, cross(b, c));
        }
    }
    six / 6.0
}

fn check_shape(p: &wangungis_lod::Polyhedron, kind: RoofKind) {
    // Every directed edge once, its reverse once.
    let mut edges: HashMap<(usize, usize), u32> = HashMap::new();
    for f in &p.faces {
        let mut distinct = f.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert!(f.len() >= 3 && distinct.len() == f.len(), "face {f:?}");
        for k in 0..f.len() {
            *edges.entry((f[k], f[(k + 1) % f.len()])).or_default() += 1;
        }
    }
    for (&(a, b), &n) in &edges {
        assert_eq!(n, 1, "edge {a}->{b} used {n} times");
        assert_eq!(edges.get(&(b, a)), Some(&1), "edge {a}->{b} has no mate");
    }
    // No duplicate positions, every position used.
    for i in 0..p.positions.len() {
        assert!(p.faces.iter().any(|f| f.contains(&i)), "unused point {i}");
        for j in 0..i {
            assert_ne!(p.positions[i], p.positions[j], "duplicate point");
        }
    }
    let extent = p
        .positions
        .iter()
        .flat_map(|q| (0..3).map(move |k| q[k]))
        .fold(0.0f64, |m, v| m.max(v.abs()));
    let mut up = false;
    for f in &p.faces {
        let pts: Vec<P3> = f.iter().map(|&k| p.positions[k]).collect();
        let n = newell(&pts);
        let len = dot(n, n).sqrt();
        assert!(len > 1e-6, "zero-area face");
        let unit = [n[0] / len, n[1] / len, n[2] / len];
        let c0 = pts[0];
        for q in &pts {
            let off = dot(sub(*q, c0), unit).abs();
            assert!(off <= 1e-9 * extent.max(1.0), "face off plane by {off}");
        }
        up |= unit[2] > 0.1;
    }
    assert!(volume(p) > 0.0);
    if kind != RoofKind::Flat {
        assert!(up, "no sloped roof face");
    }
}

fn rect_strategy() -> impl Strategy<Value = ([[f64; 2]; 4], f64, f64)> {
    (
        -2000.0..2000.0f64,
        -2000.0..2000.0f64,
        0.5..60.0f64,
        0.5..60.0f64,
        0.0..std::f64::consts::TAU,
        0usize..4,
        any::<bool>(),
    )
        .prop_map(|(cx, cy, l, w, ang, shift, flip)| {
            let (s, k) = ang.sin_cos();
            let mut pts: Vec<[f64; 2]> = [[0.0, 0.0], [l, 0.0], [l, w], [0.0, w]]
                .iter()
                .map(|p| [cx + p[0] * k - p[1] * s, cy + p[0] * s + p[1] * k])
                .collect();
            if flip {
                pts.reverse();
            }
            pts.rotate_left(shift);
            ([pts[0], pts[1], pts[2], pts[3]], l, w)
        })
}

proptest! {
    #[test]
    fn roofs_are_closed_planar_and_have_the_right_volume(
        (rect, l0, w0) in rect_strategy(),
        base in -50.0..50.0f64,
        h in 0.5..40.0f64,
        frac in 0.02..1.0f64,
    ) {
        let (l, w) = (l0.max(w0), l0.min(w0));
        // Ridge up to 4 short sides: gable and hip (r over w/2) pass tan 80
        // degrees (5.67) from frac 0.71, shed (r over w) never does.
        let r = frac * w * 4.0;
        let area = l * w;
        for kind in [RoofKind::Flat, RoofKind::Shed, RoofKind::Gable, RoofKind::Hip] {
            let slope = match kind {
                RoofKind::Flat => 0.0,
                RoofKind::Shed => r / w,
                _ => r / (w / 2.0),
            };
            let p = match roof_solid(rect, base, base + h, kind, r) {
                Ok(p) => p,
                Err(e) => {
                    // Only a roof over tan 80 degrees may be refused, as TooSteep.
                    prop_assert_eq!(e, wangungis_lod::RoofError::TooSteep);
                    prop_assert!(slope > 5.6, "{kind:?} refused at slope {slope}");
                    continue;
                }
            };
            check_shape(&p, kind);
            let want = match kind {
                RoofKind::Flat => area * h,
                RoofKind::Shed => area * (h + r / 2.0),
                RoofKind::Gable => area * h + l * w * r / 2.0,
                // Within MIN_SIDE_M of square the ridge collapses to a point.
                RoofKind::Hip if l - w <= wangungis_lod::MIN_SIDE_M => area * h + area * r / 3.0,
                RoofKind::Hip => area * h + r * w * (3.0 * l - w) / 6.0,
            };
            let got = volume(&p);
            prop_assert!((got - want).abs() <= 1e-6 * want, "{kind:?}: {got} vs {want}");
        }
    }
}

#[test]
fn hip_volume_known_case() {
    // 10 x 4, ridge 2: prism 4*2/2*6 = 24, pyramid 4*4*2/3 = 32/3.
    let r = [[0.0, 0.0], [10.0, 0.0], [10.0, 4.0], [0.0, 4.0]];
    let p = roof_solid(r, 0.0, 3.0, RoofKind::Hip, 2.0).unwrap();
    assert!((volume(&p) - (120.0 + 24.0 + 32.0 / 3.0)).abs() < 1e-9);
    // 10 x 4 flat body.
    let p = roof_solid(r, 0.0, 3.0, RoofKind::Flat, 0.0).unwrap();
    assert!((volume(&p) - 120.0).abs() < 1e-9);
}

#[test]
fn square_hip_is_a_pyramid_and_square_gable_is_valid() {
    let r = [[0.0, 0.0], [6.0, 0.0], [6.0, 6.0], [0.0, 6.0]];
    let p = roof_solid(r, 0.0, 3.0, RoofKind::Hip, 2.0).unwrap();
    check_shape(&p, RoofKind::Hip);
    assert!((volume(&p) - (108.0 + 2.0 * 36.0 / 3.0)).abs() < 1e-9);
    let p = roof_solid(r, 0.0, 3.0, RoofKind::Gable, 2.0).unwrap();
    check_shape(&p, RoofKind::Gable);
}
