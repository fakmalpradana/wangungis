//! Projects written by v0.4 (Hew v1.3.1, manifest version 22) open with everything
//! in them. The files were made by that build and must not be written again.

use kernel::{AttrTarget, AttrValue, EntityRef, NodeId};
use wangungis_scene::NS;
use wangungis_scene::project::Project;

fn fixture(name: &str) -> Vec<u8> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/v04");
    std::fs::read(format!("{dir}/{name}")).unwrap()
}

/// Each building is a 10 x 8 x 3.5 m block called Balai with a painted roof.
fn check(p: &Project, buildings: usize) {
    let origin = p.origin.unwrap();
    assert_eq!(origin.epsg, 32748);
    assert_eq!(origin.origin, [700_000.0, 9_310_000.0, 0.0]);
    let section = p.section().unwrap();
    assert_eq!((section.point[2], section.active), (2.0, false));
    let mut seen = 0;
    for doc in p.tiles.values() {
        for id in doc.visible_object_ids() {
            seen += 1;
            let node = NodeId::Object(id);
            let o = doc.object(id).unwrap();
            assert_eq!(o.watertight(), kernel::WatertightState::Watertight);
            assert_eq!((o.faces().len(), o.vertices().len()), (6, 8));
            for k in 0..3 {
                let at = |f: fn(f64, f64) -> f64, from| {
                    let all = o.vertices().values().map(|v| v.position);
                    all.map(|p| [p.x, p.y, p.z][k]).fold(from, f)
                };
                let size = at(f64::max, f64::MIN) - at(f64::min, f64::MAX);
                assert!((size - [10.0, 8.0, 3.5][k]).abs() < 1e-9, "{k}: {size}");
            }
            assert_eq!(doc.object_name(id), Some("Balai"));
            assert_eq!(doc.node_tags(node).len(), 1);
            let painted: Vec<_> = (o.faces().iter())
                .filter_map(|(f, face)| Some((face, doc.face_material(id, f)?)))
                .collect();
            assert_eq!(painted.len(), 1);
            assert!(painted[0].0.plane.normal().z > 0.99);
            let paint = doc.material(painted[0].1).unwrap();
            assert_eq!(paint.color, kernel::Rgba8::rgb(200, 60, 30));
            let attrs = doc
                .attr_get(&AttrTarget::Entity(EntityRef::Object(id)))
                .unwrap()
                .unwrap();
            assert_eq!(attrs[NS].get("lod"), Some(&AttrValue::Int(1)));
            assert_eq!(attrs[NS].get("height_m"), Some(&AttrValue::Float(3.5)));
        }
    }
    assert_eq!(seen, buildings);
}

#[test]
fn a_v04_project_opens_whole_and_saves_in_the_new_format() {
    for (name, buildings) in [("one-tile.hew", 1), ("two-tiles.wangun", 2)] {
        let old = fixture(name);
        assert!(Project::is_older_format(&old), "{name}");
        let p = Project::open(&old).unwrap();
        check(&p, buildings);
        let new = p.save();
        assert!(!Project::is_older_format(&new), "{name}");
        let back = Project::open(&new).unwrap();
        check(&back, buildings);
        assert_eq!(back.save(), new, "{name}: saving again changes nothing");
    }
}

#[test]
fn what_is_no_project_has_no_older_format() {
    let old = fixture("one-tile.hew");
    for junk in [&b""[..], b"milik orang", &old[..old.len() / 2]] {
        assert!(!Project::is_older_format(junk));
    }
}
