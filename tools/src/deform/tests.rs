use std::collections::{BTreeMap, BTreeSet};

use kernel::{Object, Point3, Vec3, VertexId, WatertightState};
use proptest::prelude::*;

use super::DeformError::{Collapsed, Crossing, Failed};
use super::{DeformError, Mesh, deform, surface};

fn pt(p: [f64; 3]) -> Point3 {
    Point3::new(p[0], p[1], p[2])
}

/// A closed solid from corner coordinates and faces wound outward.
fn solid(points: &[[f64; 3]], faces: &[&[usize]]) -> Object {
    let positions: Vec<Point3> = points.iter().copied().map(pt).collect();
    let faces: Vec<Vec<usize>> = faces.iter().map(|f| f.to_vec()).collect();
    let object = Object::from_polygons(&positions, &faces).expect("test solid");
    assert_eq!(object.watertight(), WatertightState::Watertight);
    object
}

/// A vertical prism over the counter-clockwise `ring`; `tops` are the heights
/// of its upper corners.
fn prism_tops(ring: &[[f64; 2]], tops: &[f64]) -> Object {
    let n = ring.len();
    let mut points: Vec<[f64; 3]> = ring.iter().map(|p| [p[0], p[1], 0.0]).collect();
    points.extend(ring.iter().zip(tops).map(|(p, &z)| [p[0], p[1], z]));
    let mut faces = vec![(0..n).rev().collect::<Vec<_>>(), (n..2 * n).collect()];
    faces.extend((0..n).map(|i| {
        let j = (i + 1) % n;
        vec![i, j, n + j, n + i]
    }));
    let faces: Vec<&[usize]> = faces.iter().map(Vec::as_slice).collect();
    solid(&points, &faces)
}

fn prism(ring: &[[f64; 2]], height: f64) -> Object {
    prism_tops(ring, &vec![height; ring.len()])
}

fn cuboid() -> Object {
    prism(&[[0.0, 0.0], [4.0, 0.0], [4.0, 3.0], [0.0, 3.0]], 2.0)
}

/// The corners of `object` that `pick` takes.
fn corners(object: &Object, pick: impl Fn(Point3) -> bool) -> BTreeSet<VertexId> {
    object
        .vertices()
        .iter()
        .filter(|(_, v)| pick(v.position))
        .map(|(id, _)| id)
        .collect()
}

fn corner(object: &Object, at: [f64; 3]) -> BTreeSet<VertexId> {
    let found = corners(object, |p| (p - pt(at)).length() < 1e-9);
    assert_eq!(found.len(), 1, "one corner at {at:?}");
    found
}

fn run(object: &Object, moved: &BTreeSet<VertexId>, delta: [f64; 3]) -> Result<Mesh, DeformError> {
    deform(object, moved, Vec3::new(delta[0], delta[1], delta[2]))
}

/// The next task's conversion: the mesh must build a closed kernel object with
/// the same faces.
fn built(mesh: &Mesh) -> Object {
    let object = surface(&mesh.positions, &mesh.faces, &mesh.holes).expect("kernel takes it");
    assert_eq!(object.watertight(), WatertightState::Watertight);
    assert_eq!(object.faces().len(), mesh.faces.len());
    let holes: usize = object.faces().values().map(|f| f.inner_loops.len()).sum();
    assert_eq!(holes, mesh.holes.iter().map(Vec::len).sum::<usize>());
    assert_eq!(mesh.from.len(), mesh.faces.len());
    object
}

/// Divergence theorem over every ring (holes run backwards and subtract).
fn volume(mesh: &Mesh) -> f64 {
    let mut six = 0.0;
    for (face, holes) in mesh.faces.iter().zip(&mesh.holes) {
        for ring in std::iter::once(face).chain(holes) {
            let a = mesh.positions[ring[0]].to_vec();
            for k in 1..ring.len() - 1 {
                let (b, c) = (
                    mesh.positions[ring[k]].to_vec(),
                    mesh.positions[ring[k + 1]].to_vec(),
                );
                six += a.dot(b.cross(c));
            }
        }
    }
    six / 6.0
}

/// The val3dity-like check of `io`, on a 1 um grid.
fn issues(mesh: &Mesh) -> Vec<wangungis_io::Issue> {
    let grid = |i: &usize| {
        let p = mesh.positions[*i];
        [p.x, p.y, p.z].map(|c| (c * 1e6).round() as i64)
    };
    let faces: Vec<Vec<Vec<[i64; 3]>>> = mesh
        .faces
        .iter()
        .zip(&mesh.holes)
        .map(|(f, holes)| {
            std::iter::once(f)
                .chain(holes)
                .map(|r| r.iter().map(grid).collect())
                .collect()
        })
        .collect();
    wangungis_io::check(&faces, 1e-6).expect("small enough")
}

fn accepted(result: Result<Mesh, DeformError>, faces: usize, vol: f64) -> Mesh {
    let mesh = result.expect("accepted");
    assert_eq!(mesh.faces.len(), faces, "faces");
    assert!(
        (volume(&mesh) - vol).abs() < 1e-6,
        "volume {}",
        volume(&mesh)
    );
    built(&mesh);
    assert_eq!(issues(&mesh), vec![]);
    mesh
}

fn refused(result: Result<Mesh, DeformError>) -> DeformError {
    match result {
        Ok(mesh) => panic!("accepted {mesh:?}"),
        Err(e) => e,
    }
}

fn sizes(mesh: &Mesh) -> BTreeMap<usize, usize> {
    let mut out = BTreeMap::new();
    for f in &mesh.faces {
        *out.entry(f.len()).or_default() += 1;
    }
    out
}

#[test]
fn a_top_corner_up_cuts_one_triangle() {
    let object = cuboid();
    let mesh = accepted(
        run(&object, &corner(&object, [4.0, 3.0, 2.0]), [0.0, 0.0, 1.0]),
        7,
        26.0,
    );
    assert_eq!(sizes(&mesh), BTreeMap::from([(3, 2), (4, 5)]));
    let raised: Vec<_> = mesh.positions.iter().filter(|p| p.z > 2.5).collect();
    assert_eq!(raised.len(), 1);
    assert_eq!((raised[0].x, raised[0].y, raised[0].z), (4.0, 3.0, 3.0));
}

#[test]
fn a_top_edge_and_the_top_face_up_keep_six_faces() {
    let object = cuboid();
    let edge = corners(&object, |p| p.x > 3.5 && p.z > 1.0);
    assert_eq!(edge.len(), 2);
    accepted(run(&object, &edge, [0.0, 0.0, 1.0]), 6, 30.0);
    let top = corners(&object, |p| p.z > 1.0);
    accepted(run(&object, &top, [0.0, 0.0, 1.0]), 6, 36.0);
}

#[test]
fn a_hexagon_top_splits_into_a_triangle_and_a_pentagon() {
    let ring = [
        [1.0, 0.0],
        [3.0, 0.0],
        [4.0, 2.0],
        [3.0, 4.0],
        [1.0, 4.0],
        [0.0, 2.0],
    ];
    let object = prism(&ring, 2.0);
    let mesh = run(&object, &corner(&object, [4.0, 2.0, 2.0]), [0.0, 0.0, 1.0]).expect("ok");
    // Area 12; the cut triangle is (3,0) (4,2) (3,4), area 2, raised at one corner.
    assert!(
        (volume(&mesh) - (24.0 + 2.0 / 3.0)).abs() < 1e-6,
        "{}",
        volume(&mesh)
    );
    assert_eq!(mesh.faces.len(), 9);
    assert_eq!(
        sizes(&mesh),
        BTreeMap::from([(3, 1), (4, 6), (5, 1), (6, 1)])
    );
    built(&mesh);
    assert_eq!(issues(&mesh), vec![]);
}

#[test]
fn a_reflex_corner_folds_by_the_old_triangles() {
    let object = prism(
        &[
            [0.0, 0.0],
            [4.0, 0.0],
            [4.0, 2.0],
            [2.0, 2.0],
            [2.0, 4.0],
            [0.0, 4.0],
        ],
        2.0,
    );
    let mesh = run(&object, &corner(&object, [2.0, 2.0, 2.0]), [0.0, 0.0, 1.0]).expect("ok");
    assert!(mesh.faces.len() > 8, "{}", mesh.faces.len());
    built(&mesh);
    assert_eq!(issues(&mesh), vec![]);
}

#[test]
fn a_top_pushed_to_or_through_the_bottom_is_refused() {
    let object = cuboid();
    let top = corners(&object, |p| p.z > 1.0);
    assert_eq!(refused(run(&object, &top, [0.0, 0.0, -2.0])), Collapsed);
    assert_eq!(refused(run(&object, &top, [0.0, 0.0, -1.9995])), Collapsed);
    assert_eq!(refused(run(&object, &top, [0.0, 0.0, -3.0])), Crossing);
    accepted(run(&object, &top, [0.0, 0.0, -1.5]), 6, 6.0);
}

#[test]
fn an_edge_pushed_through_the_far_wall_is_refused() {
    let object = cuboid();
    let edge = corners(&object, |p| p.x < 0.5 && p.y < 0.5);
    assert_eq!(edge.len(), 2);
    assert_eq!(refused(run(&object, &edge, [5.0, 4.0, 0.0])), Crossing);
    assert_eq!(refused(run(&object, &edge, [2.0, 5.0, 0.0])), Crossing);
    accepted(run(&object, &edge, [1.0, 1.0, 0.0]), 6, 17.0);
}

#[test]
fn a_spike_through_the_floor_is_refused_without_turning_inside_out() {
    let object = cuboid();
    let one = corner(&object, [4.0, 3.0, 2.0]);
    assert_eq!(refused(run(&object, &one, [0.0, 0.0, -3.0])), Crossing);
    assert_eq!(refused(run(&object, &one, [-5.0, 0.0, 0.5])), Crossing);
}

#[test]
fn a_mirrored_flat_tetrahedron_is_inside_out() {
    // Nothing crosses and no face turns past a right angle: only the volume tells.
    let object = solid(
        &[
            [0.0, 0.0, 0.0],
            [4.0, 0.0, 0.0],
            [2.0, 3.0, 0.0],
            [2.0, 1.0, 0.5],
        ],
        &[&[0, 2, 1], &[0, 1, 3], &[1, 2, 3], &[2, 0, 3]],
    );
    let apex = corner(&object, [2.0, 1.0, 0.5]);
    accepted(run(&object, &apex, [0.0, 0.0, 0.5]), 4, 2.0);
    // The base itself keeps its normal, so the orientation of each face passes.
    assert_eq!(refused(run(&object, &apex, [0.0, 0.0, -1.0])), Crossing);
}

/// A box whose top edge at y = 0 has an extra corner in the middle, with an
/// edge across the top from it. `turn` rotates it about z, so that the three
/// corners are collinear only up to rounding.
fn ridged(turn: f64) -> (Object, impl Fn([f64; 3]) -> [f64; 3]) {
    let (s, c) = turn.sin_cos();
    let at = move |p: [f64; 3]| [p[0] * c - p[1] * s, p[0] * s + p[1] * c, p[2]];
    let points = [
        [0.0, 0.0, 0.0],
        [4.0, 0.0, 0.0],
        [4.0, 3.0, 0.0],
        [0.0, 3.0, 0.0],
        [0.0, 0.0, 2.0],
        [4.0, 0.0, 2.0],
        [4.0, 3.0, 2.0],
        [0.0, 3.0, 2.0],
        [2.0, 0.0, 2.0],
        [2.0, 3.0, 2.0],
    ]
    .map(at);
    let object = solid(
        &points,
        &[
            &[0, 3, 2, 1],
            &[4, 8, 9, 7],
            &[8, 5, 6, 9],
            &[0, 1, 5, 8, 4],
            &[2, 3, 7, 9, 6],
            &[1, 2, 6, 5],
            &[3, 0, 4, 7],
        ],
    );
    (object, at)
}

#[test]
fn collinear_corners_stay_conforming() {
    for turn in [0.0, 0.3, 1.1, 2.5, 4.0] {
        let (object, at) = ridged(turn);
        // A corner away from the extra one, then the extra one, then the ridge.
        let far = corner(&object, at([4.0, 3.0, 2.0]));
        let mesh = run(&object, &far, [0.0, 0.0, 1.0]).expect("far corner");
        assert_eq!(mesh.faces.len(), 8, "turn {turn}");
        assert!(
            (volume(&mesh) - (24.0 + 1.0)).abs() < 1e-5,
            "{}",
            volume(&mesh)
        );
        built(&mesh);
        assert_eq!(issues(&mesh), vec![]);

        let extra = corner(&object, at([2.0, 0.0, 2.0]));
        let mesh = run(&object, &extra, [0.0, 0.0, 1.0]).expect("extra corner");
        assert!(volume(&mesh) > 24.0, "{}", volume(&mesh));
        built(&mesh);
        assert_eq!(issues(&mesh), vec![]);

        let ridge: BTreeSet<_> = extra
            .union(&corner(&object, at([2.0, 3.0, 2.0])))
            .copied()
            .collect();
        // Two ramps: 4 x 3 x 1 / 2 more.
        let mesh = accepted(run(&object, &ridge, [0.0, 0.0, 1.0]), 7, 30.0);
        assert_eq!(mesh.positions.len(), 10);
    }
}

#[test]
fn a_flat_face_that_crosses_itself_is_refused() {
    let object = cuboid();
    // In the plane of the top, across the far side of the top face.
    let one = corner(&object, [4.0, 3.0, 2.0]);
    assert_eq!(refused(run(&object, &one, [-6.0, -1.0, 0.0])), Crossing);
}

/// A 6 x 6 x 3 box with a 2 x 2 pocket, 1 deep, in its top.
fn pocket() -> Object {
    let mut points = Vec::new();
    for (lo, hi, z) in [
        (0.0, 6.0, 0.0),
        (0.0, 6.0, 3.0),
        (2.0, 4.0, 3.0),
        (2.0, 4.0, 2.0),
    ] {
        points.extend([[lo, lo, z], [hi, lo, z], [hi, hi, z], [lo, hi, z]]);
    }
    let mut faces: Vec<Vec<usize>> = vec![vec![0, 3, 2, 1], vec![12, 13, 14, 15]];
    for i in 0..4 {
        let j = (i + 1) % 4;
        faces.push(vec![i, j, 4 + j, 4 + i]);
        faces.push(vec![12 + j, 12 + i, 8 + i, 8 + j]);
    }
    let positions: Vec<Point3> = points.into_iter().map(pt).collect();
    let mut holes: Vec<Vec<Vec<usize>>> = vec![Vec::new(); faces.len()];
    faces.push(vec![4, 5, 6, 7]);
    holes.push(vec![vec![8, 11, 10, 9]]);
    let object = surface(&positions, &faces, &holes).expect("pocket");
    assert_eq!(object.watertight(), WatertightState::Watertight);
    object
}

#[test]
fn a_pocket_rim_moved_off_its_face_is_refused() {
    let object = pocket();
    let rim = corners(&object, |p| p.z > 2.5 && (1.0..5.0).contains(&p.x));
    assert_eq!(rim.len(), 4);
    assert_eq!(refused(run(&object, &rim, [10.0, 0.0, 0.0])), Crossing);
    assert_eq!(refused(run(&object, &rim, [2.5, 0.0, 0.0])), Crossing);
    accepted(run(&object, &rim, [1.0, 0.0, 0.0]), 11, 104.0);
}

/// A wall 6 long, 0.3 thick and 3 high with a 2 x 1 window through it.
fn wall() -> Object {
    let rect = |y: f64| {
        [
            [0.0, y, 0.0],
            [6.0, y, 0.0],
            [6.0, y, 3.0],
            [0.0, y, 3.0],
            [2.0, y, 1.0],
            [4.0, y, 1.0],
            [4.0, y, 2.0],
            [2.0, y, 2.0],
        ]
    };
    let positions: Vec<Point3> = rect(0.0).into_iter().chain(rect(0.3)).map(pt).collect();
    let mut faces = vec![vec![0, 1, 2, 3], vec![9, 8, 11, 10]];
    let mut holes = vec![vec![vec![4, 7, 6, 5]], vec![vec![12, 13, 14, 15]]];
    for side in [
        [1, 0, 8, 9],
        [2, 1, 9, 10],
        [3, 2, 10, 11],
        [0, 3, 11, 8],
        [4, 5, 13, 12],
        [5, 6, 14, 13],
        [6, 7, 15, 14],
        [7, 4, 12, 15],
    ] {
        faces.push(side.to_vec());
        holes.push(Vec::new());
    }
    let object = surface(&positions, &faces, &holes).expect("wall");
    assert_eq!(object.watertight(), WatertightState::Watertight);
    object
}

#[test]
fn a_wall_with_a_window_moves() {
    let object = wall();
    let front = corners(&object, |p| p.y < 0.1);
    assert_eq!(front.len(), 8);
    let mesh = accepted(run(&object, &front, [0.0, -0.5, 0.0]), 10, 16.0 * 0.8);
    assert_eq!(mesh.holes.iter().map(Vec::len).sum::<usize>(), 2);
    // One outer corner and one window corner out of the plane of the wall.
    for at in [[6.0, 0.0, 3.0], [4.0, 0.0, 2.0], [2.0, 0.0, 1.0]] {
        for delta in [
            [0.0, -0.5, 0.0],
            [0.0, 0.1, 0.0],
            [0.3, -0.5, 0.2],
            [0.0, 1.0, 0.0],
        ] {
            match run(&object, &corner(&object, at), delta) {
                Ok(mesh) => {
                    built(&mesh);
                    assert_eq!(issues(&mesh), vec![]);
                    assert!(delta[1] < 0.3, "{at:?} {delta:?} went through the back");
                }
                Err(e) => {
                    assert!(delta[1] > 0.3, "{at:?} {delta:?} {e:?}");
                    assert_eq!(e, Crossing, "{at:?} {delta:?}");
                }
            }
        }
    }
    let out = run(&object, &corner(&object, [6.0, 0.0, 3.0]), [0.0, -0.5, 0.0]);
    built(&out.expect("an outer corner may leave the plane"));
}

#[test]
fn a_cylinder_keeps_its_facets() {
    let ring: Vec<[f64; 2]> = (0..24)
        .map(|k| {
            let a = f64::from(k) * std::f64::consts::TAU / 24.0;
            [2.0 * a.cos(), 2.0 * a.sin()]
        })
        .collect();
    let object = prism(&ring, 2.0);
    let area = 12.0 * 4.0 * (std::f64::consts::TAU / 24.0).sin();
    let top = corners(&object, |p| p.z > 1.0);
    accepted(run(&object, &top, [0.0, 0.0, 1.0]), 26, area * 3.0);
    let one = corner(&object, [2.0, 0.0, 2.0]);
    let mesh = run(&object, &one, [0.0, 0.0, 1.0]).expect("one corner");
    assert_eq!(mesh.faces.len(), 27);
    assert!(volume(&mesh) > area * 2.0);
    built(&mesh);
    assert_eq!(issues(&mesh), vec![]);
}

#[test]
fn bad_input_is_failed_and_zero_changes_nothing() {
    let object = cuboid();
    let top = corners(&object, |p| p.z > 1.0);
    for bad in [f64::NAN, f64::INFINITY, -f64::INFINITY, 1e300, 1e12, 5000.0] {
        for axis in 0..3 {
            let mut delta = [0.0; 3];
            delta[axis] = bad;
            // One corner: at 1e300 four would truly round onto each other.
            let one = corner(&object, [4.0, 3.0, 2.0]);
            assert_eq!(refused(run(&object, &one, delta)), Failed, "{bad} {axis}");
        }
    }
    assert_eq!(
        refused(run(&object, &BTreeSet::new(), [1.0, 0.0, 0.0])),
        Failed
    );
    // An id the solid does not have.
    let mut others = corners(&wall(), |_| true);
    others.extend(&top);
    assert_eq!(refused(run(&object, &others, [1.0, 0.0, 0.0])), Failed);
    let same = accepted(run(&object, &top, [0.0, -0.0, 0.0]), 6, 24.0);
    assert_eq!(same.positions.len(), 8);
}

#[test]
fn an_open_surface_or_two_lumps_are_failed() {
    let positions: Vec<Point3> = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
        .map(pt)
        .to_vec();
    let open = Object::from_polygons(&positions, &[vec![0, 1, 2]]).expect("sheet");
    let one = corner(&open, [1.0, 0.0, 0.0]);
    assert_eq!(refused(run(&open, &one, [0.0, 0.0, 1.0])), Failed);

    let tet = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
    ];
    let mut points = tet.to_vec();
    points.extend(tet.map(|p| [p[0] + 3.0, p[1], p[2]]));
    let lumps = solid(
        &points,
        &[
            &[0, 2, 1],
            &[0, 1, 3],
            &[0, 3, 2],
            &[1, 2, 3],
            &[4, 6, 5],
            &[4, 5, 7],
            &[4, 7, 6],
            &[5, 6, 7],
        ],
    );
    let apex = corner(&lumps, [0.0, 0.0, 1.0]);
    assert_eq!(refused(run(&lumps, &apex, [0.0, 0.0, 1.0])), Failed);
}

/// Ray casting in `f64`, independent of the module's predicates: where does the
/// segment `p`-`q` pass through the triangle deeper than `DEEP` from all its
/// borders?
mod sampled {
    use kernel::{Point3, Vec3};

    use super::super::Mesh;

    pub const DEEP: f64 = 1e-4;

    fn pierces(p: Point3, q: Point3, t: [Point3; 3]) -> bool {
        let (e1, e2, d) = (t[1] - t[0], t[2] - t[0], q - p);
        let h = d.cross(e2);
        let det = e1.dot(h);
        let n = e1.cross(e2);
        // Grazing contacts are left to the exact test: sampling cannot see them.
        if det.abs() < 1e-6 * n.length() * d.length() {
            return false;
        }
        let s: Vec3 = p - t[0];
        let u = s.dot(h) / det;
        let c = s.cross(e1);
        let v = d.dot(c) / det;
        let at = e2.dot(c) / det;
        if u < 0.0 || v < 0.0 || u + v > 1.0 || !(0.0..=1.0).contains(&at) {
            return false;
        }
        let hit = p + d * at;
        // Deep inside the triangle, and both ends well off its plane.
        // A triangle without area (the kernel's clipper can emit one over
        // collinear corners) cannot be pierced.
        let Ok(n) = n.normalized() else {
            return false;
        };
        let deep = (0..3).all(|k| {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            (b - a)
                .cross(n)
                .normalized()
                .is_ok_and(|side| (hit - a).dot(side) < -DEEP)
        });
        deep && (p - t[0]).dot(n).abs() > DEEP && (q - t[0]).dot(n).abs() > DEEP
    }

    /// Fan triangles of a flat or triangular face would do for convex ones; the
    /// kernel's own tessellation serves every shape.
    pub fn crosses(mesh: &Mesh) -> bool {
        let object = super::super::surface(&mesh.positions, &mesh.faces, &mesh.holes)
            .expect("kernel takes it");
        let (soup, faces) = tessellate::export_triangles_with_faces(&object, 0).expect("triangles");
        let tris: Vec<[Point3; 3]> = soup
            .chunks_exact(9)
            .map(|c| [0, 3, 6].map(|k| Point3::new(c[k], c[k + 1], c[k + 2])))
            .collect();
        tris.iter().zip(&faces).any(|(a, fa)| {
            tris.iter()
                .zip(&faces)
                .any(|(b, fb)| fa != fb && (0..3).any(|k| pierces(a[k], a[(k + 1) % 3], *b)))
        })
    }
}

#[test]
fn the_sampled_checker_sees_a_crossing() {
    let object = cuboid();
    let edge = corners(&object, |p| p.x < 0.5 && p.y < 0.5);
    let mut mesh = run(&object, &edge, [0.0, 0.0, 0.0]).expect("as is");
    assert!(!sampled::crosses(&mesh));
    for p in &mut mesh.positions {
        if p.x < 0.5 && p.y < 0.5 {
            p.x += 2.0;
            p.y += 5.0;
        }
    }
    assert!(sampled::crosses(&mesh));
}

fn shapes(which: usize) -> Object {
    match which {
        0 => cuboid(),
        1 => prism(
            &[
                [0.0, 0.0],
                [4.0, 0.0],
                [4.0, 2.0],
                [2.0, 2.0],
                [2.0, 4.0],
                [0.0, 4.0],
            ],
            2.0,
        ),
        // Gable: the ridge runs along x.
        2 => solid(
            &[
                [0.0, 0.0, 0.0],
                [4.0, 0.0, 0.0],
                [4.0, 3.0, 0.0],
                [0.0, 3.0, 0.0],
                [0.0, 0.0, 2.0],
                [4.0, 0.0, 2.0],
                [4.0, 3.0, 2.0],
                [0.0, 3.0, 2.0],
                [0.0, 1.5, 3.0],
                [4.0, 1.5, 3.0],
            ],
            &[
                &[0, 3, 2, 1],
                &[0, 1, 5, 4],
                &[2, 3, 7, 6],
                &[1, 2, 6, 9, 5],
                &[3, 0, 4, 8, 7],
                &[4, 5, 9, 8],
                &[6, 7, 8, 9],
            ],
        ),
        // Hip.
        3 => solid(
            &[
                [0.0, 0.0, 0.0],
                [6.0, 0.0, 0.0],
                [6.0, 4.0, 0.0],
                [0.0, 4.0, 0.0],
                [0.0, 0.0, 2.0],
                [6.0, 0.0, 2.0],
                [6.0, 4.0, 2.0],
                [0.0, 4.0, 2.0],
                [2.0, 2.0, 3.5],
                [4.0, 2.0, 3.5],
            ],
            &[
                &[0, 3, 2, 1],
                &[0, 1, 5, 4],
                &[1, 2, 6, 5],
                &[2, 3, 7, 6],
                &[3, 0, 4, 7],
                &[4, 5, 9, 8],
                &[5, 6, 9],
                &[6, 7, 8, 9],
                &[7, 4, 8],
            ],
        ),
        4 => wall(),
        _ => pocket(),
    }
}

/// `object` turned about z, tilted about x and carried away, so that its flat
/// faces and collinear corners are no longer exact on the grid.
fn placed(object: &Object, [turn, tilt, away]: [f64; 3]) -> Object {
    let at = |p: Point3| {
        let (s, c) = turn.sin_cos();
        let (x, y) = (p.x * c - p.y * s, p.x * s + p.y * c);
        let (s, c) = tilt.sin_cos();
        Point3::new(x + away, y * c - p.z * s - away, y * s + p.z * c)
    };
    let mesh = run(object, &corners(object, |_| true), [0.0; 3]).expect("as is");
    let positions: Vec<Point3> = mesh.positions.iter().map(|&p| at(p)).collect();
    let object = surface(&positions, &mesh.faces, &mesh.holes).expect("same solid");
    assert_eq!(object.watertight(), WatertightState::Watertight);
    object
}

fn placement() -> impl Strategy<Value = [f64; 3]> {
    prop_oneof![
        Just([0.0; 3]),
        (0.0..6.3f64).prop_map(|turn| [turn, 0.0, 0.0]),
        (0.0..6.3f64, -1.2..1.2f64, -900.0..900.0f64).prop_map(|(a, b, c)| [a, b, c]),
    ]
}

/// The delta turned the way [`placed`] turns the shape.
fn turned(d: [f64; 3], [turn, tilt, _]: [f64; 3]) -> [f64; 3] {
    let (s, c) = turn.sin_cos();
    let (x, y) = (d[0] * c - d[1] * s, d[0] * s + d[1] * c);
    let (s, c) = tilt.sin_cos();
    [x, y * c - d[2] * s, y * s + d[2] * c]
}

/// One case: a shape, some corners, a delta.
fn case() -> impl Strategy<Value = (usize, Vec<prop::sample::Index>, [f64; 3], bool)> {
    let delta = prop_oneof![
        prop::array::uniform3(-0.3..0.3f64),
        prop::array::uniform3(-5.0..5.0f64),
        // Along one axis, which keeps faces flat and lands on contacts.
        (0..3usize, -10i32..=10).prop_map(|(k, v)| {
            let mut d = [0.0; 3];
            d[k] = f64::from(v) * 0.5;
            d
        }),
    ];
    (
        0..6usize,
        prop::collection::vec(any::<prop::sample::Index>(), 1..5),
        delta,
        any::<bool>(),
    )
}

/// What every accepted mesh must satisfy; `true` if it was accepted.
fn check_case(
    object: &Object,
    moved: &BTreeSet<VertexId>,
    delta: [f64; 3],
) -> Result<bool, TestCaseError> {
    match run(object, moved, delta) {
        Ok(mesh) => {
            built(&mesh);
            prop_assert_eq!(issues(&mesh), vec![], "{:?}", mesh);
            prop_assert!(volume(&mesh) > 0.0);
            // The exact test fails only on a contact deeper than 1e-4 m that
            // it let through; grazing ones the sampler cannot judge.
            prop_assert!(!sampled::crosses(&mesh), "{:?}", mesh);
            Ok(true)
        }
        Err(_) => Ok(false),
    }
}

fn pick(object: &Object, which: &[prop::sample::Index]) -> BTreeSet<VertexId> {
    let ids: Vec<VertexId> = object.vertices().keys().collect();
    which.iter().map(|i| ids[i.index(ids.len())]).collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(192))]

    #[test]
    fn accepted_meshes_are_closed_and_correct(
        (shape, which, delta, twice) in case(),
        place in placement(),
    ) {
        let object = placed(&shapes(shape), place);
        let delta = turned(delta, place);
        let moved = pick(&object, &which);
        if check_case(&object, &moved, delta)? && twice {
            // Again, from a solid that already has folds.
            let mesh = run(&object, &moved, delta).expect("same answer");
            let folded = built(&mesh);
            let moved = pick(&folded, &which);
            check_case(&folded, &moved, [delta[2], delta[0], delta[1]])?;
        }
    }
}

#[test]
fn small_moves_are_mostly_accepted() {
    for place in [[0.0; 3], [0.7, 0.0, 0.0], [2.0, 0.9, 800.0]] {
        let (mut tried, mut taken) = (0, 0);
        for shape in 0..6 {
            let object = placed(&shapes(shape), place);
            for id in object.vertices().keys() {
                for delta in [[0.0, 0.0, 0.2], [0.1, 0.07, -0.05], [-0.1, 0.0, 0.0]] {
                    tried += 1;
                    let moved = BTreeSet::from([id]);
                    if check_case(&object, &moved, turned(delta, place)).expect("correct") {
                        taken += 1;
                    }
                }
            }
        }
        assert!(taken * 10 >= tried * 9, "{taken} of {tried} at {place:?}");
    }
}

#[test]
fn slivers_of_the_kernel_triangles_are_flipped_away() {
    // Three corners on one side of each prism. Turned by these angles the
    // kernel's clipper leaves a triangle with no real area over them.
    let ring = [
        [0.0, 0.0],
        [2.0, 0.0],
        [4.0, 0.0],
        [3.0, 1.5],
        [2.0, 3.0],
        [1.0, 1.5],
    ];
    for k in 1..=12 {
        let (s, c) = (f64::from(k) * 0.015_85).sin_cos();
        for start in 0..ring.len() {
            let turned: Vec<[f64; 2]> = (0..ring.len())
                .map(|i| ring[(i + start) % ring.len()])
                .map(|p| [p[0] * c - p[1] * s, p[0] * s + p[1] * c])
                .collect();
            let object = prism(&turned, 2.0);
            for one in corners(&object, |p| p.z > 1.0) {
                let mesh = run(&object, &BTreeSet::from([one]), [0.0, 0.0, 1.0])
                    .unwrap_or_else(|e| panic!("turn {k} start {start}: {e:?}"));
                built(&mesh);
                assert_eq!(issues(&mesh), vec![]);
            }
        }
    }
}

#[test]
fn a_pocket_floor_pushed_through_the_bottom_is_refused() {
    // Every face stays flat and simple and the volume stays positive: only the
    // test of triangle against triangle sees it.
    let object = pocket();
    let floor = corners(&object, |p| p.z > 1.5 && p.z < 2.5);
    assert_eq!(floor.len(), 4);
    accepted(run(&object, &floor, [0.0, 0.0, -1.5]), 11, 98.0);
    assert_eq!(refused(run(&object, &floor, [0.0, 0.0, -2.0])), Crossing);
    assert_eq!(refused(run(&object, &floor, [0.0, 0.0, -3.0])), Crossing);
}

#[test]
fn a_flat_face_may_turn_past_a_right_angle() {
    // The apex leans far past the base: one face turns over, the solid is sound.
    let object = solid(
        &[
            [0.0, 0.0, 0.0],
            [4.0, 0.0, 0.0],
            [2.0, 3.0, 0.0],
            [2.0, 1.0, 0.5],
        ],
        &[&[0, 2, 1], &[0, 1, 3], &[1, 2, 3], &[2, 0, 3]],
    );
    let apex = corner(&object, [2.0, 1.0, 0.5]);
    accepted(run(&object, &apex, [0.0, -0.9, 0.0]), 4, 1.0);
    accepted(run(&object, &apex, [0.0, -4.0, 0.0]), 4, 1.0);
    // Below the base it is inside out.
    assert_eq!(refused(run(&object, &apex, [0.0, -4.0, -1.0])), Crossing);
}

#[test]
fn a_face_carried_along_that_rounds_to_a_line_is_refused() {
    // The sliver has an area on the grid before the move and none after it.
    let points = [
        [0.0, 0.0, 0.0],
        [4.0, 0.0, 0.0],
        [2.0, 3.0, 0.0],
        [0.0, 0.4e-6, 2.0],
        [4.0, 0.4e-6, 2.0],
        [2.0, 0.6e-6, 2.0],
        [2.0, 3.0, 2.0],
    ];
    let faces: [&[usize]; 9] = [
        &[0, 2, 1],
        &[3, 5, 6],
        &[5, 4, 6],
        &[3, 4, 5],
        &[0, 1, 4, 3],
        &[1, 2, 6],
        &[1, 6, 4],
        &[2, 0, 3],
        &[2, 3, 6],
    ];
    for turn in 0..faces.len() {
        let mut order = faces;
        order.rotate_left(turn);
        let object = solid(&points, &order);
        let top = corners(&object, |p| p.z > 1.0);
        refused(run(&object, &top, [0.0, 0.2e-6, 0.0]));
    }
}

#[test]
fn negative_zero_is_zero() {
    let object = prism(&[[-0.0, -0.0], [4.0, -0.0], [4.0, 3.0], [-0.0, 3.0]], 2.0);
    let top = corner(&object, [4.0, 3.0, 2.0]);
    accepted(run(&object, &top, [0.0, -0.0, 1.0]), 7, 26.0);
}
