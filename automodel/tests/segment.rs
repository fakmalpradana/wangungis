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

// ---------------------------------------------------------------- footprints

mod footprints {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use proptest::prelude::*;
    use serde_json::{Value, json};
    use wangungis_automodel::LevelReport;
    use wangungis_automodel::assemble::{Summary, assemble};
    use wangungis_automodel::footprints::segment_footprints;
    use wangungis_automodel::model::{Options, level};
    use wangungis_scene::ProjectOrigin;

    use super::*;

    const ORIGIN: [f64; 2] = [693_386.0, 9_319_096.0];
    type Ring = Vec<[f64; 2]>;
    /// Polygons (outer, then holes) of one feature, local meters.
    type Feature = Vec<Vec<Ring>>;

    /// A folder with `a.las`, `f.geojson` and the work folder; removed at the end.
    struct Case {
        dir: PathBuf,
        info: ProjectInfo,
    }

    impl Case {
        fn work(&self) -> PathBuf {
            self.dir.join("work")
        }

        fn building(&self, id: u32) -> Building {
            read_json(&self.work().join(format!("b/{id}/building.json"))).unwrap()
        }

        fn levels(&self, id: u32) -> [LevelReport; 3] {
            [1, 2, 3].map(|lod| level(&self.work(), id, lod, &Options::default()).unwrap())
        }

        fn assemble(&self) -> (Summary, Value, Value) {
            let out = self.dir.join("out");
            let sum = assemble(&self.work(), &out).unwrap();
            let read = |end: &str| read_json(&self.dir.join(format!("out{end}"))).unwrap();
            (sum, read(".city.json"), read(".lod0.geojson"))
        }
    }

    impl Drop for Case {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// Ground over 40 x 40 m, the given roof points, and a footprint file.
    fn case(features: &[Feature], roof: &[[f64; 3]]) -> Case {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wg-footprints-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let points: Vec<([f32; 3], u8)> = cloud(40.0, |_, _| None)
            .ground
            .iter()
            .map(|&p| (p, 2))
            .chain(roof.iter().map(|p| (p.map(|v| v as f32), 6)))
            .collect();
        write_las(&dir.join("a.las"), &points);
        let world = |r: &Ring| {
            r.iter()
                .chain(r.first())
                .map(|p| [p[0] + ORIGIN[0], p[1] + ORIGIN[1]])
                .collect::<Vec<_>>()
        };
        let list: Vec<Value> = features
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let polys: Vec<Vec<_>> = f.iter().map(|p| p.iter().map(world).collect()).collect();
                let geometry = if polys.len() == 1 {
                    json!({"type": "Polygon", "coordinates": polys[0]})
                } else {
                    json!({"type": "MultiPolygon", "coordinates": polys})
                };
                json!({"type": "Feature", "geometry": geometry,
                    "properties": {"name": format!("f{i}"), "n": i, "ok": true, "source": "x"}})
            })
            .collect();
        let all = json!({"type": "FeatureCollection",
            "crs": {"type": "name", "properties": {"name": "urn:ogc:def:crs:EPSG::32748"}},
            "features": list});
        std::fs::write(dir.join("f.geojson"), all.to_string()).unwrap();
        let info = segment_footprints(
            &dir.join("a.las"),
            &dir.join("work"),
            &dir.join("f.geojson"),
        )
        .unwrap();
        Case { dir, info }
    }

    fn rect(x: f64, y: f64, w: f64, d: f64) -> Ring {
        vec![[x, y], [x + w, y], [x + w, y + d], [x, y + d]]
    }

    fn solo(ring: Ring) -> Feature {
        vec![vec![ring]]
    }

    /// Roof points every 0.25 m over the box, at `z`.
    fn roof(x: f64, y: f64, w: f64, d: f64, z: f64) -> Vec<[f64; 3]> {
        let (nx, ny) = ((w / SPACING) as usize, (d / SPACING) as usize);
        (0..nx * ny)
            .map(|i| {
                [
                    x + ((i % nx) as f64 + 0.5) * SPACING,
                    y + ((i / nx) as f64 + 0.5) * SPACING,
                    z,
                ]
            })
            .collect()
    }

    /// The first `n` cell centres of the 10 x 10 m square at (10, 10).
    fn cells(n: usize) -> Vec<[f64; 3]> {
        (0..n)
            .map(|i| {
                [
                    10.25 + (i % 20) as f64 * 0.5,
                    10.25 + (i / 20) as f64 * 0.5,
                    4.0,
                ]
            })
            .collect()
    }

    fn area(ring: &[[f64; 2]]) -> f64 {
        (0..ring.len())
            .map(|k| {
                let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
                let o = ring[0];
                0.5 * ((a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]))
            })
            .sum()
    }

    /// Every face of one building by level: rings of local points.
    fn faces(city: &Value, id: u32) -> BTreeMap<String, Vec<Vec<Vec<[f64; 3]>>>> {
        let t = &city["transform"];
        let vertex = |i: &Value| -> [f64; 3] {
            let v = &city["vertices"][i.as_u64().unwrap() as usize];
            let origin = [ORIGIN[0], ORIGIN[1], 0.0];
            std::array::from_fn(|k| {
                v[k].as_f64().unwrap() * t["scale"][k].as_f64().unwrap()
                    + t["translate"][k].as_f64().unwrap()
                    - origin[k]
            })
        };
        city["CityObjects"][format!("b{id}")]["geometry"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| {
                let list = if g["type"] == "Solid" {
                    &g["boundaries"][0]
                } else {
                    &g["boundaries"]
                };
                let faces = list
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| {
                        let rings = f.as_array().unwrap().iter();
                        rings
                            .map(|r| r.as_array().unwrap().iter().map(vertex).collect())
                            .collect()
                    })
                    .collect();
                (g["lod"].as_str().unwrap().to_string(), faces)
            })
            .collect()
    }

    /// Area of the faces lying flat at the bottom of one level.
    fn ground_area(faces: &[Vec<Vec<[f64; 3]>>]) -> f64 {
        let all = faces.iter().flatten().flatten();
        let low = all.map(|p| p[2]).fold(f64::INFINITY, f64::min);
        faces
            .iter()
            .filter(|f| f.iter().flatten().all(|p| (p[2] - low).abs() < 1e-3))
            .map(|f| {
                let flat = |r: &Vec<[f64; 3]>| r.iter().map(|p| [p[0], p[1]]).collect::<Ring>();
                f.iter().map(|r| area(&flat(r))).sum::<f64>().abs()
            })
            .sum()
    }

    fn assert_ground(city: &Value, b: &Building) {
        let found = faces(city, b.id);
        assert_eq!(found.keys().collect::<Vec<_>>()[0], "0");
        let want = area(&b.outer) + b.holes.iter().map(|h| area(h)).sum::<f64>();
        for (lod, f) in &found {
            let got = ground_area(f);
            assert!((got - want).abs() < 0.05, "lod {lod}: {got} vs {want}");
        }
    }

    #[test]
    fn a_footprint_needs_ten_points_in_a_tenth_of_its_cells() {
        // 36 cells: the share is met by far, so the count decides.
        for (n, reason) in [(0, Some("no points")), (9, Some("few points")), (10, None)] {
            let mut points = roof(30.0, 30.0, 1.0, 1.0, 4.0);
            points.extend((0..n).map(|i| {
                [
                    10.25 + (i % 6) as f64 * 0.5,
                    10.25 + (i / 6) as f64 * 0.5,
                    4.0,
                ]
            }));
            let c = case(&[solo(rect(10.0, 10.0, 3.0, 3.0))], &points);
            match reason {
                Some(r) => {
                    assert!(c.info.buildings.is_empty());
                    let s = &c.info.skipped[0];
                    assert_eq!((s.id, s.reason.as_str(), s.points), (1, r, n as u64));
                }
                None => assert_eq!(c.info.buildings, [1]),
            }
        }
        // 400 cells: 39 are under a tenth, 40 are a tenth.
        let c = case(&[solo(rect(10.0, 10.0, 10.0, 10.0))], &cells(39));
        assert!(c.info.buildings.is_empty());
        assert!((c.info.skipped[0].cover - 39.0 / 400.0).abs() < 1e-9);
        let c = case(&[solo(rect(10.0, 10.0, 10.0, 10.0))], &cells(40));
        assert_eq!(c.info.buildings, [1]);
        assert_eq!((c.info.covered, c.info.points), (40, 40));
        let b = c.building(1);
        assert!(b.footprint && (b.iou - 0.1).abs() < 1e-9);
        let two = c.levels(1)[1].clone();
        assert!(two.flags.contains(&"partial".to_string()), "{two:?}");
    }

    #[test]
    fn the_outline_is_the_files_and_stays_so() {
        let odd = vec![
            [8.123, 9.456],
            [19.789, 10.001],
            [18.334, 17.77],
            [13.5, 15.2],
            [7.9, 16.05],
        ];
        let c = case(&[solo(odd.clone())], &roof(7.0, 9.0, 13.0, 9.0, 4.5));
        let text = std::fs::read(c.dir.join("f.geojson")).unwrap();
        let source = wangungis_io::read_geojson(&text).unwrap();
        let (local, _) = wangungis_io::to_local(
            &source,
            source.crs.as_ref().unwrap(),
            &ProjectOrigin {
                epsg: 32748,
                origin: [ORIGIN[0], ORIGIN[1], 0.0],
            },
        );
        let b = c.building(1);
        assert_eq!(b.outer, local[0].outer);
        for r in c.levels(1) {
            assert!(r.problems.is_empty(), "{r:?}");
        }
        assert_eq!(c.building(1).outer, local[0].outer);
        let (sum, city, lod0) = c.assemble();
        assert_eq!((sum.footprints, sum.unusable, sum.count), (1, 0, 1));
        assert_ground(&city, &b);
        let ground = &faces(&city, 1)["0"];
        for p in &odd {
            assert!(
                ground[0][0]
                    .iter()
                    .any(|q| (q[0] - p[0]).hypot(q[1] - p[1]) < 1e-3),
                "{p:?} is not in {ground:?}"
            );
        }
        let attrs = &city["CityObjects"]["b1"]["attributes"];
        assert_eq!(attrs["source"], "footprint");
        assert_eq!(
            (&attrs["ref"], &attrs["name"], &attrs["n"]),
            (&"a-1".into(), &"f0".into(), &0.into())
        );
        let f = &lod0["features"][0];
        assert_eq!(f["properties"]["status"], "modelled");
        assert_eq!(f["properties"]["lod0_id"], 1);
        assert_eq!(f["geometry"]["coordinates"][0].as_array().unwrap().len(), 6);
        let layers: Value = read_json(&c.dir.join("out.hew.footprints.json")).unwrap();
        assert_eq!(layers["layers"][0]["path"], "out.lod0.geojson");
        assert_eq!(layers["layers"][0]["epsg"], 32748);
    }

    #[test]
    fn a_shared_wall_gets_no_opening_and_no_part_crosses_it() {
        let c = case(
            &[
                solo(rect(8.0, 10.0, 8.0, 7.0)),
                solo(rect(16.0, 10.0, 8.0, 7.0)),
            ],
            &roof(8.0, 10.0, 16.0, 7.0, 4.0),
        );
        for id in [1, 2] {
            let [.., three] = c.levels(id);
            assert!(three.windows > 0 && three.problems.is_empty(), "{three:?}");
        }
        let (sum, city, _) = c.assemble();
        assert!(sum.problems.is_empty() && sum.cityjson_skipped == 0);
        for id in [1, 2] {
            let g = &city["CityObjects"][format!("b{id}")]["geometry"];
            let lod3 = g
                .as_array()
                .unwrap()
                .iter()
                .find(|g| g["lod"] == "3")
                .unwrap();
            let kinds = &lod3["semantics"]["surfaces"];
            for (i, f) in faces(&city, id)["3"].iter().enumerate() {
                let k = lod3["semantics"]["values"][0][i].as_u64().unwrap() as usize;
                let kind = kinds[k]["type"].as_str().unwrap();
                let on_it = f[0].iter().all(|p| (p[0] - 16.0).abs() < 0.3);
                assert!(!on_it || kind == "WallSurface", "{kind} on the shared wall");
            }
        }
        for (name, o) in city["CityObjects"].as_object().unwrap() {
            let id: u32 = o["parents"][0]
                .as_str()
                .unwrap_or(name)
                .trim_start_matches('b')
                .split('-')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            let (lo, hi) = if id == 1 { (8.0, 16.0) } else { (16.0, 24.0) };
            let t = &city["transform"];
            for g in o["geometry"].as_array().unwrap() {
                let mut todo = vec![&g["boundaries"]];
                while let Some(v) = todo.pop() {
                    match v.as_array() {
                        Some(a) => todo.extend(a),
                        None => {
                            let p = &city["vertices"][v.as_u64().unwrap() as usize];
                            let x = p[0].as_f64().unwrap() * t["scale"][0].as_f64().unwrap()
                                + t["translate"][0].as_f64().unwrap()
                                - ORIGIN[0];
                            assert!(x > lo - 0.002 && x < hi + 0.002, "{name}: {x}");
                        }
                    }
                }
            }
        }
        // Closed to openings, and no window or door lies on it.
        for id in [1, 2] {
            let b = c.building(id);
            let n = b.outer.len();
            let shared = (0..n)
                .find(|&k| b.outer[k][0] == 16.0 && b.outer[(k + 1) % n][0] == 16.0)
                .unwrap();
            assert_eq!(b.sides[shared].open, 0.0, "{b:?}");
        }
    }

    #[test]
    fn a_footprint_is_neither_dropped_nor_reshaped() {
        let c = case(
            &[solo(rect(10.0, 10.0, 8.0, 7.0))],
            &roof(10.0, 10.0, 8.0, 7.0, 4.0),
        );
        let b = c.building(1);
        let raster = Raster::open(&c.work()).unwrap();
        let points = read_points(&c.work(), 1).unwrap();
        let e = reshape(&raster, &b, &points, Shape::Rect).unwrap_err();
        assert!(e.to_string().contains("always modelled"), "{e}");
        let run = Command::new(env!("CARGO_BIN_EXE_wangungis-automodel"))
            .arg("drop")
            .arg(c.work())
            .args(["1", "a", "tree"])
            .output()
            .unwrap();
        assert!(!run.status.success());
        assert!(String::from_utf8_lossy(&run.stderr).contains("always modelled"));
        assert_eq!(c.building(1), b);
    }

    #[test]
    fn holes_multipolygons_and_footprints_beyond_the_cloud_are_modelled() {
        let mut hole = rect(6.0, 6.0, 4.0, 4.0);
        hole.reverse();
        let features = [
            vec![vec![rect(3.0, 3.0, 10.0, 10.0), hole]],
            vec![
                vec![rect(20.0, 5.0, 6.0, 6.0)],
                vec![rect(30.0, 5.0, 6.0, 6.0)],
            ],
            // Half of it is outside the cloud, west of its zero.
            solo(rect(-6.0, 20.0, 10.0, 8.0)),
            solo(rect(500.0, 500.0, 10.0, 8.0)),
        ];
        let mut points = roof(3.0, 3.0, 10.0, 10.0, 4.0);
        points.retain(|p| !(6.0..10.0).contains(&p[0]) || !(6.0..10.0).contains(&p[1]));
        for (x, y, w, d) in [
            (20.0, 5.0, 6.0, 6.0),
            (30.0, 5.0, 6.0, 6.0),
            (0.0, 20.0, 4.0, 8.0),
        ] {
            points.extend(roof(x, y, w, d, 4.0));
        }
        let c = case(&features, &points);
        assert_eq!(c.info.buildings, [1, 2, 3, 4]);
        assert_eq!(c.info.skipped.len(), 1);
        assert_eq!((c.info.skipped[0].id, c.info.skipped[0].points), (5, 0));
        assert_eq!(c.building(2).fields, c.building(3).fields);
        assert!((c.building(4).iou - 0.4).abs() < 0.02);
        for &id in &c.info.buildings {
            for r in c.levels(id) {
                assert!(r.problems.is_empty(), "{r:?}");
            }
        }
        let (sum, city, lod0) = c.assemble();
        assert_eq!((sum.footprints, sum.skipped["no points"]), (5, 1));
        for &id in &c.info.buildings {
            assert_ground(&city, &c.building(id));
        }
        let features = lod0["features"].as_array().unwrap();
        assert_eq!(features.len(), 5);
        assert_eq!(
            features[0]["geometry"]["coordinates"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(features[4]["properties"]["reason"], "no points");
    }

    #[test]
    fn a_roof_at_the_ground_is_low_and_still_has_three_levels() {
        let c = case(
            &[solo(rect(10.0, 10.0, 8.0, 7.0))],
            &roof(10.0, 10.0, 8.0, 7.0, 0.3),
        );
        for r in c.levels(1) {
            assert!(r.problems.is_empty() && r.height >= 1.9, "{r:?}");
            assert!(r.flags.contains(&"low".to_string()), "{r:?}");
        }
    }

    #[test]
    fn files_without_the_footprint_fields_load() {
        let b: Building = serde_json::from_value(json!({
            "id": 1, "shape": "free", "outer": [], "holes": [], "sides": [], "ground": 0.0,
            "roof_mid": 0.0, "roof_top": 0.0, "area": 0.0, "iou": 0.0, "density": 0.0,
            "dropped": null
        }))
        .unwrap();
        assert!(!b.footprint && b.fields.is_empty());
        let p: ProjectInfo = serde_json::from_value(json!({
            "las": "a.las", "epsg": 32748, "origin": [0.0, 0.0, 0.0], "buildings": [],
            "points": 0, "covered": 0, "seconds": 0.0
        }))
        .unwrap();
        assert!(p.footprints.is_none() && p.skipped.is_empty() && p.unusable == 0);
    }

    #[test]
    fn a_neighbour_the_raster_cannot_show_still_shuts_the_side() {
        // One 0.2 m wide between two cell centres, and one beyond the cloud.
        let features = [
            solo(rect(10.0, 10.0, 8.0, 7.0)),
            solo(rect(18.3, 10.0, 0.2, 7.0)),
            solo(rect(40.0, 10.0, 3.0, 7.0)),
            solo(rect(32.0, 10.0, 7.5, 7.0)),
        ];
        let mut points = roof(10.0, 10.0, 8.0, 7.0, 4.0);
        points.extend(roof(32.0, 10.0, 7.5, 7.0, 4.0));
        let c = case(&features, &points);
        let facing = |id: u32, x: f64| {
            let b = c.building(id);
            let n = b.outer.len();
            let k = (0..n)
                .find(|&k| b.outer[k][0] == x && b.outer[(k + 1) % n][0] == x)
                .unwrap();
            (k, b.sides[k].open)
        };
        let (east, open) = facing(1, 18.0);
        assert_eq!(open, 0.0);
        assert_eq!(facing(1, 10.0).1, 1.0);
        assert_eq!(facing(4, 39.5).1, 0.0);
        let options = Options {
            door_side: Some(east),
            ..Options::default()
        };
        let e = level(&c.work(), 1, 3, &options).unwrap_err();
        assert!(e.to_string().contains(&format!("door side {east}")), "{e}");
    }

    #[test]
    fn a_footprint_without_a_cell_centre_is_covered_by_its_area() {
        // 10 x 0.2 m between two rows of centres: 8 cells by area.
        let strip = solo(rect(10.0, 10.3, 10.0, 0.2));
        let points: Vec<[f64; 3]> = (0..12)
            .map(|i| [10.02 + f64::from(i) * 0.08, 10.4, 4.0])
            .collect();
        let c = case(&[strip], &points);
        assert_eq!(c.info.buildings, [1]);
        assert!(
            (c.building(1).iou - 0.25).abs() < 1e-6,
            "{}",
            c.building(1).iou
        );
    }

    #[test]
    fn a_collapsed_footprint_is_unusable_and_keeps_its_number() {
        let needle = vec![[2.0, 2.0], [12.0, 2.0], [12.0, 2.006]];
        let c = case(
            &[solo(needle), solo(rect(10.0, 10.0, 8.0, 7.0))],
            &roof(10.0, 10.0, 8.0, 7.0, 4.0),
        );
        assert_eq!(c.info.buildings, [2]);
        assert!(
            c.info.skipped.is_empty() && c.info.unusable == 1,
            "{:?}",
            c.info
        );
    }

    #[test]
    fn a_first_roof_without_walls_gives_way_to_another_kind() {
        // A gable from 0.4 m to 7 m: its eave is too near the ground.
        let mut points = roof(10.0, 10.0, 8.0, 7.0, 0.0);
        for p in &mut points {
            p[2] = 0.4 + 6.6 * (1.0 - ((p[1] - 13.5) / 3.5).abs());
        }
        let c = case(&[solo(rect(10.0, 10.0, 8.0, 7.0))], &points);
        let two = level(&c.work(), 1, 2, &Options::default()).unwrap();
        assert!(!two.flags.contains(&"roof_fallback".to_string()), "{two:?}");
        assert!(two.rmse.is_some() && two.problems.is_empty(), "{two:?}");
    }

    #[test]
    fn only_a_building_in_the_project_is_marked_modelled() {
        let mut points = roof(5.0, 10.0, 6.0, 6.0, 4.0);
        points.extend(roof(20.0, 10.0, 6.0, 6.0, 4.0));
        let c = case(
            &[
                solo(rect(5.0, 10.0, 6.0, 6.0)),
                solo(rect(20.0, 10.0, 6.0, 6.0)),
            ],
            &points,
        );
        level(&c.work(), 1, 1, &Options::default()).unwrap();
        let (sum, _, lod0) = c.assemble();
        assert_eq!(sum.unmodelled, [2]);
        let status = |i: usize| lod0["features"][i]["properties"]["status"].clone();
        assert_eq!(
            (status(0), status(1)),
            ("modelled".into(), "unmodelled".into())
        );
    }

    #[test]
    fn a_missing_or_empty_footprint_file_is_an_error() {
        let c = case(
            &[solo(rect(10.0, 10.0, 8.0, 7.0))],
            &roof(10.0, 10.0, 8.0, 7.0, 4.0),
        );
        let (las, work) = (c.dir.join("a.las"), c.work());
        assert!(segment_footprints(&las, &work, Path::new("/nonexistent.geojson")).is_err());
        let empty = c.dir.join("e.geojson");
        std::fs::write(&empty, r#"{"type": "FeatureCollection", "features": []}"#).unwrap();
        assert!(segment_footprints(&las, &work, &empty).is_err());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(16))]

        /// Any simple polygon that is accepted has all three levels, clean, on
        /// its own ground outline.
        #[test]
        fn any_accepted_footprint_has_three_levels(
            radii in prop::collection::vec(2.5f64..9.0, 3..10),
            turn in 0.0f64..1.0,
            height in 0.5f64..9.0,
        ) {
            let n = radii.len();
            let ring: Ring = radii
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let a = (i as f64 + turn) / n as f64 * std::f64::consts::TAU;
                    let mm = |v: f64| (v * 1000.0).round() / 1000.0;
                    [mm(20.0 + r * a.cos()), mm(20.0 + r * a.sin())]
                })
                .collect();
            let c = case(&[solo(ring)], &roof(10.0, 10.0, 20.0, 20.0, height));
            prop_assume!(!c.info.buildings.is_empty());
            for r in c.levels(1) {
                prop_assert!(r.problems.is_empty(), "{:?}", r);
            }
            let (sum, city, _) = c.assemble();
            prop_assert!(sum.problems.is_empty() && sum.cityjson_skipped == 0);
            assert_ground(&city, &c.building(1));
        }
    }
}

/// Runs the built tool with an empty home folder; gives the exit code and both outputs.
fn tool(home: &std::path::Path, args: &[&str]) -> (Option<i32>, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_wangungis-automodel"))
        .args(args)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .output()
        .unwrap();
    let text = [out.stdout, out.stderr].concat();
    (
        out.status.code(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

/// The small example of `docs/user/automodel.md`. A build with account settings
/// must stop at the sign-in instead.
#[test]
fn the_built_tool_makes_a_small_house_or_asks_to_sign_in() {
    let dir = std::env::temp_dir().join(format!("wangungis-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let (code, text) = tool(&home, &["--version"]);
    assert_eq!(code, Some(0));
    assert_eq!(
        text.trim(),
        concat!("wangungis-automodel ", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(tool(&home, &["-V"]).1, text);
    let (code, text) = tool(&home, &["--help"]);
    assert_eq!(code, Some(0));
    assert!(text.contains("signed-in WangunGIS"), "{text}");

    let c = cloud(30.0, |x, y| {
        (within(x, 8.0, 16.0) && within(y, 8.0, 20.0)).then(|| gable(x, 8.0, 8.0, 2.0))
    });
    let points: Vec<([f32; 3], u8)> = (c.roof.iter().map(|q| (q.p, 6)))
        .chain(c.ground.iter().map(|&p| (p, 2)))
        .collect();
    let las = dir.join("house.las");
    write_las(&las, &points);
    let (work, out) = (dir.join("work"), dir.join("house"));
    let (las, work_arg, out_arg) = (
        las.to_str().unwrap(),
        work.to_str().unwrap(),
        out.to_str().unwrap(),
    );
    let segment = ["segment", las, work_arg];
    if wangungis_account::Config::from_build().is_some() {
        let (code, text) = tool(&home, &segment);
        assert_eq!(code, Some(1), "{text}");
        assert!(text.contains("open WangunGIS and sign in"), "{text}");
        assert!(!work.exists());
    } else {
        for args in [
            &segment[..],
            &["lod", "1", work_arg, "all"],
            &["lod", "2", work_arg, "all"],
            &["lod", "3", work_arg, "all"],
            &["assemble", work_arg, out_arg],
        ] {
            let (code, text) = tool(&home, args);
            assert_eq!(code, Some(0), "{args:?}: {text}");
        }
        for ext in ["hew", "city.json"] {
            assert!(out.with_extension(ext).is_file(), "{ext}");
        }
        // The tool's own check of the saved project.
        let summary: serde_json::Value = read_json(&out.with_extension("summary.json")).unwrap();
        assert_eq!(summary["count"], 1, "{summary}");
        assert!(summary["windows"].as_u64() > Some(0), "{summary}");
        assert_eq!(summary["problems"], serde_json::json!([]), "{summary}");
    }
    // Neither kind of build creates the user folder.
    assert!(!home.join(".wangungis").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}
