//! Tag colours: kept in every tile, one undo step over the project.

use std::collections::BTreeMap;

use inference::PickRay;
use kernel::{AttrTarget, AttrValue, EntityRef, Point3, Transform, Vec3};
use proptest::prelude::*;
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::{Project, TileKey};
use wangungis_tools::tool::{Input, Tool};
use wangungis_tools::{EditError, Scene};

const RED: [u8; 3] = [200, 30, 30];
const BLUE: [u8; 3] = [20, 40, 220];

fn scene() -> Scene {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.0, 9_150_000.0, 0.0],
    };
    Scene::new(Project::new(Some(origin)).unwrap())
}

fn ray(at: [f64; 3]) -> PickRay {
    let origin = Point3::new(at[0] - 15.0, at[1] - 25.0, at[2] + 40.0);
    PickRay {
        origin,
        direction: Point3::new(at[0], at[1], at[2]) - origin,
    }
}

/// A 5 x 4 x 3 box at `x`, y = 10, tagged `tag`. Returns its tile.
fn tagged_box(s: &mut Scene, x: f64, tag: &str) -> TileKey {
    let mut r = Tool::rectangle(0.01);
    r.handle(s, Input::Click(ray([x, 10.0, 0.0]))).unwrap();
    r.handle(s, Input::Hover(ray([x + 2.0, 12.0, 0.0])))
        .unwrap();
    r.handle(s, Input::Typed("5;4".into())).unwrap();
    let mut p = Tool::push_pull(0.01);
    p.handle(s, Input::Click(ray([x + 2.0, 12.0, 0.0])))
        .unwrap();
    p.handle(s, Input::Typed("3".into())).unwrap();
    let key = TileKey::of([x + 2.0, 12.0]);
    let node = *s.project().tiles[&key]
        .top_level_nodes()
        .last()
        .expect("box made");
    s.tag_nodes(key, &[node], tag).unwrap();
    key
}

fn target(tag: &str) -> AttrTarget {
    AttrTarget::Entity(EntityRef::Tag(tag.split('/').map(String::from).collect()))
}

/// What one tile stores for `tag`.
fn stored(s: &Scene, key: TileKey, tag: &str) -> Option<AttrValue> {
    let doc = &s.project().tiles[&key];
    let dict = doc.attr_get(&target(tag)).ok()??;
    dict.get("wangungis")?.get("color").cloned()
}

fn hex(text: &str) -> Option<AttrValue> {
    Some(AttrValue::Text(text.into()))
}

fn colour(s: &Scene, tag: &str) -> Option<[u8; 3]> {
    s.tags().into_iter().find(|t| t.0 == tag)?.2
}

#[test]
fn a_colour_reaches_every_tile_in_one_step_and_survives_rename_delete_and_reopen() {
    let mut s = scene();
    let a = tagged_box(&mut s, 10.0, "Lama");
    let b = tagged_box(&mut s, 3_010.0, "Lama");
    assert_ne!(a, b);
    assert_eq!(colour(&s, "Lama"), None);

    s.set_tag_color("Lama", Some(RED)).unwrap();
    for key in [a, b] {
        assert_eq!(stored(&s, key, "Lama"), hex("#c81e1e"));
    }
    s.undo().unwrap();
    for key in [a, b] {
        assert_eq!(stored(&s, key, "Lama"), None, "one step for both tiles");
    }
    s.redo().unwrap();
    assert_eq!(colour(&s, "Lama"), Some(RED));

    // The same value again, and clearing what has none, make no step.
    s.set_tag_color("Lama", Some(RED)).unwrap();
    s.set_tag_color("Lain", None).unwrap();
    s.undo().unwrap();
    assert_eq!(colour(&s, "Lama"), None);
    s.redo().unwrap();

    s.rename_tag("Lama", "Baru").unwrap();
    assert_eq!(colour(&s, "Baru"), Some(RED));
    assert_eq!(stored(&s, b, "Baru"), hex("#c81e1e"));
    s.delete_tag("Baru").unwrap();
    assert_eq!(colour(&s, "Baru"), None);
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(colour(&s, "Baru"), Some(RED), "undoing the delete");

    let back = Scene::new(Project::open(&s.project().save()).unwrap());
    assert_eq!(colour(&back, "Baru"), Some(RED));

    s.set_tag_color("Baru", None).unwrap();
    assert_eq!(colour(&s, "Baru"), None);
    s.undo().unwrap();
    assert_eq!(colour(&s, "Baru"), Some(RED));
}

#[test]
fn a_new_tile_gets_the_colours_and_undo_takes_them_back() {
    let mut s = scene();
    tagged_box(&mut s, 10.0, "Bangunan");
    s.set_tag_color("Bangunan", Some(BLUE)).unwrap();
    let mut r = Tool::rectangle(0.01);
    r.handle(&mut s, Input::Click(ray([3_010.0, 10.0, 0.0])))
        .unwrap();
    r.handle(&mut s, Input::Hover(ray([3_012.0, 12.0, 0.0])))
        .unwrap();
    r.handle(&mut s, Input::Typed("5;4".into())).unwrap();
    let new = TileKey::of([3_012.0, 12.0]);
    assert_eq!(stored(&s, new, "Bangunan"), hex("#1428dc"));
    s.undo().unwrap();
    assert_eq!(stored(&s, new, "Bangunan"), None);
    assert!(s.project().tiles[&new].visible_sketch_ids().is_empty());
    s.redo().unwrap();
    assert_eq!(stored(&s, new, "Bangunan"), hex("#1428dc"));
    assert_eq!(s.project().tiles[&new].visible_sketch_ids().len(), 1);
}

#[test]
fn a_footprint_import_that_makes_a_tile_colours_it() {
    let mut s = scene();
    tagged_box(&mut s, 10.0, "Bangunan");
    s.set_tag_color("Bangunan", Some(BLUE)).unwrap();
    let ring = [[5_000.0, 0.0], [5_010.0, 0.0], [5_010.0, 10.0]];
    s.add_footprints(&[wangungis_tools::Prism {
        outer: ring.to_vec(),
        height: 3.0,
        holes: Vec::new(),
        attrs: Vec::new(),
    }])
    .unwrap();
    let new = TileKey::of([5_005.0, 5.0]);
    assert_eq!(stored(&s, new, "Bangunan"), hex("#1428dc"));
    s.undo().unwrap();
    assert_eq!(stored(&s, new, "Bangunan"), None);
}

#[test]
fn the_first_tile_wins_and_an_unreadable_value_is_no_colour() {
    let mut s = scene();
    let a = tagged_box(&mut s, 10.0, "T");
    let b = tagged_box(&mut s, 3_010.0, "T");
    let mut project = Project::open(&s.project().save()).unwrap();
    let mut put = |key: TileKey, value: AttrValue| {
        let doc = project.tiles.get_mut(&key).unwrap();
        doc.set_tag_hidden(vec!["T".into()], false);
        doc.attr_set(target("T"), "wangungis", "color", value)
            .unwrap();
    };
    assert!(a < b);
    put(a, AttrValue::Text("red".into()));
    put(b, AttrValue::Text("#010203".into()));
    let mut s = Scene::new(project);
    assert_eq!(colour(&s, "T"), Some([1, 2, 3]), "`red` cannot be read");
    s.set_tag_color("T", Some(RED)).unwrap();
    assert_eq!(stored(&s, a, "T"), hex("#c81e1e"));
    assert_eq!(stored(&s, b, "T"), hex("#c81e1e"));

    let mut project = Project::open(&s.project().save()).unwrap();
    let doc = project.tiles.get_mut(&b).unwrap();
    doc.attr_set(
        target("T"),
        "wangungis",
        "color",
        AttrValue::Text("#000001".into()),
    )
    .unwrap();
    assert_eq!(colour(&Scene::new(project), "T"), Some(RED));
}

#[test]
fn no_colour_change_inside_an_open_group() {
    let mut s = scene();
    let key = tagged_box(&mut s, 10.0, "T");
    let nodes = s.project().tiles[&key].top_level_nodes();
    let group = s.group(key, &nodes).unwrap();
    s.enter(key, group).unwrap();
    assert_eq!(s.set_tag_color("T", Some(RED)), Err(EditError::OutOfScope));
}

type State = BTreeMap<TileKey, (Vec<Option<AttrValue>>, Vec<[i64; 3]>)>;

/// The stored colours and every vertex (µm), by tile; tiles with neither left out.
fn state(s: &Scene) -> State {
    let mut out = State::new();
    for (key, doc) in &s.project().tiles {
        let colours = ["A", "B"].map(|t| stored(s, *key, t)).to_vec();
        let mut at: Vec<[i64; 3]> = doc
            .visible_object_ids()
            .into_iter()
            .flat_map(|o| doc.object(o).unwrap().vertices().values())
            .map(|v| [v.position.x, v.position.y, v.position.z].map(|c| (c * 1e6).round() as i64))
            .collect();
        at.sort_unstable();
        if !at.is_empty() || colours.iter().any(Option::is_some) {
            out.insert(*key, (colours, at));
        }
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

    /// Colours set and cleared between geometry edits in several tiles, new
    /// tiles among them: undo brings back every state, redo repeats it.
    #[test]
    fn colours_and_edits_undo_and_redo_together(
        ops in proptest::collection::vec((0u8..4, 0usize..3, 0u8..3), 1..12),
    ) {
        let mut s = scene();
        let keys = [
            tagged_box(&mut s, 10.0, "A"),
            tagged_box(&mut s, 3_010.0, "B"),
        ];
        let mut states = vec![state(&s)];
        let mut far = 6_010.0;
        for (op, which, value) in ops {
            let tag = ["A", "B"][which % 2];
            let before = state(&s);
            // Whether the call made a step: one that changes nothing makes none.
            let made = match op {
                0 => {
                    let colour = [None, Some(RED), Some(BLUE)][value as usize];
                    s.set_tag_color(tag, colour).unwrap();
                    state(&s) != before
                }
                1 => {
                    let key = keys[which % 2];
                    let node = s.project().tiles[&key].top_level_nodes()[0];
                    let by = Transform::translation(Vec3::new(f64::from(value) + 0.5, 0.0, 0.0));
                    s.transform_nodes(key, &[node], &by).unwrap();
                    true
                }
                2 => {
                    let mut r = Tool::rectangle(0.01);
                    r.handle(&mut s, Input::Click(ray([far, 10.0, 0.0]))).unwrap();
                    r.handle(&mut s, Input::Hover(ray([far + 2.0, 12.0, 0.0]))).unwrap();
                    r.handle(&mut s, Input::Typed("5;4".into())).unwrap();
                    far += 3_000.0;
                    true
                }
                _ => {
                    let key = keys[which % 2];
                    let node = s.project().tiles[&key].top_level_nodes()[0];
                    let path = vec![tag.to_string()];
                    let has = s.project().tiles[&key].node_tags(node).contains(&path);
                    s.tag_nodes(key, &[node], tag).unwrap();
                    !has
                }
            };
            if made {
                states.push(state(&s));
            }
        }
        for want in states.iter().rev().skip(1) {
            s.undo().unwrap();
            prop_assert_eq!(&state(&s), want);
        }
        for want in states.iter().skip(1) {
            s.redo().unwrap();
            prop_assert_eq!(&state(&s), want);
        }
    }
}
