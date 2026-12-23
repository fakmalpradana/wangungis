//! Segmentation on small synthetic clouds: flat ground with roofs sampled on a
//! jittered grid of about 16 points per square meter.

use proptest::prelude::*;
use wangungis_automodel::segment::{Cloud, Found, find, overlap, segment};
use wangungis_automodel::shape::{Raster, reshape};
use wangungis_automodel::{Building, ProjectInfo, Pt, Shape, read_json, read_points};

const SPACING: f64 = 0.25;

/// Deterministic jitter in -0.5..0.5.
fn jitter(i: u64, k: u64) -> f64 {
    let h = (i.wrapping_mul(2) + k).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (h >> 40) as f64 / (1u64 << 24) as f64 - 0.5
}

/// A `size` x `size` m scene: `roof` gives the roof height at a position, `None`
/// is ground.
fn cloud(size: f64, roof: impl Fn(f64, f64) -> Option<f64>) -> Cloud {
    let n = (size / SPACING) as u64;
    let mut c = Cloud::default();
    for i in 0..n * n {
        let x = ((i % n) as f64 + 0.5 + 0.8 * jitter(i, 0)) * SPACING;
        let y = ((i / n) as f64 + 0.5 + 0.8 * jitter(i, 1)) * SPACING;
        match roof(x, y) {
            Some(z) => c.roof.push(Pt {
                p: [x as f32, y as f32, z as f32],
                rgb: [128; 3],
            }),
            None => c.ground.push([x as f32, y as f32, 0.0]),
        }
    }
    c
}

fn run(size: f64, roof: impl Fn(f64, f64) -> Option<f64>) -> Found {
    find(&cloud(size, roof)).unwrap()
}

fn all(found: &Found) -> Vec<&Building> {
    found.buildings.iter().map(|b| &b.0).collect()
}

fn one(found: &Found) -> &Building {
    assert_eq!(found.buildings.len(), 1, "{:#?}", all(found));
    &found.buildings[0].0
}

fn within(x: f64, a: f64, b: f64) -> bool {
    x >= a && x < b
}

/// Gable roof along y over `x0..x0 + w`: eaves 3 m, ridge `rise` higher.
fn gable(x: f64, x0: f64, w: f64, rise: f64) -> f64 {
    3.0 + rise * (1.0 - ((x - x0) / w * 2.0 - 1.0).abs())
}

/// Position in the axes of a box centred at `c` and turned by `angle`.
fn local(x: f64, y: f64, c: [f64; 2], angle: f64) -> [f64; 2] {
    let (s, k) = angle.sin_cos();
    let d = [x - c[0], y - c[1]];
    [d[0] * k + d[1] * s, d[1] * k - d[0] * s]
}

fn check_rings(b: &Building) {
    for (r, ring) in std::iter::once(&b.outer).chain(&b.holes).enumerate() {
        let n = ring.len();
        assert!(n >= 3);
        let area: f64 = (0..n)
            .map(|k| {
                let (p, q) = (ring[k], ring[(k + 1) % n]);
                p[0] * q[1] - p[1] * q[0]
            })
            .sum();
        assert_eq!(area > 0.0, r == 0, "orientation of ring {r}");
        for k in 0..n {
            let (a, c) = (ring[k], ring[(k + 1) % n]);
            assert!((a[0] - c[0]).hypot(a[1] - c[1]) >= 1.0 - 1e-9);
            // No side folds back on the next.
            let next = ring[(k + 2) % n];
            let dot = (a[0] - c[0]) * (next[0] - c[0]) + (a[1] - c[1]) * (next[1] - c[1]);
            assert!(side(a, c, next) != 0.0 || dot < 0.0, "side {k} folds back");
            // No two sides that are not neighbours touch.
            for j in k + 2..n {
                if (j + 1) % n != k {
                    assert!(
                        !touch(a, c, ring[j], ring[(j + 1) % n]),
                        "sides {k} and {j} touch"
                    );
                }
            }
        }
    }
    assert_eq!(b.sides.len(), b.outer.len());
    // Courtyards lie inside the outline and away from it and from each other.
    for (i, hole) in b.holes.iter().enumerate() {
        for other in std::iter::once(&b.outer).chain(&b.holes[i + 1..]) {
            for &p in hole {
                assert!(distance(p, other) >= 0.25 - 1e-9, "{p:?}");
            }
            for &p in other {
                assert!(distance(p, hole) >= 0.25 - 1e-9, "{p:?}");
            }
        }
        for &p in hole {
            assert!(inside(p, &b.outer), "{p:?} outside");
        }
        for (j, other) in b.holes.iter().enumerate() {
            assert!(i == j || !inside(hole[0], other), "hole {i} in hole {j}");
        }
        let ends = |r: &[[f64; 2]], k: usize| (r[k], r[(k + 1) % r.len()]);
        for other in std::iter::once(&b.outer).chain(&b.holes[i + 1..]) {
            for k in 0..hole.len() {
                for j in 0..other.len() {
                    let ((a, c), (d, e)) = (ends(hole, k), ends(other, j));
                    assert!(!touch(a, c, d, e), "hole {i} crosses a ring");
                }
            }
        }
    }
}

fn side(p: [f64; 2], q: [f64; 2], t: [f64; 2]) -> f64 {
    (q[0] - p[0]) * (t[1] - p[1]) - (q[1] - p[1]) * (t[0] - p[0])
}

/// Whether two segments share any point.
fn touch(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let (s, t) = (side(a, b, c), side(a, b, d));
    let (u, v) = (side(c, d, a), side(c, d, b));
    if s == 0.0 && t == 0.0 {
        return (0..2)
            .all(|k| a[k].min(b[k]) <= c[k].max(d[k]) && c[k].min(d[k]) <= a[k].max(b[k]));
    }
    s * t <= 0.0 && u * v <= 0.0
}

/// Distance from `p` to the ring's sides.
fn distance(p: [f64; 2], ring: &[[f64; 2]]) -> f64 {
    (0..ring.len())
        .map(|k| {
            let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let t = ((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]);
            let t = t.clamp(0.0, 1.0);
            (p[0] - a[0] - t * d[0]).hypot(p[1] - a[1] - t * d[1])
        })
        .fold(f64::MAX, f64::min)
}

fn inside(p: [f64; 2], ring: &[[f64; 2]]) -> bool {
    let crossed = (0..ring.len()).filter(|&k| {
        let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
        (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
    });
    crossed.count() % 2 == 1
}

#[test]
fn touching_gables_split() {
    let found = run(30.0, |x, y| {
        let y_in = within(y, 5.0, 17.0);
        if y_in && within(x, 5.0, 12.0) {
            Some(gable(x, 5.0, 7.0, 1.8))
        } else if y_in && within(x, 12.0, 19.0) {
            Some(gable(x, 12.0, 7.0, 1.8))
        } else {
            None
        }
    });
    assert_eq!(found.buildings.len(), 2, "{:#?}", all(&found));
    assert!(overlap(found.buildings.iter().map(|b| &b.0)) < 3.0);
    all(&found).into_iter().for_each(check_rings);
}

#[test]
fn a_step_splits() {
    let found = run(30.0, |x, y| {
        (within(y, 5.0, 15.0) && within(x, 5.0, 21.0)).then_some(if x < 13.0 { 4.0 } else { 5.5 })
    });
    assert_eq!(found.buildings.len(), 2, "{:#?}", all(&found));
}

#[test]
fn a_gable_a_hip_and_a_hall_stay_whole() {
    let found = run(60.0, |x, y| {
        if within(x, 5.0, 13.0) && within(y, 5.0, 17.0) {
            Some(gable(x, 5.0, 8.0, 2.0))
        } else if within(x, 20.0, 32.0) && within(y, 5.0, 15.0) {
            let in_x = (x - 20.0).min(32.0 - x);
            let in_y = (y - 5.0).min(15.0 - y);
            Some(3.0 + 0.5 * in_x.min(in_y))
        } else if within(x, 5.0, 45.0) && within(y, 30.0, 50.0) {
            Some(gable(y, 30.0, 20.0, 3.0))
        } else {
            None
        }
    });
    assert_eq!(found.buildings.len(), 3, "{:#?}", all(&found));
    for b in all(&found) {
        assert_eq!(b.shape, Shape::Rect, "{b:#?}");
        assert!(b.iou > 0.9);
        check_rings(b);
    }
}

#[test]
fn a_tank_joins_its_roof() {
    let found = run(30.0, |x, y| {
        if within(x, 9.0, 11.5) && within(y, 9.0, 11.5) {
            Some(7.0)
        } else {
            (within(x, 5.0, 17.0) && within(y, 5.0, 15.0)).then_some(5.0)
        }
    });
    let b = one(&found);
    assert!((b.area - 120.0).abs() < 6.0, "{b:#?}");
    assert!(b.holes.is_empty());
}

#[test]
fn a_turned_rectangle_is_found_within_30_cm() {
    let angle = 27f64.to_radians();
    let found = run(40.0, |x, y| {
        let [u, v] = local(x, y, [20.0, 20.0], angle);
        (u.abs() < 7.0 && v.abs() < 4.0).then_some(5.0)
    });
    let b = one(&found);
    assert_eq!(b.shape, Shape::Rect);
    assert_eq!(b.outer.len(), 4);
    for p in &b.outer {
        let [u, v] = local(p[0], p[1], [20.0, 20.0], angle);
        assert!((u.abs() - 7.0).abs() < 0.3, "{u}");
        assert!((v.abs() - 4.0).abs() < 0.3, "{v}");
    }
    assert!((b.ground).abs() < 1e-6);
    assert!((b.roof_mid - 5.0).abs() < 1e-6);
    assert!(b.sides.iter().all(|s| s.open > 0.99 && s.street > 0.9));
    assert!((b.density - 16.0).abs() < 1.5);
}

#[test]
fn an_l_is_right_angled() {
    let angle = 15f64.to_radians();
    let found = run(40.0, |x, y| {
        let [u, v] = local(x, y, [15.0, 15.0], angle);
        let l = within(u, 0.0, 14.0) && within(v, 0.0, 6.0)
            || within(u, 0.0, 6.0) && within(v, 0.0, 14.0);
        l.then_some(5.0)
    });
    let b = one(&found);
    assert_eq!(b.shape, Shape::Ortho, "{b:#?}");
    assert_eq!(b.outer.len(), 6);
    assert!((b.area - 132.0).abs() < 7.0, "{}", b.area);
    check_rings(b);
}

#[test]
fn a_ring_sector_is_free() {
    let found = run(60.0, |x, y| {
        let r = (x - 5.0).hypot(y - 5.0);
        (within(r, 35.0, 45.0) && x >= 5.0 && y >= 5.0).then_some(6.0)
    });
    let b = one(&found);
    assert_eq!(b.shape, Shape::Free, "{b:#?}");
    assert!(b.iou > 0.93 && b.outer.len() <= 60);
    check_rings(b);
}

fn courtyard_house(x: f64, y: f64) -> Option<f64> {
    let outer = within(x, 5.0, 25.0) && within(y, 5.0, 21.0);
    let inner = within(x, 12.0, 18.0) && within(y, 10.0, 16.0);
    (outer && !inner).then_some(5.0)
}

#[test]
fn a_courtyard_is_a_hole() {
    let found = run(35.0, courtyard_house);
    let b = one(&found);
    assert_eq!(b.holes.len(), 1, "{b:#?}");
    assert!((b.area - 284.0).abs() < 12.0, "{}", b.area);
    check_rings(b);
}

#[test]
fn walkways_low_things_and_specks_are_left_out() {
    let found = run(40.0, |x, y| {
        if within(x, 2.0, 38.0) && within(y, 5.0, 6.5) {
            Some(3.0) // walkway
        } else if within(x, 5.0, 15.0) && within(y, 12.0, 20.0) {
            Some(1.2) // too low
        } else if within(x, 25.0, 28.0) && within(y, 12.0, 15.0) {
            Some(4.0) // too small
        } else {
            None
        }
    });
    assert!(found.buildings.is_empty(), "{:#?}", all(&found));
    assert!(found.dropped >= 2);
}

#[test]
fn reshape_gives_the_asked_shape_and_keeps_the_rest() {
    let found = run(35.0, courtyard_house);
    let (b, points) = &found.buildings[0];
    let same = reshape(&found.raster, b, points, b.shape).unwrap();
    assert_eq!(&same, b);
    let free = reshape(&found.raster, b, points, Shape::Free).unwrap();
    assert_eq!(free.shape, Shape::Free);
    assert_eq!(free.holes.len(), 1);
    check_rings(&free);
}

#[test]
fn bad_input_is_an_error() {
    let flat = || cloud(10.0, |x, _| (x < 5.0).then_some(3.0));
    assert!(find(&flat()).is_ok());
    for bad in [f32::NAN, f32::INFINITY, 1e20] {
        for axis in 0..3 {
            let mut c = flat();
            c.roof[0].p[axis] = bad;
            assert!(find(&c).is_err(), "roof {bad} {axis}");
            let mut c = flat();
            c.ground[0][axis] = bad;
            assert!(find(&c).is_err(), "ground {bad} {axis}");
        }
    }
    assert!(find(&Cloud::default()).is_err());
    let mut c = cloud(10.0, |_, _| Some(3.0));
    assert!(find(&c).is_err(), "no ground");
    c.ground.push([f32::NAN, 0.0, 0.0]);
    assert!(find(&c).is_err());
}

/// Sides of the outline, as degrees from `axis` modulo 90, -45..45.
fn off_axis_degrees(b: &Building, axis: f64) -> Vec<f64> {
    (0..b.outer.len())
        .map(|k| {
            let (p, q) = (b.outer[k], b.outer[(k + 1) % b.outer.len()]);
            let a = (q[1] - p[1]).atan2(q[0] - p[0]).to_degrees();
            (a - axis + 45.0).rem_euclid(90.0) - 45.0
        })
        .collect()
}

#[test]
fn an_over_split_roof_of_a_row_is_merged() {
    // One rectangle with a smooth diagonal trench: the watershed cuts it into two
    // slanted halves, together they are a rectangle again.
    let found = run(30.0, |x, y| {
        (within(x, 5.0, 19.0) && within(y, 5.0, 13.0)).then(|| {
            let off = ((x - 9.0) - (y - 5.0) * 0.75).abs() / 1.25;
            6.0 - 1.4 * (1.0 - off / 2.5).max(0.0)
        })
    });
    let b = one(&found);
    assert_eq!(b.shape, Shape::Rect, "{b:#?}");
    assert!((b.area - 112.0).abs() < 8.0, "{}", b.area);
}

#[test]
fn a_ragged_rectangle_is_a_rectangle() {
    let angle = 20f64.to_radians();
    let found = run(40.0, |x, y| {
        let [u, v] = local(x, y, [20.0, 20.0], angle);
        // Teeth of up to 0.8 m, one per metre of wall.
        let tooth = |t: f64| 0.8 * jitter(t.floor() as i64 as u64, 1);
        (u.abs() < 6.0 + tooth(v) && v.abs() < 4.0 + tooth(u + 50.0)).then_some(5.0)
    });
    let b = one(&found);
    assert_eq!(b.shape, Shape::Rect, "{b:#?}");
    assert_eq!(b.outer.len(), 4);
    assert!((b.area - 96.0).abs() < 12.0, "{}", b.area);
}

#[test]
fn a_shapeless_roof_takes_its_block_direction() {
    let angle = 30f64.to_radians();
    let found = run(50.0, |x, y| {
        let [u, v] = local(x, y, [25.0, 25.0], angle);
        let boxes = [[-11.0, 0.0], [11.0, 0.0], [0.0, 11.0]]
            .iter()
            .any(|c| (u - c[0]).abs() < 5.0 && (v - c[1]).abs() < 3.5);
        (boxes || u.hypot(v) < 4.0).then_some(5.0)
    });
    assert_eq!(found.buildings.len(), 4, "{:#?}", all(&found));
    for b in all(&found) {
        assert_ne!(b.shape, Shape::Free, "{b:#?}");
        for off in off_axis_degrees(b, 30.0) {
            assert!(off.abs() < 8.0, "{off} in {b:#?}");
        }
    }
}

#[test]
fn the_same_points_give_the_same_buildings() {
    let a = run(35.0, courtyard_house);
    let b = run(35.0, courtyard_house);
    assert_eq!(a.buildings, b.buildings);
}

#[test]
fn a_patch_without_points_does_not_hole_a_roof() {
    let mut c = cloud(30.0, |x, y| {
        (within(x, 5.0, 21.0) && within(y, 5.0, 17.0)).then_some(5.0)
    });
    // A dark patch: no point of any kind.
    c.roof
        .retain(|q| !(within(q.p[0].into(), 9.0, 15.0) && within(q.p[1].into(), 8.0, 13.0)));
    let found = find(&c).unwrap();
    let b = one(&found);
    assert!(b.holes.is_empty(), "{b:#?}");
    assert!((b.area - 192.0).abs() < 8.0, "{}", b.area);
}

/// A LAS 1.2 file, point format 2, with GeoKeys for EPSG 32748.
fn write_las(path: &std::path::Path, points: &[([f32; 3], u8)]) {
    const HEADER: usize = 227;
    const KEYS: [u16; 12] = [1, 1, 0, 2, 1024, 0, 1, 1, 3072, 0, 1, 32748];
    let origin: [f64; 3] = [693_386.0, 9_319_096.0, 0.0];
    let data = HEADER + 54 + 2 * KEYS.len();
    let mut out = vec![0u8; HEADER];
    let put = |out: &mut Vec<u8>, at: usize, bytes: &[u8]| {
        out[at..at + bytes.len()].copy_from_slice(bytes);
    };
    put(&mut out, 0, b"LASF");
    put(&mut out, 24, &[1, 2]);
    put(&mut out, 94, &(HEADER as u16).to_le_bytes());
    put(&mut out, 96, &(data as u32).to_le_bytes());
    put(&mut out, 100, &1u32.to_le_bytes());
    put(&mut out, 104, &[2, 26, 0]);
    put(&mut out, 107, &(points.len() as u32).to_le_bytes());
    put(&mut out, 111, &(points.len() as u32).to_le_bytes());
    for (k, start) in origin.into_iter().enumerate() {
        put(&mut out, 131 + 8 * k, &0.001f64.to_le_bytes());
        put(&mut out, 155 + 8 * k, &start.to_le_bytes());
        let v = points.iter().map(|p| start + f64::from(p.0[k]));
        let max = v.clone().fold(f64::MIN, f64::max);
        put(&mut out, 179 + 16 * k, &max.to_le_bytes());
        put(
            &mut out,
            187 + 16 * k,
            &v.fold(f64::MAX, f64::min).to_le_bytes(),
        );
    }
    let mut record = [0u8; 54];
    record[2..17].copy_from_slice(b"LASF_Projection");
    record[18..20].copy_from_slice(&34735u16.to_le_bytes());
    record[20..22].copy_from_slice(&(2 * KEYS.len() as u16).to_le_bytes());
    out.extend(record);
    out.extend(KEYS.iter().flat_map(|v| v.to_le_bytes()));
    for &(p, class) in points {
        for v in p {
            out.extend(((f64::from(v) * 1000.0).round() as i32).to_le_bytes());
        }
        out.extend([0, 0, 9, class, 0, 0, 0, 0]);
        out.extend([0u8, 128, 0, 128, 0, 128]);
    }
    std::fs::write(path, out).unwrap();
}

#[test]
fn segment_writes_the_work_folder_and_drops_old_levels() {
    let dir = std::env::temp_dir().join(format!("wangungis-segment-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let c = cloud(35.0, courtyard_house);
    let points: Vec<([f32; 3], u8)> = (c.roof.iter().map(|q| (q.p, 6)))
        .chain(c.ground.iter().map(|&p| (p, 2)))
        .collect();
    let las = dir.join("a.las");
    write_las(&las, &points);
    let work = dir.join("work");
    let info = segment(&las, &work).unwrap();
    assert_eq!(
        (info.epsg, info.origin),
        (32748, [693_386.0, 9_319_096.0, 0.0])
    );
    assert_eq!(info.buildings, [1]);
    assert_eq!(info.points, c.roof.len() as u64);
    assert_eq!(info.covered, info.points);
    let read: ProjectInfo = read_json(&work.join("project.json")).unwrap();
    assert_eq!(read, info);
    let b: Building = read_json(&work.join("b/1/building.json")).unwrap();
    check_rings(&b);
    assert_eq!(read_points(&work, 1).unwrap().len() as u64, info.points);
    let raster = Raster::open(&work).unwrap();
    let points = read_points(&work, 1).unwrap();
    assert_eq!(
        reshape(&raster, &b, &points, b.shape).unwrap().outer,
        b.outer
    );
    let mut bad = points.clone();
    bad[0].p[2] = f32::NAN;
    assert!(reshape(&raster, &b, &bad, b.shape).is_err());

    std::fs::write(work.join("b/1/lod2.hew"), b"old").unwrap();
    segment(&las, &work).unwrap();
    assert!(!work.join("b/1/lod2.hew").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn turned_boxes_give_simple_outlines(
        angle in 0.0..std::f64::consts::PI,
        hw in 2.0..9.0f64,
        hh in 2.0..9.0f64,
        second in any::<bool>(),
    ) {
        let found = run(40.0, |x, y| {
            let [u, v] = local(x, y, [20.0, 20.0], angle);
            let a = u.abs() < hw && v.abs() < hh;
            // Sometimes a wing, to reach the other shapes.
            let b = second && u > 0.0 && u < hw + 4.0 && v > 0.0 && v < hh + 3.0;
            (a || b).then_some(5.0)
        });
        prop_assert_eq!(found.buildings.len(), 1);
        let (b, points) = &found.buildings[0];
        check_rings(b);
        prop_assert!(b.iou > 0.75, "iou {}", b.iou);
        for shape in [Shape::Rect, Shape::Ortho, Shape::Free] {
            let again = reshape(&found.raster, b, points, shape);
            if let Ok(again) = again {
                check_rings(&again);
            }
        }
    }
}
