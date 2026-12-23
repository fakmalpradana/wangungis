//! Scenes the export tests share (CityJSON and CityGML read the same ones).
#![allow(dead_code)]

use kernel::{
    AttrTarget, AttrValue, Document, EntityRef, NodeId, ObjectId, Plane, Point3, Transform, Vec3,
};
use wangungis_geo::Crs;
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::{Project, TileKey};
use wangungis_tools::{BooleanOp, OpeningKind, OpeningSpec, Prism, RoofKind, Scene};

pub const ORIGIN: ProjectOrigin = ProjectOrigin {
    epsg: 32749,
    origin: [430_000.123, 9_150_000.456, 12.0],
};

pub fn project() -> Project {
    Project::new(Some(ORIGIN)).unwrap()
}

/// A box of x..x+w, y..y+d, 0..h in tile-local meters; its top-level node.
pub fn add_box(doc: &mut Document, x: f64, y: f64, w: f64, d: f64, h: f64) -> NodeId {
    let p = |a: f64, b: f64| Point3::new(a, b, 0.0);
    let ring = [p(x, y), p(x + w, y), p(x + w, y + d), p(x, y + d)];
    let sk = doc.add_sketch(Plane::from_polygon(&ring).unwrap());
    let sketch = doc.sketch_mut(sk).unwrap();
    for k in 0..4 {
        sketch.add_segment(ring[k], ring[(k + 1) % 4]).unwrap();
    }
    let region = doc.extrudable_regions(sk).unwrap()[0];
    doc.extrude_region(sk, region, h).unwrap();
    *doc.top_level_nodes().last().unwrap()
}

pub fn rect(x: f64, y: f64, w: f64, d: f64) -> Vec<[f64; 2]> {
    vec![[x, y], [x + w, y], [x + w, y + d], [x, y + d]]
}

pub fn building(
    outer: Vec<[f64; 2]>,
    holes: Vec<Vec<[f64; 2]>>,
    h: f64,
    extra: &[(&str, AttrValue)],
) -> Prism {
    let mut attrs = vec![
        ("lod".to_owned(), AttrValue::Int(1)),
        ("class".to_owned(), AttrValue::Text("Building".into())),
        ("height_m".to_owned(), AttrValue::Float(h)),
    ];
    attrs.extend(extra.iter().map(|(k, v)| ((*k).to_owned(), v.clone())));
    Prism {
        outer,
        holes,
        height: h,
        attrs,
    }
}

/// Footprints for [`roofed`], from `(x, 0)`: 10 x 6 rectangle, L, U and a
/// 20 x 16 block with a courtyard.
pub fn l_outline(x: f64) -> Vec<[f64; 2]> {
    vec![
        [x, 0.0],
        [x + 12.0, 0.0],
        [x + 12.0, 5.0],
        [x + 5.0, 5.0],
        [x + 5.0, 12.0],
        [x, 12.0],
    ]
}

pub fn u_outline(x: f64) -> Vec<[f64; 2]> {
    vec![
        [x, 0.0],
        [x + 16.0, 0.0],
        [x + 16.0, 10.0],
        [x + 11.0, 10.0],
        [x + 11.0, 4.0],
        [x + 5.0, 4.0],
        [x + 5.0, 10.0],
        [x, 10.0],
    ]
}

/// Twelve buildings, 4 m to the eave, with a 2.5 m ridge (flat has none), side
/// by side in one tile: a 10 x 6 m rectangle with each roof kind, an L with a
/// hip roof, a U with a gable roof, and a block with a courtyard with a flat
/// roof and with a hip roof, an L with a flat, a shed and a gable roof, and a rectangle with a
/// mansard roof. Their `id` is the name used by the tests.
pub type Plan = (&'static str, RoofKind, Vec<[f64; 2]>, Vec<Vec<[f64; 2]>>);

/// Eave height (m) and ridge height (m) of [`roofed`].
pub const EAVE: f64 = 4.0;
pub const RIDGE: f64 = 2.5;

pub fn roof_plan() -> Vec<Plan> {
    let courtyard = |x: f64| {
        let mut hole = rect(x + 6.0, 5.0, 8.0, 6.0);
        hole.reverse();
        (rect(x, 0.0, 20.0, 16.0), vec![hole])
    };
    vec![
        ("flat", RoofKind::Flat, rect(0.0, 0.0, 10.0, 6.0), vec![]),
        ("shed", RoofKind::Shed, rect(20.0, 0.0, 10.0, 6.0), vec![]),
        ("gable", RoofKind::Gable, rect(40.0, 0.0, 10.0, 6.0), vec![]),
        ("hip", RoofKind::Hip, rect(60.0, 0.0, 10.0, 6.0), vec![]),
        ("l-hip", RoofKind::Hip, l_outline(80.0), vec![]),
        ("u-gable", RoofKind::Gable, u_outline(100.0), vec![]),
        (
            "courtyard-flat",
            RoofKind::Flat,
            courtyard(130.0).0,
            courtyard(130.0).1,
        ),
        (
            "courtyard-hip",
            RoofKind::Hip,
            courtyard(160.0).0,
            courtyard(160.0).1,
        ),
        ("l-flat", RoofKind::Flat, l_outline(200.0), vec![]),
        ("l-shed", RoofKind::Shed, l_outline(220.0), vec![]),
        ("l-gable", RoofKind::Gable, l_outline(240.0), vec![]),
        (
            "mansard",
            RoofKind::Mansard,
            rect(260.0, 0.0, 10.0, 6.0),
            vec![],
        ),
        // 0.5 m eave overhang (see `OVERHANG_ID`): soffit with a hole.
        (
            OVERHANG_ID,
            RoofKind::Gable,
            rect(280.0, 0.0, 10.0, 6.0),
            vec![],
        ),
    ]
}

/// The building of [`roof_plan`] roofed with a 0.5 m eave overhang.
pub const OVERHANG_ID: &str = "gable-overhang";
pub const OVERHANG_M: f64 = 0.5;

pub fn roofed() -> Scene {
    let mut s = Scene::new(project());
    let plan = roof_plan();
    let prisms: Vec<Prism> = plan
        .iter()
        .map(|(id, _, outer, holes)| {
            building(
                outer.clone(),
                holes.clone(),
                EAVE,
                &[("id", AttrValue::Text((*id).into()))],
            )
        })
        .collect();
    let r = s.add_footprints(&prisms).unwrap();
    assert_eq!((r.added, r.failed.len()), (plan.len(), 0), "{:?}", r.failed);
    let key = TileKey::ORIGIN;
    let objs: Vec<_> = s.project().tiles[&key]
        .top_level_nodes()
        .into_iter()
        .filter_map(|n| match n {
            NodeId::Object(o) => Some(o),
            _ => None,
        })
        .collect();
    for o in objs {
        let id = match s.project().tiles[&key]
            .attr_get(&AttrTarget::Entity(EntityRef::Object(o)))
            .unwrap()
            .unwrap()["wangungis"]["id"]
            .clone()
        {
            AttrValue::Text(t) => t,
            other => panic!("{other:?}"),
        };
        let kind = plan.iter().find(|p| p.0 == id).unwrap().1;
        let oh = if id == OVERHANG_ID { OVERHANG_M } else { 0.0 };
        s.apply_roof(key, o, kind, RIDGE, oh).unwrap();
    }
    s
}

/// A hip-roofed L building plus a box, as a union and as a corner notch.
pub fn boolean_scenes() -> Vec<(&'static str, Scene)> {
    let l = vec![
        [0.0, 0.0],
        [20.0, 0.0],
        [20.0, 8.0],
        [8.0, 8.0],
        [8.0, 20.0],
        [0.0, 20.0],
    ];
    let make = |wing: Vec<[f64; 2]>, h: f64, op: BooleanOp| {
        let mut s = Scene::new(project());
        let id = [("id", AttrValue::Text("b-1".into()))];
        s.add_footprints(&[building(l.clone(), vec![], EAVE, &id)])
            .unwrap();
        let (key, a) = s
            .project()
            .tiles
            .iter()
            .next()
            .map(|(k, d)| (*k, d.visible_object_ids()[0]))
            .unwrap();
        let a = s.apply_roof(key, a, RoofKind::Hip, RIDGE, 0.0).unwrap();
        s.add_footprints(&[building(wing, vec![], h, &[])]).unwrap();
        let b = *s.project().tiles[&key].visible_object_ids().last().unwrap();
        s.boolean((key, a), (key, b), op).unwrap();
        s
    };
    vec![
        (
            "boolean-union",
            make(rect(18.0, 2.0, 8.0, 4.0), 3.0, BooleanOp::Union),
        ),
        (
            "boolean-notch",
            make(rect(14.0, -2.0, 10.0, 6.0), 9.0, BooleanOp::Subtract),
        ),
    ]
}

/// One opening with its middle at `at` (tile-local, on a wall of `object` looking
/// along `out`); the sill comes from the kind. The solid's id afterwards.
pub fn add_opening(
    s: &mut Scene,
    object: ObjectId,
    out: [f64; 3],
    at: [f64; 2],
    kind: OpeningKind,
) -> ObjectId {
    let key = TileKey::ORIGIN;
    let out = Vec3::new(out[0], out[1], out[2]);
    let solid = s.project().tiles[&key].object(object).unwrap();
    // The wall through `at`, not the back of an earlier recess.
    let wall = solid
        .faces()
        .iter()
        .find(|(_, f)| {
            let p = solid.loop_positions(f.outer_loop).next().unwrap();
            f.plane.normal().dot(out) > 0.999
                && (p - Point3::new(at[0], at[1], 0.0)).dot(out).abs() < 1e-6
        })
        .map(|(id, _)| id)
        .expect("wall");
    let at = Point3::new(at[0], at[1], 1.5);
    s.add_opening(key, object, wall, at, OpeningSpec::new(kind))
        .unwrap()
        .object
}

pub const FRONT: [f64; 3] = [0.0, -1.0, 0.0];
pub const BACK: [f64; 3] = [0.0, 1.0, 0.0];
pub const LEFT: [f64; 3] = [-1.0, 0.0, 0.0];

/// Two windows and a door in front, two windows behind, on a 10 x 8 solid
/// standing at `(x, 0)`.
pub fn openings(s: &mut Scene, mut object: ObjectId, x: f64) -> ObjectId {
    use OpeningKind::{Door, Window};
    for (out, dx, y, kind) in [
        (FRONT, 2.0, 0.0, Window),
        (FRONT, 5.0, 0.0, Door),
        (FRONT, 8.0, 0.0, Window),
        (BACK, 3.0, 8.0, Window),
        (BACK, 7.0, 8.0, Window),
    ] {
        object = add_opening(s, object, out, [x + dx, y], kind);
    }
    object
}

/// The last object of the origin tile.
pub fn last_object(s: &Scene) -> ObjectId {
    *s.project().tiles[&TileKey::ORIGIN]
        .visible_object_ids()
        .last()
        .unwrap()
}

/// A 10 x 8 x 6 m box without any attribute, with 4 windows and a door.
pub fn lod3_house() -> Scene {
    let mut p = project();
    add_box(
        p.tile_mut(TileKey::ORIGIN).unwrap(),
        0.0,
        0.0,
        10.0,
        8.0,
        6.0,
    );
    let mut s = Scene::new(p);
    let o = last_object(&s);
    openings(&mut s, o, 0.0);
    s
}

/// A gable building (eaves at 6 m) with windows, one in a gable end, and a door;
/// `overhang` in m.
pub fn lod3_gable(overhang: f64) -> Scene {
    let mut s = Scene::new(project());
    s.add_footprints(&[building(rect(0.0, 0.0, 10.0, 8.0), vec![], 6.0, &[])])
        .unwrap();
    let o = last_object(&s);
    let o = s
        .apply_roof(TileKey::ORIGIN, o, RoofKind::Gable, RIDGE, overhang)
        .unwrap();
    let o = openings(&mut s, o, 0.0);
    add_opening(&mut s, o, LEFT, [0.0, 4.0], OpeningKind::Window);
    s
}

/// The scenes both exports are written and read back from: name, project, target CRS.
pub fn cube() -> Project {
    let mut cube = project();
    add_box(
        cube.tile_mut(TileKey::ORIGIN).unwrap(),
        1.0,
        2.0,
        5.0,
        4.0,
        3.0,
    );
    cube
}

pub fn samples() -> Vec<(&'static str, Scene, Option<Crs>)> {
    let mut out = Vec::new();
    out.push(("cube", Scene::new(cube()), None));

    let mut tiles = project();
    for (k, x, y) in [
        (TileKey { i: 1, j: 0 }, 10.0, 20.0),
        (TileKey { i: -2, j: 3 }, -30.0, 5.0),
        (TileKey::ORIGIN, 1.0, 1.0),
    ] {
        add_box(tiles.tile_mut(k).unwrap(), x, y, 5.0, 4.0, 3.0);
    }
    out.push(("multi-tile", Scene::new(tiles), None));

    let mut s = Scene::new(project());
    let mut hole = rect(30.0, 5.0, 12.0, 12.0);
    hole.reverse();
    s.add_footprints(&[building(rect(20.0, 0.0, 30.0, 30.0), vec![hole], 6.0, &[])])
        .unwrap();
    out.push(("courtyard", s, None));

    let mut s = Scene::new(project());
    let city: Vec<Prism> = (0..50)
        .map(|n| {
            let (i, j) = (f64::from(n % 10), f64::from(n / 10));
            let id = [("id", AttrValue::Text(format!("c{n}")))];
            building(
                rect(
                    i * 40.0 - 200.0,
                    j * 40.0 - 100.0,
                    15.0 + f64::from(n % 7),
                    12.0,
                ),
                vec![],
                4.0 + f64::from(n % 5),
                &id,
            )
        })
        .collect();
    assert_eq!(s.add_footprints(&city).unwrap().added, 50);
    out.push(("city", s, None));

    let mut inst = project();
    let doc = inst.tile_mut(TileKey::ORIGIN).unwrap();
    let c = add_box(doc, 100.0, 0.0, 2.0, 2.0, 2.0);
    let (def, _, _) = doc.make_component(&[c]).unwrap();
    doc.place_instance(def, Transform::translation(Vec3::new(50.0, 0.0, 0.0)))
        .unwrap();
    doc.place_instance(def, Transform::scale(Vec3::new(-1.0, 1.0, 1.0)))
        .unwrap();
    out.push(("instance", Scene::new(inst), None));
    out.push(("roofs", roofed(), None));
    for (name, s) in boolean_scenes() {
        out.push((name, s, None));
    }

    // Attributes of every kind, ids that need sanitizing, a generic (no class) object.
    let mut s = Scene::new(project());
    let weird = building(
        rect(0.0, 0.0, 10.0, 8.0),
        vec![],
        9.5,
        &[
            ("id", AttrValue::Text("b 7/<&>".into())),
            ("attr.name", AttrValue::Text("Balai \"Kota\" & <co>".into())),
            ("attr.floors", AttrValue::Int(-3)),
            ("attr.area", AttrValue::Float(80.25)),
            ("attr.listed", AttrValue::Bool(true)),
            ("attr.none", AttrValue::Null),
            (
                "attr.tags",
                AttrValue::List(vec![AttrValue::Int(1), AttrValue::Text("x".into())]),
            ),
        ],
    );
    let digit = building(
        rect(20.0, 0.0, 6.0, 6.0),
        vec![],
        3.0,
        &[("id", AttrValue::Text("7up".into()))],
    );
    let clash = building(
        rect(40.0, 0.0, 6.0, 6.0),
        vec![],
        3.0,
        &[("id", AttrValue::Text("b_7____".into()))],
    );
    let generic = Prism {
        attrs: vec![("attr.note".to_owned(), AttrValue::Text("plain".into()))],
        ..building(rect(60.0, 0.0, 6.0, 6.0), vec![], 3.0, &[])
    };
    assert_eq!(
        s.add_footprints(&[weird, digit, clash, generic])
            .unwrap()
            .added,
        4
    );
    out.push(("attributes", s, None));

    out.push(("lod3-house", lod3_house(), None));
    out.push(("lod3-gable", lod3_gable(0.0), None));

    out.push((
        "cube-utm48s",
        Scene::new(cube()),
        Some(Crs::from_epsg(32748).unwrap()),
    ));
    out
}

/// The only solid-free way to a wall: the longest vertical face without a label.
pub fn front_wall(s: &Scene, key: TileKey, o: ObjectId) -> (kernel::FaceId, Point3, Vec3, f64) {
    let doc = &s.project().tiles[&key];
    let solid = doc.object(o).unwrap();
    solid
        .faces()
        .iter()
        .filter(|&(f, face)| {
            face.plane.normal().z.abs() < 1e-6 && doc.face_material(o, f).is_none()
        })
        .map(|(id, face)| {
            let n = face.plane.normal();
            // Along the wall, to the right seen from outside.
            let along = Vec3::new(-n.y, n.x, 0.0).normalized().unwrap();
            let ring: Vec<Point3> = solid.loop_positions(face.outer_loop).collect();
            let u = |p: &Point3| (*p - ring[0]).dot(along);
            let (lo, hi) = ring
                .iter()
                .map(u)
                .fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(x), b.max(x)));
            let z = ring.iter().map(|p| p.z).fold(f64::MAX, f64::min);
            let start = ring[0] + along * lo;
            (id, Point3::new(start.x, start.y, z), along, hi - lo)
        })
        .max_by(|a, b| a.3.total_cmp(&b.3))
        .expect("a wall")
}

/// The solids in the building group of `o`, the group among them.
pub fn group_solids(s: &Scene, key: TileKey, group: kernel::GroupId) -> Vec<ObjectId> {
    s.project().tiles[&key]
        .group_members(group)
        .unwrap()
        .into_iter()
        .filter_map(|n| match n {
            NodeId::Object(o) => Some(o),
            _ => None,
        })
        .collect()
}

pub fn group_parts(s: &Scene, key: TileKey, group: kernel::GroupId) -> Vec<NodeId> {
    s.project().tiles[&key]
        .group_members(group)
        .unwrap()
        .into_iter()
        .filter(|n| matches!(n, NodeId::Instance(_)))
        .collect()
}

pub fn balcony() -> wangungis_tools::Part {
    wangungis_tools::Part::Balcony {
        width: 2.4,
        depth: 1.2,
        slab: 0.15,
        parapet_height: 1.0,
        parapet_thickness: 0.1,
    }
}

pub struct House {
    pub s: Scene,
    pub group: kernel::GroupId,
}

/// A 10 x 8 m gable house "h" with a door and windows all round, two balconies on
/// its front (LOD 3), and LOD 2 and 1 made of it; LOD 3 shown.
pub fn lod_house() -> House {
    let mut s = Scene::new(project());
    let key = TileKey::ORIGIN;
    s.add_footprints(&[building(
        rect(0.0, 0.0, 10.0, 8.0),
        vec![],
        6.0,
        &[("id", AttrValue::Text("h".into()))],
    )])
    .unwrap();
    let o = last_object(&s);
    let o = s.apply_roof(key, o, RoofKind::Gable, RIDGE, 0.0).unwrap();
    let wall = front_wall(&s, key, o).0;
    let spec = wangungis_tools::FacadeSpec {
        floor_height: 3.0,
        window: OpeningSpec::new(OpeningKind::Window),
        gap: 1.2,
        margin: 0.8,
        door: Some(OpeningSpec::new(OpeningKind::Door)),
    };
    s.add_facade(key, o, wall, &spec, true).unwrap();
    let o = last_object(&s);
    let (_, start, along, len) = front_wall(&s, key, o);
    let outward = Vec3::new(along.y, -along.x, 0.0);
    for u in [0.25, 0.75] {
        let at = start + along * (u * len) + Vec3::new(0.0, 0.0, 3.0);
        let place = wangungis_tools::PartPlace {
            tile: key,
            object: Some(o),
            at,
            outward,
        };
        s.add_part(&place, &balcony()).unwrap();
    }
    s.make_lower_lods(key, NodeId::Object(o)).unwrap();
    let group = s.project().tiles[&key]
        .node_parent(NodeId::Object(o))
        .unwrap();
    House { s, group }
}

/// A gable house `h` with LOD 1 and 2, and no opening.
pub fn lod_two_house() -> (Scene, kernel::GroupId) {
    let mut s = Scene::new(project());
    let key = TileKey::ORIGIN;
    s.add_footprints(&[building(
        rect(0.0, 0.0, 10.0, 8.0),
        vec![],
        6.0,
        &[("id", AttrValue::Text("h".into()))],
    )])
    .unwrap();
    let o = last_object(&s);
    let o = s.apply_roof(key, o, RoofKind::Gable, RIDGE, 0.0).unwrap();
    s.make_lower_lods(key, NodeId::Object(o)).unwrap();
    let group = s.project().tiles[&key]
        .node_parent(NodeId::Object(o))
        .unwrap();
    (s, group)
}

/// The solid of `lod` among `solids`.
pub fn of_lod(s: &Scene, key: TileKey, group: kernel::GroupId, lod: u8) -> ObjectId {
    group_solids(s, key, group)
        .into_iter()
        .find(|&o| wangungis_scene::project::lod_rep(&s.project().tiles[&key], o) == Some(lod))
        .unwrap()
}
