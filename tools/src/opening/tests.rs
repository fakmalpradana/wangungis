use kernel::{Object, Point3, Vec3, WatertightState};
use proptest::prelude::*;
use wangungis_lod::MIN_SIDE_M;

use super::RecessError::{Base, Failed, NotAWall, NotAnOpening, Outside, TooClose, TooSmall};
use super::{Recess, RecessError, cut, fill, find, wall};
use crate::IN_PLANE;
use crate::deform::{Mesh, check, mesh_from, surface};

/// A closed solid from corner coordinates and faces wound outward, turned by
/// `angle` about z.
fn solid(points: &[[f64; 3]], faces: &[Vec<usize>], angle: f64) -> Mesh {
    let (s, c) = angle.sin_cos();
    let positions: Vec<Point3> = points
        .iter()
        .map(|p| Point3::new(c * p[0] - s * p[1], s * p[0] + c * p[1], p[2]))
        .collect();
    let object = Object::from_polygons(&positions, faces).expect("test solid");
    assert_eq!(object.watertight(), WatertightState::Watertight);
    mesh_from(&object).expect("mesh")
}

/// The sides joining ring `0..n` to ring `n..2n`, and both caps.
fn sweep(n: usize) -> Vec<Vec<usize>> {
    let mut faces = vec![(0..n).rev().collect(), (n..2 * n).collect::<Vec<_>>()];
    faces.extend((0..n).map(|i| {
        let j = (i + 1) % n;
        vec![i, j, n + j, n + i]
    }));
    faces
}

/// A vertical prism over the counter-clockwise plan `ring`.
fn prism(ring: &[[f64; 2]], height: f64, angle: f64) -> Mesh {
    let mut points: Vec<[f64; 3]> = ring.iter().map(|p| [p[0], p[1], 0.0]).collect();
    points.extend(ring.iter().map(|p| [p[0], p[1], height]));
    solid(&points, &sweep(ring.len()), angle)
}

/// The (y, z) `section`, counter-clockwise seen from +x, swept along x.
fn extrude(section: &[[f64; 2]], length: f64, angle: f64) -> Mesh {
    let mut points: Vec<[f64; 3]> = section.iter().map(|p| [0.0, p[0], p[1]]).collect();
    points.extend(section.iter().map(|p| [length, p[0], p[1]]));
    solid(&points, &sweep(section.len()), angle)
}

/// 10 wide, 8 deep, 6 high.
fn cuboid() -> Mesh {
    prism(
        &[[0.0, 0.0], [10.0, 0.0], [10.0, 8.0], [0.0, 8.0]],
        6.0,
        0.0,
    )
}

const L_PLAN: [[f64; 2]; 6] = [
    [0.0, 0.0],
    [10.0, 0.0],
    [10.0, 4.0],
    [6.0, 4.0],
    [6.0, 8.0],
    [0.0, 8.0],
];

const GABLE: [[f64; 2]; 5] = [[0.0, 0.0], [8.0, 0.0], [8.0, 3.0], [4.0, 5.0], [0.0, 3.0]];

fn newell(mesh: &Mesh, face: usize) -> Vec3 {
    let r = &mesh.faces[face];
    let a = mesh.positions[r[0]];
    (1..r.len() - 1).fold(Vec3::new(0.0, 0.0, 0.0), |n, k| {
        n + (mesh.positions[r[k]] - a).cross(mesh.positions[r[k + 1]] - a)
    })
}

/// The face looking along `dir` that has a corner satisfying `at`.
fn face_to(mesh: &Mesh, dir: [f64; 3], at: impl Fn(Point3) -> bool) -> usize {
    let dir = Vec3::new(dir[0], dir[1], dir[2]).normalized().unwrap();
    (0..mesh.faces.len())
        .find(|&f| {
            newell(mesh, f).normalized().unwrap().dot(dir) > 0.999
                && mesh.faces[f].iter().any(|&i| at(mesh.positions[i]))
        })
        .expect("face")
}

/// The wall of [`cuboid`] at y = 0; its `u` is x.
fn front(mesh: &Mesh) -> usize {
    face_to(mesh, [0.0, -1.0, 0.0], |_| true)
}

fn window(u0: f64) -> Recess {
    Recess {
        u0,
        u1: u0 + 1.2,
        z0: 0.9,
        z1: 2.1,
        depth: 0.1,
        notch: false,
    }
}

fn door(u0: f64) -> Recess {
    Recess {
        u0,
        u1: u0 + 0.9,
        z0: 0.0,
        z1: 2.1,
        depth: 0.1,
        notch: true,
    }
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

/// The mesh is one sound solid the kernel builds with the same faces.
fn sound(mesh: &Mesh) {
    let object = surface(&mesh.positions, &mesh.faces, &mesh.holes).expect("kernel takes it");
    assert_eq!(object.watertight(), WatertightState::Watertight);
    assert_eq!(object.faces().len(), mesh.faces.len());
    assert_eq!(mesh.from.len(), mesh.faces.len());
    assert_eq!(mesh.holes.len(), mesh.faces.len());
    assert_eq!(check(mesh), Ok(()));
    assert_eq!(issues(mesh), vec![]);
}

fn cut_ok(mesh: &Mesh, face: usize, r: &Recess) -> Mesh {
    let out = cut(mesh, face, r).expect("accepted");
    sound(&out);
    out
}

fn refused(mesh: &Mesh, face: usize, r: &Recess) -> RecessError {
    match cut(mesh, face, r) {
        Ok(out) => panic!("accepted {out:?}"),
        Err(e) => e,
    }
}

fn close(a: &Recess, b: &Recess) {
    for (x, y) in [
        (a.u0, b.u0),
        (a.u1, b.u1),
        (a.z0, b.z0),
        (a.z1, b.z1),
        (a.depth, b.depth),
    ] {
        assert!((x - y).abs() <= IN_PLANE, "{a:?} {b:?}");
    }
    assert_eq!(a.notch, b.notch);
}

fn same(a: &Mesh, b: &Mesh) {
    assert_eq!(a.positions, b.positions);
    assert_eq!(a.faces, b.faces);
    assert_eq!(a.holes, b.holes);
    assert_eq!(a.from, b.from);
}

#[test]
fn window_adds_five_faces_and_one_hole() {
    let cube = cuboid();
    let f = front(&cube);
    let w = wall(&cube, f).unwrap();
    assert!((w.inward - Vec3::new(0.0, 1.0, 0.0)).length() < 1e-12);
    assert!((w.u - Vec3::new(1.0, 0.0, 0.0)).length() < 1e-12);
    assert!(w.origin.to_vec().length() < 1e-12);

    let out = cut_ok(&cube, f, &window(4.4));
    assert_eq!(out.faces.len(), 11);
    assert_eq!(out.holes[f].len(), 1);
    assert!((volume(&out) - (480.0 - 0.144)).abs() < 1e-9);
    assert!(out.from[6..].iter().all(|&id| id == cube.from[f]));
    assert_eq!(out.from[..6], cube.from[..]);
    // The back face comes first of the new ones.
    let (found, r) = find(&out, 6).expect("found");
    assert_eq!(found, f);
    close(&r, &window(4.4));
    for side in (0..6).chain(7..11) {
        assert!(find(&out, side).is_none(), "face {side}");
        assert_eq!(fill(&out, side).unwrap_err(), NotAnOpening);
    }
}

#[test]
fn door_notches_the_wall_and_the_bottom() {
    let cube = cuboid();
    let f = front(&cube);
    let floor = face_to(&cube, [0.0, 0.0, -1.0], |_| true);
    let out = cut_ok(&cube, f, &door(4.55));
    assert_eq!(out.faces.len(), 10);
    assert_eq!(out.faces[f].len(), 8);
    assert_eq!(out.faces[floor].len(), 8);
    assert!(out.holes.iter().all(Vec::is_empty));
    assert!((volume(&out) - (480.0 - 0.189)).abs() < 1e-9);
    let (found, r) = find(&out, 6).expect("found");
    assert_eq!(found, f);
    close(&r, &door(4.55));
    assert!(r.z0.to_bits() == 0.0_f64.to_bits());
}

#[test]
fn two_doors_and_four_windows_make_one_shell() {
    let cube = cuboid();
    let f = front(&cube);
    let mut mesh = cube;
    for r in [door(0.5), door(8.6)] {
        mesh = cut_ok(&mesh, f, &r);
    }
    for u0 in [1.8, 3.4, 5.0, 6.6] {
        mesh = cut_ok(&mesh, f, &window(u0));
    }
    assert_eq!(mesh.faces.len(), 6 + 2 * 4 + 4 * 5);
    assert_eq!(mesh.holes[f].len(), 4);
    assert!((volume(&mesh) - (480.0 - 2.0 * 0.189 - 4.0 * 0.144)).abs() < 1e-9);
}

#[test]
fn gable_wall_takes_a_window_two_cm_under_the_slope() {
    let house = extrude(&GABLE, 10.0, 0.0);
    let gable = face_to(&house, [1.0, 0.0, 0.0], |_| true);
    // The right slope is y + 2 z = 14.
    let under = |gap: f64| {
        let z1 = (8.0 - gap * 5.0_f64.sqrt()) / 2.0;
        Recess {
            u0: 5.0,
            u1: 6.0,
            z0: z1 - 1.0,
            z1,
            depth: 0.1,
            notch: false,
        }
    };
    cut_ok(&house, gable, &under(0.02));
    assert_eq!(refused(&house, gable, &under(0.005)), TooClose);
}

#[test]
fn refusals() {
    let cube = cuboid();
    let f = front(&cube);
    let base = window(4.4);
    let deep = Recess {
        depth: 7.995,
        ..base
    };
    assert_eq!(refused(&cube, f, &deep), TooClose);
    let through = Recess { depth: 9.0, ..base };
    assert_eq!(refused(&cube, f, &through), TooClose);
    let thin = Recess { u1: 4.405, ..base };
    assert_eq!(refused(&cube, f, &thin), TooSmall);
    let flat = Recess {
        depth: 0.005,
        ..base
    };
    assert_eq!(refused(&cube, f, &flat), TooSmall);
    let backwards = Recess { z1: 0.5, ..base };
    assert_eq!(refused(&cube, f, &backwards), TooSmall);
    let roof = face_to(&cube, [0.0, 0.0, 1.0], |_| true);
    assert_eq!(refused(&cube, roof, &base), NotAWall);
    assert_eq!(wall(&cube, roof).unwrap_err(), NotAWall);
    assert_eq!(refused(&cube, f, &window(9.5)), Outside);
    assert_eq!(refused(&cube, f, &window(20.0)), Outside);
    assert_eq!(refused(&cube, f, &window(0.005)), TooClose);
    // A notch must start exactly at the wall's lowest point.
    assert_eq!(
        refused(
            &cube,
            f,
            &Recess {
                notch: true,
                ..base
            }
        ),
        Base
    );
    let near = Recess {
        z0: 1e-9,
        ..door(4.0)
    };
    assert_eq!(refused(&cube, f, &near), Base);
    // A door without the notch touches the bottom edge.
    let shut = Recess {
        notch: false,
        ..door(4.0)
    };
    assert_eq!(refused(&cube, f, &shut), TooClose);
    // Over another recess, inside it, and 5 mm beside it.
    let one = cut_ok(&cube, f, &base);
    assert_eq!(refused(&one, f, &window(5.0)), Outside);
    assert_eq!(refused(&one, f, &window(5.605)), TooClose);
    let inside = Recess {
        u0: 4.6,
        u1: 5.0,
        z0: 1.0,
        z1: 1.5,
        ..base
    };
    assert_eq!(refused(&one, f, &inside), Outside);
}

#[test]
fn not_finite_is_refused_before_anything_else() {
    let cube = cuboid();
    let f = front(&cube);
    let roof = face_to(&cube, [0.0, 0.0, 1.0], |_| true);
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let base = window(4.4);
        for r in [
            Recess { u0: bad, ..base },
            Recess { u1: bad, ..base },
            Recess { z0: bad, ..base },
            Recess { z1: bad, ..base },
            Recess { depth: bad, ..base },
        ] {
            assert_eq!(refused(&cube, f, &r), Failed);
            assert_eq!(refused(&cube, roof, &r), Failed);
        }
        let mut broken = cube.clone();
        broken.positions[0].x = bad;
        assert_eq!(refused(&broken, f, &base), Failed);
    }
    assert_eq!(refused(&cube, 99, &window(4.4)), Failed);
}

#[test]
fn sill_zero_above_a_terrace_is_refused() {
    let step = [
        [0.0, 0.0],
        [8.0, 0.0],
        [8.0, 6.0],
        [3.0, 6.0],
        [3.0, 3.0],
        [0.0, 3.0],
    ];
    let house = extrude(&step, 10.0, 0.0);
    let upper = face_to(&house, [0.0, -1.0, 0.0], |p| p.z > 5.0);
    let r = Recess {
        z0: 3.0,
        z1: 5.1,
        ..door(4.0)
    };
    assert_eq!(refused(&house, upper, &r), Base);
}

/// An alcove on a terrace, as Push/Pull makes it, is the shape of a door but
/// stands on a face that looks up: [`cut`] could not make it, so it is none.
#[test]
fn an_alcove_on_a_terrace_is_no_opening() {
    let step = [
        [0.0, 0.0],
        [8.0, 0.0],
        [8.0, 6.0],
        [3.0, 6.0],
        [3.0, 3.0],
        [0.0, 3.0],
    ];
    let mut house = extrude(&step, 10.0, 0.0);
    let upper = face_to(&house, [0.0, -1.0, 0.0], |p| p.z > 5.0);
    let terrace = face_to(&house, [0.0, 0.0, 1.0], |p| p.z < 4.0);
    let n = house.positions.len();
    for y in [3.0, 3.1] {
        for (x, z) in [(4.0, 3.0), (5.0, 3.0), (5.0, 5.0), (4.0, 5.0)] {
            house.positions.push(Point3::new(x, y, z));
        }
    }
    let at = |house: &Mesh, i: usize, x: f64| {
        (house.positions[i] - Point3::new(x, 3.0, 3.0)).length() < 1e-9
    };
    // After the corner where the edge between them starts, in each ring.
    for (face, x, run) in [
        (upper, 0.0, [n, n + 3, n + 2, n + 1]),
        (terrace, 10.0, [n + 1, n + 5, n + 4, n]),
    ] {
        let i = house.faces[face].iter().position(|&i| at(&house, i, x));
        let i = i.expect("corner");
        house.faces[face].splice(i + 1..i + 1, run);
    }
    let back = house.faces.len();
    for new in [
        vec![n + 4, n + 5, n + 6, n + 7],
        vec![n + 1, n + 2, n + 6, n + 5],
        vec![n + 2, n + 3, n + 7, n + 6],
        vec![n + 3, n, n + 4, n + 7],
    ] {
        house.faces.push(new);
        house.holes.push(Vec::new());
        house.from.push(house.from[upper]);
    }
    sound(&house);
    assert!(find(&house, back).is_none());
}

#[test]
fn a_door_stops_short_of_the_wall_under_an_overhang() {
    let overhang = [
        [2.0, 0.0],
        [8.0, 0.0],
        [8.0, 6.0],
        [0.0, 6.0],
        [0.0, 3.0],
        [2.0, 3.0],
    ];
    let house = extrude(&overhang, 10.0, 0.0);
    let upper = face_to(&house, [0.0, -1.0, 0.0], |p| p.z > 5.0);
    let r = |depth: f64| Recess {
        z0: 3.0,
        z1: 5.1,
        depth,
        ..door(4.0)
    };
    cut_ok(&house, upper, &r(1.98));
    assert_eq!(refused(&house, upper, &r(1.995)), TooClose);
}

#[test]
fn five_mm_from_an_inner_corner_is_too_close() {
    let angle = 37.0_f64.to_radians();
    let house = prism(&L_PLAN, 6.0, angle);
    // The wall from (10, 4) to the inner corner (6, 4): `u` is 10 - x.
    let (s, c) = angle.sin_cos();
    let corner = Point3::new(6.0 * c - 4.0 * s, 6.0 * s + 4.0 * c, 0.0);
    let f = face_to(&house, [-s, c, 0.0], |p| (p - corner).length() < 1e-9);
    let r = |u1: f64| Recess {
        u0: u1 - 1.2,
        u1,
        ..window(0.0)
    };
    cut_ok(&house, f, &r(3.98));
    assert_eq!(refused(&house, f, &r(3.995)), TooClose);
}

#[test]
fn five_mm_from_the_line_between_two_coplanar_walls_is_too_close() {
    let plan = [[0.0, 0.0], [5.0, 0.0], [10.0, 0.0], [10.0, 8.0], [0.0, 8.0]];
    let house = prism(&plan, 6.0, 0.0);
    let left = face_to(&house, [0.0, -1.0, 0.0], |p| p.x < 1.0);
    cut_ok(&house, left, &window(3.78));
    assert_eq!(refused(&house, left, &window(3.795)), TooClose);
}

#[test]
fn a_leaning_wall_is_not_a_wall() {
    let mut cube = cuboid();
    let f = front(&cube);
    // 5 um over 6 m stays inside `WALL_MAX_Z` of a single normal test.
    for p in &mut cube.positions {
        if p.y < 1.0 && p.z > 1.0 {
            p.y += 5e-6;
        }
    }
    assert_eq!(wall(&cube, f).unwrap_err(), NotAWall);
}

#[test]
fn a_back_face_pulled_out_is_no_opening() {
    let cube = cuboid();
    let out = cut_ok(&cube, front(&cube), &window(4.4));
    for by in [-0.3, -0.1] {
        let mut pulled = out.clone();
        for &i in &out.faces[6] {
            pulled.positions[i].y += by;
        }
        assert!(find(&pulled, 6).is_none(), "{by}");
        assert_eq!(fill(&pulled, 6).unwrap_err(), NotAnOpening);
    }
    // One corner aside: no longer a rectangle.
    let mut skew = out.clone();
    skew.positions[out.faces[6][0]].x += 0.05;
    assert!(find(&skew, 6).is_none());
}

#[test]
fn fill_undoes_cut() {
    let cube = cuboid();
    let f = front(&cube);
    for r in [window(4.4), door(4.4)] {
        let out = cut_ok(&cube, f, &r);
        same(&fill(&out, 6).expect("filled"), &cube);
    }
    // The middle one of three.
    for middle in [window(4.4), door(4.4)] {
        let two = cut_ok(&cube, f, &window(1.0));
        let two_faces = two.faces.len();
        let three = cut_ok(&cut_ok(&two, f, &middle), f, &window(7.0));
        let filled = fill(&three, two_faces).expect("filled");
        sound(&filled);
        same(&filled, &cut_ok(&two, f, &window(7.0)));
    }
}

/// Walls of the shapes the property test turns.
fn shape(kind: usize, angle: f64) -> Mesh {
    match kind {
        0 => prism(
            &[[0.0, 0.0], [10.0, 0.0], [10.0, 8.0], [0.0, 8.0]],
            6.0,
            angle,
        ),
        1 => prism(&L_PLAN, 6.0, angle),
        _ => extrude(&GABLE, 10.0, angle),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn random_recesses_are_valid_or_refused(
        kind in 0..3usize,
        angle in 0.0..std::f64::consts::TAU,
        pick in 0..16usize,
        at in (-0.05..1.05_f64, -0.05..1.05_f64),
        size in (0.005..4.0_f64, 0.005..4.0_f64),
        depth in prop_oneof![3 => 0.005..1.0_f64, 1 => 1.0..12.0_f64],
        notch in any::<bool>(),
    ) {
        let mesh = shape(kind, angle);
        let walls: Vec<usize> = (0..mesh.faces.len()).filter(|&f| wall(&mesh, f).is_ok()).collect();
        let f = walls[pick % walls.len()];
        let frame = wall(&mesh, f).unwrap();
        let corners = mesh.faces[f].iter().map(|&i| mesh.positions[i]);
        let span = corners.clone().map(|p| (p - frame.origin).dot(frame.u)).fold(0.0, f64::max);
        let low = corners.clone().map(|p| p.z).fold(f64::MAX, f64::min);
        let high = corners.map(|p| p.z).fold(f64::MIN, f64::max);
        let u0 = at.0 * (span - size.0);
        let z0 = if notch { low } else { low + at.1 * (high - low - size.1) };
        let r = Recess { u0, u1: u0 + size.0, z0, z1: z0 + size.1, depth, notch };
        match cut(&mesh, f, &r) {
            Err(e) => prop_assert_ne!(e, Failed, "{:?}", r),
            Ok(out) => {
                prop_assert!(r.depth >= MIN_SIDE_M);
                prop_assert_eq!(check(&out), Ok(()));
                prop_assert_eq!(issues(&out), vec![]);
                let before = volume(&mesh);
                let want = before - (r.u1 - r.u0) * (r.z1 - r.z0) * r.depth;
                prop_assert!((volume(&out) - want).abs() <= 1e-9 * before, "{:?}", r);
                let back = mesh.faces.len();
                let (found, got) = find(&out, back).expect("found");
                prop_assert_eq!(found, f);
                close(&got, &r);
                let filled = fill(&out, back).expect("filled");
                prop_assert!((volume(&filled) - before).abs() <= 1e-9 * before);
                same(&filled, &mesh);
            }
        }
    }
}
