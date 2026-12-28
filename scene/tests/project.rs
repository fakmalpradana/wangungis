//! Kernel tiles and the project container (ADR-004, ADR-006): splitting a
//! large document must be lossless (same objects, same world positions within
//! 1 mm, attributes kept), every tile must stay within the kernel frame bound,
//! and save → open → save must be byte-identical. A container that does not
//! match what this crate writes must be refused, never guessed at.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use kernel::{AttrTarget, AttrValue, Document, EntityRef, NodeId, ObjectId, Plane, Point3, Vec3};
use proptest::prelude::*;
use wangungis_scene::project::{
    MANIFEST, Project, ProjectError, Section, TileKey, horizontal_reach,
};
use wangungis_scene::{KERNEL_FRAME_BOUND_M, NS, ProjectOrigin};

const MM: f64 = 1e-3;
const UTM49S: ProjectOrigin = ProjectOrigin {
    epsg: 32749,
    origin: [430_000.123, 9_150_000.456, 12.5],
};

/// Axis-aligned `w` x `d` x 3 m box with its corner at (x, y, 0), tagged with
/// attribute `wangungis.id = id`.
fn add_box(doc: &mut Document, x: f64, y: f64, w: f64, d: f64, id: i64) -> ObjectId {
    let p = |a: f64, b: f64| Point3::new(x + a, y + b, 0.0);
    let ring = [p(0.0, 0.0), p(w, 0.0), p(w, d), p(0.0, d)];
    let sk = doc.add_sketch(Plane::from_polygon(&ring).unwrap());
    let s = doc.sketch_mut(sk).unwrap();
    for k in 0..4 {
        s.add_segment(ring[k], ring[(k + 1) % 4]).unwrap();
    }
    let r = doc.extrudable_regions(sk).unwrap();
    let o = doc.extrude_region(sk, r[0], 3.0).unwrap().0;
    doc.attr_set(
        AttrTarget::Entity(EntityRef::Object(o)),
        NS,
        "id",
        AttrValue::Int(id),
    )
    .unwrap();
    o
}

fn id_of(doc: &Document, o: ObjectId) -> i64 {
    let d = doc
        .attr_get(&AttrTarget::Entity(EntityRef::Object(o)))
        .unwrap()
        .expect("object attributes survive");
    match d[NS]["id"] {
        AttrValue::Int(i) => i,
        ref v => panic!("id {v:?}"),
    }
}

/// XY-and-Z bounds of an object's vertices, shifted by `shift`.
fn bounds(doc: &Document, o: ObjectId, shift: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for v in doc.object(o).unwrap().vertices().values() {
        let p = [v.position.x, v.position.y, v.position.z];
        for k in 0..3 {
            lo[k] = lo[k].min(p[k] + shift[k]);
            hi[k] = hi[k].max(p[k] + shift[k]);
        }
    }
    (lo, hi)
}

fn world_objects(doc: &Document) -> Vec<ObjectId> {
    doc.top_level_nodes()
        .into_iter()
        .flat_map(|n| doc.leaf_objects_under(n))
        .collect()
}

/// Every object of `src` appears exactly once across `p`, in the tile its
/// anchor names, at the same world position within 1 mm, with its id.
fn assert_lossless(src: &Document, p: &Project, split: bool) {
    let want: BTreeMap<i64, ([f64; 3], [f64; 3])> = world_objects(src)
        .into_iter()
        .map(|o| (id_of(src, o), bounds(src, o, [0.0; 3])))
        .collect();
    let mut seen = BTreeMap::new();
    for (key, tile) in &p.tiles {
        assert!(
            horizontal_reach(tile) <= KERNEL_FRAME_BOUND_M,
            "tile {key:?} reaches {} m",
            horizontal_reach(tile)
        );
        for o in world_objects(tile) {
            let id = id_of(tile, o);
            let (lo, hi) = bounds(tile, o, key.center());
            let (wlo, whi) = want[&id];
            for k in 0..3 {
                assert!(
                    (lo[k] - wlo[k]).abs() <= MM && (hi[k] - whi[k]).abs() <= MM,
                    "object {id} moved: {lo:?}..{hi:?} vs {wlo:?}..{whi:?}"
                );
            }
            let home = if split {
                TileKey::of([(wlo[0] + whi[0]) / 2.0, (wlo[1] + whi[1]) / 2.0])
            } else {
                TileKey::ORIGIN
            };
            assert_eq!(*key, home, "object {id} in the wrong tile");
            assert!(seen.insert(id, *key).is_none(), "object {id} twice");
        }
    }
    assert_eq!(seen.len(), want.len(), "objects lost");
}

#[test]
fn small_document_stays_one_plain_hew() {
    let mut doc = Document::new();
    UTM49S.write(&mut doc).unwrap();
    add_box(&mut doc, 10.0, 20.0, 5.0, 4.0, 1);
    add_box(&mut doc, -1_200.0, 300.0, 5.0, 4.0, 2);
    let src = Document::load(&doc.save()).unwrap();
    let p = Project::from_document(doc).unwrap();
    assert!(p.single().is_some());
    assert_lossless(&src, &p, false);
    // Saves as a plain .hew that Hew itself loads, with the origin intact.
    let plain = Document::load(&p.save()).unwrap();
    assert_eq!(ProjectOrigin::read(&plain).unwrap(), Some(UTM49S));
}

#[test]
fn split_keeps_world_sketches_in_the_origin_tile() {
    let mut doc = Document::new();
    add_box(&mut doc, 0.0, 0.0, 5.0, 4.0, 1);
    add_box(&mut doc, 3_000.0, 0.0, 5.0, 4.0, 2);
    let loose = doc.add_sketch(
        Plane::from_polygon(&[
            Point3::new(2_000.0, 0.0, 0.0),
            Point3::new(2_010.0, 0.0, 0.0),
            Point3::new(2_010.0, 10.0, 0.0),
        ])
        .unwrap(),
    );
    doc.sketch_mut(loose)
        .unwrap()
        .add_segment(
            Point3::new(2_000.0, 0.0, 0.0),
            Point3::new(2_010.0, 0.0, 0.0),
        )
        .unwrap();
    let sketches = doc.sketch_ids().len();
    let p = Project::from_document(doc).unwrap();
    assert_eq!(p.tiles[&TileKey::ORIGIN].sketch_ids().len(), sketches);
}

#[test]
fn object_longer_than_a_tile_is_refused() {
    let mut doc = Document::new();
    // One 3.6 km object: its anchor is the origin, but it reaches 1.8 km.
    add_box(&mut doc, -1_800.0, 0.0, 3_600.0, 10.0, 1);
    match Project::from_document(doc) {
        Err(ProjectError::TooFar { tile, reach_m }) => {
            assert_eq!(tile, TileKey::ORIGIN);
            assert!(reach_m > 1_800.0);
        }
        other => panic!("expected TooFar, got {other:?}"),
    }
}

#[test]
fn point_outside_the_project_is_refused() {
    let mut doc = Document::new();
    add_box(&mut doc, 49_990.0, 0.0, 20.0, 4.0, 1);
    assert!(matches!(
        Project::from_document(doc),
        Err(ProjectError::Origin(
            wangungis_scene::OriginError::OutOfBound(_)
        ))
    ));
}

/// Moved drawing axes, a user-hidden root, a group, and a visibly hidden
/// instance inside that group: each lands in place, hidden state kept.
#[test]
fn split_keeps_axes_hidden_state_groups_and_instances() {
    let mut doc = Document::new();
    add_box(&mut doc, 0.0, 0.0, 5.0, 4.0, 1);
    let hidden = add_box(&mut doc, 2_000.0, 0.0, 5.0, 4.0, 2);
    doc.set_node_user_hidden(NodeId::Object(hidden), true);
    let a = add_box(&mut doc, 3_000.0, 0.0, 5.0, 4.0, 3);
    let b = add_box(&mut doc, 3_010.0, 0.0, 5.0, 4.0, 4);
    let (_, inst, _) = doc.make_component(&[NodeId::Object(b)]).unwrap();
    doc.set_node_user_hidden(NodeId::Instance(inst), true);
    let want_pose = doc.instance_pose(inst).unwrap().to_affine();
    doc.group_nodes(&[NodeId::Object(a), NodeId::Instance(inst)])
        .unwrap();
    let (s, c) = 0.3f64.sin_cos();
    doc.set_axes(
        Point3::new(17.0, -4.0, 0.0),
        Vec3::new(c, s, 0.0),
        Vec3::new(-s, c, 0.0),
    )
    .unwrap();
    let axes = doc.axes();
    let src = Document::load(&doc.save()).unwrap();

    let p = Project::open(&Project::from_document(doc).unwrap().save()).unwrap();
    assert_eq!(
        p.tiles[&TileKey::ORIGIN].axes(),
        axes,
        "source axes restored"
    );
    // Objects 1..3; object 4 is definition geometry now, checked by its pose.
    assert_lossless(&src, &p, true);
    let two = &p.tiles[&TileKey { i: 2, j: 0 }];
    let roots = two.top_level_nodes();
    assert_eq!(roots.len(), 1);
    assert!(two.node_user_hidden(roots[0]), "hidden root became visible");
    let three = &p.tiles[&TileKey { i: 3, j: 0 }];
    let insts: Vec<_> = three
        .top_level_nodes()
        .into_iter()
        .flat_map(|n| three.leaf_instances_under(n))
        .collect();
    assert_eq!(insts.len(), 1);
    assert!(three.node_user_hidden(NodeId::Instance(insts[0])));
    let got = three.instance_pose(insts[0]).unwrap().to_affine();
    for (k, &t) in [3usize, 7, 11].iter().enumerate() {
        let shift = TileKey { i: 3, j: 0 }.center()[k];
        assert!(
            (got[t] + shift - want_pose[t]).abs() <= MM,
            "instance moved: {got:?} vs {want_pose:?}"
        );
    }
}

fn split_city() -> Project {
    let mut doc = Document::new();
    UTM49S.write(&mut doc).unwrap();
    let mut id = 0;
    for gx in -2..=2 {
        for gy in -1..=1 {
            id += 1;
            add_box(
                &mut doc,
                gx as f64 * 1_100.0,
                gy as f64 * 900.0,
                8.0,
                6.0,
                id,
            );
        }
    }
    Project::from_document(doc).unwrap()
}

#[test]
fn container_round_trips_byte_identically() {
    let p = split_city();
    assert!(p.tiles.len() > 1);
    let bytes = p.save();
    let back = Project::open(&bytes).unwrap();
    assert_eq!(back.origin, Some(UTM49S));
    assert_eq!(
        back.tiles.keys().collect::<Vec<_>>(),
        p.tiles.keys().collect::<Vec<_>>()
    );
    assert_eq!(back.save(), bytes, "save -> open -> save changed bytes");
    // Each tile alone is georeferenced at its own center.
    for (key, tile) in &back.tiles {
        let o = ProjectOrigin::read(tile).unwrap().unwrap();
        let c = key.center();
        assert!(
            (0..3).all(|k| (o.origin[k] - (UTM49S.origin[k] + c[k])).abs() <= MM),
            "tile {key:?} origin {:?}",
            o.origin
        );
    }
}

/// Rewrites `bytes` (a container) with `edit` applied to its entries.
fn tamper(bytes: &[u8], edit: impl Fn(&mut BTreeMap<String, Vec<u8>>)) -> Vec<u8> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for k in 0..zip.len() {
        let mut f = zip.by_index(k).unwrap();
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).unwrap();
        entries.insert(f.name().unwrap().into_owned(), buf);
    }
    edit(&mut entries);
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, buf) in entries {
        out.start_file(
            name,
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        out.write_all(&buf).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn edit_manifest(bytes: &[u8], edit: impl Fn(&mut serde_json::Value)) -> Vec<u8> {
    tamper(bytes, |e| {
        let mut m: serde_json::Value = serde_json::from_slice(&e[MANIFEST]).unwrap();
        edit(&mut m);
        e.insert(MANIFEST.into(), serde_json::to_vec(&m).unwrap());
    })
}

#[test]
fn tampered_containers_are_refused() {
    let good = split_city().save();
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "origin moved",
            edit_manifest(&good, |m| m["origin"][0] = 430_001.0.into()),
        ),
        (
            "origin without epsg",
            edit_manifest(&good, |m| m["epsg"] = serde_json::Value::Null),
        ),
        (
            "wrong version",
            edit_manifest(&good, |m| m["version"] = 2.into()),
        ),
        (
            "tile size",
            edit_manifest(&good, |m| m["tile_size_m"] = 500.into()),
        ),
        (
            "no tiles",
            edit_manifest(&good, |m| m["tiles"] = serde_json::json!([])),
        ),
        (
            "keys swapped, files kept",
            edit_manifest(&good, |m| {
                let t = m["tiles"].as_array_mut().unwrap();
                let (a, b) = (t[0]["file"].clone(), t[1]["file"].clone());
                t[0]["file"] = b;
                t[1]["file"] = a;
            }),
        ),
        (
            // Manifest and entry name agree, but the tile document's own key
            // and origin still say it is another tile.
            "tile relabeled",
            tamper(&good, |e| {
                let mut m: serde_json::Value = serde_json::from_slice(&e[MANIFEST]).unwrap();
                let t = &mut m["tiles"][0];
                let old = t["file"].as_str().unwrap().to_string();
                let i = t["i"].as_i64().unwrap() + 20;
                let new = format!("tiles/{i}_{}.hew", t["j"]);
                t["i"] = i.into();
                t["file"] = new.clone().into();
                let doc = e.remove(&old).unwrap();
                e.insert(new, doc);
                e.insert(MANIFEST.into(), serde_json::to_vec(&m).unwrap());
            }),
        ),
        (
            "tile listed twice",
            edit_manifest(&good, |m| {
                let t = m["tiles"].as_array_mut().unwrap();
                let first = t[0].clone();
                t.push(first);
            }),
        ),
        (
            "tile missing",
            tamper(&good, |e| {
                let name = e.keys().find(|n| n.starts_with("tiles/")).unwrap().clone();
                e.remove(&name);
            }),
        ),
        (
            "extra entry",
            tamper(&good, |e| {
                e.insert("tiles/99_99.hew".into(), b"x".to_vec());
            }),
        ),
        (
            "single-tile container",
            edit_manifest(&good, |m| {
                m["tiles"] = serde_json::json!([{"i": 0, "j": 0, "file": "tiles/0_0.hew"}]);
            }),
        ),
        (
            "manifest not json",
            tamper(&good, |e| {
                e.insert(MANIFEST.into(), b"{".to_vec());
            }),
        ),
    ];
    for (what, bytes) in cases {
        assert!(Project::open(&bytes).is_err(), "{what}: accepted");
    }
    assert!(Project::open(&good).is_ok(), "untampered container refused");
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    /// Random boxes over ±5 km: splitting is lossless and every object lands
    /// in its anchor's tile; the result survives a container round trip.
    #[test]
    fn split_is_lossless(
        boxes in prop::collection::vec(
            (-5_000.0f64..5_000.0, -5_000.0f64..5_000.0, 1.0f64..40.0, 1.0f64..40.0),
            1..12,
        )
    ) {
        let mut doc = Document::new();
        for (k, (x, y, w, d)) in boxes.iter().enumerate() {
            add_box(&mut doc, *x, *y, *w, *d, k as i64);
        }
        let split = horizontal_reach(&doc) > KERNEL_FRAME_BOUND_M;
        let src = Document::load(&doc.save()).unwrap();
        let p = Project::from_document(doc).unwrap();
        assert_lossless(&src, &p, split);
        let back = Project::open(&p.save()).unwrap();
        assert_lossless(&src, &back, split);
    }
}

/// Paint goes with the solid when a document is split into tiles.
#[test]
fn split_keeps_paint() {
    let mut doc = Document::new();
    let a = add_box(&mut doc, 0.0, 0.0, 5.0, 4.0, 1);
    add_box(&mut doc, 3_000.0, 0.0, 5.0, 4.0, 2);
    let red = doc.add_material(kernel::Material::solid(
        "Merah",
        kernel::Rgba8::rgb(200, 0, 0),
    ));
    let face = doc.object(a).unwrap().faces().iter().next().unwrap().0;
    doc.paint_face(a, face, Some(red)).unwrap();

    let p = Project::open(&Project::from_document(doc).unwrap().save()).unwrap();
    assert!(p.single().is_none(), "split");
    let colors: Vec<_> = p
        .occupied()
        .flat_map(|(_, d)| {
            d.visible_object_ids().into_iter().flat_map(move |o| {
                d.object(o)
                    .unwrap()
                    .faces()
                    .iter()
                    .filter_map(|(f, _)| d.face_material(o, f))
                    .map(|m| d.material(m).unwrap().color)
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    assert_eq!(colors, vec![kernel::Rgba8::rgb(200, 0, 0)]);
}

/// The section plane lives in Hew's own field of every tile, tile-local, and a
/// project without one saves as before.
#[test]
fn section_plane_round_trips_through_every_tile() {
    let mut doc = Document::new();
    add_box(&mut doc, 0.0, 0.0, 5.0, 4.0, 1);
    add_box(&mut doc, 3_000.0, -2_000.0, 5.0, 4.0, 2);
    let mut p = Project::from_document(doc).unwrap();
    assert_eq!(p.section(), None);
    let plain = p.save();

    let plane = Section {
        point: [1_234.5, -678.25, 1.5],
        normal: [0.6, 0.0, 0.8],
        active: false,
    };
    p.set_section(Some(plane)).unwrap();
    // A tile made afterwards, holding something so that it is saved.
    let key = TileKey { i: -4, j: 1 };
    add_box(p.tile_mut(key).unwrap(), 0.0, 0.0, 2.0, 2.0, 3);
    let bytes = p.save();
    let q = Project::open(&bytes).unwrap();
    assert_eq!(q.section(), Some(plane));
    assert!(q.tiles.len() >= 3);
    for (k, d) in &q.tiles {
        let s = d.section_plane().expect("every tile has the plane");
        let c = k.center();
        assert_eq!(
            [s.origin.x + c[0], s.origin.y + c[1], s.origin.z + c[2]],
            plane.point
        );
        assert!(!s.active);
    }
    assert_eq!(q.save(), bytes, "resave is byte-identical");

    p.set_section(None).unwrap();
    p.tiles.remove(&key);
    assert_eq!(p.save(), plain, "removed: as if it was never there");
}

#[test]
fn section_plane_of_a_one_tile_project_is_a_plain_hew() {
    let mut p = Project::new(Some(UTM49S)).unwrap();
    add_box(p.tile_mut(TileKey::ORIGIN).unwrap(), 0.0, 0.0, 5.0, 4.0, 1);
    let plane = Section {
        // Not on the storage grid: rounded once, then stable.
        point: [0.1, 0.2, 0.3],
        normal: [0.0, 0.0, -1.0],
        active: true,
    };
    let bad = Section {
        normal: [0.0, 0.0, 2.0],
        ..plane
    };
    assert!(p.set_section(Some(bad)).is_err());
    assert_eq!(p.section(), None);
    p.set_section(Some(plane)).unwrap();
    let got = p.section().unwrap();
    assert!((0..3).all(|k| (got.point[k] - plane.point[k]).abs() < 1e-6));
    let bytes = p.save();
    assert!(!Project::is_container(&bytes));
    let stored = Document::load(&bytes).unwrap().section_plane().unwrap();
    assert_eq!(stored.normal, Vec3::new(0.0, 0.0, -1.0), "Hew reads it");
    let q = Project::open(&bytes).unwrap();
    assert_eq!(q.section(), Some(got));
    assert_eq!(q.save(), bytes);
}

const UTM48S: ProjectOrigin = ProjectOrigin {
    epsg: 32748,
    origin: [710_020.0, 9_316_020.0, 0.0],
};

/// Every tile of `p` says where `origin` puts its own center, and nothing when
/// there is none.
fn assert_tiles_at(p: &Project, origin: Option<ProjectOrigin>) {
    assert_eq!(p.origin, origin);
    for (key, tile) in &p.tiles {
        let c = key.center();
        let want = origin.map(|o| ProjectOrigin {
            epsg: o.epsg,
            origin: std::array::from_fn(|k| o.origin[k] + c[k]),
        });
        assert_eq!(ProjectOrigin::read(tile).unwrap(), want, "tile {key:?}");
    }
}

/// How many steps undo takes back, on a copy.
fn undo_depth(doc: &Document) -> usize {
    let mut doc = doc.clone();
    let mut n = 0;
    while doc.can_undo() {
        doc.undo().unwrap();
        n += 1;
    }
    n
}

/// Set, change and remove on a project that holds work: saved in every tile,
/// made before or after, and gone again without a trace.
#[test]
fn origin_is_set_changed_and_removed_in_every_tile() {
    for far in [false, true] {
        let mut doc = Document::new();
        add_box(&mut doc, 10.0, 20.0, 5.0, 4.0, 1);
        if far {
            add_box(&mut doc, 3_000.0, -2_000.0, 5.0, 4.0, 2);
        }
        let mut p = Project::from_document(doc).unwrap();
        let plain = p.save();
        let shapes: Vec<_> = p.tiles.values().map(undo_depth).collect();

        p.set_origin(Some(UTM49S)).unwrap();
        assert_eq!(shapes, p.tiles.values().map(undo_depth).collect::<Vec<_>>());
        let set = p.save();
        assert_eq!(Project::is_container(&set), far);
        let back = Project::open(&set).unwrap();
        assert_tiles_at(&back, Some(UTM49S));
        assert_eq!(back.save(), set, "resave is byte-identical");

        // A tile made after, then a change: both kinds of tile follow.
        let late = TileKey { i: -4, j: 1 };
        add_box(p.tile_mut(late).unwrap(), 0.0, 0.0, 2.0, 2.0, 3);
        assert_tiles_at(&Project::open(&p.save()).unwrap(), Some(UTM49S));
        p.set_origin(Some(UTM48S)).unwrap();
        let changed = p.save();
        let back = Project::open(&changed).unwrap();
        assert_tiles_at(&back, Some(UTM48S));
        assert_eq!(back.save(), changed);

        // The late tile holds an origin of its own, which removing must take out.
        p.set_origin(None).unwrap();
        assert_tiles_at(&Project::open(&p.save()).unwrap(), None);
        p.tiles.remove(&late);
        assert_eq!(p.save(), plain, "removed: as if it was never there");
    }
}

/// Removing also reaches what a file was opened with.
#[test]
fn origin_of_an_opened_project_can_be_removed() {
    let mut p = Project::open(&split_city().save()).unwrap();
    p.set_origin(None).unwrap();
    assert_tiles_at(&Project::open(&p.save()).unwrap(), None);
}

#[test]
fn an_origin_a_tile_cannot_hold_is_refused_and_changes_nothing() {
    let mut p = split_city();
    let before = p.save();
    for bad in [
        ProjectOrigin { epsg: 0, ..UTM48S },
        ProjectOrigin {
            origin: [f64::NAN, 0.0, 0.0],
            ..UTM48S
        },
        ProjectOrigin {
            origin: [0.0, f64::INFINITY, 0.0],
            ..UTM48S
        },
    ] {
        assert!(matches!(
            p.set_origin(Some(bad)),
            Err(ProjectError::Origin(_))
        ));
        assert_eq!(p.origin, Some(UTM49S));
        assert_eq!(p.save(), before);
    }
}

/// A project saved with a group open gets its origin too, and the group stays open.
#[test]
fn origin_is_saved_while_a_group_is_open() {
    let mut p = Project::new(None).unwrap();
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    let a = add_box(doc, 0.0, 0.0, 5.0, 4.0, 1);
    let group = doc.group_nodes(&[NodeId::Object(a)]).unwrap().0;
    doc.open_group_session(group).unwrap();
    p.set_origin(Some(UTM49S)).unwrap();
    assert_tiles_at(&Project::open(&p.save()).unwrap(), Some(UTM49S));
    assert_eq!(
        p.tiles[&TileKey::ORIGIN].group_session_group(),
        Some(group),
        "saving closes nothing"
    );
}

#[derive(Debug, Clone)]
enum Step {
    Edit(f64),
    Undo,
    Redo,
    Set(u8),
    Remove,
    SaveOpen,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => (-3_000.0..3_000.0f64).prop_map(Step::Edit),
        2 => Just(Step::Undo),
        1 => Just(Step::Redo),
        2 => (0u8..2).prop_map(Step::Set),
        1 => Just(Step::Remove),
        1 => Just(Step::SaveOpen),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

    /// Any order of edits, undo, redo and origin changes: the origin is what was
    /// last set, never what undo passed, and every save holds it in every tile.
    #[test]
    fn origin_survives_any_order_of_edits(steps in prop::collection::vec(step(), 1..20)) {
        let mut p = Project::new(None).unwrap();
        let mut want = None;
        // The tiles edited, in order, and those undone.
        let (mut done, mut undone) = (Vec::new(), Vec::new());
        let mut id = 0;
        for s in steps {
            match s {
                Step::Edit(x) => {
                    let key = TileKey::of([x, 0.0]);
                    let doc = p.tile_mut(key).unwrap();
                    let c = key.center();
                    // Kept off the tile seam and apart from one another.
                    id += 1;
                    add_box(doc, (x - c[0]) * 0.8, id as f64 * 7.0, 5.0, 4.0, id);
                    // `add_box` is several steps: what one undo takes back is the
                    // last of them, which is enough here.
                    done.push(key);
                    undone.clear();
                }
                Step::Undo => {
                    if let Some(key) = done.pop() {
                        p.tiles.get_mut(&key).unwrap().undo().unwrap();
                        undone.push(key);
                    }
                }
                Step::Redo => {
                    if let Some(key) = undone.pop() {
                        p.tiles.get_mut(&key).unwrap().redo().unwrap();
                        done.push(key);
                    }
                }
                Step::Set(which) => {
                    want = Some([UTM49S, UTM48S][usize::from(which)]);
                    let depth: Vec<_> = p.tiles.values().map(undo_depth).collect();
                    p.set_origin(want).unwrap();
                    prop_assert_eq!(depth, p.tiles.values().map(undo_depth).collect::<Vec<_>>());
                }
                Step::Remove => {
                    want = None;
                    p.set_origin(None).unwrap();
                }
                Step::SaveOpen => {
                    p = Project::open(&p.save()).unwrap();
                    // A reopened project has no history of the edits.
                    done.clear();
                    undone.clear();
                }
            }
            prop_assert_eq!(p.origin, want);
        }
        let bytes = p.save();
        let back = Project::open(&bytes).unwrap();
        assert_tiles_at(&back, want);
        prop_assert_eq!(back.save(), bytes);
    }
}

/// Undo to the start after setting gives back the first shape, keeps the origin,
/// and redo brings the work back.
#[test]
fn undo_and_redo_go_on_as_before_an_origin() {
    let mut p = Project::new(None).unwrap();
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    add_box(doc, 0.0, 0.0, 5.0, 4.0, 1);
    let worked = world_objects(doc).len();
    let depth = undo_depth(doc);
    p.set_origin(Some(UTM49S)).unwrap();
    let doc = p.tiles.get_mut(&TileKey::ORIGIN).unwrap();
    assert_eq!(undo_depth(doc), depth, "setting is no undo step");
    for _ in 0..depth {
        doc.undo().unwrap();
    }
    assert!(world_objects(doc).is_empty() && !doc.can_undo());
    assert_eq!(p.origin, Some(UTM49S));
    assert_tiles_at(&Project::open(&p.save()).unwrap(), Some(UTM49S));
    let doc = p.tiles.get_mut(&TileKey::ORIGIN).unwrap();
    for _ in 0..depth {
        doc.redo().unwrap();
    }
    assert_eq!(world_objects(doc).len(), worked);
    assert_tiles_at(&Project::open(&p.save()).unwrap(), Some(UTM49S));
}
