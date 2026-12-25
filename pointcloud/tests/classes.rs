//! LAS classes: stored with each point, counted, hidden per cloud, saved.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use las::point::Classification;
use las::point::Format;
use las::{Builder, Color, Point, Writer};
use proptest::prelude::*;
use wangungis_pointcloud::{
    CLASS_COLORS, CloudFile, CloudSet, ColorMode, Progress, SavedClouds, View, class_color,
    import_las,
};
use wangungis_render::Camera;

fn temp_dir(name: &str) -> PathBuf {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path =
        std::env::temp_dir().join(format!("wangungis-class-{name}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&path).unwrap();
    path
}

/// Writes `points` (x, y, z, class) as LAS 1.4 format 7, which keeps classes 0..=255.
fn write_classed(path: &Path, points: &[(f64, f64, f64, u8)]) {
    let mut b = Builder::from((1, 4));
    b.point_format = Format::new(7).unwrap();
    for t in [
        &mut b.transforms.x,
        &mut b.transforms.y,
        &mut b.transforms.z,
    ] {
        t.scale = 0.001;
    }
    let mut w = Writer::from_path(path, b.into_header().unwrap()).unwrap();
    for &(x, y, z, class) in points {
        w.write_point(Point {
            x,
            y,
            z,
            gps_time: Some(0.0),
            color: Some(Color::new(0, 0, 0)),
            classification: Classification::new(class).unwrap(),
            ..Default::default()
        })
        .unwrap();
    }
    w.close().unwrap();
}

/// Imports and returns every (world position, class) in the cache.
fn import_all(dir: &Path, points: &[(f64, f64, f64, u8)]) -> (CloudFile, Vec<([f64; 3], u16)>) {
    let source = dir.join("c.las");
    let cache = dir.join("c.wpc");
    write_classed(&source, points);
    import_las(&source, &cache, None, &Progress::default()).unwrap();
    let mut file = CloudFile::open(&cache).unwrap();
    let chunks = file.info.chunks.clone();
    let mut all = Vec::new();
    for (i, c) in chunks.iter().enumerate() {
        for p in file.read(i, 0, c.count).unwrap() {
            all.push((c.world(&p), p.pos[3]));
        }
    }
    (file, all)
}

fn counts(classes: impl Iterator<Item = u8>) -> BTreeMap<u8, u64> {
    let mut m = BTreeMap::new();
    for c in classes {
        *m.entry(c).or_insert(0) += 1;
    }
    m
}

fn find(all: &[([f64; 3], u16)], x: f64, y: f64) -> u16 {
    all.iter()
        .find(|(w, _)| (w[0] - x).abs() < 0.05 && (w[1] - y).abs() < 0.05)
        .unwrap()
        .1
}

#[test]
fn classes_survive_import_and_are_counted() {
    let dir = temp_dir("import");
    // Spread over many cells so the shuffle has chunks to work on.
    let points: Vec<_> = (0..500_u32)
        .map(|i| {
            let class = [0_u8, 2, 5, 6, 200][i as usize % 5];
            (f64::from(i % 25), f64::from(i / 25), 1.0, class)
        })
        .collect();
    let (file, all) = import_all(&dir, &points);
    assert_eq!(file.info.classes, counts(points.iter().map(|p| p.3)));
    assert_eq!(file.info.classes.values().sum::<u64>(), file.info.points);
    assert_eq!(all.len(), points.len());
    for &(x, y, _, class) in &points {
        assert_eq!(find(&all, x, y), u16::from(class), "at {x},{y}");
    }
}

#[test]
fn an_old_cache_is_rejected() {
    let dir = temp_dir("old");
    import_all(&dir, &[(0.0, 0.0, 0.0, 2), (1.0, 1.0, 1.0, 5)]);
    let cache = dir.join("c.wpc");
    let fresh = std::fs::read(&cache).unwrap();
    assert_eq!(&fresh[..8], b"WPCLOUD3");
    // 1: before reprojection; 2: reprojected, but every class read as 0.
    for old in [b"WPCLOUD1", b"WPCLOUD2"] {
        let mut bytes = fresh.clone();
        bytes[..8].copy_from_slice(old);
        std::fs::write(&cache, bytes).unwrap();
        assert!(
            CloudFile::open(&cache).is_err(),
            "{}",
            String::from_utf8_lossy(old)
        );
    }
}

fn view(eye: [f64; 3], target: [f64; 3]) -> View {
    let cam = Camera {
        eye,
        target,
        up: [0.0, 0.0, 1.0],
        projection: wangungis_render::Projection::Perspective { fovy: 0.8 },
        aspect: 1.5,
        near: 0.5,
        far: 100_000.0,
    };
    View {
        eye,
        view_proj: cam.view_proj_at_eye(),
        parallel: false,
        focal_px: 800.0 / (2.0 * 0.4f64.tan()),
        scale: 1.0,
    }
}

fn settle(set: &mut CloudSet, v: &View) {
    let start = Instant::now();
    loop {
        set.poll();
        set.plan(v);
        set.take_changed(|_| {});
        if !set.busy() {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "reads never ended"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// A set with one cloud: a flat grid of class 2 and, above it, one class 6 point.
fn classed_set(name: &str) -> (CloudSet, u32) {
    let dir = temp_dir(name);
    let mut points: Vec<_> = (0..20)
        .flat_map(|y| (0..20).map(move |x| (f64::from(x), f64::from(y), 0.0, 2_u8)))
        .collect();
    points.push((10.0, 10.0, 5.0, 6));
    let (file, _) = import_all(&dir, &points);
    let mut set = CloudSet::default();
    let id = set.add(file, dir.join("c.las"));
    (set, id)
}

#[test]
fn pick_skips_hidden_classes() {
    let (mut set, id) = classed_set("pick");
    let v = view([10.0, 10.0, 30.0], [10.0, 10.0, 0.0]);
    settle(&mut set, &v);
    let pick = |set: &CloudSet| set.pick([10.0, 10.0, 30.0], [0.0, 0.0, -1.0], 0.02);
    let top = pick(&set).expect("the class 6 point is nearest").1;
    assert!((top[2] - 5.0).abs() < 0.01, "{top:?}");

    set.set_class_visible(id, 6, false);
    let ground = pick(&set).expect("ground under it").1;
    assert!(ground[2].abs() < 0.01, "{ground:?}");

    set.set_class_visible(id, 2, false);
    assert_eq!(pick(&set), None);

    set.set_class_visible(id, 6, true);
    set.set_class_visible(id, 2, true);
    assert!((pick(&set).unwrap().1[2] - 5.0).abs() < 0.01);
}

#[test]
fn draw_chunks_carry_the_mask() {
    let (mut set, id) = classed_set("mask");
    let v = view([10.0, 10.0, 30.0], [10.0, 10.0, 0.0]);
    settle(&mut set, &v);
    assert!(set.draws().iter().all(|d| d.hidden_classes == [0; 8]));
    set.set_class_visible(id, 2, false);
    set.set_class_visible(id, 33, false);
    set.set_class_visible(id, 255, false);
    assert!(!set.class_visible(id, 2));
    assert!(set.class_visible(id, 3));
    set.plan(&v);
    let want = [1 << 2, 1 << 1, 0, 0, 0, 0, 0, 1 << 31];
    assert!(!set.draws().is_empty());
    assert!(set.draws().iter().all(|d| d.hidden_classes == want));
    set.set_class_visible(id, 33, true);
    set.set_class_visible(id, 255, true);
    set.set_class_visible(id, 2, true);
    set.plan(&v);
    assert!(set.draws().iter().all(|d| d.hidden_classes == [0; 8]));
}

#[test]
fn hidden_classes_are_saved() {
    let (mut set, id) = classed_set("saved");
    set.set_class_visible(id, 200, false);
    set.set_class_visible(id, 6, false);
    let saved = set.saved(Path::new(""));
    assert_eq!(saved.clouds[0].hidden_classes, vec![6, 200]);
    let json = serde_json::to_string(&saved).unwrap();
    let round: SavedClouds = serde_json::from_str(&json).unwrap();
    assert_eq!(round, saved);

    let (mut fresh, id2) = classed_set("saved2");
    for &k in &round.clouds[0].hidden_classes {
        fresh.set_class_visible(id2, k, false);
    }
    assert!(!fresh.class_visible(id2, 6));
    assert!(!fresh.class_visible(id2, 200));
    assert!(fresh.class_visible(id2, 2));

    let old = r#"{"frame":[0.0,0.0,0.0],"clouds":[{"path":"a.las","visible":true}],
        "point_size":3.0,"draw_budget":2000000,"snap":true,"slice":null,"slice_on":false}"#;
    let old: SavedClouds = serde_json::from_str(old).unwrap();
    assert!(old.clouds[0].hidden_classes.is_empty());
}

#[test]
fn class_colors_are_told_apart() {
    let gap = |a: [u8; 3], b: [u8; 3]| -> i32 {
        (0..3)
            .map(|k| (i32::from(a[k]) - i32::from(b[k])).pow(2))
            .sum()
    };
    for (i, &a) in CLASS_COLORS.iter().enumerate() {
        // The viewport's clear colour.
        assert!(gap(a, [237, 240, 242]) >= 80 * 80, "class {i} fades out");
        for (j, &b) in CLASS_COLORS.iter().enumerate().skip(i + 1) {
            assert!(gap(a, b) >= 45 * 45, "classes {i} and {j} look alike");
        }
    }
    assert_eq!(class_color(0), CLASS_COLORS[0]);
    assert_eq!(class_color(18), CLASS_COLORS[18]);
    assert_eq!(class_color(19), CLASS_COLORS[19]);
    assert_eq!(class_color(255), CLASS_COLORS[19]);
}

#[test]
fn color_mode_is_saved_and_reaches_the_draw() {
    let (mut set, id) = classed_set("mode");
    let v = view([10.0, 10.0, 30.0], [10.0, 10.0, 0.0]);
    settle(&mut set, &v);
    assert!(set.draws().iter().all(|d| d.color_mode == ColorMode::File));
    set.frame = [0.0, 0.0, 2.0];
    set.set_color_mode(id, ColorMode::Class);
    set.set_offset(id, [0.0, 0.0, 7.0]);
    set.plan(&v);
    assert!(!set.draws().is_empty());
    for d in set.draws() {
        assert_eq!(d.color_mode, ColorMode::Class);
        assert!((d.height[0] + 2.0).abs() < 0.01, "{:?}", d.height);
        assert!((d.height[1] - 3.0).abs() < 0.01, "{:?}", d.height);
    }

    let saved = set.saved(Path::new(""));
    assert_eq!(saved.clouds[0].color_mode, ColorMode::Class);
    let json = serde_json::to_string(&saved).unwrap();
    assert_eq!(serde_json::from_str::<SavedClouds>(&json).unwrap(), saved);

    for unknown in [r#""Intensity""#, "7", "null"] {
        let edited = json.replace(r#""Class""#, unknown);
        assert_ne!(edited, json);
        let read: SavedClouds = serde_json::from_str(&edited).unwrap();
        assert_eq!(read.clouds[0].color_mode, ColorMode::File, "{unknown}");
    }
    let old = r#"{"frame":[0.0,0.0,0.0],"clouds":[{"path":"a.las","visible":true}],
        "point_size":3.0,"draw_budget":2000000,"snap":true,"slice":null,"slice_on":false}"#;
    let old: SavedClouds = serde_json::from_str(old).unwrap();
    assert_eq!(old.clouds[0].color_mode, ColorMode::File);
}

#[test]
fn a_color_mode_is_one_clouds_own_and_uploads_nothing() {
    let (mut set, id) = classed_set("mode-two");
    let dir = temp_dir("mode-two-b");
    let (file, _) = import_all(&dir, &[(8.0, 8.0, 1.0, 2), (12.0, 12.0, 21.0, 6)]);
    let other = set.add(file, dir.join("b.las"));
    let v = view([10.0, 10.0, 60.0], [10.0, 10.0, 0.0]);
    settle(&mut set, &v);
    set.take_changed(|_| {});
    set.set_color_mode(id, ColorMode::Height);
    set.plan(&v);
    set.take_changed(|c| panic!("chunk {} of {} again", c.chunk, c.id));
    let of = |id| set.draws().iter().filter(move |d| d.id == id);
    assert!(of(id).count() > 0 && of(other).count() > 0);
    assert!(of(id).all(|d| d.color_mode == ColorMode::Height));
    for d in of(other) {
        assert_eq!(d.color_mode, ColorMode::File);
        assert!((d.height[1] - d.height[0] - 20.0).abs() < 0.01, "{d:?}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]
    #[test]
    fn no_class_is_lost_or_shifted(
        raw in proptest::collection::vec((0_u16..2000, 0_u16..2000, 0_u16..100, 0_u8..=255), 1..300)
    ) {
        // One point per position, so each can be found again. Class 12 is overlap, which LAS rejects.
        let mut seen = std::collections::HashSet::new();
        let points: Vec<_> = raw
            .iter()
            .filter(|p| p.3 != 12 && seen.insert((p.0, p.1)))
            .map(|p| (f64::from(p.0), f64::from(p.1), f64::from(p.2), p.3))
            .collect();
        prop_assume!(!points.is_empty());
        let dir = temp_dir("prop");
        let (file, all) = import_all(&dir, &points);
        prop_assert_eq!(&file.info.classes, &counts(points.iter().map(|p| p.3)));
        prop_assert_eq!(all.len(), points.len());
        for &(x, y, _, class) in &points {
            prop_assert_eq!(find(&all, x, y), u16::from(class));
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Formats 0 to 5 keep the class in 5 bits, beside the synthetic, key-point and
/// withheld flags: the flags must not leak into the class.
#[test]
fn a_legacy_format_keeps_its_class_and_drops_the_flags() {
    let dir = temp_dir("legacy");
    let source = dir.join("l.las");
    let cache = dir.join("l.wpc");
    let mut b = Builder::from((1, 2));
    b.point_format = Format::new(3).unwrap();
    for t in [
        &mut b.transforms.x,
        &mut b.transforms.y,
        &mut b.transforms.z,
    ] {
        t.scale = 0.001;
    }
    let mut w = Writer::from_path(&source, b.into_header().unwrap()).unwrap();
    for (i, class) in [2_u8, 6, 31].into_iter().enumerate() {
        w.write_point(Point {
            x: i as f64,
            y: 0.0,
            z: 0.0,
            gps_time: Some(0.0),
            color: Some(Color::new(0, 0, 0)),
            classification: Classification::new(class).unwrap(),
            is_synthetic: true,
            is_key_point: true,
            is_withheld: true,
            ..Default::default()
        })
        .unwrap();
    }
    w.close().unwrap();
    import_las(&source, &cache, None, &Progress::default()).unwrap();
    let mut file = CloudFile::open(&cache).unwrap();
    let chunks = file.info.chunks.clone();
    let mut got: Vec<u16> = Vec::new();
    for (i, c) in chunks.iter().enumerate() {
        got.extend(file.read(i, 0, c.count).unwrap().iter().map(|p| p.pos[3]));
    }
    got.sort();
    assert_eq!(got, [2, 6, 31]);
    assert_eq!(file.info.classes, BTreeMap::from([(2, 1), (6, 1), (31, 1)]));
    std::fs::remove_dir_all(&dir).unwrap();
}
