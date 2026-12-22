//! Box selection, Shift + click across tiles, and what group and make_component
//! hand back.

use inference::PickRay;
use kernel::{NodeId, Point3, Transform, Vec3};
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::{Project, TileKey};
use wangungis_tools::tool::{Input, Target, Tool};
use wangungis_tools::{EditError, HalfSpace, Movable, Prism, Scene};

const APERTURE: f64 = 0.01;
const H: f64 = 3.0;

fn scene() -> Scene {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.123, 9_150_000.456, 12.5],
    };
    Scene::new(Project::new(Some(origin)).unwrap())
}

/// Adds an `l` x `w` x [`H`] box with its low corner at `(x, y)`.
fn add_box(s: &mut Scene, x: f64, y: f64, l: f64, w: f64) -> (TileKey, NodeId) {
    let before = all(s);
    let outer = vec![[x, y], [x + l, y], [x + l, y + w], [x, y + w]];
    s.add_footprints(&[Prism {
        outer,
        holes: vec![],
        height: H,
        attrs: vec![],
    }])
    .unwrap();
    *all(s).iter().find(|n| !before.contains(n)).unwrap()
}

fn all(s: &Scene) -> Vec<(TileKey, NodeId)> {
    s.project()
        .tiles
        .iter()
        .flat_map(|(k, d)| d.top_level_nodes().into_iter().map(move |n| (*k, n)))
        .collect()
}

/// The upright box `lo..hi` in plan, from below the ground to above the roofs.
fn volume(lo: [f64; 2], hi: [f64; 2]) -> Vec<HalfSpace> {
    let at = |x, y, z| Point3::new(x, y, z);
    vec![
        (at(lo[0], 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0)),
        (at(hi[0], 0.0, 0.0), Vec3::new(-1.0, 0.0, 0.0)),
        (at(0.0, lo[1], 0.0), Vec3::new(0.0, 1.0, 0.0)),
        (at(0.0, hi[1], 0.0), Vec3::new(0.0, -1.0, 0.0)),
        (at(0.0, 0.0, -10.0), Vec3::new(0.0, 0.0, 1.0)),
        (at(0.0, 0.0, 100.0), Vec3::new(0.0, 0.0, -1.0)),
    ]
}

fn found(s: &Scene, v: &[HalfSpace], crossing: bool) -> Vec<NodeId> {
    s.nodes_in(v, crossing).into_values().flatten().collect()
}

fn ray(at: [f64; 3]) -> PickRay {
    let origin = Point3::new(at[0] - 15.0, at[1] - 25.0, at[2] + 40.0);
    PickRay {
        origin,
        direction: Point3::new(at[0], at[1], at[2]) - origin,
    }
}

fn picked(t: &Tool) -> Vec<NodeId> {
    t.picked_nodes().map_or_else(Vec::new, |p| p.1)
}

#[test]
fn window_takes_only_what_is_inside() {
    let mut s = scene();
    let (_, a) = add_box(&mut s, 10.0, 10.0, 5.0, 4.0);
    let (_, b) = add_box(&mut s, 20.0, 10.0, 5.0, 4.0);
    let v = volume([5.0, 5.0], [22.0, 20.0]);
    assert_eq!(found(&s, &v, false), [a]);
    let both = found(&s, &v, true);
    assert!(both.len() == 2 && both.contains(&a) && both.contains(&b));
    // On the boundary counts as inside.
    assert_eq!(found(&s, &volume([10.0, 10.0], [15.0, 14.0]), false), [a]);
    assert!(found(&s, &volume([30.0, 5.0], [40.0, 20.0]), true).is_empty());
    // Inverted: nothing is inside.
    assert!(found(&s, &volume([22.0, 20.0], [5.0, 5.0]), true).is_empty());
}

#[test]
fn a_long_edge_through_the_box_counts_as_crossing() {
    let mut s = scene();
    let (_, a) = add_box(&mut s, 10.0, 10.0, 100.0, 10.0);
    let v = volume([40.0, 5.0], [60.0, 12.0]);
    assert!(found(&s, &v, false).is_empty());
    assert_eq!(found(&s, &v, true), [a]);
}

#[test]
fn hidden_and_out_of_scope_nodes_are_left_out() {
    let mut s = scene();
    let (tile, a) = add_box(&mut s, 10.0, 10.0, 5.0, 4.0);
    let (_, b) = add_box(&mut s, 20.0, 10.0, 5.0, 4.0);
    let (_, c) = add_box(&mut s, 30.0, 10.0, 5.0, 4.0);
    let (_, far) = add_box(&mut s, 1500.0, 10.0, 5.0, 4.0);
    let v = volume([0.0, 0.0], [2000.0, 100.0]);
    assert_eq!(found(&s, &v, false).len(), 4);

    s.tag_nodes(tile, &[a], "x").unwrap();
    s.set_tag_hidden("x", true).unwrap();
    s.set_node_hidden(tile, b, true);
    assert_eq!(found(&s, &v, false), [c, far]);
    s.set_tag_hidden("x", false).unwrap();
    s.set_node_hidden(tile, b, false);

    let group = s.group(tile, &[a, b]).unwrap();
    // A group is one node, taken whole or not at all by a window.
    let half = volume([0.0, 0.0], [17.0, 100.0]);
    assert!(found(&s, &half, false).is_empty());
    assert_eq!(found(&s, &half, true), [group]);
    s.enter(tile, group).unwrap();
    let inside = found(&s, &v, false);
    assert_eq!(inside.len(), 2);
    assert!(inside.contains(&a) && inside.contains(&b));
}

#[test]
fn a_box_over_two_tiles_takes_the_fuller_one() {
    let mut s = scene();
    let (near, a) = add_box(&mut s, 10.0, 10.0, 5.0, 4.0);
    let (far, c) = add_box(&mut s, 1500.0, 10.0, 5.0, 4.0);
    let v = volume([0.0, 0.0], [2000.0, 100.0]);
    let just_c = volume([1400.0, 0.0], [1600.0, 100.0]);

    // A tie goes to the smallest key.
    let mut t = Tool::select(APERTURE);
    assert!(t.pick_box(&s, &v, false, false));
    let first = near.min(far);
    assert_eq!(t.picked_nodes().unwrap().0, first);
    assert_eq!(picked(&t).len(), 1);

    let (_, b) = add_box(&mut s, 1520.0, 10.0, 5.0, 4.0);
    assert!(t.pick_box(&s, &v, false, false));
    let (tile, nodes) = t.picked_nodes().unwrap();
    assert_eq!(tile, far);
    assert!(nodes.len() == 2 && nodes.contains(&b) && nodes.contains(&c));
    assert!(t.preview().lines.len() >= 24, "both are outlined");

    // With `add`, the tile already picked stays, and nothing is doubled.
    assert!(!t.pick_box(&s, &volume([0.0, 0.0], [100.0, 100.0]), false, false));
    assert_eq!(picked(&t), [a]);
    assert!(t.pick_box(&s, &v, false, true));
    assert_eq!(picked(&t), [a]);
    assert!(t.pick_box(&s, &just_c, false, true));
    assert_eq!(picked(&t), [a]);

    // Without `add`, an empty box clears.
    let empty = volume([300.0, 300.0], [310.0, 310.0]);
    assert!(!t.pick_box(&s, &empty, false, true));
    assert_eq!(picked(&t), [a]);
    assert!(!t.pick_box(&s, &empty, false, false));
    assert_eq!(t.picked_nodes(), None);
    assert!(t.preview().lines.is_empty());
    // Nothing picked yet: `add` takes the fuller tile.
    assert!(t.pick_box(&s, &v, false, true));
    assert_eq!(t.picked_nodes().unwrap().0, far);

    let mut m = Tool::move_tool(APERTURE);
    assert!(!m.pick_box(&s, &v, false, false));
    assert!(m.preview().lines.is_empty());
}

#[test]
fn shift_click_in_another_tile_keeps_the_selection() {
    let mut s = scene();
    let (_, a) = add_box(&mut s, 10.0, 10.0, 5.0, 4.0);
    let (far, c) = add_box(&mut s, 1500.0, 10.0, 5.0, 4.0);
    let mut t = Tool::select(APERTURE);
    t.handle(&mut s, Input::Click(ray([12.5, 12.0, H])))
        .unwrap();
    let lines = t.preview().lines.clone();
    let refused = t.handle(&mut s, Input::ClickAdd(ray([1502.5, 12.0, H])));
    assert_eq!(refused, Err(EditError::Unsupported("error.pick_one_tile")));
    assert_eq!(picked(&t), [a]);
    assert_eq!(t.preview().lines, lines);
    // A plain click there starts over.
    t.handle(&mut s, Input::Click(ray([1502.5, 12.0, H])))
        .unwrap();
    assert_eq!(t.picked_nodes().unwrap(), (far, vec![c]));
}

#[test]
fn a_new_group_is_returned() {
    let mut s = scene();
    let (tile, a) = add_box(&mut s, 10.0, 10.0, 5.0, 4.0);
    let (_, b) = add_box(&mut s, 20.0, 10.0, 5.0, 4.0);
    let v = volume([0.0, 0.0], [100.0, 100.0]);
    let before = s.project().save();

    let group = s.group(tile, &[a, b]).unwrap();
    assert!(matches!(group, NodeId::Group(_)));
    assert_eq!(all(&s), [(tile, group)]);
    s.undo().unwrap();
    assert_eq!(s.project().save(), before);

    let instance = s.make_component(tile, &[a, b]).unwrap();
    assert!(matches!(instance, NodeId::Instance(_)));
    assert_eq!(all(&s), [(tile, instance)]);
    // An instance is picked by the geometry it places.
    assert_eq!(found(&s, &v, false), [instance]);
    assert!(found(&s, &volume([0.0, 0.0], [17.0, 100.0]), false).is_empty());
    s.undo().unwrap();
    assert_eq!(s.project().save(), before);
}

#[test]
fn an_additive_box_that_adds_nothing_leaves_what_is_shown() {
    let mut s = scene();
    let mut r = Tool::rectangle(APERTURE);
    for input in [
        Input::Click(ray([50.0, 50.0, 0.0])),
        Input::Hover(ray([53.0, 52.0, 0.0])),
        Input::Click(ray([53.0, 52.0, 0.0])),
    ] {
        r.handle(&mut s, input).unwrap();
    }
    let mut t = Tool::select(APERTURE);
    t.handle(&mut s, Input::Click(ray([51.5, 51.0, 0.0])))
        .unwrap();
    let (selected, lines) = (t.selected(), t.preview().lines.clone());
    assert!(matches!(selected, Some(Target::Region { .. })));
    assert!(!lines.is_empty());
    let empty = volume([300.0, 300.0], [310.0, 310.0]);
    assert!(!t.pick_box(&s, &empty, false, true));
    assert_eq!(t.selected(), selected);
    assert_eq!(t.preview().lines, lines);

    // A face of one solid, then a box over another tile only.
    let (_, a) = add_box(&mut s, 10.0, 10.0, 5.0, 4.0);
    add_box(&mut s, 1500.0, 10.0, 5.0, 4.0);
    t.handle(&mut s, Input::Click(ray([12.5, 12.0, H])))
        .unwrap();
    let (selected, lines) = (t.selected(), t.preview().lines.clone());
    assert!(matches!(selected, Some(Target::Solid { .. })));
    assert_eq!(picked(&t), [a]);
    let just_far = volume([1400.0, 0.0], [1600.0, 100.0]);
    assert!(t.pick_box(&s, &just_far, false, true));
    assert_eq!(picked(&t), [a]);
    assert_eq!(t.selected(), selected);
    assert_eq!(t.preview().lines, lines);
}

#[test]
fn an_additive_box_joins_a_second_node_of_the_tile() {
    let mut s = scene();
    let (_, a) = add_box(&mut s, 10.0, 10.0, 5.0, 4.0);
    let (_, d) = add_box(&mut s, 20.0, 10.0, 5.0, 4.0);
    add_box(&mut s, 1500.0, 10.0, 5.0, 4.0);
    let mut t = Tool::select(APERTURE);
    assert!(!t.pick_box(&s, &volume([0.0, 0.0], [17.0, 100.0]), false, false));
    assert_eq!(picked(&t), [a]);
    assert!(t.pick_box(&s, &volume([0.0, 0.0], [2000.0, 100.0]), false, true));
    assert_eq!(picked(&t), [a, d]);
}

#[test]
fn an_edge_passing_a_corner_of_the_box_is_not_crossing() {
    let mut s = scene();
    s.add_footprints(&[Prism {
        outer: vec![[10.0, 10.0], [20.0, 10.0], [10.0, 20.0]],
        holes: vec![],
        height: H,
        attrs: vec![],
    }])
    .unwrap();
    // Beyond the slanted side, though that side straddles both near planes.
    assert!(found(&s, &volume([18.0, 18.0], [23.0, 23.0]), true).is_empty());
    assert_eq!(
        found(&s, &volume([14.0, 14.0], [23.0, 23.0]), true).len(),
        1
    );
}

#[test]
fn a_half_space_that_is_not_finite_takes_nothing() {
    let mut s = scene();
    add_box(&mut s, 10.0, 10.0, 5.0, 4.0);
    for n in [f64::NAN, f64::INFINITY, f64::MAX] {
        let v = [(Point3::new(0.0, 0.0, 0.0), Vec3::new(n, 0.0, 0.0))];
        assert!(found(&s, &v, false).is_empty(), "{n}");
        assert!(found(&s, &v, true).is_empty(), "{n}");
    }
}

#[test]
fn a_moved_instance_is_found_where_it_stands() {
    let mut s = scene();
    let (tile, a) = add_box(&mut s, 10.0, 10.0, 5.0, 4.0);
    let node = s.make_component(tile, &[a]).unwrap();
    let shift = Transform::translation(Vec3::new(30.0, 0.0, 0.0));
    s.transform(&Movable::Node { tile, node }, &shift).unwrap();
    for crossing in [false, true] {
        assert!(found(&s, &volume([5.0, 5.0], [20.0, 20.0]), crossing).is_empty());
        assert_eq!(
            found(&s, &volume([35.0, 5.0], [50.0, 20.0]), crossing),
            [node]
        );
    }
}

/// The members of an open component are shown, and boxed, where the instance
/// that was opened stands.
#[test]
fn a_box_takes_the_members_of_an_open_component_where_they_stand() {
    let mut s = scene();
    let (tile, a) = add_box(&mut s, 10.0, 10.0, 4.0, 3.0);
    let node = s.make_component(tile, &[a]).unwrap();
    let away = Transform::translation(Vec3::new(20.0, 0.0, 0.0));
    s.transform(&Movable::Node { tile, node }, &away).unwrap();
    s.enter(tile, node).unwrap();
    for crossing in [false, true] {
        let there = found(&s, &volume([29.0, 9.0], [35.0, 14.0]), crossing);
        assert_eq!(there.len(), 1, "{crossing}");
        let before = found(&s, &volume([9.0, 9.0], [15.0, 14.0]), crossing);
        assert_eq!(before, [], "{crossing}");
    }
}
