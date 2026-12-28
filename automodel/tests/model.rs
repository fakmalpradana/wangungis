//! Levels and assembly on synthetic buildings written to a temporary work folder.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::prelude::*;
use serde_json::Value;
use wangungis_automodel::assemble::assemble;
use wangungis_automodel::model::{Options, level};
use wangungis_automodel::{
    Building, LevelReport, ProjectInfo, Pt, Shape, Side, building_dir, write_json, write_points,
};
use wangungis_scene::project::Project;

const GROUND: f64 = 1.0;
const EAVE: f64 = 5.0;
const RISE: f64 = 2.0;
const RED: [u8; 3] = [200, 40, 30];
const WHITE: [u8; 3] = [240, 238, 235];
const SPACING: f64 = 0.25;

/// A work folder that goes away with the test.
struct Work(PathBuf);

impl Work {
    fn new(ids: &[u32]) -> Work {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wg-automodel-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("b")).unwrap();
        let info = ProjectInfo {
            las: dir.join("survey.las"),
            epsg: 32748,
            origin: [693_000.0, 9_319_000.0, 0.0],
            buildings: ids.to_vec(),
            points: 0,
            covered: 0,
            seconds: 0.0,
            footprints: None,
            skipped: Vec::new(),
            unusable: 0,
        };
        write_json(&dir.join("project.json"), &info).unwrap();
        Work(dir)
    }

    fn add(&self, b: &Building, points: &[Pt]) {
        std::fs::create_dir_all(building_dir(&self.0, b.id)).unwrap();
        write_json(&building_dir(&self.0, b.id).join("building.json"), b).unwrap();
        write_points(&self.0, b.id, points).unwrap();
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn building(id: u32, outer: Vec<[f64; 2]>) -> Building {
    let area = (0..outer.len())
        .map(|k| {
            let (a, b) = (outer[k], outer[(k + 1) % outer.len()]);
            0.5 * (a[0] * b[1] - b[0] * a[1])
        })
        .sum::<f64>();
    let sides = (0..outer.len())
        .map(|i| Side {
            open: 1.0,
            // The first side is on the street.
            street: if i == 0 { 1.0 } else { 0.1 },
        })
        .collect();
    Building {
        id,
        shape: Shape::Free,
        outer,
        holes: Vec::new(),
        sides,
        ground: GROUND,
        roof_mid: EAVE,
        roof_top: EAVE + RISE,
        area,
        iou: 1.0,
        density: 16.0,
        dropped: None,
        footprint: false,
        fields: Default::default(),
    }
}

fn rect(x: f64, y: f64, w: f64, d: f64) -> Vec<[f64; 2]> {
    vec![[x, y], [x + w, y], [x + w, y + d], [x, y + d]]
}

/// Roof points by `z` inside `outline`, and white points on every wall.
fn points(outline: &[[f64; 2]], z: impl Fn(f64, f64) -> f64) -> Vec<Pt> {
    let inside = |x: f64, y: f64| {
        let n = outline.len();
        (0..n)
            .filter(|&k| {
                let (a, b) = (outline[k], outline[(k + 1) % n]);
                (a[1] > y) != (b[1] > y) && a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) > x
            })
            .count()
            % 2
            == 1
    };
    let fold =
        |k: usize, f: fn(f64, f64) -> f64, from: f64| outline.iter().fold(from, |m, p| f(m, p[k]));
    let (x0, x1) = (
        fold(0, f64::min, f64::INFINITY),
        fold(0, f64::max, f64::NEG_INFINITY),
    );
    let (y0, y1) = (
        fold(1, f64::min, f64::INFINITY),
        fold(1, f64::max, f64::NEG_INFINITY),
    );
    let pt = |p: [f64; 3], rgb| Pt {
        p: p.map(|v| v as f32),
        rgb,
    };
    let mut out = Vec::new();
    let mut y = y0 + 0.5 * SPACING;
    while y < y1 {
        let mut x = x0 + 0.5 * SPACING;
        while x < x1 {
            if inside(x, y) {
                out.push(pt([x, y, z(x, y)], RED));
            }
            x += SPACING;
        }
        y += SPACING;
    }
    for k in 0..outline.len() {
        let (a, b) = (outline[k], outline[(k + 1) % outline.len()]);
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        for i in 0..(len / SPACING) as usize {
            let t = (i as f64 + 0.5) * SPACING / len;
            let mut h = GROUND + 0.4;
            while h < EAVE - 0.4 {
                out.push(pt(
                    [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), h],
                    WHITE,
                ));
                h += 0.4;
            }
        }
    }
    out
}

/// A gable roof over `rect(x, y, w, d)`, ridge along x.
fn gable(y: f64, d: f64) -> impl Fn(f64, f64) -> f64 {
    move |_, py| EAVE + RISE * (1.0 - (2.0 * (py - y) / d - 1.0).abs())
}

fn house(work: &Work, id: u32, x: f64) -> Building {
    let outline = rect(x, 100.0, 10.0, 7.0);
    let b = building(id, outline.clone());
    work.add(&b, &points(&outline, gable(100.0, 7.0)));
    b
}

fn all_levels(work: &Path, id: u32) -> [LevelReport; 3] {
    [1, 2, 3].map(|lod| level(work, id, lod, &Options::default()).unwrap())
}

fn city(out: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(format!("{}.city.json", out.display())).unwrap()).unwrap()
}

/// Every face of the assembled CityJSON: (building, lod, surface type, points
/// local to the project).
fn city_faces(out: &Path) -> Vec<(String, String, String, Vec<[f64; 3]>)> {
    let c = city(out);
    let t = &c["transform"];
    let num = |v: &Value| v.as_f64().unwrap();
    let origin = [693_000.0, 9_319_000.0, 0.0];
    let vertex = |i: &Value| -> [f64; 3] {
        let v = &c["vertices"][i.as_u64().unwrap() as usize];
        std::array::from_fn(|k| {
            num(&v[k]) * num(&t["scale"][k]) + num(&t["translate"][k]) - origin[k]
        })
    };
    let mut out = Vec::new();
    for (name, o) in c["CityObjects"].as_object().unwrap() {
        if o["type"] != "Building" {
            continue;
        }
        for g in o["geometry"].as_array().unwrap() {
            for (i, face) in g["boundaries"][0].as_array().unwrap().iter().enumerate() {
                let kind = g["semantics"]["values"][0][i]
                    .as_u64()
                    .map(|s| g["semantics"]["surfaces"][s as usize]["type"].clone())
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default();
                out.push((
                    name.clone(),
                    g["lod"].as_str().unwrap().to_string(),
                    kind,
                    face[0].as_array().unwrap().iter().map(vertex).collect(),
                ));
            }
        }
    }
    out
}

/// Colors of the faces of every solid of a building file, by whether they are
/// roof, wall or ground.
fn colors(file: &Path) -> Vec<(f64, String, [u8; 3])> {
    let project = Project::open(&std::fs::read(file).unwrap()).unwrap();
    let mut out = Vec::new();
    for doc in project.tiles.values() {
        let mut stack = doc.top_level_nodes();
        while let Some(node) = stack.pop() {
            match node {
                kernel::NodeId::Group(g) => {
                    stack.extend(doc.group_members(g).into_iter().flatten());
                }
                kernel::NodeId::Object(o) => {
                    for (id, f) in doc.object(o).unwrap().faces() {
                        let m = doc.face_material(o, id).and_then(|m| doc.material(m));
                        let (name, rgb) = m.map_or((String::new(), [0; 3]), |m| {
                            (m.name.clone(), [m.color.r, m.color.g, m.color.b])
                        });
                        out.push((f.plane.normal().z, name, rgb));
                    }
                }
                kernel::NodeId::Instance(_) => {}
            }
        }
    }
    out
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= 5)
}

#[test]
fn a_gable_house_has_three_levels_with_colors_and_semantics() {
    let work = Work::new(&[1]);
    house(&work, 1, 100.0);
    let [one, two, three] = all_levels(&work.0, 1);
    for r in [&one, &two, &three] {
        assert_eq!(r.problems, Vec::<u16>::new(), "{r:?}");
    }
    assert_eq!(two.roof.as_deref(), Some("gable"));
    assert!(two.median.unwrap() < 0.05, "{two:?}");
    assert!(two.flags.is_empty() && three.flags.is_empty(), "{three:?}");
    assert!(three.windows > 0 && three.doors == 1 && three.parts == three.windows + 1);
    assert!(three.wall_colors[0] == 4 && three.wall_colors[1] == 4);

    // LOD 3 holds all three levels, every one painted from the points.
    let found = colors(&building_dir(&work.0, 1).join("lod3.hew"));
    for (nz, name, rgb) in &found {
        if name.starts_with("wangungis:window") || name.starts_with("wangungis:door") {
            continue;
        }
        if *nz < -0.1 && !name.starts_with("wangungis:") {
            assert!(name.is_empty(), "ground is not painted: {name}");
        } else if *nz > 0.1 && name != "wangungis:wall" {
            assert!(near(*rgb, RED), "roof {name} {rgb:?}");
        } else if nz.abs() < 0.1 || name == "wangungis:wall" {
            assert!(near(*rgb, WHITE), "wall {name} {rgb:?}");
        }
    }
    assert!(found.iter().any(|f| f.1.starts_with("wangungis:window")));

    // All three levels: a painted roof on each with a roof face.
    assert!(found.iter().filter(|f| f.0 > 0.1 && near(f.2, RED)).count() >= 3);
    assert!(found.iter().any(|f| f.0 < -0.9));

    let out = work.0.join("out");
    let sum = assemble(&work.0, &out).unwrap();
    assert_eq!((sum.count, sum.windows, sum.doors), (1, three.windows, 1));
    let city = city(&out);
    let attrs = &city["CityObjects"]["b1"]["attributes"];
    assert_eq!(attrs["openings"], "assumed", "{attrs}");
    assert_eq!(
        (&attrs["source"], &attrs["ref"]),
        (&"point cloud".into(), &"survey-1".into())
    );
    let side = std::fs::read(work.0.join("out.hew.pointcloud.json")).unwrap();
    let side: wangungis_pointcloud::SavedClouds = serde_json::from_slice(&side).unwrap();
    assert_eq!(side.clouds[0].path, work.0.join("survey.las"));
    assert!(sum.problems.is_empty() && sum.cityjson_skipped == 0);
    let faces = city_faces(&out);
    for kind in ["RoofSurface", "WallSurface", "Window", "Door"] {
        assert!(faces.iter().any(|f| f.1 == "3" && f.2 == kind), "{kind}");
    }
}

#[test]
fn a_party_wall_gets_no_opening() {
    let work = Work::new(&[1]);
    let outline = rect(100.0, 100.0, 10.0, 7.0);
    let mut b = building(1, outline.clone());
    // The side at x = 110 is shared with a neighbour.
    b.sides[1].open = 0.0;
    work.add(&b, &points(&outline, |_, _| EAVE));
    let [.., three] = all_levels(&work.0, 1);
    assert!(three.windows > 0);
    let out = work.0.join("out");
    assemble(&work.0, &out).unwrap();
    let openings: Vec<_> = city_faces(&out)
        .into_iter()
        .filter(|f| f.2 == "Window" || f.2 == "Door")
        .collect();
    assert!(!openings.is_empty());
    for (.., ring) in openings {
        assert!(!ring.iter().all(|p| p[0] > 109.5), "{ring:?}");
    }
}

#[test]
fn an_asked_door_on_a_closed_wall_comes_without_windows() {
    let work = Work::new(&[1]);
    let outline = rect(100.0, 100.0, 10.0, 7.0);
    let mut b = building(1, outline.clone());
    b.sides[1].open = 0.0;
    // Two floors, so that windows would have somewhere to go.
    b.roof_mid = 7.5;
    work.add(&b, &points(&outline, |_, _| 7.5));
    let options = Options {
        door_side: Some(1),
        ..Options::default()
    };
    let three = level(&work.0, 1, 3, &options).unwrap();
    assert!(three.doors == 1 && three.windows > 0, "{three:?}");
    let out = work.0.join("out");
    assemble(&work.0, &out).unwrap();
    let on_wall: Vec<String> = city_faces(&out)
        .into_iter()
        .filter(|f| (f.2 == "Window" || f.2 == "Door") && f.3.iter().all(|p| p[0] > 109.5))
        .map(|f| f.2)
        .collect();
    assert_eq!(on_wall, ["Door"]);
}

#[test]
fn a_courtyard_is_modelled_and_stays_open() {
    let work = Work::new(&[1]);
    let outline = rect(100.0, 100.0, 16.0, 14.0);
    let mut hole = rect(105.0, 104.0, 6.0, 6.0);
    hole.reverse();
    let mut b = building(1, outline.clone());
    b.holes = vec![hole.clone()];
    b.area -= 36.0;
    let in_hole = |p: &Pt| {
        (105.0..111.0).contains(&f64::from(p.p[0])) && (104.0..110.0).contains(&f64::from(p.p[1]))
    };
    let mut cloud = points(&outline, |_, _| EAVE);
    cloud.retain(|p| !in_hole(p));
    work.add(&b, &cloud);
    let [one, two, three] = all_levels(&work.0, 1);
    for r in [&one, &two, &three] {
        assert!(r.problems.is_empty(), "{r:?}");
    }
    assert!(three.windows > 0 && three.wall_colors[1] == 8, "{three:?}");
    let out = work.0.join("out");
    assert!(assemble(&work.0, &out).unwrap().problems.is_empty());
    assert!(
        city_faces(&out)
            .iter()
            .any(|f| f.2 == "WallSurface" && f.3.iter().all(|p| (p[0] - 105.0).abs() < 0.3)),
        "a wall around the yard"
    );
}

#[test]
fn no_opening_leaves_lod_two_as_the_highest_level() {
    let work = Work::new(&[1]);
    let outline = rect(100.0, 100.0, 10.0, 7.0);
    let mut b = building(1, outline.clone());
    b.sides.iter_mut().for_each(|s| s.open = 0.0);
    work.add(&b, &points(&outline, |_, _| EAVE));
    let [_, two, three] = all_levels(&work.0, 1);
    assert!(three.flags.contains(&"no_opening".to_string()), "{three:?}");
    assert!(!building_dir(&work.0, 1).join("lod3.hew").exists());
    let out = work.0.join("out");
    let sum = assemble(&work.0, &out).unwrap();
    assert_eq!(sum.faces[2], 0);
    assert_eq!(sum.faces[1], two.faces);
    let mut lods: Vec<String> = city_faces(&out).into_iter().map(|f| f.1).collect();
    lods.sort();
    lods.dedup();
    assert_eq!(lods, ["1", "2"]);
}

#[test]
fn a_new_lod_two_removes_the_old_lod_three() {
    let work = Work::new(&[1]);
    house(&work, 1, 100.0);
    all_levels(&work.0, 1);
    let dir = building_dir(&work.0, 1);
    // Wrong choices are refused before anything is remade.
    for bad in [
        Options {
            roof: Some(wangungis_lod::RoofKind::Hip),
            door_side: Some(99),
            ..Options::default()
        },
        Options {
            roof: Some(wangungis_lod::RoofKind::Hip),
            floor_height: Some(1.0),
            ..Options::default()
        },
    ] {
        assert!(level(&work.0, 1, 3, &bad).is_err());
        assert!(dir.join("lod3.hew").exists() && dir.join("lod3.json").exists());
    }
    level(&work.0, 1, 2, &Options::default()).unwrap();
    assert!(!dir.join("lod3.hew").exists() && !dir.join("lod3.json").exists());
}

#[test]
fn a_tall_building_never_gets_more_than_sixty_windows() {
    let work = Work::new(&[1, 2]);
    for (id, height) in [(1, 95.0), (2, 240.0)] {
        let outline = rect(100.0 + 50.0 * f64::from(id), 100.0, 14.0, 10.0);
        let mut b = building(id, outline.clone());
        b.roof_mid = GROUND + height;
        let mut cloud = points(&outline, |_, _| GROUND + height);
        // Wall colours are not looked at: without their points the test is quick.
        cloud.retain(|p| p.rgb == RED);
        work.add(&b, &cloud);
        let three = level(&work.0, id, 3, &Options::default()).unwrap();
        assert!(three.windows <= 60 && three.doors == 1, "{three:?}");
        assert!(three.problems.is_empty(), "{three:?}");
    }
}

/// A flat roof on half and a higher, sloping one on the rest: the usual fit
/// leaves the points 0.28 m off (median), and a kind tried on its own 0.16 m.
#[test]
fn a_poor_roof_is_tried_again_kind_by_kind() {
    let work = Work::new(&[1]);
    let outline = rect(100.0, 100.0, 10.0, 10.0);
    let z = |x: f64, _| {
        if x < 105.2 {
            EAVE
        } else {
            EAVE + 2.0 + 4.0 * (x - 105.2) / 4.8
        }
    };
    work.add(&building(1, outline.clone()), &points(&outline, z));
    let two = level(&work.0, 1, 2, &Options::default()).unwrap();
    assert!(two.median.unwrap() < 0.2, "{two:?}");
}

#[test]
fn outlines_that_are_no_rectangle_are_modelled() {
    let work = Work::new(&[1, 2]);
    let l = vec![
        [100.0, 100.0],
        [112.0, 100.0],
        [112.0, 106.0],
        [106.0, 106.0],
        [106.0, 112.0],
        [100.0, 112.0],
    ];
    let skew = vec![
        [130.0, 100.0],
        [141.0, 101.0],
        [143.0, 109.0],
        [136.0, 113.0],
        [129.0, 108.0],
    ];
    for (id, outline) in [(1, l), (2, skew)] {
        work.add(
            &building(id, outline.clone()),
            &points(&outline, |_, _| EAVE),
        );
        let [.., three] = all_levels(&work.0, id);
        assert!(three.problems.is_empty(), "{three:?}");
        assert!(three.windows > 0 && three.doors == 1, "{three:?}");
    }
    assert!(
        assemble(&work.0, &work.0.join("out"))
            .unwrap()
            .problems
            .is_empty()
    );
}

#[test]
fn too_few_points_give_a_flat_roof_and_a_flag() {
    let work = Work::new(&[1]);
    let b = building(1, rect(100.0, 100.0, 10.0, 7.0));
    work.add(&b, &[]);
    let two = level(&work.0, 1, 2, &Options::default()).unwrap();
    assert_eq!(two.roof.as_deref(), Some("flat"));
    assert_eq!(two.flags, ["roof_fallback"]);
    assert!(two.problems.is_empty());
    let three = level(&work.0, 1, 3, &Options::default()).unwrap();
    assert!(three.flags.contains(&"roof_fallback".to_string()));
    assert_eq!(three.wall_colors, [0, 4]);
}

#[test]
fn a_reviewer_overrides_the_roof_and_the_door() {
    let work = Work::new(&[1]);
    house(&work, 1, 100.0);
    let options = Options {
        roof: Some(wangungis_lod::RoofKind::Hip),
        door_side: Some(2),
        ..Options::default()
    };
    let three = level(&work.0, 1, 3, &options).unwrap();
    assert_eq!(three.roof.as_deref(), Some("hip"));
    assert_eq!(three.doors, 1);
    assert!(three.problems.is_empty(), "{three:?}");
    let out = work.0.join("out");
    assemble(&work.0, &out).unwrap();
    // Side 2 is the one at y = 107.
    let door = city_faces(&out)
        .into_iter()
        .find(|f| f.2 == "Door")
        .unwrap();
    assert!(door.3.iter().all(|p| p[1] > 106.5), "{:?}", door.3);
    let bad = Options {
        door_side: Some(9),
        ..Options::default()
    };
    assert!(level(&work.0, 1, 3, &bad).is_err());
}

#[test]
fn assembly_keeps_levels_and_leaves_dropped_ones_out() {
    let work = Work::new(&[1, 2, 3]);
    for (id, x) in [(1, 100.0), (2, 130.0), (3, 1600.0)] {
        house(&work, id, x);
        all_levels(&work.0, id);
    }
    let out = work.0.join("out");
    let sum = assemble(&work.0, &out).unwrap();
    assert_eq!((sum.count, sum.dropped), (3, 0));
    let lods = |faces: &[(String, String, String, Vec<[f64; 3]>)]| {
        let mut v: Vec<_> = faces.iter().map(|f| (f.0.clone(), f.1.clone())).collect();
        v.sort();
        v.dedup();
        v
    };
    let found = lods(&city_faces(&out));
    assert_eq!(found.len(), 9, "{found:?}");
    // The saved project, which spans two tiles, opens and is clean.
    let saved = Project::open(&std::fs::read(work.0.join("out.hew")).unwrap()).unwrap();
    assert!(
        wangungis_io::cityjson::validate_project(&saved)
            .problems
            .is_empty()
    );

    let file = building_dir(&work.0, 2).join("building.json");
    let mut b: Building = wangungis_automodel::read_json(&file).unwrap();
    b.dropped = Some("a tree".into());
    write_json(&file, &b).unwrap();
    let sum = assemble(&work.0, &out).unwrap();
    assert_eq!((sum.count, sum.dropped), (2, 1));
    assert!(city_faces(&out).iter().all(|f| f.0 != "b2"));
}

#[test]
fn the_order_of_the_jobs_does_not_change_the_result() {
    let run = |parallel: bool| {
        let work = Work::new(&[1, 2, 3]);
        for (id, x) in [(1, 100.0), (2, 130.0), (3, 160.0)] {
            house(&work, id, x);
        }
        if parallel {
            std::thread::scope(|s| {
                for id in [3, 1, 2] {
                    let dir = &work.0;
                    s.spawn(move || all_levels(dir, id));
                }
            });
        } else {
            for id in 1..=3 {
                all_levels(&work.0, id);
            }
        }
        let out = work.0.join("out");
        let mut sum = assemble(&work.0, &out).unwrap();
        (sum.seconds, sum.mean_seconds) = Default::default();
        sum.files.clear();
        (sum, std::fs::read(work.0.join("out.city.json")).unwrap())
    };
    assert_eq!(run(false), run(true));
}

/// An L of two arms of equal area, each with a gable roof: the arm along x has
/// its eave at `EAVE`, the other one `step` higher. With one arm much larger, one
/// roof over both has the smaller median by fitting that arm alone.
fn two_gables(step: f64, rise: f64) -> (Building, Vec<Pt>) {
    let outline = vec![
        [100.0, 100.0],
        [114.0, 100.0],
        [114.0, 106.0],
        [106.0, 106.0],
        [106.0, 120.0],
        [100.0, 120.0],
    ];
    let z = move |x: f64, y: f64| {
        let tent = |v: f64| rise * (1.0 - (v / 3.0 - 1.0).abs());
        if y < 106.0 {
            EAVE + tent(y - 100.0)
        } else {
            EAVE + step + tent(x - 100.0)
        }
    };
    let cloud = points(&outline, z);
    let mut b = building(1, outline);
    b.roof_mid = EAVE + 0.5 * step;
    (b, cloud)
}

const ONE: Options = Options {
    roof: None,
    one_part: true,
    floor_height: None,
    style: None,
    door_side: None,
};

/// How far in plan the farthest corner of any opening is from the outline.
fn openings_off_outline(out: &Path, outline: &[[f64; 2]]) -> f64 {
    let off = |p: &[f64; 3]| {
        (0..outline.len())
            .map(|k| {
                let (a, b) = (outline[k], outline[(k + 1) % outline.len()]);
                let d = [b[0] - a[0], b[1] - a[1]];
                let t = ((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]);
                let t = t.clamp(0.0, 1.0);
                (p[0] - a[0] - t * d[0]).hypot(p[1] - a[1] - t * d[1])
            })
            .fold(f64::INFINITY, f64::min)
    };
    let openings: Vec<_> = city_faces(out)
        .into_iter()
        .filter(|f| f.2 == "Window" || f.2 == "Door")
        .collect();
    assert!(!openings.is_empty());
    openings
        .iter()
        .flat_map(|f| f.3.iter().map(off))
        .fold(0.0, f64::max)
}

#[test]
fn two_gables_at_two_heights_get_a_roof_of_parts() {
    let work = Work::new(&[1]);
    let (b, cloud) = two_gables(3.5, 1.5);
    work.add(&b, &cloud);
    let [one, two, three] = all_levels(&work.0, 1);
    for r in [&one, &two, &three] {
        assert!(r.problems.is_empty(), "{r:?}");
    }
    assert_eq!(two.roof.as_deref(), Some("parts"));
    assert!(two.roof_parts > 1 && two.rmse.is_none(), "{two:?}");
    assert!(
        two.median.unwrap() < 0.05 && two.p90.unwrap() >= two.median.unwrap(),
        "{two:?}"
    );
    assert!(two.flags.is_empty(), "{two:?}");
    assert_eq!(
        (three.roof_parts, three.p90, three.median),
        (two.roof_parts, two.p90, two.median)
    );
    // The step wall between the arms gets none; it ends on the outline.
    assert!(three.windows > 0 && three.doors == 1, "{three:?}");
    let out = work.0.join("out");
    let sum = assemble(&work.0, &out).unwrap();
    assert!(sum.problems.is_empty() && sum.cityjson_skipped == 0);
    assert_eq!(sum.roof_parts.get(&two.roof_parts), Some(&1));
    assert_eq!(
        (sum.roofs.get("parts"), sum.roof_p90_over_1m),
        (Some(&1), 0)
    );
    let far = openings_off_outline(&out, &b.outer);
    assert!(far < 0.5, "{far}");
    let attrs = &city(&out)["CityObjects"]["b1"]["attributes"];
    assert_eq!(attrs["roofType"], "1130", "{attrs}");
    let saved = Project::open(&std::fs::read(work.0.join("out.hew")).unwrap()).unwrap();
    let gml = String::from_utf8(wangungis_io::export(&saved, "gml").unwrap()).unwrap();
    assert!(gml.contains("<bldg:roofType>1130</bldg:roofType>"));
}

#[test]
fn one_part_and_a_forced_kind_give_one_roof() {
    let work = Work::new(&[1]);
    let (b, cloud) = two_gables(3.5, 1.5);
    work.add(&b, &cloud);
    let parts = level(&work.0, 1, 2, &Options::default()).unwrap();
    // Asking LOD 3 for one part remakes LOD 2.
    let three = level(&work.0, 1, 3, &ONE).unwrap();
    let forced = level(
        &work.0,
        1,
        2,
        &Options {
            roof: Some(wangungis_lod::RoofKind::Gable),
            ..Options::default()
        },
    )
    .unwrap();
    for r in [&three, &forced] {
        assert!(r.roof_parts == 1 && r.roof.as_deref() != Some("parts"));
        assert!(r.median.unwrap() > parts.median.unwrap(), "{r:?}");
    }
    assert_eq!(forced.roof.as_deref(), Some("gable"));
    assert!(forced.rmse.is_some());
}

#[test]
fn parts_takes_only_one() {
    let work = Work::new(&[1]);
    house(&work, 1, 100.0);
    let run = |value: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_wangungis-automodel"))
            .args(["lod", "2"])
            .arg(&work.0)
            .args(["all", "--parts", value])
            .output()
            .unwrap()
    };
    let bad = run("two");
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("bad value for --parts"));
    assert!(run("one").status.success());
}

/// A report from before `roof_parts` and `p90` still reads.
#[test]
fn an_older_level_report_still_reads() {
    let mut old = serde_json::to_value(LevelReport::default()).unwrap();
    let map = old.as_object_mut().unwrap();
    map.remove("roof_parts");
    map.remove("p90");
    let read: LevelReport = serde_json::from_value(old).unwrap();
    assert_eq!((read.roof_parts, read.p90), (0, None));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(8))]

    /// Trying parts never leaves a building farther from its points.
    #[test]
    fn parts_never_raise_the_median(step in 0.0f64..5.0, rise in 0.0f64..2.0) {
        let work = Work::new(&[1]);
        let (b, cloud) = two_gables(step, rise);
        work.add(&b, &cloud);
        let one = level(&work.0, 1, 2, &ONE).unwrap();
        let best = level(&work.0, 1, 2, &Options::default()).unwrap();
        prop_assert!(best.median.unwrap() <= one.median.unwrap(), "{best:?} {one:?}");
        prop_assert!(best.problems.is_empty(), "{best:?}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]

    /// Any turned rectangle, of any size and roof, is clean at every level.
    #[test]
    fn turned_rectangles_are_clean(
        w in 3.0f64..25.0,
        d in 3.0f64..25.0,
        angle in 0.0f64..std::f64::consts::TAU,
        rise in 0.0f64..2.5,
    ) {
        let work = Work::new(&[1]);
        let (sin, cos) = angle.sin_cos();
        let outline: Vec<[f64; 2]> = rect(-w / 2.0, -d / 2.0, w, d)
            .iter()
            .map(|p| [200.0 + cos * p[0] - sin * p[1], 200.0 + sin * p[0] + cos * p[1]])
            .collect();
        let z = |x: f64, y: f64| {
            let v = -sin * (x - 200.0) + cos * (y - 200.0);
            EAVE + rise * (1.0 - (2.0 * v / d).abs()).max(0.0)
        };
        work.add(&building(1, outline.clone()), &points(&outline, z));
        for r in all_levels(&work.0, 1) {
            prop_assert!(r.problems.is_empty(), "{:?}", r);
        }
        prop_assert!(assemble(&work.0, &work.0.join("out")).unwrap().problems.is_empty());
    }
}
