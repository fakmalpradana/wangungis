//! The section plane in picking, snapping and selection: nothing on the removed
//! side answers, and turning the cut off gives the old answers back.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use inference::{ApertureMode, ElementRef, PickRay, SnapKind, SnapQuery, SnapWeights};
use kernel::{Point3, Vec3};
use las::point::Format;
use las::{Builder, Color, Point, Writer};
use wangungis_pointcloud::{CloudFile, Progress, View, import_las};
use wangungis_render::Camera;
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::{Project, TileKey};
use wangungis_tools::tool::{Input, Tool};
use wangungis_tools::{Hit, Movable, Prism, Scene, SectionPlane};

/// Writes a LAS holding `points`, and caches it.
fn cached(name: &str, points: &[[f64; 3]]) -> (PathBuf, CloudFile) {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("wangungis-cloud-{name}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut b = Builder::from((1, 2));
    b.point_format = Format::new(2).unwrap();
    for t in [
        &mut b.transforms.x,
        &mut b.transforms.y,
        &mut b.transforms.z,
    ] {
        t.scale = 0.001;
    }
    let source = dir.join("a.las");
    let mut w = Writer::from_path(&source, b.into_header().unwrap()).unwrap();
    for p in points {
        w.write_point(Point {
            x: p[0],
            y: p[1],
            z: p[2],
            color: Some(Color::new(0, 65535, 0)),
            ..Default::default()
        })
        .unwrap();
    }
    w.close().unwrap();
    let cache = dir.join("a.wpc");
    import_las(&source, &cache, None, &Progress::default()).unwrap();
    (source, CloudFile::open(&cache).unwrap())
}

/// Reads everything in, seen from above.
fn settle(s: &mut Scene) {
    let eye = [50.0, 50.0, 400.0];
    let cam = Camera {
        eye,
        target: [50.0, 50.0, 0.0],
        up: [0.0, 0.0, 1.0],
        projection: wangungis_render::Projection::Perspective { fovy: 0.8 },
        aspect: 1.0,
        near: 0.5,
        far: 10_000.0,
    };
    let view = View {
        eye,
        view_proj: cam.view_proj_at_eye(),
        // Dense enough that every point of these small clouds is drawn.
        parallel: false,
        focal_px: 1.0e5,
        scale: 1.0,
    };
    let start = Instant::now();
    loop {
        s.clouds.poll();
        s.clouds.plan(&view);
        s.clouds.take_changed(|_| {});
        if !s.clouds.busy() {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn scene_at_utm() -> Scene {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.0, 9_150_000.0, 0.0],
    };
    Scene::new(Project::new(Some(origin)).unwrap())
}

/// An axis-aligned box on the ground: its low and high corners.
type Block = ([f64; 3], [f64; 3]);

/// Around the border of two tiles, some behind others.
const BLOCKS: [Block; 5] = [
    ([470.0, 0.0, 0.0], [490.0, 10.0, 8.0]),
    ([495.0, 2.0, 0.0], [515.0, 12.0, 5.0]),
    ([520.0, 0.0, 0.0], [530.0, 30.0, 12.0]),
    ([480.0, 20.0, 0.0], [500.0, 30.0, 6.0]),
    ([505.0, 18.0, 0.0], [512.0, 26.0, 9.0]),
];

fn add(s: &mut Scene, blocks: &[Block]) {
    let prisms: Vec<_> = blocks
        .iter()
        .map(|(a, b)| Prism {
            outer: vec![[a[0], a[1]], [b[0], a[1]], [b[0], b[1]], [a[0], b[1]]],
            holes: vec![],
            height: b[2],
            attrs: vec![],
        })
        .collect();
    assert_eq!(s.add_footprints(&prisms).unwrap().added, blocks.len());
}

fn plane(point: [f64; 3], n: [f64; 3]) -> SectionPlane {
    let l = n.iter().map(|v| v * v).sum::<f64>().sqrt();
    SectionPlane {
        point,
        normal: n.map(|v| v / l),
        active: true,
    }
}

fn ray(o: [f64; 3], to: [f64; 3]) -> PickRay {
    PickRay {
        origin: Point3::new(o[0], o[1], o[2]),
        direction: Vec3::new(to[0] - o[0], to[1] - o[1], to[2] - o[2])
            .normalized()
            .unwrap(),
    }
}

fn query(ray: PickRay, mode: ApertureMode) -> SnapQuery {
    SnapQuery {
        ray,
        anchor: None,
        lock: None,
        aperture: match mode {
            ApertureMode::Cone => 0.01,
            ApertureMode::Cylinder => 0.3,
        },
        aperture_mode: mode,
        constraint_plane: None,
        weights: SnapWeights::default(),
        soft_axis_aperture_scale: None,
        off_plane_points: false,
        see_through_points: false,
    }
}

/// How far `p` is into the visible side.
fn depth_in(s: &Scene, p: Point3) -> f64 {
    let (o, n) = s.cut().unwrap();
    (p - o).dot(n)
}

/// The nearest thing seen along the ray, worked out on the boxes: a face, the
/// cut fill, or nothing.
fn oracle(s: &Scene, r: PickRay) -> Option<f64> {
    let (o, n) = s.cut().unwrap();
    let (at, k) = ((r.origin - o).dot(n), r.direction.dot(n));
    let t = -at / k;
    let (from, to) = match (at >= 0.0, k > 0.0) {
        (true, true) => (0.0, f64::INFINITY),
        (true, false) => (0.0, t),
        (false, true) => (t, f64::INFINITY),
        (false, false) => return None,
    };
    let start = [r.origin.x, r.origin.y, r.origin.z];
    let dir = [r.direction.x, r.direction.y, r.direction.z];
    BLOCKS
        .iter()
        .filter_map(|(lo, hi)| {
            let (mut a, mut b) = (f64::NEG_INFINITY, f64::INFINITY);
            for i in 0..3 {
                let (p, q) = ((lo[i] - start[i]) / dir[i], (hi[i] - start[i]) / dir[i]);
                a = a.max(p.min(q));
                b = b.min(p.max(q));
            }
            if a > b || b < from || a > to {
                None
            } else if a >= from {
                Some(a)
            } else if from > 0.0 {
                Some(from)
            } else {
                (b <= to).then_some(b)
            }
        })
        .min_by(f64::total_cmp)
}

#[test]
fn ten_thousand_rays_through_a_tilted_plane() {
    let mut s = scene_at_utm();
    add(&mut s, &BLOCKS);
    assert!(s.project().tiles.len() >= 2);
    s.set_section(Some(plane([500.0, 12.0, 4.0], [0.4, -0.3, 0.8])))
        .unwrap();
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = |lo: f64, hi: f64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        lo + (hi - lo) * (seed % 1_000_000) as f64 / 1e6
    };
    let (mut faces, mut snaps) = (0, 0);
    for i in 0..10_000 {
        let to = [next(465.0, 535.0), next(-3.0, 33.0), next(0.0, 12.0)];
        let mode = if i % 2 == 0 {
            ApertureMode::Cone
        } else {
            ApertureMode::Cylinder
        };
        // Every seventh eye is among the boxes, some inside the removed part.
        let eye = if i % 7 == 0 {
            [next(470.0, 530.0), next(0.0, 30.0), next(0.5, 11.0)]
        } else {
            [next(420.0, 580.0), next(-60.0, 90.0), next(1.0, 80.0)]
        };
        let r = ray(eye, to);
        let got = s.pick_face(&r).map(|f| f.depth);
        let want = oracle(&s, r);
        assert_eq!(got.is_some(), want.is_some(), "ray {i}: {got:?} {want:?}");
        if let (Some(g), Some(w)) = (got, want) {
            assert!((g - w).abs() < 1e-5, "ray {i}: {g} {w}");
            assert!(depth_in(&s, r.origin + r.direction * g) >= -2e-6);
            faces += 1;
        }
        if let Some(hit) = s.snap(&query(r, mode)) {
            // An axis answer may carry no point of the model.
            if hit.snap.kind != SnapKind::OnAxis {
                let d = depth_in(&s, hit.snap.position);
                assert!(d >= -2e-6, "ray {i}: {d} {:?}", hit.snap);
                snaps += 1;
            }
        }
    }
    assert!(faces > 2_000 && snaps > 2_000, "{faces} {snaps}");
}

#[test]
fn a_hidden_corner_does_not_cost_the_visible_one_behind_it() {
    let mut s = scene_at_utm();
    add(
        &mut s,
        &[
            ([0.0, 0.0, 0.0], [10.0, 10.0, 10.0]),
            ([20.0, 0.0, 0.0], [30.0, 10.0, 5.0]),
        ],
    );
    // Takes the first box above z = 5 away, its top corners with it.
    s.set_section(Some(plane([0.0, 0.0, 5.0], [0.0, 0.0, 1.0])))
        .unwrap();
    // Along a line through the removed corner (10, 0, 10) to the corner (20, 0, 5).
    let r = ray([0.0, 0.0, 15.0], [20.0, 0.0, 5.0]);
    let hit = s.snap(&query(r, ApertureMode::Cone)).unwrap();
    assert_eq!(hit.snap.kind, SnapKind::Endpoint);
    assert!((hit.snap.position - Point3::new(20.0, 0.0, 5.0)).length() < 1e-9);
}

#[test]
fn the_cut_outline_snaps_exactly_and_names_its_solid() {
    let mut s = scene_at_utm();
    add(&mut s, &[([10.0, 10.0, 0.0], [20.0, 16.0, 3.0])]);
    s.set_section(Some(plane([0.0, 0.0, 1.5], [0.0, 0.0, 1.0])))
        .unwrap();
    let hit = s
        .snap(&query(
            ray([0.0, 0.0, 30.0], [10.0, 10.0, 1.5]),
            ApertureMode::Cone,
        ))
        .unwrap();
    assert_eq!(hit.snap.kind, SnapKind::Endpoint);
    assert!((hit.snap.position - Point3::new(10.0, 10.0, 1.5)).length() < 1e-9);
    assert!(s.movable_at(&hit).is_some());
    assert_eq!(s.cut_outline().len(), 4);

    // The fill: the solid, but no face of it.
    let down = ray([15.0, 13.0, 40.0], [15.0, 13.0, 0.0]);
    let cap = s.pick_face(&down).unwrap();
    assert!((cap.depth - 38.5).abs() < 1e-5);
    assert!(matches!(cap.source.element, ElementRef::Vertex(_)));
    assert!(s.face_shape(cap.tile, cap.source).is_none());
    // Face tools do nothing on it; Select takes the solid.
    let mut push = Tool::push_pull(0.01);
    push.handle(&mut s, Input::Click(down)).unwrap();
    push.handle(&mut s, Input::Typed("2".into())).unwrap_err();
    let mut select = Tool::select(0.01);
    select.handle(&mut s, Input::Click(down)).unwrap();
    assert!(select.picked_nodes().is_some());
}

#[test]
fn a_solid_that_only_rests_on_the_plane_is_not_cut() {
    let mut s = scene_at_utm();
    add(&mut s, &[([10.0, 10.0, 0.0], [20.0, 16.0, 3.0])]);
    s.set_section(Some(plane([0.0, 0.0, 0.0], [0.0, 0.0, 1.0])))
        .unwrap();
    assert!(s.cut_outline().is_empty());
}

#[test]
fn a_face_in_the_plane_is_itself_from_any_angle() {
    let mut s = scene_at_utm();
    // The taller box is cut inside the lower one's roof.
    add(
        &mut s,
        &[
            ([0.0, 0.0, 0.0], [10.0, 10.0, 5.0]),
            ([2.0, 2.0, 0.0], [8.0, 8.0, 8.0]),
        ],
    );
    s.set_section(Some(plane([0.0, 0.0, 5.0], [0.0, 0.0, 1.0])))
        .unwrap();
    for eye in [
        [5.0, 5.0, 40.0],
        [-15.0, 5.0, 12.0],
        [-95.0, 5.0, 10.0],
        [-395.0, 5.0, 9.0],
    ] {
        let f = s.pick_face(&ray(eye, [5.0, 5.0, 5.0])).unwrap();
        assert!(
            matches!(f.source.element, ElementRef::Face(_)),
            "{eye:?}: {f:?}"
        );
    }
}

#[test]
fn a_locked_axis_takes_its_length_from_a_cut_wall() {
    let mut s = scene_at_utm();
    add(&mut s, &[([10.0, 10.0, 0.0], [20.0, 16.0, 6.0])]);
    let q = SnapQuery {
        anchor: Some(Point3::new(0.0, 0.0, 0.0)),
        lock: Some(inference::SnapLock::Axis(inference::Axis::X)),
        ..query(
            ray([15.0, -20.0, 12.0], [14.0, 10.0, 2.0]),
            ApertureMode::Cone,
        )
    };
    let whole = s.snap(&q).unwrap().snap;
    assert_eq!(whole.kind, SnapKind::OnFace);
    s.set_section(Some(plane([0.0, 0.0, 4.0], [0.0, 0.0, 1.0])))
        .unwrap();
    let cut = s.snap(&q).unwrap().snap;
    assert_eq!(cut.kind, SnapKind::OnFace);
    assert!((cut.position - whole.position).length() < 1e-9);
    assert!((cut.position - Point3::new(14.0, 0.0, 0.0)).length() < 1e-9);
}

#[test]
fn a_box_takes_what_shows_of_an_object() {
    let mut s = scene_at_utm();
    add(
        &mut s,
        &[
            ([0.0, 0.0, 0.0], [10.0, 10.0, 10.0]),
            ([20.0, 0.0, 0.0], [30.0, 10.0, 2.0]),
        ],
    );
    let box_to = |x: f64, z: f64| {
        let o = Point3::new(-1.0, -1.0, -1.0);
        let far = Point3::new(x, 11.0, z);
        vec![
            (o, Vec3::new(1.0, 0.0, 0.0)),
            (o, Vec3::new(0.0, 1.0, 0.0)),
            (o, Vec3::new(0.0, 0.0, 1.0)),
            (far, Vec3::new(-1.0, 0.0, 0.0)),
            (far, Vec3::new(0.0, -1.0, 0.0)),
            (far, Vec3::new(0.0, 0.0, -1.0)),
        ]
    };
    let count = |s: &Scene, v: &[_], crossing| {
        s.nodes_in(v, crossing)
            .values()
            .map(Vec::len)
            .sum::<usize>()
    };
    let low = box_to(11.0, 6.0);
    assert_eq!(count(&s, &low, false), 0, "the whole box is taller");
    s.set_section(Some(plane([0.0, 0.0, 5.0], [0.0, 0.0, 1.0])))
        .unwrap();
    assert_eq!(count(&s, &low, false), 1, "what shows of it fits");
    // Removes everything above the ground of the first box: x < 15.
    s.set_section(Some(plane([15.0, 0.0, 0.0], [-1.0, 0.0, 0.0])))
        .unwrap();
    let all = box_to(40.0, 40.0);
    assert_eq!(count(&s, &all, false), 1);
    assert_eq!(count(&s, &all, true), 1);
}

#[test]
fn flip_off_and_delete() {
    let mut s = scene_at_utm();
    add(&mut s, &BLOCKS);
    let rays: Vec<_> = (0..200)
        .map(|i| {
            let x = 470.0 + f64::from(i % 20) * 3.0;
            ray([x, -40.0, 30.0], [x, f64::from(i / 20) * 3.0, 3.0])
        })
        .collect();
    let answers = |s: &mut Scene| -> Vec<(Option<Hit>, Option<f64>)> {
        rays.iter()
            .map(|r| {
                (
                    s.snap(&query(*r, ApertureMode::Cone)),
                    s.pick_face(r).map(|f| f.depth),
                )
            })
            .collect()
    };
    let before = answers(&mut s);
    let undo = s.can_undo();
    let cut = plane([500.0, 12.0, 4.0], [0.0, 0.0, 1.0]);
    s.set_section(Some(cut)).unwrap();
    assert_ne!(answers(&mut s), before);
    let flipped = SectionPlane {
        normal: [0.0, 0.0, -1.0],
        ..cut
    };
    s.set_section(Some(flipped)).unwrap();
    assert!(
        answers(&mut s)
            .iter()
            .filter_map(|a| a.0)
            .filter(|h| h.snap.kind != SnapKind::OnAxis)
            .all(|h| h.snap.position.z >= 4.0 - 2e-6)
    );
    s.set_section(Some(SectionPlane {
        active: false,
        ..cut
    }))
    .unwrap();
    assert_eq!(answers(&mut s), before);
    s.set_section(None).unwrap();
    assert_eq!(answers(&mut s), before);
    assert_eq!(s.can_undo(), undo, "the plane is no undo step");
}

#[test]
fn a_saved_plane_still_cuts_and_the_model_is_whole() {
    let mut s = scene_at_utm();
    add(&mut s, &BLOCKS[..1]);
    let (tile, node) = (
        TileKey::ORIGIN,
        s.project().tiles[&TileKey::ORIGIN].top_level_nodes()[0],
    );
    let lines = s.movable_lines(&Movable::Node { tile, node });
    s.set_section(Some(plane([0.0, 0.0, 4.0], [0.0, 0.0, 1.0])))
        .unwrap();
    // What exports and checks read is the model, not the view of it.
    assert_eq!(s.movable_lines(&Movable::Node { tile, node }), lines);
    let mut s = Scene::new(Project::open(&s.project().save()).unwrap());
    let f = s
        .pick_face(&ray([480.0, 5.0, 40.0], [480.0, 5.0, 0.0]))
        .unwrap();
    assert!((f.depth - 36.0).abs() < 1e-5);
}

#[test]
fn a_placed_plane_slides_by_its_handle_and_by_typing() {
    let mut s = scene_at_utm();
    add(&mut s, &[([0.0, 0.0, 0.0], [10.0, 10.0, 8.0])]);
    let z = |s: &Scene| s.project().section().unwrap().point[2];
    let mut tool = Tool::section(0.01);
    // On the roof: level, removing the side towards the eye.
    let roof = ray([5.0, -20.0, 30.0], [5.0, 5.0, 8.0]);
    tool.handle(&mut s, Input::Hover(roof)).unwrap();
    assert!(!tool.preview().lines.is_empty() && s.project().section().is_none());
    tool.handle(&mut s, Input::Click(roof)).unwrap();
    assert_eq!(s.project().section().unwrap().normal, [0.0, 0.0, 1.0]);
    assert!((z(&s) - 8.0).abs() < 1e-5);
    // Moving about does nothing.
    tool.handle(
        &mut s,
        Input::Hover(ray([50.0, -20.0, 30.0], [2.0, 2.0, 0.0])),
    )
    .unwrap();
    assert!((z(&s) - 8.0).abs() < 1e-5);
    tool.handle(&mut s, Input::Typed("-3".into())).unwrap();
    assert!((z(&s) - 5.0).abs() < 1e-5);
    // Grab the handle, pull down, and put it back with Esc.
    let [x, y, h] = s.project().section().unwrap().point;
    let eye = [x, y - 40.0, h];
    // It is drawn as large as what a click takes: here 40 m away, twice 0.01 rad.
    tool.handle(&mut s, Input::Hover(ray(eye, [x, y, h])))
        .unwrap();
    let at = Point3::new(x, y, h);
    let arms = tool.preview().lines.iter().filter(|(a, b)| {
        ((*a - at).length() - 0.8).abs() < 1e-6 && ((*b - at).length() - 0.8).abs() < 1e-6
    });
    assert_eq!(arms.count(), 7, "three arms and the four sides around them");
    let edge = ray(eye, [x + 0.75, y, h]);
    tool.handle(&mut s, Input::Click(edge)).unwrap();
    tool.handle(&mut s, Input::Hover(ray(eye, [x, y, 2.5])))
        .unwrap();
    assert!((z(&s) - 2.5).abs() < 0.2, "{}", z(&s));
    tool.handle(&mut s, Input::Cancel).unwrap();
    assert!(!tool.preview().lines.is_empty(), "the plane still shows");
    assert!((z(&s) - 5.0).abs() < 1e-5);
    // Onto a point: the top corner, typed from there, then a second plane.
    tool.handle(&mut s, Input::Click(ray(eye, [x, y, h])))
        .unwrap();
    tool.handle(
        &mut s,
        Input::Hover(ray([0.0, -30.0, 20.0], [0.0, 0.0, 8.0])),
    )
    .unwrap();
    assert!((z(&s) - 8.0).abs() < 1e-5);
    tool.handle(&mut s, Input::Cancel).unwrap();
    assert!(tool.busy());
    // Picked up again, it shows the plane at once.
    let mut again = Tool::section(0.01);
    again.show_section(&mut s, None);
    assert!(again.busy() && !again.preview().lines.is_empty());
    tool.handle(&mut s, Input::Cancel).unwrap();
    assert!(!tool.busy());
    let wall = ray([-30.0, 5.0, 3.0], [0.0, 5.0, 3.0]);
    tool.handle(&mut s, Input::Click(wall)).unwrap();
    assert_eq!(s.project().section().unwrap().normal, [-1.0, 0.0, 0.0]);
}

#[test]
fn cloud_points_on_the_removed_side_are_not_there() {
    let mut s = Scene::new(Project::new(None).unwrap());
    // One point in front of the other, as the eye sees them.
    let (source, file) = cached("section", &[[10.0, 10.0, 8.0], [10.0, 10.0, 2.0]]);
    s.clouds.add(file, source);
    settle(&mut s);
    let down = ray([10.0, 10.0, 40.0], [10.0, 10.0, 0.0]);
    let at = |s: &Scene| s.cloud_under(down, 0.01).unwrap().snap.position.z;
    assert!((at(&s) - 8.0).abs() < 1e-3);
    s.set_section(Some(plane([0.0, 0.0, 5.0], [0.0, 0.0, 1.0])))
        .unwrap();
    assert!((at(&s) - 2.0).abs() < 1e-3);
}
