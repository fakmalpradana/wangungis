//! `Scene::apply_roof`: one undo step, exact undo, refusals that change
//! nothing, attributes that survive.

use kernel::{AttrTarget, AttrValue, Document, EntityRef, NodeId, ObjectId};
use proptest::prelude::*;
use wangungis_scene::project::{Project, TileKey};
use wangungis_scene::{NS, ProjectOrigin};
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

        let made = s.apply_roof(key, old, kind, ridge).unwrap();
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
    let made = s.apply_roof(key, old, RoofKind::Gable, 2.5).unwrap();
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
    assert_eq!(s.apply_roof(key, o, kind, r), Err(want));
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

#[test]
fn refusals_change_nothing() {
    let mut s = scene();
    let l_shape = Prism {
        outer: vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 4.0],
            [4.0, 4.0],
            [4.0, 8.0],
            [0.0, 8.0],
        ],
        holes: vec![],
        height: 5.0,
        attrs: vec![],
    };
    let mut ringed = prism(100.0, 0.0, 20.0, 15.0, 0.0, 5.0);
    ringed.holes = vec![vec![[105.0, 4.0], [110.0, 4.0], [110.0, 9.0], [105.0, 9.0]]];
    let tri = Prism {
        outer: vec![[200.0, 0.0], [210.0, 0.0], [205.0, 8.0]],
        holes: vec![],
        height: 5.0,
        attrs: vec![],
    };
    s.add_footprints(&[
        prism(-100.0, 0.0, 10.0, 8.0, 0.4, 5.0),
        l_shape,
        ringed,
        tri,
        prism(300.0, 0.0, 10.0, 8.0, 0.0, 5.0),
    ])
    .unwrap();
    let all = objects(s.project());
    assert_eq!(all.len(), 5);
    let by_x = |s: &Scene, x: f64| {
        all.iter()
            .copied()
            .find(|(k, o)| {
                let doc = &s.project().tiles[k];
                let c = k.center()[0];
                wangungis_scene::project::node_points(doc, NodeId::Object(*o))
                    .iter()
                    .any(|p| (p.x + c - x).abs() < 30.0)
            })
            .unwrap()
    };
    let (kb, ob) = by_x(&s, -100.0);
    for x in [0.0, 100.0, 200.0] {
        let (k, o) = by_x(&s, x);
        refused(
            &mut s,
            k,
            o,
            RoofKind::Gable,
            2.0,
            EditError::Unsupported("error.roof_not_box"),
        );
    }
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
    assert!(s.apply_roof(kb, ob, RoofKind::Flat, f64::NAN).is_ok());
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
