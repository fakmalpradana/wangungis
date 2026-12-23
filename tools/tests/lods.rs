//! Lower levels of detail of a building, and showing one (spec v0.4 LOD3,
//! sections 4 and 5).

use inference::{ApertureMode, ElementRef, PickRay, SnapKind, SnapQuery, SnapSource, SnapWeights};
use kernel::{
    AttrTarget, AttrValue, Document, EntityRef, FaceId, GroupId, NodeId, ObjectId, Point3,
    Transform, Vec3, WatertightState,
};
use proptest::prelude::*;
use wangungis_lod::Part;
use wangungis_scene::project::{Project, TileKey, lod_rep, node_visible};
use wangungis_scene::{NS, ProjectOrigin};
use wangungis_tools::{
    BuildingLods, EditError, FacadeSpec, HalfSpace, Movable, OpeningKind, OpeningSpec, Paint,
    PartPlace, Prism, RoofKind, Scene,
};

/// Relative tolerance on a volume or an area.
const REL: f64 = 1e-6;

const HOUSE: [[f64; 2]; 4] = [[10.0, 10.0], [20.0, 10.0], [20.0, 16.0], [10.0, 16.0]];
const L: [[f64; 2]; 6] = [
    [10.0, 10.0],
    [22.0, 10.0],
    [22.0, 15.0],
    [16.0, 15.0],
    [16.0, 20.0],
    [10.0, 20.0],
];

fn scene() -> Scene {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.123, 9_150_000.456, 12.5],
    };
    Scene::new(Project::new(Some(origin)).unwrap())
}

fn unsupported(key: &'static str) -> EditError {
    EditError::Unsupported(key)
}

fn doc(s: &Scene, key: TileKey) -> &Document {
    &s.project().tiles[&key]
}

/// One building of 3 m on `outer`, with `holes`.
fn built(outer: &[[f64; 2]], holes: &[&[[f64; 2]]]) -> (Scene, TileKey, ObjectId) {
    let mut s = scene();
    let report = s
        .add_footprints(&[Prism {
            outer: outer.to_vec(),
            holes: holes.iter().map(|h| h.to_vec()).collect(),
            height: 3.0,
            attrs: vec![("class".into(), AttrValue::Text("Building".into()))],
        }])
        .unwrap();
    assert_eq!(report.added, 1);
    let key = *s.project().tiles.keys().next().unwrap();
    let o = doc(&s, key).visible_object_ids()[0];
    (s, key, o)
}

fn facing(s: &Scene, key: TileKey, o: ObjectId, dir: [f64; 3]) -> FaceId {
    let object = doc(s, key).object(o).unwrap();
    let dir = Vec3::new(dir[0], dir[1], dir[2]).normalized().unwrap();
    let out = |f: FaceId| {
        let ring = object.faces()[f].outer_loop;
        (object.loop_positions(ring).next().unwrap() - Point3::ORIGIN).dot(dir)
    };
    object
        .faces()
        .iter()
        .filter(|(_, f)| f.plane.normal().dot(dir) > 0.999)
        .map(|(id, _)| id)
        .max_by(|&a, &b| out(a).total_cmp(&out(b)))
        .unwrap()
}

fn facade(door: bool) -> FacadeSpec {
    FacadeSpec {
        floor_height: 3.0,
        window: OpeningSpec::new(OpeningKind::Window),
        gap: 1.2,
        margin: 0.8,
        door: door.then(|| OpeningSpec::new(OpeningKind::Door)),
    }
}

/// Roofs the solid, then windows all round and a door in the front; the solid
/// after both.
fn house(
    s: &mut Scene,
    key: TileKey,
    mut o: ObjectId,
    roof: Option<(RoofKind, f64, f64)>,
    spec: Option<FacadeSpec>,
) -> ObjectId {
    if let Some((kind, ridge, overhang)) = roof {
        o = s.apply_roof(key, o, kind, ridge, overhang).unwrap();
    }
    if let Some(spec) = spec {
        let wall = facing(s, key, o, [0.0, -1.0, 0.0]);
        s.add_facade(key, o, wall, &spec, true).unwrap();
        o = *doc(s, key).visible_object_ids().last().unwrap();
    }
    o
}

fn group_of(s: &Scene, key: TileKey, o: ObjectId) -> GroupId {
    doc(s, key).node_parent(NodeId::Object(o)).expect("grouped")
}

fn solids(s: &Scene, key: TileKey, group: GroupId) -> Vec<ObjectId> {
    doc(s, key)
        .group_members(group)
        .unwrap()
        .into_iter()
        .filter_map(|n| match n {
            NodeId::Object(o) => Some(o),
            _ => None,
        })
        .collect()
}

fn rep(s: &Scene, key: TileKey, group: GroupId, lod: u8) -> ObjectId {
    let found: Vec<_> = solids(s, key, group)
        .into_iter()
        .filter(|&o| lod_rep(doc(s, key), o) == Some(lod))
        .collect();
    assert_eq!(found.len(), 1, "one solid of LOD {lod}");
    found[0]
}

/// Which levels are visible in the building.
fn visible(s: &Scene, key: TileKey, group: GroupId) -> Vec<u8> {
    let d = doc(s, key);
    let mut out: Vec<u8> = solids(s, key, group)
        .into_iter()
        .filter(|&o| node_visible(d, NodeId::Object(o)))
        .map(|o| lod_rep(d, o).unwrap_or(0))
        .collect();
    out.sort_unstable();
    out
}

fn rings(s: &Scene, key: TileKey, o: ObjectId) -> Vec<Vec<Vec<Point3>>> {
    let object = doc(s, key).object(o).unwrap();
    object
        .faces()
        .values()
        .map(|f| {
            std::iter::once(f.outer_loop)
                .chain(f.inner_loops.iter().copied())
                .map(|l| object.loop_positions(l).collect())
                .collect()
        })
        .collect()
}

fn volume(s: &Scene, key: TileKey, o: ObjectId) -> f64 {
    let mut six = 0.0;
    for ring in rings(s, key, o).iter().flatten() {
        // From a corner of the solid's own, so that big coordinates cancel.
        let a = ring[0] - Point3::ORIGIN;
        for k in 1..ring.len() - 1 {
            let b = ring[k] - Point3::ORIGIN;
            six += a.dot(b.cross(ring[k + 1] - Point3::ORIGIN));
        }
    }
    six / 6.0
}

fn z_range(s: &Scene, key: TileKey, o: ObjectId) -> (f64, f64) {
    rings(s, key, o)
        .iter()
        .flatten()
        .flatten()
        .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.z), b.max(p.z)))
}

/// The plan area of the flat faces at the top.
fn top_area(s: &Scene, key: TileKey, o: ObjectId) -> f64 {
    let top = z_range(s, key, o).1;
    rings(s, key, o)
        .iter()
        .filter(|face| face.iter().flatten().all(|p| (p.z - top).abs() < 1e-9))
        .flatten()
        .map(|r| {
            (0..r.len())
                .map(|k| {
                    let (a, b) = (r[k] - r[0], r[(k + 1) % r.len()] - r[0]);
                    (a.x * b.y - b.x * a.y) / 2.0
                })
                .sum::<f64>()
        })
        .sum()
}

/// The corners of every face, on a 1 um grid: a shape without ids.
fn shape(s: &Scene, key: TileKey, o: ObjectId) -> Vec<Vec<[i64; 3]>> {
    let mut out: Vec<Vec<[i64; 3]>> = rings(s, key, o)
        .iter()
        .flatten()
        .map(|r| {
            let mut q: Vec<_> = r
                .iter()
                .map(|p| [p.x, p.y, p.z].map(|c| (c * 1e6).round() as i64))
                .collect();
            q.sort_unstable();
            q
        })
        .collect();
    out.sort();
    out
}

fn close(got: f64, want: f64) {
    assert!(
        (got - want).abs() <= REL * want.abs().max(1.0),
        "{got} {want}"
    );
}

fn sound(s: &Scene, key: TileKey, o: ObjectId) {
    let object = doc(s, key).object(o).unwrap();
    assert_eq!(object.watertight(), WatertightState::Watertight);
    object.validate().unwrap();
}

fn steps(s: &Scene) -> usize {
    s.project().tiles.values().map(|d| d.undo_depth()).sum()
}

fn text(s: &Scene, key: TileKey, o: ObjectId, attr: &str) -> Option<AttrValue> {
    let on = AttrTarget::Entity(EntityRef::Object(o));
    doc(s, key).attr_get(&on).ok()??.get(NS)?.get(attr).cloned()
}

fn make(s: &mut Scene, key: TileKey, o: ObjectId) -> (GroupId, BuildingLods) {
    let lods = s.make_lower_lods(key, NodeId::Object(o)).unwrap();
    let group = group_of(s, key, o);
    for o in solids(s, key, group) {
        sound(s, key, o);
    }
    (group, lods)
}

const ALL: BuildingLods = BuildingLods {
    present: [true; 3],
    shown: 3,
};

#[test]
fn a_gable_house_with_windows_and_a_door() {
    let (mut s, key, o) = built(&HOUSE, &[]);
    let gable = house(&mut s, key, o, Some((RoofKind::Gable, 2.0, 0.0)), None);
    let plain = shape(&s, key, gable);
    let o = house(&mut s, key, gable, None, Some(facade(true)));
    let detailed = shape(&s, key, o);
    assert!(volume(&s, key, o) < 240.0 - 0.5, "openings cut");
    assert_eq!(
        s.building_lods(key, NodeId::Object(o)),
        Some(BuildingLods {
            present: [false, false, true],
            shown: 3
        })
    );
    let before = (steps(&s), s.project().save());

    let (group, lods) = make(&mut s, key, o);
    assert_eq!(lods, ALL);
    assert_eq!(steps(&s), before.0 + 1, "one undo step");
    assert_eq!(rep(&s, key, group, 3), o, "the source stays as it is");
    assert_eq!(shape(&s, key, o), detailed);
    let (two, one) = (rep(&s, key, group, 2), rep(&s, key, group, 1));
    assert_eq!(shape(&s, key, two), plain, "LOD 2 is the gable house again");
    close(volume(&s, key, two), 240.0);
    // Eave 3 and half the ridge of 2.
    assert_eq!(z_range(&s, key, one), (0.0, 4.0));
    close(volume(&s, key, one), 240.0);
    close(top_area(&s, key, one), 60.0);
    assert_eq!(rings(&s, key, one).len(), 6, "a plain box");
    assert_eq!(visible(&s, key, group), [3]);

    assert_eq!(
        text(&s, key, one, "attr.lod1_height"),
        Some(AttrValue::Text("mean_roof".into()))
    );
    assert_eq!(text(&s, key, one, "roof"), None);
    assert_eq!(text(&s, key, one, "lod"), Some(AttrValue::Int(1)));
    assert_eq!(
        text(&s, key, two, "roof"),
        Some(AttrValue::Text("gable".into()))
    );
    for o in [o, two, one] {
        assert_eq!(
            text(&s, key, o, "class"),
            Some(AttrValue::Text("Building".into()))
        );
    }

    // Undo and redo, with the view as it was.
    let after = s.project().save();
    s.undo().unwrap();
    assert_eq!(s.project().save(), before.1);
    s.redo().unwrap();
    assert_eq!(s.project().save(), after);
    assert_eq!(visible(&s, key, group), [3]);

    let loaded = Scene::new(Project::open(&after).unwrap());
    let top = loaded.project().tiles[&key].top_level_nodes();
    assert_eq!(top.len(), 1, "one building");
    assert_eq!(loaded.building_lods(key, top[0]), Some(ALL));
}

/// Without an overhang the mean height of the roof over the plan is its volume
/// over the plan's area, so LOD 1 holds as much as LOD 2.
#[test]
fn every_roof_gives_a_block_of_its_own_volume() {
    for (kind, ridge, height) in [
        (RoofKind::Flat, 0.0, Some(3.0)),
        (RoofKind::Shed, 2.0, Some(4.0)),
        // V = h w (3 l - w) / 6 = 48 over 60 m2.
        (RoofKind::Hip, 2.0, Some(3.8)),
        (RoofKind::Mansard, 2.0, None),
    ] {
        let (mut s, key, o) = built(&HOUSE, &[]);
        let o = house(
            &mut s,
            key,
            o,
            Some((kind, ridge, 0.0)),
            Some(facade(false)),
        );
        let (group, _) = make(&mut s, key, o);
        let (two, one) = (rep(&s, key, group, 2), rep(&s, key, group, 1));
        close(volume(&s, key, one), volume(&s, key, two));
        close(top_area(&s, key, one), 60.0);
        if let Some(height) = height {
            close(z_range(&s, key, one).1, height);
        }
    }
}

#[test]
fn an_overhang_is_not_in_the_outline() {
    let (mut s, key, o) = built(&HOUSE, &[]);
    let o = house(&mut s, key, o, Some((RoofKind::Gable, 2.0, 0.5)), None);
    // The slopes run from the eaves' edge to the ridge, evenly over the plan.
    let up: Vec<f64> = rings(&s, key, o)
        .iter()
        .flat_map(|f| {
            let n = (f[0][1] - f[0][0]).cross(f[0][2] - f[0][0]);
            let slope = n.z > 1e-3 && n.x.hypot(n.y) > 1e-3;
            f[0].iter().filter(move |_| slope).map(|p| p.z)
        })
        .collect();
    let (lo, hi) = up
        .iter()
        .fold((f64::MAX, f64::MIN), |(a, b), &z| (a.min(z), b.max(z)));
    let (group, lods) = make(&mut s, key, o);
    assert_eq!(
        lods,
        BuildingLods {
            present: [true, true, false],
            shown: 2
        }
    );
    assert_eq!(rep(&s, key, group, 2), o);
    let one = rep(&s, key, group, 1);
    assert_eq!(text(&s, key, one, "roof_overhang"), None);
    assert!(text(&s, key, o, "roof_overhang").is_some(), "source");
    close(top_area(&s, key, one), 60.0);
    close(z_range(&s, key, one).1, (lo + hi) / 2.0);
}

/// Outer ring, courtyards, plan area.
type Plan<'a> = (&'a [[f64; 2]], &'a [&'a [[f64; 2]]], f64);

#[test]
fn l_and_courtyard_keep_their_outline() {
    const YARD: [[f64; 2]; 4] = [[13.0, 12.0], [17.0, 12.0], [17.0, 14.0], [13.0, 14.0]];
    let cases: [Plan; 2] = [(&L, &[], 90.0), (&HOUSE, &[&YARD], 52.0)];
    for (outer, holes, area) in cases {
        for roof in [None, Some((RoofKind::Hip, 1.5, 0.0))] {
            let (mut s, key, o) = built(outer, holes);
            let o = house(&mut s, key, o, roof, Some(facade(true)));
            let (group, _) = make(&mut s, key, o);
            let (two, one) = (rep(&s, key, group, 2), rep(&s, key, group, 1));
            close(top_area(&s, key, one), area);
            close(volume(&s, key, one), volume(&s, key, two));
            if roof.is_none() {
                close(volume(&s, key, two), 3.0 * area);
                assert_eq!(rings(&s, key, two).iter().flatten().count(), {
                    let (s, key, o) = built(outer, holes);
                    rings(&s, key, o).iter().flatten().count()
                });
            }
        }
    }
}

#[test]
fn a_posed_group_is_generalised_where_it_stands() {
    let (mut s, key, o) = built(&HOUSE, &[]);
    let o = house(
        &mut s,
        key,
        o,
        Some((RoofKind::Gable, 2.0, 0.0)),
        Some(facade(true)),
    );
    // A balcony puts it in a group, which is then turned and moved.
    let place = PartPlace {
        tile: key,
        object: Some(o),
        at: {
            let c = key.center();
            Point3::new(15.0 - c[0], 16.0 - c[1], 2.0 - c[2])
        },
        outward: Vec3::new(0.0, 1.0, 0.0),
    };
    let part = s.add_part(&place, &balcony()).unwrap();
    let group = group_of(&s, key, o);
    let c = Point3::new(15.0, 13.0, 0.0);
    let turn = Transform::translation(Point3::ORIGIN - c)
        .then(&Transform::rotation(Vec3::new(0.0, 0.0, 1.0), 0.7).unwrap())
        .then(&Transform::translation(
            c - Point3::ORIGIN + Vec3::new(30.0, 5.0, 1.0),
        ));
    s.transform_nodes(key, &[NodeId::Group(group)], &turn)
        .unwrap();
    let lods = s.make_lower_lods(key, NodeId::Group(group)).unwrap();
    assert_eq!(lods, ALL);
    let one = rep(&s, key, group, 1);
    let (lo, hi) = z_range(&s, key, one);
    close(lo, 1.0);
    close(hi, 5.0);
    close(volume(&s, key, one), 240.0);
    close(volume(&s, key, rep(&s, key, group, 2)), 240.0);
    assert!(node_visible(doc(&s, key), part));
}

fn balcony() -> Part {
    Part::Balcony {
        width: 2.4,
        depth: 1.2,
        slab: 0.15,
        parapet_height: 1.0,
        parapet_thickness: 0.1,
    }
}

/// A box with a door only, and a balcony: LOD 3 either way.
#[test]
fn a_notched_door_is_closed_in_floor_and_wall() {
    let (mut s, key, o) = built(&HOUSE, &[]);
    let plain = shape(&s, key, o);
    let wall = facing(&s, key, o, [0.0, -1.0, 0.0]);
    let c = key.center();
    let at = Point3::new(15.0 - c[0], 10.0 - c[1], 1.05);
    let o = s
        .add_opening(key, o, wall, at, OpeningSpec::new(OpeningKind::Door))
        .unwrap()
        .object;
    let (group, _) = make(&mut s, key, o);
    assert_eq!(shape(&s, key, rep(&s, key, group, 2)), plain);
}

#[test]
fn nothing_below_lod_one_and_refusals_change_nothing() {
    let (mut s, key, o) = built(&HOUSE, &[]);
    // Something to redo, which a refusal must leave alone.
    s.apply_roof(key, o, RoofKind::Gable, 2.0, 0.0).unwrap();
    s.undo().unwrap();
    let o = doc(&s, key).visible_object_ids()[0];
    let node = NodeId::Object(o);
    let before = (steps(&s), s.project().save());
    let refused = |s: &mut Scene, node, want: EditError| {
        assert_eq!(s.make_lower_lods(key, node).unwrap_err(), want);
        assert_eq!((steps(s), s.project().save()), before);
    };
    refused(&mut s, node, unsupported("error.lod_nothing"));
    refused(
        &mut s,
        NodeId::Object(Default::default()),
        unsupported("error.lod_open"),
    );
    refused(
        &mut s,
        NodeId::Instance(Default::default()),
        unsupported("error.lod_open"),
    );
    assert_eq!(
        s.building_lods(key, NodeId::Instance(Default::default())),
        None
    );
    assert_eq!(
        s.show_lod(key, node, 3),
        Err(unsupported("error.lod_missing"))
    );
    assert_eq!(s.show_lod(key, node, 1), Ok(()), "what it is");
    for lod in [0, 4, 255] {
        assert_eq!(
            s.show_lod(key, node, lod),
            Err(unsupported("error.lod_missing"))
        );
    }
    s.show_lod_all(Some(2));
    assert_eq!((steps(&s), s.project().save()), before);
    assert!(s.redo().unwrap().is_some(), "redo survives");
}

#[test]
fn showing_a_level_hides_the_others_and_the_parts() {
    let (mut s, key, o) = built(&HOUSE, &[]);
    let o = house(
        &mut s,
        key,
        o,
        Some((RoofKind::Gable, 2.0, 0.0)),
        Some(facade(true)),
    );
    let c = key.center();
    let part = |s: &mut Scene, x: f64| {
        let place = PartPlace {
            tile: key,
            object: Some(o),
            at: Point3::new(x - c[0], 16.0 - c[1], 2.0 - c[2]),
            outward: Vec3::new(0.0, 1.0, 0.0),
        };
        s.add_part(&place, &balcony()).unwrap()
    };
    let (shown, hidden) = (part(&mut s, 12.0), part(&mut s, 17.0));
    s.set_node_hidden(key, hidden, true);
    let (group, _) = make(&mut s, key, o);
    let node = NodeId::Group(group);
    let sees = |s: &Scene, n| node_visible(doc(s, key), n);
    let edges = |s: &Scene| s.movable_lines(&Movable::Node { tile: key, node }).len();
    let detailed = edges(&s);

    let depth = steps(&s);
    for lod in [1, 2, 1] {
        s.take_dirty();
        s.show_lod(key, node, lod).unwrap();
        assert!(s.take_dirty().contains(&key), "the view follows");
        assert_eq!(visible(&s, key, group), [lod]);
        assert!(!sees(&s, shown) && !sees(&s, hidden));
        assert_eq!(s.building_lods(key, node).unwrap().shown, lod);
    }
    assert_eq!(steps(&s), depth, "view state");
    assert_eq!(edges(&s), 12, "the outline of a box only");
    assert!(detailed > 100);
    // A part cannot be put where it would vanish.
    let two = rep(&s, key, group, 2);
    let place = PartPlace {
        tile: key,
        object: Some(two),
        at: Point3::new(14.0 - c[0], 10.0 - c[1], 2.0 - c[2]),
        outward: Vec3::new(0.0, -1.0, 0.0),
    };
    s.show_lod(key, node, 2).unwrap();
    assert_eq!(
        s.add_part(&place, &balcony()),
        Err(unsupported("error.part_lower_lod"))
    );

    s.show_lod(key, node, 3).unwrap();
    assert!(sees(&s, shown), "back with the highest");
    assert!(!sees(&s, hidden), "hidden by hand, stays hidden");

    s.show_lod_all(Some(1));
    assert_eq!(visible(&s, key, group), [1]);
    s.show_lod_all(None);
    assert_eq!(visible(&s, key, group), [3]);
    assert!(sees(&s, shown) && !sees(&s, hidden));
}

/// Hiding is not undone, so undo and redo must not leave a building with
/// nothing, or two levels, to see.
#[test]
fn undo_and_redo_leave_one_level_to_see() {
    let (mut s, key, o) = built(&HOUSE, &[]);
    let o = house(
        &mut s,
        key,
        o,
        Some((RoofKind::Gable, 2.0, 0.0)),
        Some(facade(true)),
    );
    let (group, _) = make(&mut s, key, o);
    let source = NodeId::Object(o);
    let seen = |s: &Scene| node_visible(doc(s, key), source);

    // The make undone while LOD 1 is shown: the source comes back.
    s.show_lod(key, NodeId::Group(group), 1).unwrap();
    s.undo().unwrap();
    assert!(seen(&s), "the only building there is");
    assert_eq!(doc(&s, key).visible_object_ids().len(), 1);
    assert_eq!(doc(&s, key).top_level_nodes(), [source]);
    s.redo().unwrap();
    assert_eq!(visible(&s, key, group), [3]);

    // Renewed, shown at 2, and the renewal undone: still 2, of the older ones.
    let old = rep(&s, key, group, 2);
    s.make_lower_lods(key, NodeId::Group(group)).unwrap();
    assert_ne!(rep(&s, key, group, 2), old);
    assert_eq!(solids(&s, key, group).len(), 3, "replaced, not added");
    s.show_lod(key, NodeId::Group(group), 2).unwrap();
    s.undo().unwrap();
    assert_eq!(rep(&s, key, group, 2), old);
    assert_eq!(visible(&s, key, group), [2]);
    s.redo().unwrap();
    assert_eq!(visible(&s, key, group).len(), 1);
}

#[test]
fn a_copy_keeps_what_is_shown() {
    let (mut s, key, o) = built(&HOUSE, &[]);
    let o = house(&mut s, key, o, Some((RoofKind::Gable, 2.0, 0.0)), None);
    let (group, _) = make(&mut s, key, o);
    let node = NodeId::Group(group);
    s.show_lod(key, node, 1).unwrap();
    let m = Movable::Node { tile: key, node };
    s.copy(
        &m,
        &Transform::translation(Vec3::new(30.0, 0.0, 0.0)),
        std::num::NonZeroU32::new(1).unwrap(),
    )
    .unwrap();
    let copy = doc(&s, key)
        .top_level_nodes()
        .into_iter()
        .find_map(|n| match n {
            NodeId::Group(g) if g != group => Some(g),
            _ => None,
        })
        .expect("a copy");
    assert_eq!(visible(&s, key, copy), [1]);
    s.show_lod_all(None);
    assert_eq!(visible(&s, key, copy), [2]);
    assert_eq!(visible(&s, key, group), [2]);
}

/// Picking sees one building: the shown level only.
#[test]
fn hidden_levels_are_not_picked() {
    let (mut s, key, o) = built(&HOUSE, &[]);
    let o = house(&mut s, key, o, Some((RoofKind::Gable, 2.0, 0.0)), None);
    let (group, _) = make(&mut s, key, o);
    let down = PickRay {
        origin: Point3::new(15.0, 11.0, 50.0),
        direction: Vec3::new(0.0, 0.0, -1.0),
    };
    // One metre up a slope of 2 in 3.
    for (lod, z) in [(2, 3.0 + 2.0 / 3.0), (1, 4.0)] {
        s.show_lod(key, NodeId::Group(group), lod).unwrap();
        let hit = s.pick_face(&down).expect("the roof");
        assert_eq!(hit.source.object, rep(&s, key, group, lod));
        close(50.0 - hit.depth, z);
    }
}

/// Name, tags and face paint go along; LOD 1 is a new box, without paint.
#[test]
fn name_tags_and_paint_are_kept() {
    let (mut s, key, o) = built(&HOUSE, &[]);
    let o = house(
        &mut s,
        key,
        o,
        Some((RoofKind::Gable, 2.0, 0.0)),
        Some(facade(false)),
    );
    let node = NodeId::Object(o);
    s.rename_node(key, node, "Balai").unwrap();
    s.tag_nodes(key, &[node], "desa").unwrap();
    let back = facing(&s, key, o, [0.0, 1.0, 0.0]);
    let red = Paint {
        texture: None,
        name: "red".into(),
        color: kernel::Rgba8::rgb(200, 0, 0),
    };
    let source = SnapSource {
        object: o,
        element: ElementRef::Face(back),
        instance: None,
    };
    s.paint(key, source, Some(&red)).unwrap();

    let (group, _) = make(&mut s, key, o);
    let (two, one) = (rep(&s, key, group, 2), rep(&s, key, group, 1));
    for o in [two, one] {
        let node = NodeId::Object(o);
        assert_eq!(s.node_name(key, node), "Balai");
        assert_eq!(
            doc(&s, key).node_tags(node),
            doc(&s, key).node_tags(NodeId::Object(group_source(&s, key, group)))
        );
        assert!(!doc(&s, key).node_tags(node).is_empty());
    }
    let painted = |o| {
        let d = doc(&s, key);
        d.object(o)
            .unwrap()
            .faces()
            .keys()
            .filter_map(|f| d.face_material(o, f).and_then(|m| d.material(m)))
            .filter(|m| m.name == "red")
            .count()
    };
    assert_eq!((painted(two), painted(one)), (1, 0));
}

fn group_source(s: &Scene, key: TileKey, group: GroupId) -> ObjectId {
    rep(s, key, group, 3)
}

#[test]
fn editing_the_source_and_running_again_renews_the_lower_levels() {
    let (mut s, key, o) = built(&HOUSE, &[]);
    let wall = facing(&s, key, o, [0.0, -1.0, 0.0]);
    let c = key.center();
    let at = Point3::new(15.0 - c[0], 10.0 - c[1], 1.05);
    let o = s
        .add_opening(key, o, wall, at, OpeningSpec::new(OpeningKind::Door))
        .unwrap()
        .object;
    let (group, _) = make(&mut s, key, o);
    let tops = |s: &Scene| [1, 2].map(|lod| z_range(s, key, rep(s, key, group, lod)).1);
    s.enter(key, NodeId::Group(group)).unwrap();
    let source = SnapSource {
        object: o,
        element: ElementRef::Face(facing(&s, key, o, [0.0, 0.0, 1.0])),
        instance: None,
    };
    s.push_pull(key, source, 1.0).unwrap();
    s.leave().unwrap();
    assert_eq!(tops(&s), [3.0, 3.0], "not by itself");
    s.make_lower_lods(key, NodeId::Group(group)).unwrap();
    assert_eq!(tops(&s), [4.0, 4.0]);
}

/// What reads the model sees the shown level only.
#[test]
fn hidden_levels_are_neither_listed_as_shown_nor_measured_nor_snapped() {
    let (mut s, key, o) = built(&HOUSE, &[]);
    let o = house(&mut s, key, o, Some((RoofKind::Gable, 2.0, 0.0)), None);
    let (group, _) = make(&mut s, key, o);
    let node = NodeId::Group(group);
    s.show_lod(key, node, 1).unwrap();

    // Model check.
    assert_eq!(wangungis_io::validate_project(s.project()).checked, 1);
    // Zoom extents frames what is meshed: the block, not the ridge at 5.
    let mesh = wangungis_render::TileMesh::from_document(doc(&s, key)).unwrap();
    assert!((mesh.bounds().unwrap().1[2] - 4.0).abs() < 1e-4);
    // Outliner.
    let open = [(key, node)].into_iter().collect();
    let shown: Vec<bool> = s
        .outline_rows(&open)
        .iter()
        .filter(|r| r.depth == 1)
        .map(|r| r.hidden)
        .collect();
    assert_eq!(shown.iter().filter(|h| !**h).count(), 1, "{shown:?}");
    // Box selection above the block takes nothing.
    let above: [HalfSpace; 1] = [(Point3::new(0.0, 0.0, 4.5), Vec3::new(0.0, 0.0, 1.0))];
    assert!(s.nodes_in(&above, true).is_empty());
    // Nothing to snap to at the ridge's end.
    let c = key.center();
    let ridge = Point3::new(10.0 - c[0], 13.0 - c[1], 5.0 - c[2]);
    let eye = Point3::new(ridge.x - 5.0, ridge.y - 30.0, 25.0);
    let query = SnapQuery {
        ray: PickRay {
            origin: eye,
            direction: ridge - eye,
        },
        anchor: None,
        lock: None,
        aperture: 0.005,
        aperture_mode: ApertureMode::Cone,
        constraint_plane: None,
        weights: SnapWeights::default(),
        soft_axis_aperture_scale: None,
        off_plane_points: false,
        see_through_points: false,
    };
    let at_ridge = |s: &mut Scene| {
        s.snap(&query).is_some_and(|h| {
            h.snap.kind == SnapKind::Endpoint && (h.snap.position.z - 5.0).abs() < 1e-6
        })
    };
    assert!(!at_ridge(&mut s));
    s.show_lod(key, node, 2).unwrap();
    assert!(at_ridge(&mut s), "the same ray finds it when it is there");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn any_footprint_roof_and_facade(
        (w, d) in (3.0..14.0_f64, 3.0..9.0_f64),
        notch in proptest::option::of((0.3..0.7_f64, 0.3..0.7_f64)),
        roof in 0..4usize,
        ridge in 0.5..2.0_f64,
        door in any::<bool>(),
        (width, gap, margin) in (0.3..1.5_f64, 0.2..1.5_f64, 0.2..1.0_f64),
    ) {
        let outer = match notch {
            Some((a, b)) => vec![
                [10.0, 10.0],
                [10.0 + w, 10.0],
                [10.0 + w, 10.0 + d * b],
                [10.0 + w * a, 10.0 + d * b],
                [10.0 + w * a, 10.0 + d],
                [10.0, 10.0 + d],
            ],
            None => vec![[10.0, 10.0], [10.0 + w, 10.0], [10.0 + w, 10.0 + d], [10.0, 10.0 + d]],
        };
        let area = w * d - notch.map_or(0.0, |(a, b)| w * (1.0 - a) * d * (1.0 - b));
        let (mut s, key, o) = built(&outer, &[]);
        let kind = [RoofKind::Flat, RoofKind::Shed, RoofKind::Gable, RoofKind::Hip][roof];
        // A short edge can make a roof too steep: then it stays flat.
        let o = s
            .apply_roof(key, o, kind, ridge, 0.0)
            .unwrap_or(o);
        let mut spec = facade(door);
        spec.window.width = width;
        (spec.gap, spec.margin) = (gap, margin);
        let wall = facing(&s, key, o, [0.0, -1.0, 0.0]);
        if s.add_facade(key, o, wall, &spec, true).is_err() {
            return Ok(());
        }
        let o = *doc(&s, key).visible_object_ids().last().unwrap();
        let three = volume(&s, key, o);
        let (group, _) = make(&mut s, key, o);
        let (two, one) = (rep(&s, key, group, 2), rep(&s, key, group, 1));
        prop_assert!(volume(&s, key, two) >= three);
        close(top_area(&s, key, one), area);
        close(volume(&s, key, one), volume(&s, key, two));
        prop_assert!(doc(&s, key).object(one).unwrap().watertight() == WatertightState::Watertight);
    }
}
