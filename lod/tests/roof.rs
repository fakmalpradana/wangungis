//! Roof solids: closed, planar, outward, with the volume the formula gives.

use proptest::prelude::*;
use std::collections::HashMap;
use wangungis_lod::{
    NEAR_RECT_M, RoofError, RoofKind, Surface, classify_at, near_rectangle, newell_normal,
    rectangle_of, roof_solid, roof_solid_polygon, roof_solid_polygon_turned, roof_solid_turned,
};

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

/// Every loop of the solid: each face's outer loop, then its holes.
fn loops(p: &wangungis_lod::Polyhedron) -> impl Iterator<Item = &Vec<usize>> {
    p.faces.iter().chain(p.face_holes.iter().flatten())
}

/// Volume by the divergence theorem, with the first vertex as origin.
fn volume(p: &wangungis_lod::Polyhedron) -> f64 {
    let o = p.positions[0];
    let mut six = 0.0;
    for f in loops(p) {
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
    for f in loops(p) {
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
        assert!(loops(p).any(|f| f.contains(&i)), "unused point {i}");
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
    for (f, holes) in p.faces.iter().zip(&p.face_holes) {
        let pts: Vec<P3> = f.iter().map(|&k| p.positions[k]).collect();
        let mut n = newell(&pts);
        for h in holes {
            let hp: Vec<P3> = h.iter().map(|&k| p.positions[k]).collect();
            let hn = newell(&hp);
            n = [n[0] + hn[0], n[1] + hn[1], n[2] + hn[2]];
        }
        let len = dot(n, n).sqrt();
        assert!(len > 1e-6, "zero-area face");
        let unit = [n[0] / len, n[1] / len, n[2] / len];
        let c0 = pts[0];
        for q in pts
            .iter()
            .chain(holes.iter().flatten().map(|&k| &p.positions[k]))
        {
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

/// Faces per surface class (by `classify_at`): ground, wall, roof, outer
/// ceiling. A face with a hole is classified by its outer loop.
fn classes(p: &wangungis_lod::Polyhedron) -> [usize; 4] {
    let mut n = [0; 4];
    let low = p
        .positions
        .iter()
        .map(|q| q[2])
        .fold(f64::INFINITY, f64::min);
    for f in &p.faces {
        let ring: Vec<P3> = f.iter().map(|&k| p.positions[k]).collect();
        let zmin = ring.iter().map(|q| q[2]).fold(f64::INFINITY, f64::min);
        match classify_at(newell_normal(&ring), zmin, low).expect("a class") {
            Surface::Ground => n[0] += 1,
            Surface::Wall => n[1] += 1,
            Surface::Roof => n[2] += 1,
            Surface::OuterCeiling => n[3] += 1,
            Surface::Window | Surface::Door => panic!("classify gave an opening"),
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
        oh in prop_oneof![Just(0.0), 0.01..1.5f64],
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
            // The roof is built over the rectangle grown by `oh` on each side.
            let (l2, w2) = (l + 2.0 * oh, w + 2.0 * oh);
            let (rise, run) = match kind {
                RoofKind::Flat => (0.0, 1.0),
                RoofKind::Shed => (r, w2),
                // Lower slope: 0.7 r over the inset 0.15 w.
                RoofKind::Mansard => (0.7 * r, 0.15 * w2),
                _ => (r, w2 / 2.0),
            };
            let slope = rise / run;
            let p = match roof_solid(rect, base, base + h, kind, r, oh) {
                Ok(p) => p,
                Err(RoofError::BadOverhang) => {
                    prop_assert!(
                        kind == RoofKind::Flat
                            || oh > w
                            || oh * slope < wangungis_lod::MIN_SIDE_M * 1.0001,
                        "{kind:?} refused at overhang {oh} slope {slope}"
                    );
                    prop_assert!(oh > 0.0);
                    continue;
                }
                Err(e) => {
                    // Only a roof over tan 80 degrees may be refused, as TooSteep.
                    prop_assert_eq!(e, RoofError::TooSteep);
                    prop_assert!(slope > 5.6, "{kind:?} refused at slope {slope}");
                    continue;
                }
            };
            prop_assert!(kind != RoofKind::Flat || oh == 0.0);
            check_shape(&p, kind);
            let c = classes(&p);
            let walls = match kind {
                _ if oh == 0.0 => 4,
                RoofKind::Gable => 6,
                RoofKind::Shed => 7,
                _ => 4,
            };
            prop_assert!(
                c[0] == 1 && c[3] == usize::from(oh > 0.0) && c[1] == walls && c[2] >= 1,
                "{kind:?}: {c:?}"
            );
            prop_assert_eq!(c.iter().sum::<usize>(), p.faces.len());
            // The roof part on the grown rectangle, plus the walls' prism.
            let body = |l: f64, w: f64, h: f64| match kind {
                RoofKind::Flat => l * w * h,
                RoofKind::Shed => l * w * (h + r / 2.0),
                RoofKind::Gable => l * w * h + l * w * r / 2.0,
                // Within MIN_SIDE_M of square the ridge collapses to a point.
                RoofKind::Hip if l - w <= wangungis_lod::MIN_SIDE_M => l * w * h + l * w * r / 3.0,
                RoofKind::Hip => l * w * h + r * w * (3.0 * l - w) / 6.0,
                RoofKind::Mansard => mansard_volume(l, w, h, r),
            };
            let want = body(l2, w2, 0.0) + area * h;
            let got = volume(&p);
            prop_assert!((got - want).abs() <= 1e-6 * want, "{kind:?}: {got} vs {want}");
        }
    }
}

#[test]
fn hip_volume_known_case() {
    // 10 x 4, ridge 2: prism 4*2/2*6 = 24, pyramid 4*4*2/3 = 32/3.
    let r = [[0.0, 0.0], [10.0, 0.0], [10.0, 4.0], [0.0, 4.0]];
    let p = roof_solid(r, 0.0, 3.0, RoofKind::Hip, 2.0, 0.0).unwrap();
    assert!((volume(&p) - (120.0 + 24.0 + 32.0 / 3.0)).abs() < 1e-9);
    // 10 x 4 flat body.
    let p = roof_solid(r, 0.0, 3.0, RoofKind::Flat, 0.0, 0.0).unwrap();
    assert!((volume(&p) - 120.0).abs() < 1e-9);
}

#[test]
fn square_hip_is_a_pyramid_and_square_gable_is_valid() {
    let r = [[0.0, 0.0], [6.0, 0.0], [6.0, 6.0], [0.0, 6.0]];
    let p = roof_solid(r, 0.0, 3.0, RoofKind::Hip, 2.0, 0.0).unwrap();
    check_shape(&p, RoofKind::Hip);
    assert!((volume(&p) - (108.0 + 2.0 * 36.0 / 3.0)).abs() < 1e-9);
    let p = roof_solid(r, 0.0, 3.0, RoofKind::Gable, 2.0, 0.0).unwrap();
    check_shape(&p, RoofKind::Gable);
}

#[test]
fn mansard_known_cases() {
    // 10 x 4, rise 1: d = 0.6; lower prismatoid 10 x 4 -> 8.8 x 2.8, upper
    // hip 0.3 over 8.8 x 2.8.
    let r = [[0.0, 0.0], [10.0, 0.0], [10.0, 4.0], [0.0, 4.0]];
    let p = roof_solid(r, 0.0, 3.0, RoofKind::Mansard, 1.0, 0.0).unwrap();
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
        let p = roof_solid(sq, 0.0, 3.0, RoofKind::Mansard, 2.0, 0.0).unwrap();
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
    assert!(roof_solid(r, 0.0, 3.0, RoofKind::Mansard, 4.8, 0.0).is_ok());
    for h in [4.9, 5.0] {
        assert_eq!(
            roof_solid(r, 0.0, 3.0, RoofKind::Mansard, h, 0.0),
            Err(RoofError::TooSteep)
        );
    }
    for h in [0.0, 0.005, 0.03] {
        assert_eq!(
            roof_solid(r, 0.0, 3.0, RoofKind::Mansard, h, 0.0),
            Err(RoofError::BadHeight),
            "{h}"
        );
    }
    // Inset 0.15 w under 1 cm, with a height that is neither too small nor too steep.
    let thin = [[0.0, 0.0], [10.0, 0.0], [10.0, 0.06], [0.0, 0.06]];
    assert_eq!(
        roof_solid(thin, 0.0, 3.0, RoofKind::Mansard, 0.05, 0.0),
        Err(RoofError::NotRectangle)
    );
}

const R10X4: [[f64; 2]; 4] = [[0.0, 0.0], [10.0, 0.0], [10.0, 4.0], [0.0, 4.0]];

#[test]
fn overhang_zero_is_the_plain_roof_and_known_volume() {
    // Gable 10 x 4, ridge 2, overhang 0.5: roof over 11 x 5 (11*5*2/2 = 55)
    // plus the walls' prism 40 * 3.
    let p = roof_solid(R10X4, 0.0, 3.0, RoofKind::Gable, 2.0, 0.5).unwrap();
    check_shape(&p, RoofKind::Gable);
    assert!((volume(&p) - 175.0).abs() < 1e-9);
    // One soffit with one hole, 8 points on 2 rings.
    let holed: Vec<_> = p.face_holes.iter().filter(|h| !h.is_empty()).collect();
    assert_eq!(holed.len(), 1);
    assert_eq!(holed[0].len(), 1);
    assert_eq!(classes(&p), [1, 6, 2, 1]);
    for kind in [
        RoofKind::Shed,
        RoofKind::Gable,
        RoofKind::Hip,
        RoofKind::Mansard,
    ] {
        let a = roof_solid(R10X4, 0.0, 3.0, kind, 2.0, 0.0).unwrap();
        assert!(a.face_holes.iter().all(Vec::is_empty));
        let b = roof_solid(R10X4, 0.0, 3.0, kind, 2.0, 0.5).unwrap();
        check_shape(&b, kind);
    }
}

#[test]
fn bad_overhangs_are_refused() {
    for o in [-0.5, f64::NAN, f64::INFINITY, 0.005, 1e-20, f64::MAX, 1e300] {
        assert_eq!(
            roof_solid(R10X4, 0.0, 3.0, RoofKind::Gable, 2.0, o),
            Err(RoofError::BadOverhang),
            "{o}"
        );
    }
    // A flat roof takes none: roof and soffit would be coplanar.
    assert_eq!(
        roof_solid(R10X4, 0.0, 3.0, RoofKind::Flat, 0.0, 0.5),
        Err(RoofError::BadOverhang)
    );
}

#[test]
fn overhang_clearance_boundary() {
    // Gable, w = 4, o = 0.5: grown w2 = 5, run 2.5. Clearance = o * r / 2.5
    // = 0.2 r: needs r >= 0.05.
    let g = |r: f64| roof_solid(R10X4, 0.0, 3.0, RoofKind::Gable, r, 0.5);
    assert_eq!(g(0.04), Err(RoofError::BadOverhang));
    assert!(g(0.06).is_ok());
    // Shed: run w2 = 5, clearance 0.1 r: needs r >= 0.1.
    let s = |r: f64| roof_solid(R10X4, 0.0, 3.0, RoofKind::Shed, r, 0.5);
    assert_eq!(s(0.09), Err(RoofError::BadOverhang));
    assert!(s(0.11).is_ok());
    // Mansard: rise 0.7 r over 0.15 * 5 = 0.75: 0.4667 r, needs r >= 0.0214,
    // but the upper rise 0.3 r must be 0.01 anyway (r >= 0.0334).
    let m = |r: f64| roof_solid(R10X4, 0.0, 3.0, RoofKind::Mansard, r, 0.01);
    // o = 0.01: 0.01 * 0.7 r / (0.15 * 4.02) >= 0.01 needs r >= 0.86.
    assert_eq!(m(0.8), Err(RoofError::BadOverhang));
    assert!(m(0.9).is_ok());
}

/// Corners of `rect` moved by up to 3.5 mm in x and y each (5 mm in all).
fn jitter(rect: [[f64; 2]; 4], by: [(f64, f64); 4]) -> Vec<[f64; 2]> {
    (0..4)
        .map(|k| [rect[k][0] + by[k].0, rect[k][1] + by[k].1])
        .collect()
}

fn mm() -> impl Strategy<Value = [(f64, f64); 4]> {
    let c = -0.0035..0.0035f64;
    let p = (c.clone(), c);
    [p.clone(), p.clone(), p.clone(), p]
}

/// Faces that look up: the roof's.
fn roof_faces(p: &wangungis_lod::Polyhedron) -> Vec<Vec<P3>> {
    p.faces
        .iter()
        .map(|f| f.iter().map(|&k| p.positions[k]).collect::<Vec<P3>>())
        .filter(|ring| {
            let n = newell(ring);
            n[2] > 0.1 * dot(n, n).sqrt()
        })
        .collect()
}

proptest! {
    #[test]
    fn turn_0_is_the_plain_roof(
        (rect, l, w) in rect_strategy(),
        oh in prop_oneof![Just(0.0), 0.05..0.4f64],
    ) {
        let r = 0.4 * l.min(w);
        for kind in [RoofKind::Flat, RoofKind::Shed, RoofKind::Gable, RoofKind::Hip, RoofKind::Mansard] {
            let plain = roof_solid(rect, 1.0, 4.0, kind, r, oh);
            prop_assert_eq!(&roof_solid_turned(rect, 1.0, 4.0, kind, r, oh, 0), &plain);
            if !matches!(kind, RoofKind::Shed | RoofKind::Gable) {
                prop_assert_eq!(&roof_solid_turned(rect, 1.0, 4.0, kind, r, oh, 3), &plain);
            }
        }
    }

    #[test]
    fn turned_gables_and_sheds_are_closed_with_the_right_volume(
        (rect, l, w) in rect_strategy(),
        h in 0.5..20.0f64,
        frac in 0.1..1.0f64,
        oh in prop_oneof![Just(0.0), 0.05..0.4f64],
    ) {
        // Under tan 80 degrees for every turn.
        let r = frac * 2.0 * l.min(w);
        // Side 0..1 of `rect` and the side across it, whichever way round.
        let sides = [0, 1].map(|k| {
            (rect[k + 1][0] - rect[k][0]).hypot(rect[k + 1][1] - rect[k][1])
        });
        prop_assume!((l - w).abs() > 0.01);
        prop_assert!((sides[0].max(sides[1]) - l.max(w)).abs() < 1e-6);
        for kind in [RoofKind::Gable, RoofKind::Shed] {
            for turn in 0..4u8 {
                // A grown gable or shed may leave too small a gap: refused.
                let Ok(p) = roof_solid_turned(rect, 0.0, h, kind, r, oh, turn) else {
                    prop_assert!(oh > 0.0, "{:?} {}", kind, turn);
                    continue;
                };
                check_shape(&p, kind);
                let top = p.positions.iter().map(|q| q[2]).fold(0.0, f64::max);
                prop_assert!((top - h - r).abs() < 1e-9);
                if oh == 0.0 {
                    let want = l * w * (h + r / 2.0);
                    prop_assert!((volume(&p) - want).abs() <= 1e-6 * want);
                }
                if kind == RoofKind::Gable && oh == 0.0 {
                    // The ridge's direction: the long side at turn 0 and 2,
                    // the short side at an odd turn.
                    let top: Vec<&P3> = p
                        .positions
                        .iter()
                        .filter(|q| (q[2] - h - r).abs() < 1e-9)
                        .collect();
                    prop_assert_eq!(top.len(), 2);
                    let ridge = (top[0][0] - top[1][0]).hypot(top[0][1] - top[1][1]);
                    let want = if turn % 2 == 0 { l.max(w) } else { l.min(w) };
                    prop_assert!((ridge - want).abs() < 1e-6);
                }
            }
        }
    }

    #[test]
    fn a_footprint_millimetres_off_is_roofed_as_a_rectangle(
        (rect, l, w) in rect_strategy(),
        by in mm(),
    ) {
        prop_assume!(l.min(w) >= 1.1);
        let ring = jitter(rect, by);
        let near = near_rectangle(&ring).expect("near a rectangle");
        for k in 0..4 {
            // Same order and direction, and no corner moved far.
            prop_assert!((near[k][0] - ring[k][0]).hypot(near[k][1] - ring[k][1]) <= NEAR_RECT_M);
        }
        prop_assert!(rectangle_of(&near).is_some());
        let one = std::slice::from_ref(&ring);
        let r = 0.5 * l.min(w);
        let gable = roof_solid_polygon(one, 0.0, 3.0, RoofKind::Gable, r, 0.0).unwrap();
        prop_assert_eq!(roof_faces(&gable).len(), 2);
        prop_assert!(roof_solid_polygon(one, 0.0, 3.0, RoofKind::Mansard, r, 0.0).is_ok());
        prop_assert!(roof_solid_polygon_turned(one, 0.0, 3.0, RoofKind::Gable, r, 0.0, 1).is_ok());
        // A flat roof keeps the footprint as measured.
        let flat = roof_solid_polygon(one, 0.0, 3.0, RoofKind::Flat, 0.0, 0.0).unwrap();
        for p in &ring {
            prop_assert!(flat.positions.iter().any(|q| q[0] == p[0] && q[1] == p[1]));
        }
    }
}

#[test]
fn near_rectangle_keeps_exact_ones_and_refuses_the_rest() {
    let exact = [[1.0, 2.0], [11.0, 2.0], [11.0, 7.0], [1.0, 7.0]];
    assert_eq!(near_rectangle(&exact), Some(exact));
    // Both top corners 3 cm in: 1.5 cm from the mean rectangle, so the
    // skeleton path stays.
    let off = [[0.0, 0.0], [12.0, 0.0], [11.97, 5.0], [0.03, 5.0]];
    assert_eq!(near_rectangle(&off), None);
    assert_eq!(
        roof_solid_polygon(&[off.to_vec()], 0.0, 3.0, RoofKind::Mansard, 1.0, 0.0),
        Err(RoofError::RectangleOnly)
    );
    // The mean rectangle shares one stray corner over all four (a quarter
    // each): 3 cm on one corner is accepted, 5 cm is not.
    let one = |y: f64| [[0.0, 0.0], [12.0, 0.0], [12.0, 5.0], [0.0, 5.0 + y]];
    assert!(near_rectangle(&one(0.03)).is_some());
    assert_eq!(near_rectangle(&one(0.05)), None);
    // The long sides set the direction: an even mean with the short ones would
    // put a corner of this parallelogram just over 1 cm away.
    let leaning = [[0.0, 0.0], [10.0, 0.0], [10.018, 2.0], [0.018, 2.0]];
    assert!(near_rectangle(&leaning).is_some());
    // A sliver is never moved, though 5 mm off.
    let sliver = [[0.0, 0.0], [12.0, 0.0], [12.0, 0.5], [0.0, 0.505]];
    assert_eq!(near_rectangle(&sliver), None);
    // Five corners, non-finite values, and nothing.
    let five = [
        [0.0, 0.0],
        [6.0, -0.005],
        [12.0, 0.0],
        [12.0, 5.0],
        [0.0, 5.0],
    ];
    assert_eq!(near_rectangle(&five), None);
    assert_eq!(
        near_rectangle(&[[0.0, f64::NAN], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]),
        None
    );
    assert_eq!(near_rectangle(&[]), None);
}
