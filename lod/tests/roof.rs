//! Roof solids: closed, planar, outward, with the volume the formula gives.

use proptest::prelude::*;
use std::collections::HashMap;
use wangungis_lod::{RoofKind, Surface, classify, newell_normal, roof_solid};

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

/// Faces per surface class: ground, wall, roof.
fn classes(p: &wangungis_lod::Polyhedron) -> [usize; 3] {
    let mut n = [0; 3];
    for f in &p.faces {
        let ring: Vec<P3> = f.iter().map(|&k| p.positions[k]).collect();
        match classify(newell_normal(&ring)).expect("a class") {
            Surface::Ground => n[0] += 1,
            Surface::Wall => n[1] += 1,
            Surface::Roof => n[2] += 1,
        }
    }
    n
}

/// Mansard volume from a prismatoid (lower slope) plus a hip (upper), not
/// from the builder's own points: `l >= w`, walls `h` high, rise `r`.
fn mansard_volume(l: f64, w: f64, h: f64, r: f64) -> f64 {
    let d = 0.15 * w;
    let (h1, h2) = (0.7 * r, 0.3 * r);
    let (l2, w2) = (l - 2.0 * d, w - 2.0 * d);
    // Prismatoid rule: H/6 (A0 + 4 Amid + A1), exact for planar sides.
    let lower = h1 / 6.0 * (l * w + 4.0 * (l - d) * (w - d) + l2 * w2);
    let upper = if l - w <= wangungis_lod::MIN_SIDE_M {
        l2 * w2 * h2 / 3.0
    } else {
        h2 * w2 * (3.0 * l2 - w2) / 6.0
    };
    l * w * h + lower + upper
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
        for kind in [
            RoofKind::Flat,
            RoofKind::Shed,
            RoofKind::Gable,
            RoofKind::Hip,
            RoofKind::Mansard,
        ] {
            let slope = match kind {
                RoofKind::Flat => 0.0,
                RoofKind::Shed => r / w,
                // Lower slope: 0.7 r over the inset 0.15 w.
                RoofKind::Mansard => 0.7 * r / (0.15 * w),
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
            let c = classes(&p);
            prop_assert!(c[0] == 1 && c[1] == 4 && c[2] >= 1, "{kind:?}: {c:?}");
            prop_assert_eq!(c[0] + c[1] + c[2], p.faces.len());
            let want = match kind {
                RoofKind::Flat => area * h,
                RoofKind::Shed => area * (h + r / 2.0),
                RoofKind::Gable => area * h + l * w * r / 2.0,
                // Within MIN_SIDE_M of square the ridge collapses to a point.
                RoofKind::Hip if l - w <= wangungis_lod::MIN_SIDE_M => area * h + area * r / 3.0,
                RoofKind::Hip => area * h + r * w * (3.0 * l - w) / 6.0,
                RoofKind::Mansard => mansard_volume(l, w, h, r),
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

#[test]
fn mansard_known_cases() {
    // 10 x 4, rise 1: d = 0.6; lower prismatoid 10 x 4 -> 8.8 x 2.8, upper
    // hip 0.3 over 8.8 x 2.8.
    let r = [[0.0, 0.0], [10.0, 0.0], [10.0, 4.0], [0.0, 4.0]];
    let p = roof_solid(r, 0.0, 3.0, RoofKind::Mansard, 1.0).unwrap();
    check_shape(&p, RoofKind::Mansard);
    // 8 wall corners, 4 break, 2 ridge; 1 + 4 + 4 + 4 faces.
    assert_eq!((p.positions.len(), p.faces.len()), (14, 13));
    let lower = 0.7 / 6.0 * (40.0 + 4.0 * 9.4 * 3.4 + 8.8 * 2.8);
    let upper = 0.3 * 2.8 * (3.0 * 8.8 - 2.8) / 6.0;
    assert!((volume(&p) - (120.0 + lower + upper)).abs() < 1e-9);
    let top = p.positions.iter().map(|q| q[2]).fold(f64::MIN, f64::max);
    assert!((top - 4.0).abs() < 1e-12);
    // Square, and a near-square (l = w + 1e-4): one apex, no sliver ridge.
    for l in [6.0, 6.0001] {
        let sq = [[0.0, 0.0], [l, 0.0], [l, 6.0], [0.0, 6.0]];
        let p = roof_solid(sq, 0.0, 3.0, RoofKind::Mansard, 2.0).unwrap();
        check_shape(&p, RoofKind::Mansard);
        assert_eq!((p.positions.len(), p.faces.len()), (13, 13), "l = {l}");
        assert!((volume(&p) - mansard_volume(l, 6.0, 3.0, 2.0)).abs() < 1e-9);
    }
}

#[test]
fn mansard_steepness_and_tiny_rise_are_refused() {
    use wangungis_lod::RoofError;
    // Lower slope (14/3) H / w: tan 80 degrees = 5.67 at H = 1.215 w.
    let r = [[0.0, 0.0], [10.0, 0.0], [10.0, 4.0], [0.0, 4.0]];
    assert!(roof_solid(r, 0.0, 3.0, RoofKind::Mansard, 4.8).is_ok());
    for h in [4.9, 5.0] {
        assert_eq!(
            roof_solid(r, 0.0, 3.0, RoofKind::Mansard, h),
            Err(RoofError::TooSteep)
        );
    }
    for h in [0.0, 0.005, 0.03] {
        assert_eq!(
            roof_solid(r, 0.0, 3.0, RoofKind::Mansard, h),
            Err(RoofError::BadHeight),
            "{h}"
        );
    }
    // Inset 0.15 w under 1 cm, with a height that is neither too small nor too steep.
    let thin = [[0.0, 0.0], [10.0, 0.0], [10.0, 0.06], [0.0, 0.06]];
    assert_eq!(
        roof_solid(thin, 0.0, 3.0, RoofKind::Mansard, 0.05),
        Err(RoofError::NotRectangle)
    );
}
