//! STL, GLB and 3MF leave out exactly what OBJ does, wherever it is hidden.

mod common;

use common::{add_box, lod_house};
use kernel::{AttrTarget, AttrValue, Document, EntityRef, NodeId, Point3, Transform, Vec3};
use proptest::prelude::*;
use wangungis_io::{ExportError, export, sidecars};
use wangungis_scene::project::{Project, TileKey};

const FORMATS: [&str; 3] = ["stl", "glb", "3mf"];
const NODES: usize = 14;

/// One tile holding solids at every depth: top, group, component, nested component
/// (also placed on its own, so it stays seen there). The nodes, in a fixed order.
fn fill(doc: &mut Document) -> Vec<NodeId> {
    // `add_box` returns the last top-level node, which is a group or instance once there is one.
    let b = |doc: &mut Document, k: u32| {
        let before = doc.visible_object_ids();
        add_box(doc, f64::from(k) * 6.0, 0.0, 2.0, 3.0, 1.0 + f64::from(k));
        let new = doc
            .visible_object_ids()
            .into_iter()
            .find(|o| !before.contains(o));
        NodeId::Object(new.unwrap())
    };
    let top = b(doc, 0);
    let (g1, g2) = (b(doc, 1), b(doc, 2));
    let (group, _) = doc.group_nodes(&[g1, g2]).unwrap();
    let (m1, m2) = (b(doc, 3), b(doc, 4));
    let (inner, inner_at, _) = doc.make_component(&[m1, m2]).unwrap();
    let (d, e) = (b(doc, 5), b(doc, 6));
    let (f, h) = (b(doc, 7), b(doc, 8));
    let (deep, _) = doc.group_nodes(&[f, h]).unwrap();
    let (outer, first, _) = doc
        .make_component(&[d, e, NodeId::Group(deep), NodeId::Instance(inner_at)])
        .unwrap();
    // A mirrored copy and the inner component on its own.
    let flipped = Transform::scale(Vec3::new(1.0, -1.0, 1.0))
        .then(&Transform::translation(Vec3::new(0.0, -40.0, 0.0)));
    let (second, _) = doc.place_instance(outer, flipped).unwrap();
    let (alone, _) = doc
        .place_instance(inner, Transform::translation(Vec3::new(0.0, 40.0, 0.0)))
        .unwrap();
    let mut nodes = vec![
        top,
        NodeId::Group(group),
        g1,
        NodeId::Instance(first),
        NodeId::Instance(second),
        NodeId::Instance(alone),
    ];
    for def in [outer, inner] {
        for node in doc.def_member_nodes(def).unwrap() {
            nodes.push(node);
            if let NodeId::Group(g) = node {
                nodes.extend(doc.group_members(g).unwrap());
            }
        }
    }
    assert_eq!(nodes.len(), NODES);
    nodes
}

/// 1: hidden by the user; 2: hidden through a tag.
fn hide(doc: &mut Document, nodes: &[NodeId], how: &[u8]) {
    let tag = vec!["off".to_owned()];
    for (&node, &how) in nodes.iter().zip(how) {
        match how {
            1 => doc.set_node_user_hidden(node, true),
            2 => {
                doc.add_node_tag(node, tag.clone()).unwrap();
                doc.set_tag_hidden(tag.clone(), true);
            }
            _ => {}
        }
    }
}

type Triangle = [[f64; 3]; 3];

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn float(b: &[u8], at: usize) -> f64 {
    f32::from_le_bytes(b[at..at + 4].try_into().unwrap()).into()
}

fn obj(bytes: &[u8]) -> Vec<Triangle> {
    let mut v: Vec<[f64; 3]> = Vec::new();
    let mut out = Vec::new();
    for line in std::str::from_utf8(bytes).unwrap().lines() {
        let mut w = line.split_whitespace();
        match w.next() {
            Some("v") => v.push(std::array::from_fn(|_| w.next().unwrap().parse().unwrap())),
            Some("f") => out.push(std::array::from_fn(|_| {
                v[w.next().unwrap().parse::<usize>().unwrap() - 1]
            })),
            _ => {}
        }
    }
    out
}

/// Binary STL, in millimeters.
fn stl(b: &[u8]) -> Vec<Triangle> {
    (0..word(b, 80) as usize)
        .map(|t| {
            std::array::from_fn(|k| {
                std::array::from_fn(|i| float(b, 84 + t * 50 + 12 + k * 12 + i * 4) / 1000.0)
            })
        })
        .collect()
}

/// Y up, which turns the model without mirroring it, so the volume stands.
fn glb(b: &[u8]) -> Vec<Triangle> {
    let len = word(b, 12) as usize;
    let json: serde_json::Value = serde_json::from_slice(&b[20..20 + len]).unwrap();
    let bin = &b[20 + len + 8..];
    let start = |accessor: &serde_json::Value| {
        let a = &json["accessors"][accessor.as_u64().unwrap() as usize];
        let view = &json["bufferViews"][a["bufferView"].as_u64().unwrap() as usize];
        let at = view["byteOffset"].as_u64().unwrap_or(0) + a["byteOffset"].as_u64().unwrap_or(0);
        (at as usize, a["count"].as_u64().unwrap() as usize)
    };
    let mut out = Vec::new();
    for prim in json["meshes"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["primitives"].as_array().unwrap())
    {
        let (points, _) = start(&prim["attributes"]["POSITION"]);
        let (indices, count) = start(&prim["indices"]);
        for t in 0..count / 3 {
            out.push(std::array::from_fn(|k| {
                let p = word(bin, indices + (t * 3 + k) * 4) as usize;
                std::array::from_fn(|i| float(bin, points + p * 12 + i * 4))
            }));
        }
    }
    out
}

/// Hew stores the 3MF entries uncompressed, one `<mesh>` per solid.
fn threemf(b: &[u8]) -> Vec<Triangle> {
    let text = String::from_utf8_lossy(b);
    let value = |tag: &str, name: &str| -> f64 {
        let rest = &tag[tag.find(&format!(" {name}=\"")).unwrap() + name.len() + 3..];
        rest[..rest.find('"').unwrap()].parse().unwrap()
    };
    let mut out = Vec::new();
    for mesh in text.split("<mesh>").skip(1) {
        let mesh = &mesh[..mesh.find("</mesh>").unwrap()];
        let v: Vec<[f64; 3]> = mesh
            .split("<vertex ")
            .skip(1)
            .map(|t| {
                let t = format!(" {t}");
                ["x", "y", "z"].map(|n| value(&t, n))
            })
            .collect();
        for t in mesh.split("<triangle ").skip(1) {
            let t = format!(" {t}");
            out.push(["v1", "v2", "v3"].map(|n| v[value(&t, n) as usize]));
        }
    }
    out
}

fn volume(t: &[Triangle]) -> f64 {
    t.iter()
        .map(|[a, b, c]| {
            let p = |v: &[f64; 3]| Point3::new(v[0], v[1], v[2]).to_vec();
            p(a).dot(p(b).cross(p(c))) / 6.0
        })
        .sum()
}

/// Every mesh format shows what OBJ shows, and the project is left alone.
fn agree(project: &Project) -> Result<(), TestCaseError> {
    let before = project.save();
    let want = export(project, "obj");
    for format in FORMATS {
        let got = export(project, format);
        match &want {
            Err(e) => {
                prop_assert!(matches!(e, ExportError::NothingToExport), "{e:?}");
                prop_assert!(
                    matches!(got, Err(ExportError::NothingToExport)),
                    "{format}: {got:?}"
                );
            }
            Ok(want) => {
                let want = obj(want);
                let got = got.unwrap();
                let got = match format {
                    "stl" => stl(&got),
                    "glb" => glb(&got),
                    _ => threemf(&got),
                };
                prop_assert_eq!(got.len(), want.len(), "{} triangles", format);
                // f32 at a kilometer out is good to 0.1 mm, on faces of a few m².
                let (got, want) = (volume(&got), volume(&want));
                prop_assert!((got - want).abs() < 0.5, "{format}: {got} vs {want}");
            }
        }
    }
    prop_assert_eq!(project.save(), before);
    Ok(())
}

fn hidden() -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(
        prop_oneof![6 => Just(0u8), 1 => Just(1u8), 1 => Just(2u8)],
        NODES,
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn hew_formats_leave_out_what_obj_does(a in hidden(), b in hidden(), two in any::<bool>()) {
        let mut project = Project::new(None).unwrap();
        let keys = [TileKey::ORIGIN, TileKey { i: 1, j: 0 }];
        for (key, how) in keys.into_iter().zip([a, b]).take(1 + usize::from(two)) {
            let doc = project.tile_mut(key).unwrap();
            let nodes = fill(doc);
            hide(doc, &nodes, &how);
        }
        agree(&project)?;
    }
}

#[test]
fn all_members_hidden_leaves_the_component_out() {
    let mut project = Project::new(None).unwrap();
    let doc = project.tile_mut(TileKey::ORIGIN).unwrap();
    let a = add_box(doc, 0.0, 0.0, 2.0, 2.0, 2.0);
    let b = add_box(doc, 5.0, 0.0, 2.0, 2.0, 2.0);
    let (def, ..) = doc.make_component(&[a, b]).unwrap();
    for member in doc.def_member_nodes(def).unwrap() {
        doc.set_node_user_hidden(member, true);
    }
    for format in ["obj", "stl", "glb", "3mf"] {
        assert!(
            matches!(export(&project, format), Err(ExportError::NothingToExport)),
            "{format}"
        );
    }
}

/// The parts of a building at a lower level of detail, inside a component.
#[test]
fn parts_of_a_hidden_lod_in_a_component() {
    for lod in [1, 2, 3] {
        let mut house = lod_house();
        let key = TileKey::ORIGIN;
        let group = NodeId::Group(house.group);
        house.s.show_lod(key, group, lod).unwrap();
        house.s.make_component(key, &[group]).unwrap();
        agree(house.s.project()).unwrap();
    }
}

/// Tiles of a file from elsewhere may not agree on which tags are hidden. One tile's
/// answer must not take away what another shows.
#[test]
fn a_tag_hidden_in_one_tile_hides_nothing_in_another() {
    let mut p = Project::new(None).unwrap();
    let tag = vec!["roof".to_owned()];
    let one = p.tile_mut(TileKey::ORIGIN).unwrap();
    add_box(one, 0.0, 0.0, 2.0, 3.0, 1.0);
    one.set_tag_hidden(tag.clone(), true);
    let other = p.tile_mut(TileKey { i: 1, j: 0 }).unwrap();
    add_box(other, 0.0, 0.0, 2.0, 3.0, 1.0);
    let node = other.top_level_nodes()[0];
    other.add_node_tag(node, tag).unwrap();
    agree(&p).unwrap();
    assert_eq!(stl(&export(&p, "stl").unwrap()).len(), 24);
}

/// A tag's colour is for the screen: no export changes with it.
#[test]
fn a_coloured_tag_exports_the_same() {
    let mut doc = Document::new();
    add_box(&mut doc, 0.0, 0.0, 2.0, 3.0, 1.0);
    let node = doc.top_level_nodes()[0];
    let tag = vec!["red".to_owned()];
    doc.add_node_tag(node, tag.clone()).unwrap();
    doc.set_tag_hidden(tag.clone(), false);
    let mut project = Project::from_document(doc).unwrap();
    // OBJ's materials travel beside it.
    let formats = ["obj", "stl", "glb", "3mf"];
    let all = |p: &Project| formats.map(|f| (export(p, f).unwrap(), sidecars(p, f)));
    let plain = all(&project);
    let target = AttrTarget::Entity(EntityRef::Tag(tag));
    let red = AttrValue::Text("#ff0000".into());
    let tile = project.tiles.get_mut(&TileKey::ORIGIN).unwrap();
    tile.attr_set(target, "wangungis", "color", red).unwrap();
    assert!(all(&project) == plain);
}
