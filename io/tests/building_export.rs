//! Building groups in CityJSON: installations, several levels of detail, what is
//! left out. The CityGML twins are in `citygml.rs`.

mod common;

use common::*;
use kernel::{AttrTarget, AttrValue, EntityRef, GroupId, NodeId, ObjectId, Vec3};
use serde_json::Value;
use wangungis_io::{
    ExportError, export, export_cityjson, export_cityjson_report, validate_project,
};
use wangungis_scene::project::{Project, TileKey, lod_rep};
use wangungis_tools::{Part, PartPlace, Prism, Scene, Section, TerrainPatch};

const KEY: TileKey = TileKey::ORIGIN;

fn json(s: &Scene) -> Value {
    serde_json::from_slice(&export_cityjson(s.project(), None).unwrap()).unwrap()
}

/// The ids of the CityObjects of `kind`, in order.
fn of_type(v: &Value, kind: &str) -> Vec<String> {
    v["CityObjects"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, o)| o["type"] == kind)
        .map(|(k, _)| k.clone())
        .collect()
}

fn lods(o: &Value) -> Vec<&str> {
    o["geometry"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["lod"].as_str().unwrap())
        .collect()
}

/// How many surfaces of `kind` geometry `n` of `o` has.
fn surfaces(o: &Value, n: usize, kind: &str) -> usize {
    o["geometry"][n]["semantics"]["surfaces"]
        .as_array()
        .map_or(0, |a| a.iter().filter(|s| s["type"] == kind).count())
}

fn faces(o: &Value, n: usize) -> usize {
    o["geometry"][n]["boundaries"][0].as_array().unwrap().len()
}

fn skipped(s: &Scene) -> (usize, Vec<String>) {
    let (_, r) = export_cityjson_report(s.project(), None).unwrap();
    (r.objects, r.skipped_ids)
}

/// Sets `wangungis.<key>` on an entity of the origin tile, past the tools.
fn set(p: &mut Project, on: EntityRef, key: &str, v: AttrValue) {
    p.tile_mut(KEY)
        .unwrap()
        .attr_set(AttrTarget::Entity(on), "wangungis", key, v)
        .unwrap();
}

/// `nodes` as a building group.
fn group(p: &mut Project, nodes: &[NodeId]) -> GroupId {
    let (g, _) = p.tile_mut(KEY).unwrap().group_nodes(nodes).unwrap();
    set(p, EntityRef::Group(g), "building", AttrValue::Int(1));
    g
}

/// A box at `x`, named, with `lod_rep` when given.
fn named_box(p: &mut Project, x: f64, h: f64, id: &str, rep: Option<i64>) -> (NodeId, ObjectId) {
    let node = add_box(p.tile_mut(KEY).unwrap(), x, 0.0, 4.0, 3.0, h);
    let NodeId::Object(o) = node else { panic!() };
    set(p, EntityRef::Object(o), "attr.id", AttrValue::Int(0));
    set(p, EntityRef::Object(o), "id", AttrValue::Text(id.into()));
    if let Some(rep) = rep {
        set(p, EntityRef::Object(o), "lod_rep", AttrValue::Int(rep));
    }
    (node, o)
}

/// A column instance at the top level: a component marked as a part.
fn column(s: &mut Scene, x: f64) -> NodeId {
    let place = PartPlace::ground(kernel::Point3::new(x, -5.0, 0.0));
    let part = Part::Column {
        section: Section::Round,
        diameter: 0.3,
        height: 3.0,
    };
    s.add_part(&place, &part).unwrap()
}

#[test]
fn a_building_group_is_one_building_with_its_levels_and_installations() {
    let House { s, .. } = lod_house();
    let v = json(&s);
    assert_eq!(of_type(&v, "Building"), ["h"]);
    let parts = of_type(&v, "BuildingInstallation");
    assert_eq!(parts.len(), 2);
    assert_eq!(v["CityObjects"].as_object().unwrap().len(), 3);
    let b = &v["CityObjects"]["h"];
    assert_eq!(lods(b), ["1", "2", "3"]);
    // LOD 1: a block, no surfaces. LOD 2: the gable house, no openings. LOD 3: with.
    assert_eq!(faces(b, 0), 6);
    assert!(b["geometry"][0].get("semantics").is_none());
    assert_eq!(faces(b, 1), 7);
    assert_eq!(surfaces(b, 1, "RoofSurface"), 1);
    assert_eq!(surfaces(b, 1, "Window") + surfaces(b, 1, "Door"), 0);
    assert_eq!(surfaces(b, 2, "Door"), 1);
    assert!(surfaces(b, 2, "Window") >= 4);
    // One value per face in each geometry.
    for n in [1, 2] {
        let values = b["geometry"][n]["semantics"]["values"][0]
            .as_array()
            .unwrap();
        assert_eq!(values.len(), faces(b, n), "geometry {n}");
    }
    // Attributes of the highest level, and how the LOD 1 height was chosen.
    assert_eq!(b["attributes"]["lod1_height"], "mean_roof");
    assert_eq!(b["attributes"]["roofType"], "1030");
    assert_eq!(b["attributes"]["measuredHeight"], 6.0);
    let children: Vec<&str> = b["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    assert_eq!(children.len(), 2);
    for id in &parts {
        assert!(children.contains(&id.as_str()));
        let part = &v["CityObjects"][id];
        assert_eq!(part["parents"], serde_json::json!(["h"]));
        assert_eq!(part["geometry"].as_array().unwrap().len(), 1);
        assert_eq!(part["geometry"][0]["type"], "Solid");
        assert_eq!(part["geometry"][0]["lod"], "3");
        assert!(part["geometry"][0].get("semantics").is_none());
        assert!(part.get("children").is_none());
    }
    assert_eq!(skipped(&s), (3, vec![]));
}

/// The check looks at what is shown; each level of the building passes it.
#[test]
fn the_check_looks_at_the_shown_level() {
    let House { mut s, group } = lod_house();
    // LOD 3 has the two balconies with it.
    for (lod, seen) in [(1, 1), (2, 1), (3, 3)] {
        s.show_lod(KEY, NodeId::Group(group), lod).unwrap();
        let checked = validate_project(s.project());
        assert_eq!(checked.checked, seen, "LOD {lod}");
        assert_eq!(wangungis_io::solid_count(s.project()), seen, "LOD {lod}");
        assert!(checked.problems.is_empty(), "{:?}", checked.problems);
    }
}

#[test]
fn the_shown_level_does_not_change_the_file() {
    let House { mut s, group } = lod_house();
    let highest = export_cityjson(s.project(), None).unwrap();
    let gml = wangungis_io::export_citygml(s.project(), None).unwrap();
    for lod in [1, 2] {
        s.show_lod(KEY, NodeId::Group(group), lod).unwrap();
        let v = json(&s);
        assert_eq!(of_type(&v, "BuildingInstallation").len(), 2, "LOD {lod}");
        assert_eq!(lods(&v["CityObjects"]["h"]), ["1", "2", "3"]);
        assert_eq!(skipped(&s), (3, vec![]));
    }
    // Same solids, so the same bytes.
    assert_eq!(export_cityjson(s.project(), None).unwrap(), highest);
    assert_eq!(
        wangungis_io::export_citygml(s.project(), None).unwrap(),
        gml
    );
}

#[test]
fn a_part_hidden_by_the_user_is_left_out_at_every_level() {
    for by_tag in [false, true] {
        for lod in [3, 1] {
            let House { s, group } = lod_house();
            let mut p = Project::open(&s.project().save()).unwrap();
            let part = group_parts(&s, KEY, group)[0];
            let doc = p.tile_mut(KEY).unwrap();
            if by_tag {
                let tag = vec!["off".to_owned()];
                doc.add_node_tag(part, tag.clone()).unwrap();
                doc.set_tag_hidden(tag, true);
            } else {
                doc.set_node_user_hidden(part, true);
            }
            let mut s = Scene::new(p);
            s.show_lod(KEY, NodeId::Group(group), lod).unwrap();
            let v = json(&s);
            assert_eq!(
                of_type(&v, "BuildingInstallation").len(),
                1,
                "{by_tag} {lod}"
            );
            assert_eq!(
                v["CityObjects"]["h"]["children"].as_array().unwrap().len(),
                1
            );
            assert_eq!(skipped(&s), (2, vec![]));
        }
    }
}

#[test]
fn a_hidden_or_tag_hidden_building_is_not_exported() {
    let mut house = lod_house();
    house
        .s
        .add_footprints(&[Prism {
            outer: rect(30.0, 0.0, 4.0, 4.0),
            holes: vec![],
            height: 3.0,
            attrs: vec![("id".into(), AttrValue::Text("other".into()))],
        }])
        .unwrap();
    let House { s, group } = house;
    let bytes = s.project().save();
    for how in 0..3 {
        let mut p = Project::open(&bytes).unwrap();
        let tag = vec!["off".to_owned()];
        let doc = p.tile_mut(KEY).unwrap();
        let solids: Vec<NodeId> = doc.group_members(group).unwrap();
        match how {
            0 => {
                doc.set_node_user_hidden(NodeId::Group(group), true);
            }
            1 => {
                doc.add_node_tag(NodeId::Group(group), tag.clone()).unwrap();
                doc.set_tag_hidden(tag, true);
            }
            // The solids' own tag: all levels carry it.
            _ => {
                for o in solids.iter().filter(|n| matches!(n, NodeId::Object(_))) {
                    doc.add_node_tag(*o, tag.clone()).unwrap();
                }
                doc.set_tag_hidden(tag, true);
            }
        }
        let v = json(&Scene::new(p));
        assert!(v["CityObjects"].get("h").is_none(), "{how}");
        assert!(v["CityObjects"].get("other").is_some());
        assert!(of_type(&v, "BuildingInstallation").is_empty(), "{how}");
        // Parts that still show, with no building to belong to, stay objects of their own.
        let left = v["CityObjects"].as_object().unwrap().len();
        assert_eq!(left, if how == 2 { 3 } else { 1 }, "{how}");
    }
}

#[test]
fn a_building_in_an_ordinary_group_is_still_one_building() {
    let House { s, group } = lod_house();
    let mut p = Project::open(&s.project().save()).unwrap();
    p.tile_mut(KEY)
        .unwrap()
        .group_nodes(&[NodeId::Group(group)])
        .unwrap();
    let mut s = Scene::new(p);
    s.show_lod(KEY, NodeId::Group(group), 1).unwrap();
    let v = json(&s);
    assert_eq!(of_type(&v, "Building"), ["h"]);
    assert_eq!(of_type(&v, "BuildingInstallation").len(), 2);
    assert_eq!(lods(&v["CityObjects"]["h"]), ["1", "2", "3"]);
}

#[test]
fn of_two_solids_of_one_level_the_visible_then_the_first_is_written() {
    // (hidden: first, second) and which of the two wins.
    for (hidden, winner) in [
        ((false, false), "a"),
        ((true, false), "b"),
        ((false, true), "a"),
        ((true, true), "a"),
    ] {
        let mut p = project();
        let (a, _) = named_box(&mut p, 0.0, 2.0, "a", Some(2));
        let (b, _) = named_box(&mut p, 10.0, 5.0, "b", Some(2));
        group(&mut p, &[a, b]);
        let doc = p.tile_mut(KEY).unwrap();
        doc.set_node_user_hidden(a, hidden.0);
        doc.set_node_user_hidden(b, hidden.1);
        let s = Scene::new(p);
        let v = json(&s);
        let loser = if winner == "a" { "b" } else { "a" };
        assert_eq!(of_type(&v, "Building"), [winner], "{hidden:?}");
        assert_eq!(lods(&v["CityObjects"][winner]), ["2"]);
        assert_eq!(skipped(&s), (1, vec![loser.to_owned()]));
        // The check names the one left out, when it is shown.
        let loser_hidden = if loser == "a" { hidden.0 } else { hidden.1 };
        let checked = validate_project(s.project());
        let found: Vec<_> = checked
            .problems
            .iter()
            .map(|p| (&*p.id, p.exported))
            .collect();
        let want: &[_] = if loser_hidden { &[] } else { &[(loser, false)] };
        assert_eq!(found, want, "{hidden:?}");
    }
}

#[test]
fn other_main_solids_are_buildings_of_their_own_and_parts_join_the_levels() {
    let mut p = project();
    let (plain, _) = named_box(&mut p, 0.0, 2.0, "plain", None);
    let (one, _) = named_box(&mut p, 10.0, 2.0, "one", Some(1));
    let (two, _) = named_box(&mut p, 20.0, 3.0, "two", Some(2));
    let mut s = Scene::new(p);
    let part = column(&mut s, 40.0);
    let mut p = Project::open(&s.project().save()).unwrap();
    group(&mut p, &[plain, one, two, part]);
    let s = Scene::new(p);
    let v = json(&s);
    // Keyed by the highest level; no class attribute, still a Building.
    assert_eq!(of_type(&v, "Building"), ["plain", "two"]);
    assert_eq!(lods(&v["CityObjects"]["two"]), ["1", "2"]);
    assert_eq!(lods(&v["CityObjects"]["plain"]), ["1"]);
    let parts = of_type(&v, "BuildingInstallation");
    assert_eq!(v["CityObjects"][&parts[0]]["parents"][0], "two");
    assert_eq!(v["CityObjects"]["two"]["children"][0], *parts[0]);
    assert!(v["CityObjects"]["plain"].get("children").is_none());
}

#[test]
fn parts_without_a_main_solid_are_generic_objects() {
    let mut s = Scene::new(project());
    let part = column(&mut s, 0.0);
    let mut p = Project::open(&s.project().save()).unwrap();
    group(&mut p, &[part]);
    let v = json(&Scene::new(p));
    assert_eq!(of_type(&v, "GenericCityObject").len(), 1);
    assert_eq!(v["CityObjects"].as_object().unwrap().len(), 1);
}

#[test]
fn a_part_that_is_not_a_solid_is_counted_and_not_a_child() {
    let House { mut s, group } = lod_house();
    s.add_terrain(&[TerrainPatch {
        tile: KEY,
        positions: vec![[50.0, 0.0, 0.0], [51.0, 0.0, 0.0], [50.0, 1.0, 0.0]],
        triangles: vec![[0, 1, 2]],
    }])
    .unwrap();
    let mut p = Project::open(&s.project().save()).unwrap();
    let doc = p.tile_mut(KEY).unwrap();
    let sheet = *doc.visible_object_ids().last().unwrap();
    let (_, instance, _) = doc.make_component(&[NodeId::Object(sheet)]).unwrap();
    doc.reparent_nodes(&[NodeId::Instance(instance)], Some(group))
        .unwrap();
    set(
        &mut p,
        EntityRef::Instance(instance),
        "part",
        AttrValue::Text("canopy".into()),
    );
    // The export reads the attributes of the solid before those of the instance.
    set(
        &mut p,
        EntityRef::Object(sheet),
        "id",
        AttrValue::Text("sheet".into()),
    );
    let s = Scene::new(p);
    let v = json(&s);
    assert_eq!(
        v["CityObjects"]["h"]["children"].as_array().unwrap().len(),
        2
    );
    assert!(v["CityObjects"].get("sheet").is_none());
    assert_eq!(skipped(&s), (3, vec!["sheet".to_owned()]));
}

#[test]
fn a_window_in_a_lower_level_is_wall_there() {
    let House { s, group } = lod_house();
    // `Scene` refuses a window on a lower level, so such a model is made past it:
    // LOD 3 is called 1 while the window is cut.
    // Ids are those of the reopened project, the group's apart.
    let renumber = |s: &Scene, changes: &dyn Fn(&kernel::Document, ObjectId) -> Option<i64>| {
        let mut p = Project::open(&s.project().save()).unwrap();
        let doc = &p.tiles[&KEY];
        let changes: Vec<(ObjectId, i64)> = doc
            .group_members(group)
            .unwrap()
            .into_iter()
            .filter_map(|n| match n {
                NodeId::Object(o) => Some((o, changes(doc, o)?)),
                _ => None,
            })
            .collect();
        for (o, rep) in changes {
            set(&mut p, EntityRef::Object(o), "lod_rep", AttrValue::Int(rep));
        }
        Scene::new(p)
    };
    let mut s = renumber(&s, &|doc, o| (lod_rep(doc, o) == Some(3)).then_some(1));
    s.show_lod(KEY, NodeId::Group(group), 2).unwrap();
    let two = of_lod(&s, KEY, group, 2);
    let (wall, start, along, len) = front_wall(&s, KEY, two);
    s.add_opening(
        KEY,
        two,
        wall,
        start + along * (0.5 * len) + Vec3::new(0.0, 0.0, 1.5),
        wangungis_tools::OpeningSpec::new(wangungis_tools::OpeningKind::Window),
    )
    .unwrap();
    // Back: the cut solid, which the window raised to 3, is LOD 2 again. Of the
    // two called 1 the source is the one with more than the six faces of a block.
    let s = renumber(&s, &|doc, o| match lod_rep(doc, o) {
        Some(3) => Some(2),
        Some(1) if doc.object(o).unwrap().faces().len() > 6 => Some(3),
        _ => None,
    });
    let v = json(&s);
    let b = &v["CityObjects"]["h"];
    assert_eq!(lods(b), ["1", "2", "3"]);
    assert!(faces(b, 1) > 7, "the recess is there");
    assert_eq!(surfaces(b, 1, "Window"), 0);
    assert_eq!(
        b["geometry"][1]["semantics"]["values"][0]
            .as_array()
            .unwrap()
            .len(),
        faces(b, 1)
    );
}

#[test]
fn a_hidden_building_inside_a_shown_group_is_not_exported() {
    let House { s, group } = lod_house();
    let mut p = Project::open(&s.project().save()).unwrap();
    let doc = p.tile_mut(KEY).unwrap();
    doc.group_nodes(&[NodeId::Group(group)]).unwrap();
    doc.set_node_user_hidden(NodeId::Group(group), true);
    add_box(doc, 30.0, 0.0, 4.0, 4.0, 3.0);
    let v = json(&Scene::new(p));
    assert_eq!(v["CityObjects"].as_object().unwrap().len(), 1, "the box");
}

/// The extent and the envelope hold a lower level that reaches further.
#[test]
fn the_extent_holds_the_lower_levels() {
    let mut p = project();
    let (one, _) = named_box(&mut p, 0.0, 9.0, "one", Some(1));
    let (two, _) = named_box(&mut p, 20.0, 3.0, "two", Some(2));
    group(&mut p, &[one, two]);
    let s = Scene::new(p);
    let extent = json(&s)["metadata"]["geographicalExtent"].clone();
    let near = |v: &Value, want: f64| assert!((v.as_f64().unwrap() - want).abs() < 1e-3, "{v}");
    near(&extent[0], ORIGIN.origin[0]);
    near(&extent[5], ORIGIN.origin[2] + 9.0);
    let gml = wangungis_io::export_citygml(s.project(), None).unwrap();
    let gml = String::from_utf8(gml).unwrap();
    let top = gml.split("<gml:upperCorner>").nth(1).unwrap();
    let z = top.split('<').next().unwrap().rsplit(' ').next().unwrap();
    assert!(
        (z.parse::<f64>().unwrap() - (ORIGIN.origin[2] + 9.0)).abs() < 1e-3,
        "{z}"
    );
}

/// The model check names every level of a building as the file does.
#[test]
fn the_check_names_a_lower_level_like_its_building() {
    let House { s, group } = lod_house();
    let mut p = Project::open(&s.project().save()).unwrap();
    // Ids are those of the reopened project.
    let doc = &p.tiles[&KEY];
    let solids: Vec<ObjectId> = doc
        .group_members(group)
        .unwrap()
        .into_iter()
        .filter_map(|n| match n {
            NodeId::Object(o) => Some(o),
            _ => None,
        })
        .collect();
    let of = |lod| {
        *solids
            .iter()
            .find(|&&o| lod_rep(doc, o) == Some(lod))
            .unwrap()
    };
    let (two, three) = (of(2), of(3));
    for &o in &solids {
        set(
            &mut p,
            EntityRef::Object(o),
            "id",
            AttrValue::Text(String::new()),
        );
    }
    // LOD 2 with its roof painted as wall: the check warns about it.
    let doc = p.tile_mut(KEY).unwrap();
    let wall = doc
        .object(three)
        .unwrap()
        .faces()
        .keys()
        .filter_map(|f| doc.face_material(three, f))
        .find(|&m| doc.material(m).unwrap().name == "wangungis:wall")
        .unwrap();
    let roof: Vec<_> = doc
        .object(two)
        .unwrap()
        .faces()
        .iter()
        .filter(|(_, f)| f.plane.normal().z > 0.1)
        .map(|(id, _)| id)
        .collect();
    for f in roof {
        doc.paint_face(two, f, Some(wall)).unwrap();
    }
    let mut s = Scene::new(p);
    s.show_lod(KEY, NodeId::Group(group), 2).unwrap();
    let v = json(&s);
    let building = of_type(&v, "Building");
    let checked = validate_project(s.project());
    assert_eq!(checked.problems.len(), 1, "{:?}", checked.problems);
    assert_eq!(checked.problems[0].id, building[0]);
    assert!(checked.problems[0].exported);
}

/// A balcony on a turned wall is written in its building and on its own: on the
/// 0.1 mm grid its thin faces stay flat enough for the stricter rule too.
#[test]
fn a_balcony_on_a_turned_wall_is_written_with_and_without_its_building() {
    let mut s = Scene::new(project());
    let (sin, cos) = 0.3_f64.sin_cos();
    let outline = rect(0.0, 0.0, 12.0, 9.0)
        .into_iter()
        .map(|[x, y]| [x * cos - y * sin, x * sin + y * cos])
        .collect();
    s.add_footprints(&[building(outline, vec![], 6.0, &[])])
        .unwrap();
    let o = last_object(&s);
    let (_, start, along, len) = front_wall(&s, KEY, o);
    let place = PartPlace {
        tile: KEY,
        object: Some(o),
        at: start + along * (0.5 * len) + Vec3::new(0.0, 0.0, 3.0),
        outward: Vec3::new(along.y, -along.x, 0.0),
    };
    let part = s.add_part(&place, &balcony()).unwrap();
    assert_eq!(skipped(&s), (2, vec![]));
    let mut p = Project::open(&s.project().save()).unwrap();
    p.tile_mut(KEY)
        .unwrap()
        .reparent_nodes(&[part], None)
        .unwrap();
    assert_eq!(skipped(&Scene::new(p)), (2, vec![]));
}

/// A window on a LOD 2 building makes its top level LOD 3, so that it is
/// written as a window; one undo takes both back.
#[test]
fn a_window_on_a_lod_two_building_is_exported_in_lod_three() {
    let (mut s, group) = lod_two_house();
    let node = NodeId::Group(group);
    let two = of_lod(&s, KEY, group, 2);
    let before = json(&s);
    assert_eq!(lods(&before["CityObjects"]["h"]), ["1", "2"]);
    let (wall, start, along, len) = front_wall(&s, KEY, two);
    s.add_opening(
        KEY,
        two,
        wall,
        start + along * (0.5 * len) + Vec3::new(0.0, 0.0, 1.5),
        wangungis_tools::OpeningSpec::new(wangungis_tools::OpeningKind::Window),
    )
    .unwrap();
    let v = json(&s);
    let b = &v["CityObjects"]["h"];
    assert_eq!(lods(b), ["1", "3"]);
    assert_eq!(surfaces(b, 1, "Window"), 1);
    s.undo().unwrap();
    assert_eq!(json(&s), before);
    assert_eq!(s.building_lods(KEY, node).unwrap().shown, 2);
}

/// The parts of a building in a component go with its highest level there too.
#[test]
fn a_component_at_a_lower_level_is_written_without_the_parts() {
    let count = |lod| {
        let House { mut s, group } = lod_house();
        s.show_lod(KEY, NodeId::Group(group), lod).unwrap();
        s.make_component(KEY, &[NodeId::Group(group)]).unwrap();
        json(&s)["CityObjects"].as_object().unwrap().len()
    };
    assert_eq!((count(1), count(2)), (1, 1));
    assert!(count(3) > 1);
}

/// The mesh formats of Hew's writers hold what is on screen, as OBJ does: not the lower
/// levels of a building, not a hidden solid.
#[test]
fn mesh_formats_leave_out_what_is_hidden() {
    let (s, group) = lod_two_house();
    let mut p = Project::open(&s.project().save()).unwrap();
    let same = |p: &Project, what: &str| {
        let obj = String::from_utf8(export(p, "obj").unwrap()).unwrap();
        let stl = export(p, "stl").unwrap();
        let faces = obj.lines().filter(|l| l.starts_with("f ")).count();
        let triangles = u32::from_le_bytes(stl[80..84].try_into().unwrap()) as usize;
        assert!(faces > 0);
        assert_eq!(triangles, faces, "{what}");
    };
    same(&p, "one tile");
    add_box(
        p.tile_mut(TileKey { i: 1, j: 0 }).unwrap(),
        0.0,
        0.0,
        2.0,
        2.0,
        2.0,
    );
    same(&p, "two tiles");
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    doc.set_node_user_hidden(NodeId::Group(group), true);
    same(&p, "the building hidden");
    let (s, group) = lod_two_house();
    let mut p = Project::open(&s.project().save()).unwrap();
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    // The group stays shown: only what is in it is hidden.
    for node in doc.group_members(group).unwrap() {
        doc.set_node_user_hidden(node, true);
    }
    for format in ["stl", "glb", "3mf"] {
        assert!(
            matches!(export(&p, format), Err(ExportError::NothingToExport)),
            "{format}"
        );
    }
}
