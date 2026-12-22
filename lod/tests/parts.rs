//! Component shapes: closed, planar, one shell, with the volume and bounding
//! box the parameters give.

use proptest::prelude::*;
use std::collections::HashMap;
use std::f64::consts::PI;
use wangungis_lod::{Leaf, MIN_SIDE_M, PLANE_TOL_M, Panes, Part, PartError, Polyhedron, Section};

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

fn loops(p: &Polyhedron, i: usize) -> Vec<&Vec<usize>> {
    std::iter::once(&p.faces[i])
        .chain(&p.face_holes[i])
        .collect()
}

/// Closed manifold, planar faces, one connected shell; returns the volume.
fn check_solid(p: &Polyhedron) -> f64 {
    assert_eq!(p.faces.len(), p.face_holes.len());
    let mut edges: HashMap<(usize, usize), usize> = HashMap::new();
    let mut used = vec![false; p.positions.len()];
    let o = p.positions[0];
    let mut six = 0.0;
    for i in 0..p.faces.len() {
        let mut n = [0.0; 3];
        for lp in loops(p, i) {
            assert!(lp.len() >= 3);
            for k in 0..lp.len() {
                let (a, b) = (lp[k], lp[(k + 1) % lp.len()]);
                used[a] = true;
                assert!(edges.insert((a, b), i).is_none(), "edge {a}->{b} twice");
                let v = cross(sub(p.positions[a], o), sub(p.positions[b], o));
                n = [n[0] + v[0], n[1] + v[1], n[2] + v[2]];
            }
            for k in 1..lp.len() - 1 {
                let [a, b, c] = [lp[0], lp[k], lp[k + 1]].map(|q| sub(p.positions[q], o));
                six += dot(a, cross(b, c));
            }
        }
        let len = dot(n, n).sqrt();
        assert!(len > 1e-6, "zero-area face {i}");
        let unit = n.map(|c| c / len);
        for lp in loops(p, i) {
            for &q in lp {
                let off = dot(sub(p.positions[q], p.positions[p.faces[i][0]]), unit);
                assert!(off.abs() <= PLANE_TOL_M, "face {i} off plane by {off}");
            }
        }
    }
    assert!(used.iter().all(|&u| u), "unused point");
    for i in 0..p.positions.len() {
        for j in 0..i {
            let d = sub(p.positions[i], p.positions[j]);
            assert!(dot(d, d).sqrt() > 1e-6, "duplicate point");
        }
    }
    // One shell, and no two neighbours in the same plane facing the same way.
    let normal = |i: usize| {
        let ring: Vec<P3> = p.faces[i].iter().map(|&k| p.positions[k]).collect();
        let n = wangungis_lod::newell_normal(&ring);
        let len = dot(n, n).sqrt();
        n.map(|c| c / len)
    };
    let mut root: Vec<usize> = (0..p.faces.len()).collect();
    fn find(r: &mut [usize], mut i: usize) -> usize {
        while r[i] != i {
            i = r[i];
        }
        i
    }
    for (&(a, b), &f) in &edges {
        let &g = edges.get(&(b, a)).expect("edge without mate");
        assert!(dot(normal(f), normal(g)) < 1.0 - 1e-9, "coplanar split");
        let (x, y) = (find(&mut root, f), find(&mut root, g));
        root[x] = y;
    }
    let first = find(&mut root, 0);
    for i in 1..p.faces.len() {
        assert_eq!(find(&mut root, i), first, "second shell");
    }
    six / 6.0
}

fn bbox(p: &Polyhedron) -> (P3, P3) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for q in &p.positions {
        for k in 0..3 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    (lo, hi)
}

/// The solid of `part`, checked against its volume and box.
fn expect(part: Part, volume: f64, lo: P3, hi: P3) {
    let p = part.solid().unwrap_or_else(|e| panic!("{part:?}: {e}"));
    let v = check_solid(&p);
    assert!(
        (v - volume).abs() <= 1e-9 * volume,
        "{part:?}: volume {v}, want {volume}"
    );
    let (a, b) = bbox(&p);
    for k in 0..3 {
        assert!((a[k] - lo[k]).abs() < 1e-12, "{part:?}: low {a:?} {lo:?}");
        assert!((b[k] - hi[k]).abs() < 1e-12, "{part:?}: high {b:?} {hi:?}");
    }
}

proptest! {
    #[test]
    fn window_frames(
        w in 0.2..4.0f64, h in 0.2..4.0f64, bar in 0.011..0.05f64, d in 0.011..0.3f64,
    ) {
        let (lo, hi) = ([-w / 2.0, 0.0, -h / 2.0], [w / 2.0, d, h / 2.0]);
        for (panes, glass) in [
            (Panes::One, (w - 2.0 * bar) * (h - 2.0 * bar)),
            (Panes::Two, (w - 3.0 * bar) * (h - 2.0 * bar)),
            (Panes::Four, (w - 3.0 * bar) * (h - 3.0 * bar)),
        ] {
            let part = Part::WindowFrame { width: w, height: h, bar, depth: d, panes };
            expect(part, d * (w * h - glass), lo, hi);
        }
    }

    #[test]
    fn door_leaves(
        w in 0.3..3.0f64, h in 0.5..3.0f64, bar in 0.011..0.12f64, t in 0.041..0.2f64,
    ) {
        let (lo, hi) = ([-w / 2.0, 0.0, -h / 2.0], [w / 2.0, t, h / 2.0]);
        for (leaf, volume) in [
            (Leaf::Solid, w * h * t),
            (Leaf::Glazed, t * (w * h - (w - 2.0 * bar) * (0.6 * h - bar))),
            (Leaf::Double, w * h * t - 2.0 * 0.01 * (t / 4.0) * h),
        ] {
            expect(Part::DoorLeaf { width: w, height: h, bar, thickness: t, leaf }, volume, lo, hi);
        }
    }

    #[test]
    fn balconies(
        w in 0.5..5.0f64, d in 0.3..3.0f64, s in 0.011..0.4f64,
        h in 0.011..1.5f64, t in 0.011..0.2f64,
    ) {
        expect(
            Part::Balcony { width: w, depth: d, slab: s, parapet_height: h, parapet_thickness: t },
            w * d * s + h * (w * d - (w - 2.0 * t) * (d - t)),
            [-w / 2.0, 0.0, -s],
            [w / 2.0, d, h],
        );
    }

    #[test]
    fn slabs_and_cornices(w in 0.02..20.0f64, d in 0.021..2.0f64, h in 0.021..1.0f64) {
        let (lo, hi) = ([-w / 2.0, 0.0, -h], [w / 2.0, d, 0.0]);
        expect(Part::Canopy { width: w, depth: d, thickness: h }, w * d * h, lo, hi);
        expect(Part::Sill { width: w, depth: d, height: h }, w * d * h, lo, hi);
        expect(Part::Cornice { width: w, depth: d, height: h }, 0.75 * w * d * h, lo, hi);
    }

    #[test]
    fn columns(dia in 0.06..1.5f64, extra in 0.011..8.0f64) {
        let h = dia + extra;
        let base = 2.0 * (1.4 * dia).powi(2) * 0.5 * dia;
        let r = 0.7 * dia;
        for (section, area) in [
            (Section::Round, 8.0 * (dia / 2.0).powi(2) * (PI / 8.0).sin()),
            (Section::Square, dia * dia),
        ] {
            expect(
                Part::Column { section, diameter: dia, height: h },
                base + area * (h - dia),
                [-r, -r, 0.0],
                [r, r, h],
            );
        }
    }
}

/// Every kind of part with its sizes taken from `v`.
fn all_parts(v: [f64; 5]) -> Vec<Part> {
    let [a, b, c, d, e] = v;
    let mut parts = vec![
        Part::Balcony {
            width: a,
            depth: b,
            slab: c,
            parapet_height: d,
            parapet_thickness: e,
        },
        Part::Canopy {
            width: a,
            depth: b,
            thickness: c,
        },
        Part::Sill {
            width: a,
            depth: b,
            height: c,
        },
        Part::Cornice {
            width: a,
            depth: b,
            height: c,
        },
    ];
    for panes in [Panes::One, Panes::Two, Panes::Four] {
        parts.push(Part::WindowFrame {
            width: a,
            height: b,
            bar: c,
            depth: d,
            panes,
        });
    }
    for leaf in [Leaf::Solid, Leaf::Glazed, Leaf::Double] {
        parts.push(Part::DoorLeaf {
            width: a,
            height: b,
            bar: c,
            thickness: d,
            leaf,
        });
    }
    for section in [Section::Round, Section::Square] {
        parts.push(Part::Column {
            section,
            diameter: a,
            height: b,
        });
    }
    parts
}

#[test]
fn bad_sizes_are_too_small() {
    let good = [1.0, 2.5, 0.08, 0.1, 0.1];
    for part in all_parts(good) {
        assert!(part.solid().is_ok(), "{part:?}");
    }
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -1.0, 0.009] {
        // Each size in turn, on every part that has it.
        for k in 0..5 {
            let mut v = good;
            v[k] = bad;
            for (part, whole) in all_parts(v).into_iter().zip(all_parts(good)) {
                // The part has this size when changing it changes the part.
                if format!("{part:?}") != format!("{whole:?}") {
                    assert_eq!(part.solid(), Err(PartError::TooSmall), "{part:?}");
                }
            }
        }
    }
}

/// `make(limit)` is the smallest that builds.
fn limit(limit: f64, make: impl Fn(f64) -> Part) {
    let over = make(limit + 1e-9);
    check_solid(&over.solid().unwrap_or_else(|e| panic!("{over:?}: {e}")));
    let under = make(limit - 1e-9);
    assert_eq!(under.solid(), Err(PartError::TooSmall), "{under:?}");
}

#[test]
fn limits() {
    let m = MIN_SIDE_M;
    let frame = |width, height, panes| Part::WindowFrame {
        width,
        height,
        bar: 0.05,
        depth: 0.05,
        panes,
    };
    limit(2.0 * 0.05 + m, |x| frame(x, 1.0, Panes::One));
    limit(3.0 * 0.05 + 2.0 * m, |x| frame(x, 1.0, Panes::Two));
    limit(3.0 * 0.05 + 2.0 * m, |x| frame(1.0, x, Panes::Four));
    let door = |width, height, thickness, leaf| Part::DoorLeaf {
        width,
        height,
        bar: 0.1,
        thickness,
        leaf,
    };
    limit(0.2 + m, |x| door(x, 2.0, 0.05, Leaf::Glazed));
    limit((0.1 + m) / 0.6, |x| door(1.0, x, 0.05, Leaf::Glazed));
    limit(4.0 * m, |x| door(1.0, 2.0, x, Leaf::Double));
    limit(3.0 * m, |x| door(x, 2.0, 0.05, Leaf::Double));
    let balcony = |width, depth| Part::Balcony {
        width,
        depth,
        slab: 0.1,
        parapet_height: 1.0,
        parapet_thickness: 0.1,
    };
    limit(0.2 + m, |x| balcony(x, 1.0));
    limit(0.1 + m, |x| balcony(1.0, x));
    limit(2.0 * m, |x| Part::Cornice {
        width: 1.0,
        depth: x,
        height: 0.3,
    });
    limit(2.0 * m, |x| Part::Cornice {
        width: 1.0,
        depth: 0.3,
        height: x,
    });
    let column = |section, diameter, height| Part::Column {
        section,
        diameter,
        height,
    };
    limit(5.0 * m, |x| column(Section::Square, x, 1.0));
    limit(m / (PI / 16.0).sin(), |x| column(Section::Round, x, 1.0));
    limit(0.3 + m, |x| column(Section::Round, 0.3, x));
    limit(m, |x| Part::Sill {
        width: x,
        depth: 0.1,
        height: 0.1,
    });
}

#[test]
fn absurd_sizes_do_not_panic() {
    for part in all_parts([1e308, 1e308, 1e307, 1e307, 1e307]) {
        let _ = part.solid();
    }
}

#[test]
fn names() {
    let names: std::collections::BTreeSet<&str> = all_parts([1.0, 2.5, 0.08, 0.1, 0.1])
        .iter()
        .map(Part::as_str)
        .collect();
    let want = [
        "balcony",
        "canopy",
        "column",
        "cornice",
        "door_leaf",
        "sill",
        "window_frame",
    ];
    assert_eq!(names.into_iter().collect::<Vec<_>>(), want);
}

/// Extent along `axis` of the points of `p` that `keep` selects.
fn extent(p: &Polyhedron, axis: usize, keep: impl Fn(P3) -> bool) -> (f64, f64) {
    p.positions
        .iter()
        .filter(|q| keep(**q))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), q| {
            (a.min(q[axis]), b.max(q[axis]))
        })
}

#[test]
fn shapes_the_right_way_round() {
    let near = |a: (f64, f64), b: (f64, f64)| {
        assert!(
            (a.0 - b.0).abs() < 1e-12 && (a.1 - b.1).abs() < 1e-12,
            "{a:?} {b:?}"
        );
    };
    // The glass of a door is at the top.
    let door = Part::DoorLeaf {
        width: 1.0,
        height: 2.0,
        bar: 0.1,
        thickness: 0.05,
        leaf: Leaf::Glazed,
    };
    let glass = |q: P3| q[0].abs() < 0.45;
    near(extent(&door.solid().unwrap(), 2, glass), (-0.2, 0.9));
    // A cornice is deepest at its top.
    let cornice = Part::Cornice {
        width: 2.0,
        depth: 0.2,
        height: 0.3,
    };
    let p = cornice.solid().unwrap();
    near(extent(&p, 1, |q| q[2] > -0.01), (0.0, 0.2));
    near(extent(&p, 1, |q| q[2] < -0.29), (0.0, 0.1));
    // The floor of a balcony reaches the wall, not the front.
    let balcony = Part::Balcony {
        width: 2.4,
        depth: 1.2,
        slab: 0.15,
        parapet_height: 1.0,
        parapet_thickness: 0.1,
    };
    let floor = |q: P3| q[2].abs() < 1e-12;
    near(extent(&balcony.solid().unwrap(), 1, floor), (0.0, 1.1));
}
