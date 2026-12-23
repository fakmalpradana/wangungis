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

/// The world size and anchor of every frame.
fn frames(s: &Scene, key: TileKey) -> Vec<([f64; 3], kernel::Point3)> {
    let doc = &s.project.tiles[&key];
    let mut out: Vec<_> = doc
        .instance_ids()
        .into_iter()
        .map(|i| {
            let pose = doc.instance_pose(i).unwrap();
            let def = doc.instance_def(i).unwrap();
            let part = doc.object(doc.def_members(def).unwrap()[0]).unwrap();
            let at: Vec<_> = part
                .vertices()
                .values()
                .map(|v| pose.apply_point(v.position))
                .collect();
            let span = |axis: fn(&kernel::Point3) -> f64| {
                let v = at.iter().map(axis);
                v.clone().fold(f64::MIN, f64::max) - v.fold(f64::MAX, f64::min)
            };
            (
                [span(|p| p.x), span(|p| p.y), span(|p| p.z)],
                pose.apply_point(kernel::Point3::ORIGIN),
            )
        })
        .collect();
    out.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
    out
}

fn opening_of(s: &Scene, key: TileKey) -> (ObjectId, Vec<super::OpeningRef>) {
    let doc = &s.project.tiles[&key];
    let o = doc.visible_object_ids()[0];
    let mut out: Vec<_> = doc
        .object(o)
        .unwrap()
        .faces()
        .keys()
        .filter_map(|f| super::opening_ref(doc, key, o, f))
        .collect();
    out.sort_by(|a, b| a.at.x.total_cmp(&b.at.x));
    (o, out)
}

fn near(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9)
}

const FRAME: wangungis_lod::Part = wangungis_lod::Part::WindowFrame {
    width: 1.0,
    height: 1.0,
    bar: 0.06,
    depth: 0.06,
    panes: wangungis_lod::Panes::Two,
};

/// A house with a framed window at x = 12, its group scaled about its corner.
fn scaled(factors: Vec3) -> (Scene, TileKey) {
    let (mut s, key, o) = house();
    let (wall, at) = front(&s, key, o, &[12.0]);
    let window = OpeningSpec::new(OpeningKind::Window);
    let first = s.add_opening(key, o, wall, at[0], window).unwrap();
    s.fit_opening_parts(&first, &FRAME, false).unwrap();
    let doc = &s.project.tiles[&key];
    let o = doc.visible_object_ids()[0];
    let group = kernel::NodeId::Group(doc.node_parent(kernel::NodeId::Object(o)).unwrap());
    let corner = Vec3::new(10.0, 10.0, 0.0);
    let t = kernel::Transform::translation(corner * -1.0)
        .then(&kernel::Transform::scale(factors))
        .then(&kernel::Transform::translation(corner));
    s.transform_nodes(key, &[group], &t).unwrap();
    (s, key)
}

#[test]
fn a_copy_keeps_the_scale_of_the_frame() {
    for factors in [Vec3::new(2.0, 2.0, 2.0), Vec3::new(2.0, 1.0, 1.0)] {
        let (mut s, key) = scaled(factors);
        let (_, openings) = opening_of(&s, key);
        let from = openings[0];
        let source = frames(&s, key)[0].0;
        assert!((source[0] - from.spec.width).abs() < 1e-9, "{source:?}");
        let step = Vec3::new(4.0, 0.0, 0.0);
        let at = [from.at + step];
        s.copy_openings(&from, &at, None).unwrap();
        let check = |s: &Scene, count: usize| {
            let (all, openings) = (frames(s, key), opening_of(s, key).1);
            assert_eq!((all.len(), openings.len()), (count, count));
            for ((size, anchor), o) in all.iter().zip(&openings) {
                assert!(near(*size, source), "{factors:?}: {size:?} != {source:?}");
                let back = o.at + Vec3::new(0.0, o.spec.depth, 0.0);
                assert!((*anchor - back).length() < 1e-9, "{anchor:?} {back:?}");
            }
        };
        check(&s, 2);
        // `3x` of that copy.
        s.respace_opening(&from, step * 0.75, 3).unwrap();
        check(&s, 4);

        // A resize builds the frame anew, to the opening.
        let last = opening_of(&s, key).1[3];
        let wide = OpeningSpec {
            width: 1.5,
            ..last.spec
        };
        // The wall as it was before the copies.
        let wall = (key, from.object, from.wall);
        let made = s.resize_opening(&last, wall, last.at, wide).unwrap();
        assert!((made.spec.width - 1.5).abs() < 1e-9);
        let size = frames(&s, key).last().unwrap().0;
        assert!((size[0] - 1.5).abs() < 1e-9 && (size[2] - made.spec.height).abs() < 1e-9);
    }
}

#[test]
fn a_frame_or_leaf_without_a_finite_depth_is_refused() {
    let (mut s, key, o) = house();
    let (wall, at) = front(&s, key, o, &[13.0, 17.0]);
    let window = OpeningSpec::new(OpeningKind::Window);
    let door = OpeningSpec::new(OpeningKind::Door);
    let w = s.add_opening(key, o, wall, at[0], window).unwrap();
    let (wall, at) = front(&s, key, w.object, &[13.0, 17.0]);
    let d = s.add_opening(key, w.object, wall, at[1], door).unwrap();
    let (_, openings) = opening_of(&s, key);
    let before = (s.undo_depth(), s.project.save());
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let frame = wangungis_lod::Part::WindowFrame {
            width: 1.0,
            height: 1.0,
            bar: 0.06,
            depth: bad,
            panes: wangungis_lod::Panes::One,
        };
        let leaf = wangungis_lod::Part::DoorLeaf {
            width: 1.0,
            height: 2.0,
            bar: 0.1,
            thickness: bad,
            leaf: wangungis_lod::Leaf::Solid,
        };
        for o in &openings {
            let part = match o.spec.kind {
                OpeningKind::Window => frame,
                OpeningKind::Door => leaf,
            };
            let want = EditError::Unsupported("error.part_small");
            assert_eq!(s.opening_part(o, &part).map(|_| ()), Err(want.clone()));
            assert_eq!(s.fit_opening_parts(o, &part, false), Err(want));
        }
    }
    assert_eq!((openings.len(), d.spec.kind), (2, OpeningKind::Door));
    assert_eq!((s.undo_depth(), s.project.save()), before);
}

fn textured(name: &str) -> crate::Paint {
    crate::Paint {
        name: name.into(),
        color: kernel::Rgba8::rgb(255, 255, 255),
        texture: Some(kernel::Texture {
            // Painting does not decode it.
            image: name.as_bytes().to_vec(),
            format: kernel::ImageFormat::Png,
            world_size: [2.0, 1.0],
        }),
    }
}

fn face_of(object: ObjectId, face: kernel::FaceId) -> inference::SnapSource {
    inference::SnapSource {
        object,
        element: inference::ElementRef::Face(face),
        instance: None,
    }
}

/// The material and the frame of the back of `o` and of its sides.
type Painted = Vec<(Option<kernel::MaterialId>, Option<kernel::UvFrame>)>;

fn paint_of(s: &Scene, o: &super::OpeningRef) -> Painted {
    let doc = &s.project.tiles[&o.tile];
    let mesh = mesh_from(doc.object(o.object).unwrap()).unwrap();
    let back = mesh.from.iter().position(|&f| f == o.back).unwrap();
    std::iter::once(back)
        .chain(sides_of(&mesh, back))
        .map(|f| {
            let f = mesh.from[f];
            (
                doc.face_material(o.object, f),
                doc.face_uv_frame(o.object, f).flatten(),
            )
        })
        .collect()
}

fn sides_of(mesh: &crate::deform::Mesh, back: usize) -> Vec<usize> {
    let mut out = crate::opening::recess_faces(mesh, back).unwrap();
    out.retain(|&f| f != back);
    out
}

#[test]
fn a_copy_keeps_the_paint_of_its_opening() {
    // An image on the back and on the sides, then a color on both.
    for plain in [false, true] {
        let (mut s, key, o) = house();
        let (wall, at) = front(&s, key, o, &[12.0]);
        let window = OpeningSpec::new(OpeningKind::Window);
        let first = s.add_opening(key, o, wall, at[0], window).unwrap();
        let red = crate::Paint {
            name: "red".into(),
            color: kernel::Rgba8::rgb(200, 0, 0),
            texture: None,
        };
        let (back, side) = if plain {
            (red.clone(), red)
        } else {
            (textured("glass"), textured("wood"))
        };
        s.paint(key, face_of(first.object, first.back), Some(&back))
            .unwrap();
        let mesh = mesh_from(s.project.tiles[&key].object(first.object).unwrap()).unwrap();
        let at_back = mesh.from.iter().position(|&f| f == first.back).unwrap();
        for f in sides_of(&mesh, at_back) {
            s.paint(key, face_of(first.object, mesh.from[f]), Some(&side))
                .unwrap();
        }
        let from = opening_of(&s, key).1[0];
        let source = paint_of(&s, &from);
        assert_eq!(source.len(), 5);
        let materials = |p: &Painted| p.iter().map(|f| f.0).collect::<Vec<_>>();
        let framed = |p: &Painted| p.iter().all(|f| f.1.is_some() != plain);

        let step = Vec3::new(3.0, 0.0, 0.0);
        s.copy_openings(&from, &[from.at + step], None).unwrap();
        s.respace_opening(&from, step, 2).unwrap();
        let all = opening_of(&s, key).1;
        assert_eq!(all.len(), 3);
        for o in &all {
            let got = paint_of(&s, o);
            assert_eq!(materials(&got), materials(&source), "plain: {plain}");
            assert!(framed(&got), "{got:?}");
        }

        // A resize right after a copy keeps them too.
        let wide = OpeningSpec {
            width: 1.5,
            ..all[2].spec
        };
        let wall = (key, from.object, from.wall);
        let made = s.resize_opening(&all[2], wall, all[2].at, wide).unwrap();
        assert_eq!(materials(&paint_of(&s, &made)), materials(&source));
    }
}

#[test]
fn a_new_paint_takes_the_old_frame_off() {
    let (mut s, key, o) = house();
    let (wall, _) = front(&s, key, o, &[]);
    let source = face_of(o, wall);
    let frame = |s: &Scene| s.project.tiles[&key].face_uv_frame(o, wall).flatten();
    let image = textured("brick");
    let red = crate::Paint {
        name: "red".into(),
        color: kernel::Rgba8::rgb(200, 0, 0),
        texture: None,
    };
    for next in [Some(&red), None] {
        s.paint(key, source, Some(&image)).unwrap();
        let (held, depth) = (frame(&s), s.undo_depth());
        assert!(held.is_some());
        s.paint(key, source, Some(&image)).unwrap();
        assert_eq!(s.undo_depth(), depth, "the same image again");
        s.paint(key, source, next).unwrap();
        assert_eq!((frame(&s), s.undo_depth()), (None, depth + 1));
        s.undo().unwrap();
        assert_eq!(frame(&s), held);
        s.redo().unwrap();
        assert_eq!(frame(&s), None);
    }
}
