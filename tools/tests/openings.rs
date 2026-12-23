//! Windows and doors through `Scene`.

use std::collections::BTreeMap;

use inference::{ElementRef, SnapSource};
use kernel::{
    AttrTarget, AttrValue, EntityRef, FaceId, NodeId, ObjectId, Plane, Point3, Rgba8,
    SketchCurveKind, Transform, Vec3, WatertightState,
};
use proptest::prelude::*;
use wangungis_i18n::t;
use wangungis_lod::Surface;
use wangungis_scene::project::{Project, TileKey};
use wangungis_scene::{NS, ProjectOrigin};
use wangungis_tools::{
    EditError, FaceHit, OpeningKind, OpeningRef, OpeningSpec, Paint, PartKind, PartOwner, PartRef,
    Prism, RoofKind, Scene,
};

/// Volume tolerance (m3).
const TOL: f64 = 1e-6;

fn scene() -> Scene {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.123, 9_150_000.456, 12.5],
    };
    Scene::new(Project::new(Some(origin)).unwrap())
}

fn solids(s: &Scene) -> Vec<(TileKey, ObjectId)> {
    s.project()
        .tiles
        .iter()
        .flat_map(|(k, d)| d.visible_object_ids().into_iter().map(move |o| (*k, o)))
        .collect()
}

/// A 10 x 8 x 3 house with its low corner at (10, 10, 0).
fn house() -> (Scene, TileKey, ObjectId) {
    let mut s = scene();
    s.add_footprints(&[Prism {
        outer: vec![[10.0, 10.0], [20.0, 10.0], [20.0, 18.0], [10.0, 18.0]],
        holes: vec![],
        height: 3.0,
        attrs: vec![("class".into(), AttrValue::Text("Building".into()))],
    }])
    .unwrap();
    let (key, o) = solids(&s)[0];
    (s, key, o)
}

/// Project-local to tile-local.
fn local(key: TileKey, p: [f64; 3]) -> Point3 {
    let c = key.center();
    Point3::new(p[0] - c[0], p[1] - c[1], p[2] - c[2])
}

fn object(s: &Scene, key: TileKey, o: ObjectId) -> &kernel::Object {
    s.project().tiles[&key].object(o).unwrap()
}

type Ring = Vec<Point3>;

fn rings(object: &kernel::Object, face: FaceId) -> Vec<Ring> {
    let f = &object.faces()[face];
    std::iter::once(f.outer_loop)
        .chain(f.inner_loops.iter().copied())
        .map(|l| object.loop_positions(l).collect())
        .collect()
}

fn facing(s: &Scene, key: TileKey, o: ObjectId, dir: [f64; 3]) -> FaceId {
    outermost(s, key, o, dir).unwrap()
}

/// The outermost face looking along `dir`: a wall, not a recess in it.
fn outermost(s: &Scene, key: TileKey, o: ObjectId, dir: [f64; 3]) -> Option<FaceId> {
    let object = object(s, key, o);
    let dir = Vec3::new(dir[0], dir[1], dir[2]).normalized().unwrap();
    let out = |f: FaceId| (rings(object, f)[0][0] - Point3::ORIGIN).dot(dir);
    object
        .faces()
        .iter()
        .filter(|(_, f)| f.plane.normal().dot(dir) > 0.999)
        .map(|(id, _)| id)
        .max_by(|a, b| out(*a).total_cmp(&out(*b)))
}

const FRONT: [f64; 3] = [0.0, -1.0, 0.0];
const BACK: [f64; 3] = [0.0, 1.0, 0.0];
const RIGHT: [f64; 3] = [1.0, 0.0, 0.0];

fn window() -> OpeningSpec {
    OpeningSpec::new(OpeningKind::Window)
}

fn door() -> OpeningSpec {
    OpeningSpec::new(OpeningKind::Door)
}

/// Adds to the front wall (y = 10) of the only solid, centred on `x`.
fn front(s: &mut Scene, x: f64, spec: OpeningSpec) -> OpeningRef {
    let (key, o) = solids(s)[0];
    let wall = facing(s, key, o, FRONT);
    s.add_opening(key, o, wall, local(key, [x, 10.0, 0.0]), spec)
        .unwrap()
}

fn hit_on(tile: TileKey, object: ObjectId, face: FaceId) -> FaceHit {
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

/// Every opening of every visible solid.
fn openings(s: &Scene) -> Vec<OpeningRef> {
    let mut out = Vec::new();
    for (key, o) in solids(s) {
        for face in object(s, key, o).faces().keys() {
            out.extend(s.opening_at(&hit_on(key, o, face)));
        }
    }
    out
}

/// By the area vectors of all rings; holes run the other way and subtract.
fn volume(object: &kernel::Object) -> f64 {
    let mut six = 0.0;
    for face in object.faces().keys() {
        for ring in rings(object, face) {
            for k in 1..ring.len() - 1 {
                let [a, b, c] = [ring[0], ring[k], ring[k + 1]].map(|p| p - Point3::ORIGIN);
                six += a.dot(b.cross(c));
            }
        }
    }
    six / 6.0
}

/// The faces as `val3d` takes them, on a 1 um grid.
fn assert_solid(s: &Scene, key: TileKey, o: ObjectId) {
    let object = object(s, key, o);
    assert_eq!(object.watertight(), WatertightState::Watertight);
    let grid = |p: Point3| [p.x, p.y, p.z].map(|c| (c * 1e6).round() as i64);
    let faces: Vec<Vec<Vec<[i64; 3]>>> = object
        .faces()
        .keys()
        .map(|f| {
            rings(object, f)
                .into_iter()
                .map(|r| r.into_iter().map(grid).collect())
                .collect()
        })
        .collect();
    let issues = wangungis_io::check(&faces, 1e-6).unwrap();
    assert!(issues.is_empty(), "{issues:?}");
}

fn assert_volume(s: &Scene, want: f64) {
    let (key, o) = solids(s)[0];
    let got = volume(object(s, key, o));
    assert!((got - want).abs() <= TOL, "volume {got}, wanted {want}");
}

/// Name and color of the material of each face, sorted by the face's corners.
/// The palette itself is left out: Hew does not undo additions to it.
fn looks(s: &Scene) -> BTreeMap<Vec<[i64; 3]>, Option<(String, Rgba8)>> {
    let mut out = BTreeMap::new();
    for (key, o) in solids(s) {
        let doc = &s.project().tiles[&key];
        for face in object(s, key, o).faces().keys() {
            let mut corners: Vec<[i64; 3]> = rings(object(s, key, o), face)
                .into_iter()
                .flatten()
                .map(|p| [p.x, p.y, p.z].map(|c| (c * 1e6).round() as i64))
                .collect();
            corners.sort_unstable();
            let material = doc
                .face_material(o, face)
                .and_then(|m| doc.material(m))
                .map(|m| (m.name.clone(), m.color));
            out.insert(corners, material);
        }
    }
    out
}

/// Geometry, paint, names, tags and attributes of every visible solid.
fn state(s: &Scene) -> String {
    let mut out = format!("{:?}", looks(s));
    for (key, o) in solids(s) {
        let doc = &s.project().tiles[&key];
        out += &format!(
            "{:?}{:?}{:?}",
            doc.object_name(o),
            doc.node_tags(NodeId::Object(o)),
            doc.attr_get(&AttrTarget::Entity(EntityRef::Object(o)))
                .ok()
                .flatten()
        );
    }
    out
}

/// Refused: the same project bytes, and the redo stack as it was.
fn refused<T: std::fmt::Debug>(
    s: &mut Scene,
    edit: impl FnOnce(&mut Scene) -> Result<T, EditError>,
) -> EditError {
    let can_redo = s.can_redo();
    let before = s.project().save();
    let err = edit(s).unwrap_err();
    assert_eq!(s.project().save(), before, "{err:?} changed the project");
    assert_eq!(s.can_redo(), can_redo, "{err:?} changed the redo stack");
    err
}

/// Leaves something on the redo stack.
fn with_redo(s: &mut Scene) {
    s.add_footprints(&[Prism {
        outer: vec![[40.0, 40.0], [41.0, 40.0], [41.0, 41.0]],
        holes: vec![],
        height: 1.0,
        attrs: vec![],
    }])
    .unwrap();
    s.undo().unwrap();
}

fn unsupported(key: &'static str) -> EditError {
    EditError::Unsupported(key)
}

#[test]
fn a_house_with_four_windows_and_a_door() {
    let (mut s, ..) = house();
    let first = front(&mut s, 12.0, door());
    assert_eq!(first.spec.sill, 0.0);
    assert_eq!(first.spec.color, None);
    front(&mut s, 15.0, window());
    front(&mut s, 18.0, window());
    let (key, o) = solids(&s)[0];
    let wall = facing(&s, key, o, BACK);
    let third = s
        .add_opening(key, o, wall, local(key, [13.0, 18.0, 2.9]), window())
        .unwrap();
    let fourth = s
        .add_opening(
            key,
            third.object,
            third.wall,
            local(key, [17.0, 18.0, -4.0]),
            window(),
        )
        .unwrap();
    let want = local(key, [17.0, 18.0, 1.5]);
    assert!((fourth.at - want).length() < 1e-9, "{:?}", fourth.at);

    let (key, o) = solids(&s)[0];
    assert_eq!(solids(&s).len(), 1);
    assert_solid(&s, key, o);
    assert_volume(&s, 240.0 - 4.0 * 1.2 * 1.2 * 0.1 - 0.9 * 2.1 * 0.1);
    assert_eq!(openings(&s).len(), 5);

    while let Some(next) = openings(&s).first().copied() {
        s.remove_opening(&next).unwrap();
    }
    let (key, o) = solids(&s)[0];
    assert_eq!(object(&s, key, o).faces().len(), 6);
    assert_solid(&s, key, o);
    assert_volume(&s, 240.0);
}

#[test]
fn one_undo_per_opening() {
    let (mut s, key, _) = house();
    let mut states = vec![state(&s)];
    let added = front(&mut s, 15.0, window());
    states.push(state(&s));
    let moved = s
        .move_opening(&added, local(key, [17.0, 10.0, 1.6]))
        .unwrap();
    states.push(state(&s));
    s.remove_opening(&moved).unwrap();
    states.push(state(&s));

    for want in states.iter().rev().skip(1) {
        s.undo().unwrap();
        assert_eq!(&state(&s), want, "undo");
    }
    for want in &states[1..] {
        s.redo().unwrap();
        assert_eq!(&state(&s), want, "redo");
    }
}

#[test]
fn a_move_to_where_it_is_is_no_step() {
    let (mut s, ..) = house();
    let added = front(&mut s, 15.0, window());
    with_redo(&mut s);
    let before = s.project().save();
    assert_eq!(s.move_opening(&added, added.at).unwrap(), added);
    // Off the wall, as a point picked on the back of the recess is.
    let behind = added.at + Vec3::new(0.0, 0.1, 0.0);
    assert_eq!(s.move_opening(&added, behind).unwrap(), added);
    assert_eq!(s.project().save(), before);
    assert!(s.can_redo());
}

#[test]
fn looks_and_attributes_survive() {
    let (mut s, key, o) = house();
    s.apply_roof(key, o, RoofKind::Gable, 2.0, 0.0).unwrap();
    let (key, o) = solids(&s)[0];
    let red = Paint {
        texture: None,
        name: "red".into(),
        color: Rgba8::rgb(200, 0, 0),
    };
    let wall = facing(&s, key, o, FRONT);
    s.paint(key, hit_on(key, o, wall).source, Some(&red))
        .unwrap();
    s.rename_node(key, NodeId::Object(o), "Rumah").unwrap();
    s.tag_nodes(key, &[NodeId::Object(o)], "Gedung").unwrap();
    let attrs = |s: &Scene| {
        let (key, o) = solids(s)[0];
        let doc = &s.project().tiles[&key];
        (
            doc.object_name(o).map(str::to_owned),
            doc.node_tags(NodeId::Object(o)).to_vec(),
            doc.attr_get(&AttrTarget::Entity(EntityRef::Object(o)))
                .unwrap()
                .cloned()
                .unwrap(),
        )
    };
    let before = attrs(&s);
    assert!(before.2[NS].contains_key("roof"));

    let first = front(&mut s, 12.0, door());
    let blue = Rgba8::rgb(0, 0, 200);
    let second = front(
        &mut s,
        16.0,
        OpeningSpec {
            color: Some(blue),
            ..window()
        },
    );
    assert_eq!(second.spec.color, Some(blue));
    assert_eq!(attrs(&s), before);

    let painted = |s: &Scene, name: &str, color: Rgba8| {
        looks(s)
            .values()
            .filter(|m| m.as_ref() == Some(&(name.to_owned(), color)))
            .count()
    };
    let wall_name = Surface::Wall.label().unwrap();
    // Three sides of the door, four of the window.
    assert_eq!(painted(&s, wall_name, red.color), 7);
    assert_eq!(painted(&s, "red", red.color), 1);
    assert_eq!(painted(&s, "wangungis:window", blue), 1);
    assert_eq!(
        painted(&s, "wangungis:door", Rgba8::rgb(0x8b, 0x5e, 0x3c)),
        1
    );
    assert!(openings(&s).iter().any(|r| r.spec.kind == first.spec.kind));

    // A side painted by hand keeps its colour when the window moves, and the
    // back keeps its own.
    let (key, o) = solids(&s)[0];
    let green = Paint {
        texture: None,
        name: "green".into(),
        color: Rgba8::rgb(0, 200, 0),
    };
    let window = openings(&s)
        .into_iter()
        .find(|r| r.spec.kind == OpeningKind::Window)
        .unwrap();
    let top = object(&s, key, o)
        .faces()
        .iter()
        .find(|(id, f)| {
            f.plane.normal().z < -0.999
                && (rings(object(&s, key, o), *id)[0][0].z - 2.1).abs() < 1e-6
                && rings(object(&s, key, o), *id)[0]
                    .iter()
                    .all(|p| (p.x - window.at.x).abs() < 0.7)
        })
        .unwrap()
        .0;
    s.paint(key, hit_on(key, o, top).source, Some(&green))
        .unwrap();
    s.move_opening(&window, local(key, [17.0, 10.0, 1.5]))
        .unwrap();
    assert_eq!(painted(&s, wall_name, green.color), 4);
    assert_eq!(painted(&s, "wangungis:window", blue), 1);
    assert_eq!(painted(&s, wall_name, red.color), 3);
    assert_eq!(painted(&s, "red", red.color), 1);
    assert_eq!(attrs(&s), before);
}

fn kinds(s: &Scene) -> Vec<OpeningKind> {
    let mut k: Vec<_> = openings(s).iter().map(|r| r.spec.kind).collect();
    k.sort_by_key(|k| *k == OpeningKind::Door);
    k
}

#[test]
fn labels_survive() {
    let (mut s, key, _) = house();
    front(&mut s, 12.0, door());
    front(&mut s, 16.0, window());
    let both = vec![OpeningKind::Window, OpeningKind::Door];
    assert_eq!(kinds(&s), both);

    let apply = |s: &mut Scene, t: Transform| {
        let (key, o) = solids(s)[0];
        s.transform_nodes(key, &[NodeId::Object(o)], &t).unwrap();
        assert_eq!(kinds(s), both);
    };
    apply(&mut s, Transform::translation(Vec3::new(3.0, 1.0, 0.5)));
    let turn = |angle: f64| Transform::rotation(Vec3::new(0.0, 0.0, 1.0), angle).unwrap();
    apply(&mut s, turn(0.7));
    // Stretched along the normal of the turned front wall: still square.
    let stretch = Transform::scale(Vec3::new(1.0, 2.0, 1.5));
    apply(&mut s, turn(-0.7).then(&stretch).then(&turn(0.7)));

    let (_, o) = solids(&s)[0];
    s.copy(
        &wangungis_tools::Movable::Node {
            tile: key,
            node: NodeId::Object(o),
        },
        &Transform::translation(Vec3::new(30.0, 0.0, 0.0)),
        std::num::NonZeroU32::new(1).unwrap(),
    )
    .unwrap();
    assert_eq!(openings(&s).len(), 4);

    let nodes: Vec<_> = solids(&s).iter().map(|(_, o)| NodeId::Object(*o)).collect();
    let group = s.group(key, &nodes[..1]).unwrap();
    assert_eq!(openings(&s).len(), 4);
    let component = s.make_component(key, &nodes[1..]).unwrap();
    let saved = s.project().save();
    let mut loaded = Scene::new(Project::open(&saved).unwrap());
    for s in [&mut s, &mut loaded] {
        // Closed, the component's openings belong to no solid of their own.
        assert_eq!(openings(s).len(), 2, "group");
        s.enter(key, component).unwrap();
        assert_eq!(openings(s).len(), 4, "component");
        s.leave().unwrap();
        s.enter(key, group).unwrap();
        assert_eq!(openings(s).len(), 2, "open group");
        s.leave().unwrap();
    }
}

#[test]
fn a_tilted_recess_is_no_opening() {
    let (mut s, key, _) = house();
    let added = front(&mut s, 15.0, window());
    tilt(&mut s, &added);
    assert!(openings(&s).is_empty());
    let (key2, o) = solids(&s)[0];
    assert_eq!(key, key2);
    assert_solid(&s, key, o);
}

/// Pushes the lower edge of the back of `r` deeper.
fn tilt(s: &mut Scene, r: &OpeningRef) {
    let low = rings(object(s, r.tile, r.object), r.back)[0]
        .iter()
        .fold(f64::INFINITY, |z, p| z.min(p.z));
    let points: Vec<Point3> = rings(object(s, r.tile, r.object), r.back)[0]
        .iter()
        .copied()
        .filter(|p| (p.z - low).abs() < 1e-6)
        .collect();
    assert_eq!(points.len(), 2);
    s.move_part(
        &PartRef {
            tile: r.tile,
            owner: PartOwner::Solid(r.object),
            kind: PartKind::Edge,
            points,
        },
        Vec3::new(0.0, 0.05, 0.0),
    )
    .unwrap();
}

#[test]
fn inside_an_open_group() {
    let (mut s, key, o) = house();
    let group = s.group(key, &[NodeId::Object(o)]).unwrap();
    s.enter(key, group).unwrap();
    let added = front(&mut s, 15.0, window());
    let moved = s
        .move_opening(&added, local(key, [16.0, 10.0, 1.5]))
        .unwrap();
    let member = |s: &Scene, o: ObjectId| {
        s.project().tiles[&key]
            .node_parent(NodeId::Object(o))
            .map(NodeId::Group)
            == Some(group)
    };
    s.leave().unwrap();
    assert!(member(&s, moved.object), "still a member");
    s.enter(key, group).unwrap();
    let again = openings(&s)[0];
    s.remove_opening(&again).unwrap();
    s.leave().unwrap();
    let o = solids(&s)[0].1;
    assert!(member(&s, o));
    assert_volume(&s, 240.0);
}

#[test]
fn inside_an_open_component() {
    let (mut s, key, _) = house();
    front(&mut s, 15.0, window());
    let o = solids(&s)[0].1;
    let component = s.make_component(key, &[NodeId::Object(o)]).unwrap();
    s.enter(key, component).unwrap();
    let found = openings(&s)[0];
    let want = unsupported("error.opening_in_component");
    assert_eq!(refused(&mut s, |s| s.remove_opening(&found)), want);
    let at = local(key, [12.0, 10.0, 1.5]);
    assert_eq!(refused(&mut s, |s| s.move_opening(&found, at)), want);
    let wall = facing(&s, key, found.object, FRONT);
    let add = refused(&mut s, |s| {
        s.add_opening(key, found.object, wall, at, window())
    });
    assert_eq!(add, want);
}

#[test]
fn a_changed_opening_is_refused() {
    let (mut s, key, _) = house();
    let added = front(&mut s, 15.0, window());
    tilt(&mut s, &added);
    with_redo(&mut s);
    assert!(openings(&s).is_empty());
    let want = unsupported("error.opening_changed");
    let at = local(key, [12.0, 10.0, 1.5]);

    // The new solid and its new faces: the back is still labelled.
    let (_, o) = solids(&s)[0];
    let doc = &s.project().tiles[&key];
    let back = object(&s, key, o)
        .faces()
        .keys()
        .find(|f| {
            doc.face_material(o, *f)
                .and_then(|m| doc.material(m))
                .is_some_and(|m| m.name == "wangungis:window")
        })
        .unwrap();
    assert_eq!(s.opening_at(&hit_on(key, o, back)), None);
    let fresh = OpeningRef {
        object: o,
        back,
        wall: facing(&s, key, o, FRONT),
        ..added
    };
    assert_eq!(refused(&mut s, |s| s.remove_opening(&fresh)), want);
    assert_eq!(refused(&mut s, |s| s.move_opening(&fresh, at)), want);

    // The ref from before the edit: its solid is gone.
    assert_eq!(refused(&mut s, |s| s.remove_opening(&added)), want);
    assert_eq!(refused(&mut s, |s| s.move_opening(&added, at)), want);
}

#[test]
fn a_recess_without_a_label_is_no_opening() {
    let (mut s, key, _) = house();
    let added = front(&mut s, 15.0, window());
    let source = hit_on(key, added.object, added.back).source;
    // Painting keeps the label.
    let red = Paint {
        texture: None,
        name: "red".into(),
        color: Rgba8::rgb(200, 0, 0),
    };
    s.paint(key, source, Some(&red)).unwrap();
    let painted = openings(&s)[0];
    assert_eq!(painted.spec.color, Some(red.color));
    assert_eq!(s.opening_at(&hit_on(key, added.object, added.wall)), None);

    // The same shape, cut by hand with a box.
    let mut s = house().0;
    s.add_footprints(&[Prism {
        outer: vec![[14.0, 9.0], [16.0, 9.0], [16.0, 10.1], [14.0, 10.1]],
        holes: vec![],
        height: 1.0,
        attrs: vec![],
    }])
    .unwrap();
    let all = solids(&s);
    let up = Transform::translation(Vec3::new(0.0, 0.0, 1.0));
    s.transform_nodes(key, &[NodeId::Object(all[1].1)], &up)
        .unwrap();
    let o = s
        .boolean(all[0], all[1], wangungis_tools::BooleanOp::Subtract)
        .unwrap();
    let back = facing_at(&s, key, o, FRONT, 10.1);
    assert_eq!(s.opening_at(&hit_on(key, o, back)), None);
    // Labelled, it is one: only the label was missing.
    let glass = Paint {
        texture: None,
        name: "wangungis:window".into(),
        color: Rgba8::rgb(0, 0, 200),
    };
    s.paint(key, hit_on(key, o, back).source, Some(&glass))
        .unwrap();
    assert!(s.opening_at(&hit_on(key, o, back)).is_some());
}

#[test]
fn an_opening_hosts_no_other() {
    let (mut s, key, _) = house();
    let big = OpeningSpec {
        width: 3.0,
        height: 2.0,
        sill: 0.5,
        depth: 0.5,
        ..window()
    };
    let added = front(&mut s, 15.0, big);
    let small = OpeningSpec {
        width: 0.2,
        height: 0.2,
        sill: 0.5,
        ..window()
    };
    let side = {
        let object = object(&s, key, added.object);
        let mut faces = object.faces().iter();
        let side = faces.find(|(id, f)| {
            f.plane.normal().x > 0.999
                && rings(object, *id)[0]
                    .iter()
                    .all(|p| (p.x - added.at.x).abs() < 2.0)
        });
        side.unwrap().0
    };
    for (face, at) in [(added.back, [15.0, 10.5, 0.0]), (side, [13.5, 10.25, 0.0])] {
        let err = refused(&mut s, |s| {
            s.add_opening(key, added.object, face, local(key, at), small)
        });
        assert_eq!(err, unsupported("error.opening_wall"));
    }
}

#[test]
fn a_hit_through_a_component_is_no_opening() {
    let (mut s, key, _) = house();
    let added = front(&mut s, 15.0, window());
    let mut hit = hit_on(key, added.object, added.back);
    assert!(s.opening_at(&hit).is_some());
    hit.source.instance = Some(kernel::InstanceId::default());
    assert_eq!(s.opening_at(&hit), None);
}

#[test]
fn a_curved_wall_is_refused() {
    let mut s = scene();
    let key = TileKey::of([20.0, 20.0]);
    let ground =
        Plane::from_point_normal(Point3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0)).unwrap();
    let ring: Vec<Point3> = (0..12)
        .map(|k| {
            let a = f64::from(k) * std::f64::consts::TAU / 12.0;
            Point3::new(20.0 + 6.0 * a.cos(), 20.0 + 6.0 * a.sin(), 0.0)
        })
        .collect();
    let drawn = s
        .draw_curve(
            key,
            ground,
            &ring,
            true,
            Point3::new(20.0, 20.0, 0.0),
            SketchCurveKind::Circle,
        )
        .unwrap();
    let sketch = drawn.sketch.unwrap();
    let region = s.project().tiles[&key].extrudable_regions(sketch).unwrap()[0];
    s.extrude(key, sketch, region, 3.0).unwrap();
    let (key, o) = solids(&s)[0];
    let (wall, f) = object(&s, key, o)
        .faces()
        .iter()
        .find(|(_, f)| f.plane.normal().z.abs() < 1e-6)
        .unwrap();
    let surface = f.surface;
    assert!(surface.is_some(), "the test needs a curved wall");
    let at = rings(object(&s, key, o), wall)[0]
        .iter()
        .fold(Point3::ORIGIN, |sum, p| sum + (*p - Point3::ORIGIN) * 0.25);
    let small = OpeningSpec {
        width: 0.5,
        height: 0.5,
        ..window()
    };
    let err = refused(&mut s, |s| s.add_opening(key, o, wall, at, small));
    assert_eq!(err, unsupported("error.opening_wall"));
    assert_eq!(object(&s, key, o).faces()[wall].surface, surface);
}

#[test]
fn a_door_slides_on_a_raised_wall() {
    for base in [0.2, 0.3] {
        let (mut s, key, o) = house();
        let up = Transform::translation(Vec3::new(0.0, 0.0, base));
        s.transform_nodes(key, &[NodeId::Object(o)], &up).unwrap();
        let added = front(&mut s, 13.0, door());
        let moved = s
            .move_opening(&added, added.at + Vec3::new(1.0, 0.0, 0.0))
            .unwrap_or_else(|e| panic!("base {base}: {e:?}"));
        assert_eq!(moved.spec.sill, 0.0, "base {base}");
        // A notch: the wall has no hole.
        assert_eq!(rings(object(&s, key, moved.object), moved.wall).len(), 1);
        let (key, o) = solids(&s)[0];
        assert_solid(&s, key, o);
        assert_volume(&s, 240.0 - 0.9 * 2.1 * 0.1);
    }
}

#[test]
fn refusals_change_nothing() {
    let (mut s, key, _) = house();
    let added = front(&mut s, 15.0, window());
    with_redo(&mut s);
    let (_, o) = solids(&s)[0];
    let wall = added.wall;
    let at = |x: f64, z: f64| local(key, [x, 10.0, z]);
    let mut add = |wall: FaceId, at: Point3, spec: OpeningSpec| {
        refused(&mut s, |s| s.add_opening(key, o, wall, at, spec))
    };
    let w = window();
    // TooSmall, and what is not finite.
    for spec in [
        OpeningSpec { width: 0.001, ..w },
        OpeningSpec { height: -1.0, ..w },
        OpeningSpec { depth: 0.0, ..w },
        OpeningSpec {
            width: f64::NAN,
            ..w
        },
        OpeningSpec {
            sill: f64::NAN,
            ..w
        },
        OpeningSpec {
            depth: f64::INFINITY,
            ..w
        },
    ] {
        let err = add(wall, at(12.0, 0.0), spec);
        assert_eq!(err, unsupported("error.opening_small"), "{spec:?}");
    }
    assert_eq!(
        add(wall, at(f64::NAN, 0.0), w),
        unsupported("error.opening_small")
    );
    // Outside
    let outside = unsupported("error.opening_outside");
    assert_eq!(add(wall, at(10.2, 0.0), w), outside);
    assert_eq!(
        add(wall, at(12.0, 0.0), OpeningSpec { sill: -0.5, ..w }),
        outside
    );
    assert_eq!(
        add(wall, at(12.0, 0.0), OpeningSpec { sill: -1e-9, ..w }),
        outside
    );
    assert_eq!(add(wall, at(15.5, 0.0), w), outside, "over the other one");
    // TooClose
    let close = unsupported("error.opening_close");
    assert_eq!(add(wall, at(10.605, 0.0), w), close);
    assert_eq!(
        add(wall, at(12.0, 0.0), OpeningSpec { depth: 7.999, ..w }),
        close
    );
    // Past the tile.
    assert!(matches!(
        add(wall, at(5000.0, 0.0), w),
        EditError::OutOfTile { .. } | EditError::OutOfProject
    ));
    assert!(matches!(
        add(wall, at(1e9, 0.0), w),
        EditError::OutOfProject | EditError::OutOfTile { .. }
    ));
    // A stale wall: the old solid's.
    let changed = unsupported("error.opening_changed");
    assert_eq!(add(FaceId::default(), at(12.0, 0.0), w), changed);
    // Base
    let base = unsupported("error.opening_base");
    let (mut upper, k, o2) = house();
    // NotAWall: a flat top.
    let top = facing(&upper, k, o2, [0.0, 0.0, 1.0]);
    let not_wall = refused(&mut upper, |s| s.add_opening(k, o2, top, at(15.0, 0.0), w));
    assert_eq!(not_wall, unsupported("error.opening_wall"));
    // A door on a wall that stands on a terrace has no floor under it.
    let (mut terrace, k, o3) = l_section();
    let wall = facing_at(&terrace, k, o3, FRONT, 12.0);
    let err = refused(&mut terrace, |s| {
        let low = OpeningSpec {
            height: 1.5,
            ..door()
        };
        s.add_opening(k, o3, wall, local(k, [15.0, 12.0, 0.0]), low)
    });
    assert_eq!(err, base);
    // NotAnOpening
    let fake = OpeningRef {
        back: added.wall,
        object: solids(&s)[0].1,
        ..added
    };
    assert_eq!(refused(&mut s, |s| s.remove_opening(&fake)), changed);
    let other_wall = OpeningRef {
        wall: facing(&s, key, added.object, RIGHT),
        ..added
    };
    assert_eq!(refused(&mut s, |s| s.remove_opening(&other_wall)), changed);
    let at_edge = at(19.9, 1.5);
    assert_eq!(
        refused(&mut s, |s| s.move_opening(&added, at_edge)),
        outside
    );
    let nan = at(f64::NAN, 1.5);
    assert_eq!(
        refused(&mut s, |s| s.move_opening(&added, nan)),
        unsupported("error.opening_small")
    );
}

/// The wall looking along `dir` whose first corner has `y`.
fn facing_at(s: &Scene, key: TileKey, o: ObjectId, dir: [f64; 3], y: f64) -> FaceId {
    let dir = Vec3::new(dir[0], dir[1], dir[2]);
    let y = local(key, [0.0, y, 0.0]).y;
    let object = object(s, key, o);
    object
        .faces()
        .iter()
        .find(|(id, f)| {
            f.plane.normal().dot(dir) > 0.999 && (rings(object, *id)[0][0].y - y).abs() < 1e-6
        })
        .unwrap()
        .0
}

/// A house with a terrace: cut from the house by a second box, so the upper
/// front wall (y = 12) stands on the terrace at z = 1.
fn l_section() -> (Scene, TileKey, ObjectId) {
    let mut s = house().0;
    s.add_footprints(&[Prism {
        outer: vec![[9.0, 9.0], [21.0, 9.0], [21.0, 12.0], [9.0, 12.0]],
        holes: vec![],
        height: 2.0,
        attrs: vec![],
    }])
    .unwrap();
    let all = solids(&s);
    let (key, cutter) = all[1];
    let up = Transform::translation(Vec3::new(0.0, 0.0, 1.0));
    s.transform_nodes(key, &[NodeId::Object(cutter)], &up)
        .unwrap();
    let made = s
        .boolean(all[0], all[1], wangungis_tools::BooleanOp::Subtract)
        .unwrap();
    (s, key, made)
}

#[test]
fn the_roof_tool_says_why() {
    for spec in [window(), door()] {
        let (mut s, key, _) = house();
        front(&mut s, 15.0, spec);
        let o = solids(&s)[0].1;
        let err = refused(&mut s, |s| s.apply_roof(key, o, RoofKind::Gable, 2.0, 0.0));
        assert_eq!(err, unsupported("error.roof_has_openings"));
        assert!(err.to_string().contains(t("error.roof_has_openings")));
    }
}

#[derive(Debug, Clone)]
enum Act {
    Add(usize, f64, f64, f64, f64, f64, bool),
    Move(usize, f64, f64),
    Remove(usize),
    Part(usize, f64, f64, f64),
}

fn act() -> impl Strategy<Value = Act> {
    let size = || 0.1..2.0_f64;
    prop_oneof![
        3 => (0..4usize, 0.0..10.0_f64, size(), size(), 0.0..2.0_f64, 0.02..0.5_f64, any::<bool>())
            .prop_map(|(w, u, a, b, z, d, door)| Act::Add(w, u, a, b, z, d, door)),
        2 => (any::<usize>(), -3.0..3.0_f64, -1.5..1.5_f64)
            .prop_map(|(i, x, z)| Act::Move(i, x, z)),
        1 => any::<usize>().prop_map(Act::Remove),
        1 => (any::<usize>(), -0.3..0.3_f64, -0.3..0.3_f64, -0.3..0.3_f64)
            .prop_map(|(i, x, y, z)| Act::Part(i, x, y, z)),
    ]
}

/// Runs one random edit; a refusal is fine.
fn run(s: &mut Scene, act: &Act) -> Result<(), EditError> {
    let (key, o) = solids(s)[0];
    let found = openings(s);
    match *act {
        Act::Add(w, u, width, height, sill, depth, door) => {
            let dir = [FRONT, BACK, RIGHT, [-1.0, 0.0, 0.0]][w];
            // Moved corners may leave no face looking that way.
            let Some(wall) = outermost(s, key, o, dir) else {
                return Ok(());
            };
            let ring = &rings(object(s, key, o), wall)[0];
            let lo = ring
                .iter()
                .fold([f64::INFINITY; 2], |m, p| [m[0].min(p.x), m[1].min(p.y)]);
            let at = match w {
                0 | 1 => Point3::new(lo[0] + u, lo[1], 0.0),
                _ => Point3::new(lo[0], lo[1] + u * 0.8, 0.0),
            };
            let spec = OpeningSpec {
                width,
                height,
                sill: if door { 0.0 } else { sill },
                depth,
                ..OpeningSpec::new(if door {
                    OpeningKind::Door
                } else {
                    OpeningKind::Window
                })
            };
            s.add_opening(key, o, wall, at, spec).map(|_| ())
        }
        Act::Move(i, x, z) => match found.get(i % found.len().max(1)) {
            Some(r) => s.move_opening(r, r.at + Vec3::new(x, x, z)).map(|_| ()),
            None => Ok(()),
        },
        Act::Remove(i) => match found.get(i % found.len().max(1)) {
            Some(r) => s.remove_opening(r),
            None => Ok(()),
        },
        Act::Part(i, x, y, z) => {
            let vertices: Vec<Point3> = object(s, key, o)
                .vertices()
                .values()
                .map(|v| v.position)
                .collect();
            let part = PartRef {
                tile: key,
                owner: PartOwner::Solid(o),
                kind: PartKind::Point,
                points: vec![vertices[i % vertices.len()]],
            };
            s.move_part(&part, Vec3::new(x, y, z))
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 8, ..ProptestConfig::default() })]

    #[test]
    fn random_edits_keep_the_solid_valid(acts in proptest::collection::vec(act(), 64)) {
        let (mut s, ..) = house();
        let start = state(&s);
        let mut steps = 0;
        for act in &acts {
            let before = s.project().save();
            let did = match run(&mut s, act) {
                Ok(()) => s.project().save() != before,
                Err(_) => {
                    prop_assert_eq!(s.project().save(), before);
                    false
                }
            };
            if did {
                steps += 1;
                let (key, o) = solids(&s)[0];
                assert_solid(&s, key, o);
            }
        }
        for _ in 0..steps {
            s.undo().unwrap();
        }
        prop_assert_eq!(state(&s), start);
    }
}

/// The Window and Door tools.
mod tool {
    use inference::PickRay;
    use wangungis_tools::tool::{Input, Tool};

    use super::*;

    const APERTURE: f64 = 0.01;

    /// Level, square to the front wall (y = 10), 20 m away.
    fn at(x: f64, z: f64) -> PickRay {
        PickRay {
            origin: Point3::new(x, -10.0, z),
            direction: Vec3::new(0.0, 1.0, 0.0),
        }
    }

    fn down(x: f64, y: f64) -> PickRay {
        PickRay {
            origin: Point3::new(x, y, 30.0),
            direction: Vec3::new(0.0, 0.0, -1.0),
        }
    }

    fn feed(t: &mut Tool, s: &mut Scene, input: Input) {
        t.handle(s, input).unwrap();
    }

    fn typed(t: &mut Tool, s: &mut Scene, text: &str) -> Result<(), EditError> {
        t.handle(s, Input::Typed(text.into()))
    }

    /// (middle x, z of the sill) and the size of the preview, project-local.
    fn shown(t: &Tool) -> ([f64; 2], [f64; 2]) {
        let lines = &t.preview().lines;
        assert_eq!(lines.len(), 4, "{lines:?}");
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in lines.iter().flat_map(|(a, b)| [a, b]) {
            assert!((p.y - 10.0).abs() < 1e-9, "on the wall: {p:?}");
            for (k, v) in [p.x, p.z].into_iter().enumerate() {
                lo[k] = lo[k].min(v);
                hi[k] = hi[k].max(v);
            }
        }
        (
            [0.5 * (lo[0] + hi[0]), lo[1]],
            [hi[0] - lo[0], hi[1] - lo[1]],
        )
    }

    fn near(got: [f64; 2], want: [f64; 2]) {
        assert!(
            (got[0] - want[0]).abs() < 1e-6 && (got[1] - want[1]).abs() < 1e-6,
            "{got:?} != {want:?}"
        );
    }

    /// Middle x, project-local, and size of the only opening.
    fn only(s: &Scene) -> (f64, [f64; 4]) {
        let all = openings(s);
        assert_eq!(all.len(), 1, "{all:?}");
        let o = all[0];
        (
            o.at.x + o.tile.center()[0],
            [o.spec.width, o.spec.height, o.spec.sill, o.spec.depth],
        )
    }

    fn size(got: [f64; 4], want: [f64; 4]) {
        assert!(
            got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6),
            "{got:?} != {want:?}"
        );
    }

    #[test]
    fn hover_shows_the_opening() {
        let (mut s, ..) = house();
        let mut t = Tool::window(APERTURE);
        let asking = t.hint();
        feed(&mut t, &mut s, Input::Hover(at(13.0, 2.0)));
        let (place, extent) = shown(&t);
        near(place, [13.0, 0.9]);
        near(extent, [1.2, 1.2]);
        assert_eq!(t.hint(), asking);

        // The roof is no wall.
        feed(&mut t, &mut s, Input::Hover(down(15.0, 14.0)));
        assert!(t.preview().lines.is_empty());
        assert!(t.hint().contains(wangungis_i18n::t("error.opening_wall")));
        // Past the edge of the wall.
        feed(&mut t, &mut s, Input::Hover(at(10.3, 2.0)));
        assert!(t.preview().lines.is_empty());
        assert!(
            t.hint()
                .contains(wangungis_i18n::t("error.opening_outside"))
        );
        // Nothing there: nothing to say.
        feed(&mut t, &mut s, Input::Hover(at(50.0, 2.0)));
        assert!(t.preview().lines.is_empty());
        assert_eq!(t.hint(), asking);
        assert!(openings(&s).is_empty());
    }

    #[test]
    fn clicks_make_a_row_of_windows() {
        let (mut s, ..) = house();
        let mut t = Tool::window(APERTURE);
        for x in [12.0, 15.0, 18.0] {
            feed(&mut t, &mut s, Input::Click(at(x, 2.0)));
        }
        assert_eq!(openings(&s).len(), 3);
        for left in [2, 1, 0] {
            s.undo().unwrap();
            assert_eq!(openings(&s).len(), left);
        }
    }

    #[test]
    fn a_door_stands_on_the_floor() {
        let (mut s, ..) = house();
        let mut t = Tool::door(APERTURE);
        // However high the cursor is.
        feed(&mut t, &mut s, Input::Click(at(13.0, 2.5)));
        let (x, got) = only(&s);
        near([x, 0.0], [13.0, 0.0]);
        size(got, [0.9, 2.1, 0.0, 0.1]);
        assert_eq!(openings(&s)[0].spec.kind, OpeningKind::Door);
    }

    #[test]
    fn typing_resizes_the_last_one() {
        let (mut s, ..) = house();
        let mut t = Tool::window(APERTURE);
        feed(&mut t, &mut s, Input::Click(at(13.0, 2.0)));
        typed(&mut t, &mut s, "1,5;1,2;0,9;0,15").unwrap();
        let (x, got) = only(&s);
        near([x, 0.0], [13.0, 0.0]);
        size(got, [1.5, 1.2, 0.9, 0.15]);
        // Twice over, and what is not typed stays.
        typed(&mut t, &mut s, "2x1").unwrap();
        size(only(&s).1, [2.0, 1.0, 0.9, 0.15]);
        near([only(&s).0, 0.0], [13.0, 0.0]);
        s.undo().unwrap();
        assert!(openings(&s).is_empty(), "one undo removes it");
    }

    #[test]
    fn a_refused_size_changes_nothing() {
        let (mut s, ..) = house();
        let mut t = Tool::window(APERTURE);
        feed(&mut t, &mut s, Input::Click(at(13.0, 2.0)));
        let spec = t.opening_spec();
        for (text, key) in [
            ("20;1", "error.opening_outside"),
            ("1;1;0,9;20", "error.opening_close"),
            ("0;1", "error.opening_small"),
            ("3", "error.opening_size"),
            ("x5", "error.opening_size"),
            ("5x4s", "error.opening_size"),
            ("1;2;3;4;5", "error.opening_size"),
        ] {
            assert_eq!(
                refused(&mut s, |s| typed(&mut t, s, text)),
                unsupported(key),
                "{text}"
            );
            assert_eq!(t.opening_spec(), spec, "{text}");
        }
        // Still the last one, and still one step.
        typed(&mut t, &mut s, "1;1").unwrap();
        size(only(&s).1, [1.0, 1.0, 0.9, 0.1]);
        s.undo().unwrap();
        assert!(openings(&s).is_empty());
    }

    #[test]
    fn typing_before_a_click_sizes_the_next_one() {
        let (mut s, ..) = house();
        let mut t = Tool::window(APERTURE);
        for (text, key) in [
            ("0;1", "error.opening_small"),
            ("1;1;-1", "error.opening_outside"),
        ] {
            assert_eq!(typed(&mut t, &mut s, text), Err(unsupported(key)));
        }
        typed(&mut t, &mut s, "2;1").unwrap();
        assert!(openings(&s).is_empty());
        feed(&mut t, &mut s, Input::Click(at(13.0, 2.0)));
        size(only(&s).1, [2.0, 1.0, 0.9, 0.1]);
        // Esc lets go of it and keeps the size.
        feed(&mut t, &mut s, Input::Cancel);
        let before = s.project().save();
        typed(&mut t, &mut s, "1;1").unwrap();
        assert_eq!(s.project().save(), before);
        feed(&mut t, &mut s, Input::Click(at(17.0, 2.0)));
        let widths: Vec<f64> = openings(&s).iter().map(|o| o.spec.width).collect();
        assert_eq!(widths.len(), 2);
        near([widths[0] + widths[1], 0.0], [3.0, 0.0]);
    }

    #[test]
    fn undo_between_click_and_typing() {
        let (mut s, key, _) = house();
        let mut t = Tool::window(APERTURE);
        feed(&mut t, &mut s, Input::Click(at(13.0, 2.0)));
        s.undo().unwrap();
        let before = s.project().save();
        typed(&mut t, &mut s, "2;1").unwrap();
        assert_eq!(s.project().save(), before);
        assert!(s.can_redo());

        // Another edit after the click is not the one to take back.
        feed(&mut t, &mut s, Input::Click(at(13.0, 2.0)));
        let o = solids(&s)[0].1;
        s.rename_node(key, NodeId::Object(o), "Rumah").unwrap();
        let before = s.project().save();
        typed(&mut t, &mut s, "1;1").unwrap();
        assert_eq!(s.project().save(), before);
        // Nor does it come back once that edit is undone: the size has moved on.
        s.undo().unwrap();
        let before = s.project().save();
        typed(&mut t, &mut s, "1,5;1,5").unwrap();
        assert_eq!(s.project().save(), before);
    }

    #[test]
    fn a_click_that_misses_ends_the_link() {
        let (mut s, ..) = house();
        let mut t = Tool::window(APERTURE);
        feed(&mut t, &mut s, Input::Click(at(13.0, 2.0)));
        feed(&mut t, &mut s, Input::Click(at(50.0, 2.0)));
        let before = s.project().save();
        typed(&mut t, &mut s, "1;1").unwrap();
        assert_eq!(s.project().save(), before);
    }

    #[test]
    fn each_tool_has_its_own_size() {
        let mut window = Tool::window(APERTURE);
        let mut door = Tool::door(APERTURE);
        assert!(!window.same_kind(&door));
        assert!(window.same_kind(&Tool::window(APERTURE)));
        assert_eq!(Tool::select(APERTURE).opening_spec(), None);
        let wide = OpeningSpec {
            width: 2.5,
            ..OpeningSpec::new(OpeningKind::Window)
        };
        door.set_opening_spec(wide);
        assert_eq!(
            door.opening_spec(),
            Some(OpeningSpec::new(OpeningKind::Door))
        );
        window.set_opening_spec(wide);
        window.reset();
        assert_eq!(window.opening_spec(), Some(wide));
    }

    #[test]
    fn it_snaps() {
        let (mut s, ..) = house();
        let mut t = Tool::window(APERTURE);
        // The middle of the wall, sideways only.
        feed(&mut t, &mut s, Input::Hover(at(15.15, 2.0)));
        near(shown(&t).0, [15.0, 0.9]);
        feed(&mut t, &mut s, Input::Hover(at(15.3, 2.0)));
        near(shown(&t).0, [15.3, 0.9]);
        // An existing point, at any height.
        s.add_guide_point(Point3::new(17.0, 10.0, 0.4)).unwrap();
        feed(&mut t, &mut s, Input::Hover(at(17.1, 0.45)));
        near(shown(&t).0, [17.0, 0.9]);
    }

    #[test]
    fn a_snap_never_takes_a_place_away() {
        let (mut s, ..) = house();
        // Wide enough to reach the corner of the wall, 0.7 m to the left.
        let mut t = Tool::window(0.04);
        feed(&mut t, &mut s, Input::Hover(at(10.7, 0.1)));
        near(shown(&t).0, [10.7, 0.9]);
        feed(&mut t, &mut s, Input::Click(at(10.7, 0.1)));
        near([only(&s).0, 0.0], [10.7, 0.0]);
    }

    #[test]
    fn it_snaps_to_the_side_of_another_opening() {
        let (mut s, ..) = house();
        // Sides at x 11.5 and 12.5, from z 0.9 to 2.1.
        front(
            &mut s,
            12.0,
            OpeningSpec {
                width: 1.0,
                ..window()
            },
        );
        let mut t = Tool::window(APERTURE);
        typed(&mut t, &mut s, "0,5;0,3;2,5").unwrap();
        // Above it, so that no corner or edge of it is under the cursor.
        // 0.5 wide: right on right, left on left, middle on middle.
        for (x, want) in [(12.33, 12.25), (11.67, 11.75), (12.04, 12.0)] {
            feed(&mut t, &mut s, Input::Hover(at(x, 2.6)));
            near(shown(&t).0, [want, 2.5]);
        }
    }
}

/// Select, delete, move and copy an opening.
mod edit {
    use inference::Axis;
    use inference::PickRay;
    use wangungis_tools::tool::{Input, Tool};

    use super::*;

    const APERTURE: f64 = 0.01;

    /// Level, square to the front wall (y = 10), 20 m away.
    fn at(x: f64, z: f64) -> PickRay {
        PickRay {
            origin: Point3::new(x, -10.0, z),
            direction: Vec3::new(0.0, 1.0, 0.0),
        }
    }

    fn feed(t: &mut Tool, s: &mut Scene, input: Input) {
        t.handle(s, input).unwrap();
    }

    fn typed(t: &mut Tool, s: &mut Scene, text: &str) -> Result<(), EditError> {
        t.handle(s, Input::Typed(text.into()))
    }

    /// (middle x, sill) of every opening, left to right then bottom up.
    fn places(s: &Scene) -> Vec<(i64, i64)> {
        let mm = |v: f64| (v * 1000.0).round() as i64;
        let mut out: Vec<_> = openings(s)
            .iter()
            .map(|o| (mm(o.at.x + o.tile.center()[0]), mm(o.spec.sill)))
            .collect();
        out.sort_unstable();
        out
    }

    fn click(s: &mut Scene, ray: PickRay) -> Tool {
        let mut t = Tool::select(APERTURE);
        feed(&mut t, s, Input::Click(ray));
        t
    }

    /// Move holding what a click at `ray` selected.
    fn carried(s: &mut Scene, ray: PickRay) -> Tool {
        let select = click(s, ray);
        assert!(select.selected_opening().is_some());
        let mut t = Tool::move_tool(APERTURE);
        t.carry_opening(s, select.selected_opening());
        t
    }

    /// Clicks `from`, hovers and clicks `to`.
    fn drag(t: &mut Tool, s: &mut Scene, from: PickRay, to: PickRay) -> Result<(), EditError> {
        feed(t, s, Input::Click(from));
        feed(t, s, Input::Hover(to));
        t.handle(s, Input::Click(to))
    }

    fn one_window(x: f64) -> Scene {
        let (mut s, ..) = house();
        front(&mut s, x, window());
        s
    }

    #[test]
    fn the_back_face_selects_the_opening() {
        let mut s = one_window(13.0);
        let t = click(&mut s, at(13.2, 1.4));
        let o = t.selected_opening().unwrap();
        assert_eq!(Some(o), openings(&s).first().copied());
        assert_eq!(t.selected(), None);
        assert_eq!(t.picked_nodes(), None);
        assert!(t.busy());
        // Back and front rectangles, and the four joining edges.
        let lines = &t.preview().lines;
        assert_eq!(lines.len(), 12, "{lines:?}");
        assert!(lines.iter().all(|(a, b)| {
            [a, b]
                .iter()
                .all(|p| p.y >= 10.0 - 1e-9 && p.y <= 10.1 + 1e-9)
        }));

        // The wall, and a side of the recess seen at a slant.
        for ray in [
            at(16.0, 1.4),
            PickRay {
                origin: Point3::new(3.55, 0.0, 1.5),
                direction: Point3::new(13.6, 10.05, 1.5) - Point3::new(3.55, 0.0, 1.5),
            },
        ] {
            let t = click(&mut s, ray);
            assert_eq!(t.selected_opening(), None);
            assert!(t.picked_nodes().is_some());
        }
        let mut t = click(&mut s, at(16.0, 1.4));
        feed(&mut t, &mut s, Input::ClickAdd(at(13.0, 1.4)));
        assert_eq!(t.selected_opening(), None);
        let mut t = click(&mut s, at(13.0, 1.4));
        feed(&mut t, &mut s, Input::ClickAdd(at(0.0, 30.0)));
        assert!(t.selected_opening().is_some(), "Shift on nothing");
        feed(&mut t, &mut s, Input::ClickAdd(at(13.0, 1.4)));
        assert_eq!(t.selected_opening(), None);
        assert!(t.picked_nodes().is_some(), "Shift takes the solid");
    }

    #[test]
    fn delete_closes_the_wall() {
        let mut s = one_window(13.0);
        let t = click(&mut s, at(13.0, 1.4));
        s.remove_opening(&t.selected_opening().unwrap()).unwrap();
        assert!(openings(&s).is_empty());
        assert_volume(&s, 240.0);
    }

    #[test]
    fn move_slides_on_the_wall() {
        let mut s = one_window(13.0);
        let mut t = carried(&mut s, at(13.0, 1.4));
        drag(&mut t, &mut s, at(13.0, 1.4), at(14.0, 1.7)).unwrap();
        assert_eq!(places(&s), [(14000, 1200)]);
        s.undo().unwrap();
        assert_eq!(places(&s), [(13000, 900)], "one step");
        s.redo().unwrap();
        let mut t = carried(&mut s, at(14.0, 1.7));
        // Again: the selection followed.
        drag(&mut t, &mut s, at(14.0, 1.6), at(13.0, 1.6)).unwrap();
        assert_eq!(places(&s), [(13000, 1200)]);
        // Typed, along the cursor.
        feed(&mut t, &mut s, Input::Click(at(13.0, 1.6)));
        feed(&mut t, &mut s, Input::Hover(at(13.5, 1.6)));
        typed(&mut t, &mut s, "2").unwrap();
        assert_eq!(places(&s), [(15000, 1200)]);
        // A lock along the wall's normal moves nothing and keeps the gesture.
        feed(&mut t, &mut s, Input::Click(at(15.0, 1.6)));
        feed(&mut t, &mut s, Input::LockAxis(Axis::Y));
        feed(&mut t, &mut s, Input::Hover(at(16.0, 2.2)));
        feed(&mut t, &mut s, Input::Click(at(16.0, 2.2)));
        assert!(t.busy());
        assert_eq!(places(&s), [(15000, 1200)]);
        // Height only under Z.
        feed(&mut t, &mut s, Input::LockAxis(Axis::Z));
        feed(&mut t, &mut s, Input::Hover(at(16.0, 1.9)));
        feed(&mut t, &mut s, Input::Click(at(16.0, 1.9)));
        assert_eq!(places(&s), [(15000, 1500)]);
    }

    #[test]
    fn move_snaps_and_refuses() {
        let (mut s, ..) = house();
        front(&mut s, 12.0, window());
        let high = OpeningSpec {
            sill: 1.3,
            ..window()
        };
        front(&mut s, 18.0, high);
        let mut t = carried(&mut s, at(12.0, 1.4));
        // Near the wall's middle and the other sill.
        drag(&mut t, &mut s, at(12.0, 1.5), at(14.93, 1.85)).unwrap();
        assert_eq!(places(&s), [(15000, 1300), (18000, 1300)]);
        let sills: Vec<_> = openings(&s).iter().map(|o| o.spec.sill).collect();
        assert!((sills[0] - sills[1]).abs() < 1e-9, "{sills:?}");
        // Over the other one.
        drag(&mut t, &mut s, at(15.0, 1.9), at(17.45, 1.9)).unwrap_err();
        assert!(t.busy(), "refused: still in hand");
        feed(&mut t, &mut s, Input::Cancel);

        let mut t = carried(&mut s, at(15.0, 1.9));
        let before = s.project().save();
        drag(&mut t, &mut s, at(15.0, 1.9), at(30.0, 1.9)).unwrap_err();
        assert_eq!(s.project().save(), before);
    }

    #[test]
    fn a_door_slides_along_the_floor() {
        let (mut s, ..) = house();
        front(&mut s, 12.0, door());
        // A hand never drags level.
        for (x, z) in [(13.0, 1.1), (14.0, 0.9)] {
            let from = openings(&s)[0].at.x + openings(&s)[0].tile.center()[0];
            let mut t = carried(&mut s, at(from, 1.0));
            drag(&mut t, &mut s, at(from, 1.0), at(x, z)).unwrap();
            assert_eq!(places(&s), [((x * 1000.0) as i64, 0)]);
        }
        // Its copy too.
        let mut t = carried(&mut s, at(14.0, 1.0));
        feed(&mut t, &mut s, Input::ToggleCopy);
        drag(&mut t, &mut s, at(14.0, 1.0), at(17.0, 1.1)).unwrap();
        assert_eq!(places(&s), [(14000, 0), (17000, 0)]);
        typed(&mut t, &mut s, "/2").unwrap();
        assert_eq!(places(&s), [(14000, 0), (15500, 0), (17000, 0)]);
        assert_volume(&s, 240.0 - 3.0 * 0.9 * 2.1 * 0.1);
    }

    #[test]
    fn c_copies_the_opening() {
        let (mut s, key, o) = house();
        let red = OpeningSpec {
            color: Some(Rgba8::rgb(200, 0, 0)),
            width: 0.8,
            height: 0.8,
            ..window()
        };
        let wall = facing(&s, key, o, FRONT);
        s.add_opening(key, o, wall, local(key, [11.0, 10.0, 0.0]), red)
            .unwrap();
        let mut t = carried(&mut s, at(11.0, 1.3));
        feed(&mut t, &mut s, Input::ToggleCopy);
        drag(&mut t, &mut s, at(11.0, 1.3), at(13.0, 1.3)).unwrap();
        assert_eq!(places(&s), [(11000, 900), (13000, 900)]);
        assert!(openings(&s).iter().all(|o| o.spec.color == red.color));

        typed(&mut t, &mut s, "3x").unwrap();
        let three = [(11000, 900), (13000, 900), (15000, 900), (17000, 900)];
        assert_eq!(places(&s), three);
        typed(&mut t, &mut s, "4x").unwrap();
        assert_eq!(places(&s).len(), 5);
        typed(&mut t, &mut s, "/2").unwrap();
        assert_eq!(places(&s), [(11000, 900), (12000, 900), (13000, 900)]);
        // A row off the wall is refused whole.
        let before = s.project().save();
        typed(&mut t, &mut s, "9x").unwrap_err();
        assert_eq!(s.project().save(), before);
        typed(&mut t, &mut s, "2x").unwrap();
        assert_eq!(places(&s).len(), 3);
        s.undo().unwrap();
        assert_eq!(places(&s), [(11000, 900)]);
        typed(&mut t, &mut s, "3x").unwrap_err();
    }

    #[test]
    fn a_window_is_copied_one_floor_up() {
        let (mut s, ..) = scene_tall();
        front(&mut s, 13.0, window());
        let mut t = carried(&mut s, at(13.0, 1.4));
        feed(&mut t, &mut s, Input::ToggleCopy);
        feed(&mut t, &mut s, Input::Click(at(13.0, 1.4)));
        feed(&mut t, &mut s, Input::LockAxis(Axis::Z));
        feed(&mut t, &mut s, Input::Hover(at(13.0, 3.0)));
        typed(&mut t, &mut s, "3").unwrap();
        assert_eq!(places(&s), [(13000, 900), (13000, 3900)]);
    }

    #[test]
    fn move_lines_up_with_the_window_below() {
        // The one below: sides at x 13 and 15. The one moved is 1 m wide.
        for (x, want) in [(13.42, 13.5), (14.08, 14.0), (14.6, 14.5)] {
            let (mut s, ..) = scene_tall();
            let wide = OpeningSpec {
                width: 2.0,
                ..window()
            };
            front(&mut s, 14.0, wide);
            let high = OpeningSpec {
                width: 1.0,
                sill: 4.0,
                ..window()
            };
            front(&mut s, 18.0, high);
            let mut t = carried(&mut s, at(18.0, 4.5));
            drag(&mut t, &mut s, at(18.0, 4.5), at(x, 4.5)).unwrap();
            let want = (want * 1000.0) as i64;
            assert!(places(&s).contains(&(want, 4000)), "{x}: {:?}", places(&s));
        }
    }

    fn scene_tall() -> (Scene, TileKey, ObjectId) {
        let mut s = scene();
        s.add_footprints(&[Prism {
            outer: vec![[10.0, 10.0], [20.0, 10.0], [20.0, 18.0], [10.0, 18.0]],
            holes: vec![],
            height: 6.0,
            attrs: vec![],
        }])
        .unwrap();
        let (key, o) = solids(&s)[0];
        (s, key, o)
    }

    #[test]
    fn undo_drops_a_stale_opening() {
        let mut s = one_window(13.0);
        let mut t = click(&mut s, at(13.0, 1.4));
        s.undo().unwrap();
        feed(&mut t, &mut s, Input::Hover(at(0.0, 0.0)));
        assert_eq!(t.selected_opening(), None);
        assert!(t.preview().lines.is_empty());

        s.redo().unwrap();
        let mut t = carried(&mut s, at(13.0, 1.4));
        feed(&mut t, &mut s, Input::Click(at(13.0, 1.4)));
        s.undo().unwrap();
        feed(&mut t, &mut s, Input::Click(at(15.0, 1.4)));
        assert!(openings(&s).is_empty());
        assert_volume(&s, 240.0);
    }

    #[test]
    fn move_without_a_selection_still_takes_the_face() {
        let mut s = one_window(13.0);
        let mut t = Tool::move_tool(APERTURE);
        feed(&mut t, &mut s, Input::Hover(at(13.2, 1.3)));
        assert_eq!(t.hint(), t_key("tool.hint.move_face"));
    }

    fn t_key(key: &'static str) -> String {
        wangungis_i18n::t(key).to_owned()
    }
}
