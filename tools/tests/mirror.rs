//! The Mirror tool and `Scene::mirror` (spec v0.5, editing, section 1).

use std::io::Cursor;

use inference::{Axis, ElementRef, PickRay, SnapSource};
use kernel::{
    AttrTarget, AttrValue, Document, EntityRef, FaceId, NodeId, ObjectId, Plane, Point3, Transform,
    Vec3, WatertightState,
};
use proptest::prelude::*;
use wangungis_lod::Part;
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::{Project, TileKey};
use wangungis_tools::tool::{Input, Tool};
use wangungis_tools::{
    EditError, FaceHit, Movable, OpeningKind, OpeningRef, OpeningSpec, Paint, PartPlace, Prism,
    RoofKind, Scene, Selection,
};

/// Distance (m) within which two points are one.
const TOL: f64 = 1e-6;

fn scene() -> Scene {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.123, 9_150_000.456, 12.5],
    };
    Scene::new(Project::new(Some(origin)).unwrap())
}

fn only_tile(s: &Scene) -> TileKey {
    assert_eq!(s.project().tiles.len(), 1);
    *s.project().tiles.keys().next().unwrap()
}

fn doc(s: &Scene) -> &Document {
    &s.project().tiles[&only_tile(s)]
}

/// An upright prism on the rectangle; `building` as a footprint import marks it.
fn prism(s: &mut Scene, at: [f64; 2], size: [f64; 3], building: bool) -> NodeId {
    let before: Vec<NodeId> = s
        .project()
        .tiles
        .values()
        .flat_map(Document::top_level_nodes)
        .collect();
    let ([x, y], [w, d, h]) = (at, size);
    let attrs = if building {
        vec![("class".into(), AttrValue::Text("Building".into()))]
    } else {
        Vec::new()
    };
    s.add_footprints(&[Prism {
        outer: vec![[x, y], [x + w, y], [x + w, y + d], [x, y + d]],
        holes: vec![],
        height: h,
        attrs,
    }])
    .unwrap();
    doc(s)
        .top_level_nodes()
        .into_iter()
        .find(|n| !before.contains(n))
        .unwrap()
}

fn object_of(node: NodeId) -> ObjectId {
    let NodeId::Object(o) = node else {
        panic!("not a solid: {node:?}")
    };
    o
}

/// The outermost face of `o` looking along `dir`.
fn facing(s: &Scene, o: ObjectId, dir: [f64; 3]) -> FaceId {
    let object = doc(s).object(o).unwrap();
    let dir = Vec3::new(dir[0], dir[1], dir[2]);
    let out = |p: Point3| (p - Point3::ORIGIN).dot(dir);
    object
        .faces()
        .iter()
        .filter(|(_, f)| f.plane.normal().dot(dir) > 0.999)
        .max_by(|a, b| out(a.1.plane.point()).total_cmp(&out(b.1.plane.point())))
        .unwrap()
        .0
}

fn source(object: ObjectId, face: FaceId) -> SnapSource {
    SnapSource {
        object,
        element: ElementRef::Face(face),
        instance: None,
    }
}

/// A window in the wall facing `dir`, `along` of the way from its one end.
fn window(s: &mut Scene, o: ObjectId, dir: [f64; 3], along: f64) -> OpeningRef {
    let tile = only_tile(s);
    let wall = facing(s, o, dir);
    let object = doc(s).object(o).unwrap();
    let points: Vec<Point3> = object
        .loop_positions(object.faces()[wall].outer_loop)
        .collect();
    let (mut lo, mut hi) = (points[0], points[0]);
    for p in &points {
        lo = Point3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
        hi = Point3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
    }
    let at = lo + (hi - lo) * along;
    let spec = OpeningSpec {
        width: 0.6,
        height: 0.8,
        sill: 0.9,
        ..OpeningSpec::new(OpeningKind::Window)
    };
    s.add_opening(tile, o, wall, at, spec)
        .unwrap_or_else(|e| panic!("{e:?} at {at:?} of {lo:?}..{hi:?}"))
}

fn brick() -> Paint {
    let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([200, 10, 10, 255]));
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    Paint::texture("brick", out.into_inner(), [2.0, 1.0]).unwrap()
}

/// What one solid of a node is in the world: its corners with where the image
/// lies on them, its volume with the winding's sign, and whether it is closed.
#[derive(Debug, Clone)]
struct Solid {
    corners: Vec<[f64; 5]>,
    volume: f64,
}

/// The solid of `o` at `pose` (a component's), tile-local. Checks that it is
/// closed, valid, and wound as its face normals say.
fn solid(doc: &Document, o: ObjectId, pose: Transform) -> Solid {
    let object = doc.object(o).unwrap();
    assert_eq!(object.watertight(), WatertightState::Watertight);
    object.validate().unwrap();
    let flip = pose.determinant() < 0.0;
    let (mut corners, mut volume) = (Vec::new(), 0.0);
    for face in object.faces().values() {
        let loops = std::iter::once(face.outer_loop).chain(face.inner_loops.iter().copied());
        for (k, l) in loops.enumerate() {
            let ring: Vec<Point3> = object.loop_positions(l).collect();
            if k == 0 {
                let area = (1..ring.len() - 1).fold(Vec3::new(0.0, 0.0, 0.0), |n, i| {
                    n + (ring[i] - ring[0]).cross(ring[i + 1] - ring[0])
                });
                assert!(area.dot(face.plane.normal()) > 0.0, "ring against normal");
            }
            for i in 1..ring.len() - 1 {
                let [a, b, c] = [ring[0], ring[i], ring[i + 1]].map(|p| p - Point3::ORIGIN);
                volume += a.dot(b.cross(c)) / 6.0;
            }
            for p in ring {
                let uv = face.uv_frame.map_or([0.0; 2], |f| {
                    let v = p - Point3::ORIGIN;
                    [f.s.dot(v) + f.u0, f.t.dot(v) + f.v0]
                });
                let q = pose.apply_point(p);
                corners.push([q.x, q.y, q.z, uv[0], uv[1]]);
            }
        }
    }
    let volume = volume * pose.determinant().abs() * if flip { -1.0 } else { 1.0 };
    // Kernel winding under a reflecting pose is turned back when drawn.
    let volume = if flip { -volume } else { volume };
    assert!(volume > 0.0, "inside out: {volume}");
    Solid { corners, volume }
}

/// Every solid of `node`, hidden levels of detail too.
fn solids(doc: &Document, node: NodeId) -> Vec<Solid> {
    let mut out: Vec<Solid> = match node {
        NodeId::Instance(_) => Vec::new(),
        _ => doc
            .leaf_objects_under(node)
            .into_iter()
            .map(|o| solid(doc, o, Transform::IDENTITY))
            .collect(),
    };
    for i in doc.leaf_instances_under(node) {
        let pose = doc.instance_pose(i).unwrap();
        for (o, local) in doc.expanded_def_placements(doc.instance_def(i).unwrap()) {
            out.push(solid(doc, o, local.then(&pose)));
        }
    }
    out
}

fn everything(s: &Scene, nodes: &[NodeId]) -> Vec<Solid> {
    nodes.iter().flat_map(|&n| solids(doc(s), n)).collect()
}

/// `solids` reflected about the plane through the tile-local `at`.
fn reflected(solids: &[Solid], at: Point3, axis: Axis) -> Vec<Solid> {
    let k = match axis {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    };
    let at = [at.x, at.y, at.z];
    let mut out = solids.to_vec();
    for c in out.iter_mut().flat_map(|s| &mut s.corners) {
        c[k] = 2.0 * at[k] - c[k];
    }
    out
}

fn sorted(solids: &[Solid]) -> Vec<[f64; 5]> {
    let mut all: Vec<[f64; 5]> = solids.iter().flat_map(|s| s.corners.clone()).collect();
    // Coarse keys first, so that rounding does not shuffle equal points.
    all.sort_by_key(|c| c.map(|v| (v * 1e3).round() as i64));
    all
}

/// The same solids, in any order.
fn assert_same(a: &[Solid], b: &[Solid]) {
    let (p, q) = (sorted(a), sorted(b));
    assert_eq!(p.len(), q.len(), "corner count");
    for (x, y) in p.iter().zip(&q) {
        assert!(
            x.iter().zip(y).all(|(a, b)| (a - b).abs() <= TOL),
            "{x:?} is not {y:?}"
        );
    }
    let volume = |s: &[Solid]| s.iter().map(|s| s.volume).sum::<f64>();
    assert!((volume(a) - volume(b)).abs() <= 1e-6 * volume(a).abs().max(1.0));
}

fn tile_local(s: &Scene, p: Point3) -> Point3 {
    let c = only_tile(s).center();
    Point3::new(p.x - c[0], p.y - c[1], p.z - c[2])
}

/// One thing of a random selection.
#[derive(Debug, Clone)]
struct Thing {
    size: [f64; 3],
    building: bool,
    roof: Option<usize>,
    window: bool,
    texture: bool,
    wrap: u8,
}

fn a_thing() -> impl Strategy<Value = Thing> {
    (
        (4.0..9.0f64, 4.0..9.0f64, 3.0..5.0f64),
        any::<bool>(),
        prop::option::of(0..3usize),
        any::<bool>(),
        any::<bool>(),
        0..3u8,
    )
        .prop_map(|((w, d, h), building, roof, window, texture, wrap)| Thing {
            size: [w, d, h],
            building,
            roof,
            window,
            texture,
            wrap,
        })
}

/// Builds `thing` at `x`, and returns its top-level node.
fn build(s: &mut Scene, x: f64, thing: &Thing) -> NodeId {
    let tile_of = |s: &Scene| only_tile(s);
    let mut node = prism(s, [x, 100.0], thing.size, thing.building);
    if let Some(kind) = thing.roof {
        let kind = [RoofKind::Gable, RoofKind::Hip, RoofKind::Shed][kind];
        let made = s
            .apply_roof(tile_of(s), object_of(node), kind, 1.3, 0.0)
            .unwrap();
        node = NodeId::Object(made);
    }
    let o = object_of(node);
    if thing.texture {
        let face = facing(s, o, [1.0, 0.0, 0.0]);
        s.paint(tile_of(s), source(o, face), Some(&brick()))
            .unwrap();
    }
    if thing.window {
        let w = window(s, o, [0.0, -1.0, 0.0], 0.5);
        // A cut makes the solid anew.
        node = NodeId::Object(w.object);
        // Every other one with a frame, which makes it a building group.
        if thing.building {
            let frame = frame(wangungis_lod::Panes::Two);
            s.fit_opening_parts(&w, &frame, false).unwrap();
            node = NodeId::Group(doc(s).node_parent(node).unwrap());
        }
    }
    match thing.wrap {
        1 => s.group(tile_of(s), &[node]).unwrap(),
        2 => s.make_component(tile_of(s), &[node]).unwrap(),
        _ => node,
    }
}

proptest! {
    // 10,000 random selections in release, the spec's exit check.
    #![proptest_config(ProptestConfig::with_cases(
        if cfg!(debug_assertions) { 48 } else { 10_000 }
    ))]

    #[test]
    fn mirroring_keeps_solids_sound_and_twice_is_back(
        things in prop::collection::vec(a_thing(), 1..4),
        (px, py) in (-60.0..260.0f64, -60.0..260.0f64),
        along_y in any::<bool>(),
        copy in any::<bool>(),
    ) {
        let mut s = scene();
        let nodes: Vec<NodeId> = things
            .iter()
            .enumerate()
            .map(|(i, t)| build(&mut s, 100.0 + 15.0 * i as f64, t))
            .collect();
        let tile = only_tile(&s);
        let what = Selection::Nodes(tile, nodes.clone());
        let axis = if along_y { Axis::Y } else { Axis::X };
        let at = Point3::new(px, py, 0.0);
        let before = everything(&s, &nodes);
        let mirrored = reflected(&before, tile_local(&s, at), axis);

        s.mirror(&what, at, axis, copy).unwrap();
        let all = doc(&s).top_level_nodes();
        let made: Vec<NodeId> = if copy {
            assert_same(&everything(&s, &nodes), &before);
            all.iter().copied().filter(|n| !nodes.contains(n)).collect()
        } else {
            nodes.clone()
        };
        prop_assert_eq!(made.len(), nodes.len());
        assert_same(&everything(&s, &made), &mirrored);

        // One step back, one forward.
        s.undo().unwrap();
        prop_assert_eq!(doc(&s).top_level_nodes().len(), nodes.len());
        assert_same(&everything(&s, &nodes), &before);
        s.redo().unwrap();
        assert_same(&everything(&s, &made), &mirrored);

        // Twice is where it started.
        s.mirror(&Selection::Nodes(tile, made.clone()), at, axis, false).unwrap();
        assert_same(&everything(&s, &made), &before);
    }
}

fn frame(panes: wangungis_lod::Panes) -> Part {
    Part::WindowFrame {
        width: 0.6,
        height: 0.8,
        bar: 0.05,
        depth: 0.08,
        panes,
    }
}

/// A house with a gable roof, a window and a door leaf, a textured side wall.
/// Returns its building group.
fn house(s: &mut Scene) -> NodeId {
    let plain = prism(s, [100.0, 100.0], [10.0, 8.0, 3.0], true);
    let tile = only_tile(s);
    let o = s
        .apply_roof(tile, object_of(plain), RoofKind::Gable, 2.0, 0.0)
        .unwrap();
    let face = facing(s, o, [1.0, 0.0, 0.0]);
    s.paint(tile, source(o, face), Some(&brick())).unwrap();
    let w = window(s, o, [0.0, -1.0, 0.0], 0.25);
    s.fit_opening_parts(&w, &frame(wangungis_lod::Panes::Two), false)
        .unwrap();
    // A part fitted after a cut: the solid is the one the cut made.
    NodeId::Group(doc(s).node_parent(NodeId::Object(w.object)).unwrap())
}

fn solid_of(s: &Scene, group: NodeId) -> ObjectId {
    let NodeId::Group(g) = group else { panic!() };
    doc(s)
        .group_members(g)
        .unwrap()
        .into_iter()
        .find_map(|n| match n {
            NodeId::Object(o) => Some(o),
            _ => None,
        })
        .unwrap()
}

/// The windows of the solid `o`.
fn openings(s: &Scene, o: ObjectId) -> Vec<OpeningRef> {
    let tile = only_tile(s);
    doc(s)
        .object(o)
        .unwrap()
        .faces()
        .keys()
        .filter_map(|f| {
            s.opening_at(&FaceHit {
                tile,
                source: source(o, f),
                depth: 0.0,
            })
        })
        .collect()
}

#[test]
fn a_mirrored_building_is_still_one_to_edit() {
    for axis in [Axis::X, Axis::Y] {
        for copy in [false, true] {
            let mut s = scene();
            let group = house(&mut s);
            let tile = only_tile(&s);
            let what = Selection::Nodes(tile, vec![group]);
            let at = Point3::new(130.0, 130.0, 0.0);
            s.mirror(&what, at, axis, copy).unwrap();
            let made = *doc(&s)
                .top_level_nodes()
                .iter()
                .find(|&&n| !copy || n != group)
                .unwrap();
            let o = solid_of(&s, made);
            let outward = match axis {
                Axis::X => [0.0, -1.0, 0.0],
                _ => [0.0, 1.0, 0.0],
            };
            assert_eq!(openings(&s, o).len(), 1);
            // The window went over with its wall, across the red plane to the
            // other end of it. A new one goes where it is not, then the first is
            // moved: its frame goes with it.
            let free = if axis == Axis::X { 0.25 } else { 0.75 };
            let second = window(&mut s, o, outward, free);
            let o = second.object;
            let w = openings(&s, o)
                .into_iter()
                .find(|w| (w.at - second.at).length() > 1.0)
                .expect("the first window is still one");
            let frames = |s: &Scene| -> Vec<Point3> {
                doc(s)
                    .leaf_instances_under(made)
                    .into_iter()
                    .map(|i| doc(s).instance_pose(i).unwrap().apply_point(Point3::ORIGIN))
                    .collect()
            };
            let before = frames(&s);
            assert_eq!(before.len(), 1);
            let up = Vec3::new(0.0, 0.0, 0.4);
            let moved = s.move_opening(&w, w.at + up).unwrap();
            let o = moved.object;
            assert!((frames(&s)[0] - (before[0] + up)).length() <= TOL);
            assert!(s.opening_now(&moved).is_some());
            // A frame in every window, and a canopy on a wall.
            let four = frame(wangungis_lod::Panes::Four);
            assert_eq!(s.fit_opening_parts(&moved, &four, false), Ok(1));
            let wall = facing(&s, o, outward);
            let on = doc(&s).object(o).unwrap().faces()[wall].plane.point();
            let c = tile.center();
            let canopy = Part::Canopy {
                width: 1.0,
                depth: 0.5,
                thickness: 0.1,
            };
            let hit = FaceHit {
                tile,
                source: source(o, wall),
                depth: 0.0,
            };
            let bounds = s
                .selection_bounds(&Selection::Nodes(tile, vec![made]))
                .unwrap();
            let mid = bounds.0 + (bounds.1 - bounds.0) * 0.5;
            let place: PartPlace = s
                .part_place(&hit, Point3::new(mid.x, on.y + c[1], 2.6), &canopy)
                .unwrap();
            s.add_part(&place, &canopy).unwrap();
            // Every solid is sound after it all.
            for n in doc(&s).top_level_nodes() {
                solids(doc(&s), n);
            }
            validate(&s, &format!("mirror-{axis:?}-{copy}"));
        }
    }
}

/// A roof is put on a mirrored box, and the ridge of a mirrored roof moved.
#[test]
fn a_mirrored_building_takes_a_roof_and_a_moved_ridge() {
    for axis in [Axis::X, Axis::Y] {
        for kind in [RoofKind::Gable, RoofKind::Hip, RoofKind::Shed] {
            let mut s = scene();
            let plain = prism(&mut s, [100.0, 100.0], [10.0, 8.0, 3.0], true);
            let beside = prism(&mut s, [120.0, 100.0], [10.0, 8.0, 3.0], true);
            let tile = only_tile(&s);
            let at = Point3::new(130.0, 130.0, 0.0);
            let roofed = s
                .apply_roof(tile, object_of(beside), kind, 2.0, 0.0)
                .unwrap();
            let what = Selection::Nodes(tile, vec![plain, NodeId::Object(roofed)]);
            s.mirror(&what, at, axis, false).unwrap();
            let o = s
                .apply_roof(tile, object_of(plain), kind, 2.0, 0.0)
                .unwrap();
            solids(doc(&s), NodeId::Object(o));

            // The highest edge of the roof made before the mirroring, a metre up.
            let c = tile.center();
            // A move may make the solid anew: it is the one that is not `o`.
            let other = |s: &Scene| {
                let all = doc(s).visible_object_ids();
                *all.iter().find(|&&id| id != o).unwrap()
            };
            let top = |s: &Scene| {
                let object = doc(s).object(other(s)).unwrap();
                let highest = object
                    .vertices()
                    .values()
                    .map(|v| v.position.z)
                    .fold(f64::MIN, f64::max);
                let ends: Vec<Point3> = object
                    .vertices()
                    .values()
                    .map(|v| v.position)
                    .filter(|p| (p.z - highest).abs() <= TOL)
                    .collect();
                (highest, ends)
            };
            let (height, ends) = top(&s);
            assert!(ends.len() >= 2);
            let mid = ends[0] + (ends[1] - ends[0]) * 0.5;
            let mid = [mid.x + c[0], mid.y + c[1], mid.z + c[2]];
            let mut t = Tool::move_tool(0.01);
            handle(&mut t, &mut s, Input::Click(ray(mid)));
            handle(&mut t, &mut s, Input::LockAxis(Axis::Z));
            handle(
                &mut t,
                &mut s,
                Input::Hover(ray([mid[0], mid[1], mid[2] + 1.0])),
            );
            handle(&mut t, &mut s, Input::Typed("1".into()));
            assert!((top(&s).0 - (height + 1.0)).abs() <= TOL);
            solids(doc(&s), NodeId::Object(other(&s)));
            validate(&s, &format!("mirror-roof-{axis:?}-{}", kind.as_str()));
        }
    }
}

/// Every level of detail goes over with the building, the hidden ones too.
#[test]
fn a_building_is_mirrored_with_all_its_levels() {
    for copy in [false, true] {
        let mut s = scene();
        let group = house(&mut s);
        let tile = only_tile(&s);
        let o = solid_of(&s, group);
        s.make_lower_lods(tile, NodeId::Object(o)).unwrap();
        let before = everything(&s, &[group]);
        assert!(doc(&s).leaf_objects_under(group).len() >= 3);
        let at = Point3::new(130.0, 130.0, 0.0);
        let what = Selection::Nodes(tile, vec![group]);
        s.mirror(&what, at, Axis::X, copy).unwrap();
        let made = *doc(&s)
            .top_level_nodes()
            .iter()
            .find(|&&n| !copy || n != group)
            .unwrap();
        assert_same(
            &everything(&s, &[made]),
            &reflected(&before, tile_local(&s, at), Axis::X),
        );
        // As many shown and hidden as before.
        let shown = |n: NodeId| {
            doc(&s)
                .leaf_objects_under(n)
                .into_iter()
                .filter(|&o| !doc(&s).node_user_hidden(NodeId::Object(o)))
                .count()
        };
        assert_eq!(shown(made), 1);
        validate(&s, &format!("mirror-lods-{copy}"));
    }
}

/// The project exports as CityJSON; with `WANGUNGIS_LOD_OUT` set the file is
/// written there for `scripts/validate_lod.py --generated`.
fn validate(s: &Scene, name: &str) {
    let json = wangungis_io::export_cityjson(s.project(), None).unwrap();
    if let Some(dir) = std::env::var_os("WANGUNGIS_LOD_OUT") {
        let file = std::path::Path::new(&dir).join(format!("{name}.city.json"));
        std::fs::write(file, json).unwrap();
    }
}

#[test]
fn a_building_is_not_turned_upside_down() {
    let refused = Err(EditError::Unsupported("error.mirror_building_z"));
    let at = Point3::new(0.0, 0.0, 1.0);
    let try_it = |s: &mut Scene, node: NodeId| {
        let tile = only_tile(s);
        let before = everything(s, &doc(s).top_level_nodes());
        let what = Selection::Nodes(tile, vec![node]);
        assert_eq!(s.mirror(&what, at, Axis::Z, false), refused);
        assert_eq!(s.mirror(&what, at, Axis::Z, true), refused);
        assert_same(&everything(s, &doc(s).top_level_nodes()), &before);
    };

    // A footprint, a roofed solid, a windowed one.
    let mut s = scene();
    let footprint = prism(&mut s, [100.0, 100.0], [6.0, 5.0, 3.0], true);
    try_it(&mut s, footprint);
    let roofed = prism(&mut s, [120.0, 100.0], [6.0, 5.0, 3.0], false);
    let tile = only_tile(&s);
    let roofed = s
        .apply_roof(tile, object_of(roofed), RoofKind::Gable, 1.0, 0.0)
        .unwrap();
    try_it(&mut s, NodeId::Object(roofed));
    let holed = prism(&mut s, [140.0, 100.0], [6.0, 5.0, 3.0], false);
    let w = window(&mut s, object_of(holed), [0.0, -1.0, 0.0], 0.5);
    let holed = NodeId::Object(w.object);
    try_it(&mut s, holed);

    // Deep in a group, a component, and both.
    let grouped = s.group(tile, &[holed]).unwrap();
    try_it(&mut s, grouped);
    let component = s.make_component(tile, &[grouped]).unwrap();
    try_it(&mut s, component);
    let wrapped = s.group(tile, &[component]).unwrap();
    try_it(&mut s, wrapped);

    // Inside the building, with its group open.
    let mut s = scene();
    let group = house(&mut s);
    let tile = only_tile(&s);
    let o = solid_of(&s, group);
    s.enter(tile, group).unwrap();
    let what = Selection::Nodes(tile, vec![NodeId::Object(o)]);
    assert_eq!(s.mirror(&what, at, Axis::Z, false), refused);

    // A plain solid two groups down in a building's group, and that in a group.
    let mut s = scene();
    let group = house(&mut s);
    let tile = only_tile(&s);
    let plain = prism(&mut s, [130.0, 100.0], [2.0, 2.0, 2.0], false);
    let NodeId::Group(g) = group else { panic!() };
    let mut nested = doc(&s).clone();
    let (sub, _) = nested.group_nodes(&[plain]).unwrap();
    let mut around = nested.clone();
    let (outer, _) = around.group_nodes(&[NodeId::Group(sub)]).unwrap();
    let marks = nested
        .attr_get(&AttrTarget::Entity(EntityRef::Group(g)))
        .unwrap()
        .unwrap();
    around
        .attr_set(
            AttrTarget::Entity(EntityRef::Group(outer)),
            "wangungis",
            "building",
            marks["wangungis"]["building"].clone(),
        )
        .unwrap();
    let (top, _) = around.group_nodes(&[NodeId::Group(outer)]).unwrap();
    let mut project = Project::new(s.project().origin).unwrap();
    *project.tile_mut(tile).unwrap() = around;
    try_it(&mut Scene::new(project), NodeId::Group(top));

    // What is no building goes over, and twice comes back.
    let mut s = scene();
    let plain = prism(&mut s, [100.0, 100.0], [6.0, 5.0, 3.0], false);
    let tile = only_tile(&s);
    let what = Selection::Nodes(tile, vec![plain]);
    let before = everything(&s, &[plain]);
    s.mirror(&what, at, Axis::Z, false).unwrap();
    let flipped = reflected(&before, tile_local(&s, at), Axis::Z);
    assert_same(&everything(&s, &[plain]), &flipped);
    s.mirror(&what, at, Axis::Z, false).unwrap();
    assert_same(&everything(&s, &[plain]), &before);
}

#[test]
fn a_result_out_of_reach_changes_nothing() {
    let mut s = scene();
    let a = prism(&mut s, [100.0, 100.0], [6.0, 5.0, 3.0], false);
    let b = prism(&mut s, [120.0, 100.0], [6.0, 5.0, 3.0], false);
    let tile = only_tile(&s);
    let before = everything(&s, &[a, b]);
    let undo = |s: &mut Scene| {
        // The last step is still the second prism.
        s.undo().unwrap();
        assert_eq!(doc(s).top_level_nodes(), vec![a]);
        s.redo().unwrap();
    };
    let what = Selection::Nodes(tile, vec![a, b]);
    for (at, copy) in [(5e7, false), (-5e7, true), (20_000.0, false)] {
        let e = s.mirror(&what, Point3::new(at, at, 0.0), Axis::X, copy);
        assert!(
            matches!(
                e,
                Err(EditError::OutOfProject | EditError::OutOfTile { .. })
            ),
            "{e:?}"
        );
        assert_same(&everything(&s, &[a, b]), &before);
    }
    undo(&mut s);
}

#[test]
fn a_component_stays_one_and_its_siblings_stay_put() {
    let mut s = scene();
    let plain = prism(&mut s, [100.0, 100.0], [6.0, 5.0, 3.0], false);
    let tile = only_tile(&s);
    let first = s.make_component(tile, &[plain]).unwrap();
    s.copy(
        &Movable::Node { tile, node: first },
        &Transform::translation(Vec3::new(20.0, 0.0, 0.0)),
        std::num::NonZeroU32::MIN,
    )
    .unwrap();
    let second = *doc(&s)
        .top_level_nodes()
        .iter()
        .find(|&&n| n != first)
        .unwrap();
    let id = |n: NodeId| match n {
        NodeId::Instance(i) => i,
        _ => panic!("no component: {n:?}"),
    };
    let def = |s: &Scene, n: NodeId| doc(s).instance_def(id(n)).unwrap();
    let shape = |s: &Scene| {
        doc(s)
            .expanded_def_placements(def(s, second))
            .into_iter()
            .map(|(o, t)| solid(doc(s), o, t))
            .collect::<Vec<_>>()
    };
    let (still, inside) = (everything(&s, &[second]), shape(&s));
    let before = everything(&s, &[first]);
    let at = Point3::new(90.0, 90.0, 0.0);
    s.mirror(
        &Selection::One(Movable::Node { tile, node: first }),
        at,
        Axis::Y,
        false,
    )
    .unwrap();
    assert!(doc(&s).instance_pose(id(first)).unwrap().determinant() < 0.0);
    assert_eq!(def(&s, first), def(&s, second));
    assert_same(
        &everything(&s, &[first]),
        &reflected(&before, tile_local(&s, at), Axis::Y),
    );
    assert_same(&everything(&s, &[second]), &still);
    assert_same(&shape(&s), &inside);
}

/// The drawn edges of the tile, project-local, each as its sorted ends.
fn lines(s: &Scene) -> Vec<[[i64; 3]; 2]> {
    let mut out = Vec::new();
    for (key, d) in &s.project().tiles {
        let c = key.center();
        for id in d.visible_sketch_ids() {
            let sk = d.sketch(id).unwrap();
            for e in sk.edges().values() {
                let mut ends = [e.from, e.to].map(|v| {
                    let p = sk.vertices()[v].position;
                    [p.x + c[0], p.y + c[1], p.z + c[2]].map(|v| (v / TOL / 10.0).round() as i64)
                });
                ends.sort_unstable();
                out.push(ends);
            }
        }
    }
    out.sort_unstable();
    out
}

fn drawing(s: &Scene) -> Selection {
    let tile = only_tile(s);
    let d = doc(s);
    let id = d.visible_sketch_ids()[0];
    let sk = d.sketch(id).unwrap();
    let (island, i) = sk.islands().iter().next().unwrap();
    let segments = i
        .edges
        .iter()
        .map(|e| {
            let e = &sk.edges()[*e];
            (sk.vertices()[e.from].position, sk.vertices()[e.to].position)
        })
        .collect();
    Selection::One(Movable::Island {
        tile,
        sketch: id,
        island,
        segments,
    })
}

#[test]
fn a_drawing_is_mirrored_on_its_plane_and_off_it() {
    let square = |s: &mut Scene| {
        let z = Vec3::new(0.0, 0.0, 1.0);
        let plane = Plane::from_point_normal(Point3::ORIGIN, z).unwrap();
        let p = |x: f64, y: f64| Point3::new(x, y, 0.0);
        let ring = [p(10.0, 10.0), p(14.0, 10.0), p(14.0, 13.0), p(10.0, 10.0)];
        let segments: Vec<_> = ring.windows(2).map(|w| (w[0], w[1])).collect();
        let at = |q: Point3| Point3::new(q.x + 100.0, q.y + 100.0, q.z);
        let segments: Vec<_> = segments.iter().map(|&(a, b)| (at(a), at(b))).collect();
        s.draw(None, plane, &segments).unwrap();
    };
    let flip = |lines: &[[[i64; 3]; 2]], k: usize, at: f64| {
        let mut out: Vec<_> = lines
            .iter()
            .map(|e| {
                let mut ends = e.map(|mut p| {
                    p[k] = (2.0 * at / TOL / 10.0).round() as i64 - p[k];
                    p
                });
                ends.sort_unstable();
                ends
            })
            .collect();
        out.sort_unstable();
        out
    };
    // Across a plane square to the drawing, moving and copying, the copy clear of
    // it or meeting it along the side on the plane.
    for (x, copy, count) in [(90.0, false, 3), (90.0, true, 6), (114.0, true, 5)] {
        let mut s = scene();
        square(&mut s);
        let before = lines(&s);
        let what = drawing(&s);
        s.mirror(&what, Point3::new(x, 0.0, 0.0), Axis::X, copy)
            .unwrap();
        let mut want = flip(&before, 0, x);
        if copy {
            want.extend(before.clone());
            want.sort_unstable();
            want.dedup();
        }
        assert_eq!(want.len(), count);
        assert_eq!(lines(&s), want, "x {x} copy {copy}");
        s.undo().unwrap();
        assert_eq!(lines(&s), before);
        s.redo().unwrap();
        assert_eq!(lines(&s), want);
    }
    // Across a level plane above it: the drawing leaves the ground.
    for copy in [false, true] {
        let mut s = scene();
        square(&mut s);
        let before = lines(&s);
        let what = drawing(&s);
        s.mirror(&what, Point3::new(0.0, 0.0, 2.0), Axis::Z, copy)
            .unwrap();
        let mut want = flip(&before, 2, 2.0);
        if copy {
            want.extend(before.clone());
            want.sort_unstable();
        }
        assert_eq!(lines(&s), want);
        s.undo().unwrap();
        assert_eq!(lines(&s), before);
    }
}

/// A ray from a drone-height camera through `at`.
fn ray(at: [f64; 3]) -> PickRay {
    let origin = Point3::new(at[0] - 15.0, at[1] - 25.0, at[2] + 40.0);
    PickRay {
        origin,
        direction: Point3::new(at[0], at[1], at[2]) - origin,
    }
}

fn handle(t: &mut Tool, s: &mut Scene, input: Input) {
    t.handle(s, input).unwrap();
}

fn span(s: &Scene, k: usize) -> Vec<(i64, i64)> {
    let mut out: Vec<(i64, i64)> = s
        .project()
        .tiles
        .iter()
        .flat_map(|(key, d)| {
            d.visible_object_ids().into_iter().map(move |o| {
                let c = key.center()[k];
                let at = d.object(o).unwrap().vertices().values().map(|v| {
                    let p = [v.position.x, v.position.y, v.position.z][k] + c;
                    (p * 1000.0).round() as i64
                });
                (at.clone().min().unwrap(), at.max().unwrap())
            })
        })
        .collect();
    out.sort_unstable();
    out
}

/// The tool on a box from (100, 100) to (104, 103), 2 high.
#[test]
fn the_tool_mirrors_what_is_clicked_or_picked() {
    let mut s = scene();
    let node = prism(&mut s, [100.0, 100.0], [4.0, 3.0, 2.0], false);
    let mut t = Tool::mirror(0.01);
    assert!(t.can_copy() && !t.takes_enter() && !t.busy());
    assert_eq!(
        t.handle(&mut s, Input::Typed("3".into())),
        Err(EditError::Unsupported("error.click_object_first"))
    );
    // A click takes the box; nothing changes yet.
    handle(&mut t, &mut s, Input::Click(ray([102.0, 101.0, 2.0])));
    assert!(t.takes_enter() && t.busy());
    assert_eq!(span(&s, 0), [(100_000, 104_000)]);
    // The plane follows the pointer: its rim and the result are drawn.
    handle(&mut t, &mut s, Input::Hover(ray([110.0, 100.0, 0.0])));
    let drawn = &t.preview().lines;
    assert!(
        drawn
            .iter()
            .any(|(a, b)| a.x == b.x && (a.x - 110.0).abs() < TOL)
    );
    assert!(drawn.iter().any(|(a, _)| (a.x - 120.0).abs() < TOL));
    assert_eq!(
        t.handle(&mut s, Input::Typed("3".into())),
        Err(EditError::Unsupported("error.mirror_no_value"))
    );
    handle(&mut t, &mut s, Input::Click(ray([110.0, 100.0, 0.0])));
    assert_eq!(span(&s, 0), [(116_000, 120_000)]);
    assert!(!t.takes_enter(), "a clicked thing is let go");

    // Picked first: used at once, and it stays for the next one.
    let tile = only_tile(&s);
    let mut t = Tool::mirror(0.01);
    t.carry_selection(&s, Some((tile, vec![node])));
    assert!(t.takes_enter() && !t.busy());
    // Green axis, copy, and Enter for the middle.
    handle(&mut t, &mut s, Input::LockAxis(Axis::Y));
    handle(&mut t, &mut s, Input::LockAxis(Axis::Y));
    handle(&mut t, &mut s, Input::ToggleCopy);
    assert!(t.copying());
    handle(&mut t, &mut s, Input::Typed(String::new()));
    assert_eq!(span(&s, 0), [(116_000, 120_000), (116_000, 120_000)]);
    assert_eq!(span(&s, 1), [(100_000, 103_000), (100_000, 103_000)]);
    assert!(!t.copying() && t.takes_enter());
    // Red again, a click for the plane, moving this time.
    handle(&mut t, &mut s, Input::LockAxis(Axis::X));
    handle(&mut t, &mut s, Input::Click(ray([122.0, 110.0, 0.0])));
    assert_eq!(span(&s, 0), [(116_000, 120_000), (124_000, 128_000)]);
    handle(&mut t, &mut s, Input::Cancel);
    assert!(!t.takes_enter());
}
