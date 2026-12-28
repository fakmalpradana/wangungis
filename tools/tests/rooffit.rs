//! A roof fitted to points, through `Scene` (#72).

use inference::PickRay;
use kernel::{NodeId, ObjectId, Point3, Transform, Vec3};
use wangungis_lod::roof_solid_polygon;
use wangungis_pointcloud::{CloudFile, CloudSet, Progress};
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::{Project, TileKey};
use wangungis_tools::tool::{Input, Tool};
use wangungis_tools::{
    EditError, FacadeSpec, OpeningKind, OpeningSpec, Prism, RoofFit, RoofKind, Scene,
};

const ORIGIN: [f64; 3] = [430_000.123, 9_150_000.456, 0.0];
/// How close the fitted heights must be (m).
const FIT: f64 = 0.05;

type Rings = Vec<Vec<[f64; 2]>>;

fn scene() -> Scene {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: ORIGIN,
    };
    Scene::new(Project::new(Some(origin)).unwrap())
}

/// Project-local rings: a 12 x 8 m rectangle turned by 30 degrees.
fn turned() -> Vec<[f64; 2]> {
    let (s, c) = 30_f64.to_radians().sin_cos();
    [[0.0, 0.0], [12.0, 0.0], [12.0, 8.0], [0.0, 8.0]]
        .iter()
        .map(|p| [20.0 + c * p[0] - s * p[1], 30.0 + s * p[0] + c * p[1]])
        .collect()
}

fn l_shape() -> Vec<[f64; 2]> {
    [
        [0.0, 0.0],
        [14.0, 0.0],
        [14.0, 6.0],
        [6.0, 6.0],
        [6.0, 12.0],
        [0.0, 12.0],
    ]
    .iter()
    .map(|p| [40.0 + p[0], 50.0 + p[1]])
    .collect()
}

fn prism(outer: &[[f64; 2]], height: f64) -> (Scene, TileKey, ObjectId) {
    let mut s = scene();
    let report = s
        .add_footprints(&[Prism {
            outer: outer.to_vec(),
            holes: vec![],
            height,
            attrs: vec![],
        }])
        .unwrap();
    assert_eq!(report.added, 1);
    let (key, o) = solid(&s);
    (s, key, o)
}

fn spec() -> FacadeSpec {
    FacadeSpec {
        floor_height: 3.0,
        window: OpeningSpec::new(OpeningKind::Window),
        gap: 1.2,
        margin: 0.8,
        door: None,
    }
}

/// Windows on every wall.
fn facade(s: &mut Scene, key: TileKey, o: ObjectId) {
    let wall = s.project().tiles[&key]
        .object(o)
        .unwrap()
        .faces()
        .iter()
        .find(|(_, f)| f.plane.normal().z.abs() < 0.5)
        .unwrap()
        .0;
    s.add_facade(key, o, wall, &spec(), true).unwrap();
}

fn solid(s: &Scene) -> (TileKey, ObjectId) {
    let all: Vec<_> = s
        .project()
        .tiles
        .iter()
        .flat_map(|(k, d)| d.visible_object_ids().into_iter().map(move |o| (*k, o)))
        .collect();
    assert_eq!(all.len(), 1, "{all:?}");
    all[0]
}

/// Every face as its sorted corner positions, to compare two solids exactly.
fn shape(s: &Scene) -> Vec<Vec<[u64; 3]>> {
    let (key, o) = solid(s);
    let object = s.project().tiles[&key].object(o).unwrap();
    let mut faces: Vec<Vec<[u64; 3]>> = object
        .faces()
        .values()
        .map(|f| {
            let mut ring: Vec<[u64; 3]> = object
                .loop_positions(f.outer_loop)
                .map(|p| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()])
                .collect();
            ring.sort_unstable();
            ring
        })
        .collect();
    faces.sort();
    faces
}

fn z_range(s: &Scene) -> (f64, f64) {
    shape(s)
        .into_iter()
        .flatten()
        .map(|p| f64::from_bits(p[2]))
        .fold((f64::MAX, f64::MIN), |(a, b), z| (a.min(z), b.max(z)))
}

/// A repeatable number in 0..1.
fn noise(i: usize, salt: u64) -> f64 {
    let mut x = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ salt.wrapping_mul(0xBF58_476D);
    x ^= x >> 31;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 29;
    (x % 1_000_000) as f64 / 1e6
}

/// Points 0.4 m apart on the roof faces of the solid `lod` builds, project-local.
fn roof_points(ring: &[[f64; 2]], eave: f64, kind: RoofKind, ridge: f64) -> Vec<[f64; 3]> {
    let rings: Rings = vec![ring.to_vec()];
    let roof = roof_solid_polygon(&rings, 0.0, eave, kind, ridge, 0.0).unwrap();
    let inside = |poly: &[[f64; 3]], x: f64, y: f64| {
        (0..poly.len())
            .filter(|&k| {
                let (a, b) = (poly[k], poly[(k + 1) % poly.len()]);
                (a[1] > y) != (b[1] > y) && a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) > x
            })
            .count()
            % 2
            == 1
    };
    let mut out = Vec::new();
    for f in &roof.faces {
        let p: Vec<[f64; 3]> = f.iter().map(|&i| roof.positions[i]).collect();
        let v = |a: [f64; 3]| Vec3::new(a[0] - p[0][0], a[1] - p[0][1], a[2] - p[0][2]);
        let n = (1..p.len() - 1)
            .map(|k| v(p[k]).cross(v(p[k + 1])))
            .fold(Vec3::new(0.0, 0.0, 0.0), |a, b| a + b);
        if n.z <= 0.1 * n.length() {
            continue;
        }
        for i in 0..200 {
            for j in 0..200 {
                let (x, y) = (15.0 + 0.4 * f64::from(i), 25.0 + 0.4 * f64::from(j));
                if inside(&p, x, y) {
                    let z = p[0][2] - (n.x * (x - p[0][0]) + n.y * (y - p[0][1])) / n.z;
                    out.push([x, y, z]);
                }
            }
        }
    }
    assert!(out.len() > 100);
    out
}

fn local(s: &Scene, sel: (TileKey, ObjectId), points: &[[f64; 3]]) -> Vec<[f64; 3]> {
    let prism = s.roof_prism(sel).unwrap();
    points.iter().map(|&p| prism.local(p)).collect()
}

#[test]
fn the_roof_comes_back_over_a_turned_rectangle_and_an_l() {
    for (ring, kind) in [
        (turned(), RoofKind::Gable),
        (turned(), RoofKind::Hip),
        (l_shape(), RoofKind::Hip),
        (l_shape(), RoofKind::Flat),
    ] {
        let (s, key, o) = prism(&ring, 4.0);
        let ridge = if kind == RoofKind::Flat { 0.0 } else { 2.0 };
        let points = local(&s, (key, o), &roof_points(&ring, 6.0, kind, ridge));
        let fit = s.fit_roof_to((key, o), &points).unwrap();
        assert_eq!(fit.kind, kind);
        assert!((fit.eave_z - 6.0).abs() <= FIT, "{fit:?}");
        assert!((fit.ridge_h - ridge).abs() <= FIT, "{fit:?}");
    }
}

/// Real clouds hold ground, vegetation and wall points under the footprint.
#[test]
fn ground_walls_and_outliers_do_not_move_the_roof() {
    for (ring, kind) in [(turned(), RoofKind::Gable), (l_shape(), RoofKind::Hip)] {
        let (s, key, o) = prism(&ring, 4.0);
        let mut points = roof_points(&ring, 6.0, kind, 2.0);
        let clean = points.clone();
        // Per roof point: 3 cm of noise; then 20 % ground, 10 % walls and
        // vegetation below the eave, 10 % outliers above and below.
        for (i, p) in points.iter_mut().enumerate() {
            p[2] += 0.06 * noise(i, 1) - 0.03;
        }
        for (i, p) in clean.iter().enumerate() {
            match i % 10 {
                0 | 1 => points.push([p[0], p[1], 0.3 * noise(i, 2) - 0.1]),
                2 => points.push([p[0], p[1], 0.5 + 5.0 * noise(i, 3)]),
                3 => points.push([p[0], p[1], 1.0 + 14.0 * noise(i, 4)]),
                _ => {}
            }
        }
        let fit = s
            .fit_roof_to((key, o), &local(&s, (key, o), &points))
            .unwrap();
        assert_eq!(fit.kind, kind, "{fit:?}");
        assert!((fit.eave_z - 6.0).abs() <= FIT, "{fit:?}");
        assert!((fit.ridge_h - 2.0).abs() <= FIT, "{fit:?}");
    }
}

#[test]
fn building_points_are_used_alone_when_there_are_enough() {
    let ring = turned();
    let (s, key, o) = prism(&ring, 4.0);
    let p = s.roof_prism((key, o)).unwrap();
    let high = local(&s, (key, o), &roof_points(&ring, 9.0, RoofKind::Flat, 0.0));
    let low = local(&s, (key, o), &roof_points(&ring, 6.0, RoofKind::Flat, 0.0));
    let mut all = high.clone();
    all.extend(&low);
    all.extend(&low);
    let fit = p.fit(&all, &high).unwrap();
    assert!((fit.eave_z - 9.0).abs() <= FIT, "{fit:?}");
    // Too few of them: everything counts.
    let fit = p.fit(&all, &high[..5]).unwrap();
    assert!((fit.eave_z - 6.0).abs() <= FIT, "{fit:?}");
    // Enough of them but over one corner only.
    let mut corner = high.clone();
    corner.sort_by(|a, b| a[0].total_cmp(&b[0]));
    corner.truncate(40);
    let fit = p.fit(&all, &corner).unwrap();
    assert!((fit.eave_z - 6.0).abs() <= FIT, "{fit:?}");
}

#[test]
fn too_few_and_too_narrow_are_told_apart() {
    let ring = turned();
    let (s, key, o) = prism(&ring, 4.0);
    let all = local(&s, (key, o), &roof_points(&ring, 6.0, RoofKind::Flat, 0.0));
    assert_eq!(
        s.fit_roof_to((key, o), &all[..5]),
        Err(EditError::Refused("error.roof_few_points"))
    );
    let mut corner = all.clone();
    corner.sort_by(|a, b| a[0].total_cmp(&b[0]));
    corner.truncate(40);
    assert_eq!(
        s.fit_roof_to((key, o), &corner),
        Err(EditError::Refused("error.roof_low_coverage"))
    );
    assert_eq!(
        s.fit_roof_to((key, o), &[[f64::NAN; 3]; 50]),
        Err(EditError::Refused("error.roof_few_points"))
    );
}

#[test]
fn apply_moves_the_top_to_the_eave_in_one_undo_step() {
    let ring = turned();
    let (mut s, key, o) = prism(&ring, 4.0);
    let before = shape(&s);
    let depth = s.project().tiles[&key].undo_depth();
    let points = local(&s, (key, o), &roof_points(&ring, 6.0, RoofKind::Gable, 2.0));
    let p = s.roof_prism((key, o)).unwrap();
    let fit = p.fit(&points, &[]).unwrap();
    // The ghost reaches the ridge and the base, project-local.
    let ghost = p.outline(&fit);
    let top = ghost.iter().map(|l| l.0[2]).fold(0.0, f64::max);
    assert!((top - 8.0).abs() <= FIT, "{top}");
    assert!(ghost.iter().all(|l| l.0[0] > 10.0 && l.0[1] > 20.0));

    let made = s.apply_fitted_roof(&p, &fit).unwrap();
    assert_eq!(s.project().tiles[&key].visible_object_ids(), vec![made]);
    let (lo, hi) = z_range(&s);
    assert_eq!(lo, 0.0, "the base stays");
    assert!((hi - 8.0).abs() <= FIT, "{hi}");
    // Gable: the two long walls end at the eave.
    assert!(
        shape(&s)
            .iter()
            .flatten()
            .any(|p| (f64::from_bits(p[2]) - 6.0).abs() <= FIT)
    );

    assert!(s.undo().unwrap().is_some());
    assert_eq!(shape(&s), before);
    assert_eq!(s.project().tiles[&key].undo_depth(), depth);
}

#[test]
fn a_changed_solid_refuses_the_late_fit_and_stays() {
    let ring = turned();
    let (mut s, key, o) = prism(&ring, 4.0);
    let points = local(&s, (key, o), &roof_points(&ring, 6.0, RoofKind::Gable, 2.0));
    let p = s.roof_prism((key, o)).unwrap();
    let fit = p.fit(&points, &[]).unwrap();
    let stale = Err(EditError::Refused("error.roof_fit_stale"));

    // Edited meanwhile: raised, same object or not.
    let up = Transform::translation(Vec3::new(0.0, 0.0, 1.0));
    s.transform_nodes(key, &[NodeId::Object(o)], &up).unwrap();
    let (after, depth) = (shape(&s), s.project().tiles[&key].undo_depth());
    assert_eq!(s.apply_fitted_roof(&p, &fit), stale);
    assert_eq!(shape(&s), after);
    assert_eq!(s.project().tiles[&key].undo_depth(), depth);
    assert!(!s.can_redo());

    // Back as it was: the fit holds again. Roofed by hand: gone for good.
    s.undo().unwrap();
    assert!(s.roof_prism((key, o)).is_ok());
    let by_hand = s.apply_roof(key, o, RoofKind::Hip, 1.0, 0.0).unwrap();
    let after = shape(&s);
    assert_eq!(s.apply_fitted_roof(&p, &fit), stale);
    assert_eq!(shape(&s), after);
    assert!(s.roof_prism((key, by_hand)).is_err(), "no prism any more");
}

#[test]
fn solids_apply_roof_refuses_are_refused_the_same() {
    let (mut s, key, o) = prism(&turned(), 6.0);
    facade(&mut s, key, o);
    let (key, o) = solid(&s);
    assert_eq!(
        s.roof_prism((key, o)).map(|_| ()),
        Err(EditError::Unsupported("error.roof_has_openings"))
    );

    // A plain group.
    let (mut s, key, o) = prism(&turned(), 6.0);
    let group = s.group(key, &[NodeId::Object(o)]).unwrap();
    assert_eq!(
        s.roof_prism_of(key, group).map(|_| ()),
        Err(EditError::Unsupported("error.roof_not_box"))
    );

    // Several levels of detail make a building group.
    let (mut s, key, o) = prism(&turned(), 6.0);
    facade(&mut s, key, o);
    let (_, o) = solid(&s);
    s.make_lower_lods(key, NodeId::Object(o)).unwrap();
    let doc = &s.project().tiles[&key];
    let top = doc.top_level_nodes();
    assert!(matches!(top[..], [NodeId::Group(_)]), "{top:?}");
    assert_eq!(
        s.roof_prism_of(key, top[0]).map(|_| ()),
        Err(EditError::Unsupported("error.roof_in_building"))
    );
}

/// The ray straight down on a project-local point.
fn down(x: f64, y: f64) -> PickRay {
    PickRay {
        origin: Point3::new(x, y, 50.0),
        direction: Vec3::new(0.0, 0.0, -1.0),
    }
}

/// Two boxes, the Roof tool carrying the first from Select.
fn two_boxes() -> (Scene, Tool, (TileKey, NodeId)) {
    let mut s = scene();
    let at = |x: f64| Prism {
        outer: vec![[x, 10.0], [x + 6.0, 10.0], [x + 6.0, 14.0], [x, 14.0]],
        holes: vec![],
        height: 3.0,
        attrs: vec![],
    };
    s.add_footprints(&[at(10.0), at(30.0)]).unwrap();
    let mut tool = Tool::select(0.01);
    tool.handle(&mut s, Input::Click(down(11.0, 11.0))).unwrap();
    let (tile, nodes) = tool.picked_nodes().expect("the first box");
    let mut tool = Tool::roof(0.01);
    tool.carry_selection(&s, Some((tile, nodes.clone())));
    assert_eq!(tool.roof_target(), Some((tile, nodes[0])));
    (s, tool, (tile, nodes[0]))
}

#[test]
fn a_roof_by_hand_drops_the_picked_solid() {
    // The picked box itself (flat: one click; gable: typed, and clicked), then
    // the other one.
    for (x, kind, typed) in [
        (11.0, "f", false),
        (11.0, "g", true),
        (11.0, "g", false),
        (31.0, "f", false),
    ] {
        let (mut s, mut tool, _) = two_boxes();
        tool.handle(&mut s, Input::Typed(kind.into())).unwrap();
        tool.handle(&mut s, Input::Click(down(x, 11.0))).unwrap();
        if typed {
            tool.handle(&mut s, Input::Typed("1".into())).unwrap();
        } else if kind == "g" {
            let ray = PickRay {
                origin: Point3::new(x, -20.0, 5.0),
                direction: Vec3::new(0.0, 1.0, 0.0),
            };
            tool.handle(&mut s, Input::Click(ray)).unwrap();
        }
        assert_eq!(tool.roof_target(), None, "{x} {kind} {typed}");
    }
}

#[test]
fn esc_drops_the_picked_solid_and_the_clicked_face() {
    let (mut s, mut tool, _) = two_boxes();
    tool.handle(&mut s, Input::Cancel).unwrap();
    assert_eq!(tool.roof_target(), None);

    let (mut s, mut tool, first) = two_boxes();
    tool.handle(&mut s, Input::Click(down(31.0, 11.0))).unwrap();
    assert!(tool.roof_target().is_some_and(|t| t != first), "armed");
    tool.handle(&mut s, Input::Cancel).unwrap();
    assert_eq!(tool.roof_target(), None, "not back to the first");
}

/// A tile far from the project's zero: the footprint, the points of a cloud that
/// was moved, the ghost and the roof all land in the same place.
#[test]
fn a_solid_in_a_far_tile_is_fitted_in_place() {
    let dir = temp_dir("far");
    let far = |ring: &[[f64; 2]]| -> Vec<[f64; 2]> {
        ring.iter()
            .map(|p| [p[0] + 3000.0, p[1] - 2000.0])
            .collect()
    };
    let ring = far(&turned());
    let (mut s, key, o) = prism(&ring, 4.0);
    let c = key.center();
    assert!(c[0] != 0.0 && c[1] != 0.0, "{c:?}");
    let p = s.roof_prism((key, o)).unwrap();
    let span = |v: &[[f64; 2]], k: usize| {
        v.iter()
            .map(|p| p[k])
            .fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(x), b.max(x)))
    };
    let (lo, hi) = p.bounds();
    for k in 0..2 {
        let want = span(&ring, k);
        assert!((lo[k] - want.0).abs() < 1e-6 && (hi[k] - want.1).abs() < 1e-6);
    }
    assert_eq!(p.local([c[0] + 1.0, c[1] + 2.0, 3.0]), [1.0, 2.0, 3.0]);

    // Stored 100 m west and 1 m low, then moved into place.
    let truth = roof_points(&turned(), 6.0, RoofKind::Gable, 2.0);
    let (mut set, id) = cloud(
        &dir,
        truth
            .iter()
            .map(|p| ([p[0] + 2900.0, p[1] - 2000.0, p[2] - 1.0], 6)),
    );
    set.set_offset(id, [100.0, 0.0, 1.0]);
    let got = set.area(lo, hi).read(u64::MAX).unwrap();
    let points: Vec<_> = got.points.iter().map(|g| p.local(g.0)).collect();
    let fit = p.fit(&points, &[]).unwrap();
    assert_eq!(fit.kind, RoofKind::Gable, "{fit:?}");
    assert!((fit.eave_z - 6.0).abs() <= FIT && (fit.ridge_h - 2.0).abs() <= FIT);

    let ghost: Vec<[f64; 2]> = p
        .outline(&fit)
        .iter()
        .flat_map(|l| [[l.0[0], l.0[1]], [l.1[0], l.1[1]]])
        .collect();
    for k in 0..2 {
        let (got, want) = (span(&ghost, k), span(&ring, k));
        assert!((got.0 - want.0).abs() < 1e-6 && (got.1 - want.1).abs() < 1e-6);
    }

    s.apply_fitted_roof(&p, &fit).unwrap();
    let corners: Vec<[f64; 2]> = shape(&s)
        .into_iter()
        .flatten()
        .map(|p| [f64::from_bits(p[0]) + c[0], f64::from_bits(p[1]) + c[1]])
        .collect();
    for k in 0..2 {
        let (got, want) = (span(&corners, k), span(&ring, k));
        assert!((got.0 - want.0).abs() < 1e-6 && (got.1 - want.1).abs() < 1e-6);
    }
    let (bottom, top) = z_range(&s);
    assert!(bottom == 0.0 && (top - 8.0).abs() <= FIT, "{bottom} {top}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_roof_tool_keeps_the_solid_select_had() {
    let (s, key, o) = prism(&turned(), 4.0);
    let mut tool = Tool::roof(0.01);
    assert_eq!(tool.roof_target(), None);
    tool.carry_selection(&s, Some((key, vec![NodeId::Object(o)])));
    assert_eq!(tool.roof_target(), Some((key, NodeId::Object(o))));
    assert_eq!(Tool::select(0.01).roof_target(), None);
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("wangungis-rooffit-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cloud(dir: &std::path::Path, points: impl Iterator<Item = ([f64; 3], u8)>) -> (CloudSet, u32) {
    use las::{Builder, Point, Writer, point::Format};
    let source = dir.join("awan.las");
    let mut b = Builder::from((1, 4));
    b.point_format = Format::new(6).unwrap();
    for t in [
        &mut b.transforms.x,
        &mut b.transforms.y,
        &mut b.transforms.z,
    ] {
        t.scale = 0.001;
    }
    b.transforms.x.offset = ORIGIN[0];
    b.transforms.y.offset = ORIGIN[1];
    let mut w = Writer::from_path(&source, b.into_header().unwrap()).unwrap();
    for (p, class) in points {
        w.write_point(Point {
            x: ORIGIN[0] + p[0],
            y: ORIGIN[1] + p[1],
            z: p[2],
            gps_time: Some(0.0),
            classification: las::point::Classification::new(class).unwrap(),
            ..Default::default()
        })
        .unwrap();
    }
    w.close().unwrap();
    let cache = dir.join("awan.wpc");
    wangungis_pointcloud::import_las(&source, &cache, None, &Progress::default()).unwrap();
    let mut set = CloudSet::default();
    set.frame = ORIGIN;
    let id = set.add(CloudFile::open(&cache).unwrap(), source);
    (set, id)
}

/// Reading and fitting a big cloud: `cargo test --release -p wangungis-tools
/// --test rooffit big -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn big_cloud_timing() {
    let dir = temp_dir("big");
    let ring = turned();
    // 10 million points over 120 x 120 m around the building.
    let n = 3163;
    let (set, _) = cloud(
        &dir,
        (0..n * n).map(|i| {
            let (x, y) = ((i % n) as f64 * 0.038, (i / n) as f64 * 0.038);
            ([x - 30.0, y - 20.0, 6.0 + noise(i, 7) * 0.02], 6)
        }),
    );
    let (s, key, o) = prism(&ring, 4.0);
    let p = s.roof_prism((key, o)).unwrap();
    let (min, max) = p.bounds();
    for _ in 0..2 {
        let start = std::time::Instant::now();
        let got = set.area(min, max).read(4_000_000).unwrap();
        let read = start.elapsed();
        let points: Vec<_> = got.points.iter().map(|g| p.local(g.0)).collect();
        let fit = p.fit(&points, &points).unwrap();
        println!(
            "building: read {} of {} in {read:?}, read + fit {:?}, {} points used",
            got.read,
            got.total,
            start.elapsed(),
            fit.points
        );
        // The worst case: every chunk of the cloud over the rectangle.
        let start = std::time::Instant::now();
        let got = set.area([-30.0; 2], [95.0; 2]).read(4_000_000).unwrap();
        println!(
            "whole cloud: read {} of {}, kept {} in {:?}",
            got.read,
            got.total,
            got.points.len(),
            start.elapsed()
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_area_of_a_cloud_follows_offset_classes_and_the_crop_box() {
    let dir = temp_dir("area");
    // 1 m apart over 0..300 x 0..20, several chunks; class by y.
    let (mut set, id) = cloud(
        &dir,
        (0..300 * 20).map(|i| {
            let (x, y) = (f64::from(i % 300), f64::from(i / 300));
            let class = if y < 10.0 { 2 } else { 6 };
            ([x + 0.5, y + 0.5, 5.0], class)
        }),
    );
    let all = set.area([0.0, 0.0], [10.0, 20.0]).read(u64::MAX).unwrap();
    assert_eq!((all.points.len(), all.read), (200, all.total));
    assert!(
        all.points
            .iter()
            .all(|(p, c)| { (p[2] - 5.0).abs() < 0.01 && *c == if p[1] < 10.0 { 2 } else { 6 } })
    );

    set.set_offset(id, [100.0, 0.0, 2.0]);
    let moved = set
        .area([100.0, 0.0], [110.0, 20.0])
        .read(u64::MAX)
        .unwrap();
    assert_eq!(moved.points.len(), 200);
    assert!(moved.points.iter().all(|(p, _)| (p[2] - 7.0).abs() < 0.01));

    set.set_class_visible(id, 2, false);
    let shown = set
        .area([100.0, 0.0], [110.0, 20.0])
        .read(u64::MAX)
        .unwrap();
    assert_eq!(shown.points.len(), 100);
    assert!(shown.points.iter().all(|(_, c)| *c == 6));

    set.slice = Some(wangungis_pointcloud::Slice {
        min: [100.0, 0.0, 0.0],
        max: [105.0, 20.0, 50.0],
    });
    set.slice_on = true;
    let cut = set
        .area([100.0, 0.0], [110.0, 20.0])
        .read(u64::MAX)
        .unwrap();
    assert_eq!(cut.points.len(), 50);

    // Thinned: fewer read, the same place.
    set.slice_on = false;
    let thin = set.area([100.0, 0.0], [110.0, 20.0]).read(1000).unwrap();
    assert!(thin.read < thin.total && thin.read >= 1000, "{}", thin.read);
    assert!(!thin.points.is_empty() && thin.points.len() < 100);

    set.set_visible(id, false);
    let none = set
        .area([100.0, 0.0], [110.0, 20.0])
        .read(u64::MAX)
        .unwrap();
    assert_eq!((none.points.len(), none.total), (0, 0));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_turned_gable_has_its_ridge_where_the_fit_said() {
    let ring = turned();
    let (mut s, key, o) = prism(&ring, 4.0);
    let before = shape(&s);
    let depth = s.project().tiles[&key].undo_depth();
    let p = s.roof_prism((key, o)).unwrap();
    // The ridge across the 12 x 8 m rectangle: along the 8 m side.
    let fit = RoofFit {
        turn: 1,
        ..p.fit(
            &local(&s, (key, o), &roof_points(&ring, 6.0, RoofKind::Gable, 2.0)),
            &[],
        )
        .unwrap()
    };
    let ghost = p.outline(&fit);
    s.apply_fitted_roof(&p, &fit).unwrap();

    let c = key.center();
    let top = fit.eave_z + fit.ridge_h;
    let mut ridge: Vec<[f64; 2]> = shape(&s)
        .into_iter()
        .flatten()
        .map(|p| p.map(f64::from_bits))
        .filter(|p| (p[2] - top).abs() < 1e-6)
        .map(|p| [p[0] + c[0], p[1] + c[1]])
        .collect();
    ridge.sort_by(|a, b| a[0].total_cmp(&b[0]));
    ridge.dedup();
    assert_eq!(ridge.len(), 2, "{ridge:?}");
    let long = (ring[1][0] - ring[0][0]).hypot(ring[1][1] - ring[0][1]);
    let len = (ridge[1][0] - ridge[0][0]).hypot(ridge[1][1] - ridge[0][1]);
    assert!(
        (long - 12.0).abs() < 1e-9 && (len - 8.0).abs() < 1e-6,
        "{len}"
    );

    // The outline is the solid that was applied: the same corners.
    let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-6);
    let corners: Vec<[f64; 3]> = shape(&s)
        .into_iter()
        .flatten()
        .map(|p| p.map(f64::from_bits))
        .map(|p| [p[0] + c[0], p[1] + c[1], p[2] + c[2]])
        .collect();
    let ends: Vec<[f64; 3]> = ghost.iter().flat_map(|l| [l.0, l.1]).collect();
    assert!(ends.iter().all(|&a| corners.iter().any(|&b| near(a, b))));
    assert!(corners.iter().all(|&a| ends.iter().any(|&b| near(a, b))));

    assert!(s.undo().unwrap().is_some());
    assert_eq!(shape(&s), before);
    assert_eq!(s.project().tiles[&key].undo_depth(), depth);
}

/// Roof points over an L whose two arms have gable roofs at different heights,
/// project-local.
fn two_gables() -> Vec<[f64; 3]> {
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
    let mut points = roof_points(&rect(40.0, 50.0, 54.0, 56.0), 6.0, RoofKind::Gable, 2.0);
    points.extend(roof_points(
        &rect(40.0, 56.0, 46.0, 62.0),
        9.0,
        RoofKind::Gable,
        1.5,
    ));
    points
}

fn text_attr(s: &Scene, key: &str) -> Option<kernel::AttrValue> {
    let (tile, o) = solid(s);
    let on = kernel::AttrTarget::Entity(kernel::EntityRef::Object(o));
    let attrs = s.project().tiles[&tile].attr_get(&on).unwrap()?;
    attrs.get("wangungis")?.get(key).cloned()
}

#[test]
fn a_roof_of_several_parts_is_one_undo_step_and_keeps_attributes() {
    let text = |v: &str| Some(kernel::AttrValue::Text(v.into()));
    let mut s = scene();
    s.add_footprints(&[Prism {
        outer: l_shape(),
        holes: vec![],
        height: 4.0,
        attrs: vec![("attr.ref".into(), kernel::AttrValue::Text("17".into()))],
    }])
    .unwrap();
    let sel = solid(&s);
    let prism = s.roof_prism(sel).unwrap();
    let points = local(&s, sel, &two_gables());
    // Nothing accepted is no fit, not a roof.
    assert_eq!(
        prism.fit_parts(&points, &[], |_| false).unwrap_err(),
        EditError::Refused("error.roof_no_fit")
    );
    assert_eq!(
        prism.fit_parts(&[], &[], |_| true).unwrap_err(),
        EditError::Refused("error.roof_few_points")
    );
    let fit = prism.fit_parts(&points, &[], |_| true).unwrap();
    assert!(fit.kind.is_none() && fit.pieces.len() > 1, "{fit:?}");
    assert!(fit.median < FIT, "{}", fit.median);

    let (before, depth) = (shape(&s), s.project().tiles[&sel.0].undo_depth());
    s.apply_roof_solid(&prism, &fit.solid, fit.kind).unwrap();
    assert_eq!(s.project().tiles[&sel.0].undo_depth(), depth + 1);
    assert_eq!(text_attr(&s, "roof"), text("parts"));
    assert_eq!(text_attr(&s, "attr.ref"), text("17"));
    assert_eq!(text_attr(&s, "lod"), Some(kernel::AttrValue::Int(2)));
    let after = shape(&s);

    // The prism that was read is gone: refused, nothing changed.
    assert_eq!(
        s.apply_roof_solid(&prism, &fit.solid, fit.kind)
            .unwrap_err(),
        EditError::Refused("error.roof_fit_stale")
    );
    assert_eq!(shape(&s), after);

    let saved = s.project().save();
    let open = Scene::new(Project::open(&saved).unwrap());
    assert_eq!(text_attr(&open, "roof"), text("parts"));
    assert_eq!(shape(&open), after);

    assert!(s.undo().unwrap().is_some());
    assert_eq!(shape(&s), before);
    assert_eq!(text_attr(&s, "roof"), None);
    assert!(s.redo().unwrap().is_some());
    assert_eq!(shape(&s), after);
}
