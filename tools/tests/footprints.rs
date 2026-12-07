//! `Scene::add_footprints`: many prisms, one undo step, refusals that leave
//! nothing behind, attributes, save/open, and speed.

use kernel::{AttrTarget, AttrValue, Document, EntityRef, ObjectId};
use proptest::prelude::*;
use std::time::Instant;
use wangungis_scene::project::{Project, TileKey};
use wangungis_scene::{KERNEL_FRAME_BOUND_M, NS, PROJECT_BOUND_M, ProjectOrigin};
use wangungis_tools::{EditError, Prism, Scene};

const UTM49S: ProjectOrigin = ProjectOrigin {
    epsg: 32749,
    origin: [430_000.123, 9_150_000.456, 12.5],
};

fn scene() -> Scene {
    Scene::new(Project::new(Some(UTM49S)).unwrap())
}

fn rect(x: f64, y: f64, w: f64, d: f64) -> Vec<[f64; 2]> {
    vec![[x, y], [x + w, y], [x + w, y + d], [x, y + d]]
}

fn prism(x: f64, y: f64, w: f64, d: f64, h: f64) -> Prism {
    Prism {
        outer: rect(x, y, w, d),
        holes: vec![],
        height: h,
        attrs: vec![
            ("lod".into(), AttrValue::Int(1)),
            ("class".into(), AttrValue::Text("Building".into())),
            ("height_m".into(), AttrValue::Float(h)),
        ],
    }
}

fn objects(p: &Project) -> Vec<(TileKey, ObjectId)> {
    p.tiles
        .iter()
        .flat_map(|(k, d)| d.visible_object_ids().into_iter().map(move |o| (*k, o)))
        .collect()
}

fn assert_healthy(p: &Project) {
    for (key, doc) in &p.tiles {
        let report = doc.health_report(None);
        assert!(report.rows.is_empty(), "tile {key:?} unhealthy: {report:?}");
        assert_eq!(report.solids, doc.visible_object_ids().len());
    }
}

fn attr(doc: &Document, o: ObjectId, key: &str) -> Option<AttrValue> {
    let dict = doc
        .attr_get(&AttrTarget::Entity(EntityRef::Object(o)))
        .ok()??;
    dict.get(NS)?.get(key).cloned()
}

fn sketch_count(p: &Project) -> usize {
    p.tiles.values().map(|d| d.sketch_ids().len()).sum()
}

/// Undo steps the scene can still take.
fn undo_depth(s: &mut Scene) -> usize {
    let mut n = 0;
    while s.can_undo() {
        s.undo().unwrap();
        n += 1;
    }
    n
}

/// A grid of `n` boxes with 20 m pitch over several tiles.
fn grid(n: usize) -> Vec<Prism> {
    let side = (n as f64).sqrt().ceil() as usize;
    (0..n)
        .map(|k| {
            let (i, j) = ((k % side) as f64, (k / side) as f64);
            // Centered on the origin, spreading over about 2.4 km.
            let pitch = (2400.0 / side as f64).max(20.0);
            let half = side as f64 * pitch / 2.0;
            prism(
                i * pitch - half,
                j * pitch - half,
                12.0,
                9.0,
                6.0 + (k % 5) as f64,
            )
        })
        .collect()
}

#[test]
fn many_prisms_across_tiles_are_one_step() {
    let mut s = scene();
    // 3 x 3 tiles worth of buildings.
    let mut prisms = Vec::new();
    for ti in -1..=1 {
        for tj in -1..=1 {
            for k in 0..4 {
                let (x, y) = (
                    ti as f64 * 1000.0 - 100.0 + k as f64 * 40.0,
                    tj as f64 * 1000.0,
                );
                prisms.push(prism(x, y, 20.0, 15.0, 10.0 + k as f64));
            }
        }
    }
    let n = prisms.len();
    let report = s.add_footprints(&prisms).unwrap();
    assert_eq!((report.added, report.failed.len()), (n, 0));
    let after = objects(s.project());
    assert_eq!(after.len(), n);
    assert!(s.project().tiles.len() >= 9);
    assert_healthy(s.project());
    assert_eq!(sketch_count(s.project()), 0, "no stray sketch");
    for (key, o) in &after {
        let doc = &s.project().tiles[key];
        assert_eq!(attr(doc, *o, "lod"), Some(AttrValue::Int(1)));
        assert_eq!(
            attr(doc, *o, "class"),
            Some(AttrValue::Text("Building".into()))
        );
        assert!(matches!(
            attr(doc, *o, "height_m"),
            Some(AttrValue::Float(_))
        ));
    }
    let dirty = s.take_dirty();
    assert!(dirty.len() >= 9);

    let saved = s.project().save();
    // One undo removes everything, one redo brings it back.
    s.undo().unwrap();
    assert_eq!(objects(s.project()).len(), 0);
    assert!(!s.can_undo());
    assert!(s.take_dirty().len() >= 9);
    s.redo().unwrap();
    assert_eq!(objects(s.project()).len(), n);
    assert!(!s.can_redo());
    assert_healthy(s.project());

    // Save and open keep geometry and attributes.
    let back = Project::open(&saved).unwrap();
    assert_eq!(objects(&back).len(), n);
    assert_healthy(&back);
    for (key, o) in objects(&back) {
        assert_eq!(
            attr(&back.tiles[&key], o, "class"),
            Some(AttrValue::Text("Building".into()))
        );
    }
}

#[test]
fn courtyard_is_a_through_hole() {
    let mut s = scene();
    let mut p = prism(0.0, 0.0, 40.0, 30.0, 12.0);
    p.holes = vec![rect(10.0, 8.0, 10.0, 8.0)];
    let report = s.add_footprints(&[p]).unwrap();
    assert_eq!(report.added, 1);
    assert_healthy(s.project());
    let (key, o) = objects(s.project())[0];
    let obj = s.project().tiles[&key].object(o).unwrap();
    // Outer walls 4 + courtyard walls 4 + top + bottom.
    assert_eq!(obj.faces().len(), 10);
    s.undo().unwrap();
    assert!(objects(s.project()).is_empty());
}

#[test]
fn winding_does_not_matter() {
    let mut s = scene();
    let mut cw = prism(0.0, 0.0, 10.0, 10.0, 3.0);
    cw.outer.reverse();
    assert_eq!(s.add_footprints(&[cw]).unwrap().added, 1);
    assert_healthy(s.project());
}

#[test]
fn refused_prisms_leave_nothing_behind() {
    let mut s = scene();
    let bowtie = Prism {
        outer: vec![[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]],
        ..prism(0.0, 0.0, 1.0, 1.0, 5.0)
    };
    let mut crossing = prism(0.0, 0.0, 10.0, 10.0, 5.0);
    crossing.holes = vec![rect(5.0, 5.0, 10.0, 3.0)];
    let mut nan_attr = prism(0.0, 0.0, 10.0, 10.0, 5.0);
    nan_attr
        .attrs
        .push(("bad".into(), AttrValue::Float(f64::NAN)));
    let bad = [
        (
            "zero area",
            Prism {
                outer: vec![[0.0, 0.0], [5.0, 0.0], [10.0, 0.0]],
                ..prism(0.0, 0.0, 1.0, 1.0, 5.0)
            },
        ),
        ("height 0", prism(0.0, 0.0, 10.0, 10.0, 0.0)),
        ("height NaN", prism(0.0, 0.0, 10.0, 10.0, f64::NAN)),
        ("negative height", prism(0.0, 0.0, 10.0, 10.0, -3.0)),
        (
            "NaN point",
            Prism {
                outer: vec![[0.0, 0.0], [f64::NAN, 0.0], [5.0, 5.0]],
                ..prism(0.0, 0.0, 1.0, 1.0, 5.0)
            },
        ),
        (
            "two points",
            Prism {
                outer: vec![[0.0, 0.0], [5.0, 0.0]],
                ..prism(0.0, 0.0, 1.0, 1.0, 5.0)
            },
        ),
        (
            "outside project",
            prism(PROJECT_BOUND_M + 10.0, 0.0, 10.0, 10.0, 5.0),
        ),
        (
            "too tall",
            prism(0.0, 0.0, 10.0, 10.0, PROJECT_BOUND_M + 1.0),
        ),
        ("out of tile", prism(-1700.0, 0.0, 3400.0, 10.0, 5.0)),
        ("bowtie", bowtie),
        ("hole crosses outer", crossing),
        ("NaN attribute", nan_attr),
    ];
    let before = s.project().save();
    let prisms: Vec<Prism> = bad.iter().map(|(_, p)| p.clone()).collect();
    let report = s.add_footprints(&prisms).unwrap();
    assert_eq!(report.added, 0, "{:?}", report.failed);
    assert_eq!(report.failed.len(), bad.len());
    for (k, (idx, _)) in report.failed.iter().enumerate() {
        assert_eq!(*idx, k, "{}", bad[k].0);
    }
    assert!(matches!(report.failed[6].1, EditError::OutOfProject));
    assert!(matches!(report.failed[8].1, EditError::OutOfTile { .. }));
    assert!(!s.can_undo(), "no undo step for nothing added");
    assert!(objects(s.project()).is_empty());
    assert_eq!(sketch_count(s.project()), 0);
    assert_eq!(s.project().save(), before);
    assert!(s.take_dirty().is_empty());

    // Good prisms around the bad ones: only the good ones count, as one step.
    let mut mixed = vec![prism(0.0, 0.0, 10.0, 10.0, 5.0)];
    mixed.extend(prisms.iter().cloned());
    mixed.push(prism(30.0, 0.0, 10.0, 10.0, 5.0));
    let report = s.add_footprints(&mixed).unwrap();
    assert_eq!(report.added, 2);
    assert_eq!(report.failed.len(), bad.len());
    assert_eq!(report.failed[0].0, 1);
    assert_eq!(objects(s.project()).len(), 2);
    assert_healthy(s.project());
    assert_eq!(sketch_count(s.project()), 0);
    assert_eq!(undo_depth(&mut s), 1);
    assert!(objects(s.project()).is_empty());
    assert_eq!(sketch_count(s.project()), 0);
}

#[test]
fn a_new_tile_made_for_a_refused_prism_is_dropped() {
    let mut s = scene();
    let tiles = s.project().tiles.len();
    let report = s
        .add_footprints(&[prism(5000.0, 5000.0, 10.0, 10.0, 0.0)])
        .unwrap();
    assert_eq!(report.added, 0);
    assert_eq!(s.project().tiles.len(), tiles);
    let report = s
        .add_footprints(&[Prism {
            outer: vec![
                [5000.0, 5000.0],
                [5010.0, 5010.0],
                [5010.0, 5000.0],
                [5000.0, 5010.0],
            ],
            ..prism(0.0, 0.0, 1.0, 1.0, 5.0)
        }])
        .unwrap();
    assert_eq!(report.added, 0);
    assert_eq!(s.project().tiles.len(), tiles);
}

#[test]
fn undo_redo_interleave_with_other_edits() {
    let mut s = scene();
    s.add_footprints(&grid(20)).unwrap();
    s.add_footprints(&[prism(300.0, 300.0, 10.0, 10.0, 4.0)])
        .unwrap();
    assert_eq!(objects(s.project()).len(), 21);
    s.undo().unwrap();
    assert_eq!(objects(s.project()).len(), 20);
    // A new edit clears redo.
    s.add_footprints(&[prism(400.0, 300.0, 10.0, 10.0, 4.0)])
        .unwrap();
    assert!(!s.can_redo());
    s.undo().unwrap();
    s.undo().unwrap();
    assert!(objects(s.project()).is_empty());
    s.redo().unwrap();
    assert_eq!(objects(s.project()).len(), 20);
    assert_healthy(s.project());
}

#[test]
fn free_drawing_in_the_tile_is_left_alone() {
    use kernel::{Plane, Point3, Vec3};
    let mut s = scene();
    let ground = Plane::from_point_normal(Point3::ORIGIN, Vec3::new(0.0, 0.0, 1.0)).unwrap();
    let seg =
        |a: [f64; 2], b: [f64; 2]| (Point3::new(a[0], a[1], 0.0), Point3::new(b[0], b[1], 0.0));
    s.draw(None, ground, &[seg([100.0, 100.0], [140.0, 100.0])])
        .unwrap();
    let edges = |s: &Scene| -> usize {
        s.project()
            .tiles
            .values()
            .map(|d| {
                d.sketch_ids()
                    .iter()
                    .filter_map(|i| d.sketch(*i))
                    .map(|k| k.edges().len())
                    .sum::<usize>()
            })
            .sum()
    };
    let drawn = edges(&s);
    // A footprint whose edge crosses the free line.
    let report = s
        .add_footprints(&[
            prism(110.0, 90.0, 10.0, 20.0, 5.0),
            prism(0.0, 0.0, 10.0, 10.0, 5.0),
        ])
        .unwrap();
    assert_eq!(
        (report.added, report.failed.len()),
        (2, 0),
        "{:?}",
        report.failed
    );
    assert_eq!(edges(&s), drawn, "the free line is as it was");
    assert_healthy(s.project());
    s.undo().unwrap();
    assert_eq!(edges(&s), drawn);
    assert!(objects(s.project()).is_empty());
}

fn big_run(n: usize) -> (f64, usize) {
    let mut s = scene();
    let prisms = grid(n);
    let t = Instant::now();
    let report = s.add_footprints(&prisms).unwrap();
    let secs = t.elapsed().as_secs_f64();
    assert_eq!(
        report.failed.len(),
        0,
        "{:?}",
        &report.failed[..report.failed.len().min(3)]
    );
    assert_eq!(report.added, n);
    assert!(s.project().tiles.len() >= 3);
    (secs, s.project().tiles.len())
}

#[test]
fn many_footprints_are_fast_enough() {
    let release = !cfg!(debug_assertions);
    let n = if release { 10_000 } else { 300 };
    let (secs, tiles) = big_run(n);
    eprintln!("{n} footprints over {tiles} tiles in {secs:.2} s");
    if release {
        assert!(secs <= 30.0, "{secs:.1} s for {n}");
    }
}

fn convex(cx: f64, cy: f64, r: f64, k: usize, seed: &[f64]) -> Vec<[f64; 2]> {
    // k points on a circle at sorted angles: convex and CCW.
    let mut a: Vec<f64> = seed[..k]
        .iter()
        .map(|v| v * std::f64::consts::TAU)
        .collect();
    a.sort_by(f64::total_cmp);
    a.iter()
        .map(|t| [cx + r * t.cos(), cy + r * t.sin()])
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn random_footprints_are_healthy_and_undo_restores(
        cells in proptest::collection::vec(
            (-2400.0..2400.0f64, -2400.0..2400.0f64, 5.0..30.0f64, 3.0..12.0f64, any::<bool>(),
             proptest::collection::vec(0.0..1.0f64, 8), 1.0..60.0f64),
            1..12)
    ) {
        let mut s = scene();
        let before = s.project().save();
        let mut prisms = Vec::new();
        for (x, y, r, k, holed, seed, h) in &cells {
            let k = (*k as usize).clamp(3, 8);
            // Keep points apart enough for the kernel: reject near-degenerate fans.
            let outer = convex(*x, *y, *r, k, seed);
            let min_gap = (0..k).map(|i| {
                let (a, b) = (outer[i], outer[(i + 1) % k]);
                (a[0] - b[0]).hypot(a[1] - b[1])
            }).fold(f64::MAX, f64::min);
            prop_assume!(min_gap > 0.5);
            // Three of the four corner positions of a CCW square inside the circle.
            let holes = if *holed { vec![vec![[x - r / 10.0, y - r / 10.0], [x + r / 10.0, y - r / 10.0], [x + r / 10.0, y + r / 10.0], [x - r / 10.0, y + r / 10.0]]] } else { vec![] };
            // A convex polygon inscribed in the circle may not contain the hole;
            // only keep hole cases where the center square fits (>= 4 spread points).
            if *holed {
                let contains = |p: [f64; 2]| (0..k).all(|i| {
                    let (a, b) = (outer[i], outer[(i + 1) % k]);
                    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) > 0.0
                });
                prop_assume!(holes[0].iter().all(|p| contains(*p)));
            }
            prisms.push(Prism { outer, holes, height: *h, attrs: vec![("lod".into(), AttrValue::Int(1))] });
        }
        let report = s.add_footprints(&prisms).unwrap();
        prop_assert_eq!(report.failed.len(), 0, "{:?}", report.failed);
        prop_assert_eq!(report.added, prisms.len());
        prop_assert_eq!(objects(s.project()).len(), prisms.len());
        for (key, doc) in &s.project().tiles {
            let r = doc.health_report(None);
            prop_assert!(r.rows.is_empty(), "{:?} {:?}", key, r);
        }
        prop_assert_eq!(sketch_count(s.project()), 0);
        s.undo().unwrap();
        prop_assert!(objects(s.project()).is_empty());
        prop_assert!(!s.can_undo());
        prop_assert_eq!(s.project().save(), before);
        s.redo().unwrap();
        prop_assert_eq!(objects(s.project()).len(), prisms.len());
    }
}

/// GeoJSON in WGS 84 to solids in a UTM project: read, place, pick a height,
/// extrude, and check the walls stand where the file put them.
#[test]
fn geojson_to_solids_end_to_end() {
    use wangungis_io::footprint::{HeightRule, SkipReason, read_geojson, to_local};
    // Roughly where lon 110.5, lat -7.8 falls in UTM 49S, so the file lands
    // within a few hundred meters of the origin.
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [444_900.0, 9_137_340.0, 0.0],
    };
    let doc = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"name":"A","h":12.5,"levels":4},
       "geometry":{"type":"Polygon","coordinates":[[[110.5,-7.8],[110.5002,-7.8],[110.5002,-7.7998],[110.5,-7.7998],[110.5,-7.8]],
                                                   [[110.5001,-7.7999],[110.5001,-7.79995],[110.50015,-7.79995],[110.50015,-7.7999],[110.5001,-7.7999]]]}},
      {"type":"Feature","properties":{"name":"B"},
       "geometry":{"type":"MultiPolygon","coordinates":[
         [[[110.501,-7.8],[110.5012,-7.8],[110.5012,-7.7998],[110.501,-7.7998],[110.501,-7.8]]],
         [[[110.503,-7.8],[110.5032,-7.8],[110.5032,-7.7998],[110.503,-7.7998],[110.503,-7.8]]]]}},
      {"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[110.5,-7.8]}}
    ]}"#;
    let src = read_geojson(doc.as_bytes()).unwrap();
    let (fps, skipped) = to_local(&src, src.crs.as_ref().unwrap(), &origin);
    assert!(skipped.is_empty());
    assert_eq!(src.skipped, vec![(2, SkipReason::NotPolygon)]);
    assert_eq!(fps.len(), 3);
    let rule = HeightRule::Attr {
        name: "h".into(),
        default: 6.0,
    };
    let prisms: Vec<Prism> = fps
        .iter()
        .map(|f| {
            let (height, defaulted) = f.height(&rule);
            let mut attrs = vec![
                ("lod".to_string(), AttrValue::Int(1)),
                ("class".to_string(), AttrValue::Text("Building".into())),
                ("height_m".to_string(), AttrValue::Float(height)),
                ("height_default".to_string(), AttrValue::Bool(defaulted)),
            ];
            for (k, v) in &f.fields {
                let v = match v {
                    wangungis_io::Field::Text(t) => AttrValue::Text(t.clone()),
                    wangungis_io::Field::Number(n) => AttrValue::Float(*n),
                    wangungis_io::Field::Bool(b) => AttrValue::Bool(*b),
                };
                attrs.push((format!("attr.{k}"), v));
            }
            Prism {
                outer: f.outer.clone(),
                holes: f.holes.clone(),
                height,
                attrs,
            }
        })
        .collect();
    let mut s = scene_at(origin);
    let report = s.add_footprints(&prisms).unwrap();
    assert_eq!(
        (report.added, report.failed.len()),
        (3, 0),
        "{:?}",
        report.failed
    );
    assert_healthy(s.project());
    let all = objects(s.project());
    assert_eq!(all.len(), 3);
    // Heights: A from the attribute, B (both parts) by default.
    let mut tops = Vec::new();
    for (key, id) in &all {
        let doc = &s.project().tiles[key];
        let top = doc
            .object(*id)
            .unwrap()
            .vertices()
            .values()
            .map(|v| v.position.z)
            .fold(f64::MIN, f64::max);
        tops.push(top);
        if let Some(AttrValue::Text(name)) = attr(doc, *id, "attr.name") {
            assert!(name == "A" || name == "B");
        }
    }
    tops.sort_by(f64::total_cmp);
    assert_eq!(tops, vec![6.0, 6.0, 12.5]);
    // XY placement: every solid's bounds (tile center + tile-local) are those of
    // a footprint placed by `to_local`, to 1 mm; and A keeps its courtyard.
    let bounds = |pts: &[[f64; 2]]| {
        pts.iter()
            .fold(([f64::MAX; 2], [f64::MIN; 2]), |(lo, hi), p| {
                (
                    [lo[0].min(p[0]), lo[1].min(p[1])],
                    [hi[0].max(p[0]), hi[1].max(p[1])],
                )
            })
    };
    let mut want: Vec<_> = fps.iter().map(|f| bounds(&f.outer)).collect();
    for (key, id) in &all {
        let c = key.center();
        let obj = s.project().tiles[key].object(*id).unwrap();
        let pts: Vec<[f64; 2]> = obj
            .vertices()
            .values()
            .map(|v| [v.position.x + c[0], v.position.y + c[1]])
            .collect();
        let (lo, hi) = bounds(&pts);
        let at = want
            .iter()
            .position(|(l, h)| {
                (0..2).all(|k| (l[k] - lo[k]).abs() <= 1e-3 && (h[k] - hi[k]).abs() <= 1e-3)
            })
            .unwrap_or_else(|| panic!("no footprint at {lo:?}..{hi:?}"));
        want.remove(at);
        let courtyard =
            attr(&s.project().tiles[key], *id, "attr.name") == Some(AttrValue::Text("A".into()));
        assert_eq!(obj.faces().len(), if courtyard { 10 } else { 6 });
    }
    assert!(want.is_empty());
    let defaulted = all
        .iter()
        .filter(|(k, id)| {
            attr(&s.project().tiles[k], *id, "height_default") == Some(AttrValue::Bool(true))
        })
        .count();
    assert_eq!(defaulted, 2);
    s.undo().unwrap();
    assert!(objects(s.project()).is_empty());
}

fn scene_at(origin: ProjectOrigin) -> Scene {
    Scene::new(Project::new(Some(origin)).unwrap())
}

#[test]
fn a_hole_that_encloses_the_outer_ring_is_refused() {
    let mut s = scene();
    s.add_footprints(&[prism(500.0, 0.0, 10.0, 10.0, 3.0)])
        .unwrap();
    let before = s.project().save();
    let depth = {
        let mut n = 0;
        let mut t = scene();
        t.add_footprints(&[prism(500.0, 0.0, 10.0, 10.0, 3.0)])
            .unwrap();
        while t.can_undo() {
            t.undo().unwrap();
            n += 1;
        }
        n
    };
    let mut p = prism(0.0, 0.0, 10.0, 10.0, 5.0);
    p.holes = vec![rect(-20.0, -20.0, 50.0, 50.0)];
    let report = s.add_footprints(&[p]).unwrap();
    assert_eq!(report.added, 0);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(s.project().save(), before);
    assert_eq!(undo_depth(&mut s), depth);
}

#[test]
fn reach_counts_the_height_too() {
    let mut s = scene();
    let tall = prism(0.0, 0.0, 10.0, 10.0, KERNEL_FRAME_BOUND_M + 1.0);
    // 860 m out and 1,300 m up is 1,559 m from the tile center.
    let high_and_far = prism(490.0, -700.0, 10.0, 1400.0, 1300.0);
    let fine = prism(0.0, 0.0, 10.0, 10.0, 1000.0);
    let report = s.add_footprints(&[tall, high_and_far, fine]).unwrap();
    assert_eq!(report.added, 1);
    assert!(matches!(report.failed[0], (0, EditError::OutOfTile { .. })));
    assert!(matches!(report.failed[1], (1, EditError::OutOfTile { .. })));
}

#[test]
fn refused_batches_keep_the_redo_of_an_earlier_undo() {
    let mut s = scene();
    s.add_footprints(&[prism(0.0, 0.0, 10.0, 10.0, 3.0)])
        .unwrap();
    s.undo().unwrap();
    assert!(s.can_redo());
    // Refused before anything is touched: redo is still the earlier edit.
    let report = s
        .add_footprints(&[prism(0.0, 0.0, 10.0, 10.0, 0.0)])
        .unwrap();
    assert_eq!(report.added, 0);
    assert!(s.can_redo());
    s.redo().unwrap();
    assert_eq!(objects(s.project()).len(), 1);
    // A success replaces redo, as any edit does.
    s.undo().unwrap();
    s.add_footprints(&[prism(50.0, 0.0, 10.0, 10.0, 3.0)])
        .unwrap();
    assert!(!s.can_redo());
}

#[test]
fn batches_and_single_edits_undo_in_order() {
    use kernel::{Plane, Point3, Vec3};
    let mut s = scene();
    let ground = Plane::from_point_normal(Point3::ORIGIN, Vec3::new(0.0, 0.0, 1.0)).unwrap();
    // Two buildings in tile (0, 0), one in tile (1, 0), then a drawn box in
    // (0, 0), then a second batch over both tiles.
    s.add_footprints(&[
        prism(0.0, 0.0, 10.0, 10.0, 3.0),
        prism(100.0, 0.0, 10.0, 10.0, 3.0),
        prism(1000.0, 0.0, 10.0, 10.0, 3.0),
    ])
    .unwrap();
    let p = |x: f64, y: f64| Point3::new(x, y, 0.0);
    let corners = [p(200.0, 0.0), p(210.0, 0.0), p(210.0, 10.0), p(200.0, 10.0)];
    let segs: Vec<_> = (0..4).map(|k| (corners[k], corners[(k + 1) % 4])).collect();
    let drawn = s.draw(None, ground, &segs).unwrap();
    let (key, sk) = (drawn.tile, drawn.sketch.unwrap());
    let region = s.project().tiles[&key].extrudable_regions(sk).unwrap()[0];
    s.extrude(key, sk, region, 4.0).unwrap();
    s.add_footprints(&[
        prism(300.0, 0.0, 10.0, 10.0, 3.0),
        prism(1100.0, 0.0, 10.0, 10.0, 3.0),
    ])
    .unwrap();
    let count = |s: &Scene| objects(s.project()).len();
    assert_eq!(count(&s), 6);
    let mut seen = vec![count(&s)];
    // Batch 2, extrude, draw, batch 1.
    for _ in 0..5 {
        s.undo().unwrap();
        seen.push(count(&s));
    }
    assert_eq!(seen, vec![6, 4, 3, 3, 0, 0]);
    assert!(!s.can_undo());
    let mut forward = vec![];
    for _ in 0..4 {
        s.redo().unwrap();
        forward.push(count(&s));
    }
    assert_eq!(forward, vec![3, 3, 4, 6]);
    assert_healthy(s.project());
    assert!(!s.can_redo());
    // Back through everything once more, now from the top.
    assert_eq!(undo_depth(&mut s), 4);
    assert_eq!(count(&s), 0);
    assert_eq!(sketch_count(s.project()), 0);
}

#[test]
fn refused_inside_an_open_group() {
    let mut s = scene();
    s.add_footprints(&[
        prism(0.0, 0.0, 10.0, 10.0, 3.0),
        prism(50.0, 0.0, 10.0, 10.0, 3.0),
    ])
    .unwrap();
    let key = TileKey::ORIGIN;
    let nodes = s.project().tiles[&key].top_level_nodes();
    s.group(key, &nodes).unwrap();
    let group = s.project().tiles[&key].top_level_nodes()[0];
    s.enter(key, group).unwrap();
    let before = s.project().save();
    let err = s
        .add_footprints(&[prism(100.0, 0.0, 10.0, 10.0, 3.0)])
        .unwrap_err();
    assert_eq!(err, EditError::OutOfScope);
    assert_eq!(s.project().save(), before);
    s.leave().unwrap();
    assert_eq!(
        s.add_footprints(&[prism(100.0, 0.0, 10.0, 10.0, 3.0)])
            .unwrap()
            .added,
        1
    );
}
