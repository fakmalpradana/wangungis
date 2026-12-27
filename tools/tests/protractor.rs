//! The Protractor tool (spec v0.5, editing, section 2).

use inference::{Axis, PickRay};
use kernel::{Guide, NodeId, Point3, Transform, Vec3};
use proptest::prelude::*;
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::Project;
use wangungis_tools::tool::{Input, Tool};
use wangungis_tools::vcb::{self, Vcb};
use wangungis_tools::{EditError, Movable, Prism, Scene};

const APERTURE: f64 = 0.01;
/// The spec's bound on the angle between what was typed and the guide, rad.
const ANGLE_TOL: f64 = 1e-9;

fn scene() -> Scene {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.123, 9_150_000.456, 12.5],
    };
    Scene::new(Project::new(Some(origin)).unwrap())
}

fn v(a: [f64; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

fn p(a: [f64; 3]) -> Point3 {
    Point3::new(a[0], a[1], a[2])
}

/// A ray from a drone-height camera through `at`.
fn ray(at: [f64; 3]) -> PickRay {
    let origin = Point3::new(at[0] - 15.0, at[1] - 25.0, at[2] + 40.0);
    PickRay {
        origin,
        direction: p(at) - origin,
    }
}

fn click(t: &mut Tool, s: &mut Scene, at: [f64; 3]) {
    t.handle(s, Input::Click(ray(at))).unwrap();
}

fn hover(t: &mut Tool, s: &mut Scene, at: [f64; 3]) {
    t.handle(s, Input::Hover(ray(at))).unwrap();
}

fn typed(t: &mut Tool, s: &mut Scene, text: &str) -> Result<(), EditError> {
    t.handle(s, Input::Typed(text.into()))
}

/// Every guide line as (a point on it, its direction), project-local.
fn guides(s: &Scene) -> Vec<(Point3, Vec3)> {
    let mut out = Vec::new();
    for (key, doc) in &s.project().tiles {
        let [x, y, z] = key.center();
        for id in doc.guide_ids() {
            if let Some(Guide::Line {
                origin, direction, ..
            }) = doc.guide(id)
            {
                out.push((*origin + Vec3::new(x, y, z), *direction));
            }
        }
    }
    out
}

/// The angle (rad) between two directions, their sense counted.
fn between(a: Vec3, b: Vec3) -> f64 {
    a.cross(b).length().atan2(a.dot(b))
}

fn turned(deg: f64) -> Vec3 {
    let a = deg.to_radians();
    v([a.cos(), a.sin(), 0.0])
}

const C: [f64; 3] = [10.0, 10.0, 0.0];

fn around(deg: f64) -> [f64; 3] {
    let d = turned(deg) * 5.0;
    [C[0] + d.x, C[1] + d.y, 0.0]
}

/// A tool with its center at [`C`] and its start along +X, on the ground.
fn started(s: &mut Scene) -> Tool {
    let mut t = Tool::protractor(APERTURE);
    click(&mut t, s, C);
    click(&mut t, s, around(0.0));
    t
}

/// The one guide leaves [`C`] along `dir`.
fn assert_guide(s: &Scene, dir: Vec3) {
    let g = guides(s);
    assert_eq!(g.len(), 1, "{g:?}");
    let (at, d) = g[0];
    assert!((at - p(C)).length() < 1e-9, "{at:?}");
    assert!(between(d, dir) < ANGLE_TOL, "{d:?} for {dir:?}");
}

#[test]
fn typed_angles_and_slopes_turn_to_the_side_of_the_cursor() {
    let slope = (1.0f64 / 12.0).atan().to_degrees();
    for (side, text, expected) in [
        (None, "30", 30.0),
        (Some(0.0), "30", 30.0),
        (Some(180.0), "30", 30.0),
        // Within reach of a step, the side is still the cursor's own.
        (Some(-1.0), "30", -30.0),
        (Some(-179.0), "30", -30.0),
        (Some(90.0), "30d", 30.0),
        (Some(-90.0), "30", -30.0),
        (Some(90.0), "120", 120.0),
        (Some(-90.0), "120°", -120.0),
        (Some(90.0), "-30", -30.0),
        (Some(-90.0), "-30", 30.0),
        (Some(90.0), "1:12", slope),
        (Some(-90.0), "1:12", -slope),
        (Some(90.0), "-1:12", -slope),
        (Some(90.0), "0,5:6", slope),
        (Some(90.0), "0", 0.0),
        (Some(90.0), "390", 30.0),
    ] {
        let mut s = scene();
        let mut t = started(&mut s);
        if let Some(at) = side {
            hover(&mut t, &mut s, around(at));
        }
        typed(&mut t, &mut s, text).unwrap();
        assert!(!t.busy(), "{text}: back to the first step");
        assert_guide(&s, turned(expected));
    }
}

#[test]
fn clicked_angles_keep_their_sense_and_read_within_half_a_turn() {
    // (cursor, the angle of the guide): every 15 degrees pulls a free cursor.
    for (at, expected) in [
        (127.0, 127.0),
        (-127.0, -127.0),
        (29.5, 30.0),
        (179.0, 180.0),
    ] {
        let mut s = scene();
        let mut t = started(&mut s);
        assert_eq!(t.angle(), None, "no cursor yet");
        hover(&mut t, &mut s, around(at));
        let shown = t.angle().unwrap();
        assert!((shown - f64::abs(expected)).abs() < 1e-7, "{shown}");
        assert_eq!(t.preview().lines.len(), 3, "two arms and the guide");
        click(&mut t, &mut s, around(at));
        assert!(!t.busy());
        assert_guide(&s, turned(expected));
    }
}

#[test]
fn values_and_points_that_mean_nothing_are_refused() {
    let mut s = scene();
    let mut t = Tool::protractor(APERTURE);
    let no_start = Err(EditError::Unsupported("error.protractor_click_start"));
    assert_eq!(typed(&mut t, &mut s, "30"), no_start);
    click(&mut t, &mut s, C);
    assert_eq!(typed(&mut t, &mut s, "30"), no_start);
    let at_center = Err(EditError::Unsupported("error.protractor_at_center"));
    assert_eq!(t.handle(&mut s, Input::Click(ray(C))), at_center);
    click(&mut t, &mut s, around(0.0));
    assert_eq!(t.handle(&mut s, Input::Click(ray(C))), at_center);
    hover(&mut t, &mut s, C);
    assert_eq!(t.angle(), None);
    for text in ["1:0", "1:-12", "1:", ":12", "1:2:3", "5;4", "x5", "inf", ""] {
        assert_eq!(
            typed(&mut t, &mut s, text),
            Err(EditError::Unsupported("error.protractor_needs_angle")),
            "{text}"
        );
    }
    assert!(t.busy());
    assert!(guides(&s).is_empty());
}

#[test]
fn a_point_above_the_center_projects_onto_it() {
    let mut s = scene();
    let mut t = Tool::protractor(APERTURE);
    click(&mut t, &mut s, C);
    // Straight down onto the ground through the center.
    let down = PickRay {
        origin: p([C[0], C[1], 30.0]),
        direction: v([0.0, 0.0, -1.0]),
    };
    assert_eq!(
        t.handle(&mut s, Input::Click(down)),
        Err(EditError::Unsupported("error.protractor_at_center"))
    );
}

#[test]
fn arrows_lock_the_plane_and_ask_for_the_start_again() {
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        let mut s = scene();
        let mut t = started(&mut s);
        t.handle(&mut s, Input::LockAxis(axis)).unwrap();
        assert_eq!(t.hint(), wangungis_i18n::t("tool.hint.protractor_start"));
        let n = axis.unit();
        let (u, w) = match axis {
            Axis::X => (v([0.0, 1.0, 0.0]), v([0.0, 0.0, 1.0])),
            Axis::Y => (v([0.0, 0.0, 1.0]), v([1.0, 0.0, 0.0])),
            Axis::Z => (v([1.0, 0.0, 0.0]), v([0.0, 1.0, 0.0])),
        };
        // From the side of the plane's normal, a little off it.
        let toward = |q: Point3| PickRay {
            origin: q + n * 20.0,
            direction: n * -1.0,
        };
        let start = p(C) + u * 3.0;
        t.handle(&mut s, Input::Click(toward(start))).unwrap();
        t.handle(&mut s, Input::Hover(toward(p(C) + w * 3.0)))
            .unwrap();
        typed(&mut t, &mut s, "60").unwrap();
        let a = 60f64.to_radians();
        assert_guide(&s, u * a.cos() + w * a.sin());
        assert!(guides(&s)[0].1.dot(n).abs() < ANGLE_TOL);
    }
}

fn slab(s: &mut Scene, at: [f64; 2]) -> Movable {
    let [x, y] = at;
    s.add_footprints(&[Prism {
        outer: vec![
            [x - 10.0, y - 10.0],
            [x + 10.0, y - 10.0],
            [x + 10.0, y + 10.0],
            [x - 10.0, y + 10.0],
        ],
        holes: vec![],
        height: 2.0,
        attrs: Vec::new(),
    }])
    .unwrap();
    let (tile, node): (_, NodeId) = s
        .project()
        .tiles
        .iter()
        .find_map(|(key, doc)| Some((*key, *doc.top_level_nodes().first()?)))
        .unwrap();
    Movable::Node { tile, node }
}

#[test]
fn a_face_under_the_first_click_is_the_measuring_plane() {
    let mut s = scene();
    slab(&mut s, [50.0, 50.0]);
    let mut t = Tool::protractor(APERTURE);
    // The south wall, seen from the south: red to the right, blue up.
    let at = |x: f64, z: f64| PickRay {
        origin: p([x, 0.0, z]),
        direction: v([0.0, 1.0, 0.0]),
    };
    t.handle(&mut s, Input::Click(at(48.0, 0.7))).unwrap();
    t.handle(&mut s, Input::Click(at(52.0, 0.7))).unwrap();
    t.handle(&mut s, Input::Hover(at(50.0, 1.7))).unwrap();
    typed(&mut t, &mut s, "1:1").unwrap();
    let (c, d) = guides(&s)[0];
    assert!((c - p([48.0, 40.0, 0.7])).length() < 1e-9, "{c:?}");
    assert!(between(d, v([1.0, 0.0, 1.0])) < ANGLE_TOL, "{d:?}");
}

#[test]
fn one_guide_is_one_undo_step_that_snaps_and_saves() {
    let mut s = scene();
    let mut t = started(&mut s);
    typed(&mut t, &mut s, "90").unwrap();
    assert_guide(&s, turned(90.0));
    s.undo().unwrap();
    assert!(guides(&s).is_empty());
    assert!(!s.can_undo(), "one step");
    s.redo().unwrap();
    assert_guide(&s, turned(90.0));

    let back = Scene::new(Project::open(&s.project().save()).unwrap());
    assert_guide(&back, turned(90.0));

    // A click near the new guide lands on it.
    let mut next = Tool::protractor(APERTURE);
    click(&mut next, &mut s, [10.02, 17.0, 0.0]);
    click(&mut next, &mut s, [14.0, 17.0, 0.0]);
    typed(&mut next, &mut s, "0").unwrap();
    assert!(
        guides(&s).iter().any(|(at, _)| (at.x - 10.0).abs() < 1e-6),
        "{:?}",
        guides(&s)
    );
    assert_eq!(guides(&s).len(), 2);
    s.delete_guides().unwrap();
    assert!(guides(&s).is_empty());
}

#[test]
fn esc_at_each_step_leaves_nothing() {
    for steps in 0..3 {
        let mut s = scene();
        let mut t = Tool::protractor(APERTURE);
        if steps > 0 {
            click(&mut t, &mut s, C);
        }
        if steps > 1 {
            click(&mut t, &mut s, around(0.0));
            hover(&mut t, &mut s, around(40.0));
        }
        assert_eq!(t.busy(), steps > 0);
        t.handle(&mut s, Input::Cancel).unwrap();
        assert!(!t.busy());
        assert!(t.preview().lines.is_empty());
        assert_eq!(t.hint(), wangungis_i18n::t("tool.hint.protractor_center"));
        assert!(guides(&s).is_empty());
    }
}

#[test]
fn only_slopes_are_new_in_the_value_box() {
    assert_eq!(vcb::parse("1:1"), Some(Vcb::Slope(45.0)));
    assert_eq!(vcb::parse(" -1 : 1 "), Some(Vcb::Slope(-45.0)));
    assert_eq!(vcb::parse("0:12"), Some(Vcb::Slope(0.0)));
    for bad in ["1:0", "1:-0", "1:-1", "1m:12m", "1:", ":1"] {
        assert_eq!(vcb::parse(bad), None, "{bad}");
    }
    assert_eq!(vcb::parse("30d"), Some(Vcb::Angle(30.0)));
    assert_eq!(vcb::parse("5;4"), Some(Vcb::Two(5.0, 4.0)));

    // A length is no angle.
    for text in ["45cm", "10ft", "45m", "450mm"] {
        let mut s = scene();
        let mut t = started(&mut s);
        assert_eq!(
            typed(&mut t, &mut s, text),
            Err(EditError::Unsupported("error.protractor_needs_angle")),
            "{text}"
        );
    }

    // Rotate takes no slope.
    let mut s = scene();
    slab(&mut s, [50.0, 50.0]);
    let mut r = Tool::rotate(APERTURE);
    click(&mut r, &mut s, [50.0, 50.0, 2.0]);
    assert_eq!(
        typed(&mut r, &mut s, "1:12"),
        Err(EditError::Unsupported("error.rotate_needs_angle"))
    );
}

proptest! {
    // 10,000 random planes and angles in release, the spec's exit check.
    #![proptest_config(ProptestConfig::with_cases(
        if cfg!(debug_assertions) { 48 } else { 10_000 }
    ))]

    #[test]
    fn the_guide_is_off_the_start_by_what_was_typed_or_clicked(
        (cx, cy) in (-20_000.0..20_000.0f64, -20_000.0..20_000.0f64),
        (ax, ay, az) in (-1.0..1.0f64, -1.0..1.0f64, 0.1..1.0f64),
        tilt in -3.0..3.0f64,
        theta in 0.0..std::f64::consts::TAU,
        arm in 1.0..6.0f64,
        degrees in -359.0..359.0f64,
        side in prop::sample::select(vec![-1.0, 1.0]),
        beside in 1.0..179.0f64,
        by_click in any::<bool>(),
    ) {
        // A slab turned at random about its middle: its top is the plane.
        let mut s = scene();
        let what = slab(&mut s, [cx, cy]);
        let middle = v([cx, cy, 1.0]);
        let spin = Transform::rotation(v([ax, ay, az]), tilt).unwrap();
        let about = Transform::translation(middle * -1.0)
            .then(&spin)
            .then(&Transform::translation(middle));
        s.transform(&what, &about).unwrap();
        let point = |x: f64, y: f64| about.apply_point(p([cx + x, cy + y, 2.0]));
        let c = point(0.0, 0.0);
        let n = (point(0.0, 0.0) - about.apply_point(p([cx, cy, 1.0]))).normalized().unwrap();
        let u = (point(1.0, 0.0) - c).normalized().unwrap();
        let w = n.cross(u);
        let at = |a: f64| c + (u * a.cos() + w * a.sin()) * arm;
        let down = |q: Point3| PickRay { origin: q + n * 5.0, direction: n * -1.0 };

        // Too narrow to catch anything but what the ray goes through.
        let mut t = Tool::protractor(1e-7);
        t.handle(&mut s, Input::Click(down(c))).unwrap();
        t.handle(&mut s, Input::Click(down(at(theta)))).unwrap();
        let start = u * theta.cos() + w * theta.sin();
        let turn = side * beside.to_radians();
        t.handle(&mut s, Input::Hover(down(at(theta + turn)))).unwrap();
        let expected = if by_click {
            t.handle(&mut s, Input::Click(down(at(theta + turn)))).unwrap();
            // The face under the cursor is no snap, so it sticks to the steps.
            let step = (beside / 15.0).round() * 15.0;
            if (beside - step).abs() <= 1.5 { side * step.to_radians() } else { turn }
        } else {
            typed(&mut t, &mut s, &format!("{degrees:.6}")).unwrap();
            side * format!("{degrees:.6}").parse::<f64>().unwrap().to_radians()
        };
        let want = start * expected.cos() + n.cross(start) * expected.sin();
        let g = guides(&s);
        prop_assert_eq!(g.len(), 1);
        prop_assert!(between(g[0].1, want) < ANGLE_TOL, "{:e}", between(g[0].1, want));
        prop_assert!((g[0].0 - c).length() < 1e-6);
    }
}

/// A face the cursor happens to be over gives no direction: the ray does, where
/// it meets the measuring plane.
#[test]
fn a_face_behind_the_plane_does_not_bend_the_angle() {
    let mut s = scene();
    let blocks = [
        ([40.0, 40.0], [60.0, 40.2], 2.0),
        ([40.0, 41.0], [60.0, 100.0], 0.5),
    ];
    let prisms = blocks.map(|([x0, y0], [x1, y1], height)| Prism {
        outer: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
        holes: vec![],
        height,
        attrs: vec![],
    });
    s.add_footprints(&prisms).unwrap();
    let eye = p([48.0, 0.0, 10.0]);
    let from = |at: [f64; 3]| PickRay {
        origin: eye,
        direction: p(at) - eye,
    };
    let mut t = Tool::protractor(1e-6);
    for at in [[48.0, 40.0, 1.0], [52.0, 40.0, 1.0]] {
        t.handle(&mut s, Input::Click(from(at))).unwrap();
    }
    // Over the wall's top edge, onto the block behind it.
    t.handle(&mut s, Input::Click(from([50.0, 40.0, 2.5])))
        .unwrap();
    let g = guides(&s);
    assert_eq!(g.len(), 1);
    let want = v([2.0, 0.0, 1.5]);
    assert!(between(g[0].1, want) < ANGLE_TOL, "{:?}", g[0].1);
}
