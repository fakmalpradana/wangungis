//! `Scene::boolean` and the Boolean tool: one closed solid out, one undo step,
//! exact undo and redo, refusals that change nothing and leave no redo entry.

use inference::PickRay;
use kernel::{AttrTarget, AttrValue, Document, EntityRef, NodeId, Object, ObjectId};
use kernel::{Point3, Transform, Vec3};
use proptest::prelude::*;
use wangungis_scene::project::{Project, TileKey};
use wangungis_scene::{NS, ProjectOrigin};
use wangungis_tools::tool::{Input, Tool};
use wangungis_tools::{BooleanOp, EditError, Prism, Scene};

const UTM49S: ProjectOrigin = ProjectOrigin {
    epsg: 32749,
    origin: [430_000.123, 9_150_000.456, 12.5],
};

const OPS: [BooleanOp; 3] = [BooleanOp::Union, BooleanOp::Subtract, BooleanOp::Intersect];

fn scene() -> Scene {
    Scene::new(Project::new(Some(UTM49S)).unwrap())
}

/// A box `l` x `w` x `h` with its corner at `(x, y)`, turned by `angle` about it.
fn prism(x: f64, y: f64, l: f64, w: f64, h: f64, angle: f64) -> Prism {
    let (s, k) = angle.sin_cos();
    let outer = [[0.0, 0.0], [l, 0.0], [l, w], [0.0, w]]
        .iter()
        .map(|p| [x + p[0] * k - p[1] * s, y + p[0] * s + p[1] * k])
        .collect();
    Prism {
        outer,
        holes: vec![],
        height: h,
        attrs: vec![],
    }
}

/// Adds one prism and returns its object.
fn add(s: &mut Scene, p: Prism) -> (TileKey, ObjectId) {
    let before = objects(s.project());
    assert_eq!(s.add_footprints(&[p]).unwrap().added, 1);
    let now = objects(s.project());
    let new: Vec<_> = now.into_iter().filter(|o| !before.contains(o)).collect();
    assert_eq!(new.len(), 1);
    new[0]
}

fn add_box(s: &mut Scene, x: f64, y: f64, l: f64, w: f64, h: f64) -> (TileKey, ObjectId) {
    add(s, prism(x, y, l, w, h, 0.0))
}

/// Moves `o` up by `dz`.
fn lift(s: &mut Scene, (key, o): (TileKey, ObjectId), dz: f64) {
    let m = wangungis_tools::Movable::Node {
        tile: key,
        node: NodeId::Object(o),
    };
    s.transform(&m, &Transform::translation(Vec3::new(0.0, 0.0, dz)))
        .unwrap();
}

fn objects(p: &Project) -> Vec<(TileKey, ObjectId)> {
    p.tiles
        .iter()
        .flat_map(|(k, d)| d.visible_object_ids().into_iter().map(move |o| (*k, o)))
        .collect()
}

/// Every visible object is a closed solid.
fn assert_healthy(p: &Project) {
    for (key, doc) in &p.tiles {
        let ids = doc.visible_object_ids();
        let report = doc.health_report(Some(&ids));
        assert!(report.rows.is_empty(), "tile {key:?} unhealthy: {report:?}");
        assert_eq!(report.solids, ids.len());
    }
}

fn attr(doc: &Document, o: ObjectId, ns: &str, key: &str) -> Option<AttrValue> {
    let dict = doc
        .attr_get(&AttrTarget::Entity(EntityRef::Object(o)))
        .ok()??;
    dict.get(ns)?.get(key).cloned()
}

/// Volume by the divergence theorem, counted from one of its own vertices so
/// that the distance from the tile center does not cost digits.
fn volume(obj: &Object) -> f64 {
    let origin = obj
        .faces()
        .values()
        .next()
        .and_then(|f| obj.loop_positions(f.outer_loop).next())
        .unwrap();
    let mut six_v = 0.0;
    for f in obj.faces().values() {
        for l in std::iter::once(f.outer_loop).chain(f.inner_loops.iter().copied()) {
            let p: Vec<Vec3> = obj.loop_positions(l).map(|q| q - origin).collect();
            for i in 1..p.len().saturating_sub(1) {
                six_v += p[0].dot(p[i].cross(p[i + 1]));
            }
        }
    }
    six_v / 6.0
}

/// `[min, max]` per axis.
fn bounds(obj: &Object) -> [[f64; 2]; 3] {
    let mut b = [[f64::INFINITY, f64::NEG_INFINITY]; 3];
    for f in obj.faces().values() {
        for p in obj.loop_positions(f.outer_loop) {
            for (k, v) in [p.x, p.y, p.z].into_iter().enumerate() {
                b[k][0] = b[k][0].min(v);
                b[k][1] = b[k][1].max(v);
            }
        }
    }
    b
}

fn box_volume(b: &[[f64; 2]; 3]) -> f64 {
    (0..3).map(|k| b[k][1] - b[k][0]).product()
}

/// Volume of the overlap of two axis-aligned boxes.
fn overlap(a: &[[f64; 2]; 3], b: &[[f64; 2]; 3]) -> f64 {
    (0..3)
        .map(|k| (a[k][1].min(b[k][1]) - a[k][0].max(b[k][0])).max(0.0))
        .product()
}

fn only(s: &Scene) -> (TileKey, ObjectId) {
    let all = objects(s.project());
    assert_eq!(all.len(), 1, "one visible solid expected");
    all[0]
}

fn solid_volume(s: &Scene, (key, o): (TileKey, ObjectId)) -> f64 {
    volume(s.project().tiles[&key].object(o).unwrap())
}

/// Undo steps on the stack, which is left as it was.
fn depth(s: &mut Scene) -> usize {
    let mut n = 0;
    while s.can_undo() {
        s.undo().unwrap();
        n += 1;
    }
    for _ in 0..n {
        s.redo().unwrap();
    }
    n
}

/// A refused boolean: the error, nothing changed, no undo step, nothing to redo.
fn refused(
    s: &mut Scene,
    a: (TileKey, ObjectId),
    b: (TileKey, ObjectId),
    op: BooleanOp,
    key: &'static str,
) {
    let bytes = s.project().save();
    let steps = depth(s);
    assert!(!s.can_redo(), "start without a redo");
    assert_eq!(
        s.boolean(a, b, op),
        Err(EditError::Unsupported(key)),
        "{op:?}"
    );
    assert_eq!(s.project().save(), bytes, "{key}: project unchanged");
    assert_eq!(depth(s), steps, "{key}: no undo step");
    assert!(!s.can_redo(), "{key}: no redo entry");
}

/// One undo restores the bytes, one redo the result; leaves it done.
fn undo_redo_exact(s: &mut Scene, before: &[u8]) {
    let after = s.project().save();
    s.undo().unwrap();
    assert_eq!(s.project().save(), before, "one undo");
    assert!(s.can_redo());
    s.redo().unwrap();
    assert_eq!(s.project().save(), after, "redo");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn random_box_pairs(
        dims in (1.0..20.0f64, 1.0..20.0f64, 1.0..20.0f64, 1.0..20.0f64, 1.0..20.0f64, 1.0..20.0f64),
        fx in 0.0..1.0f64,
        fy in 0.0..1.0f64,
        fz in 0.0..1.0f64,
        mode in 0usize..4,
        turn in 0usize..4,
        far in prop::bool::ANY,
        op in 0usize..3,
    ) {
        let (la, wa, ha, mut lb, mut wb, mut hb) = dims;
        // Far from the tile center, up to the edge of its kernel frame.
        let (ax, ay) = if far { (440.0, -450.0) } else { (0.0, 0.0) };
        let (bx, by) = match mode {
            // Overlapping, or not.
            0 => (ax + fx * (la + lb) - lb, ay + fy * (wa + wb) - wb),
            // Sharing a wall.
            1 => (ax + la, ay + fy * (wa + wb) - wb),
            // The same height: coplanar tops.
            2 => {
                hb = ha;
                (ax + fx * (la + lb) - lb, ay + fy * (wa + wb) - wb)
            }
            // Inside the outline of A.
            _ => {
                lb = la * 0.5;
                wb = wa * 0.5;
                (ax + (la - lb) * fx, ay + (wa - wb) * fy)
            }
        };
        let angle = turn as f64 * 0.4;
        let mut s = scene();
        let mut pa = prism(ax, ay, la, wa, ha, 0.0);
        pa.attrs = vec![
            ("lod".into(), AttrValue::Int(2)),
            ("roof".into(), AttrValue::Text("hip".into())),
        ];
        let a = add(&mut s, pa);
        let b = add(&mut s, prism(bx, by, lb, wb, hb, angle));
        if fz > 0.4 {
            lift(&mut s, b, fz * ha);
        }
        let op = OPS[op];
        let before = s.project().save();
        let steps = depth(&mut s);
        let doc = &s.project().tiles[&a.0];
        let (ba, bb) = (bounds(doc.object(a.1).unwrap()), bounds(doc.object(b.1).unwrap()));
        let (va, vb) = (box_volume(&ba), solid_volume(&s, b));

        // Axis-aligned boxes that share volume (at least 1 cm every way) can be
        // joined or intersected: a refusal there would be a bug.
        let shared = (0..3).all(|k| ba[k][1].min(bb[k][1]) - ba[k][0].max(bb[k][0]) > 0.01);
        let result = s.boolean(a, b, op);
        if turn == 0 && shared && op != BooleanOp::Subtract {
            prop_assert!(result.is_ok(), "{:?}: {:?}", op, result);
        }
        match result {
            Err(e) => {
                // A box pair never fails for the shape of an operand, and the
                // kernel never gives up on a sound result.
                prop_assert!(
                    matches!(
                        e,
                        EditError::Unsupported(
                            "error.boolean_empty"
                                | "error.boolean_nothing"
                                | "error.boolean_contact"
                                | "error.boolean_pieces"
                        )
                    ),
                    "{e:?}"
                );
                if e == EditError::Unsupported("error.boolean_nothing") {
                    // A turned box may miss the other inside its bounds.
                    prop_assert!(op == BooleanOp::Subtract && (turn != 0 || !shared));
                }
                prop_assert_eq!(s.project().save(), before);
                prop_assert_eq!(depth(&mut s), steps);
                prop_assert!(!s.can_redo());
            }
            Ok(made) => {
                assert_healthy(s.project());
                prop_assert_eq!(only(&s), (a.0, made));
                let doc = &s.project().tiles[&a.0];
                prop_assert_eq!(attr(doc, made, NS, "roof"), None);
                prop_assert_eq!(attr(doc, made, NS, "lod"), Some(AttrValue::Int(2)));
                let got = solid_volume(&s, (a.0, made));
                if turn == 0 {
                    let ov = overlap(&ba, &bb);
                    let want = match op {
                        BooleanOp::Union => va + vb - ov,
                        BooleanOp::Subtract => va - ov,
                        BooleanOp::Intersect => ov,
                    };
                    prop_assert!(
                        (got - want).abs() <= 1e-6 * want.max(1.0),
                        "{:?}: {} against {}", op, got, want
                    );
                } else {
                    let tol = 1e-6 * (va + vb);
                    prop_assert!(got > 0.0);
                    let (lo, hi) = match op {
                        BooleanOp::Union => (va.max(vb), va + vb),
                        BooleanOp::Subtract => (0.0, va),
                        BooleanOp::Intersect => (0.0, va.min(vb)),
                    };
                    prop_assert!(got >= lo - tol && got <= hi + tol, "{:?}: {} not in {}..{}", op, got, lo, hi);
                }
                let after = s.project().save();
                undo_redo_exact(&mut s, &before);
                prop_assert_eq!(depth(&mut s), steps + 1);
                // Save and open keep the result.
                let back = Project::open(&after).unwrap();
                assert_healthy(&back);
                let o = objects(&back);
                prop_assert_eq!(o.len(), 1);
                let v = volume(back.tiles[&o[0].0].object(o[0].1).unwrap());
                prop_assert!((v - got).abs() <= 1e-9 * got.max(1.0));
            }
        }
    }
}

#[test]
fn union_of_boxes_that_share_a_wall_is_one_box() {
    let mut s = scene();
    let a = add_box(&mut s, 0.0, 0.0, 10.0, 10.0, 5.0);
    let b = add_box(&mut s, 10.0, 0.0, 6.0, 10.0, 5.0);
    let before = s.project().save();
    let made = s.boolean(a, b, BooleanOp::Union).unwrap();
    assert_healthy(s.project());
    assert_eq!(only(&s), (a.0, made));
    assert!((solid_volume(&s, (a.0, made)) - 800.0).abs() < 1e-9);
    // The seam between them is gone: a plain 16 x 10 x 5 box.
    assert_eq!(
        s.project().tiles[&a.0].object(made).unwrap().faces().len(),
        6
    );
    undo_redo_exact(&mut s, &before);
}

#[test]
fn a_through_hole_leaves_one_solid_with_a_tunnel() {
    let mut s = scene();
    let a = add_box(&mut s, 0.0, 0.0, 10.0, 10.0, 10.0);
    let b = add_box(&mut s, 4.0, 4.0, 2.0, 2.0, 14.0);
    lift(&mut s, b, -2.0);
    let before = s.project().save();
    let made = s.boolean(a, b, BooleanOp::Subtract).unwrap();
    assert_healthy(s.project());
    assert!((solid_volume(&s, (a.0, made)) - 960.0).abs() < 1e-9);
    let obj = s.project().tiles[&a.0].object(made).unwrap();
    let rings = obj
        .faces()
        .values()
        .filter(|f| !f.inner_loops.is_empty())
        .count();
    assert_eq!(rings, 2, "the top and the bottom each have the hole");
    undo_redo_exact(&mut s, &before);
}

#[test]
fn an_empty_result_is_refused() {
    let mut s = scene();
    let small = add_box(&mut s, 3.0, 3.0, 4.0, 4.0, 4.0);
    lift(&mut s, small, 1.0);
    let big = add_box(&mut s, 0.0, 0.0, 10.0, 10.0, 10.0);
    refused(
        &mut s,
        small,
        big,
        BooleanOp::Subtract,
        "error.boolean_empty",
    );
    let far = add_box(&mut s, 40.0, 0.0, 5.0, 5.0, 5.0);
    refused(
        &mut s,
        big,
        far,
        BooleanOp::Intersect,
        "error.boolean_empty",
    );
    refused(
        &mut s,
        big,
        far,
        BooleanOp::Subtract,
        "error.boolean_nothing",
    );
}

#[test]
fn a_cavity_is_refused() {
    let mut s = scene();
    let a = add_box(&mut s, 0.0, 0.0, 10.0, 10.0, 10.0);
    let b = add_box(&mut s, 3.0, 3.0, 2.0, 2.0, 2.0);
    lift(&mut s, b, 4.0);
    refused(&mut s, a, b, BooleanOp::Subtract, "error.boolean_pieces");
}

#[test]
fn a_cut_in_two_is_refused() {
    let mut s = scene();
    let a = add_box(&mut s, 0.0, 0.0, 10.0, 10.0, 5.0);
    let b = add_box(&mut s, 4.0, -1.0, 2.0, 12.0, 9.0);
    lift(&mut s, b, -1.0);
    refused(&mut s, a, b, BooleanOp::Subtract, "error.boolean_pieces");
}

#[test]
fn a_refusal_keeps_a_pending_redo_intact() {
    let mut s = scene();
    let a = add_box(&mut s, 0.0, 0.0, 10.0, 10.0, 10.0);
    let b = add_box(&mut s, 3.0, 3.0, 2.0, 2.0, 2.0);
    lift(&mut s, b, 4.0);
    let c = add_box(&mut s, 40.0, 0.0, 5.0, 5.0, 5.0);
    let d = add_box(&mut s, 42.0, 1.0, 2.0, 2.0, 2.0);
    let before = s.project().save();
    s.boolean(c, d, BooleanOp::Union).unwrap();
    let done = s.project().save();
    s.undo().unwrap();
    assert!(s.can_redo());
    let undone = s.project().save();
    assert_eq!(undone, before);
    // A cavity, a same-object and an empty result: all refused, none touches the redo.
    for (x, y, op, key) in [
        (a, b, BooleanOp::Subtract, "error.boolean_pieces"),
        (a, a, BooleanOp::Union, "error.boolean_same"),
        (a, c, BooleanOp::Intersect, "error.boolean_empty"),
    ] {
        assert_eq!(s.boolean(x, y, op), Err(EditError::Unsupported(key)));
        assert_eq!(s.project().save(), undone);
        assert!(s.can_redo(), "{key}: the pending redo stays");
    }
    s.redo().unwrap();
    assert_eq!(s.project().save(), done, "the redo still applies exactly");
}

#[test]
fn solids_touching_along_an_edge_only_are_refused() {
    let mut s = scene();
    let a = add_box(&mut s, 0.0, 0.0, 10.0, 10.0, 5.0);
    let b = add_box(&mut s, 10.0, 10.0, 5.0, 5.0, 5.0);
    refused(&mut s, a, b, BooleanOp::Union, "error.boolean_contact");
}

#[test]
fn other_refusals() {
    let mut s = scene();
    let a = add_box(&mut s, 0.0, 0.0, 10.0, 10.0, 5.0);
    let b = add_box(&mut s, 5.0, 0.0, 10.0, 10.0, 5.0);
    let far = add_box(&mut s, 1200.0, 0.0, 5.0, 5.0, 5.0);
    assert_ne!(a.0, far.0);
    refused(&mut s, a, far, BooleanOp::Union, "error.boolean_tiles");
    refused(&mut s, a, a, BooleanOp::Union, "error.boolean_same");
    // A stale or hidden object is not an operand.
    let made = s.boolean(a, b, BooleanOp::Union).unwrap();
    let (key, gone) = (a.0, a.1);
    assert_ne!(made, gone);
    refused(
        &mut s,
        (key, gone),
        (key, made),
        BooleanOp::Union,
        "error.boolean_operand",
    );
    s.undo().unwrap();
    s.redo().unwrap();
    s.undo().unwrap();
    s.redo().unwrap();
    // Group members are not top-level.
    s.undo().unwrap();
    s.group(key, &[NodeId::Object(a.1), NodeId::Object(b.1)])
        .unwrap();
    refused(&mut s, a, b, BooleanOp::Union, "error.boolean_operand");
    let group = s.project().tiles[&key]
        .top_level_nodes()
        .into_iter()
        .find(|n| matches!(n, NodeId::Group(_)))
        .unwrap();
    // And nothing works while the group is open.
    s.enter(key, group).unwrap();
    let bytes = s.project().save();
    assert_eq!(
        s.boolean(a, b, BooleanOp::Union),
        Err(EditError::OutOfScope)
    );
    assert_eq!(s.project().save(), bytes);
}

#[test]
fn attributes_tags_and_name_come_from_the_first_object() {
    let mut s = scene();
    let mut pa = prism(0.0, 0.0, 10.0, 10.0, 5.0, 0.0);
    pa.attrs = vec![
        ("lod".into(), AttrValue::Int(2)),
        ("class".into(), AttrValue::Text("Building".into())),
        ("id".into(), AttrValue::Text("B-17".into())),
        ("roof".into(), AttrValue::Text("gable".into())),
        ("height_m".into(), AttrValue::Float(5.0)),
    ];
    let a = add(&mut s, pa);
    let mut pb = prism(3.0, 3.0, 2.0, 2.0, 8.0, 0.0);
    pb.attrs = vec![
        ("class".into(), AttrValue::Text("Other".into())),
        ("id".into(), AttrValue::Text("X-1".into())),
    ];
    let b = add(&mut s, pb);
    s.tag_nodes(a.0, &[NodeId::Object(a.1)], "Block/A").unwrap();
    s.rename_node(a.0, NodeId::Object(a.1), "House").unwrap();
    let before = s.project().save();
    let steps = depth(&mut s);

    let made = s.boolean(a, b, BooleanOp::Union).unwrap();
    assert_eq!(depth(&mut s), steps + 1, "all the writes are one step");
    let doc = &s.project().tiles[&a.0];
    let get = |k: &str| attr(doc, made, NS, k);
    assert_eq!(get("id"), Some(AttrValue::Text("B-17".into())));
    assert_eq!(get("class"), Some(AttrValue::Text("Building".into())));
    assert_eq!(get("lod"), Some(AttrValue::Int(2)));
    assert_eq!(get("roof"), None, "the shape changed");
    assert_eq!(get("height_m"), Some(AttrValue::Float(8.0)));
    assert_eq!(doc.object_name(made), Some("House"));
    assert_eq!(
        doc.node_tags(NodeId::Object(made)),
        &[vec!["Block".to_string(), "A".to_string()]]
    );
    undo_redo_exact(&mut s, &before);
    assert_healthy(s.project());
}

#[test]
fn attributes_in_other_namespaces_carry_over_and_no_height_is_not_invented() {
    let mut s = scene();
    add_box(&mut s, 0.0, 0.0, 10.0, 10.0, 5.0);
    add_box(&mut s, 5.0, 0.0, 10.0, 10.0, 5.0);
    // Write outside `wangungis` through the project, then edit it as a scene.
    let mut project = Project::open(&s.project().save()).unwrap();
    let all = objects(&project);
    let (key, first) = all[0];
    project
        .tiles
        .get_mut(&key)
        .unwrap()
        .attr_set(
            AttrTarget::Entity(EntityRef::Object(first)),
            "other",
            "note",
            AttrValue::Text("kept".into()),
        )
        .unwrap();
    let mut s = Scene::new(project);
    let made = s.boolean(all[0], all[1], BooleanOp::Intersect).unwrap();
    let doc = &s.project().tiles[&key];
    assert_eq!(
        attr(doc, made, "other", "note"),
        Some(AttrValue::Text("kept".into()))
    );
    assert_eq!(attr(doc, made, NS, "height_m"), None);
}

// The tool, driven the way the UI drives it.

const APERTURE: f64 = 0.01;

/// A ray straight down onto `(x, y)` from above.
fn down(x: f64, y: f64) -> PickRay {
    PickRay {
        origin: Point3::new(x, y, 80.0),
        direction: Vec3::new(0.0, 0.0, -1.0),
    }
}

/// A 10 x 10 x 5 box and a 8 x 6 x 5 one that overlaps it by 4 x 6.
fn two() -> Scene {
    let mut s = scene();
    add_box(&mut s, 0.0, 0.0, 10.0, 10.0, 5.0);
    add_box(&mut s, 6.0, 2.0, 8.0, 6.0, 5.0);
    s
}

#[test]
fn typed_letters_and_words_switch_the_operation() {
    let mut s = two();
    let base = depth(&mut s);
    let mut t = Tool::boolean(APERTURE);
    assert_eq!(t.boolean_op(), Some(BooleanOp::Union));
    for (text, op) in [
        ("s", BooleanOp::Subtract),
        ("I", BooleanOp::Intersect),
        ("union", BooleanOp::Union),
        ("Subtract", BooleanOp::Subtract),
        ("u", BooleanOp::Union),
        ("intersect", BooleanOp::Intersect),
    ] {
        t.handle(&mut s, Input::Typed(text.into())).unwrap();
        assert_eq!(t.boolean_op(), Some(op), "{text}");
    }
    assert!(t.handle(&mut s, Input::Typed("2.5".into())).is_err());
    assert_eq!(t.boolean_op(), Some(BooleanOp::Intersect));
    assert_eq!(depth(&mut s), base, "choosing an operation edits nothing");
    // The operation survives Esc.
    t.handle(&mut s, Input::Cancel).unwrap();
    assert_eq!(t.boolean_op(), Some(BooleanOp::Intersect));
    assert_eq!(Tool::roof(APERTURE).boolean_op(), None);
}

#[test]
fn two_clicks_subtract_the_second_from_the_first() {
    let mut s = two();
    let base = depth(&mut s);
    let mut t = Tool::boolean(APERTURE);
    t.handle(&mut s, Input::Typed("s".into())).unwrap();
    let first_hint = t.hint();
    t.handle(&mut s, Input::Hover(down(2.0, 5.0))).unwrap();
    assert_eq!(t.preview().lines.len(), 12, "outline of the solid under it");
    t.handle(&mut s, Input::Click(down(2.0, 5.0))).unwrap();
    assert!(t.busy());
    assert_ne!(t.hint(), first_hint, "the hint moves to the second pick");
    assert_eq!(t.preview().lines.len(), 12, "the first one stays lit");
    // The same solid again, and the empty ground, do nothing.
    t.handle(&mut s, Input::Click(down(2.0, 5.0))).unwrap();
    t.handle(&mut s, Input::Click(down(40.0, 40.0))).unwrap();
    assert!(t.busy());
    assert_eq!(depth(&mut s), base);
    t.handle(&mut s, Input::Click(down(12.0, 5.0))).unwrap();
    assert!(!t.busy());
    assert_eq!(
        t.boolean_op(),
        Some(BooleanOp::Subtract),
        "the operation stays"
    );
    assert_eq!(depth(&mut s), base + 1);
    assert_healthy(s.project());
    // 500 - 4 * 6 * 5: A minus B, not B minus A.
    assert!((solid_volume(&s, only(&s)) - 380.0).abs() < 1e-9);
    s.undo().unwrap();
    assert_eq!(objects(s.project()).len(), 2);
}

#[test]
fn the_operation_typed_between_the_clicks_is_used() {
    let mut s = two();
    let mut t = Tool::boolean(APERTURE);
    t.handle(&mut s, Input::Click(down(12.0, 5.0))).unwrap();
    t.handle(&mut s, Input::Typed("i".into())).unwrap();
    assert!(t.busy(), "typing a letter keeps the first pick");
    t.handle(&mut s, Input::Click(down(2.0, 5.0))).unwrap();
    assert!((solid_volume(&s, only(&s)) - 120.0).abs() < 1e-9);
}

#[test]
fn esc_clears_the_first_pick_and_a_refusal_keeps_it() {
    let mut s = two();
    let mut t = Tool::boolean(APERTURE);
    t.handle(&mut s, Input::Click(down(2.0, 5.0))).unwrap();
    assert!(t.busy());
    t.handle(&mut s, Input::Cancel).unwrap();
    assert!(!t.busy());
    assert!(t.preview().lines.is_empty());
    // A refused second pick (a union with a far, other-tile solid) says why.
    add_box(&mut s, 1200.0, 0.0, 5.0, 5.0, 5.0);
    let bytes = s.project().save();
    t.handle(&mut s, Input::Click(down(2.0, 5.0))).unwrap();
    let err = t.handle(&mut s, Input::Click(down(1202.0, 2.0)));
    assert_eq!(err, Err(EditError::Unsupported("error.boolean_tiles")));
    assert!(t.busy(), "the first pick stays for another try");
    assert_eq!(s.project().save(), bytes);
    t.reset();
    assert!(!t.busy());
    assert_eq!(t.boolean_op(), Some(BooleanOp::Union));
}

#[test]
fn a_refusal_marks_nothing_dirty() {
    let mut s = scene();
    let a = add_box(&mut s, 0.0, 0.0, 10.0, 10.0, 10.0);
    let b = add_box(&mut s, 3.0, 3.0, 2.0, 2.0, 2.0);
    lift(&mut s, b, 4.0);
    let far = add_box(&mut s, 1200.0, 0.0, 5.0, 5.0, 5.0);
    let _ = s.take_dirty();
    for (x, y, op) in [
        (a, b, BooleanOp::Subtract),
        (a, far, BooleanOp::Union),
        (a, a, BooleanOp::Union),
    ] {
        assert!(s.boolean(x, y, op).is_err());
        assert!(s.take_dirty().is_empty(), "{op:?}: no tile to redraw");
    }
    s.boolean(a, b, BooleanOp::Union).unwrap();
    assert_eq!(s.take_dirty().len(), 1, "a success redraws its tile");
}

/// Three boxes: A and B overlap, C is far from both.
fn three() -> Scene {
    let mut s = two();
    add_box(&mut s, 40.0, 0.0, 6.0, 6.0, 5.0);
    s
}

#[test]
fn the_tool_only_picks_what_the_scene_would_combine() {
    let mut s = three();
    let all = objects(s.project());
    let (key, a, b) = (all[0].0, all[0].1, all[1].1);
    s.group(key, &[NodeId::Object(a), NodeId::Object(b)])
        .unwrap();
    let mut t = Tool::boolean(APERTURE);
    // A group member is no operand: hovering is silent, a click says why.
    t.handle(&mut s, Input::Hover(down(2.0, 5.0))).unwrap();
    assert!(t.preview().lines.is_empty());
    let bytes = s.project().save();
    assert_eq!(
        t.handle(&mut s, Input::Click(down(2.0, 5.0))),
        Err(EditError::Unsupported("error.boolean_operand"))
    );
    assert!(!t.busy());
    // Empty ground is no hit and no error.
    assert_eq!(t.handle(&mut s, Input::Click(down(500.0, 500.0))), Ok(()));
    // The loose box is an operand; a group member after it keeps the first pick.
    t.handle(&mut s, Input::Hover(down(43.0, 3.0))).unwrap();
    assert_eq!(t.preview().lines.len(), 12);
    t.handle(&mut s, Input::Click(down(43.0, 3.0))).unwrap();
    assert!(t.busy());
    assert_eq!(
        t.handle(&mut s, Input::Click(down(2.0, 5.0))),
        Err(EditError::Unsupported("error.boolean_operand"))
    );
    assert!(t.busy(), "a wrong second click leaves the first pick");
    assert_eq!(s.project().save(), bytes);
    // With the group open nothing is an operand: the click says so and lets go.
    let group = s.project().tiles[&key]
        .top_level_nodes()
        .into_iter()
        .find(|n| matches!(n, NodeId::Group(_)))
        .unwrap();
    s.enter(key, group).unwrap();
    t.handle(&mut s, Input::Hover(down(43.0, 3.0))).unwrap();
    assert_eq!(t.preview().lines.len(), 12, "only the first pick is lit");
    assert_eq!(
        t.handle(&mut s, Input::Click(down(43.0, 3.0))),
        Err(EditError::OutOfScope)
    );
    assert!(!t.busy(), "the first pick is gone");
    assert!(t.preview().lines.is_empty());
    assert_eq!(t.handle(&mut s, Input::Click(down(500.0, 500.0))), Ok(()));
}

#[test]
fn a_first_pick_that_stopped_being_an_operand_is_dropped_on_refusal() {
    let mut s = three();
    let all = objects(s.project());
    let (key, a, b) = (all[0].0, all[0].1, all[1].1);
    let mut t = Tool::boolean(APERTURE);
    t.handle(&mut s, Input::Click(down(2.0, 5.0))).unwrap();
    assert!(t.busy());
    // The first box goes into a group behind the tool's back.
    let c = all[2].1;
    s.group(key, &[NodeId::Object(a), NodeId::Object(c)])
        .unwrap();
    let bytes = s.project().save();
    let err = t.handle(&mut s, Input::Click(down(12.0, 5.0)));
    assert_eq!(err, Err(EditError::Unsupported("error.boolean_operand")));
    assert!(!t.busy(), "the stale first pick is gone");
    assert!(t.preview().lines.is_empty());
    assert_eq!(s.project().save(), bytes);
    let _ = b;
}

#[test]
fn nothing_of_a_combined_pair_stays_picked_or_lit() {
    let mut s = two();
    let mut t = Tool::boolean(APERTURE);
    t.handle(&mut s, Input::Click(down(2.0, 5.0))).unwrap();
    t.handle(&mut s, Input::Hover(down(12.0, 5.0))).unwrap();
    t.handle(&mut s, Input::Click(down(12.0, 5.0))).unwrap();
    assert!(!t.busy());
    assert!(t.preview().lines.is_empty(), "no outline of hidden solids");
    assert_eq!(t.picked_nodes(), None);
    // Hovering where the operands were lights the result only.
    t.handle(&mut s, Input::Hover(down(2.0, 5.0))).unwrap();
    let lit = t.preview().lines.len();
    assert!(lit > 0);
    // Undo and redo bring operands back and forth; the app resets the tool.
    s.undo().unwrap();
    t.reset();
    assert!(t.preview().lines.is_empty());
    s.redo().unwrap();
    t.reset();
    assert!(!t.busy());
    assert!(t.preview().lines.is_empty());
    assert_eq!(objects(s.project()).len(), 1);
}
