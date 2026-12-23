//! The facade template through `Scene`.

use inference::{ElementRef, PickRay, SnapSource};
use kernel::{AttrValue, FaceId, NodeId, ObjectId, Point3, Transform, Vec3, WatertightState};
use proptest::prelude::*;
use wangungis_lod::{Part, Section, Surface};
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::{Project, TileKey};
use wangungis_tools::tool::{Input, Tool};
use wangungis_tools::{
    BooleanOp, EditError, FacadeSpec, FaceHit, Movable, OpeningKind, OpeningRef, OpeningSpec,
    Prism, RoofKind, Scene,
};

/// Position tolerance (m).
const NEAR: f64 = 1e-6;

const FRONT: [f64; 3] = [0.0, -1.0, 0.0];
const BACK: [f64; 3] = [0.0, 1.0, 0.0];

fn spec() -> FacadeSpec {
    FacadeSpec {
        floor_height: 3.0,
        window: OpeningSpec::new(OpeningKind::Window),
        gap: 1.2,
        margin: 0.8,
        door: None,
    }
}

fn with_door() -> FacadeSpec {
    FacadeSpec {
        door: Some(OpeningSpec::new(OpeningKind::Door)),
        ..spec()
    }
}

fn scene() -> Scene {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.123, 9_150_000.456, 12.5],
    };
    Scene::new(Project::new(Some(origin)).unwrap())
}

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

fn prism(outer: &[[f64; 2]], height: f64) -> (Scene, TileKey, ObjectId) {
    let mut s = scene();
    let report = s
        .add_footprints(&[Prism {
            outer: outer.to_vec(),
            holes: vec![],
            height,
            attrs: vec![("class".into(), AttrValue::Text("Building".into()))],
        }])
        .unwrap();
    assert_eq!(report.added, 1);
    let (key, o) = solid(&s);
    (s, key, o)
}

/// A box from (10, 10) to (10 + w, 10 + d).
fn boxed(w: f64, d: f64, h: f64) -> (Scene, TileKey, ObjectId) {
    prism(
        &[
            [10.0, 10.0],
            [10.0 + w, 10.0],
            [10.0 + w, 10.0 + d],
            [10.0, 10.0 + d],
        ],
        h,
    )
}

fn doc(s: &Scene, key: TileKey) -> &kernel::Document {
    &s.project().tiles[&key]
}

/// The faces looking along `dir`, the outermost last.
fn looking(s: &Scene, key: TileKey, o: ObjectId, dir: [f64; 3]) -> Vec<FaceId> {
    let object = doc(s, key).object(o).unwrap();
    let dir = Vec3::new(dir[0], dir[1], dir[2]).normalized().unwrap();
    let out = |f: &FaceId| {
        let ring = object.faces()[*f].outer_loop;
        let p = object.loop_positions(ring).next().unwrap();
        (p - Point3::ORIGIN).dot(dir)
    };
    let mut all: Vec<FaceId> = object
        .faces()
        .iter()
        .filter(|(_, f)| f.plane.normal().dot(dir) > 0.999)
        .map(|(id, _)| id)
        .collect();
    all.sort_by(|a, b| out(a).total_cmp(&out(b)));
    all
}

fn facing(s: &Scene, key: TileKey, o: ObjectId, dir: [f64; 3]) -> FaceId {
    *looking(s, key, o, dir).last().unwrap()
}

fn openings(s: &Scene) -> Vec<OpeningRef> {
    let (key, o) = solid(s);
    doc(s, key)
        .object(o)
        .unwrap()
        .faces()
        .keys()
        .filter_map(|face| {
            s.opening_at(&FaceHit {
                tile: key,
                source: SnapSource {
                    object: o,
                    element: ElementRef::Face(face),
                    instance: None,
                },
                depth: 0.0,
            })
        })
        .collect()
}

/// The middle of every opening of `kind`, project-local, on a 1 um grid, sorted.
fn middles(s: &Scene, kind: OpeningKind) -> Vec<[i64; 3]> {
    let mut out: Vec<[i64; 3]> = openings(s)
        .iter()
        .filter(|o| o.spec.kind == kind)
        .map(|o| {
            let c = o.tile.center();
            um([o.at.x + c[0], o.at.y + c[1], o.at.z + c[2]])
        })
        .collect();
    out.sort_unstable();
    out
}

fn um(p: [f64; 3]) -> [i64; 3] {
    p.map(|v| (v * 1e6).round() as i64)
}

fn grid(xs: &[f64], y: f64, zs: &[f64]) -> Vec<[i64; 3]> {
    let mut out: Vec<[i64; 3]> = xs
        .iter()
        .flat_map(|&x| zs.iter().map(move |&z| um([x, y, z])))
        .collect();
    out.sort_unstable();
    out
}

fn steps(s: &Scene) -> usize {
    s.project().tiles.values().map(|d| d.undo_depth()).sum()
}

fn watertight(s: &Scene) {
    let (key, o) = solid(s);
    let object = doc(s, key).object(o).unwrap();
    assert_eq!(object.watertight(), WatertightState::Watertight);
    object.validate().unwrap();
}

/// Every vertex, on a 1 um grid: the shape without ids.
fn shape(s: &Scene) -> Vec<[i64; 3]> {
    let (key, o) = solid(s);
    let mut v: Vec<[i64; 3]> = doc(s, key)
        .object(o)
        .unwrap()
        .vertices()
        .values()
        .map(|v| um([v.position.x, v.position.y, v.position.z]))
        .collect();
    v.sort_unstable();
    v
}

fn add(s: &mut Scene, dir: [f64; 3], spec: &FacadeSpec, all: bool) -> (usize, usize, usize) {
    let (key, o) = solid(s);
    let wall = facing(s, key, o, dir);
    let shown = s.plan_facade(key, o, wall, spec, all).unwrap();
    let made = s.add_facade(key, o, wall, spec, all).unwrap();
    assert_eq!(shown, made, "the plan is what is made");
    assert_eq!(made.lines.len(), 4 * made.made);
    watertight(s);
    assert_eq!(openings(s).len(), made.made, "every one is known again");
    (made.floors, made.made, made.skipped)
}

fn unsupported(key: &'static str) -> EditError {
    EditError::Unsupported(key)
}

/// Refused, and nothing about the model changed.
fn refused(s: &mut Scene, dir: [f64; 3], spec: &FacadeSpec, all: bool) -> EditError {
    let (key, o) = solid(s);
    let wall = facing(s, key, o, dir);
    let before = (
        shape(s),
        steps(s),
        s.can_redo(),
        doc(s, key).material_ids().len(),
    );
    let planned = s.plan_facade(key, o, wall, spec, all).unwrap_err();
    let e = s.add_facade(key, o, wall, spec, all).unwrap_err();
    assert_eq!(planned, e);
    let after = (
        shape(s),
        steps(s),
        s.can_redo(),
        doc(s, key).material_ids().len(),
    );
    assert_eq!(before, after);
    e
}

#[test]
fn a_wall_worked_out_by_hand() {
    let (mut s, key, _) = boxed(10.0, 8.0, 6.0);
    let before = (shape(&s), steps(&s));
    // 10 - 1.6 = 8.4: four of 1.2 with 1.2 between, the first at 0.8.
    assert_eq!(add(&mut s, FRONT, &spec(), false), (2, 8, 0));
    assert_eq!(steps(&s), before.1 + 1, "one step");
    assert_eq!(
        middles(&s, OpeningKind::Window),
        grid(&[11.4, 13.8, 16.2, 18.6], 10.0, &[1.5, 4.5])
    );
    for o in openings(&s) {
        let w = o.spec;
        assert!((w.width - 1.2).abs() < NEAR && (w.height - 1.2).abs() < NEAR);
        assert!((w.depth - 0.1).abs() < NEAR);
    }
    let labelled = |kind: Surface| {
        let (key, o) = solid(&s);
        let d = doc(&s, key);
        d.object(o)
            .unwrap()
            .faces()
            .keys()
            .filter(|&f| {
                d.face_material(o, f)
                    .and_then(|m| d.material(m))
                    .and_then(|m| Surface::from_label(&m.name))
                    == Some(kind)
            })
            .count()
    };
    assert_eq!(labelled(Surface::Window), 8);
    assert_eq!(labelled(Surface::Wall), 32);
    let after = shape(&s);
    s.undo().unwrap();
    assert_eq!(shape(&s), before.0);
    assert!(openings(&s).is_empty());
    s.redo().unwrap();
    assert_eq!(shape(&s), after);
    let _ = key;
}

#[test]
fn no_one_and_two_columns() {
    // 2 - 1.6 = 0.4: none.
    let (mut s, ..) = boxed(2.0, 8.0, 3.0);
    assert_eq!(
        refused(&mut s, FRONT, &spec(), false),
        unsupported("error.facade_none")
    );
    // 3 - 1.6 = 1.4: one, in the middle.
    let (mut s, ..) = boxed(3.0, 8.0, 3.0);
    assert_eq!(add(&mut s, FRONT, &spec(), false), (1, 1, 0));
    assert_eq!(
        middles(&s, OpeningKind::Window),
        grid(&[11.5], 10.0, &[1.5])
    );
    // 6 - 1.6 = 4.4: two, at the margins, the slack between.
    let (mut s, ..) = boxed(6.0, 8.0, 3.0);
    assert_eq!(add(&mut s, FRONT, &spec(), false), (1, 2, 0));
    assert_eq!(
        middles(&s, OpeningKind::Window),
        grid(&[11.4, 14.6], 10.0, &[1.5])
    );
}

#[test]
fn the_door_stands_in_the_middle_between_an_even_number() {
    let (mut s, ..) = boxed(6.0, 8.0, 6.0);
    assert_eq!(add(&mut s, FRONT, &with_door(), false), (2, 5, 0));
    assert_eq!(middles(&s, OpeningKind::Door), grid(&[13.0], 10.0, &[1.05]));
    assert_eq!(
        middles(&s, OpeningKind::Window),
        grid(&[11.4, 14.6], 10.0, &[1.5, 4.5])
    );
}

#[test]
fn windows_that_meet_the_door_are_left_out() {
    let (mut s, ..) = boxed(3.0, 8.0, 6.0);
    // One column, in the middle: the ground window is the door's.
    assert_eq!(add(&mut s, FRONT, &with_door(), false), (2, 2, 1));
    assert_eq!(
        middles(&s, OpeningKind::Window),
        grid(&[11.5], 10.0, &[4.5])
    );
}

#[test]
fn a_door_on_a_wall_too_narrow_for_windows() {
    let (mut s, ..) = boxed(1.5, 8.0, 3.0);
    assert_eq!(add(&mut s, FRONT, &with_door(), false), (1, 1, 0));
    assert_eq!(
        middles(&s, OpeningKind::Door),
        grid(&[10.75], 10.0, &[1.05])
    );
}

#[test]
fn nothing_goes_into_the_triangle_of_a_gable() {
    // The ridge runs along the long side, so the 6 m walls are the gables.
    let (mut s, key, o) = boxed(6.0, 10.0, 3.0);
    s.apply_roof(key, o, RoofKind::Gable, 4.0, 0.0).unwrap();
    assert_eq!(add(&mut s, FRONT, &spec(), false), (1, 2, 0));
    assert_eq!(
        middles(&s, OpeningKind::Window),
        grid(&[11.4, 14.6], 10.0, &[1.5])
    );
}

#[test]
fn a_wall_that_starts_above_zero() {
    let (mut s, key, o) = boxed(6.0, 8.0, 3.0);
    let m = Movable::Node {
        tile: key,
        node: NodeId::Object(o),
    };
    s.transform(&m, &Transform::translation(Vec3::new(0.0, 0.0, 5.0)))
        .unwrap();
    assert_eq!(add(&mut s, FRONT, &with_door(), false), (1, 3, 0));
    assert_eq!(middles(&s, OpeningKind::Door), grid(&[13.0], 10.0, &[6.05]));
    assert_eq!(
        middles(&s, OpeningKind::Window),
        grid(&[11.4, 14.6], 10.0, &[6.5])
    );
}

#[test]
fn openings_already_there_are_skipped_and_counted() {
    let (mut s, key, o) = boxed(10.0, 8.0, 3.0);
    let wall = facing(&s, key, o, FRONT);
    let c = key.center();
    // Over the second column of the four.
    let at = Point3::new(13.8 - c[0], 10.0 - c[1], 0.0);
    s.add_opening(key, o, wall, at, OpeningSpec::new(OpeningKind::Window))
        .unwrap();
    let (key, o) = solid(&s);
    let wall = facing(&s, key, o, FRONT);
    let made = s.add_facade(key, o, wall, &spec(), false).unwrap();
    assert_eq!((made.made, made.skipped), (3, 1));
    assert_eq!(openings(&s).len(), 4);
    watertight(&s);
    // Again: every place is taken.
    assert_eq!(
        refused(&mut s, FRONT, &spec(), false),
        unsupported("error.facade_none")
    );
}

#[test]
fn all_walls_of_an_l() {
    // Walls of 10, 4, 6, 4, 4 and 8 m.
    let (mut s, ..) = prism(
        &[
            [10.0, 10.0],
            [20.0, 10.0],
            [20.0, 14.0],
            [14.0, 14.0],
            [14.0, 18.0],
            [10.0, 18.0],
        ],
        3.0,
    );
    // 4 + 1 + 2 + 1 + 1 + 3 columns, and the door.
    let (floors, made, skipped) = add(&mut s, FRONT, &with_door(), true);
    assert_eq!(floors, 1);
    // The door is between the windows of the 10 m wall.
    assert_eq!((made, skipped), (13, 0));
    assert_eq!(middles(&s, OpeningKind::Door), grid(&[15.0], 10.0, &[1.05]));
    // Again with other windows higher up finds the same walls, not the reveals.
    let small = FacadeSpec {
        window: OpeningSpec {
            width: 0.05,
            height: 0.3,
            sill: 2.5,
            depth: 0.05,
            ..spec().window
        },
        gap: 100.0,
        margin: 0.0,
        ..spec()
    };
    let (key, o) = solid(&s);
    let wall = facing(&s, key, o, FRONT);
    let plan = s.plan_facade(key, o, wall, &small, true).unwrap();
    assert_eq!((plan.made, plan.skipped), (6, 0));
}

#[test]
fn a_rotated_box() {
    let (mut s, key, o) = boxed(6.0, 8.0, 3.0);
    let m = Movable::Node {
        tile: key,
        node: NodeId::Object(o),
    };
    let turn = Transform::translation(Vec3::new(-10.0, -10.0, 0.0))
        .then(&Transform::rotation(Vec3::new(0.0, 0.0, 1.0), 0.5).unwrap())
        .then(&Transform::translation(Vec3::new(10.0, 10.0, 0.0)));
    s.transform(&m, &turn).unwrap();
    let out = [0.5_f64.sin(), -(0.5_f64.cos()), 0.0];
    assert_eq!(add(&mut s, out, &spec(), false), (1, 2, 0));
    let (sin, cos) = 0.5_f64.sin_cos();
    let at = |x: f64| um([10.0 + x * cos, 10.0 + x * sin, 1.5]);
    let got = middles(&s, OpeningKind::Window);
    for want in [at(1.4), at(4.6)] {
        assert!(
            got.iter()
                .any(|g| (0..3).all(|k| (g[k] - want[k]).abs() <= 2)),
            "{want:?} in {got:?}"
        );
    }
}

#[test]
fn invalid_numbers_are_refused() {
    let (mut s, ..) = boxed(10.0, 8.0, 6.0);
    type Set = fn(&mut FacadeSpec, f64);
    let fields: [(&str, Set); 11] = [
        ("floor", |s, v| s.floor_height = v),
        ("gap", |s, v| s.gap = v),
        ("margin", |s, v| s.margin = v),
        ("width", |s, v| s.window.width = v),
        ("height", |s, v| s.window.height = v),
        ("sill", |s, v| s.window.sill = v),
        ("depth", |s, v| s.window.depth = v),
        ("door width", |s, v| s.door.as_mut().unwrap().width = v),
        ("door height", |s, v| s.door.as_mut().unwrap().height = v),
        ("door sill", |s, v| s.door.as_mut().unwrap().sill = v),
        ("door depth", |s, v| s.door.as_mut().unwrap().depth = v),
    ];
    for (name, set) in fields {
        for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
            let mut bad = with_door();
            set(&mut bad, v);
            let e = refused(&mut s, FRONT, &bad, false);
            assert!(
                matches!(
                    e,
                    EditError::Unsupported("error.facade_value" | "error.opening_small")
                ),
                "{name} {v}: {e:?}"
            );
        }
    }
    for zero in [&fields[0], &fields[3], &fields[4], &fields[6]] {
        let mut bad = with_door();
        zero.1(&mut bad, 0.0);
        refused(&mut s, FRONT, &bad, false);
    }
    // The window from 0.9 to 2.1, the door to 2.1: a floor of 2.1 holds neither.
    let low = FacadeSpec {
        floor_height: 2.105,
        ..spec()
    };
    assert_eq!(
        refused(&mut s, FRONT, &low, false),
        unsupported("error.facade_floor")
    );
    let low = FacadeSpec {
        floor_height: 2.105,
        window: OpeningSpec {
            sill: 0.0,
            ..spec().window
        },
        ..with_door()
    };
    assert_eq!(
        refused(&mut s, FRONT, &low, false),
        unsupported("error.facade_floor")
    );
}

#[test]
fn more_than_five_thousand_are_refused_before_cutting() {
    let (mut s, ..) = boxed(100.0, 8.0, 100.0);
    let many = FacadeSpec {
        floor_height: 1.0,
        window: OpeningSpec {
            width: 0.1,
            height: 0.1,
            sill: 0.5,
            ..spec().window
        },
        gap: 0.1,
        margin: 0.5,
        door: None,
    };
    assert_eq!(
        refused(&mut s, FRONT, &many, false),
        unsupported("error.facade_limit")
    );
    // A width that would overflow any count.
    let mut tiny = many;
    tiny.floor_height = 1e-300;
    tiny.window.sill = 0.0;
    refused(&mut s, FRONT, &tiny, false);
}

#[test]
fn only_an_upright_flat_wall_takes_one() {
    let (mut s, key, o) = boxed(6.0, 8.0, 3.0);
    let top = facing(&s, key, o, [0.0, 0.0, 1.0]);
    let e = s.add_facade(key, o, top, &spec(), true).unwrap_err();
    assert_eq!(e, unsupported("error.opening_wall"));
    // The back of a window.
    add(&mut s, FRONT, &spec(), false);
    let back = openings(&s)[0].back;
    let (key, o) = solid(&s);
    let e = s.add_facade(key, o, back, &spec(), false).unwrap_err();
    assert_eq!(e, unsupported("error.opening_wall"));
}

#[test]
fn a_building_with_parts_keeps_them() {
    let (mut s, key, o) = boxed(10.0, 8.0, 3.0);
    let canopy = Part::Canopy {
        width: 1.6,
        depth: 0.8,
        thickness: 0.1,
    };
    let back = facing(&s, key, o, BACK);
    let hit = FaceHit {
        tile: key,
        source: SnapSource {
            object: o,
            element: ElementRef::Face(back),
            instance: None,
        },
        depth: 0.0,
    };
    let place = s
        .part_place(&hit, Point3::new(15.0, 18.0, 2.5), &canopy)
        .unwrap();
    s.add_part(&place, &canopy).unwrap();
    let group = doc(&s, key).node_parent(NodeId::Object(o)).unwrap();
    let before = steps(&s);
    assert_eq!(add(&mut s, FRONT, &spec(), false), (1, 4, 0));
    assert_eq!(steps(&s), before + 1);
    let (key, o) = solid(&s);
    assert_eq!(doc(&s, key).node_parent(NodeId::Object(o)), Some(group));
    assert_eq!(doc(&s, key).group_members(group).unwrap().len(), 2);
    assert_eq!(doc(&s, key).instance_ids().len(), 1);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]
    #[test]
    fn random_boxes_and_specs(
        (w, d, h) in (0.5..14.0_f64, 0.5..8.0_f64, 1.0..10.0_f64),
        floor in 0.5..4.0_f64,
        (ww, wh, sill) in (0.05..2.5_f64, 0.05..2.5_f64, 0.0..1.5_f64),
        depth in 0.02..1.5_f64,
        (gap, margin) in (0.0..1.5_f64, 0.0..1.0_f64),
        door in any::<bool>(),
        all in any::<bool>(),
    ) {
        let (mut s, key, o) = boxed(w, d, h);
        let spec = FacadeSpec {
            floor_height: floor,
            window: OpeningSpec { width: ww, height: wh, sill, depth, ..OpeningSpec::new(OpeningKind::Window) },
            gap,
            margin,
            door: door.then(|| OpeningSpec::new(OpeningKind::Door)),
        };
        let wall = facing(&s, key, o, FRONT);
        let plain = shape(&s);
        let Ok(plan) = s.plan_facade(key, o, wall, &spec, all) else {
            prop_assert!(s.add_facade(key, o, wall, &spec, all).is_err());
            prop_assert_eq!(shape(&s), plain);
            return Ok(());
        };
        let made = s.add_facade(key, o, wall, &spec, all);
        prop_assert_eq!(made.as_ref(), Ok(&plan));
        watertight(&s);
        let found = openings(&s);
        prop_assert_eq!(found.len(), plan.made);
        // floors x columns of every wall, and the door, are made or skipped.
        let columns = |wide: f64| {
            (((wide - 2.0 * margin + gap + 1e-6) / (ww + gap)).floor()).max(0.0) as usize
        };
        let walls = if all { 2 * (columns(w) + columns(d)) } else { columns(w) };
        let floors = (((h + 1e-6) / floor).floor() as usize).max(1);
        prop_assert_eq!(plan.floors, floors);
        prop_assert_eq!(plan.made + plan.skipped, floors * walls + usize::from(door));
        // In the walls, and on each wall never closer than the gap.
        for (i, a) in found.iter().enumerate() {
            let c = a.tile.center();
            let p = [a.at.x + c[0] - 10.0, a.at.y + c[1] - 10.0, a.at.z + c[2]];
            prop_assert!(p[2] - 0.5 * a.spec.height >= -NEAR && p[2] + 0.5 * a.spec.height <= h + NEAR);
            prop_assert!(p[0] >= -NEAR && p[0] <= w + NEAR && p[1] >= -NEAR && p[1] <= d + NEAR);
            for b in &found[i + 1..] {
                let both = a.spec.kind == OpeningKind::Window && b.spec.kind == OpeningKind::Window;
                if both && a.wall == b.wall && (a.at.z - b.at.z).abs() < NEAR {
                    let apart = (a.at - b.at).length() - 0.5 * (a.spec.width + b.spec.width);
                    prop_assert!(apart >= gap - 1e-5, "{apart} under {gap}");
                }
            }
        }
    }
}

fn down(x: f64, y: f64) -> PickRay {
    PickRay {
        origin: Point3::new(x, y, 50.0),
        direction: Vec3::new(0.0, 0.0, -1.0),
    }
}

/// Roof and Solid Tools on a solid grouped with its parts say what to do, and
/// that works.
#[test]
fn roof_and_boolean_say_why_in_a_building() {
    let (mut s, key, o) = boxed(10.0, 8.0, 3.0);
    let column = Part::Column {
        section: Section::Round,
        diameter: 0.3,
        height: 1.0,
    };
    let top = facing(&s, key, o, [0.0, 0.0, 1.0]);
    let hit = FaceHit {
        tile: key,
        source: SnapSource {
            object: o,
            element: ElementRef::Face(top),
            instance: None,
        },
        depth: 0.0,
    };
    let place = s
        .part_place(&hit, Point3::new(12.0, 12.0, 3.0), &column)
        .unwrap();
    s.add_part(&place, &column).unwrap();
    s.add_footprints(&[Prism {
        outer: vec![[30.0, 10.0], [34.0, 10.0], [34.0, 14.0], [30.0, 14.0]],
        holes: vec![],
        height: 3.0,
        attrs: vec![],
    }])
    .unwrap();

    let roof = unsupported("error.roof_in_building");
    let boolean = unsupported("error.boolean_in_building");
    let click = |s: &mut Scene, tool: &mut Tool| tool.handle(s, Input::Click(down(18.0, 16.0)));
    assert_eq!(click(&mut s, &mut Tool::roof(0.01)), Err(roof.clone()));
    assert_eq!(
        s.apply_roof(key, o, RoofKind::Gable, 2.0, 0.0),
        Err(roof.clone())
    );
    assert_eq!(
        click(&mut s, &mut Tool::boolean(0.01)),
        Err(boolean.clone())
    );
    let other = beside(&s, key, 25.0);
    for (a, b) in [(o, other), (other, o)] {
        assert_eq!(
            s.boolean((key, a), (key, b), BooleanOp::Union),
            Err(boolean.clone())
        );
    }

    // Open, it is still refused, and says the same.
    let group = NodeId::Group(doc(&s, key).node_parent(NodeId::Object(o)).unwrap());
    s.enter(key, group).unwrap();
    assert_eq!(click(&mut s, &mut Tool::roof(0.01)), Err(roof));
    assert_eq!(click(&mut s, &mut Tool::boolean(0.01)), Err(boolean));
    // The solid beside it is in no building.
    assert!(!s.in_building(key, other));
    assert_eq!(
        s.apply_roof(key, other, RoofKind::Gable, 1.0, 0.0),
        Err(EditError::OutOfScope)
    );
    s.leave().unwrap();

    s.dissolve(key, &[group]).unwrap();
    // Exploding a group keeps the ids.
    let bounds = |p: Point3| p.x + key.center()[0] < 25.0;
    assert!(
        doc(&s, key)
            .object(o)
            .unwrap()
            .vertices()
            .values()
            .all(|v| bounds(v.position))
    );
    assert!(!s.in_building(key, o));
    s.apply_roof(key, o, RoofKind::Gable, 2.0, 0.0).unwrap();
}

/// The solid with a corner past `x`.
fn beside(s: &Scene, key: TileKey, x: f64) -> ObjectId {
    let d = doc(s, key);
    d.visible_object_ids()
        .into_iter()
        .find(|&o| {
            let past = |p: Point3| p.x + key.center()[0] > x;
            d.object(o)
                .unwrap()
                .vertices()
                .values()
                .all(|v| past(v.position))
        })
        .unwrap()
}

/// The sides of an opening look like walls, but no facade goes on them.
#[test]
fn a_reveal_is_no_wall() {
    let (mut s, key, o) = boxed(10.0, 8.0, 6.0);
    let wall = facing(&s, key, o, FRONT);
    let deep = OpeningSpec {
        depth: 4.0,
        height: 2.4,
        sill: 0.5,
        ..OpeningSpec::new(OpeningKind::Window)
    };
    s.add_opening(
        key,
        o,
        wall,
        Point3::new(15.0 - key.center()[0], 10.0 - key.center()[1], 1.5),
        deep,
    )
    .unwrap();
    let (_, o) = solid(&s);
    let before = s.project().save();
    // The first is the outer wall or a reveal; all but the last are reveals.
    let sides = looking(&s, key, o, [1.0, 0.0, 0.0]);
    assert_eq!(sides.len(), 2);
    let mut small = spec();
    (small.window.width, small.window.height, small.window.sill) = (0.5, 0.5, 0.2);
    small.floor_height = 1.0;
    for all in [false, true] {
        assert_eq!(
            s.add_facade(key, o, sides[0], &small, all),
            Err(unsupported("error.opening_wall"))
        );
    }
    assert_eq!(s.project().save(), before);
}

/// The marker of a snap is where the column goes, never on another level.
#[test]
fn a_column_snaps_on_its_own_level() {
    let (mut s, key, o) = boxed(10.0, 8.0, 3.0);
    let up = Transform::translation(Vec3::new(0.0, 0.0, 5.0));
    let m = Movable::Node {
        tile: key,
        node: NodeId::Object(o),
    };
    s.transform(&m, &up).unwrap();
    let part = Part::Column {
        section: Section::Round,
        diameter: 0.3,
        height: 1.0,
    };
    // On the ground under a corner of the box 5 m up.
    let mut tool = Tool::component(0.01, part, false);
    tool.handle(&mut s, Input::Hover(down(9.95, 9.95))).unwrap();
    assert!(!tool.preview().lines.is_empty());
    assert!(tool.preview().snap.is_none(), "{:?}", tool.preview().snap);

    // On a roof beside the corner of a taller box.
    let (mut s, _, _) = boxed(10.0, 8.0, 3.0);
    s.add_footprints(&[Prism {
        outer: vec![[20.0, 12.0], [24.0, 12.0], [24.0, 16.0], [20.0, 16.0]],
        holes: vec![],
        height: 4.0,
        attrs: vec![],
    }])
    .unwrap();
    let mut tool = Tool::component(0.01, part, false);
    tool.handle(&mut s, Input::Hover(down(19.95, 11.95)))
        .unwrap();
    assert!(!tool.preview().lines.is_empty());
    assert!(tool.preview().snap.is_none(), "{:?}", tool.preview().snap);
}

/// New settings leave the rest of the tool as it was.
#[test]
fn new_settings_keep_the_notice() {
    let (mut s, _, _) = boxed(10.0, 8.0, 6.0);
    let mut tool = Tool::facade(0.01, spec(), false);
    let north = PickRay {
        origin: Point3::new(15.0, 0.0, 1.5),
        direction: Vec3::new(0.0, 1.0, 0.0),
    };
    tool.handle(&mut s, Input::Click(north)).unwrap();
    tool.set_facade(with_door(), true);
    assert_eq!(tool.facade_settings(), Some((with_door(), true)));
    assert!(tool.take_notice().is_some());
}
