//! What the public API of `Scene` cannot set up: several copies of several
//! sources, labels on any face, equal levels, and solids from anywhere.

use std::num::NonZeroU32;

use kernel::{
    AttrTarget, AttrValue, EntityRef, FaceId, NodeId, ObjectId, Plane, Point3, Transform, Vec3,
};
use wangungis_lod::{Part, Polyhedron, RoofKind, Surface, roof_solid_polygon};
use wangungis_scene::project::{Project, lod_rep, node_visible};
use wangungis_scene::{NS, ProjectOrigin};

use super::*;
use crate::{PartPlace, Prism, Section, material_for, poly_scene};

const O: TileKey = TileKey::ORIGIN;

fn scene() -> Scene {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.0, 9_150_000.0, 0.0],
    };
    Scene::new(Project::new(Some(origin)).unwrap())
}

/// A 10 x 6 x 3 box with its low corner at (x, 10), without attributes.
fn boxed(s: &mut Scene, x: f64) -> ObjectId {
    let all = |s: &Scene| {
        s.project()
            .tiles
            .get(&O)
            .map_or_else(Vec::new, |d| d.visible_object_ids())
    };
    let before = all(s);
    s.add_footprints(&[Prism {
        outer: vec![[x, 10.0], [x + 10.0, 10.0], [x + 10.0, 16.0], [x, 16.0]],
        holes: vec![],
        height: 3.0,
        attrs: vec![],
    }])
    .unwrap();
    all(s).into_iter().find(|o| !before.contains(o)).unwrap()
}

/// A gable house with LOD 1 and 2: its group.
fn leveled(s: &mut Scene, x: f64) -> NodeId {
    let o = boxed(s, x);
    let o = s.apply_roof(O, o, RoofKind::Gable, 2.0, 0.0).unwrap();
    s.make_lower_lods(O, NodeId::Object(o)).unwrap();
    NodeId::Group(
        s.project().tiles[&O]
            .node_parent(NodeId::Object(o))
            .unwrap(),
    )
}

fn members(s: &Scene, group: NodeId) -> Vec<NodeId> {
    let NodeId::Group(g) = group else {
        panic!("not a group")
    };
    s.project().tiles[&O].group_members(g).unwrap()
}

/// The levels of the building `group` that can be seen.
fn seen(s: &Scene, group: NodeId) -> Vec<u8> {
    let doc = &s.project().tiles[&O];
    let mut out: Vec<u8> = members(s, group)
        .into_iter()
        .filter(|&n| node_visible(doc, n))
        .filter_map(|n| match n {
            NodeId::Object(o) => lod_rep(doc, o),
            _ => None,
        })
        .collect();
    out.sort_unstable();
    out
}

fn level_of(s: &Scene, group: NodeId, lod: u8) -> ObjectId {
    let doc = &s.project().tiles[&O];
    members(s, group)
        .into_iter()
        .find_map(|n| match n {
            NodeId::Object(o) => (lod_rep(doc, o) == Some(lod)).then_some(o),
            _ => None,
        })
        .unwrap()
}

/// What each building of the tile shows, at any depth.
fn all_seen(s: &Scene) -> Vec<Vec<u8>> {
    let found = state(&s.project().tiles[&O]).unwrap();
    let mut out: Vec<Vec<u8>> = found
        .into_iter()
        .map(|b| seen(s, NodeId::Group(b.0)))
        .collect();
    out.sort();
    out
}

#[test]
fn a_building_in_a_group_is_a_building() {
    let mut s = scene();
    let building = leveled(&mut s, 10.0);
    let other = NodeId::Object(boxed(&mut s, 30.0));
    let outer = s.group(O, &[building, other]).unwrap();
    s.group(O, &[outer]).unwrap();

    s.show_lod_all(Some(1));
    assert_eq!(seen(&s, building), [1], "two groups down");
    // Renewed there and undone: the old LOD 1 comes back visible beside the
    // source, and one of them is put away again.
    s.make_lower_lods(O, building).unwrap();
    assert_eq!(seen(&s, building), [2]);
    s.undo().unwrap();
    assert_eq!(seen(&s, building), [2]);
    s.redo().unwrap();
    assert_eq!(seen(&s, building), [2]);
}

#[test]
fn every_copy_of_every_source_keeps_what_is_hidden() {
    let mut s = scene();
    let a = leveled(&mut s, 10.0);
    let b = leveled(&mut s, 30.0);
    let outer = s.group(O, &[a]).unwrap();
    s.show_lod_all(Some(1));
    s.show_lod(O, b, 2).unwrap();
    let three = NonZeroU32::new(3).unwrap();
    let step = |x| Transform::translation(Vec3::new(x, 0.0, 0.0));
    let four_each: Vec<Vec<u8>> = [vec![vec![1]; 4], vec![vec![2]; 4]].concat();

    s.copy_nodes(O, &[outer, b], &step(40.0), three).unwrap();
    assert_eq!(all_seen(&s), four_each);
    s.respace_nodes(O, &[outer, b], &step(50.0), three).unwrap();
    assert_eq!(all_seen(&s), four_each);
    s.undo().unwrap();
    assert_eq!(all_seen(&s), [vec![1], vec![2]]);
    s.redo().unwrap();
    assert_eq!(all_seen(&s), four_each);
}

/// The back of a window pushed flush, or a face someone else labelled.
#[test]
fn a_label_that_is_no_recess_is_gone_on_the_lower_levels() {
    let mut s = scene();
    let o = boxed(&mut s, 10.0);
    let doc = s.project.tiles.get_mut(&O).unwrap();
    let wall = doc
        .object(o)
        .unwrap()
        .faces()
        .iter()
        .find(|(_, f)| f.plane.normal().y < -0.999)
        .unwrap()
        .0;
    let paint = material_for(doc, Surface::Window, kernel::Rgba8::rgb(1, 2, 3));
    doc.paint_face(o, wall, Some(paint)).unwrap();

    s.make_lower_lods(O, NodeId::Object(o)).unwrap();
    let group = NodeId::Group(
        s.project().tiles[&O]
            .node_parent(NodeId::Object(o))
            .unwrap(),
    );
    let doc = &s.project().tiles[&O];
    for lod in [1, 2] {
        let made = level_of(&s, group, lod);
        let faces: Vec<FaceId> = doc.object(made).unwrap().faces().keys().collect();
        assert_eq!(faces.len(), 6);
        assert!(faces.iter().all(|&f| face_label(doc, made, f).is_none()));
    }
    assert_eq!(face_label(doc, o, wall), Some(Surface::Window), "source");
}

#[test]
fn parts_stay_while_one_of_the_highest_level_is_shown() {
    let mut s = scene();
    let o = boxed(&mut s, 10.0);
    let twin = boxed(&mut s, 30.0);
    let part = Part::Column {
        section: Section::Round,
        diameter: 0.3,
        height: 3.0,
    };
    let column = s
        .add_part(&PartPlace::ground(Point3::new(25.0, 10.0, 0.0)), &part)
        .unwrap();
    let group = s
        .group(O, &[NodeId::Object(o), NodeId::Object(twin), column])
        .unwrap();
    let NodeId::Group(g) = group else { panic!() };
    let doc = s.project.tiles.get_mut(&O).unwrap();
    for (entity, key, value) in [
        (EntityRef::Object(o), "lod_rep", 3),
        (EntityRef::Object(twin), "lod_rep", 3),
        (EntityRef::Group(g), "building", 1),
    ] {
        let on = AttrTarget::Entity(entity);
        doc.attr_set(on, NS, key, AttrValue::Int(value)).unwrap();
    }
    for (hidden, want) in [
        ([true, false], true),
        ([false, true], true),
        ([true, true], false),
    ] {
        for (o, hidden) in [o, twin].into_iter().zip(hidden) {
            s.set_node_hidden(O, NodeId::Object(o), hidden);
        }
        let doc = &s.project().tiles[&O];
        assert_eq!(node_visible(doc, column), want, "{hidden:?}");
    }
}

#[test]
fn a_building_with_two_levels_in_sight_is_put_right() {
    let mut s = scene();
    let building = leveled(&mut s, 10.0);
    let one = NodeId::Object(level_of(&s, building, 1));
    s.set_node_hidden(O, one, false);
    assert_eq!(seen(&s, building), [1, 2]);
    s.show_lod_all(None);
    assert_eq!(seen(&s, building), [2]);
    s.set_node_hidden(O, one, false);
    s.show_lod_all(Some(2));
    assert_eq!(seen(&s, building), [2]);
}

#[test]
fn leaving_a_group_without_its_shown_level_shows_another() {
    let mut s = scene();
    let building = leveled(&mut s, 10.0);
    // Nested, so that two groups close in turn.
    let outer = s.group(O, &[building]).unwrap();
    let two = NodeId::Object(level_of(&s, building, 2));
    s.enter(O, outer).unwrap();
    s.enter(O, building).unwrap();
    s.delete_nodes(O, &[two]).unwrap();
    assert!(s.leave().unwrap());
    assert!(s.leave().unwrap());
    assert_eq!(seen(&s, building), [1]);
}

/// Undoing a deletion inside brings a level back beside the one shown instead.
#[test]
fn undoing_a_deleted_level_leaves_one_in_sight() {
    let mut s = scene();
    let building = leveled(&mut s, 10.0);
    let two = NodeId::Object(level_of(&s, building, 2));
    s.enter(O, building).unwrap();
    s.delete_nodes(O, &[two]).unwrap();
    s.leave().unwrap();
    assert_eq!(seen(&s, building), [1]);
    while s.session().is_none() {
        assert!(s.undo().unwrap().is_some());
    }
    assert!(s.undo().unwrap().is_some());
    if s.session().is_some() {
        s.leave().unwrap();
    }
    assert_eq!(seen(&s, building), [2]);
}

/// Two solids of one level: the first member counts, whatever its id.
#[test]
fn of_equal_levels_the_first_member_is_shown() {
    for swap in [false, true] {
        let mut s = scene();
        let mut nodes = [0.0, 20.0].map(|x| {
            let (points, faces) = sweep(&[[0.0, 0.0], [6.0, 0.0], [6.0, 3.0], [0.0, 3.0]], x);
            drop_in(&mut s, points, faces)
        });
        if swap {
            nodes.reverse();
        }
        let NodeId::Group(g) = s.group(O, &nodes).unwrap() else {
            panic!("a group")
        };
        let doc = s.project.tile_mut(O).unwrap();
        let solids = nodes.map(|n| match n {
            NodeId::Object(o) => o,
            _ => panic!("a solid"),
        });
        for o in solids {
            let on = AttrTarget::Entity(EntityRef::Object(o));
            doc.attr_set(on, NS, "lod_rep", AttrValue::Int(3)).unwrap();
        }
        assert_eq!(doc.group_members(g).unwrap(), nodes);
        assert_eq!(reps(doc, &solids)[0].1, solids[0]);
    }
}

/// Undo and redo close groups too.
#[test]
fn undo_or_redo_that_closes_a_group_shows_a_level() {
    for redo in [false, true] {
        let mut s = scene();
        let building = leveled(&mut s, 10.0);
        let one = NodeId::Object(level_of(&s, building, 1));
        let two = NodeId::Object(level_of(&s, building, 2));
        s.enter(O, building).unwrap();
        if redo {
            s.leave().unwrap();
            s.undo().unwrap();
        }
        s.set_node_hidden(O, one, true);
        s.set_node_hidden(O, two, true);
        if redo {
            s.redo().unwrap();
        } else {
            s.undo().unwrap();
        }
        assert!(s.session().is_none());
        assert_eq!(seen(&s, building), [2], "redo: {redo}");
    }
}

/// Puts a solid from anywhere into the tile, with no attribute at all.
fn drop_in(s: &mut Scene, positions: Vec<[f64; 3]>, faces: Vec<Vec<usize>>) -> NodeId {
    let poly = Polyhedron {
        positions,
        face_holes: vec![Vec::new(); faces.len()],
        faces,
    };
    let scene = poly_scene(&poly, "In", Default::default(), Vec::new());
    let doc = s.project.tile_mut(O).unwrap();
    let before = doc.top_level_nodes();
    doc.ingest(scene, Vec::new()).unwrap();
    let mut new = doc.top_level_nodes();
    new.retain(|n| !before.contains(n));
    let [node] = new[..] else {
        panic!("one solid: {new:?}")
    };
    node
}

/// The (y, z) `section` swept 10 m along x from `at`.
fn sweep(section: &[[f64; 2]], at: f64) -> (Vec<[f64; 3]>, Vec<Vec<usize>>) {
    let n = section.len();
    let ring = |x: f64| section.iter().map(move |p| [x, p[0], p[1]]);
    let points = ring(at).chain(ring(at + 10.0)).collect();
    let mut faces = vec![(0..n).rev().collect(), (n..2 * n).collect::<Vec<_>>()];
    faces.extend((0..n).map(|i| {
        let j = (i + 1) % n;
        vec![i, j, n + j, n + i]
    }));
    (points, faces)
}

const TOWER: [[f64; 2]; 6] = [
    [10.0, 0.0],
    [18.0, 0.0],
    [18.0, 3.0],
    [14.0, 3.0],
    [14.0, 9.0],
    [10.0, 9.0],
];

#[test]
fn a_top_of_two_heights_is_a_roof() {
    let ring = vec![[0.0, 10.0], [10.0, 10.0], [10.0, 16.0], [0.0, 16.0]];
    let gable = roof_solid_polygon(&[ring], 0.0, 3.0, RoofKind::Gable, 2.0, 0.0).unwrap();
    let (tower, faces) = sweep(&TOWER, 20.0);
    for (positions, faces, height) in [
        (gable.positions, gable.faces, 4.0),
        // Half of the plan at 3 and half at 9.
        (tower, faces, 6.0),
    ] {
        let mut s = scene();
        let node = drop_in(&mut s, positions, faces);
        let lods = s.building_lods(O, node).unwrap();
        assert_eq!((lods.present, lods.shown), ([false, true, false], 2));
        let lods = s.make_lower_lods(O, node).unwrap();
        assert_eq!((lods.present, lods.shown), ([true, true, false], 2));
        let doc = &s.project().tiles[&O];
        let group = NodeId::Group(doc.node_parent(node).unwrap());
        let one = doc.object(level_of(&s, group, 1)).unwrap();
        let top = one.vertices().values().map(|v| v.position.z);
        assert!((top.fold(f64::MIN, f64::max) - height).abs() < 1e-9);
    }
}

#[test]
fn a_flat_box_and_a_said_lod_one_stay_lod_one() {
    let mut s = scene();
    let flat = NodeId::Object(boxed(&mut s, 0.0));
    let (positions, faces) = sweep(&TOWER, 20.0);
    let tower = drop_in(&mut s, positions, faces);
    let NodeId::Object(o) = tower else { panic!() };
    let doc = s.project.tile_mut(O).unwrap();
    let on = AttrTarget::Entity(EntityRef::Object(o));
    doc.attr_set(on, NS, "lod", AttrValue::Int(1)).unwrap();
    for node in [flat, tower] {
        assert_eq!(s.building_lods(O, node).unwrap().shown, 1);
        assert_eq!(
            s.make_lower_lods(O, node),
            Err(EditError::Unsupported("error.lod_nothing"))
        );
    }
}

#[test]
fn an_open_mesh_and_two_shells_are_refused() {
    let want = Err(EditError::Unsupported("error.lod_open"));
    // A box without its lid.
    let section = [[10.0, 0.0], [14.0, 0.0], [14.0, 3.0], [10.0, 3.0]];
    let (positions, mut faces) = sweep(&section, 0.0);
    faces.remove(4);
    let mut s = scene();
    let open = drop_in(&mut s, positions, faces);
    assert_eq!(s.make_lower_lods(O, open), want);

    // Two towers as one object.
    let (mut positions, mut faces) = sweep(&TOWER, 0.0);
    let (other, more) = sweep(&TOWER, 40.0);
    let n = positions.len();
    positions.extend(other);
    faces.extend(
        more.into_iter()
            .map(|f| f.into_iter().map(|i| i + n).collect()),
    );
    let mut s = scene();
    let two = drop_in(&mut s, positions, faces);
    let NodeId::Object(o) = two else { panic!() };
    let object = s.project().tiles[&O].object(o).unwrap();
    assert_eq!(
        object.split_connected_components().len(),
        2,
        "one object, two lumps"
    );
    let before = s.project().save();
    assert_eq!(s.make_lower_lods(O, two), want);
    assert_eq!(s.project().save(), before);
}

/// A line on a wall splits the wall that is seen, not the same wall of another
/// level.
#[test]
fn drawing_leaves_the_hidden_levels_alone() {
    let wall = Plane::from_point_normal(Point3::new(0.0, 10.0, 0.0), Vec3::new(0.0, -1.0, 0.0));
    let line = (Point3::new(10.0, 10.0, 1.0), Point3::new(20.0, 10.0, 1.0));
    // Either of the two in sight.
    for (shown, hidden) in [(2, 1), (1, 2)] {
        let mut s = scene();
        let building = leveled(&mut s, 10.0);
        let faces = |s: &Scene, lod| {
            let doc = &s.project().tiles[&O];
            doc.object(level_of(s, building, lod))
                .unwrap()
                .faces()
                .len()
        };
        s.show_lod(O, building, shown).unwrap();
        let before = (faces(&s, shown), faces(&s, hidden));
        s.enter(O, building).unwrap();
        s.draw(Some(O), wall.unwrap(), &[line]).unwrap();
        s.leave().unwrap();
        assert_eq!(faces(&s, shown), before.0 + 1, "LOD {shown} is seen");
        assert_eq!(faces(&s, hidden), before.1, "LOD {hidden} is hidden");
    }
}
