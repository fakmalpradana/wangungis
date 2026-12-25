//! Building groups and component parts through `Scene`.

use std::num::NonZeroU32;

use inference::{ElementRef, PickRay, SnapSource};
use kernel::{
    AttrTarget, AttrValue, EntityRef, FaceId, GroupId, InstanceId, NodeId, ObjectId, Point3,
    Transform, Vec3, WatertightState,
};
use proptest::prelude::*;
use wangungis_lod::{Leaf, Panes, Part, Section};
use wangungis_scene::project::{Project, TileKey};
use wangungis_scene::{NS, ProjectOrigin};
use wangungis_tools::tool::{Input, Tool};
use wangungis_tools::{
    EditError, FaceHit, Movable, OpeningKind, OpeningRef, OpeningSpec, PartPlace, Prism, Scene,
};

/// Position tolerance (m).
const NEAR: f64 = 1e-6;

const FRONT: [f64; 3] = [0.0, -1.0, 0.0];
const BACK: [f64; 3] = [0.0, 1.0, 0.0];
const UP: [f64; 3] = [0.0, 0.0, 1.0];

fn frame(panes: Panes) -> Part {
    Part::WindowFrame {
        width: 1.0,
        height: 1.0,
        bar: 0.06,
        depth: 0.06,
        panes,
    }
}

fn leaf() -> Part {
    Part::DoorLeaf {
        width: 1.0,
        height: 2.0,
        bar: 0.10,
        thickness: 0.05,
        leaf: Leaf::Solid,
    }
}

fn canopy(width: f64) -> Part {
    Part::Canopy {
        width,
        depth: 0.8,
        thickness: 0.1,
    }
}

fn column() -> Part {
    Part::Column {
        section: Section::Round,
        diameter: 0.3,
        height: 3.0,
    }
}

fn window() -> OpeningSpec {
    OpeningSpec::new(OpeningKind::Window)
}

/// A box from (10, 10) to (10 + w, 10 + d), 3 m high.
fn house_sized(w: f64, d: f64) -> (Scene, TileKey, ObjectId) {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.123, 9_150_000.456, 12.5],
    };
    let mut s = Scene::new(Project::new(Some(origin)).unwrap());
    s.add_footprints(&[Prism {
        outer: vec![
            [10.0, 10.0],
            [10.0 + w, 10.0],
            [10.0 + w, 10.0 + d],
            [10.0, 10.0 + d],
        ],
        holes: vec![],
        height: 3.0,
        attrs: vec![("class".into(), AttrValue::Text("Building".into()))],
    }])
    .unwrap();
    let (key, o) = solid(&s);
    (s, key, o)
}

fn house() -> (Scene, TileKey, ObjectId) {
    house_sized(10.0, 8.0)
}

/// The one solid of the model; an edit of it gives it a new id.
fn solid(s: &Scene) -> (TileKey, ObjectId) {
    let all: Vec<_> = s
        .project()
        .tiles
        .iter()
        .flat_map(|(k, d)| d.visible_object_ids().into_iter().map(move |o| (*k, o)))
        .collect();
    assert_eq!(all.len(), 1, "{all:?}");
    all[0]
}

fn doc(s: &Scene, key: TileKey) -> &kernel::Document {
    &s.project().tiles[&key]
}

/// The outermost face of `o` looking along `dir`.
fn facing(s: &Scene, key: TileKey, o: ObjectId, dir: [f64; 3]) -> FaceId {
    let object = doc(s, key).object(o).unwrap();
    let dir = Vec3::new(dir[0], dir[1], dir[2]).normalized().unwrap();
    let out = |f: &FaceId| {
        let ring = object.faces()[*f].outer_loop;
        let p = object.loop_positions(ring).next().unwrap();
        (p - Point3::ORIGIN).dot(dir)
    };
    object
        .faces()
        .iter()
        .filter(|(_, f)| f.plane.normal().dot(dir) > 0.999)
        .map(|(id, _)| id)
        .max_by(|a, b| out(a).total_cmp(&out(b)))
        .unwrap()
}

fn hit(tile: TileKey, object: ObjectId, face: FaceId) -> FaceHit {
    FaceHit {
        tile,
        source: SnapSource {
            object,
            element: ElementRef::Face(face),
            instance: None,
        },
        depth: 0.0,
    }
}

fn local(key: TileKey, p: [f64; 3]) -> Point3 {
    let c = key.center();
    Point3::new(p[0] - c[0], p[1] - c[1], p[2] - c[2])
}

/// Adds to the wall looking along `dir`, its middle level with `at`.
fn opening(s: &mut Scene, dir: [f64; 3], at: [f64; 2], spec: OpeningSpec) -> OpeningRef {
    let (key, o) = solid(s);
    let wall = facing(s, key, o, dir);
    s.add_opening(key, o, wall, local(key, [at[0], at[1], 0.0]), spec)
        .unwrap()
}

fn openings(s: &Scene) -> Vec<OpeningRef> {
    let (key, o) = solid(s);
    doc(s, key)
        .object(o)
        .unwrap()
        .faces()
        .keys()
        .filter_map(|f| s.opening_at(&hit(key, o, f)))
        .collect()
}

/// A balcony-like part on the wall looking along `dir`, at `at` (project).
fn place(s: &Scene, dir: [f64; 3], at: [f64; 3], part: &Part) -> PartPlace {
    let (key, o) = solid(s);
    let face = facing(s, key, o, dir);
    s.part_place(&hit(key, o, face), Point3::new(at[0], at[1], at[2]), part)
        .unwrap()
}

fn add(s: &mut Scene, dir: [f64; 3], at: [f64; 3], part: Part) -> InstanceId {
    let p = place(s, dir, at, &part);
    match s.add_part(&p, &part).unwrap() {
        NodeId::Instance(i) => i,
        other => panic!("not an instance: {other:?}"),
    }
}

fn attr(d: &kernel::Document, on: EntityRef, key: &str) -> Option<AttrValue> {
    d.attr_get(&AttrTarget::Entity(on))
        .ok()??
        .get(NS)?
        .get(key)
        .cloned()
}

fn buildings(s: &Scene) -> Vec<GroupId> {
    s.project()
        .tiles
        .values()
        .flat_map(|d| {
            d.group_ids().into_iter().filter(move |g| {
                attr(d, EntityRef::Group(*g), "building") == Some(AttrValue::Int(1))
            })
        })
        .collect()
}

/// Every instance: its kind, anchor and outward direction, project-local.
fn parts(s: &Scene) -> Vec<(String, InstanceId, [f64; 3], [f64; 3])> {
    let mut out = Vec::new();
    for (key, d) in &s.project().tiles {
        let c = key.center();
        for i in d.instance_ids() {
            let pose = d.instance_pose(i).unwrap();
            let at = pose.apply_point(Point3::ORIGIN);
            let n = pose.apply_vector(Vec3::new(0.0, 1.0, 0.0));
            let Some(AttrValue::Text(kind)) = attr(d, EntityRef::Instance(i), "part") else {
                panic!("an instance without the part attribute");
            };
            let at = [at.x + c[0], at.y + c[1], at.z + c[2]];
            out.push((kind, i, at, [n.x, n.y, n.z]));
        }
    }
    out.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap());
    out
}

/// The anchors of the parts of `kind`, on a 1 um grid.
fn anchors(s: &Scene, kind: &str) -> Vec<[i64; 3]> {
    let mut out: Vec<[i64; 3]> = parts(s)
        .iter()
        .filter(|p| p.0 == kind)
        .map(|p| p.2.map(|v| (v * 1e6).round() as i64))
        .collect();
    out.sort_unstable();
    out
}

fn um(p: [[f64; 3]; 1]) -> Vec<[i64; 3]> {
    p.iter()
        .map(|p| p.map(|v| (v * 1e6).round() as i64))
        .collect()
}

fn near(a: [f64; 3], b: [f64; 3]) {
    for k in 0..3 {
        assert!((a[k] - b[k]).abs() <= NEAR, "{a:?} is not {b:?}");
    }
}

fn definitions(s: &Scene) -> usize {
    s.project()
        .tiles
        .values()
        .map(|d| d.component_ids().len())
        .sum()
}

/// Undo steps taken: each step of the scene is one of its document.
fn steps(s: &Scene) -> usize {
    s.project().tiles.values().map(|d| d.undo_depth()).sum()
}

/// Groups, solids and parts, without ids that an edit renews.
fn state(s: &Scene) -> String {
    let mut out = String::new();
    for (key, d) in &s.project().tiles {
        let mut solids: Vec<Vec<[i64; 3]>> = d
            .visible_object_ids()
            .into_iter()
            .map(|o| {
                let object = d.object(o).unwrap();
                assert_eq!(object.watertight(), WatertightState::Watertight);
                let mut v: Vec<[i64; 3]> = object
                    .vertices()
                    .values()
                    .map(|v| {
                        [v.position.x, v.position.y, v.position.z].map(|c| (c * 1e6).round() as i64)
                    })
                    .collect();
                v.sort_unstable();
                v
            })
            .collect();
        solids.sort();
        out += &format!("{key:?} {solids:?}");
    }
    let kinds: Vec<_> = parts(s)
        .into_iter()
        .map(|(k, _, at, n)| (k, at.map(|v| (v * 1e6).round() as i64), n.map(f64::round)))
        .collect();
    format!("{out} {kinds:?} buildings {}", buildings(s).len())
}

fn unsupported(key: &'static str) -> EditError {
    EditError::Unsupported(key)
}

#[test]
fn the_group_is_made_once_and_is_one_undo_step() {
    let (mut s, key, o) = house();
    let before = state(&s);
    let depth = steps(&s);
    add(&mut s, FRONT, [13.0, 10.0, 2.5], canopy(1.6));
    assert_eq!(steps(&s), depth + 1);
    let group = buildings(&s)[0];
    let members = doc(&s, key).group_members(group).unwrap();
    assert_eq!(members.len(), 2);
    assert_eq!(members[0], NodeId::Object(o));
    let after = state(&s);

    s.undo().unwrap();
    assert_eq!(state(&s), before);
    assert!(doc(&s, key).top_level_nodes() == vec![NodeId::Object(o)]);
    s.redo().unwrap();
    assert_eq!(state(&s), after);

    add(&mut s, FRONT, [17.0, 10.0, 2.5], canopy(1.6));
    assert_eq!(buildings(&s), vec![group]);
    assert_eq!(doc(&s, key).group_members(group).unwrap().len(), 3);
    assert_eq!(definitions(&s), 1);
    near(parts(&s)[1].2, [17.0, 10.0, 2.5]);
}

#[test]
fn equal_sizes_share_a_definition_and_a_saved_file_keeps_it() {
    let (mut s, key, _) = house();
    add(&mut s, FRONT, [12.0, 10.0, 2.0], canopy(1.6));
    add(&mut s, FRONT, [15.0, 10.0, 2.0], canopy(1.6 + 1e-9));
    assert_eq!(definitions(&s), 1);
    add(&mut s, FRONT, [18.0, 10.0, 2.0], canopy(1.7));
    assert_eq!(definitions(&s), 2);
    // Same sizes, another kind: its own.
    add(
        &mut s,
        BACK,
        [15.0, 18.0, 2.0],
        Part::Sill {
            width: 1.6,
            depth: 0.8,
            height: 0.1,
        },
    );
    assert_eq!(definitions(&s), 3);

    let bytes = s.project().save();
    let mut s = Scene::new(Project::open(&bytes).unwrap());
    assert_eq!(buildings(&s).len(), 1);
    assert_eq!(parts(&s).len(), 4);
    add(&mut s, FRONT, [14.0, 10.0, 1.0], canopy(1.6));
    assert_eq!(definitions(&s), 3);
    assert_eq!(buildings(&s).len(), 1);

    // An undone definition is not reused as a ghost.
    s.undo().unwrap();
    add(&mut s, FRONT, [14.0, 10.0, 1.0], canopy(2.0));
    s.undo().unwrap();
    add(&mut s, FRONT, [14.0, 10.0, 1.0], canopy(2.0));
    let d = doc(&s, key);
    for i in d.instance_ids() {
        let def = d.instance_def(i).unwrap();
        assert!(d.object(d.def_members(def).unwrap()[0]).is_some());
    }
}

#[test]
fn a_part_looks_out_of_every_wall_of_a_turned_house() {
    for degrees in [0.0_f64, 30.0, 90.0, 217.0] {
        let (mut s, key, o) = house();
        add(&mut s, FRONT, [15.0, 10.0, 2.0], canopy(1.0));
        let group = buildings(&s)[0];
        let angle = degrees.to_radians();
        let turn = Transform::rotation(Vec3::new(0.0, 0.0, 1.0), angle).unwrap();
        s.transform(
            &Movable::Node {
                tile: key,
                node: NodeId::Group(group),
            },
            &turn,
        )
        .unwrap();
        let spin = |p: [f64; 3]| {
            let q = turn.apply_point(Point3::new(p[0], p[1], p[2]));
            [q.x, q.y, q.z]
        };
        let n = |d: [f64; 3]| {
            let v = turn.apply_vector(Vec3::new(d[0], d[1], d[2]));
            [v.x, v.y, v.z]
        };
        for (dir, at) in [
            (FRONT, [13.0, 10.0, 1.0]),
            (BACK, [13.0, 18.0, 1.0]),
            ([1.0, 0.0, 0.0], [20.0, 13.0, 1.0]),
            ([-1.0, 0.0, 0.0], [10.0, 13.0, 1.0]),
        ] {
            // Aimed a little off the wall: pushed onto it.
            let off = n(dir);
            let aim = spin(at);
            let aim = [aim[0] + 0.3 * off[0], aim[1] + 0.3 * off[1], aim[2]];
            let i = add(&mut s, off, aim, canopy(1.0));
            let found = parts(&s).into_iter().find(|p| p.1 == i).unwrap();
            near(found.2, spin(at));
            near(found.3, off);
        }
        assert_eq!(buildings(&s), vec![group]);

        // An opening in the turned house, and its frame.
        let level = spin([14.0, 10.0, 1.5]);
        let w = opening(&mut s, n(FRONT), [level[0], level[1]], window());
        let c = key.center();
        near([w.at.x + c[0], w.at.y + c[1], w.at.z + c[2]], level);
        assert_eq!(s.fit_opening_parts(&w, &frame(Panes::Two), false), Ok(1));
        let found = parts(&s)
            .into_iter()
            .find(|p| p.0 == "window_frame")
            .unwrap();
        near(found.2, spin([14.0, 10.1, 1.5]));
        near(found.3, n(FRONT));
        // The solid stayed in the group.
        let (_, now) = solid(&s);
        assert_ne!(now, o);
        assert_eq!(doc(&s, key).node_parent(NodeId::Object(now)), Some(group));
    }
}

#[test]
fn an_edit_inside_a_building_keeps_the_solid_in_it() {
    let (mut s, key, o) = house();
    add(&mut s, BACK, [15.0, 18.0, 2.0], canopy(1.0));
    let group = buildings(&s)[0];
    s.rename_node(key, NodeId::Group(group), "rumah").unwrap();
    let hidden = parts(&s)[0].1;
    s.set_node_hidden(key, NodeId::Instance(hidden), true);
    s.enter(key, NodeId::Group(group)).unwrap();
    s.rename_node(key, NodeId::Object(o), "badan").unwrap();
    s.tag_nodes(key, &[NodeId::Object(o)], "bangunan").unwrap();
    s.leave().unwrap();

    let depth = steps(&s);
    opening(&mut s, FRONT, [13.0, 10.0], window());
    assert_eq!(steps(&s), depth + 1);
    let (_, now) = solid(&s);
    let d = doc(&s, key);
    assert_eq!(d.node_parent(NodeId::Object(now)), Some(group));
    assert_eq!(d.group_members(group).unwrap().len(), 2);
    assert_eq!(d.object_name(now), Some("badan"));
    assert_eq!(
        d.node_tags(NodeId::Object(now)),
        [vec!["bangunan".to_owned()]]
    );
    assert_eq!(
        attr(d, EntityRef::Object(now), "class"),
        Some(AttrValue::Text("Building".into()))
    );
    assert!(d.node_user_hidden(NodeId::Instance(hidden)));
    assert_eq!(buildings(&s), vec![group]);
}

#[test]
fn other_closed_groups_and_components_stay_closed() {
    let (mut s, key, o) = house();
    let group = s.group(key, &[NodeId::Object(o)]).unwrap();
    let wall = facing(&s, key, o, FRONT);
    let at = local(key, [13.0, 10.0, 0.0]);
    let refused = s.add_opening(key, o, wall, at, window());
    assert_eq!(refused, Err(EditError::OutOfScope));
    let aim = Point3::new(13.0, 10.0, 1.0);
    assert_eq!(
        s.part_place(&hit(key, o, wall), aim, &canopy(1.0)),
        Err(EditError::OutOfScope)
    );
    // Opened, the part goes in a building inside it.
    s.enter(key, group).unwrap();
    add(&mut s, FRONT, [13.0, 10.0, 2.0], canopy(1.0));
    let inner = doc(&s, key).node_parent(NodeId::Object(o)).unwrap();
    s.leave().unwrap();
    assert_eq!(buildings(&s), vec![inner]);
    assert_eq!(
        doc(&s, key)
            .node_parent(NodeId::Group(inner))
            .map(NodeId::Group),
        Some(group)
    );
    // Closed again: the ordinary group around the building hides it.
    let refused = s.add_opening(key, o, wall, at, window());
    assert_eq!(refused, Err(EditError::OutOfScope));

    let (mut s, key, o) = house();
    add(&mut s, FRONT, [13.0, 10.0, 2.0], canopy(1.0));
    let building = NodeId::Group(buildings(&s)[0]);
    let made = s.make_component(key, &[building]).unwrap();
    let wall = facing(&s, key, o, FRONT);
    // A building inside a component is not seen through.
    assert_eq!(
        s.add_opening(key, o, wall, at, window()),
        Err(EditError::OutOfScope)
    );
    s.enter(key, made).unwrap();
    assert_eq!(
        s.add_opening(key, o, wall, at, window()),
        Err(EditError::OutOfScope)
    );

    let (mut s, key, o) = house();
    let made = s.make_component(key, &[NodeId::Object(o)]).unwrap();
    s.enter(key, made).unwrap();
    let wall = facing(&s, key, o, FRONT);
    assert_eq!(
        s.part_place(&hit(key, o, wall), aim, &canopy(1.0)),
        Err(unsupported("error.part_in_component"))
    );
    let ground = PartPlace::ground(Point3::new(30.0, 30.0, 0.0));
    assert_eq!(
        s.add_part(&ground, &column()),
        Err(unsupported("error.part_in_component"))
    );
}

#[test]
fn an_open_building_gets_no_second_group() {
    let (mut s, key, o) = house();
    add(&mut s, FRONT, [13.0, 10.0, 2.0], canopy(1.0));
    let group = buildings(&s)[0];
    s.enter(key, NodeId::Group(group)).unwrap();
    add(&mut s, FRONT, [16.0, 10.0, 2.0], canopy(1.0));
    let w = opening(&mut s, FRONT, [13.0, 10.0], window());
    s.fit_opening_parts(&w, &frame(Panes::One), false).unwrap();
    let w = openings(&s)[0];
    s.move_opening(&w, local(key, [17.0, 10.0, 1.5])).unwrap();
    s.leave().unwrap();
    assert_eq!(buildings(&s), vec![group]);
    assert_eq!(doc(&s, key).group_members(group).unwrap().len(), 4);
    assert_eq!(anchors(&s, "window_frame"), um([[17.0, 10.1, 1.5]]));
    let (_, now) = solid(&s);
    assert_ne!(now, o);
    assert_eq!(doc(&s, key).node_parent(NodeId::Object(now)), Some(group));
}

#[test]
fn a_frame_follows_move_and_delete() {
    let (mut s, key, _) = house();
    let w = opening(&mut s, FRONT, [13.0, 10.0], window());
    s.fit_opening_parts(&w, &frame(Panes::Four), false).unwrap();
    assert_eq!(anchors(&s, "window_frame"), um([[13.0, 10.1, 1.5]]));
    let before = state(&s);
    let depth = steps(&s);

    let w = openings(&s)[0];
    s.move_opening(&w, local(key, [17.0, 10.0, 1.8])).unwrap();
    assert_eq!(steps(&s), depth + 1);
    assert_eq!(anchors(&s, "window_frame"), um([[17.0, 10.1, 1.8]]));
    s.undo().unwrap();
    assert_eq!(state(&s), before);

    // A refused move takes nothing along.
    let w = openings(&s)[0];
    assert!(s.move_opening(&w, local(key, [25.0, 10.0, 1.5])).is_err());
    assert_eq!(state(&s), before);

    let w = openings(&s)[0];
    s.remove_opening(&w).unwrap();
    assert_eq!(steps(&s), depth + 1);
    assert!(parts(&s).is_empty());
    s.undo().unwrap();
    assert_eq!(state(&s), before);
}

/// Back to back in a thin wall: 0.45 m between the two faces, 0.05 m between
/// the two anchors.
#[test]
fn openings_on_two_sides_do_not_swap_frames() {
    let (mut s, key, _) = house_sized(10.0, 0.45);
    let spec = OpeningSpec {
        depth: 0.2,
        ..window()
    };
    for (dir, y) in [(FRONT, 10.0), (BACK, 10.45)] {
        let w = opening(&mut s, dir, [13.0, y], spec);
        s.fit_opening_parts(&w, &frame(Panes::One), false).unwrap();
    }
    assert_eq!(anchors(&s, "window_frame").len(), 2);
    let front = openings(&s)
        .into_iter()
        .find(|o| o.at.y + key.center()[1] < 10.2)
        .unwrap();
    s.remove_opening(&front).unwrap();
    assert_eq!(anchors(&s, "window_frame"), um([[13.0, 10.25, 1.5]]));
}

/// Two frames at one anchor, as with openings back to back: only the side they
/// look out of tells them apart.
#[test]
fn a_frame_looking_the_other_way_is_not_the_openings() {
    let (mut s, key, _) = house();
    let w = opening(&mut s, FRONT, [13.0, 10.0], window());
    let (place, part) = s.opening_part(&w, &frame(Panes::One)).unwrap();
    let other = PartPlace {
        outward: place.outward * -1.0,
        ..place
    };
    s.add_part(&place, &part).unwrap();
    s.add_part(&other, &part).unwrap();
    s.move_opening(&openings(&s)[0], local(key, [17.0, 10.0, 1.5]))
        .unwrap();
    let mut left: Vec<_> = parts(&s).into_iter().map(|p| (p.2, p.3)).collect();
    left.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
    near(left[0].0, [13.0, 10.1, 1.5]);
    near(left[0].1, BACK);
    near(left[1].0, [17.0, 10.1, 1.5]);
    near(left[1].1, FRONT);
    s.remove_opening(&openings(&s)[0]).unwrap();
    assert_eq!(anchors(&s, "window_frame"), um([[13.0, 10.1, 1.5]]));
}

#[test]
fn a_part_goes_only_where_its_kind_belongs() {
    let (mut s, key, o) = house();
    let before = (state(&s), steps(&s));
    let wall = hit(key, o, facing(&s, key, o, FRONT));
    let at = Point3::new(13.0, 10.0, 1.5);
    for part in [frame(Panes::One), leaf()] {
        assert_eq!(
            s.part_place(&wall, at, &part),
            Err(unsupported("error.part_kind"))
        );
    }
    assert_eq!(
        s.add_part(&PartPlace::ground(at), &canopy(1.0)),
        Err(unsupported("error.part_face"))
    );
    assert_eq!((state(&s), steps(&s)), before);
    assert!(s.wall_width(&wall).is_some_and(|w| (w - 10.0).abs() < NEAR));
    let w = opening(&mut s, FRONT, [13.0, 10.0], window());
    assert_eq!(s.wall_width(&hit(key, w.object, w.back)), None);
}

/// Every size off by just under the tolerance is still the same definition.
#[test]
fn sizes_a_rounding_apart_share_a_definition() {
    let (mut s, _, _) = house();
    let off = 0.9e-6;
    for d in [0.0, off] {
        let part = Part::Balcony {
            width: 2.4 + d,
            depth: 1.2 + d,
            slab: 0.15 + d,
            parapet_height: 1.0 + d,
            parapet_thickness: 0.1 - d,
        };
        add(&mut s, FRONT, [13.0 + 1e6 * d * 4.0, 10.0, 1.0], part);
    }
    assert_eq!((parts(&s).len(), definitions(&s)), (2, 1));
}

/// A hidden solid with the same openings, as another LOD is, does not take the
/// click on a frame.
#[test]
fn a_hidden_twin_does_not_take_the_click() {
    let (mut s, key, _) = house();
    let w = opening(&mut s, FRONT, [13.0, 10.0], window());
    s.fit_opening_parts(&w, &frame(Panes::Two), false).unwrap();
    // Reading a file back gives new ids.
    let mut p = Project::open(&s.project().save()).unwrap();
    let s = Scene::new(Project::open(&s.project().save()).unwrap());
    let ((_, first), group) = (solid(&s), buildings(&s)[0]);
    let d = p.tile_mut(key).unwrap();
    let (twin, _) = d
        .duplicate_node(
            NodeId::Object(first),
            &Transform::translation(Vec3::new(0.0, 0.0, 0.0)),
            kernel::LinkPolicy::Independent,
        )
        .unwrap();
    d.reparent_nodes(&[twin], Some(group)).unwrap();
    let members = d.group_members(group).unwrap();
    assert_eq!(
        members[0],
        NodeId::Object(first),
        "the hidden one comes first"
    );
    d.set_node_user_hidden(NodeId::Object(first), true);
    let mut s = Scene::new(p);
    let bar = s.openable_face(&north(13.0, 1.5)).expect("a frame bar");
    assert_eq!(NodeId::Object(bar.source.object), twin);
    assert!(s.opening_at(&bar).is_some());
}

#[test]
fn all_fits_the_windows_and_leaves_the_door() {
    let (mut s, _, _) = house();
    for x in [11.0, 13.0, 15.0] {
        let spec = OpeningSpec {
            width: 1.0,
            ..window()
        };
        opening(&mut s, FRONT, [x, 10.0], spec);
        opening(&mut s, BACK, [x, 18.0], spec);
    }
    let door = OpeningSpec::new(OpeningKind::Door);
    opening(&mut s, FRONT, [18.0, 10.0], door);
    let window = openings(&s)
        .into_iter()
        .find(|o| o.spec.kind == OpeningKind::Window)
        .unwrap();
    let depth = steps(&s);
    assert_eq!(
        s.fit_opening_parts(&window, &frame(Panes::Two), true),
        Ok(6)
    );
    assert_eq!(steps(&s), depth + 1);
    assert_eq!(parts(&s).len(), 6);
    assert_eq!(definitions(&s), 1);
    assert_eq!(buildings(&s).len(), 1);

    // Another frame takes the place of one.
    assert_eq!(
        s.fit_opening_parts(&window, &frame(Panes::Four), false),
        Ok(1)
    );
    assert_eq!(parts(&s).len(), 6);
    assert_eq!(definitions(&s), 2);

    let door = openings(&s)
        .into_iter()
        .find(|o| o.spec.kind == OpeningKind::Door)
        .unwrap();
    assert_eq!(
        s.fit_opening_parts(&door, &frame(Panes::One), false),
        Err(unsupported("error.part_kind"))
    );
    assert_eq!(s.fit_opening_parts(&door, &leaf(), true), Ok(1));
    assert_eq!(parts(&s).len(), 7);
    let found = parts(&s).into_iter().find(|p| p.0 == "door_leaf").unwrap();
    near(found.2, [18.0, 10.1, 1.05]);
}

#[test]
fn a_frame_is_no_deeper_than_its_opening_and_too_small_is_refused() {
    let (mut s, _, _) = house();
    let shallow = OpeningSpec {
        depth: 0.03,
        ..window()
    };
    let w = opening(&mut s, FRONT, [13.0, 10.0], shallow);
    let (place, sized) = s.opening_part(&w, &frame(Panes::One)).unwrap();
    let lines = s.ghost_lines(&place, &sized).unwrap();
    let c = 10.0;
    let far = lines
        .iter()
        .flat_map(|(a, b)| [a.y, b.y])
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), y| {
            (lo.min(y), hi.max(y))
        });
    assert!((far.0 - c).abs() <= NEAR && (far.1 - c - 0.03).abs() <= NEAR);
    // Outer box 12 edges, one pane 12.
    assert_eq!(lines.len(), 24);

    let narrow = OpeningSpec {
        width: 0.1,
        height: 0.1,
        ..window()
    };
    let n = opening(&mut s, FRONT, [17.0, 10.0], narrow);
    let before = state(&s);
    let depth = steps(&s);
    assert_eq!(
        s.fit_opening_parts(&n, &frame(Panes::One), true),
        Err(unsupported("error.part_small"))
    );
    assert_eq!((state(&s), steps(&s)), (before, depth));
}

#[test]
fn columns_and_refusals() {
    let (mut s, key, o) = house();
    let top = facing(&s, key, o, UP);
    let front = facing(&s, key, o, FRONT);
    let aim = Point3::new(12.0, 12.0, 3.2);
    for (face, part) in [(front, column()), (top, canopy(1.0))] {
        assert_eq!(
            s.part_place(&hit(key, o, face), aim, &part),
            Err(unsupported("error.part_face"))
        );
    }
    let ground = PartPlace::ground(Point3::new(30.0, 30.0, 0.0));
    let depth = steps(&s);
    s.add_part(&ground, &column()).unwrap();
    assert_eq!(steps(&s), depth + 1);
    assert!(buildings(&s).is_empty());
    near(parts(&s)[0].2, [30.0, 30.0, 0.0]);

    let on_top = s.part_place(&hit(key, o, top), aim, &column()).unwrap();
    s.add_part(&on_top, &column()).unwrap();
    near(parts(&s)[0].2, [12.0, 12.0, 3.0]);
    assert_eq!(buildings(&s).len(), 1);
    assert_eq!(definitions(&s), 1);

    let before = state(&s);
    let depth = steps(&s);
    let bad = PartPlace {
        at: Point3::new(f64::NAN, 0.0, 0.0),
        ..ground
    };
    assert_eq!(
        s.add_part(&bad, &column()),
        Err(unsupported("error.part_face"))
    );
    assert!(s.add_part(&ground, &canopy(f64::INFINITY)).is_err());
    let stale = PartPlace {
        object: Some(ObjectId::default()),
        ..on_top
    };
    assert!(s.add_part(&stale, &canopy(1.0)).is_err());
    assert_eq!((state(&s), steps(&s)), (before, depth));

    // A cornice sits in the middle of its wall, wherever it was aimed.
    let (s2, key, o) = house();
    let face = facing(&s2, key, o, FRONT);
    let width = s2.wall_width(&hit(key, o, face)).unwrap();
    assert!((width - 10.0).abs() <= NEAR);
    let cornice = Part::Cornice {
        width,
        depth: 0.2,
        height: 0.3,
    };
    let at = place(&s2, FRONT, [11.0, 10.0, 3.0], &cornice).at;
    let c = key.center();
    near([at.x + c[0], at.y + c[1], at.z + c[2]], [15.0, 10.0, 3.0]);
}

#[test]
fn the_solid_alone_leaves_the_parts_and_the_group_takes_all() {
    let (mut s, key, o) = house();
    add(&mut s, FRONT, [13.0, 10.0, 2.0], canopy(1.0));
    let group = buildings(&s)[0];
    s.delete_nodes(key, &[NodeId::Group(group)]).unwrap();
    assert!(parts(&s).is_empty());
    assert!(doc(&s, key).visible_object_ids().is_empty());
    s.undo().unwrap();
    s.enter(key, NodeId::Group(group)).unwrap();
    s.delete_nodes(key, &[NodeId::Object(o)]).unwrap();
    s.leave().unwrap();
    assert_eq!(parts(&s).len(), 1);
}

#[test]
fn a_copied_building_is_a_building_with_its_own_parts() {
    let (mut s, key, _) = house();
    let w = opening(&mut s, FRONT, [13.0, 10.0], window());
    s.fit_opening_parts(&w, &frame(Panes::One), false).unwrap();
    let group = buildings(&s)[0];
    s.copy(
        &Movable::Node {
            tile: key,
            node: NodeId::Group(group),
        },
        &Transform::translation(Vec3::new(20.0, 0.0, 0.0)),
        NonZeroU32::MIN,
    )
    .unwrap();
    assert_eq!(buildings(&s).len(), 2);
    let mut want = um([[13.0, 10.1, 1.5]]);
    want.extend(um([[33.0, 10.1, 1.5]]));
    assert_eq!(anchors(&s, "window_frame"), want);
}

const APERTURE: f64 = 0.01;

/// The middle of the back of every opening, on a 1 um grid.
fn backs(s: &Scene) -> Vec<[i64; 3]> {
    let mut out: Vec<[i64; 3]> = openings(s)
        .iter()
        .flat_map(|w| {
            let c = w.tile.center();
            um([[w.at.x + c[0], w.at.y + c[1] + w.spec.depth, w.at.z + c[2]]])
        })
        .collect();
    out.sort_unstable();
    out
}

/// Looking north at (x, z), from in front of the house.
fn north(x: f64, z: f64) -> PickRay {
    PickRay {
        origin: Point3::new(x, 0.0, z),
        direction: Vec3::new(0.0, 1.0, 0.0),
    }
}

#[test]
fn the_tools_see_through_a_building() {
    let (mut s, key, _) = house();
    add(&mut s, BACK, [15.0, 18.0, 2.0], canopy(1.0));
    let group = buildings(&s)[0];

    let mut tool = Tool::window(APERTURE);
    tool.handle(&mut s, Input::Click(north(13.0, 1.5))).unwrap();
    assert_eq!(openings(&s).len(), 1);
    let w = openings(&s)[0];
    s.fit_opening_parts(&w, &frame(Panes::One), false).unwrap();

    let mut select = Tool::select(APERTURE);
    // On the back of the recess, through the glass, and on a bar of the frame.
    for x in [13.2, 12.43] {
        select.handle(&mut s, Input::Click(north(x, 1.5))).unwrap();
        let picked = select.selected_opening().expect("the window");
        assert!((picked.at.x + key.center()[0] - 13.0).abs() <= NEAR);
        assert!(select.picked_nodes().is_none());
    }
    select
        .handle(&mut s, Input::Click(north(17.0, 1.5)))
        .unwrap();
    assert!(select.selected_opening().is_none());
    assert_eq!(
        select.picked_nodes().map(|n| n.1),
        Some(vec![NodeId::Group(group)])
    );
    // Push/Pull and the rest still take it as closed.
    assert!(s.editable_face(&north(17.0, 1.5)).is_none());
    assert!(s.openable_face(&north(17.0, 1.5)).is_some());
}

#[test]
fn copying_an_opening_copies_its_frame() {
    let (mut s, _, _) = house();
    let w = opening(&mut s, FRONT, [12.0, 10.0], window());
    s.fit_opening_parts(&w, &frame(Panes::Two), false).unwrap();
    let mut select = Tool::select(APERTURE);
    select
        .handle(&mut s, Input::Click(north(12.0, 1.5)))
        .unwrap();
    let mut mv = Tool::move_tool(APERTURE);
    mv.carry_opening(&s, select.selected_opening());
    mv.handle(&mut s, Input::ToggleCopy).unwrap();
    let depth = steps(&s);
    mv.handle(&mut s, Input::Click(north(12.0, 1.5))).unwrap();
    mv.handle(&mut s, Input::Click(north(14.0, 1.5))).unwrap();
    assert_eq!(steps(&s), depth + 1);
    let frames = anchors(&s, "window_frame");
    assert_eq!(frames.len(), 2);
    assert_eq!(frames, backs(&s));
    // An array replaces the one copy, frames and all, in the same step.
    mv.handle(&mut s, Input::Typed("3x".into())).unwrap();
    assert_eq!(steps(&s), depth + 1);
    let frames = anchors(&s, "window_frame");
    assert_eq!(frames.len(), 4);
    assert_eq!(frames, backs(&s));
    assert_eq!(definitions(&s), 1);
    s.undo().unwrap();
    assert_eq!(anchors(&s, "window_frame"), um([[12.0, 10.1, 1.5]]));
}

#[derive(Debug, Clone)]
enum Act {
    Add(u8),
    Move(u8, u8),
    Remove(u8),
    Fit(u8, bool),
    Part(u8),
    Undo,
    Redo,
}

fn act() -> impl Strategy<Value = Act> {
    prop_oneof![
        (0..8u8).prop_map(Act::Add),
        (0..8u8, 0..8u8).prop_map(|(a, b)| Act::Move(a, b)),
        (0..8u8).prop_map(Act::Remove),
        (0..8u8, any::<bool>()).prop_map(|(a, all)| Act::Fit(a, all)),
        (0..8u8).prop_map(Act::Part),
        Just(Act::Undo),
        Just(Act::Redo),
    ]
}

/// Slot `k` of the front wall.
fn slot(k: u8) -> [f64; 2] {
    [10.8 + 1.2 * f64::from(k), 10.0]
}

fn run(s: &mut Scene, act: &Act) -> Result<(), EditError> {
    let (key, o) = solid(s);
    let pick = |s: &Scene, k: u8| {
        let all = openings(s);
        (!all.is_empty()).then(|| all[usize::from(k) % all.len()])
    };
    match act {
        Act::Add(k) => {
            let spec = OpeningSpec {
                width: 0.8,
                ..window()
            };
            let wall = facing(s, key, o, FRONT);
            let [x, y] = slot(*k);
            s.add_opening(key, o, wall, local(key, [x, y, 0.0]), spec)
                .map(|_| ())
        }
        Act::Move(a, b) => match pick(s, *a) {
            Some(w) => {
                let [x, y] = slot(*b);
                s.move_opening(&w, local(key, [x, y, 1.5])).map(|_| ())
            }
            None => Ok(()),
        },
        Act::Remove(k) => pick(s, *k).map_or(Ok(()), |w| s.remove_opening(&w)),
        Act::Fit(k, all) => pick(s, *k).map_or(Ok(()), |w| {
            s.fit_opening_parts(&w, &frame(Panes::One), *all)
                .map(|_| ())
        }),
        Act::Part(k) => {
            let wall = facing(s, key, o, FRONT);
            let [x, y] = slot(*k);
            let part = canopy(0.5);
            let place = s.part_place(&hit(key, o, wall), Point3::new(x, y, 2.6), &part)?;
            s.add_part(&place, &part).map(|_| ())
        }
        Act::Undo | Act::Redo => unreachable!("handled by the caller"),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn replayed(acts in prop::collection::vec(act(), 1..24)) {
        let (mut s, _, _) = house();
        let mut states = vec![state(&s)];
        let mut at = 0;
        for act in &acts {
            match act {
                Act::Undo if at > 0 => {
                    s.undo().unwrap();
                    at -= 1;
                }
                Act::Redo if at + 1 < states.len() => {
                    s.redo().unwrap();
                    at += 1;
                }
                Act::Undo | Act::Redo => {}
                edit => {
                    let depth = steps(&s);
                    let done = run(&mut s, edit);
                    if done.is_err() {
                        prop_assert_eq!(steps(&s), depth);
                    } else if steps(&s) > depth {
                        prop_assert_eq!(steps(&s), depth + 1);
                        states.truncate(at + 1);
                        states.push(state(&s));
                        at += 1;
                    }
                }
            }
            prop_assert_eq!(&state(&s), &states[at], "after {:?}", act);
            // Every frame sits in an opening.
            let frames = anchors(&s, "window_frame");
            let backs = backs(&s);
            for f in &frames {
                prop_assert!(
                    backs.iter().any(|b| (0..3).all(|k| (b[k] - f[k]).abs() <= 2)),
                    "a frame at {f:?} is in no opening of {backs:?}"
                );
            }
        }
    }
}
