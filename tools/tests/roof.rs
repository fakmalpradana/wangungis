//! `Scene::apply_roof`: one undo step, exact undo, refusals that change
//! nothing, attributes that survive.

use inference::PickRay;
use kernel::{AttrTarget, AttrValue, Document, EntityRef, NodeId, ObjectId};
use kernel::{Point3, Vec3};
use proptest::prelude::*;
use wangungis_scene::project::{Project, TileKey};
use wangungis_scene::{NS, ProjectOrigin};
use wangungis_tools::tool::{Input, Tool};
use wangungis_tools::{EditError, Prism, RoofKind, Scene};

const UTM49S: ProjectOrigin = ProjectOrigin {
    epsg: 32749,
    origin: [430_000.123, 9_150_000.456, 12.5],
};

const KINDS: [RoofKind; 4] = [
    RoofKind::Flat,
    RoofKind::Shed,
    RoofKind::Gable,
    RoofKind::Hip,
];

fn scene() -> Scene {
    Scene::new(Project::new(Some(UTM49S)).unwrap())
}

/// A `l` x `w` rectangle of height `h`, turned by `angle`, at `(cx, cy)`.
fn prism(cx: f64, cy: f64, l: f64, w: f64, angle: f64, h: f64) -> Prism {
    let (s, k) = angle.sin_cos();
    let outer = [[0.0, 0.0], [l, 0.0], [l, w], [0.0, w]]
        .iter()
        .map(|p| [cx + p[0] * k - p[1] * s, cy + p[0] * s + p[1] * k])
        .collect();
    Prism {
        outer,
        holes: vec![],
        height: h,
        attrs: vec![
            ("lod".into(), AttrValue::Int(1)),
            ("class".into(), AttrValue::Text("Building".into())),
        ],
    }
}

fn objects(p: &Project) -> Vec<(TileKey, ObjectId)> {
    p.tiles
        .iter()
        .flat_map(|(k, d)| d.visible_object_ids().into_iter().map(move |o| (*k, o)))
        .collect()
}

fn assert_healthy(p: &Project) {
    for (key, doc) in &p.tiles {
        let report = doc.health_report(None);
        assert!(report.rows.is_empty(), "tile {key:?} unhealthy: {report:?}");
        assert_eq!(report.solids, doc.visible_object_ids().len());
    }
}

fn attr(doc: &Document, o: ObjectId, key: &str) -> Option<AttrValue> {
    let dict = doc
        .attr_get(&AttrTarget::Entity(EntityRef::Object(o)))
        .ok()??;
    dict.get(NS)?.get(key).cloned()
}

fn undo_depth(s: &mut Scene) -> usize {
    let mut n = 0;
    while s.can_undo() {
        s.undo().unwrap();
        n += 1;
    }
    n
}

proptest! {
    #[test]
    fn roofed_boxes_are_solid_and_undo_exactly(
        cx in -3000.0..3000.0f64,
        cy in -3000.0..3000.0f64,
        l in 2.0..60.0f64,
        w in 2.0..60.0f64,
        angle in 0.0..std::f64::consts::TAU,
        h in 2.0..30.0f64,
        frac in 0.05..1.0f64,
        kind in 0usize..4,
    ) {
        let kind = KINDS[kind];
        let mut s = scene();
        prop_assert_eq!(s.add_footprints(&[prism(cx, cy, l, w, angle, h)]).unwrap().added, 1);
        let (key, old) = objects(s.project())[0];
        let before = s.project().save();
        let ridge = frac * l.min(w);

        let made = s.apply_roof(key, old, kind, ridge, 0.0).unwrap();
        assert_healthy(s.project());
        let all = objects(s.project());
        prop_assert_eq!(all.len(), 1);
        prop_assert_eq!(all[0], (key, made));
        let doc = &s.project().tiles[&key];
        prop_assert_eq!(attr(doc, made, "roof"), Some(AttrValue::Text(kind.as_str().into())));
        prop_assert_eq!(attr(doc, made, "class"), Some(AttrValue::Text("Building".into())));
        let after = s.project().save();

        // One step: one undo restores the bytes, one redo the roof.
        s.undo().unwrap();
        prop_assert_eq!(s.project().save(), before);
        prop_assert!(s.can_redo());
        s.redo().unwrap();
        prop_assert_eq!(s.project().save(), after.clone());
        prop_assert_eq!(undo_depth(&mut s), 2);

        // Save and open keep the roof.
        let back = Project::open(&after).unwrap();
        assert_healthy(&back);
        let o = objects(&back);
        prop_assert_eq!(o.len(), 1);
        prop_assert_eq!(
            attr(&back.tiles[&o[0].0], o[0].1, "roof"),
            Some(AttrValue::Text(kind.as_str().into()))
        );
    }
}

#[test]
fn tags_and_name_carry_over() {
    let mut s = scene();
    s.add_footprints(&[prism(0.0, 0.0, 12.0, 8.0, 0.3, 6.0)])
        .unwrap();
    let (key, old) = objects(s.project())[0];
    s.tag_nodes(key, &[NodeId::Object(old)], "Block/A").unwrap();
    s.rename_node(key, NodeId::Object(old), "House").unwrap();
    let made = s.apply_roof(key, old, RoofKind::Gable, 2.5, 0.0).unwrap();
    let doc = &s.project().tiles[&key];
    assert_eq!(doc.object_name(made), Some("House"));
    assert_eq!(
        doc.node_tags(NodeId::Object(made)),
        &[vec!["Block".to_string(), "A".to_string()]]
    );
}

fn refused(s: &mut Scene, key: TileKey, o: ObjectId, kind: RoofKind, r: f64, want: EditError) {
    let before = s.project().save();
    let depth = {
        let mut n = 0;
        while s.can_undo() {
            s.undo().unwrap();
            n += 1;
        }
        for _ in 0..n {
            s.redo().unwrap();
        }
        n
    };
    assert_eq!(s.apply_roof(key, o, kind, r, 0.0), Err(want));
    assert_eq!(s.project().save(), before);
    let mut n = 0;
    while s.can_undo() {
        s.undo().unwrap();
        n += 1;
    }
    assert_eq!(n, depth, "a refusal must not add an undo step");
    for _ in 0..n {
        s.redo().unwrap();
    }
}

/// An L-shaped prism `h` high at `(x, y)`, arms 4 m wide.
fn l_prism(x: f64, y: f64, h: f64) -> Prism {
    Prism {
        outer: vec![
            [x, y],
            [x + 10.0, y],
            [x + 10.0, y + 4.0],
            [x + 4.0, y + 4.0],
            [x + 4.0, y + 10.0],
            [x, y + 10.0],
        ],
        holes: vec![],
        height: h,
        attrs: vec![("class".into(), AttrValue::Text("Building".into()))],
    }
}

/// A 20 x 16 prism with a 8 x 6 courtyard.
fn courtyard_prism(x: f64, y: f64, h: f64) -> Prism {
    Prism {
        outer: vec![[x, y], [x + 20.0, y], [x + 20.0, y + 16.0], [x, y + 16.0]],
        holes: vec![vec![
            [x + 6.0, y + 5.0],
            [x + 6.0, y + 11.0],
            [x + 14.0, y + 11.0],
            [x + 14.0, y + 5.0],
        ]],
        height: h,
        attrs: vec![("class".into(), AttrValue::Text("Building".into()))],
    }
}

#[test]
fn refusals_change_nothing() {
    let mut s = scene();
    s.add_footprints(&[prism(-100.0, 0.0, 10.0, 8.0, 0.4, 5.0)])
        .unwrap();
    let (kb, ob) = objects(s.project())[0];
    // A solid that already has a roof is not an upright prism.
    let roofed = s.apply_roof(kb, ob, RoofKind::Gable, 2.0, 0.0).unwrap();
    for kind in KINDS {
        refused(
            &mut s,
            kb,
            roofed,
            kind,
            2.0,
            EditError::Unsupported("error.roof_not_box"),
        );
    }
    s.undo().unwrap();
    for r in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        refused(
            &mut s,
            kb,
            ob,
            RoofKind::Gable,
            r,
            EditError::Unsupported("error.roof_height"),
        );
    }
    // A flat roof needs no ridge.
    assert!(s.apply_roof(kb, ob, RoofKind::Flat, f64::NAN, 0.0).is_ok());
}

#[test]
fn an_outline_the_roof_cannot_follow_is_refused() {
    // A corner 5 mm long: a prism, but not a footprint with a roof.
    let mut s = scene();
    let short = Prism {
        outer: vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 8.0],
            [9.995, 8.0],
            [0.0, 6.0],
        ],
        holes: vec![],
        height: 5.0,
        attrs: vec![],
    };
    let added = s.add_footprints(&[short]).unwrap();
    assert_eq!(added.added, 1, "{:?}", added.failed);
    let (key, o) = objects(s.project())[0];
    for kind in KINDS {
        refused(
            &mut s,
            key,
            o,
            kind,
            2.0,
            EditError::Unsupported("error.roof_footprint"),
        );
    }
}

/// One undo step, exact undo and redo, save and open, a healthy solid with
/// the roof attribute. The scene is left as it was.
fn roof_round_trip(s: &mut Scene, kind: RoofKind, ridge: f64) {
    let (key, old) = objects(s.project())[0];
    let before = s.project().save();
    let made = s.apply_roof(key, old, kind, ridge, 0.0).unwrap();
    assert_healthy(s.project());
    assert_eq!(objects(s.project()), vec![(key, made)]);
    let doc = &s.project().tiles[&key];
    assert_eq!(attr(doc, made, "roof"), roof_text(kind.as_str()));
    assert_eq!(attr(doc, made, "lod"), Some(AttrValue::Int(2)));
    assert_eq!(attr(doc, made, "class"), roof_text("Building"));
    let after = s.project().save();
    s.undo().unwrap();
    assert_eq!(s.project().save(), before, "{kind:?}: one undo");
    assert!(s.can_redo());
    s.redo().unwrap();
    assert_eq!(s.project().save(), after, "{kind:?}: redo");
    let back = Project::open(&after).unwrap();
    assert_healthy(&back);
    let o = objects(&back);
    assert_eq!(o.len(), 1);
    assert_eq!(
        attr(&back.tiles[&o[0].0], o[0].1, "roof"),
        roof_text(kind.as_str())
    );
    // Leave the scene as it was.
    s.undo().unwrap();
}

#[test]
fn l_shaped_and_courtyard_prisms_get_every_kind_of_roof() {
    for shape in [l_prism(30.0, -20.0, 5.0), courtyard_prism(-40.0, 12.0, 6.0)] {
        let mut s = scene();
        s.add_footprints(&[shape]).unwrap();
        for kind in KINDS {
            let ridge = if kind == RoofKind::Flat { 0.0 } else { 2.0 };
            roof_round_trip(&mut s, kind, ridge);
        }
    }
}

#[test]
fn an_l_shaped_prism_with_a_hip_roof_has_the_expected_shape() {
    let mut s = scene();
    s.add_footprints(&[l_prism(0.0, 0.0, 4.0)]).unwrap();
    let (key, old) = objects(s.project())[0];
    let made = s.apply_roof(key, old, RoofKind::Hip, 3.0, 0.0).unwrap();
    let doc = &s.project().tiles[&key];
    let obj = doc.object(made).unwrap();
    // 1 bottom + 6 walls + 6 roof faces.
    assert_eq!(obj.faces().len(), 13);
    let top = obj
        .faces()
        .values()
        .flat_map(|f| obj.loop_positions(f.outer_loop))
        .map(|p| p.z)
        .fold(f64::NEG_INFINITY, f64::max);
    assert!((top - 7.0).abs() < 1e-9, "ridge at 4 + 3: {top}");
    assert_healthy(s.project());
}

proptest! {
    #[test]
    fn roofed_l_shapes_are_solid_and_undo_exactly(
        cx in -3000.0..3000.0f64,
        cy in -3000.0..3000.0f64,
        a in 2.0..10.0f64,
        b in 2.0..10.0f64,
        dw in 2.0..30.0f64,
        dh in 2.0..30.0f64,
        angle in 0.0..std::f64::consts::TAU,
        h in 2.0..30.0f64,
        // Arms are 2 m wide at least: a ridge up to 5 m stays under 80 degrees.
        ridge in 0.5..5.0f64,
        kind in 0usize..4,
    ) {
        let (s_, c_) = angle.sin_cos();
        let (w, hh) = (b + dw, a + dh);
        let outer = [[0.0, 0.0], [w, 0.0], [w, a], [b, a], [b, hh], [0.0, hh]]
            .iter()
            .map(|p| [cx + p[0] * c_ - p[1] * s_, cy + p[0] * s_ + p[1] * c_])
            .collect();
        let mut s = scene();
        let shape = Prism {
            outer,
            holes: vec![],
            height: h,
            attrs: vec![("class".into(), AttrValue::Text("Building".into()))],
        };
        prop_assert_eq!(s.add_footprints(&[shape]).unwrap().added, 1);
        let kind = KINDS[kind];
        roof_round_trip(&mut s, kind, ridge);
    }
}

#[test]
fn a_group_member_and_an_open_group_are_refused() {
    let mut s = scene();
    s.add_footprints(&[
        prism(0.0, 0.0, 10.0, 8.0, 0.0, 5.0),
        prism(40.0, 0.0, 10.0, 8.0, 0.0, 5.0),
    ])
    .unwrap();
    let all = objects(s.project());
    let (key, a) = all[0];
    let (_, b) = all[1];
    s.group(key, &[NodeId::Object(a), NodeId::Object(b)])
        .unwrap();
    // Members of a group are not top-level.
    refused(&mut s, key, a, RoofKind::Flat, 0.0, EditError::OutOfScope);
    // And nothing works while the group is open.
    let group = s.project().tiles[&key]
        .top_level_nodes()
        .into_iter()
        .find(|n| matches!(n, NodeId::Group(_)))
        .unwrap();
    s.enter(key, group).unwrap();
    refused(&mut s, key, a, RoofKind::Flat, 0.0, EditError::OutOfScope);
}

// Roof tool, driven the way the UI drives it.

const APERTURE: f64 = 0.01;

/// A ray straight down onto `(x, y)` from above.
fn down(x: f64, y: f64) -> PickRay {
    PickRay {
        origin: Point3::new(x, y, 80.0),
        direction: Vec3::new(0.0, 0.0, -1.0),
    }
}

/// A ray along +X at height `z`, from the west, onto the wall at x = 0.
fn at_wall(y: f64, z: f64) -> PickRay {
    PickRay {
        origin: Point3::new(-30.0, y, z),
        direction: Vec3::new(1.0, 0.0, 0.0),
    }
}

/// One 12 x 8 x 6 m box at the origin.
fn boxed() -> Scene {
    let mut s = scene();
    s.add_footprints(&[prism(0.0, 0.0, 12.0, 8.0, 0.0, 6.0)])
        .unwrap();
    s
}

/// Undo steps on the stack, which is left as it was.
fn depth(s: &mut Scene) -> usize {
    let n = undo_depth(s);
    for _ in 0..n {
        s.redo().unwrap();
    }
    n
}

fn only_roof(s: &Scene) -> Option<AttrValue> {
    let all = objects(s.project());
    assert_eq!(all.len(), 1, "one solid expected");
    attr(&s.project().tiles[&all[0].0], all[0].1, "roof")
}

fn roof_text(name: &str) -> Option<AttrValue> {
    Some(AttrValue::Text(name.into()))
}

#[test]
fn typed_letters_and_words_switch_the_kind() {
    let mut s = boxed();
    let base = depth(&mut s);
    let mut t = Tool::roof(APERTURE);
    assert_eq!(t.roof_kind(), Some(RoofKind::Gable));
    for (text, kind) in [
        ("f", RoofKind::Flat),
        ("S", RoofKind::Shed),
        ("hip", RoofKind::Hip),
        ("G", RoofKind::Gable),
        ("Flat", RoofKind::Flat),
        ("shed", RoofKind::Shed),
        ("h", RoofKind::Hip),
        ("M", RoofKind::Mansard),
        ("mansard", RoofKind::Mansard),
        ("gable", RoofKind::Gable),
    ] {
        t.handle(&mut s, Input::Typed(text.into())).unwrap();
        assert_eq!(t.roof_kind(), Some(kind), "{text}");
    }
    assert_eq!(depth(&mut s), base, "choosing a kind edits nothing");
    // The kind survives Esc.
    t.handle(&mut s, Input::Typed("h".into())).unwrap();
    t.handle(&mut s, Input::Cancel).unwrap();
    assert_eq!(t.roof_kind(), Some(RoofKind::Hip));
}

#[test]
fn click_the_top_and_type_a_height_makes_a_gable() {
    let mut s = boxed();
    let base = depth(&mut s);
    let mut t = Tool::roof(APERTURE);
    t.handle(&mut s, Input::Hover(down(6.0, 4.0))).unwrap();
    assert_eq!(t.preview().lines.len(), 4, "outline of the top face");
    assert_eq!(depth(&mut s), base, "hover edits nothing");
    t.handle(&mut s, Input::Click(down(6.0, 4.0))).unwrap();
    assert!(t.busy());
    t.handle(&mut s, Input::Typed("2.5".into())).unwrap();
    assert!(!t.busy());
    assert_eq!(only_roof(&s), roof_text("gable"));
    assert_healthy(s.project());
    assert_eq!(depth(&mut s), base + 1);
    s.undo().unwrap();
    assert_eq!(only_roof(&s), None);
}

#[test]
fn a_second_click_sets_the_ridge_height() {
    let mut s = boxed();
    let mut t = Tool::roof(APERTURE);
    t.handle(&mut s, Input::Typed("h".into())).unwrap();
    t.handle(&mut s, Input::Click(down(6.0, 4.0))).unwrap();
    // A point 3 m over the top face, seen from the west.
    let level = PickRay {
        origin: Point3::new(-30.0, 4.0, 9.0),
        direction: Vec3::new(1.0, 0.0, 0.0),
    };
    t.handle(&mut s, Input::Hover(level)).unwrap();
    t.handle(&mut s, Input::Click(level)).unwrap();
    assert_eq!(only_roof(&s), roof_text("hip"));
    assert_healthy(s.project());
}

#[test]
fn flat_applies_on_the_click() {
    let mut s = boxed();
    let base = depth(&mut s);
    let mut t = Tool::roof(APERTURE);
    t.handle(&mut s, Input::Typed("f".into())).unwrap();
    t.handle(&mut s, Input::Click(down(6.0, 4.0))).unwrap();
    assert!(!t.busy());
    assert_eq!(only_roof(&s), roof_text("flat"));
    assert_eq!(depth(&mut s), base + 1);
}

#[test]
fn escape_disarms_without_a_step() {
    let mut s = boxed();
    let base = depth(&mut s);
    let mut t = Tool::roof(APERTURE);
    t.handle(&mut s, Input::Click(down(6.0, 4.0))).unwrap();
    assert!(t.busy());
    t.handle(&mut s, Input::Cancel).unwrap();
    assert!(!t.busy() && t.preview().lines.is_empty());
    assert_eq!(depth(&mut s), base);
    assert_eq!(only_roof(&s), None);
    // Nothing is armed, so a height has no face to go on.
    assert!(t.handle(&mut s, Input::Typed("2".into())).is_err());
}

#[test]
fn a_wall_is_not_a_roof_target() {
    let mut s = boxed();
    let base = depth(&mut s);
    let mut t = Tool::roof(APERTURE);
    t.handle(&mut s, Input::Hover(at_wall(4.0, 3.0))).unwrap();
    assert!(t.preview().lines.is_empty());
    t.handle(&mut s, Input::Click(at_wall(4.0, 3.0))).unwrap();
    assert!(!t.busy(), "still waiting for the top face");
    assert_eq!(depth(&mut s), base);
}

#[test]
fn the_tool_roofs_an_l_shaped_prism() {
    let mut s = scene();
    s.add_footprints(&[l_prism(0.0, 0.0, 5.0)]).unwrap();
    let base = depth(&mut s);
    let mut t = Tool::roof(APERTURE);
    t.handle(&mut s, Input::Typed("h".into())).unwrap();
    t.handle(&mut s, Input::Hover(down(2.0, 2.0))).unwrap();
    assert_eq!(t.preview().lines.len(), 6, "outline of the L");
    t.handle(&mut s, Input::Click(down(2.0, 2.0))).unwrap();
    t.handle(&mut s, Input::Typed("2".into())).unwrap();
    assert_eq!(only_roof(&s), roof_text("hip"));
    assert_healthy(s.project());
    assert_eq!(depth(&mut s), base + 1);
}

#[test]
fn an_outline_that_cannot_be_roofed_is_refused_and_the_tool_stays() {
    let mut s = scene();
    s.add_footprints(&[Prism {
        outer: vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 8.0],
            [9.995, 8.0],
            [0.0, 6.0],
        ],
        holes: vec![],
        height: 5.0,
        attrs: vec![],
    }])
    .unwrap();
    let before = s.project().save();
    let base = depth(&mut s);
    let mut t = Tool::roof(APERTURE);
    t.handle(&mut s, Input::Click(down(2.0, 2.0))).unwrap();
    assert!(t.busy());
    assert_eq!(
        t.handle(&mut s, Input::Typed("2".into())),
        Err(EditError::Unsupported("error.roof_footprint"))
    );
    assert!(t.busy(), "an error leaves the tool armed");
    // So does a flat roof clicked at once.
    t.handle(&mut s, Input::Cancel).unwrap();
    t.handle(&mut s, Input::Typed("f".into())).unwrap();
    assert_eq!(
        t.handle(&mut s, Input::Click(down(2.0, 2.0))),
        Err(EditError::Unsupported("error.roof_footprint"))
    );
    assert_eq!(s.project().save(), before);
    assert_eq!(depth(&mut s), base);
}

#[test]
fn a_roof_makes_the_solid_lod_2_and_undo_gives_lod_1_back() {
    let mut s = scene();
    s.add_footprints(&[prism(0.0, 0.0, 10.0, 6.0, 0.3, 4.0)])
        .unwrap();
    let (key, old) = objects(s.project())[0];
    assert_eq!(
        attr(&s.project().tiles[&key], old, "lod"),
        Some(AttrValue::Int(1))
    );
    let made = s.apply_roof(key, old, RoofKind::Flat, 0.0, 0.0).unwrap();
    let doc = &s.project().tiles[&key];
    assert_eq!(attr(doc, made, "lod"), Some(AttrValue::Int(2)));
    assert_eq!(attr(doc, made, "roof"), roof_text("flat"));
    // A flat-roofed solid is still a prism: a gable replaces the flat roof.
    let gable = s.apply_roof(key, made, RoofKind::Gable, 2.0, 0.0).unwrap();
    let doc = &s.project().tiles[&key];
    assert_eq!(attr(doc, gable, "roof"), roof_text("gable"));
    assert_eq!(attr(doc, gable, "lod"), Some(AttrValue::Int(2)));
    s.undo().unwrap();
    s.undo().unwrap();
    let (key, back) = objects(s.project())[0];
    let doc = &s.project().tiles[&key];
    assert_eq!(attr(doc, back, "lod"), Some(AttrValue::Int(1)));
    assert_eq!(attr(doc, back, "roof"), None);
}

#[test]
fn a_roof_steeper_than_80_degrees_is_refused_and_changes_nothing() {
    let mut s = scene();
    s.add_footprints(&[prism(0.0, 0.0, 10.0, 6.0, 0.3, 4.0)])
        .unwrap();
    let (key, o) = objects(s.project())[0];
    for kind in [RoofKind::Shed, RoofKind::Gable, RoofKind::Hip] {
        refused(
            &mut s,
            key,
            o,
            kind,
            100.0,
            EditError::Unsupported("error.roof_steep"),
        );
    }
    assert_eq!(
        attr(&s.project().tiles[&key], o, "lod"),
        Some(AttrValue::Int(1))
    );
    assert!(s.apply_roof(key, o, RoofKind::Gable, 2.5, 0.0).is_ok());
}

#[test]
fn a_mansard_roof_fits_a_rectangle_only() {
    let mut s = scene();
    s.add_footprints(&[prism(30.0, -20.0, 12.0, 8.0, 0.6, 4.0)])
        .unwrap();
    // Round trip: healthy, attribute `mansard`, one undo, redo, save/open.
    roof_round_trip(&mut s, RoofKind::Mansard, 2.0);
    // Lower slope (14/3) H / w = 5.8 over 8 m is over 80 degrees.
    let (key, o) = objects(s.project())[0];
    refused(
        &mut s,
        key,
        o,
        RoofKind::Mansard,
        10.0,
        EditError::Unsupported("error.roof_steep"),
    );
    // An L outline is not a rectangle.
    let mut s = scene();
    s.add_footprints(&[l_prism(0.0, 0.0, 4.0)]).unwrap();
    let (key, o) = objects(s.project())[0];
    refused(
        &mut s,
        key,
        o,
        RoofKind::Mansard,
        2.0,
        EditError::Unsupported("error.roof_rect_only"),
    );
}

#[test]
fn an_overhang_is_stored_and_undone_with_the_roof() {
    let mut s = scene();
    s.add_footprints(&[prism(30.0, -20.0, 12.0, 8.0, 0.6, 4.0)])
        .unwrap();
    let (key, old) = objects(s.project())[0];
    let before = s.project().save();
    let made = s.apply_roof(key, old, RoofKind::Gable, 2.5, 0.5).unwrap();
    assert_healthy(s.project());
    let doc = &s.project().tiles[&key];
    assert_eq!(
        attr(doc, made, "roof_overhang"),
        Some(AttrValue::Float(0.5))
    );
    assert_eq!(attr(doc, made, "roof"), roof_text("gable"));
    // Soffit with one hole: a face with one inner loop.
    let obj = doc.object(made).unwrap();
    let holes: Vec<usize> = obj.faces().values().map(|f| f.inner_loops.len()).collect();
    assert_eq!(holes.iter().filter(|&&n| n == 1).count(), 1, "{holes:?}");
    let after = s.project().save();
    s.undo().unwrap();
    assert_eq!(s.project().save(), before);
    s.redo().unwrap();
    assert_eq!(s.project().save(), after);
    // Save and open keep it.
    let back = Project::open(&after).unwrap();
    assert_healthy(&back);
    let o = objects(&back);
    assert_eq!(
        attr(&back.tiles[&o[0].0], o[0].1, "roof_overhang"),
        Some(AttrValue::Float(0.5))
    );
}

#[test]
fn bad_overhangs_are_refused_and_change_nothing() {
    let mut s = scene();
    s.add_footprints(&[prism(0.0, 0.0, 10.0, 6.0, 0.3, 4.0)])
        .unwrap();
    let (key, o) = objects(s.project())[0];
    let before = s.project().save();
    let want = Err(EditError::Unsupported("error.roof_overhang"));
    for (kind, r, oh) in [
        (RoofKind::Flat, 0.0, 0.5),
        (RoofKind::Gable, 2.0, -1.0),
        (RoofKind::Gable, 2.0, 0.005),
        (RoofKind::Gable, 2.0, f64::NAN),
        // Clearance: 0.05 * 0.04 / 3 under 1 cm.
        (RoofKind::Gable, 0.04, 0.05),
    ] {
        assert_eq!(s.apply_roof(key, o, kind, r, oh), want, "{kind:?} {oh}");
    }
    assert_eq!(s.project().save(), before);
}

#[test]
fn the_roof_tool_takes_ridge_and_overhang() {
    let mut s = boxed();
    let mut t = Tool::roof(APERTURE);
    t.handle(&mut s, Input::Click(down(6.0, 4.0))).unwrap();
    t.handle(&mut s, Input::Typed("2.5;0.4".into())).unwrap();
    assert!(!t.busy());
    let (key, o) = objects(s.project())[0];
    assert_eq!(
        attr(&s.project().tiles[&key], o, "roof_overhang"),
        Some(AttrValue::Float(0.4))
    );
    assert_healthy(s.project());
}

#[test]
fn a_boolean_drops_the_overhang_with_the_roof() {
    let mut s = scene();
    s.add_footprints(&[
        prism(0.0, 0.0, 12.0, 8.0, 0.0, 4.0),
        prism(6.0, 0.0, 12.0, 8.0, 0.0, 9.0),
    ])
    .unwrap();
    let all = objects(s.project());
    let (key, a) = all[0];
    let roofed = s.apply_roof(key, a, RoofKind::Gable, 2.5, 0.5).unwrap();
    let b = objects(s.project())
        .into_iter()
        .find(|x| x.1 != roofed)
        .unwrap();
    let made = s
        .boolean((key, roofed), b, wangungis_tools::BooleanOp::Union)
        .unwrap();
    let doc = &s.project().tiles[&key];
    assert_eq!(attr(doc, made, "roof_overhang"), None);
    assert_eq!(attr(doc, made, "roof"), None);
}
