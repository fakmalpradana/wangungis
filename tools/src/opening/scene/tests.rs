//! What needs the inside of the crate: the batch, and soft edges set by hand.

use std::collections::BTreeSet;

use kernel::{ImportNode, ObjectId, Vec3};
use wangungis_lod::Surface;
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::{Project, TileKey};

use super::{OpeningKind, OpeningSpec};
use crate::deform::mesh_from;
use crate::part::move_scene;
use crate::{EditError, Prism, Scene, face_label};

fn house() -> (Scene, TileKey, ObjectId) {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.0, 9_150_000.0, 0.0],
    };
    let mut s = Scene::new(Project::new(Some(origin)).unwrap());
    s.add_footprints(&[Prism {
        outer: vec![[10.0, 10.0], [20.0, 10.0], [20.0, 18.0], [10.0, 18.0]],
        holes: vec![],
        height: 3.0,
        attrs: vec![],
    }])
    .unwrap();
    let (&key, doc) = s.project.tiles.iter().next().unwrap();
    let o = doc.visible_object_ids()[0];
    (s, key, o)
}

/// The front wall (y = 10) and points level with `x` on it, tile-local.
fn front(s: &Scene, key: TileKey, o: ObjectId, x: &[f64]) -> (kernel::FaceId, Vec<kernel::Point3>) {
    let object = s.project.tiles[&key].object(o).unwrap();
    let (wall, _) = object
        .faces()
        .iter()
        .find(|(_, f)| f.plane.normal().y < -0.999)
        .unwrap();
    let c = key.center();
    let at = x
        .iter()
        .map(|x| kernel::Point3::new(x - c[0], 10.0 - c[1], 1.5 - c[2]))
        .collect();
    (wall, at)
}

#[test]
fn a_batch_is_one_step() {
    let (mut s, key, o) = house();
    let window = OpeningSpec::new(OpeningKind::Window);
    let (wall, at) = front(&s, key, o, &[12.0, 15.0, 18.0]);
    let made = s.add_openings(key, o, wall, &at, window).unwrap();
    assert_eq!(made.len(), 3);
    let faces = |s: &Scene| {
        let doc = &s.project.tiles[&key];
        let o = doc.visible_object_ids()[0];
        doc.object(o).unwrap().faces().len()
    };
    assert_eq!(faces(&s), 6 + 3 * 5);
    for r in &made {
        assert!((r.spec.sill - 0.9).abs() < 1e-9);
        assert_eq!(r.wall, made[0].wall);
    }
    s.undo().unwrap();
    assert_eq!(faces(&s), 6);

    // One that does not fit refuses all of them; the redo stays.
    let (o, before) = {
        let o = s.project.tiles[&key].visible_object_ids()[0];
        (o, s.project.save())
    };
    let (wall, at) = front(&s, key, o, &[12.0, 15.0, 19.9]);
    assert_eq!(
        s.add_openings(key, o, wall, &at, window),
        Err(EditError::Unsupported("error.opening_outside"))
    );
    assert_eq!(s.project.save(), before);
    assert!(s.can_redo());

    assert_eq!(s.add_openings(key, o, wall, &[], window), Ok(Vec::new()));
    assert!(s.can_redo());
}

#[test]
fn a_wall_with_a_soft_edge_is_refused() {
    let (mut s, key, o) = house();
    let doc = &s.project.tiles[&key];
    let object = doc.object(o).unwrap();
    let mesh = mesh_from(object).unwrap();
    let (wall, _) = front(&s, key, o, &[]);
    let w = mesh.from.iter().position(|&f| f == wall).unwrap();
    let soft = [mesh.faces[w][0], mesh.faces[w][1]].map(|i| mesh.positions[i]);
    let mut scene = move_scene(
        doc,
        o,
        object,
        &BTreeSet::new(),
        Vec3::new(0.0, 0.0, 0.0),
        mesh,
        false,
    );
    let ImportNode::Mesh(recipe) = &mut scene.roots[0] else {
        unreachable!()
    };
    recipe.extra.soft_edges.push(soft);
    let o = s.replace_solid(key, o, scene, |_, _, _| Ok(())).unwrap();
    let object = s.project.tiles[&key].object(o).unwrap();
    assert!(
        object.edges().values().any(|e| e.soft),
        "the test needs one"
    );

    let (wall, at) = front(&s, key, o, &[15.0]);
    let before = s.project.save();
    assert_eq!(
        s.add_opening(key, o, wall, at[0], OpeningSpec::new(OpeningKind::Window)),
        Err(EditError::Unsupported("error.opening_wall"))
    );
    assert_eq!(s.project.save(), before);
}

#[test]
fn a_batch_of_holes_and_notches_labels_every_side() {
    // Middles at 1.5 and 0.6: one hole with 4 sides, one notch with 3.
    for order in [[1.5, 0.6], [0.6, 1.5]] {
        let (mut s, key, o) = house();
        let window = OpeningSpec::new(OpeningKind::Window);
        let (wall, mut at) = front(&s, key, o, &[13.0, 17.0]);
        for (p, z) in at.iter_mut().zip(order) {
            p.z = z - key.center()[2];
        }
        let made = s.add_openings(key, o, wall, &at, window).unwrap();
        let doc = &s.project.tiles[&key];
        let o = made[0].object;
        let count = |label| {
            let faces = doc.object(o).unwrap().faces();
            faces
                .keys()
                .filter(|f| face_label(doc, o, *f) == Some(label))
                .count()
        };
        assert_eq!(count(Surface::Window), 2, "{order:?}");
        assert_eq!(count(Surface::Wall), 7, "{order:?}");
    }
}

/// A frame made in the same step as its opening is built again to the new size.
#[test]
fn a_resize_rebuilds_the_frame() {
    let (mut s, key, o) = house();
    let (wall, at) = front(&s, key, o, &[13.0]);
    let window = OpeningSpec::new(OpeningKind::Window);
    let first = s.add_opening(key, o, wall, at[0], window).unwrap();
    let frame = wangungis_lod::Part::WindowFrame {
        width: 1.0,
        height: 1.0,
        bar: 0.06,
        depth: 0.06,
        panes: wangungis_lod::Panes::Two,
    };
    s.fit_opening_parts(&first, &frame, false).unwrap();
    let o = s.project.tiles[&key].visible_object_ids()[0];
    let (_, at) = front(&s, key, o, &[13.0, 16.0]);
    let back = s.project.tiles[&key].object(o).unwrap();
    let back = back
        .faces()
        .keys()
        .find(|&f| face_label(&s.project.tiles[&key], o, f) == Some(Surface::Window))
        .unwrap();
    let from = s
        .opening_at(&crate::FaceHit {
            tile: key,
            source: inference::SnapSource {
                object: o,
                element: inference::ElementRef::Face(back),
                instance: None,
            },
            depth: 0.0,
        })
        .unwrap();
    let copy = s.copy_openings(&from, &at[1..], None).unwrap()[0];
    let depth = s.undo_depth();

    let wide = OpeningSpec {
        width: 2.0,
        depth: 0.04,
        ..window
    };
    // The wall as it was before the copy.
    let wall = (key, from.object, from.wall);
    let at = kernel::Point3::new(at[1].x, at[1].y, at[1].z);
    let made = s.resize_opening(&copy, wall, at, wide).unwrap();
    assert_eq!(s.undo_depth(), depth);
    let doc = &s.project.tiles[&key];
    let mut sizes: Vec<[f64; 2]> = doc
        .instance_ids()
        .into_iter()
        .map(|i| {
            let def = doc.instance_def(i).unwrap();
            let part = doc.object(doc.def_members(def).unwrap()[0]).unwrap();
            let span = |axis: fn(kernel::Point3) -> f64| {
                let v = part.vertices().values().map(|v| axis(v.position));
                v.clone().fold(f64::MIN, f64::max) - v.fold(f64::MAX, f64::min)
            };
            [span(|p| p.x), span(|p| p.y)]
        })
        .collect();
    sizes.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let want = [[1.2, 0.06], [2.0, 0.04]];
    assert_eq!(sizes.len(), 2, "{sizes:?}");
    for (got, want) in sizes.iter().zip(want) {
        assert!(
            (got[0] - want[0]).abs() < 1e-9 && (got[1] - want[1]).abs() < 1e-9,
            "{sizes:?}"
        );
    }
    assert!((made.spec.width - 2.0).abs() < 1e-9);

    // A refused size keeps both as they were.
    let tiny = OpeningSpec {
        width: 0.1,
        ..window
    };
    assert!(s.resize_opening(&made, wall, made.at, tiny).is_err());
    assert_eq!(s.undo_depth(), depth);
    assert_eq!(s.project.tiles[&key].instance_ids().len(), 2);
}
