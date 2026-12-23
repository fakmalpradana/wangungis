use kernel::{Object, Point3, Vec3, WatertightState};

use super::{to_lod1, to_lod2};
use crate::deform::{Mesh, mesh_from};
use crate::opening::{Recess, cut, wall};
use crate::{EditError, ring_area};

/// The sides joining ring `0..n` to ring `n..2n`, and both caps.
fn closed(points: Vec<Point3>) -> Mesh {
    let n = points.len() / 2;
    let mut faces = vec![(0..n).rev().collect(), (n..2 * n).collect::<Vec<_>>()];
    faces.extend((0..n).map(|i| {
        let j = (i + 1) % n;
        vec![i, j, n + j, n + i]
    }));
    let object = Object::from_polygons(&points, &faces).expect("test solid");
    assert_eq!(object.watertight(), WatertightState::Watertight);
    mesh_from(&object).expect("mesh")
}

fn prism(ring: &[[f64; 2]], height: f64) -> Mesh {
    let at = |z| ring.iter().map(move |p| Point3::new(p[0], p[1], z));
    closed(at(0.0).chain(at(height)).collect())
}

/// The (y, z) `section`, counter-clockwise seen from +x, swept 10 m along x.
fn extrude(section: &[[f64; 2]]) -> Mesh {
    let at = |x| section.iter().map(move |p| Point3::new(x, p[0], p[1]));
    closed(at(0.0).chain(at(10.0)).collect())
}

/// A roof with two slopes and a box standing on one.
const DORMER: [[f64; 2]; 9] = [
    [0.0, 0.0],
    [8.0, 0.0],
    [8.0, 3.0],
    [4.0, 5.0],
    [3.0, 4.5],
    [3.0, 5.2],
    [1.0, 5.2],
    [1.0, 3.5],
    [0.0, 3.0],
];

fn front(mesh: &Mesh) -> usize {
    (0..mesh.faces.len())
        .find(|&f| {
            wall(mesh, f).is_ok_and(|w| w.inward.dot(Vec3::new(0.0, 1.0, 0.0)) > 0.99)
                && mesh.faces[f]
                    .iter()
                    .all(|&i| mesh.positions[i].y.abs() < 1e-9)
        })
        .expect("front")
}

fn pocket(mesh: &Mesh, depth: f64, notch: bool) -> Mesh {
    let z0 = if notch { 0.0 } else { 0.9 };
    let r = Recess {
        u0: 2.0,
        u1: 3.2,
        z0,
        z1: 2.1,
        depth,
        notch,
    };
    cut(mesh, front(mesh), &r).expect("cut")
}

fn same(a: &Mesh, b: &Mesh) {
    assert_eq!(a.positions, b.positions);
    assert_eq!(a.faces, b.faces);
    assert_eq!(a.holes, b.holes);
}

#[test]
fn a_shallow_recess_is_filled_and_a_deep_one_is_the_building() {
    let house = extrude(&DORMER);
    for notch in [false, true] {
        for depth in [0.1, 0.5] {
            let flat = to_lod2(&pocket(&house, depth, notch), |_| false).unwrap();
            assert_eq!(flat.faces.len(), house.faces.len(), "{depth} {notch}");
            assert_eq!(flat.positions.len(), house.positions.len());
        }
        let deep = pocket(&house, 0.51, notch);
        same(&to_lod2(&deep, |_| false).unwrap(), &deep);
    }
}

/// A recess with a label goes at any depth; `from` names the face it is on.
#[test]
fn a_labelled_recess_is_filled_at_any_depth() {
    let house = extrude(&DORMER);
    let mut deep = pocket(&house, 0.9, false);
    let back = deep.faces.len() - 5;
    // Any id no other face of the mesh has.
    let marked = kernel::FaceId::default();
    assert!(!deep.from.contains(&marked));
    deep.from[back] = marked;
    let flat = to_lod2(&deep, |f| f == marked).unwrap();
    assert_eq!(flat.faces.len(), house.faces.len());
    assert_eq!(flat.positions.len(), house.positions.len());

    // A label on a face that is no recess changes no shape.
    let mut plain = house.clone();
    plain.from[0] = marked;
    same(&to_lod2(&plain, |f| f == marked).unwrap(), &plain);
}

#[test]
fn the_shape_of_a_building_is_no_recess() {
    let l = [
        [0.0, 0.0],
        [10.0, 0.0],
        [10.0, 4.0],
        [6.0, 4.0],
        [6.0, 8.0],
        [0.0, 8.0],
    ];
    // 0.4 deep: shallower than a recess may be.
    let u = [
        [0.0, 0.0],
        [10.0, 0.0],
        [10.0, 8.0],
        [7.0, 8.0],
        [7.0, 7.6],
        [3.0, 7.6],
        [3.0, 8.0],
        [0.0, 8.0],
    ];
    let tower = [
        [0.0, 0.0],
        [8.0, 0.0],
        [8.0, 3.0],
        [0.4, 3.0],
        [0.4, 9.0],
        [0.0, 9.0],
    ];
    for mesh in [
        prism(&l, 3.0),
        prism(&u, 3.0),
        extrude(&tower),
        extrude(&DORMER),
    ] {
        same(&to_lod2(&mesh, |_| false).unwrap(), &mesh);
    }
}

/// Mean roof height over the plan, by hand from the section: (3.25 + 10.4 +
/// 4.75 + 16) / 8. A pocket changes nothing of it here.
#[test]
fn the_block_of_a_house_nobody_drew_with_our_tools() {
    for mesh in [extrude(&DORMER), pocket(&extrude(&DORMER), 0.8, false)] {
        let (rings, z0, z1) = to_lod1(&mesh, false).unwrap();
        assert_eq!(rings.len(), 1);
        assert!((ring_area(&rings[0]) - 80.0).abs() < 1e-9, "{rings:?}");
        assert!(z0.abs() < 1e-12);
        // The sill of the pocket looks up, 1.2 x 0.8 of it at 0.9.
        let extra = (mesh.faces.len() > 11) as u8 as f64 * 0.96;
        let want = (344.0 + extra * 0.9) / (80.0 + extra);
        assert!((z1 - want).abs() < 1e-9, "{z1} {want}");
    }
}

#[test]
fn an_outline_in_two_pieces_is_refused() {
    let mut mesh = prism(&[[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]], 1.0);
    let other = prism(&[[5.0, 0.0], [7.0, 0.0], [7.0, 2.0], [5.0, 2.0]], 1.0);
    let n = mesh.positions.len();
    mesh.positions.extend(&other.positions);
    mesh.faces.extend(
        other
            .faces
            .iter()
            .map(|r| r.iter().map(|i| i + n).collect()),
    );
    mesh.holes.extend(other.holes.iter().cloned());
    mesh.from.extend(&other.from);
    assert_eq!(
        to_lod1(&mesh, false).unwrap_err(),
        EditError::Unsupported("error.lod_footprint")
    );
}
