//! Drawing on a plane that holds another scope's drawing (GH 45): what is on the
//! other side of a group boundary never changes, and what is drawn still works.

use std::num::NonZeroU32;

use inference::{ApertureMode, Axis, PickRay, SnapKind, SnapQuery, SnapWeights};
use kernel::{NodeId, Plane, Point3, SketchId, Transform, Vec3};
use proptest::prelude::*;
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::{Project, TileKey};
use wangungis_tools::{
    EditError, Erasable, Movable, PartKind, PartOwner, PartRef, Prism, Scene, Selection,
};

fn scene() -> Scene {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.0, 9_150_000.0, 0.0],
    };
    Scene::new(Project::new(Some(origin)).unwrap())
}

fn plane(z: f64) -> Plane {
    Plane::from_point_normal(Point3::new(0.0, 0.0, z), Vec3::new(0.0, 0.0, 1.0)).unwrap()
}

/// A 2 x 2 x 3 m block at `x`, and its node.
fn block(s: &mut Scene, x: f64) -> (TileKey, NodeId) {
    let key = TileKey::of([x, 0.0]);
    let nodes = |s: &Scene| {
        s.project()
            .tiles
            .get(&key)
            .map_or_else(Vec::new, |d| d.top_level_nodes())
    };
    let before = nodes(s);
    s.add_footprints(&[Prism {
        outer: vec![[x, 0.0], [x + 2.0, 0.0], [x + 2.0, 2.0], [x, 2.0]],
        holes: vec![],
        height: 3.0,
        attrs: vec![],
    }])
    .unwrap();
    let node = nodes(s).into_iter().find(|n| !before.contains(n)).unwrap();
    (key, node)
}

fn rect(
    s: &mut Scene,
    key: TileKey,
    z: f64,
    [x, y]: [f64; 2],
    [w, d]: [f64; 2],
) -> Result<wangungis_tools::Drawn, EditError> {
    let p = |a: f64, b: f64| Point3::new(a, b, z);
    let r = [p(x, y), p(x + w, y), p(x + w, y + d), p(x, y + d)];
    let sides: Vec<_> = (0..4).map(|k| (r[k], r[(k + 1) % 4])).collect();
    s.draw(Some(key), plane(z), &sides)
}

/// Each drawing out of reach now, as it is.
fn other_side(s: &Scene, key: TileKey) -> Vec<(SketchId, kernel::Sketch)> {
    let doc = &s.project().tiles[&key];
    doc.sketch_ids()
        .into_iter()
        .filter(|&id| !s.sketch_editable(key, id))
        .map(|id| (id, doc.sketch(id).unwrap().clone()))
        .collect()
}

fn unchanged(s: &Scene, key: TileKey, before: &[(SketchId, kernel::Sketch)]) {
    let doc = &s.project().tiles[&key];
    for (id, sketch) in before {
        assert_eq!(doc.sketch(*id), Some(sketch), "{id:?} changed");
    }
}

fn sound(s: &Scene) {
    for doc in s.project().tiles.values() {
        let report = doc.health_report(None);
        assert!(report.rows.is_empty(), "{:?}", report.rows);
    }
}

/// The only drawing of `key` that can be edited now.
fn own(s: &Scene, key: TileKey) -> SketchId {
    let mine: Vec<_> = s.project().tiles[&key]
        .sketch_ids()
        .into_iter()
        .filter(|&id| s.sketch_editable(key, id))
        .collect();
    assert_eq!(mine.len(), 1, "one separate drawing per plane and scope");
    mine[0]
}

fn edge_count(s: &Scene, key: TileKey, id: SketchId) -> usize {
    s.project().tiles[&key].sketch(id).unwrap().edges().len()
}

/// group { group { block }, block }, the outer one's id first.
fn nested(s: &mut Scene) -> (TileKey, NodeId, NodeId) {
    let (key, a) = block(s, 0.0);
    let inner = s.group(key, &[a]).unwrap();
    let (_, b) = block(s, 20.0);
    let outer = s.group(key, &[inner, b]).unwrap();
    (key, outer, inner)
}

/// Extrudes what was drawn and checks the solid is closed.
fn extrude(s: &mut Scene, key: TileKey, sketch: SketchId) {
    let region = s.project().tiles[&key].extrudable_regions(sketch).unwrap()[0];
    let solid = s.extrude(key, sketch, region, 2.0).unwrap();
    let doc = &s.project().tiles[&key];
    assert_eq!(doc.object(solid).unwrap().faces().len(), 6);
    sound(s);
}

/// Loose drawing outside a group does not take in the group's, and the other way.
#[test]
fn drawing_outside_leaves_a_groups_drawing_alone() {
    let mut s = scene();
    let (key, outer, _) = nested(&mut s);
    s.enter(key, outer).unwrap();
    rect(&mut s, key, 0.0, [50.0, 50.0], [4.0, 4.0]).unwrap();
    s.leave().unwrap();

    let before = other_side(&s, key);
    assert_eq!(before.len(), 1);
    let drawn = rect(&mut s, key, 0.0, [52.0, 52.0], [4.0, 4.0]).unwrap();
    unchanged(&s, key, &before);
    assert!(drawn.closed);
    let mine = own(&s, key);
    assert_eq!(edge_count(&s, key, mine), 4);
    // The next line goes on in the same drawing.
    rect(&mut s, key, 0.0, [70.0, 50.0], [4.0, 4.0]).unwrap();
    assert_eq!(own(&s, key), mine);
    assert_eq!(edge_count(&s, key, mine), 8);
    unchanged(&s, key, &before);
    extrude(&mut s, key, mine);
}

#[test]
fn a_parent_leaves_its_childs_drawing_alone() {
    let mut s = scene();
    let (key, outer, inner) = nested(&mut s);
    s.enter(key, outer).unwrap();
    s.enter(key, inner).unwrap();
    rect(&mut s, key, 0.0, [50.0, 50.0], [4.0, 4.0]).unwrap();
    s.leave().unwrap();

    let before = other_side(&s, key);
    assert_eq!(before.len(), 1, "the child's drawing is out of reach here");
    let drawn = rect(&mut s, key, 0.0, [52.0, 52.0], [4.0, 4.0]).unwrap();
    assert!(drawn.closed);
    unchanged(&s, key, &before);
    let mine = own(&s, key);
    s.leave().unwrap();
    assert!(!s.sketch_editable(key, mine), "it went into the group");
    s.enter(key, outer).unwrap();
    assert_eq!(own(&s, key), mine);
    extrude(&mut s, key, mine);
}

#[test]
fn a_child_leaves_its_parents_drawing_alone() {
    let mut s = scene();
    let (key, outer, inner) = nested(&mut s);
    s.enter(key, outer).unwrap();
    rect(&mut s, key, 0.0, [50.0, 50.0], [4.0, 4.0]).unwrap();
    s.enter(key, inner).unwrap();
    let before = other_side(&s, key);
    let drawn = rect(&mut s, key, 0.0, [52.0, 52.0], [4.0, 4.0]).unwrap();
    assert!(drawn.closed);
    unchanged(&s, key, &before);
}

/// Erase, copy, move a point, move an edge and offset stay on their own side.
#[test]
fn editing_stays_on_its_side() {
    let mut s = scene();
    let (key, outer, _) = nested(&mut s);
    s.enter(key, outer).unwrap();
    rect(&mut s, key, 0.0, [50.0, 50.0], [8.0, 8.0]).unwrap();
    s.leave().unwrap();
    let before = other_side(&s, key);
    // Lies across the group's drawing.
    rect(&mut s, key, 0.0, [54.0, 54.0], [8.0, 8.0]).unwrap();
    let mine = own(&s, key);
    let c = key.center();
    let at = |x: f64, y: f64| Point3::new(x - c[0], y - c[1], 0.0);

    s.offset(key, plane(0.0), Point3::new(58.0, 58.0, 0.0), -1.0)
        .unwrap();
    assert_eq!(edge_count(&s, key, mine), 8);
    unchanged(&s, key, &before);

    let island = movable(&s, key, mine, 0);
    let step = Transform::translation(Vec3::new(10.0, 0.0, 0.0));
    s.copy(&island, &step, NonZeroU32::new(2).unwrap()).unwrap();
    unchanged(&s, key, &before);
    assert!(edge_count(&s, key, mine) > 8);

    for copy in [false, true] {
        let what = Selection::One(movable(&s, key, mine, 0));
        s.mirror(&what, Point3::new(56.0, 56.0, 0.0), Axis::X, copy)
            .unwrap();
        unchanged(&s, key, &before);
        s.undo().unwrap();
        unchanged(&s, key, &before);
    }

    let part = |kind, points| PartRef {
        tile: key,
        owner: PartOwner::Sketch(mine),
        kind,
        points,
    };
    let point = part(PartKind::Point, vec![at(62.0, 62.0)]);
    s.move_part(&point, Vec3::new(1.0, 1.0, 0.0)).unwrap();
    unchanged(&s, key, &before);
    let edge = part(PartKind::Edge, vec![at(54.0, 54.0), at(62.0, 54.0)]);
    s.move_part(&edge, Vec3::new(0.0, -1.0, 0.0)).unwrap();
    unchanged(&s, key, &before);

    let edges = edge_count(&s, key, mine);
    s.erase(&Erasable::Line {
        tile: key,
        plane: plane(0.0),
        a: at(54.0, 53.0),
        b: at(62.0, 53.0),
    })
    .unwrap();
    assert_eq!(edge_count(&s, key, mine), edges - 1);
    unchanged(&s, key, &before);
    s.undo().unwrap();
    assert_eq!(edge_count(&s, key, mine), edges);
    unchanged(&s, key, &before);
    sound(&s);
}

fn movable(s: &Scene, key: TileKey, id: SketchId, island: usize) -> Movable {
    let sk = s.project().tiles[&key].sketch(id).unwrap();
    let (island, found) = sk
        .islands()
        .iter()
        .nth(island % sk.islands().len())
        .unwrap();
    let segments = found.edges.iter().map(|e| {
        let e = &sk.edges()[*e];
        (sk.vertices()[e.from].position, sk.vertices()[e.to].position)
    });
    Movable::Island {
        tile: key,
        sketch: id,
        island,
        segments: segments.collect(),
    }
}

/// The separate drawing is looked up each time: after undo, redo, save and
/// open, and once the group's drawing is gone, lines that meet it still join it.
#[test]
fn the_separate_drawing_is_found_again() {
    let mut s = scene();
    let (key, outer, _) = nested(&mut s);
    s.enter(key, outer).unwrap();
    rect(&mut s, key, 0.0, [50.0, 50.0], [4.0, 4.0]).unwrap();
    s.leave().unwrap();
    let line = |s: &mut Scene, a: [f64; 2], b: [f64; 2]| {
        let p = |q: [f64; 2]| Point3::new(q[0], q[1], 0.0);
        s.draw(Some(key), plane(0.0), &[(p(a), p(b))]).unwrap()
    };
    line(&mut s, [60.0, 50.0], [64.0, 50.0]);
    let mine = own(&s, key);
    s.undo().unwrap();
    s.redo().unwrap();
    line(&mut s, [64.0, 50.0], [64.0, 54.0]);
    assert_eq!(own(&s, key), mine);

    let mut s = Scene::new(Project::open(&s.project().save()).unwrap());
    let mine = own(&s, key);
    line(&mut s, [64.0, 54.0], [60.0, 54.0]);
    // Without the group, the lines still close the shape they started.
    s.delete_nodes(key, &[outer]).unwrap();
    let drawn = line(&mut s, [60.0, 54.0], [60.0, 50.0]);
    assert!(drawn.closed);
    assert_eq!(drawn.sketch, Some(mine));
    extrude(&mut s, key, mine);
}

/// The other side's drawing is still snapped to.
#[test]
fn snapping_reaches_the_other_side() {
    let mut s = scene();
    let (key, outer, _) = nested(&mut s);
    s.enter(key, outer).unwrap();
    rect(&mut s, key, 0.0, [50.0, 50.0], [4.0, 4.0]).unwrap();
    s.leave().unwrap();
    rect(&mut s, key, 0.0, [70.0, 50.0], [4.0, 4.0]).unwrap();
    let corner = |s: &mut Scene, x: f64| {
        let origin = Point3::new(x - 15.0, 25.0, 40.0);
        let query = SnapQuery {
            ray: PickRay {
                origin,
                direction: Point3::new(x, 50.0, 0.0) - origin,
            },
            anchor: None,
            lock: None,
            aperture: 0.01,
            aperture_mode: ApertureMode::Cone,
            constraint_plane: None,
            weights: SnapWeights::default(),
            soft_axis_aperture_scale: None,
            off_plane_points: false,
            see_through_points: false,
        };
        s.snap(&query).unwrap().snap.kind
    };
    assert_eq!(corner(&mut s, 50.0), SnapKind::Endpoint, "from outside");
    s.enter(key, outer).unwrap();
    assert_eq!(corner(&mut s, 70.0), SnapKind::Endpoint, "from inside");
}

/// A solid's face on a plane with a group's drawing: it is not split, but drawing
/// and offset work apart from it, and its own edges are not erased.
#[test]
fn a_face_on_a_shared_plane_is_drawn_apart() {
    let mut s = scene();
    let (key, outer, _) = nested(&mut s);
    block(&mut s, 40.0);
    s.enter(key, outer).unwrap();
    rect(&mut s, key, 3.0, [60.0, 60.0], [2.0, 2.0]).unwrap();
    s.leave().unwrap();
    let before = other_side(&s, key);

    s.offset(key, plane(3.0), Point3::new(41.0, 1.0, 3.0), -0.5)
        .unwrap();
    unchanged(&s, key, &before);
    let mine = own(&s, key);
    assert_eq!(edge_count(&s, key, mine), 4);

    let c = key.center();
    let refused = s.erase(&Erasable::Line {
        tile: key,
        plane: plane(3.0),
        a: Point3::new(40.0 - c[0], -c[1], 3.0),
        b: Point3::new(42.0 - c[0], -c[1], 3.0),
    });
    assert!(
        matches!(refused, Err(EditError::Unsupported(_))),
        "{refused:?}"
    );
    unchanged(&s, key, &before);
    extrude(&mut s, key, mine);
}

/// Grouping, ungrouping, making a component and moving a group with its drawing
/// onto other lines never merge two drawings.
#[test]
fn whole_node_edits_merge_no_drawings() {
    let mut s = scene();
    let (key, outer, _) = nested(&mut s);
    s.enter(key, outer).unwrap();
    rect(&mut s, key, 0.0, [50.0, 50.0], [4.0, 4.0]).unwrap();
    s.leave().unwrap();
    rect(&mut s, key, 0.0, [62.0, 52.0], [4.0, 4.0]).unwrap();
    let sizes = |s: &Scene| {
        let doc = &s.project().tiles[&key];
        let ids = doc.sketch_ids().into_iter();
        ids.map(|i| doc.sketch(i).unwrap().edges().len())
            .collect::<Vec<_>>()
    };
    assert_eq!(sizes(&s), [4, 4]);

    let shift = Transform::translation(Vec3::new(10.0, 0.0, 0.0));
    s.transform_nodes(key, &[outer], &shift).unwrap();
    assert_eq!(sizes(&s), [4, 4]);
    s.dissolve(key, &[outer]).unwrap();
    assert_eq!(sizes(&s), [4, 4]);
    let nodes = s.project().tiles[&key].top_level_nodes();
    let component = s.make_component(key, &nodes).unwrap();
    s.dissolve(key, &[component]).unwrap();
    assert!(sizes(&s).iter().all(|&n| n == 4), "{:?}", sizes(&s));
    sound(&s);
}

/// A group's drawing far off makes the ground mixed: the drawing made next is
/// separate. Deleting the group ends the mix.
fn separate_after_the_mix(s: &mut Scene, at: [f64; 2], size: [f64; 2]) -> (TileKey, SketchId) {
    let (key, outer, _) = nested(s);
    s.enter(key, outer).unwrap();
    rect(s, key, 0.0, [90.0, 90.0], [1.0, 1.0]).unwrap();
    s.leave().unwrap();
    rect(s, key, 0.0, at, size).unwrap();
    let mine = own(s, key);
    s.delete_nodes(key, &[outer]).unwrap();
    (key, mine)
}

fn sketch(s: &Scene, key: TileKey, id: SketchId) -> kernel::Sketch {
    s.project().tiles[&key].sketch(id).unwrap().clone()
}

/// Lines that cross, cover or pass a corner of the separate drawing continue it.
#[test]
fn a_line_touching_the_separate_drawing_joins_it() {
    for (a, b) in [
        ([48.0, 52.0], [52.0, 52.0]),
        ([48.0, 50.0], [58.0, 50.0]),
        ([48.0, 48.0], [52.0, 52.0]),
    ] {
        let mut s = scene();
        let (key, mine) = separate_after_the_mix(&mut s, [50.0, 50.0], [4.0, 4.0]);
        let p = |q: [f64; 2]| Point3::new(q[0], q[1], 0.0);
        let drawn = s.draw(Some(key), plane(0.0), &[(p(a), p(b))]).unwrap();
        assert_eq!(drawn.sketch, Some(mine), "{a:?} {b:?}");
    }
}

#[test]
fn offset_takes_the_smallest_shape() {
    // A drawing inside the separate one.
    let mut s = scene();
    let (key, mine) = separate_after_the_mix(&mut s, [50.0, 50.0], [10.0, 10.0]);
    let inner = rect(&mut s, key, 0.0, [54.0, 54.0], [2.0, 2.0])
        .unwrap()
        .sketch
        .unwrap();
    assert_ne!(inner, mine);
    let before = sketch(&s, key, mine);
    s.offset(key, plane(0.0), Point3::new(55.0, 55.0, 0.0), -0.5)
        .unwrap();
    assert_eq!(sketch(&s, key, mine), before);
    assert_eq!(edge_count(&s, key, inner), 8);
}

#[test]
fn offset_takes_a_face_inside_the_separate_drawing() {
    let mut s = scene();
    let (key, outer, _) = nested(&mut s);
    block(&mut s, 40.0);
    s.enter(key, outer).unwrap();
    rect(&mut s, key, 3.0, [90.0, 90.0], [1.0, 1.0]).unwrap();
    s.leave().unwrap();
    rect(&mut s, key, 3.0, [36.0, -4.0], [10.0, 10.0]).unwrap();
    let mine = own(&s, key);
    s.offset(key, plane(3.0), Point3::new(41.0, 1.0, 3.0), -0.5)
        .unwrap();
    assert_eq!(width_of_added(&s, key, mine, 4), 1.0);
}

/// The width of what was drawn after the first `skip` edges.
fn width_of_added(s: &Scene, key: TileKey, id: SketchId, skip: usize) -> f64 {
    let sk = sketch(s, key, id);
    let xs: Vec<f64> = sk
        .edges()
        .values()
        .skip(skip)
        .flat_map(|e| [e.from, e.to])
        .map(|v| sk.vertices()[v].position.x)
        .collect();
    assert!(!xs.is_empty());
    let max = xs.iter().copied().fold(f64::MIN, f64::max);
    max - xs.iter().copied().fold(f64::MAX, f64::min)
}

/// Inside a face's hole there is no face: the ring around it is not offset.
#[test]
fn offset_in_a_hole_is_refused() {
    let mut s = scene();
    let (key, outer, _) = nested(&mut s);
    s.add_footprints(&[Prism {
        outer: vec![[40.0, 0.0], [44.0, 0.0], [44.0, 4.0], [40.0, 4.0]],
        holes: vec![vec![[41.0, 1.0], [41.0, 3.0], [43.0, 3.0], [43.0, 1.0]]],
        height: 3.0,
        attrs: vec![],
    }])
    .unwrap();
    s.enter(key, outer).unwrap();
    rect(&mut s, key, 3.0, [90.0, 90.0], [1.0, 1.0]).unwrap();
    s.leave().unwrap();
    let saved = s.project().save();
    let refused = s.offset(key, plane(3.0), Point3::new(42.0, 2.0, 3.0), -0.5);
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(s.project().save(), saved);
}

/// A wide, shallow U offset outward: the bay's new edge is in line with the tops
/// of the arms, and is kept.
#[test]
fn offsetting_a_u_face_keeps_the_whole_ring() {
    let mut s = scene();
    let (key, outer, _) = nested(&mut s);
    let ring = [
        [40.0, 0.0],
        [54.0, 0.0],
        [54.0, 4.0],
        [52.0, 4.0],
        [52.0, 3.0],
        [42.0, 3.0],
        [42.0, 4.0],
        [40.0, 4.0],
    ];
    s.add_footprints(&[Prism {
        outer: ring.to_vec(),
        holes: vec![],
        height: 3.0,
        attrs: vec![],
    }])
    .unwrap();
    s.enter(key, outer).unwrap();
    rect(&mut s, key, 3.0, [90.0, 90.0], [1.0, 1.0]).unwrap();
    s.leave().unwrap();
    let drawn = s
        .offset(key, plane(3.0), Point3::new(41.0, 1.0, 3.0), 1.0)
        .unwrap();
    assert!(drawn.closed);
    assert_eq!(edge_count(&s, key, own(&s, key)), 8);
}

#[derive(Debug, Clone)]
enum Op {
    Enter(usize),
    Leave,
    Rect(u8, u8, u8, u8),
    Line(u8, u8, u8, u8),
    Erase(usize),
    Move(usize, i8, i8),
    Copy(usize, i8, i8),
    Point(usize, i8, i8),
    Offset(u8, u8, bool),
    Undo,
    Redo,
}

fn op() -> impl Strategy<Value = Op> {
    let at = 0u8..8;
    let by = -2i8..3;
    prop_oneof![
        3 => (0usize..4).prop_map(Op::Enter),
        2 => Just(Op::Leave),
        4 => (at.clone(), at.clone(), 1u8..5, 1u8..5).prop_map(|(a, b, c, d)| Op::Rect(a, b, c, d)),
        3 => (at.clone(), at.clone(), at.clone(), at.clone())
            .prop_map(|(a, b, c, d)| Op::Line(a, b, c, d)),
        2 => (0usize..64).prop_map(Op::Erase),
        1 => (0usize..64, by.clone(), by.clone()).prop_map(|(a, b, c)| Op::Move(a, b, c)),
        1 => (0usize..64, by.clone(), by.clone()).prop_map(|(a, b, c)| Op::Copy(a, b, c)),
        2 => (0usize..64, by.clone(), by).prop_map(|(a, b, c)| Op::Point(a, b, c)),
        1 => (at.clone(), at, any::<bool>()).prop_map(|(a, b, c)| Op::Offset(a, b, c)),
        1 => Just(Op::Undo),
        1 => Just(Op::Redo),
    ]
}

/// The `n`th edge of the drawings that can be edited now.
fn pick(s: &Scene, key: TileKey, n: usize) -> Option<(SketchId, kernel::SketchEdgeId)> {
    let doc = &s.project().tiles[&key];
    let all: Vec<_> = doc
        .sketch_ids()
        .into_iter()
        .filter(|&id| s.sketch_editable(key, id))
        .flat_map(|id| doc.sketch(id).unwrap().edges().keys().map(move |e| (id, e)))
        .collect();
    all.get(n % all.len().max(1)).copied()
}

/// Runs one op. A refusal is fine; what matters is what it leaves behind.
fn run(s: &mut Scene, key: TileKey, op: &Op) {
    let at = |x: u8, y: u8| Point3::new(50.0 + f64::from(x), 50.0 + f64::from(y), 0.0);
    let by = |x: i8, y: i8| Vec3::new(f64::from(x), f64::from(y), 0.0);
    let ends = |s: &Scene, id: SketchId, e| {
        let sk = s.project().tiles[&key].sketch(id).unwrap();
        let e = &sk.edges()[e];
        (sk.vertices()[e.from].position, sk.vertices()[e.to].position)
    };
    match *op {
        Op::Enter(n) => {
            let doc = &s.project().tiles[&key];
            let mut nodes = doc
                .session_direct_members()
                .unwrap_or_else(|| doc.top_level_nodes());
            nodes.retain(|n| !matches!(n, NodeId::Object(_)));
            if let Some(&node) = nodes.get(n % nodes.len().max(1)) {
                let _ = s.enter(key, node);
            }
        }
        Op::Leave => {
            let _ = s.leave();
        }
        Op::Rect(x, y, w, d) => {
            let p = at(x, y);
            let _ = rect(s, key, 0.0, [p.x, p.y], [f64::from(w), f64::from(d)]);
        }
        Op::Line(a, b, c, d) => {
            if (a, b) != (c, d) {
                let _ = s.draw(Some(key), plane(0.0), &[(at(a, b), at(c, d))]);
            }
        }
        Op::Erase(n) => {
            if let Some((id, e)) = pick(s, key, n) {
                let (a, b) = ends(s, id, e);
                let _ = s.erase(&Erasable::Line {
                    tile: key,
                    plane: plane(0.0),
                    a,
                    b,
                });
            }
        }
        Op::Move(n, x, y) | Op::Copy(n, x, y) => {
            let Some((id, e)) = pick(s, key, n) else {
                return;
            };
            let sk = s.project().tiles[&key].sketch(id).unwrap();
            let island = sk.island_of_edge(e).unwrap();
            let index = sk.islands().keys().position(|i| i == island).unwrap();
            let m = movable(s, key, id, index);
            let t = Transform::translation(by(x, y));
            if matches!(op, Op::Move(..)) {
                let _ = s.transform(&m, &t);
            } else {
                let _ = s.copy(&m, &t, NonZeroU32::MIN);
            }
        }
        Op::Point(n, x, y) => {
            if let Some((id, e)) = pick(s, key, n) {
                let part = PartRef {
                    tile: key,
                    owner: PartOwner::Sketch(id),
                    kind: PartKind::Point,
                    points: vec![ends(s, id, e).0],
                };
                let _ = s.move_part(&part, by(x, y));
            }
        }
        Op::Offset(x, y, inward) => {
            let p = at(x, y) + Vec3::new(0.5, 0.5, 0.0);
            let d = if inward { -0.25 } else { 0.25 };
            let _ = s.offset(key, plane(0.0), p, d);
        }
        Op::Undo => {
            let _ = s.undo();
        }
        Op::Redo => {
            let _ = s.redo();
        }
    }
}

proptest! {
    /// Any drawing and editing, in and out of nested and sibling groups on one
    /// plane: what is out of reach stays exactly as it was, and solids stay
    /// sound. `PROPTEST_CASES=10000` is the exit check.
    #[test]
    fn the_other_side_never_changes(ops in proptest::collection::vec(op(), 1..24)) {
        let mut s = scene();
        let (key, _, _) = nested(&mut s);
        let (_, c) = block(&mut s, 40.0);
        s.group(key, &[c]).unwrap();
        let (_, d) = block(&mut s, 30.0);
        let grouped = s.group(key, &[d]).unwrap();
        s.make_component(key, &[grouped]).unwrap();
        for op in &ops {
            // These change which side is which, or take back the other's edits.
            let guarded = !matches!(op, Op::Enter(_) | Op::Leave | Op::Undo | Op::Redo);
            let before = if guarded { other_side(&s, key) } else { Vec::new() };
            run(&mut s, key, op);
            unchanged(&s, key, &before);
        }
        while s.leave().unwrap() {}
        sound(&s);
        let back = Project::open(&s.project().save()).unwrap();
        prop_assert!(back.tiles[&key].session_stack().is_empty());
    }
}
