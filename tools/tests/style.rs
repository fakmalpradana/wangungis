//! Face styles as the scene sees them: what snaps and picks under each policy.

use inference::{ApertureMode, FacePolicy, PickRay, SnapKind, SnapQuery, SnapWeights};
use kernel::{Plane, Point3, Vec3};
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::{Project, TileKey};
use wangungis_tools::Scene;
use wangungis_tools::tool::{Input, Tool};

const OPAQUE: FacePolicy = FacePolicy::Opaque;
const XRAY: FacePolicy = FacePolicy::SeeThrough;
const WIRE: FacePolicy = FacePolicy::Absent;

fn add_box(s: &mut Scene, x: f64, y: f64, w: f64, d: f64, h: f64) -> TileKey {
    let p = |a: f64, b: f64| Point3::new(a, b, 0.0);
    let c = [p(x, y), p(x + w, y), p(x + w, y + d), p(x, y + d)];
    let segs: Vec<_> = (0..4).map(|k| (c[k], c[(k + 1) % 4])).collect();
    let plane = Plane::from_point_normal(Point3::ORIGIN, Vec3::new(0.0, 0.0, 1.0)).unwrap();
    let at = s.draw(None, plane, &segs).unwrap();
    let (key, sk) = (at.tile, at.sketch.unwrap());
    let region = s.project().tiles[&key].extrudable_regions(sk).unwrap()[0];
    s.extrude(key, sk, region, h).unwrap();
    key
}

/// A wall with its near side at `x`, and a low box 10 m behind it.
fn wall_and_box(x: f64) -> Scene {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.0, 9_150_000.0, 0.0],
    };
    let mut s = Scene::new(Project::new(Some(origin)).unwrap());
    add_box(&mut s, x, -10.0, 1.0, 20.0, 10.0);
    add_box(&mut s, x + 10.0, 0.0, 5.0, 4.0, 3.0);
    s
}

fn ray(from: [f64; 3], to: [f64; 3]) -> PickRay {
    let p = |a: [f64; 3]| Point3::new(a[0], a[1], a[2]);
    PickRay {
        origin: p(from),
        direction: p(to) - p(from),
    }
}

/// Towards the corner of the box behind the wall that stands at `x`.
fn hidden_corner(x: f64) -> PickRay {
    ray([x - 90.0, 2.0, 1.5], [x + 10.0, 0.0, 3.0])
}

fn snapped(s: &mut Scene, ray: PickRay) -> Option<(SnapKind, Point3)> {
    s.snap(&SnapQuery {
        ray,
        anchor: None,
        lock: None,
        aperture: 0.002,
        aperture_mode: ApertureMode::Cone,
        constraint_plane: None,
        weights: SnapWeights::default(),
        soft_axis_aperture_scale: None,
        off_plane_points: false,
        see_through_points: false,
    })
    .map(|h| (h.snap.kind, h.snap.position))
}

/// In one cell, across two cells and across two tiles, both on cells indexed
/// before the policy changed and on ones indexed after.
#[test]
fn what_is_behind_a_wall_snaps_only_when_faces_do_not_hide() {
    for x in [20.0, 195.0, 495.0] {
        let corner = Point3::new(x + 10.0, 0.0, 3.0);
        let found = |s: &mut Scene| {
            let (kind, at) = snapped(s, hidden_corner(x)).expect("something is there");
            kind == SnapKind::Endpoint && (at - corner).length() < 1e-6
        };
        let mut s = wall_and_box(x);
        assert!(!found(&mut s), "x {x}");
        for (policy, through) in [(XRAY, true), (WIRE, true), (OPAQUE, false)] {
            s.set_face_policy(policy);
            assert_eq!(found(&mut s), through, "x {x}, {policy:?}, indexed");
            let mut fresh = wall_and_box(x);
            fresh.set_face_policy(policy);
            assert_eq!(found(&mut fresh), through, "x {x}, {policy:?}, new");
        }
    }
}

#[test]
fn x_ray_picks_the_nearest_face_and_wireframe_none() {
    // Down the middle of the wall, clear of every edge, on to the box.
    let through = ray([-70.0, 2.0, 1.5], [30.0, 2.0, 1.5]);
    let mut s = wall_and_box(20.0);
    for policy in [OPAQUE, XRAY, WIRE] {
        s.set_face_policy(policy);
        let face = s.pick_face(&through);
        let kind = snapped(&mut s, through).map(|h| h.0);
        if policy == WIRE {
            assert!(face.is_none());
            assert_ne!(kind, Some(SnapKind::OnFace));
        } else {
            assert!((face.unwrap().depth - 90.0).abs() < 1e-6, "{policy:?}");
            assert_eq!(kind, Some(SnapKind::OnFace), "{policy:?}");
        }
        // The camera still finds the wall.
        let depth = s.surface_depth(&through).expect("the wall");
        assert!((depth - 90.0).abs() < 1e-6, "{policy:?}");
    }
}

#[test]
fn tools_leave_wireframe_faces_alone_and_still_take_edges() {
    let mut s = wall_and_box(20.0);
    s.set_face_policy(WIRE);
    let saved = s.project().save();
    let face = ray([-70.0, 2.0, 1.5], [20.0, 2.0, 1.5]);
    for mut tool in [
        Tool::select(0.002),
        Tool::push_pull(0.002),
        Tool::offset(0.002),
        Tool::paint(0.002),
        Tool::follow_me(0.002),
        Tool::roof(0.002),
        Tool::boolean(0.002),
        Tool::window(0.002),
        Tool::door(0.002),
        Tool::eraser(0.002),
        Tool::move_tool(0.002),
    ] {
        // Some say what they need instead; none may change the model.
        for input in [Input::Hover(face), Input::Click(face), Input::Click(face)] {
            let _ = tool.handle(&mut s, input);
        }
        assert!(tool.picked_nodes().is_none());
        assert!(s.project().save() == saved);
    }
    // The wall's top edge picks the whole solid.
    let mut select = Tool::select(0.002);
    let edge = ray([-70.0, 2.0, 30.0], [20.0, 2.0, 10.0]);
    select.handle(&mut s, Input::Click(edge)).unwrap();
    assert_eq!(select.picked_nodes().map(|p| p.1.len()), Some(1));
}
