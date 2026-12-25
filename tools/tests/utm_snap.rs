//! Snapping and picking lose nothing at UTM-scale coordinates (issue 73,
//! feature #30): neither a large project origin nor a place far from it, on or
//! across a tile edge, changes the answer.

use inference::{ApertureMode, Axis, PickRay, SnapKind, SnapLock, SnapQuery, SnapWeights};
use kernel::{Plane, Point3, Vec3};
use proptest::prelude::*;
use wangungis_scene::project::{Project, TileKey};
use wangungis_scene::{PROJECT_BOUND_M, ProjectOrigin};
use wangungis_tools::{Hit, Scene};

const UTM: ProjectOrigin = ProjectOrigin {
    epsg: 32749,
    origin: [430_000.0, 9_140_000.0, 0.0],
};
const ZERO: ProjectOrigin = ProjectOrigin {
    epsg: 32749,
    origin: [0.0; 3],
};
/// Project-local error bound. One f64 ulp at 50 km is 7e-12 m, so this leaves
/// two orders of magnitude for the ray arithmetic.
const TOL: f64 = 1e-9;
/// World error bound: one ulp at northing 9.14e6 is 1.9e-9 m, plus `TOL`.
const WORLD_TOL: f64 = 4e-9;
/// Near the project origin, clear of the project axes.
const REF: [f64; 2] = [200.0, 200.0];

/// A `w` x `d` x `h` box whose minimum corner is at `base`.
#[derive(Debug, Clone, Copy)]
struct Shape {
    w: f64,
    d: f64,
    h: f64,
}

const BOX: Shape = Shape {
    w: 4.0,
    d: 3.0,
    h: 3.0,
};

fn at(base: [f64; 2], rel: [f64; 3]) -> Point3 {
    Point3::new(base[0] + rel[0], base[1] + rel[1], rel[2])
}

fn draw(
    s: &mut Scene,
    tile: Option<TileKey>,
    segments: &[(Point3, Point3)],
) -> (TileKey, kernel::SketchId) {
    let ground =
        Plane::from_point_normal(Point3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0)).unwrap();
    let drawn = s.draw(tile, ground, segments).unwrap();
    (drawn.tile, drawn.sketch.unwrap())
}

fn add_box(s: &mut Scene, base: [f64; 2], b: Shape) {
    add_box_in(s, None, base, b);
}

/// `tile` overrides the tile of the first corner.
fn add_box_in(s: &mut Scene, tile: Option<TileKey>, base: [f64; 2], b: Shape) {
    let r = [
        at(base, [0.0, 0.0, 0.0]),
        at(base, [b.w, 0.0, 0.0]),
        at(base, [b.w, b.d, 0.0]),
        at(base, [0.0, b.d, 0.0]),
    ];
    let segments: Vec<_> = (0..4).map(|k| (r[k], r[(k + 1) % 4])).collect();
    let (key, sk) = draw(s, tile, &segments);
    let region = s.project().tiles[&key].extrudable_regions(sk).unwrap()[0];
    s.extrude(key, sk, region, b.h).unwrap();
}

/// The box, a free line 4 m to its east, and a guide line over its top that
/// crosses the front edge a quarter of the way along.
fn scene(origin: ProjectOrigin, base: [f64; 2], b: Shape) -> Scene {
    let mut s = Scene::new(Project::new(Some(origin)).unwrap());
    add_box(&mut s, base, b);
    draw(
        &mut s,
        None,
        &[(
            at(base, [b.w + 4.0, 0.0, 0.0]),
            at(base, [b.w + 4.0, 4.0, 0.0]),
        )],
    );
    s.add_guide_line(at(base, [b.w / 4.0, 1.0, b.h]), Vec3::new(0.0, 1.0, 0.0))
        .unwrap();
    s
}

fn query(eye: Point3, target: Point3, aperture: f64) -> SnapQuery {
    SnapQuery {
        ray: PickRay {
            origin: eye,
            direction: target - eye,
        },
        anchor: None,
        lock: None,
        aperture,
        aperture_mode: ApertureMode::Cone,
        constraint_plane: None,
        weights: SnapWeights::default(),
        soft_axis_aperture_scale: None,
        off_plane_points: false,
        see_through_points: false,
    }
}

/// From the south-east and above; 0.004 rad is about 0.1 m at that range.
fn look(base: [f64; 2], rel: [f64; 3]) -> SnapQuery {
    let eye = at(base, [rel[0] + 6.0, rel[1] - 20.0, rel[2] + 15.0]);
    query(eye, at(base, rel), 0.004)
}

/// Every snap kind the scene offers: (name, target relative to the base, kind).
fn targets(b: Shape) -> Vec<(&'static str, [f64; 3], SnapKind)> {
    let Shape { w, d, h } = b;
    let x = w + 4.0;
    vec![
        ("corner", [0.0, 0.0, h], SnapKind::Endpoint),
        ("far top corner", [w, 0.0, h], SnapKind::Endpoint),
        ("edge middle", [w / 2.0, 0.0, h], SnapKind::Midpoint),
        ("on edge", [w * 0.8, 0.0, h], SnapKind::OnEdge),
        ("top face", [w * 0.65, d * 0.6, h], SnapKind::OnFace),
        ("front face", [w * 0.65, 0.0, h * 0.4], SnapKind::OnFace),
        ("line end", [x, 0.0, 0.0], SnapKind::Endpoint),
        ("line middle", [x, 2.0, 0.0], SnapKind::Midpoint),
        ("on line", [x, 1.0, 0.0], SnapKind::OnEdge),
    ]
}

/// A snap relative to `base`, checked against where it was aimed.
fn check(name: &str, hit: Option<Hit>, base: [f64; 2], rel: [f64; 3], kind: SnapKind) -> Vec3 {
    let hit = hit.unwrap_or_else(|| panic!("{name} at {base:?}: no snap"));
    assert_eq!(hit.snap.kind, kind, "{name} at {base:?}: {hit:?}");
    let miss = (hit.snap.position - at(base, rel)).length();
    assert!(miss <= TOL, "{name} at {base:?}: off by {miss:e} m");
    hit.snap.position - at(base, [0.0; 3])
}

/// Every target in the box's scene at `base` gives the same answer as at `REF`,
/// and picking reads the same depth.
fn same_as_at_reference(base: [f64; 2], b: Shape) {
    let mut near = scene(ZERO, REF, b);
    let mut far = scene(ZERO, base, b);
    for (name, rel, kind) in targets(b) {
        let want = check(name, near.snap(&look(REF, rel)), REF, rel, kind);
        let got = check(name, far.snap(&look(base, rel)), base, rel, kind);
        let drift = (got - want).length();
        assert!(drift <= TOL, "{name} at {base:?}: drifted {drift:e} m");
        // A ray exactly on an edge or vertex may pick either side of it, so
        // only rays aimed inside a face have one right depth.
        if kind == SnapKind::OnFace {
            let depth = |s: &mut Scene, b| s.pick_face(&look(b, rel).ray).expect(name).depth;
            let (a, z) = (depth(&mut near, REF), depth(&mut far, base));
            assert!((a - z).abs() <= TOL, "{name} at {base:?} pick: {a} / {z}");
        }
    }
}

#[test]
fn a_utm_origin_changes_no_bit_of_a_snap_or_pick() {
    for base in [REF, [499.0, 499.0], [-12_500.1, 31_499.9]] {
        let mut utm = scene(UTM, base, BOX);
        let mut zero = scene(ZERO, base, BOX);
        for (name, rel, kind) in targets(BOX) {
            let q = look(base, rel);
            let a = utm.snap(&q).expect(name);
            let z = zero.snap(&q).expect(name);
            assert_eq!(a.snap.kind, kind, "{name}");
            assert_eq!((a.tile, a.snap.kind), (z.tile, z.snap.kind), "{name}");
            let bits = |p: Point3| [p.x, p.y, p.z].map(f64::to_bits);
            assert_eq!(bits(a.snap.position), bits(z.snap.position), "{name}");
            // Bit identity holds for any ray, on an edge or not.
            let depth = |s: &mut Scene| s.pick_face(&q.ray).map(|f| f.depth.to_bits());
            assert_eq!(depth(&mut utm), depth(&mut zero), "{name} pick");

            let world = utm.project().origin.unwrap().to_world(a.snap.position);
            let want = [
                UTM.origin[0] + base[0] + rel[0],
                UTM.origin[1] + base[1] + rel[1],
                UTM.origin[2] + rel[2],
            ];
            for k in 0..3 {
                let miss = (world[k] - want[k]).abs();
                assert!(miss <= WORLD_TOL, "{name} axis {k}: off by {miss:e} m");
            }
        }
    }
}

#[test]
fn tile_middle_and_tile_edges_answer_like_the_origin() {
    // The middle of a tile, then both sides of the +500 and -500 edges.
    for base in [
        [2_998.0, -2_001.5],
        [495.9, 200.0],
        [499.9, 200.0],
        [500.1, 200.0],
        [-500.1, 200.0],
        [-499.9, 200.0],
        [200.0, 496.9],
        [200.0, 500.1],
        [499.9, 499.9],
    ] {
        same_as_at_reference(base, BOX);
    }
    // Astride the edge: 499 to 501.
    let narrow = Shape { w: 2.0, ..BOX };
    for base in [[499.0, 200.0], [200.0, 498.5], [-501.0, -501.5]] {
        same_as_at_reference(base, narrow);
    }
}

/// `check_local` accepts |coordinate| <= `PROJECT_BOUND_M` inclusive, so the
/// furthest places the API takes are those whose outermost vertex (the free
/// line at x = w + 4, y = 4) sits exactly on the bound.
#[test]
fn the_project_bound_answers_like_the_origin() {
    let lo = -PROJECT_BOUND_M;
    let hi = [PROJECT_BOUND_M - BOX.w - 4.0, PROJECT_BOUND_M - 4.0];
    for base in [hi, [lo, lo], [hi[0], lo], [lo, hi[1]]] {
        same_as_at_reference(base, BOX);
    }
}

#[test]
fn axis_inference_crosses_a_tile_edge() {
    for (base, axis, from, to) in [
        // Starts in tile 0, ends in tile 1.
        ([499.0, 200.0], Axis::X, [-1.0, -4.0, 0.0], [4.0, -4.0, 0.0]),
        ([200.0, 499.0], Axis::Y, [-4.0, -1.0, 0.0], [-4.0, 4.0, 0.0]),
        (
            [-501.0, 200.0],
            Axis::X,
            [-1.0, -4.0, 0.0],
            [4.0, -4.0, 0.0],
        ),
    ] {
        let mut near = scene(ZERO, REF, BOX);
        let mut far = scene(ZERO, base, BOX);
        let ends = [at(base, from), at(base, to)].map(|p| TileKey::of([p.x, p.y]));
        assert_ne!(ends[0], ends[1], "must cross a tile edge");
        for lock in [None, Some(SnapLock::Axis(axis))] {
            let run = |s: &mut Scene, b| {
                s.snap(&SnapQuery {
                    anchor: Some(at(b, from)),
                    lock,
                    ..look(b, to)
                })
            };
            let want = check("axis", run(&mut near, REF), REF, to, SnapKind::OnAxis);
            let got = check("axis", run(&mut far, base), base, to, SnapKind::OnAxis);
            assert!((got - want).length() <= TOL, "{base:?}: {got:?} / {want:?}");
        }
    }
}

/// Two boxes sharing a wall on a tile edge, one in each tile.
#[test]
fn a_corner_shared_across_a_tile_edge_snaps_exactly() {
    for edge in [500.0, -500.0, 49_500.0] {
        let mut s = Scene::new(Project::new(Some(UTM)).unwrap());
        // Each box in the tile of its own side; on a negative edge the first
        // corner of both would round to the same tile.
        let tiles = [edge - 2.0, edge + 2.0].map(|x| TileKey::of([x, 200.0]));
        assert_ne!(tiles[0], tiles[1]);
        add_box_in(&mut s, Some(tiles[0]), [edge - 4.0, 200.0], BOX);
        add_box_in(&mut s, Some(tiles[1]), [edge, 200.0], BOX);
        for eye_x in [-6.0, 0.0, 6.0] {
            let corner = [0.0, 0.0, BOX.h];
            let base = [edge, 200.0];
            let q = query(at(base, [eye_x, -20.0, 18.0]), at(base, corner), 0.004);
            check("shared", s.snap(&q), base, corner, SnapKind::Endpoint);
        }
    }
}

/// The guide line belongs to the tile of the point it was made through, which
/// need not be the box's tile.
#[test]
fn a_guide_crossing_an_edge_is_an_intersection_everywhere() {
    let rel = [BOX.w / 4.0, 0.0, BOX.h];
    let mut wrong = Vec::new();
    for base in [
        REF,
        [2_998.0, -2_001.5],
        [495.9, 200.0],
        [499.9, 200.0],
        [500.1, 200.0],
        [200.0, 496.9],
        [200.0, 500.1],
        [499.9, 499.9],
        [499.0, 499.0],
        [-500.1, 200.0],
        [-12_500.1, 31_499.9],
        [-PROJECT_BOUND_M, -PROJECT_BOUND_M],
    ] {
        let hit = scene(UTM, base, BOX)
            .snap(&look(base, rel))
            .expect("a snap");
        let miss = (hit.snap.position - at(base, rel)).length();
        if hit.snap.kind != SnapKind::Intersection || miss > TOL {
            wrong.push((base, hit.snap.kind, miss));
        }
    }
    assert!(wrong.is_empty(), "(base, kind, miss m): {wrong:?}");
}

/// Anywhere allowed, with half the cases hugging a tile edge.
fn coordinate() -> impl Strategy<Value = f64> {
    let max = PROJECT_BOUND_M - 50.0;
    prop_oneof![
        -PROJECT_BOUND_M..max,
        (-49i32..49, -50.0f64..0.5).prop_map(|(i, d)| f64::from(i) * 1_000.0 + 500.0 + d),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn any_box_anywhere_snaps_like_one_near_the_origin(
        (w, d, h) in (0.5f64..50.0, 0.5f64..50.0, 0.5f64..50.0),
        x in coordinate(),
        y in coordinate(),
        azimuth in -1.0f64..1.0,
        elevation in 0.35f64..1.2,
        range in 2.0f64..4.0,
    ) {
        let b = Shape { w, d, h };
        let dist = range * w.hypot(d).hypot(h) + 2.0;
        // Narrow enough that a thin box's other features stay out of the cone.
        let aperture = (0.03 * w.min(d).min(h) / dist).min(0.01);
        let view = [
            dist * elevation.cos() * azimuth.sin(),
            -dist * elevation.cos() * azimuth.cos(),
            dist * elevation.sin(),
        ];
        let q = |base: [f64; 2], rel: [f64; 3]| {
            let eye = at(base, [rel[0] + view[0], rel[1] + view[1], rel[2] + view[2]]);
            query(eye, at(base, rel), aperture)
        };
        let mut near = Scene::new(Project::new(Some(UTM)).unwrap());
        let mut far = Scene::new(Project::new(Some(UTM)).unwrap());
        add_box(&mut near, REF, b);
        add_box(&mut far, [x, y], b);
        for (name, rel, kind) in [
            ("corner", [0.0, 0.0, h], SnapKind::Endpoint),
            ("edge middle", [w / 2.0, 0.0, h], SnapKind::Midpoint),
            ("top face", [w * 0.3, d * 0.6, h], SnapKind::OnFace),
            ("front face", [w * 0.3, 0.0, h * 0.6], SnapKind::OnFace),
        ] {
            let want = check(name, near.snap(&q(REF, rel)), REF, rel, kind);
            let got = check(name, far.snap(&q([x, y], rel)), [x, y], rel, kind);
            prop_assert!((got - want).length() <= TOL, "{name}: {got:?} / {want:?}");
            let a = near.pick_face(&q(REF, rel).ray);
            let z = far.pick_face(&q([x, y], rel).ray);
            if kind == SnapKind::OnFace {
                let (a, z) = (a.expect("face near"), z.expect("face far"));
                prop_assert!((a.depth - z.depth).abs() <= TOL, "{name} pick");
            }
        }
    }
}

/// A sketch line along +y at height `z`, crossing over the front edge of a box
/// at `base` a quarter of the way along. `reach` decides the cell the line is
/// filed in, `tile` the tile. Drawn before the box, so that they stay apart.
fn crossed_box(base: [f64; 2], z: f64, reach: f64, tile: Option<TileKey>) -> Scene {
    let mut s = Scene::new(Project::new(Some(UTM)).unwrap());
    let x = BOX.w / 4.0;
    let up = Vec3::new(0.0, 0.0, 1.0);
    let plane = Plane::from_point_normal(Point3::new(0.0, 0.0, z), up).unwrap();
    s.draw(
        tile,
        plane,
        &[(at(base, [x, -1.3, z]), at(base, [x, reach, z]))],
    )
    .unwrap();
    add_box(&mut s, base, BOX);
    s
}

/// Plain, on the drawing plane through the crossing, and locked to each axis
/// that runs through it.
fn crossing_queries(base: [f64; 2]) -> Vec<SnapQuery> {
    let rel = [BOX.w / 4.0, 0.0, BOX.h];
    let plain = look(base, rel);
    let up = Vec3::new(0.0, 0.0, 1.0);
    let plane = Plane::from_point_normal(at(base, rel), up).unwrap();
    let locked = |axis, from| SnapQuery {
        anchor: Some(at(base, from)),
        lock: Some(SnapLock::Axis(axis)),
        ..plain
    };
    vec![
        plain,
        SnapQuery {
            constraint_plane: Some(plane),
            ..plain
        },
        locked(Axis::X, [-2.0, 0.0, BOX.h]),
        locked(Axis::Y, [BOX.w / 4.0, -3.0, BOX.h]),
    ]
}

#[test]
fn edges_in_different_cells_or_tiles_cross_as_they_do_in_one() {
    // Cell and tile borders: 200 m and 500 m.
    for (base, reach, tile) in [
        ([196.0, 50.0], 390.0, None),
        ([50.0, 196.0], 390.0, None),
        ([495.0, 200.0], 3.0, Some(TileKey { i: 1, j: 0 })),
        ([-505.0, 200.0], 3.0, Some(TileKey { i: 0, j: 0 })),
    ] {
        let mut one = crossed_box(REF, BOX.h, 3.0, None);
        let mut split = crossed_box(base, BOX.h, reach, tile);
        let rel = [BOX.w / 4.0, 0.0, BOX.h];
        for (i, (a, b)) in crossing_queries(REF)
            .into_iter()
            .zip(crossing_queries(base))
            .enumerate()
        {
            let want = one.snap(&a).unwrap();
            assert_eq!(want.snap.kind, SnapKind::Intersection, "query {i} in one");
            let got = split.snap(&b).unwrap();
            check("edge x edge", Some(got), base, rel, want.snap.kind);
            assert_eq!(
                (
                    got.snap.source.is_some() || got.snap.sketch_source.is_some(),
                    got.snap.crossed_edge.is_some(),
                    got.snap.projected_from.is_some(),
                ),
                (
                    want.snap.source.is_some() || want.snap.sketch_source.is_some(),
                    // The second edge is named only within one tile.
                    want.snap.crossed_edge.is_some() && tile.is_none(),
                    want.snap.projected_from.is_some(),
                ),
                "query {i} at {base:?}: {got:?} / {want:?}"
            );
        }
    }
}

#[test]
fn edges_that_only_pass_near_do_not_cross() {
    let base = [196.0, 50.0];
    let mut s = crossed_box(base, BOX.h + 0.01, 390.0, None);
    for q in crossing_queries(base) {
        let kind = s.snap(&q).map(|h| h.snap.kind);
        assert_ne!(kind, Some(SnapKind::Intersection));
    }
}

#[test]
fn a_hidden_crossing_is_not_offered() {
    let base = [196.0, 50.0];
    let mut s = crossed_box(base, BOX.h, 390.0, None);
    // A wall between the eye and the crossing.
    let wall = Shape {
        w: 10.0,
        d: 1.0,
        h: 30.0,
    };
    add_box(&mut s, [base[0] + 1.0, base[1] - 10.0], wall);
    let hit = s.snap(&crossing_queries(base)[0]).expect("the wall");
    assert_ne!(hit.snap.kind, SnapKind::Intersection, "{hit:?}");
}

/// Hew crosses the drawing axes with edges; the axes live in a scene of their
/// own here.
#[test]
fn a_drawing_axis_crosses_an_edge() {
    let mut s = Scene::new(Project::new(Some(UTM)).unwrap());
    let base = [27.0, -2.0];
    add_box(&mut s, base, BOX);
    // Where the x axis leaves through the east side.
    let rel = [BOX.w, 2.0, 0.0];
    let hit = s.snap(&look(base, rel));
    check("axis x edge", hit, base, rel, SnapKind::Intersection);
}

/// Found in review: the crossing must be with the axis that was hit, whichever
/// other axis runs through the same point, and with or without a lock.
#[test]
fn the_axis_that_was_hit_is_the_one_crossed() {
    let scene = |a: [f64; 3], b: [f64; 3]| {
        let mut s = Scene::new(Project::new(Some(UTM)).unwrap());
        let p = |v: [f64; 3]| Point3::new(v[0], v[1], v[2]);
        draw(&mut s, None, &[(p(a), p(b))]);
        s
    };
    // A box edge over the x axis; a lock without an anchor is no lock.
    let mut s = scene([31.0, -2.0, 0.0], [31.0, 3.0, 0.0]);
    let free = look([31.0, 0.0], [0.0; 3]);
    let loose = SnapQuery {
        lock: Some(SnapLock::Axis(Axis::X)),
        ..free
    };
    for q in [free, loose] {
        let hit = s.snap(&q).unwrap();
        check(
            "x axis",
            Some(hit),
            [31.0, 0.0],
            [0.0; 3],
            SnapKind::Intersection,
        );
        let along = hit.snap.direction.expect("the axis");
        assert!(along.cross(Vec3::new(1.0, 0.0, 0.0)).length() < 1e-12);
    }
    // Locked to a line beside the x axis: the crossing is projected onto it.
    let mut s = scene([29.0, -2.0, 0.0], [34.0, 3.0, 0.0]);
    let beside = SnapQuery {
        anchor: Some(Point3::new(0.0, 5.0, 0.0)),
        lock: Some(SnapLock::Axis(Axis::X)),
        ..look([31.0, 0.0], [0.0; 3])
    };
    let hit = s.snap(&beside).unwrap();
    assert_eq!(hit.snap.kind, SnapKind::Intersection, "{hit:?}");
    let miss = |p: Point3, x, y| (p - Point3::new(x, y, 0.0)).length();
    assert!(miss(hit.snap.position, 31.0, 5.0) <= TOL, "{hit:?}");
    assert!(miss(hit.snap.projected_from.unwrap(), 31.0, 0.0) <= TOL);
    // The y axis through the anchor.
    let mut s = scene([5.0, 2.0, 0.0], [17.0, 2.0, 0.0]);
    let soft = SnapQuery {
        anchor: Some(Point3::new(10.0, 5.0, 0.0)),
        ..look([10.0, 2.0], [0.0; 3])
    };
    let hit = s.snap(&soft);
    check(
        "soft y axis",
        hit,
        [10.0, 2.0],
        [0.0; 3],
        SnapKind::Intersection,
    );
}
