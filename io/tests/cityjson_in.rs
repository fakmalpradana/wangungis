//! The CityJSON reader, one test per rule of `io/SPEC.md`, on hand-made files
//! (the 3D BAG layout with our own values), a round trip through our writer,
//! and fuzzing (`PROPTEST_CASES` raises the number of cases).

mod common;

use std::cell::Cell;
use std::collections::BTreeSet;

use common::*;
use proptest::prelude::*;
use serde_json::{Value, json};
use wangungis_geo::{Crs, Transformer};
use wangungis_io::cityjson_in::{
    CityBuilding, CityJsonError, CityModel, CitySolid, Limits, RawWhy, Skip, read_cityjson,
    read_with_limits,
};
use wangungis_io::export_cityjson;
use wangungis_scene::ProjectOrigin;

const NEVER: &dyn Fn() -> bool = &|| false;

/// Corners of the fixture box in mm: bottom 0..4, top 4..8. Corner 6 is 0.5 m
/// higher than the others of the top when `warped`.
fn box_corners(warped: bool) -> Vec<[i64; 3]> {
    let top = if warped { 3500 } else { 3000 };
    vec![
        [0, 0, 0],
        [10_000, 0, 0],
        [10_000, 8_000, 0],
        [0, 8_000, 0],
        [0, 0, 3000],
        [10_000, 0, 3000],
        [10_000, 8_000, top],
        [0, 8_000, 3000],
    ]
}

/// Outward rings of the box: ground, roof, four walls.
fn box_faces(base: usize) -> Value {
    let f = [
        [0, 3, 2, 1],
        [4, 5, 6, 7],
        [0, 1, 5, 4],
        [1, 2, 6, 5],
        [2, 3, 7, 6],
        [3, 0, 4, 7],
    ];
    json!(f.map(|r| [r.map(|i| i + base)]))
}

fn solid(lod: &str, base: usize) -> Value {
    json!({
        "type": "Solid",
        "lod": lod,
        "boundaries": [box_faces(base)],
        "semantics": {
            "surfaces": [
                {"type": "GroundSurface"},
                {"type": "RoofSurface", "slope": 2.5, "note": "made up"},
                {"type": "WallSurface"}
            ],
            "values": [[0, 1, 2, 2, 2, null]]
        }
    })
}

/// A building of the 3D BAG layout: LOD 0 and attributes on the `Building`,
/// solids at 1.2, 1.3 and 2.2 on its `BuildingPart`; the 2.2 roof is not flat.
fn fixture() -> Value {
    let mut vertices = box_corners(false);
    vertices.extend(box_corners(true));
    json!({
        "type": "CityJSON",
        "version": "2.0",
        "transform": {"scale": [0.001, 0.001, 0.001], "translate": [120000.0, 480000.0, -2.0]},
        "metadata": {"referenceSystem": "https://www.opengis.net/def/crs/EPSG/0/7415"},
        "CityObjects": {
            "made-up-1": {
                "type": "Building",
                "attributes": {
                    "year": 1999, "height": 6.5, "name": "a", "listed": false,
                    "gone": null, "tags": ["x", 2], "more": {"deep": [true]}
                },
                "children": ["made-up-1-0"],
                "geometry": [{"type": "MultiSurface", "lod": "0", "boundaries": [[[0, 3, 2, 1]]]}]
            },
            "made-up-1-0": {
                "type": "BuildingPart",
                "parents": ["made-up-1"],
                "geometry": [solid("1.2", 0), solid("1.3", 0), solid("2.2", 8)]
            }
        },
        "vertices": vertices
    })
}

fn bytes(v: &Value) -> Vec<u8> {
    serde_json::to_vec(v).unwrap()
}

fn read(v: &Value) -> CityModel {
    read_cityjson(&bytes(v), NEVER).unwrap()
}

fn fail(v: &Value) -> CityJsonError {
    read_cityjson(&bytes(v), NEVER).unwrap_err()
}

fn broken(v: &Value) {
    assert!(matches!(fail(v), CityJsonError::Broken(_)), "{:?}", fail(v));
}

/// One `Building` with `geometry` on the box vertices.
fn one(geometry: Value) -> Value {
    let mut v = fixture();
    v["CityObjects"] = json!({"b": {"type": "Building", "geometry": [geometry]}});
    v
}

fn rd() -> Crs {
    Crs::from_epsg(28992).unwrap()
}

fn origin() -> ProjectOrigin {
    ProjectOrigin {
        epsg: 28992,
        origin: [120_000.0, 480_000.0, -2.0],
    }
}

fn all(buildings: &[CityBuilding]) -> impl Iterator<Item = &CityBuilding> {
    buildings
        .iter()
        .flat_map(|b| std::iter::once(b).chain(&b.parts))
}

#[test]
fn reads_the_bag_layout_in_both_versions() {
    for version in ["1.1", "2.0"] {
        let mut v = fixture();
        v["version"] = json!(version);
        let m = read(&v);
        assert_eq!(m.buildings.len(), 1);
        let b = &m.buildings[0];
        assert_eq!(
            (b.id.as_str(), b.solids.len(), b.raw.len()),
            ("made-up-1", 0, 1)
        );
        assert_eq!(b.raw[0].geometry["lod"], "0");
        assert_eq!(b.raw[0].vertices.len(), 4);
        assert_eq!(
            b.attrs,
            *v["CityObjects"]["made-up-1"]["attributes"]
                .as_object()
                .unwrap()
        );
        assert!(b.attrs["year"].is_i64() && b.attrs["height"].is_f64());
        let part = &b.parts[0];
        let lods: Vec<_> = part.solids.iter().map(|s| s.lod.as_str()).collect();
        assert_eq!(lods, ["1.2", "1.3", "2.2"]);
        let s = &part.solids[2];
        assert_eq!(
            (s.positions.len(), s.faces.len(), s.surfaces.len()),
            (8, 6, 3)
        );
        assert_eq!(s.surfaces[1]["slope"], 2.5);
        let of: Vec<_> = s.faces.iter().map(|f| f.surface).collect();
        assert_eq!(of, [Some(0), Some(1), Some(2), Some(2), Some(2), None]);
        assert!(s.faces.iter().all(|f| f.triangles.is_empty()));
        assert_eq!(
            m.bounds.unwrap(),
            ([120_000.0, 480_000.0, -2.0], [120_010.0, 480_008.0, 1.5])
        );
        assert_eq!(m.report, Default::default());
    }
}

#[test]
fn compound_crs_places_like_its_horizontal_part() {
    let compound = Crs::from_epsg(7415).unwrap();
    assert!(compound.is_projected_metric());
    for p in [
        [120_000.0, 480_000.0],
        [10_000.0, 300_000.0],
        [270_000.0, 620_000.0],
    ] {
        let mut q = [p];
        Transformer::new(&compound, &rd())
            .transform(&mut q)
            .unwrap();
        assert!((q[0][0] - p[0]).hypot(q[0][1] - p[1]) < 1e-3, "{q:?}");
    }
    let m = read(&fixture());
    assert_eq!(m.crs.as_ref().unwrap().epsg(), Some(7415));
    assert_eq!(m.project_crs().unwrap().epsg(), Some(28992));
}

#[test]
fn reference_systems() {
    let with = |name: Value| {
        let mut v = fixture();
        v["metadata"]["referenceSystem"] = name;
        read(&v)
    };
    for name in [
        "urn:ogc:def:crs:EPSG::28992",
        "http://www.opengis.net/def/crs/EPSG/0/28992",
    ] {
        let m = with(json!(name));
        assert_eq!(m.crs.as_ref().unwrap().epsg(), Some(28992));
        assert_eq!(m.project_crs().unwrap().epsg(), Some(28992));
    }
    let m = with(json!("https://www.opengis.net/def/crs/OGC/1.3/CRS84"));
    assert_eq!(m.crs.as_ref().unwrap().epsg(), Some(4326));
    assert!(m.project_crs().is_none());
    for name in [
        json!("https://www.opengis.net/def/crs/EPSG/0/999999"),
        json!("RD New"),
        json!(5),
    ] {
        let m = with(name);
        assert!(m.crs.is_none() && m.crs_error.is_some());
        assert_eq!(m.buildings.len(), 1);
    }
    let mut v = fixture();
    v.as_object_mut().unwrap().remove("metadata");
    let m = read(&v);
    assert!(m.crs.is_none() && m.crs_error.is_none());
    assert_eq!(
        m.to_local(&rd(), &origin(), NEVER).unwrap_err(),
        CityJsonError::NoCrs
    );
}

#[test]
fn to_local_moves_and_splits_what_is_not_flat() {
    let m = read(&fixture());
    let file = m.buildings.clone();
    let l = m.to_local(&rd(), &origin(), NEVER).unwrap();
    assert_eq!(l.report, Default::default());
    for (a, b) in all(&file).zip(all(&l.buildings)) {
        for (s, t) in a.solids.iter().zip(&b.solids) {
            for (p, q) in s.positions.iter().zip(&t.positions) {
                for k in 0..3 {
                    assert!((p[k] - origin().origin[k] - q[k]).abs() < 1e-9);
                }
            }
            for (f, g) in s.faces.iter().zip(&t.faces) {
                assert_eq!(f.rings, g.rings);
            }
        }
        for (r, s) in a.raw.iter().zip(&b.raw) {
            assert_eq!(r.geometry, s.geometry);
            assert_eq!(s.vertices[0], [0.0, 0.0, 0.0]);
        }
    }
    let solids = &l.buildings[0].parts[0].solids;
    for s in &solids[..2] {
        assert!(s.faces.iter().all(|f| f.triangles.is_empty()));
    }
    let split: Vec<_> = solids[2].faces.iter().map(|f| f.triangles.len()).collect();
    assert_eq!(split, [0, 2, 0, 0, 0, 0]);
    closed(&solids[2]);
}

/// Every directed edge of what is drawn has its opposite, once each.
fn closed(s: &CitySolid) {
    let mut edges = BTreeSet::new();
    for f in &s.faces {
        let loops: Vec<Vec<usize>> = if f.triangles.is_empty() {
            f.rings.clone()
        } else {
            f.triangles.iter().map(|t| t.to_vec()).collect()
        };
        for r in loops {
            for k in 0..r.len() {
                assert!(edges.insert((r[k], r[(k + 1) % r.len()])), "edge twice");
            }
        }
    }
    // Diagonals are used both ways by the two triangles of a face.
    assert!(edges.iter().all(|&(a, b)| edges.contains(&(b, a))));
}

#[test]
fn a_holed_face_that_is_not_flat_is_split() {
    // A slab with a square shaft; one outer top corner raised.
    let ring = |x: i64, y: i64, z: i64| [[x, y, z], [-x, y, z], [-x, -y, z], [x, -y, z]];
    let mut vertices: Vec<[i64; 3]> = Vec::new();
    vertices.extend(ring(4000, 4000, 0));
    vertices.extend(ring(4000, 4000, 1000));
    vertices.extend(ring(1000, 1000, 0));
    vertices.extend(ring(1000, 1000, 1000));
    vertices[4][2] = 1200;
    let mut faces = vec![
        json!([[4, 5, 6, 7], [15, 14, 13, 12]]),
        json!([[3, 2, 1, 0], [8, 9, 10, 11]]),
    ];
    for k in 0..4 {
        let n = (k + 1) % 4;
        faces.push(json!([[k, n, n + 4, k + 4]]));
        faces.push(json!([[n + 8, k + 8, k + 12, n + 12]]));
    }
    let mut v = one(json!({"type": "Solid", "lod": "2", "boundaries": [faces]}));
    v["vertices"] = json!(vertices);
    let m = read(&v);
    assert_eq!(m.report, Default::default());
    let l = m.to_local(&rd(), &origin(), NEVER).unwrap();
    assert_eq!(l.report, Default::default());
    let s = &l.buildings[0].solids[0];
    assert_eq!(s.faces[0].triangles.len(), 8);
    assert!(s.faces[1..].iter().all(|f| f.triangles.is_empty()));
    closed(s);
}

#[test]
fn a_face_the_kernel_has_no_plane_for_is_kept_raw() {
    let mut v = one(solid("2", 0));
    v["transform"]["scale"] = json!([1e-12, 1e-12, 1e-12]);
    let m = read(&v);
    assert_eq!(m.buildings[0].solids.len(), 1);
    let l = m.to_local(&rd(), &origin(), NEVER).unwrap();
    assert_eq!(l.report.raw_solids, [("b".into(), RawWhy::Unsplittable)]);
    assert_eq!(l.report.skipped_buildings, [("b".into(), Skip::NoSolid)]);
    assert!(l.buildings.is_empty());
}

#[test]
fn a_raw_form_of_a_solid_reads_back_as_that_solid() {
    let m = read(&fixture());
    let s = m.buildings[0].parts[0].solids[2].clone();
    let raw = s.clone().into_raw();
    let mut v = one(raw.geometry);
    // Whole millimeters again, from the fixture's translate.
    v["vertices"] = json!(
        raw.vertices
            .iter()
            .map(|p| [
                ((p[0] - 120_000.0) * 1000.0).round() as i64,
                ((p[1] - 480_000.0) * 1000.0).round() as i64,
                ((p[2] + 2.0) * 1000.0).round() as i64,
            ])
            .collect::<Vec<_>>()
    );
    assert_eq!(read(&v).buildings[0].solids[0], s);
}

#[test]
fn other_crs_is_transformed_and_z_is_only_moved() {
    let m = read(&fixture());
    let utm = Crs::from_epsg(32631).unwrap();
    let mut o = [[120_000.0, 480_000.0]];
    Transformer::new(&rd(), &utm).transform(&mut o).unwrap();
    let origin = ProjectOrigin {
        epsg: 32631,
        origin: [o[0][0], o[0][1], -2.0],
    };
    let l = m.to_local(&utm, &origin, NEVER).unwrap();
    let p = &l.buildings[0].parts[0].solids[0].positions;
    assert!(p.iter().all(|p| p[0].abs() < 20.0 && p[1].abs() < 20.0));
    assert!(p.iter().all(|p| p[2] == 0.0 || (p[2] - 3.0).abs() < 1e-9));
}

#[test]
fn to_local_refuses_and_skips() {
    let m = read(&fixture());
    assert!(matches!(
        m.clone().to_local(&Crs::wgs84(), &origin(), NEVER),
        Err(CityJsonError::ProjectCrs(_))
    ));
    assert_eq!(
        m.clone().to_local(&rd(), &origin(), &|| true).unwrap_err(),
        CityJsonError::Cancelled
    );
    // A second building 100 km east: only it is left out.
    let mut v = fixture();
    let mut far: Vec<[i64; 3]> = box_corners(false);
    far.iter_mut().for_each(|p| p[0] += 100_000_000);
    v["vertices"]
        .as_array_mut()
        .unwrap()
        .extend(far.iter().map(|p| json!(p)));
    v["CityObjects"]["z-far"] = json!({"type": "Building", "geometry": [solid("2", 16)]});
    let l = read(&v).to_local(&rd(), &origin(), NEVER).unwrap();
    assert_eq!(l.buildings.len(), 1);
    assert_eq!(
        l.report.skipped_buildings,
        [("z-far".into(), Skip::OutOfProject)]
    );
    // Latitude 480000 is no latitude.
    let mut v = fixture();
    v["metadata"]["referenceSystem"] = json!("urn:ogc:def:crs:EPSG::4326");
    let l = read(&v).to_local(&rd(), &origin(), NEVER).unwrap();
    assert_eq!(
        l.report.skipped_buildings,
        [("made-up-1".into(), Skip::Transform)]
    );
}

#[test]
fn header_errors_name_what_was_found() {
    let set = |key: &str, value: Value| {
        let mut v = fixture();
        v[key] = value;
        fail(&v)
    };
    for version in [json!("1.0"), json!("3.0"), json!(2.0), Value::Null] {
        assert!(matches!(set("version", version), CityJsonError::Version(_)));
    }
    assert_eq!(
        set("version", json!("1.0")),
        CityJsonError::Version("1.0".into())
    );
    assert_eq!(
        set("type", json!("CityJSONFeature")),
        CityJsonError::NotCityJson("CityJSONFeature".into())
    );
    let mut v = fixture();
    v.as_object_mut().unwrap().remove("transform");
    assert_eq!(fail(&v), CityJsonError::NoTransform);
    let mut seq = bytes(&fixture());
    seq.extend_from_slice(b"\n{\"type\":\"CityJSONFeature\"}\n");
    assert_eq!(
        read_cityjson(&seq, NEVER).unwrap_err(),
        CityJsonError::Sequence
    );
    for text in [&b""[..], b"nonsense", b"[1]", b"{\"type\":"] {
        assert!(matches!(
            read_cityjson(text, NEVER),
            Err(CityJsonError::Json(_))
        ));
    }
    let deep = |n: usize| {
        let text = String::from_utf8(bytes(&fixture())).unwrap();
        let nest = format!("{}{}", "[".repeat(n), "]".repeat(n));
        text.replace("\"tags\":[\"x\",2]", &format!("\"tags\":{nest}"))
    };
    read_cityjson(deep(100).as_bytes(), NEVER).unwrap();
    let e = read_cityjson(deep(100_000).as_bytes(), NEVER).unwrap_err();
    assert!(matches!(e, CityJsonError::Json(m) if m.contains("recursion")));
}

#[test]
fn hierarchy() {
    let part = |parents: &[&str]| json!({"type": "BuildingPart", "parents": parents, "geometry": [solid("2", 0)]});
    let with = |objects: Value| {
        let mut v = fixture();
        v["CityObjects"] = objects;
        v
    };
    // Parts before their building, a part of a part, an orphan, a part of the
    // orphan, a part without a solid, and children that disagree.
    let m = read(&with(json!({
        "deep": part(&["p"]),
        "p": part(&["b"]),
        "b": {"type": "Building", "children": ["p", "bare", "nowhere"]},
        "lost": part(&["missing"]),
        "under-lost": part(&["lost"]),
        "bare": {"type": "BuildingPart", "parents": ["b"], "attributes": {"k": 1}},
    })));
    let ids = |b: &CityBuilding| b.parts.iter().map(|p| p.id.clone()).collect::<Vec<_>>();
    let heads: Vec<_> = m.buildings.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(heads, ["b", "lost"]);
    assert_eq!(ids(&m.buildings[0]), ["bare", "deep", "p"]);
    assert_eq!(ids(&m.buildings[1]), ["under-lost"]);
    assert!(m.buildings[0].parts[0].solids.is_empty());
    assert_eq!(m.report.orphans, ["lost"]);
    assert_eq!(m.report.flattened, 2);
    // `b` lists a missing child; `deep` and `under-lost` are not listed by
    // their parents; `lost` names a parent that is not there.
    assert_eq!(m.report.mismatched, ["b", "deep", "lost", "under-lost"]);

    for objects in [
        json!({"a": part(&["a"])}),
        json!({"a": part(&["b"]), "b": part(&["c"]), "c": part(&["a"])}),
        json!({"b": {"type": "Building"}, "a": part(&["b", "c"]), "c": part(&["a"])}),
    ] {
        assert!(matches!(fail(&with(objects)), CityJsonError::Cycle(_)));
    }

    // Parts that share only a group are not parts of each other.
    let m = read(&with(json!({
        "a": part(&["g"]),
        "g": {"type": "CityObjectGroup"},
        "b": part(&["g"]),
        "under-b": part(&["b"]),
    })));
    let heads: Vec<_> = m.buildings.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(heads, ["a", "b"]);
    assert_eq!(ids(&m.buildings[1]), ["under-b"]);
    assert_eq!(m.report.orphans, ["a", "b"]);

    // A building without any solid, parts included, is skipped.
    let m = read(&with(json!({
        "empty": {"type": "Building", "children": ["e"]},
        "e": {"type": "BuildingPart", "parents": ["empty"]},
    })));
    assert!(m.buildings.is_empty() && m.bounds.is_none());
    assert_eq!(
        m.report.skipped_buildings,
        [("empty".into(), Skip::NoSolid)]
    );
}

#[test]
fn the_order_is_the_files() {
    let text = String::from_utf8(bytes(&fixture())).unwrap();
    let start = text.find("\"CityObjects\":").unwrap();
    let end = text.find("\"metadata\":").unwrap();
    let geometry = solid("2", 0).to_string();
    let objects: Vec<_> = ["z", "a", "m"]
        .map(|id| format!("\"{id}\":{{\"type\":\"Building\",\"geometry\":[{geometry}]}}"))
        .into();
    let text = format!(
        "{}\"CityObjects\":{{{}}},{}",
        &text[..start],
        objects.join(","),
        &text[end..]
    );
    let m = read_cityjson(text.as_bytes(), NEVER).unwrap();
    let ids: Vec<_> = m.buildings.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(ids, ["z", "a", "m"]);
}

#[test]
fn a_long_chain_of_parts_is_walked_once() {
    let mut objects = serde_json::Map::new();
    objects.insert("0".into(), json!({"type": "Building"}));
    for i in 1..20_000 {
        objects.insert(
            i.to_string(),
            json!({"type": "BuildingPart", "parents": [(i - 1).to_string()]}),
        );
    }
    let mut v = fixture();
    v["CityObjects"] = objects.into();
    assert_eq!(read(&v).report.skipped_buildings.len(), 1);
}

#[test]
fn what_is_not_drawn_is_kept_or_counted() {
    let mut v = fixture();
    let surfaces = json!([[[0, 3, 2, 1]]]);
    let shell = box_faces(0);
    let mut textured = solid("2", 0);
    textured["material"] = json!({});
    textured["texture"] = json!({});
    let mut numbered = solid("2", 0);
    numbered["lod"] = json!(2.2);
    v["CityObjects"] = json!({
        "b": {"type": "Building", "address": [{}], "geometry": [
            textured,
            numbered,
            solid("0", 0),
            solid("4", 0),
            {"type": "Solid", "lod": "2", "boundaries": [shell, box_faces(8)]},
            {"type": "MultiSurface", "lod": "2", "boundaries": surfaces},
            {"type": "CompositeSurface", "lod": "2", "boundaries": surfaces},
            {"type": "MultiSolid", "lod": "2", "boundaries": [[shell]]},
            {"type": "CompositeSolid", "lod": "2", "boundaries": [[shell]]},
            {"type": "GeometryInstance", "template": 0, "boundaries": [0]},
        ]},
        "i": {"type": "BuildingInstallation", "parents": ["b"]},
        "r": {"type": "Road"},
        "x": {"type": "+Thing"},
    });
    let m = read(&v);
    let b = &m.buildings[0];
    let drawn: Vec<_> = b.solids.iter().map(|s| s.lod.as_str()).collect();
    assert_eq!(drawn, ["2", "2.2"]);
    let kept: Vec<_> = b
        .raw
        .iter()
        .map(|r| {
            (
                r.geometry["type"].as_str().unwrap(),
                r.geometry["lod"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        kept,
        [
            ("Solid", "0"),
            ("Solid", "4"),
            ("Solid", "2"),
            ("MultiSurface", "2"),
            ("CompositeSurface", "2")
        ]
    );
    // The two shells share seven points.
    assert_eq!(b.raw[2].vertices.len(), 9);
    assert_eq!(b.raw[0].geometry["semantics"], solid("0", 0)["semantics"]);
    assert_eq!(m.report.raw_solids, [("b".into(), RawWhy::InnerShells)]);
    let count = |m: &std::collections::BTreeMap<String, usize>| {
        m.iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        count(&m.report.skipped_geometries),
        [
            "CompositeSolid 1",
            "GeometryInstance 1",
            "MultiSolid 1",
            "address 1",
            "material 1",
            "texture 1"
        ]
    );
    assert_eq!(
        count(&m.report.skipped_objects),
        ["+Thing 1", "BuildingInstallation 1", "Road 1"]
    );
}

#[test]
fn solids_that_are_not_sound_are_kept_raw() {
    let why = |faces: Value| {
        let mut v = fixture();
        v["CityObjects"] = json!({"b": {"type": "Building", "geometry": [
            {"type": "Solid", "lod": "2", "boundaries": [faces]},
            solid("1", 0),
        ]}});
        let m = read(&v);
        assert_eq!(m.buildings[0].raw.len(), 1);
        m.report.raw_solids[0].1
    };
    let edit = |face: usize, ring: Value| {
        let mut f = box_faces(0);
        f[face] = ring;
        f
    };
    let mut open = box_faces(0);
    open.as_array_mut().unwrap().pop();
    assert_eq!(why(open), RawWhy::Invalid(302));
    assert_eq!(why(json!([])), RawWhy::Invalid(301));
    assert_eq!(why(edit(0, json!([[0, 1]]))), RawWhy::ShortRing);
    assert_eq!(why(edit(0, json!([]))), RawWhy::ShortRing);
    assert_eq!(why(edit(0, json!([[0, 3, 3, 1]]))), RawWhy::Invalid(102));
    assert_eq!(why(edit(0, json!([[0, 1, 2, 3]]))), RawWhy::Invalid(307));
    // Inside out as a whole.
    let inward: Vec<Value> = box_faces(0)
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            let mut r = f[0].as_array().unwrap().clone();
            r.reverse();
            json!([r])
        })
        .collect();
    assert_eq!(why(json!(inward)), RawWhy::Invalid(307));
}

#[test]
fn a_mirroring_transform_turns_the_rings() {
    let mut v = one(solid("2", 0));
    v["transform"]["scale"] = json!([-0.001, 0.001, 0.001]);
    // In the world the box is now inside out.
    assert_eq!(
        read(&v).report.raw_solids,
        [("b".into(), RawWhy::Invalid(307))]
    );
    v["transform"]["scale"] = json!([-0.001, -0.001, 0.001]);
    assert_eq!(read(&v).buildings[0].solids.len(), 1);
}

#[test]
fn semantic_values() {
    let with = |values: Value| {
        let mut g = solid("2", 0);
        g["semantics"]["values"] = values;
        one(g)
    };
    for values in [json!(null), json!([null])] {
        let m = read(&with(values));
        assert!(
            m.buildings[0].solids[0]
                .faces
                .iter()
                .all(|f| f.surface.is_none())
        );
    }
    for values in [
        json!([[0, 1, 2, 3, 0, 0]]),
        json!([[0, 1, 2, -1, 0, 0]]),
        json!([[0, 1]]),
        json!([0, 1, 2, 2, 2, 2]),
        json!([null, null]),
        json!("x"),
    ] {
        broken(&with(values));
    }
    for semantics in [json!({}), json!({"surfaces": [1], "values": null})] {
        let mut g = solid("2", 0);
        g["semantics"] = semantics;
        broken(&one(g));
    }
    // Out of range breaks a file also in what is only kept.
    broken(&one(json!({
        "type": "MultiSurface", "lod": "2", "boundaries": [[[0, 1, 2]]],
        "semantics": {"surfaces": [], "values": [0]}
    })));
    // So do values that do not match its faces.
    let kept = |values: Value| {
        one(json!({
            "type": "MultiSurface", "lod": "2",
            "boundaries": [[[0, 1, 2]], [[0, 2, 3]]],
            "semantics": {"surfaces": [{"type": "RoofSurface"}], "values": values}
        }))
    };
    for values in [json!([0]), json!(0), json!([[0, 0]]), json!([0, 0, 0])] {
        broken(&kept(values));
    }
    read(&kept(json!([0, null])));
    read(&kept(json!(null)));
}

#[test]
fn broken_files_are_refused() {
    let set = |pointer: &str, value: Value| {
        let mut v = fixture();
        *v.pointer_mut(pointer).unwrap() = value;
        v
    };
    for index in [json!(16), json!(-1), json!(1.5), json!("0"), json!(null)] {
        broken(&set(
            "/CityObjects/made-up-1/geometry/0/boundaries/0/0/0",
            index,
        ));
    }
    broken(&set(
        "/CityObjects/made-up-1/geometry/0/boundaries",
        json!([[0, 1, 2]]),
    ));
    broken(&set("/CityObjects/made-up-1/geometry", json!(3)));
    broken(&set("/CityObjects/made-up-1/attributes", json!([1])));
    broken(&set("/CityObjects/made-up-1", json!(3)));
    broken(&set("/transform/scale", json!([0.0, 1.0, 1.0])));
    broken(&set("/transform/translate", json!([0.0, 1.0])));
    broken(&set("/transform/scale", json!([1e308, 1e308, 1e308])));
    for vertex in [
        json!([0.5, 0, 0]),
        json!([0, 0]),
        json!([0, 0, 0, 0]),
        json!([i64::MAX, 0, 0]),
    ] {
        assert!(matches!(
            fail(&set("/vertices/0", vertex)),
            CityJsonError::Json(_)
        ));
    }
    let twice = String::from_utf8(bytes(&fixture()))
        .unwrap()
        .replace("\"made-up-1-0\":", "\"made-up-1\":");
    assert!(matches!(
        read_cityjson(twice.as_bytes(), NEVER),
        Err(CityJsonError::Broken(_))
    ));
}

#[test]
fn limits_and_cancel() {
    let text = bytes(&fixture());
    let under = |limits: Limits| read_with_limits(&text, &limits, NEVER);
    let at = Limits {
        bytes: text.len(),
        vertices: 16,
        objects: 2,
        face_corners: 4,
    };
    assert_eq!(under(at).unwrap().report, Default::default());
    for (limits, what) in [
        (
            Limits {
                bytes: at.bytes - 1,
                ..at
            },
            "bytes",
        ),
        (Limits { vertices: 15, ..at }, "vertices"),
        (Limits { objects: 1, ..at }, "city objects"),
    ] {
        assert_eq!(under(limits).unwrap_err(), CityJsonError::TooLarge(what));
    }
    let m = under(Limits {
        face_corners: 3,
        ..at
    })
    .unwrap();
    assert!(
        m.report
            .raw_solids
            .iter()
            .all(|r| r.1 == RawWhy::TooComplex)
    );
    assert_eq!(m.report.raw_solids.len(), 3);
    // Cancelled at whichever look.
    for after in 0..6 {
        let calls = Cell::new(0);
        let cancel = || {
            calls.set(calls.get() + 1);
            calls.get() > after
        };
        match read_cityjson(&text, &cancel) {
            Ok(_) => assert!(calls.get() <= after),
            Err(e) => assert_eq!(e, CityJsonError::Cancelled),
        }
    }
    assert!(read_cityjson(&text, &|| true).is_err());
}

#[test]
fn our_export_reads_back() {
    let house = lod_house();
    for scene in [house.s, roofed(), lod3_house()] {
        let out: Value =
            serde_json::from_slice(&export_cityjson(scene.project(), None).unwrap()).unwrap();
        let m = read(&out);
        assert!(m.report.raw_solids.is_empty(), "{:?}", m.report.raw_solids);
        assert!(m.report.skipped_buildings.is_empty());
        let real = |i: &Value| {
            let v = &out["vertices"][i.as_u64().unwrap() as usize];
            [0, 1, 2].map(|k| {
                v[k].as_f64().unwrap() * 0.0001 + out["transform"]["translate"][k].as_f64().unwrap()
            })
        };
        let mut solids = 0;
        for b in all(&m.buildings) {
            let o = &out["CityObjects"][&b.id];
            assert_eq!(
                Value::from(b.attrs.clone()),
                o.get("attributes").cloned().unwrap_or(json!({}))
            );
            let geometries = o["geometry"].as_array().unwrap();
            // Solids are read; what has no building type is not.
            let read: Vec<_> = b.solids.iter().collect();
            assert_eq!(read.len(), geometries.len(), "{}", b.id);
            for (s, g) in read.iter().zip(geometries) {
                solids += 1;
                assert_eq!(s.lod, g["lod"]);
                let faces = g["boundaries"][0].as_array().unwrap();
                assert_eq!(s.faces.len(), faces.len());
                for (n, (f, rings)) in s.faces.iter().zip(faces).enumerate() {
                    let rings = rings.as_array().unwrap();
                    assert_eq!(f.rings.len(), rings.len());
                    for (a, b) in f.rings.iter().zip(rings) {
                        let want: Vec<_> = b.as_array().unwrap().iter().map(real).collect();
                        let got: Vec<_> = a.iter().map(|&i| s.positions[i]).collect();
                        assert_eq!(got, want);
                    }
                    let sem = g.get("semantics");
                    let want = sem.and_then(|s| {
                        let i = s["values"][0][n].as_u64()?;
                        s["surfaces"][i as usize].as_object()
                    });
                    assert_eq!(f.surface.map(|i| &s.surfaces[i]), want);
                }
            }
        }
        assert!(solids > 0);
        let epsg = m.crs.as_ref().unwrap().clone();
        let origin = ProjectOrigin {
            epsg: epsg.epsg().unwrap(),
            origin: m.bounds.unwrap().0.map(f64::floor),
        };
        let l = m.to_local(&epsg, &origin, NEVER).unwrap();
        assert!(l.report.raw_solids.is_empty(), "{:?}", l.report.raw_solids);
        all(&l.buildings).flat_map(|b| &b.solids).for_each(closed);
    }
}

/// Reads and places; only a panic or a hang is a failure.
fn swallow(text: &[u8]) {
    if let Ok(m) = read_cityjson(text, NEVER) {
        let _ = m.to_local(&rd(), &origin(), NEVER);
    }
}

fn leaf() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(json!(null)),
        any::<bool>().prop_map(Value::from),
        (-3i64..20).prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<f64>().prop_map(|f| json!(f)),
        "[a-zA-Z0-9.+-]{0,8}".prop_map(Value::from),
        Just(json!("made-up-1")),
        Just(json!("made-up-1-0")),
        Just(json!("Solid")),
        Just(json!("Building")),
        Just(json!([])),
        Just(json!({})),
        Just(json!([0, 1, 2])),
    ]
}

/// Every place of `v` that can be replaced.
fn places(v: &Value, at: String, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => m
            .iter()
            .for_each(|(k, v)| places(v, format!("{at}/{k}"), out)),
        Value::Array(a) => a
            .iter()
            .enumerate()
            .for_each(|(i, v)| places(v, format!("{at}/{i}"), out)),
        _ => {}
    }
    out.push(at);
}

proptest! {
    #[test]
    fn random_bytes_never_panic(text in proptest::collection::vec(any::<u8>(), 0..200)) {
        swallow(&text);
    }

    #[test]
    fn mutated_bytes_never_panic(
        edits in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>(), 0..3u8), 1..6)
    ) {
        let mut text = bytes(&fixture());
        for (at, byte, how) in edits {
            let i = at.index(text.len());
            match how {
                0 => text[i] = byte,
                1 => text.insert(i, byte),
                _ => { text.remove(i); }
            }
        }
        swallow(&text);
    }

    #[test]
    fn mutated_values_never_panic(
        edits in proptest::collection::vec((any::<prop::sample::Index>(), leaf()), 1..5)
    ) {
        let mut v = fixture();
        for (at, value) in edits {
            let mut all = Vec::new();
            places(&v, String::new(), &mut all);
            *v.pointer_mut(&all[at.index(all.len())]).unwrap() = value;
        }
        swallow(&bytes(&v));
    }

    /// Any faces on a few points: no panic, and what is drawn stays closed.
    #[test]
    fn random_solids(
        points in proptest::collection::vec([0i64..4, 0i64..4, 0i64..4], 4..9),
        faces in proptest::collection::vec(
            proptest::collection::vec(proptest::collection::vec(0usize..4, 2..6), 1..3), 0..7),
        jitter in proptest::collection::vec([-2i64..3, -2i64..3, -2i64..3], 8),
    ) {
        let mut v = one(json!({"type": "Solid", "lod": "2", "boundaries": [faces]}));
        v["vertices"] = json!(points.iter().map(|p| p.map(|c| c * 1000)).collect::<Vec<_>>());
        swallow(&bytes(&v));
        // A box with its corners moved a little: often not flat.
        let mut v = one(solid("2", 0));
        let moved: Vec<_> = box_corners(false).iter().zip(&jitter)
            .map(|(p, j)| [0, 1, 2].map(|k| p[k] + j[k] * 1500)).collect();
        v["vertices"] = json!(moved);
        let m = read_cityjson(&bytes(&v), NEVER).unwrap();
        let l = m.to_local(&rd(), &origin(), NEVER).unwrap();
        all(&l.buildings).flat_map(|b| &b.solids).for_each(closed);
    }
}

/// Not for CI: `CITYJSON_FILE=<path> cargo test --release -p wangungis-io
/// --test cityjson_in -- --ignored --nocapture` counts what a real file gives.
#[test]
#[ignore = "reads the file named by CITYJSON_FILE"]
fn real_file() {
    let path = std::env::var("CITYJSON_FILE").unwrap();
    let text = std::fs::read(path).unwrap();
    let start = std::time::Instant::now();
    let m = read_cityjson(&text, NEVER).unwrap();
    println!("read {:?}", start.elapsed());
    let crs = m.project_crs().expect("a project CRS");
    println!(
        "crs {:?}, project {:?}",
        m.crs.as_ref().and_then(Crs::epsg),
        crs.epsg()
    );
    let origin = ProjectOrigin {
        epsg: crs.epsg().unwrap(),
        origin: m.bounds.unwrap().0.map(f64::floor),
    };
    let start = std::time::Instant::now();
    let l = m.to_local(&crs, &origin, NEVER).unwrap();
    println!("to_local {:?}", start.elapsed());
    let mut lods = std::collections::BTreeMap::new();
    let (mut raw, mut split, mut triangles) = (0, 0, 0);
    for b in all(&l.buildings) {
        raw += b.raw.len();
        for s in &b.solids {
            *lods.entry(s.lod.clone()).or_insert(0) += 1;
            for f in &s.faces {
                split += usize::from(!f.triangles.is_empty());
                triangles += f.triangles.len();
            }
        }
    }
    let parts: usize = l.buildings.iter().map(|b| b.parts.len()).sum();
    println!(
        "buildings {} parts {parts} solids {lods:?} raw {raw}",
        l.buildings.len()
    );
    println!("faces split {split} into {triangles}");
    let mut why = std::collections::BTreeMap::new();
    for (_, w) in &l.report.raw_solids {
        *why.entry(w.to_string()).or_insert(0) += 1;
    }
    let r = &l.report;
    println!("raw solids {why:?}");
    println!(
        "skipped buildings {} objects {:?} geometries {:?} orphans {} mismatched {}",
        r.skipped_buildings.len(),
        r.skipped_objects,
        r.skipped_geometries,
        r.orphans.len(),
        r.mismatched.len()
    );
}
