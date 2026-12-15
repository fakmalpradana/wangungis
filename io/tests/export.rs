//! Exports read back: geometry where it should be, in every format.

use kernel::{Plane, Point3, Vec3};
use wangungis_geo::Crs;
use wangungis_io::{ExportError, export, sidecars};
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::{Project, TileKey};
use wangungis_tools::Scene;

fn add_box(s: &mut Scene, x: f64, y: f64) {
    let ground =
        Plane::from_point_normal(Point3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0)).unwrap();
    let p = |a: f64, b: f64| Point3::new(x + a, y + b, 0.0);
    let r = [p(0.0, 0.0), p(5.0, 0.0), p(5.0, 4.0), p(0.0, 4.0)];
    let segs: Vec<_> = (0..4).map(|k| (r[k], r[(k + 1) % 4])).collect();
    let drawn = s.draw(None, ground, &segs).unwrap();
    let sk = drawn.sketch.unwrap();
    let region = s.project().tiles[&drawn.tile]
        .extrudable_regions(sk)
        .unwrap()[0];
    s.extrude(drawn.tile, sk, region, 3.0).unwrap();
}

fn obj_bounds(text: &str) -> ([f64; 3], [f64; 3], usize, usize) {
    let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
    let (mut v, mut f) = (0, 0);
    for line in text.lines() {
        let mut w = line.split_whitespace();
        match w.next() {
            Some("v") => {
                v += 1;
                for k in 0..3 {
                    let x: f64 = w.next().unwrap().parse().unwrap();
                    lo[k] = lo[k].min(x);
                    hi[k] = hi[k].max(x);
                }
            }
            Some("f") => {
                f += 1;
                for _ in 0..3 {
                    let i: usize = w.next().unwrap().parse().unwrap();
                    assert!(i >= 1 && i <= v, "index {i} of {v}");
                }
            }
            _ => {}
        }
    }
    (lo, hi, v, f)
}

#[test]
fn obj_places_solids_across_tiles() {
    let mut s = Scene::new(Project::new(None).unwrap());
    add_box(&mut s, 0.0, 0.0);
    add_box(&mut s, 2_000.0, -3_000.0);
    assert!(s.project().occupied().count() > 1);
    let bytes = export(s.project(), "OBJ").unwrap();
    let (lo, hi, _, f) = obj_bounds(std::str::from_utf8(&bytes).unwrap());
    assert_eq!(f, 24, "two boxes of 12 triangles");
    for (got, want) in lo.iter().zip([0.0, -3_000.0, 0.0]) {
        assert!((got - want).abs() < 1e-3, "{lo:?}");
    }
    for (got, want) in hi.iter().zip([2_005.0, 4.0, 3.0]) {
        assert!((got - want).abs() < 1e-3, "{hi:?}");
    }
}

#[test]
fn hew_formats_take_one_tile() {
    let mut s = Scene::new(Project::new(None).unwrap());
    add_box(&mut s, 0.0, 0.0);
    assert!(
        s.project()
            .occupied()
            .map(|(k, _)| *k)
            .eq([TileKey::ORIGIN])
    );
    let stl = export(s.project(), "stl").unwrap();
    // Binary STL: 80 byte header, count, 50 bytes per triangle.
    assert_eq!(u32::from_le_bytes(stl[80..84].try_into().unwrap()), 12);
    assert_eq!(stl.len(), 84 + 12 * 50);
    let glb = export(s.project(), "glb").unwrap();
    assert_eq!(&glb[..4], b"glTF");
    let threemf = export(s.project(), "3mf").unwrap();
    assert_eq!(&threemf[..2], b"PK");
}

/// Every (x, y) of a binary STL's triangle vertices, in meters (the file is in mm).
fn stl_xy(stl: &[u8]) -> Vec<[f32; 2]> {
    let n = u32::from_le_bytes(stl[80..84].try_into().unwrap()) as usize;
    let f = |o: usize| f32::from_le_bytes(stl[o..o + 4].try_into().unwrap()) / 1000.0;
    (0..n)
        .flat_map(|t| (0..3).map(move |k| 84 + t * 50 + 12 + k * 12))
        .map(|o| [f(o), f(o + 4)])
        .collect()
}

fn range(v: impl Iterator<Item = f32>) -> (f32, f32) {
    v.fold((f32::MAX, f32::MIN), |(l, h), x| (l.min(x), h.max(x)))
}

/// Min and max of every POSITION accessor in a GLB's JSON chunk, as Hew wrote them (Y up).
fn glb_position_bounds(glb: &[u8]) -> ([f64; 3], [f64; 3]) {
    let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    assert_eq!(&glb[16..20], b"JSON");
    let json: serde_json::Value = serde_json::from_slice(&glb[20..20 + len]).unwrap();
    let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
    for prim in json["meshes"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["primitives"].as_array().unwrap())
    {
        let acc = &json["accessors"][prim["attributes"]["POSITION"].as_u64().unwrap() as usize];
        for k in 0..3 {
            lo[k] = lo[k].min(acc["min"][k].as_f64().unwrap());
            hi[k] = hi[k].max(acc["max"][k].as_f64().unwrap());
        }
    }
    (lo, hi)
}

fn assert_near(got: &[f64], want: [f64; 3]) {
    for (g, w) in got.iter().zip(want) {
        assert!((g - w).abs() < 1e-3, "{got:?} vs {want:?}");
    }
}

#[test]
fn hew_formats_merge_tiles() {
    let mut s = Scene::new(Project::new(None).unwrap());
    add_box(&mut s, 0.0, 0.0);
    add_box(&mut s, 2_000.0, 3_000.0);
    assert!(s.project().tiles.contains_key(&TileKey { i: 2, j: 3 }));
    let stl = export(s.project(), "stl").unwrap();
    assert_eq!(u32::from_le_bytes(stl[80..84].try_into().unwrap()), 24);
    let xy = stl_xy(&stl);
    let (xl, xh) = range(xy.iter().map(|p| p[0]));
    let (yl, yh) = range(xy.iter().map(|p| p[1]));
    assert!(xl.abs() < 1e-3 && (xh - 2_005.0).abs() < 1e-3, "{xl} {xh}");
    assert!(yl.abs() < 1e-3 && (yh - 3_004.0).abs() < 1e-3, "{yl} {yh}");

    // GLB is Y up: local (x, y, z) = (gx, -gz, gy).
    let (lo, hi) = glb_position_bounds(&export(s.project(), "glb").unwrap());
    assert_near(&[lo[0], -hi[2], lo[1]], [0.0, 0.0, 0.0]);
    assert_near(&[hi[0], -lo[2], hi[1]], [2_005.0, 3_004.0, 3.0]);

    // Hew stores the 3MF entries, so the unit is readable in the raw bytes.
    let threemf = export(s.project(), "3mf").unwrap();
    assert_eq!(&threemf[..2], b"PK");
    let unit = b"unit=\"meter\"";
    assert!(threemf.windows(unit.len()).any(|w| w == unit));
}

#[test]
fn a_lone_tile_off_the_origin_keeps_its_place() {
    let mut s = Scene::new(Project::new(None).unwrap());
    add_box(&mut s, 2_000.0, 0.0);
    // The blank origin tile is skipped in the merge.
    assert!(s.project().single().is_none());
    let xy = stl_xy(&export(s.project(), "stl").unwrap());
    assert!(
        xy.iter()
            .all(|p| (2_000.0 - 1e-3..=2_005.0 + 1e-3).contains(&p[0]))
    );
}

#[test]
fn a_tile_forty_kilometres_out_exports() {
    let mut s = Scene::new(Project::new(None).unwrap());
    add_box(&mut s, 0.0, 0.0);
    add_box(&mut s, 40_000.0, 0.0);
    assert!(s.project().tiles.contains_key(&TileKey { i: 40, j: 0 }));
    for f in ["stl", "glb", "3mf"] {
        assert!(export(s.project(), f).is_ok(), "{f}");
    }
    // f32 at 40 km: about 4 mm.
    let (_, xh) = range(
        stl_xy(&export(s.project(), "stl").unwrap())
            .iter()
            .map(|p| p[0]),
    );
    assert!((xh - 40_005.0).abs() < 0.01, "{xh}");
}

#[test]
fn gltf_is_not_a_format() {
    let mut s = Scene::new(Project::new(None).unwrap());
    add_box(&mut s, 0.0, 0.0);
    assert!(matches!(
        export(s.project(), "gltf"),
        Err(ExportError::UnknownFormat)
    ));
    assert!(!wangungis_io::FORMATS.contains(&"gltf"));
}

fn with_origin() -> Project {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [434_000.123_456_789, 9_312_345.987_654_32, 12.5],
    };
    Project::new(Some(origin)).unwrap()
}

#[test]
fn sidecars_follow_the_origin() {
    let mut s = Scene::new(with_origin());
    add_box(&mut s, 0.0, 0.0);
    assert!(sidecars(&Project::new(None).unwrap(), "obj").is_empty());
    for f in ["cityjson", "dwg"] {
        assert!(sidecars(s.project(), f).is_empty(), "{f}");
    }
    let side = sidecars(s.project(), "OBJ");
    assert_eq!(
        side.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        [".prj", ".origin.json"]
    );
    let crs = Crs::from_wkt(std::str::from_utf8(&side[0].1).unwrap()).unwrap();
    assert_eq!(crs.epsg(), Some(32749));
    let json: serde_json::Value = serde_json::from_slice(&side[1].1).unwrap();
    assert_eq!(json["epsg"], 32749);
    assert_eq!(json["unit"], "m");
    assert_eq!(json["up"], "z");
    let got: Vec<f64> = json["origin"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    assert_eq!(got, s.project().origin.unwrap().origin);
    let glb: serde_json::Value =
        serde_json::from_slice(&sidecars(s.project(), "glb")[1].1).unwrap();
    assert_eq!(glb["up"], "y");
    assert_eq!(glb["world"], "origin + (x, -z, y)");
    let stl: serde_json::Value =
        serde_json::from_slice(&sidecars(s.project(), "stl")[1].1).unwrap();
    assert_eq!(stl["unit"], "mm");
}

#[test]
fn a_non_finite_origin_gives_no_sidecars() {
    for bad in [f64::NAN, f64::INFINITY] {
        let origin = ProjectOrigin {
            epsg: 32749,
            origin: [1.0, bad, 3.0],
        };
        let project = Project {
            origin: Some(origin),
            ..Project::new(None).unwrap()
        };
        assert!(sidecars(&project, "obj").is_empty());
    }
}

#[test]
fn an_epsg_without_wkt_keeps_the_origin_file() {
    let origin = ProjectOrigin {
        epsg: 70_000,
        origin: [1.0, 2.0, 3.0],
    };
    let project = Project {
        origin: Some(origin),
        ..Project::new(None).unwrap()
    };
    let side = sidecars(&project, "stl");
    assert_eq!(
        side.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        [".origin.json"]
    );
}

#[test]
fn nothing_or_nonsense_is_refused() {
    let empty = Project::new(None).unwrap();
    for f in ["obj", "stl", "glb"] {
        assert!(
            matches!(export(&empty, f), Err(ExportError::NothingToExport)),
            "{f}"
        );
    }
    assert!(matches!(
        export(&empty, "dwg"),
        Err(ExportError::UnknownFormat)
    ));
}
