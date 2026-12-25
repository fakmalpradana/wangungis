//! CityJSON export read back: coordinates, vertex hygiene, semantics, CRS.
//! With `WANGUNGIS_LOD_OUT=<dir>` it also writes samples for `scripts/validate_lod.py`.

mod common;

use std::collections::BTreeSet;
use std::num::NonZeroU32;

use common::*;
use kernel::{AttrTarget, AttrValue, EntityRef, NodeId, Plane, Point3, Transform, Vec3};
use proptest::prelude::*;
use serde_json::Value;
use wangungis_geo::{Crs, Transformer};
use wangungis_io::{
    ExportError, check, export, export_cityjson, export_cityjson_report, validate_project,
};
use wangungis_lod::{Surface, classify_at, newell_normal};
use wangungis_scene::project::{Project, TileKey};
use wangungis_tools::{Movable, Prism, RoofKind, Scene, TerrainPatch};

fn json(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

fn vertices(v: &Value) -> Vec<[i64; 3]> {
    v["vertices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| [0, 1, 2].map(|k| p[k].as_i64().unwrap()))
        .collect()
}

fn translate(v: &Value) -> [f64; 3] {
    [0, 1, 2].map(|k| v["transform"]["translate"][k].as_f64().unwrap())
}

fn real(v: &Value, p: [i64; 3]) -> [f64; 3] {
    let t = translate(v);
    [0, 1, 2].map(|k| t[k] + p[k] as f64 * v["transform"]["scale"][k].as_f64().unwrap())
}

fn real_vertices(v: &Value) -> Vec<[f64; 3]> {
    vertices(v).into_iter().map(|p| real(v, p)).collect()
}

fn bounds(points: &[[f64; 3]]) -> ([f64; 3], [f64; 3]) {
    let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
    for p in points {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    (lo, hi)
}

fn assert_near(got: [f64; 3], want: [f64; 3]) {
    for k in 0..3 {
        assert!((got[k] - want[k]).abs() <= 1e-3, "{got:?} vs {want:?}");
    }
}

fn objects(v: &Value) -> Vec<&Value> {
    v["CityObjects"].as_object().unwrap().values().collect()
}

/// Every surface of every solid: rings of vertex indices.
fn surfaces(o: &Value) -> Vec<Vec<Vec<usize>>> {
    serde_json::from_value(o["geometry"][0]["boundaries"][0].clone()).unwrap()
}

/// Vertex hygiene and orientation, for any export.
fn assert_hygiene(v: &Value) {
    assert_eq!(v["type"], "CityJSON");
    assert_eq!(v["version"], "2.0");
    let verts = vertices(v);
    assert_eq!(
        verts.iter().collect::<BTreeSet<_>>().len(),
        verts.len(),
        "duplicate vertices"
    );
    let mut used = BTreeSet::new();
    for o in objects(v) {
        let mut six_volume = 0.0;
        for surface in surfaces(o) {
            for ring in &surface {
                let distinct: BTreeSet<_> = ring.iter().collect();
                assert!(ring.len() >= 3 && distinct.len() == ring.len(), "{ring:?}");
                used.extend(ring.iter().copied());
                // Fan from the ring's first vertex, relative to vertex 0 of the file.
                let p = |i: usize| verts[ring[i]].map(|c| c as f64 * 1e-4);
                for k in 1..ring.len() - 1 {
                    let (a, b, c) = (p(0), p(k), p(k + 1));
                    six_volume += a[0] * (b[1] * c[2] - b[2] * c[1])
                        + a[1] * (b[2] * c[0] - b[0] * c[2])
                        + a[2] * (b[0] * c[1] - b[1] * c[0]);
                }
            }
        }
        assert!(six_volume > 0.0, "inward orientation: {six_volume}");
    }
    assert_eq!(used, (0..verts.len()).collect(), "unused vertex");
}

#[test]
fn a_box_reads_back() {
    let mut p = project();
    add_box(
        p.tile_mut(TileKey::ORIGIN).unwrap(),
        1.0,
        2.0,
        5.0,
        4.0,
        3.0,
    );
    let bytes = export(&p, "CityJSON").unwrap();
    let v = json(&bytes);
    assert_hygiene(&v);
    assert_eq!(vertices(&v).len(), 8);
    assert_eq!(translate(&v), ORIGIN.origin);
    assert_eq!(
        v["transform"]["scale"],
        serde_json::json!([0.0001, 0.0001, 0.0001])
    );
    assert_eq!(
        v["metadata"]["referenceSystem"],
        "https://www.opengis.net/def/crs/EPSG/0/32749"
    );
    let o = ORIGIN.origin;
    let (lo, hi) = bounds(&real_vertices(&v));
    assert_near(lo, [o[0] + 1.0, o[1] + 2.0, o[2]]);
    assert_near(hi, [o[0] + 6.0, o[1] + 6.0, o[2] + 3.0]);
    let ext: Vec<f64> =
        serde_json::from_value(v["metadata"]["geographicalExtent"].clone()).unwrap();
    assert_near([ext[0], ext[1], ext[2]], lo);
    assert_near([ext[3], ext[4], ext[5]], hi);
    // Not a building: no class attribute, so a generic object without semantics.
    let all = objects(&v);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0]["type"], "GenericCityObject");
    assert!(all[0]["geometry"][0].get("semantics").is_none());
    assert_eq!(surfaces(all[0]).len(), 6);
    assert_eq!(all[0]["geometry"][0]["type"], "Solid");
    assert_eq!(all[0]["geometry"][0]["lod"], "1");
}

#[test]
fn solids_in_several_tiles_land_in_place() {
    let mut p = project();
    let keys = [
        (TileKey { i: 1, j: 0 }, 10.0, 20.0),
        (TileKey { i: -2, j: 3 }, -30.0, 5.0),
        (TileKey::ORIGIN, 1.0, 1.0),
    ];
    for (k, x, y) in keys {
        add_box(p.tile_mut(k).unwrap(), x, y, 5.0, 4.0, 3.0);
    }
    assert!(p.occupied().count() >= 2);
    let v = json(&export(&p, "cityjson").unwrap());
    assert_hygiene(&v);
    assert_eq!(objects(&v).len(), 3);
    let real = real_vertices(&v);
    for (k, x, y) in keys {
        let c = k.center();
        let want = [
            ORIGIN.origin[0] + c[0] + x,
            ORIGIN.origin[1] + c[1] + y,
            ORIGIN.origin[2],
        ];
        assert!(
            real.iter()
                .any(|r| (0..3).all(|i| (r[i] - want[i]).abs() <= 1e-3)),
            "{want:?}"
        );
    }
    // Keys for solids without an id are stable, per tile.
    let ids: BTreeSet<&str> = v["CityObjects"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert!(
        ids.contains("wg-1-0-0") && ids.contains("wg--2-3-0"),
        "{ids:?}"
    );
}

fn kinds(o: &Value) -> Vec<String> {
    let g = &o["geometry"][0]["semantics"];
    let names: Vec<&str> = g["surfaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["type"].as_str().unwrap())
        .collect();
    g["values"][0]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| names[i.as_u64().unwrap() as usize].to_owned())
        .collect()
}

fn count(kinds: &[String], name: &str) -> usize {
    kinds.iter().filter(|k| *k == name).count()
}

#[test]
fn buildings_carry_type_attributes_and_semantics() {
    let mut s = Scene::new(project());
    let plain = building(
        rect(0.0, 0.0, 10.0, 8.0),
        vec![],
        9.5,
        &[
            ("id", AttrValue::Text("b-7".into())),
            ("attr.name", AttrValue::Text("Balai".into())),
            ("attr.floors", AttrValue::Int(3)),
        ],
    );
    // Courtyard: clockwise hole inside.
    let mut hole = rect(30.0, 5.0, 12.0, 12.0);
    hole.reverse();
    let courtyard = building(rect(20.0, 0.0, 30.0, 30.0), vec![hole], 6.0, &[]);
    let r = s.add_footprints(&[plain, courtyard]).unwrap();
    assert_eq!(r.added, 2, "{:?}", r.failed);
    let (bytes, report) = export_cityjson_report(s.project(), None).unwrap();
    assert_eq!((report.objects, report.skipped), (2, 0));
    let v = json(&bytes);
    assert_hygiene(&v);

    let b = &v["CityObjects"]["b-7"];
    assert_eq!(b["type"], "Building");
    assert_eq!(b["attributes"]["name"], "Balai");
    assert_eq!(b["attributes"]["floors"], 3);
    assert_eq!(b["attributes"]["measuredHeight"], 9.5);
    for gone in ["lod", "class", "id", "height_m", "attr.name"] {
        assert!(b["attributes"].get(gone).is_none(), "{gone}");
    }
    let k = kinds(b);
    assert_eq!(k.len(), 6);
    assert_eq!(
        (
            count(&k, "GroundSurface"),
            count(&k, "RoofSurface"),
            count(&k, "WallSurface")
        ),
        (1, 1, 4)
    );

    // The other building has no id: a generated key.
    let c = v["CityObjects"]
        .as_object()
        .unwrap()
        .iter()
        .find(|(k, _)| k.as_str() != "b-7")
        .map(|(_, o)| o)
        .unwrap();
    assert_eq!(c["type"], "Building");
    assert_eq!(c["attributes"]["measuredHeight"], 6.0);
    let k = kinds(c);
    assert_eq!(
        (
            count(&k, "GroundSurface"),
            count(&k, "RoofSurface"),
            count(&k, "WallSurface")
        ),
        (1, 1, 8)
    );
    let holed = surfaces(c).iter().filter(|s| s.len() == 2).count();
    assert_eq!(holed, 2, "ground and roof each have an inner ring");
}

#[test]
fn duplicate_ids_get_a_suffix() {
    let mut s = Scene::new(project());
    let id = [("id", AttrValue::Text("A".into()))];
    let a = building(rect(0.0, 0.0, 5.0, 5.0), vec![], 3.0, &id);
    let b = building(rect(10.0, 0.0, 5.0, 5.0), vec![], 3.0, &id);
    s.add_footprints(&[a, b]).unwrap();
    let v = json(&export(s.project(), "cityjson").unwrap());
    let keys: Vec<&String> = v["CityObjects"].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["A", "A-2"]);
}

#[test]
fn groups_and_instances_export_with_their_pose() {
    let mut p = project();
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    // A group of one box at x 0..2.
    let g = add_box(doc, 0.0, 0.0, 2.0, 2.0, 2.0);
    doc.group_nodes(&[g]).unwrap();
    // A component, then a posed copy moved +50 in x, and a mirrored one.
    let c = add_box(doc, 100.0, 0.0, 2.0, 2.0, 2.0);
    let (def, _, _) = doc.make_component(&[c]).unwrap();
    doc.place_instance(def, Transform::translation(Vec3::new(50.0, 0.0, 0.0)))
        .unwrap();
    doc.place_instance(def, Transform::scale(Vec3::new(-1.0, 1.0, 1.0)))
        .unwrap();
    let v = json(&export(&p, "cityjson").unwrap());
    assert_hygiene(&v);
    assert_eq!(
        objects(&v).len(),
        4,
        "group box, instance, two posed copies"
    );
    let o = ORIGIN.origin;
    let real = real_vertices(&v);
    let has = |x: f64| {
        real.iter().any(|r| {
            (r[0] - (o[0] + x)).abs() <= 1e-3
                && (r[1] - o[1]).abs() <= 1e-3
                && (r[2] - o[2]).abs() <= 1e-3
        })
    };
    // Group 0..2, instance 100..102 (pose x +100), its copy +50 from the definition frame
    // (50..52), and the mirrored copy (-2..0).
    for x in [0.0, 2.0, 100.0, 102.0, 50.0, 52.0, -2.0] {
        assert!(has(x), "x = {x}");
    }
}

#[test]
fn a_target_crs_moves_every_vertex() {
    let mut p = project();
    let boxes = [
        (TileKey::ORIGIN, 1.0, 2.0),
        (TileKey { i: 1, j: 1 }, 7.0, -3.0),
    ];
    for (k, x, y) in boxes {
        add_box(p.tile_mut(k).unwrap(), x, y, 5.0, 4.0, 3.0);
    }
    let target = Crs::from_epsg(32748).unwrap();
    let v = json(&export_cityjson(&p, Some(&target)).unwrap());
    assert_hygiene(&v);
    assert_eq!(
        v["metadata"]["referenceSystem"],
        "https://www.opengis.net/def/crs/EPSG/0/32748"
    );
    let t = translate(&v);
    assert_eq!((t[0].fract(), t[1].fract()), (0.0, 0.0), "whole meters");
    let from = Crs::from_epsg(32749).unwrap();
    let tr = Transformer::new(&from, &target);
    let o = ORIGIN.origin;
    let real = real_vertices(&v);
    assert_eq!(real.len(), 16);
    // Every corner, ground and roof, of both boxes; Z is the plain sum.
    for (k, x, y) in boxes {
        let c = k.center();
        for (dx, dy) in [(0.0, 0.0), (5.0, 0.0), (5.0, 4.0), (0.0, 4.0)] {
            for h in [0.0, 3.0] {
                let mut xy = [[o[0] + c[0] + x + dx, o[1] + c[1] + y + dy]];
                tr.transform(&mut xy).unwrap();
                assert!(
                    real.iter().any(|r| (r[0] - xy[0][0]).abs() <= 1e-3
                        && (r[1] - xy[0][1]).abs() <= 1e-3
                        && (r[2] - (o[2] + h)).abs() <= 1e-3),
                    "{xy:?} h={h}"
                );
            }
        }
    }
    // Same CRS as the project: no change from the plain export.
    let same = Crs::from_epsg(32749).unwrap();
    assert_eq!(
        export_cityjson(&p, Some(&same)).unwrap(),
        export_cityjson(&p, None).unwrap()
    );
}

#[test]
fn unusable_targets_are_refused() {
    let mut p = project();
    add_box(
        p.tile_mut(TileKey::ORIGIN).unwrap(),
        1.0,
        2.0,
        5.0,
        4.0,
        3.0,
    );
    // Geographic, in feet, and a projected metric CRS without an EPSG code.
    let no_epsg = Crs::from_wkt(
        r#"PROJCS["Test UTM 49S",GEOGCS["GCS_WGS_1984",DATUM["D_WGS_1984",SPHEROID["WGS_1984",6378137.0,298.257223563]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]],PROJECTION["Transverse_Mercator"],PARAMETER["False_Easting",500000.0],PARAMETER["False_Northing",10000000.0],PARAMETER["Central_Meridian",111.0],PARAMETER["Scale_Factor",0.9996],PARAMETER["Latitude_Of_Origin",0.0],UNIT["Meter",1.0]]"#,
    )
    .unwrap();
    assert_eq!(no_epsg.epsg(), None);
    for bad in [Crs::wgs84(), Crs::from_epsg(2263).unwrap(), no_epsg] {
        assert!(
            matches!(export_cityjson(&p, Some(&bad)), Err(ExportError::Crs(_))),
            "{}",
            bad.name()
        );
    }
}

#[test]
fn skipped_solids_are_counted_and_all_skipped_is_degenerate() {
    // 0.4 mm wide: points within 1 mm become one.
    let mut p = project();
    add_box(
        p.tile_mut(TileKey::ORIGIN).unwrap(),
        1.0,
        2.0,
        0.0004,
        4.0,
        3.0,
    );
    assert!(matches!(
        export(&p, "cityjson"),
        Err(ExportError::Degenerate)
    ));
    add_box(
        p.tile_mut(TileKey::ORIGIN).unwrap(),
        10.0,
        2.0,
        5.0,
        4.0,
        3.0,
    );
    let (bytes, report) = export_cityjson_report(&p, None).unwrap();
    assert_eq!((report.objects, report.skipped), (1, 1));
    assert_eq!(report.skipped_ids, ["wg-0-0-0"]);
    let v = json(&bytes);
    assert_hygiene(&v);
    assert_eq!(objects(&v).len(), 1);
}

#[test]
fn an_instance_inside_a_group_keeps_its_attributes() {
    let mut p = project();
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    let n = add_box(doc, 0.0, 0.0, 2.0, 2.0, 2.0);
    let (_, inst, _) = doc.make_component(&[n]).unwrap();
    let on = |key: &str, v: AttrValue| {
        (
            AttrTarget::Entity(EntityRef::Instance(inst)),
            wangungis_scene::NS,
            key.to_owned(),
            v,
        )
    };
    for (t, ns, k, v) in [
        on("class", AttrValue::Text("Building".into())),
        on("id", AttrValue::Text("inst-1".into())),
        on("height_m", AttrValue::Text("tall".into())),
    ] {
        doc.attr_set(t, ns, &k, v).unwrap();
    }
    doc.group_nodes(&[NodeId::Instance(inst)]).unwrap();
    let v = json(&export(&p, "cityjson").unwrap());
    let o = &v["CityObjects"]["inst-1"];
    assert_eq!(o["type"], "Building");
    // A height that is not a number is not written as measuredHeight.
    assert!(o.get("attributes").is_none(), "{o}");
}

#[test]
fn without_an_origin_there_is_no_crs() {
    let mut p = Project::new(None).unwrap();
    add_box(
        p.tile_mut(TileKey { i: 1, j: 0 }).unwrap(),
        10.0,
        20.0,
        5.0,
        4.0,
        3.0,
    );
    let v = json(&export(&p, "cityjson").unwrap());
    assert_hygiene(&v);
    assert!(v["metadata"].get("referenceSystem").is_none());
    let (lo, hi) = bounds(&real_vertices(&v));
    let c = TileKey { i: 1, j: 0 }.center();
    assert_near(lo, [c[0] + 10.0, c[1] + 20.0, 0.0]);
    assert_near(hi, [c[0] + 15.0, c[1] + 24.0, 3.0]);
    assert_eq!(
        translate(&v),
        [c[0] + 10.0, c[1] + 20.0, 0.0],
        "bbox minimum, whole meters"
    );
    let target = Crs::from_epsg(32749).unwrap();
    assert!(matches!(
        export_cityjson(&p, Some(&target)),
        Err(ExportError::NoProjectCrs)
    ));
}

#[test]
fn nothing_to_export() {
    let p = project();
    assert!(matches!(
        export(&p, "cityjson"),
        Err(ExportError::NothingToExport)
    ));
    // A sketch is not a solid.
    let mut p = project();
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    let ring = [
        Point3::new(0.0, 0.0, 0.0),
        Point3::new(4.0, 0.0, 0.0),
        Point3::new(4.0, 4.0, 0.0),
    ];
    let sk = doc.add_sketch(Plane::from_polygon(&ring).unwrap());
    let s = doc.sketch_mut(sk).unwrap();
    for k in 0..3 {
        s.add_segment(ring[k], ring[(k + 1) % 3]).unwrap();
    }
    assert!(matches!(
        export(&p, "cityjson"),
        Err(ExportError::NothingToExport)
    ));
}

#[test]
fn hidden_solids_stay_out() {
    let mut p = project();
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    add_box(doc, 0.0, 0.0, 2.0, 2.0, 2.0);
    let hidden = add_box(doc, 10.0, 0.0, 2.0, 2.0, 2.0);
    doc.set_node_user_hidden(hidden, true);
    let v = json(&export(&p, "cityjson").unwrap());
    assert_eq!(objects(&v).len(), 1);
    assert_hygiene(&v);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]

    /// Boxes and prisms scattered over tiles: every ring distinct, every vertex used,
    /// every solid outward.
    #[test]
    fn random_solids_stay_valid(
        cells in proptest::collection::btree_set((-15i32..15, -15i32..15), 1..8),
        sizes in proptest::collection::vec((1.0f64..40.0, 1.0f64..40.0, 0.5f64..60.0, any::<bool>()), 8),
    ) {
        let mut s = Scene::new(project());
        let mut prisms = Vec::new();
        for ((i, j), (w, d, h, holed)) in cells.iter().zip(&sizes) {
            let (x, y) = (f64::from(*i) * 100.0 + 0.123, f64::from(*j) * 100.0 - 0.321);
            let mut holes = vec![];
            if *holed && *w > 6.0 && *d > 6.0 {
                let mut hole = rect(x + 2.0, y + 2.0, w - 4.0, d - 4.0);
                hole.reverse();
                holes.push(hole);
            }
            prisms.push(building(rect(x, y, *w, *d), holes, *h, &[]));
        }
        let added = s.add_footprints(&prisms).unwrap().added;
        prop_assume!(added > 0);
        let v = json(&export(s.project(), "cityjson").unwrap());
        assert_hygiene(&v);
        prop_assert_eq!(objects(&v).len(), added);
    }
}

#[test]
fn roofed_buildings_get_roof_and_wall_semantics() {
    let s = roofed();
    let (bytes, report) = export_cityjson_report(s.project(), None).unwrap();
    assert_eq!((report.objects, report.skipped), (13, 0));
    let v = json(&bytes);
    assert_hygiene(&v);
    // The soffit of the overhang building: one outer ceiling, only there.
    let k = kinds(&v["CityObjects"][OVERHANG_ID]);
    assert_eq!(count(&k, "OuterCeilingSurface"), 1);
    for (id, _, _, _) in roof_plan() {
        if id != OVERHANG_ID {
            let k = kinds(&v["CityObjects"][id]);
            assert_eq!(count(&k, "OuterCeilingSurface"), 0, "{id}");
        }
    }
    // (ground, roof, wall) per building: a gable end is one wall face.
    for (id, want) in [
        ("flat", (1, 1, 4)),
        ("shed", (1, 1, 4)),
        ("gable", (1, 2, 4)),
        ("hip", (1, 4, 4)),
        // One roof face per edge, and one wall per edge.
        ("l-hip", (1, 6, 6)),
        // The two prong ends are gables: their roof faces become wall.
        ("u-gable", (1, 6, 8)),
        ("courtyard-flat", (1, 1, 8)),
        ("courtyard-hip", (1, 8, 8)),
        ("l-flat", (1, 1, 6)),
        ("l-shed", (1, 1, 6)),
        // Hip has 6 roof faces; the two arm ends become gable walls, which are
        // the walls those edges already have.
        ("l-gable", (1, 4, 6)),
        // Four steep lower slopes and four upper hip faces.
        ("mansard", (1, 8, 4)),
        // Gable: 4 walls (2 on the rectangle, 2 gable ends on the grown
        // outline) plus 2 more rectangle walls; the soffit is not ground.
        (OVERHANG_ID, (1, 2, 6)),
    ] {
        let k = kinds(&v["CityObjects"][id]);
        assert_eq!(
            (
                count(&k, "GroundSurface"),
                count(&k, "RoofSurface"),
                count(&k, "WallSurface")
            ),
            want,
            "{id}"
        );
    }
}

/// Area of a polyhedron face or CityJSON surface: its rings' Newell vectors
/// (holes wind the other way) summed.
fn area_of(rings: &[Vec<[f64; 3]>]) -> f64 {
    let mut n = [0.0; 3];
    for r in rings {
        let m = newell_normal(r);
        for k in 0..3 {
            n[k] += m[k];
        }
    }
    n.iter().map(|c| c * c).sum::<f64>().sqrt() / 2.0
}

type Areas = std::collections::BTreeMap<Surface, f64>;

fn exported_areas(v: &Value, o: &Value) -> Areas {
    let verts = real_vertices(v);
    let sem = &o["geometry"][0]["semantics"];
    let types: Vec<&str> = sem["surfaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["type"].as_str().unwrap())
        .collect();
    let mut out = Areas::new();
    for (face, val) in surfaces(o).iter().zip(sem["values"][0].as_array().unwrap()) {
        let rings: Vec<Vec<[f64; 3]>> = face
            .iter()
            .map(|r| r.iter().map(|&i| verts[i]).collect())
            .collect();
        let name = types[val.as_u64().unwrap() as usize];
        let kind = [
            Surface::Ground,
            Surface::OuterCeiling,
            Surface::Roof,
            Surface::Wall,
        ]
        .into_iter()
        .find(|k| k.cityjson_type() == name)
        .unwrap();
        *out.entry(kind).or_default() += area_of(&rings);
    }
    out
}

fn lod_areas(p: &wangungis_lod::Polyhedron) -> Areas {
    let mut out = Areas::new();
    let low = p
        .positions
        .iter()
        .map(|q| q[2])
        .fold(f64::INFINITY, f64::min);
    for (f, holes) in p.faces.iter().zip(&p.face_holes) {
        let ring =
            |l: &Vec<usize>| -> Vec<[f64; 3]> { l.iter().map(|&i| p.positions[i]).collect() };
        let z = ring(f).iter().map(|q| q[2]).fold(f64::INFINITY, f64::min);
        let kind = classify_at(newell_normal(&ring(f)), z, low).unwrap();
        let rings: Vec<_> = std::iter::once(f).chain(holes).map(ring).collect();
        *out.entry(kind).or_default() += area_of(&rings);
    }
    out
}

#[test]
fn roofed_export_has_the_same_surface_areas_as_the_lod_solid() {
    let s = roofed();
    let v = json(&export_cityjson(s.project(), None).unwrap());
    for (id, kind, outer, holes) in roof_plan() {
        let rings: Vec<Vec<[f64; 2]>> = std::iter::once(outer).chain(holes).collect();
        let oh = if id == OVERHANG_ID { OVERHANG_M } else { 0.0 };
        let want = wangungis_lod::roof_solid_polygon(&rings, 0.0, EAVE, kind, RIDGE, oh).unwrap();
        let (want, got) = (lod_areas(&want), exported_areas(&v, &v["CityObjects"][id]));
        assert_eq!(
            want.keys().collect::<Vec<_>>(),
            got.keys().collect::<Vec<_>>(),
            "{id}"
        );
        for (k, w) in &want {
            let g = got[k];
            // Vertices are rounded to the grid, which moves a face of a
            // 100 m outline by up to centimetres squared; a face that changed
            // kind would be off by whole square metres.
            assert!((g - w).abs() <= 2e-2 + 1e-5 * w, "{id} {k:?}: {g} vs {w}");
        }
    }
}

#[test]
fn lod_and_roof_type_follow_the_roof() {
    let s = roofed();
    let v = json(&export_cityjson(s.project(), None).unwrap());
    for (id, kind, ..) in roof_plan() {
        let o = &v["CityObjects"][id];
        assert_eq!(o["geometry"][0]["lod"], "2", "{id}");
        assert_eq!(
            o["attributes"]["roofType"],
            kind.citygml_roof_type(),
            "{id}"
        );
    }
    for (kind, code) in [
        (RoofKind::Flat, "1000"),
        (RoofKind::Shed, "1010"),
        (RoofKind::Gable, "1030"),
        (RoofKind::Hip, "1040"),
        (RoofKind::Mansard, "1060"),
    ] {
        assert_eq!(kind.citygml_roof_type(), code);
    }

    // No roof: lod "1" and no roofType, for an imported building and a plain box.
    let mut plain = Scene::new(project());
    plain
        .add_footprints(&[building(rect(0.0, 0.0, 10.0, 6.0), vec![], 3.0, &[])])
        .unwrap();
    let v = json(&export_cityjson(plain.project(), None).unwrap());
    let o = objects(&v)[0];
    assert_eq!(o["type"], "Building");
    assert_eq!(o["geometry"][0]["lod"], "1");
    assert!(
        o.get("attributes")
            .is_none_or(|a| a.get("roofType").is_none())
    );

    let mut boxed = project();
    add_box(
        boxed.tile_mut(TileKey::ORIGIN).unwrap(),
        0.0,
        0.0,
        5.0,
        4.0,
        3.0,
    );
    let v = json(&export_cityjson(&boxed, None).unwrap());
    assert_eq!(objects(&v)[0]["geometry"][0]["lod"], "1");
}

#[test]
fn a_roofed_object_that_is_no_building_is_lod_2_without_semantics() {
    let mut s = Scene::new(project());
    let bare = Prism {
        outer: rect(0.0, 0.0, 10.0, 6.0),
        holes: vec![],
        height: 3.0,
        attrs: vec![],
    };
    s.add_footprints(&[bare]).unwrap();
    let key = TileKey::ORIGIN;
    let o = s.project().tiles[&key].visible_object_ids()[0];
    s.apply_roof(key, o, RoofKind::Gable, 2.0, 0.0).unwrap();
    let v = json(&export_cityjson(s.project(), None).unwrap());
    let o = objects(&v)[0];
    assert_eq!(o["type"], "GenericCityObject");
    assert_eq!(o["geometry"][0]["lod"], "2");
    assert!(o["geometry"][0].get("semantics").is_none());
    assert!(
        o.get("attributes")
            .is_none_or(|a| a.get("roofType").is_none())
    );
}

/// The exported file's solids, read back and run through the checker.
fn assert_checker_clean(p: &Project) {
    let v = json(&export_cityjson(p, None).unwrap());
    let verts = vertices(&v);
    for o in objects(&v) {
        let faces: Vec<Vec<Vec<[i64; 3]>>> = surfaces(o)
            .iter()
            .map(|f| {
                f.iter()
                    .map(|r| r.iter().map(|&i| verts[i]).collect())
                    .collect()
            })
            .collect();
        assert_eq!(check(&faces, 1e-4), Ok(vec![]));
    }
    let r = validate_project(p);
    assert_eq!(r.problems, vec![]);
}

#[test]
fn what_the_exporter_writes_passes_the_checker() {
    let mut cube = project();
    add_box(
        cube.tile_mut(TileKey::ORIGIN).unwrap(),
        1.0,
        2.0,
        5.0,
        4.0,
        3.0,
    );
    assert_checker_clean(&cube);
    assert_eq!(validate_project(&cube).checked, 1);

    let roofs = roofed();
    assert_checker_clean(roofs.project());
    assert_eq!(validate_project(roofs.project()).checked, 13);

    let mut s = Scene::new(project());
    let mut hole = rect(30.0, 5.0, 12.0, 12.0);
    hole.reverse();
    s.add_footprints(&[building(rect(20.0, 0.0, 30.0, 30.0), vec![hole], 6.0, &[])])
        .unwrap();
    assert_checker_clean(s.project());
}

#[test]
fn a_mirrored_instance_is_no_problem() {
    let mut p = project();
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    let c = add_box(doc, 100.0, 0.0, 2.0, 2.0, 2.0);
    let (def, _, _) = doc.make_component(&[c]).unwrap();
    doc.place_instance(def, Transform::scale(Vec3::new(-1.0, 1.0, 1.0)))
        .unwrap();
    doc.place_instance(def, Transform::scale(Vec3::new(1.0, 1.0, -1.0)))
        .unwrap();
    let r = validate_project(&p);
    assert_eq!(r.checked, 3);
    assert_eq!(r.problems, vec![]);
}

#[test]
fn a_solid_the_export_leaves_out_is_listed_with_its_node_and_id() {
    let mut p = project();
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    // 0.4 mm wide: points within 1 mm become one, so it is left out and the checker
    // sees rings that are too short.
    let thin = add_box(doc, 1.0, 2.0, 0.0004, 4.0, 3.0);
    add_box(doc, 10.0, 2.0, 5.0, 4.0, 3.0);
    let r = validate_project(&p);
    assert_eq!(r.checked, 2);
    assert_eq!(r.problems.len(), 1);
    let bad = &r.problems[0];
    assert_eq!(
        (bad.node, bad.id.as_str(), bad.exported),
        (thin, "wg-0-0-0", false)
    );
    assert!(bad.issues.iter().any(|i| i.code == 101 || i.code == 102));
}

#[test]
fn a_roof_attribute_on_a_box_is_no_warning_since_its_top_is_a_roof() {
    let mut s = Scene::new(project());
    let attrs = [("roof", AttrValue::Text("gable".into()))];
    s.add_footprints(&[building(rect(0.0, 0.0, 10.0, 6.0), vec![], 3.0, &attrs)])
        .unwrap();
    assert_eq!(validate_project(s.project()).problems, vec![]);
}

#[test]
fn an_open_surface_is_checked_too_and_not_exported() {
    // A 2 x 2 grid of cells, two triangles each: open, so 302.
    let mut s = Scene::new(project());
    let mut positions = Vec::new();
    for y in 0..3 {
        for x in 0..3 {
            positions.push([f64::from(x) * 10.0, f64::from(y) * 10.0, 0.0]);
        }
    }
    let mut triangles = Vec::new();
    for y in 0..2u32 {
        for x in 0..2u32 {
            let i = y * 3 + x;
            triangles.push([i, i + 1, i + 4]);
            triangles.push([i, i + 4, i + 3]);
        }
    }
    s.add_terrain(&[TerrainPatch {
        tile: TileKey::ORIGIN,
        positions,
        triangles,
    }])
    .unwrap();
    let r = validate_project(s.project());
    assert_eq!((r.checked, r.problems.len()), (1, 1));
    let bad = &r.problems[0];
    assert!(!bad.exported);
    assert_eq!(
        bad.issues,
        [wangungis_io::Issue {
            code: 302,
            face: None
        }]
    );
}

#[test]
fn a_far_open_patch_leaves_the_box_clean_in_a_project_without_origin() {
    let mut p = Project::new(None).unwrap();
    add_box(
        p.tile_mut(TileKey::ORIGIN).unwrap(),
        1.0,
        2.0,
        5.0,
        4.0,
        3.0,
    );
    let mut s = Scene::new(p);
    let far = TileKey { i: 40, j: -7 };
    let positions = vec![
        [0.0, 0.0, 0.0],
        [10.0, 0.0, 0.0],
        [10.0, 10.0, 0.0],
        [0.0, 10.0, 0.0],
    ];
    let report = s
        .add_terrain(&[TerrainPatch {
            tile: far,
            positions,
            triangles: vec![[0, 1, 2], [0, 2, 3]],
        }])
        .unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    let r = validate_project(s.project());
    assert_eq!(r.checked, 2);
    assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
    assert_eq!(r.problems[0].tile, far);
}

#[test]
fn a_solid_beyond_the_checkable_span_is_flagged_not_misjudged() {
    let mut p = project();
    // 5000 km long: past 2^32 grid units. Not exported, no wrong code.
    add_box(
        p.tile_mut(TileKey::ORIGIN).unwrap(),
        0.0,
        0.0,
        5.0e6,
        4.0,
        3.0,
    );
    let r = validate_project(&p);
    assert_eq!(r.problems.len(), 1);
    assert!(!r.problems[0].exported);
    assert!(r.problems[0].issues.is_empty());
    assert_eq!(r.problems[0].warnings, [wangungis_io::Warning::TooLarge]);
    assert!(matches!(
        export(&p, "cityjson"),
        Err(ExportError::Degenerate)
    ));
}

#[test]
fn solid_count_matches_what_is_checked() {
    let mut p = project();
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    add_box(doc, 0.0, 0.0, 2.0, 2.0, 2.0);
    let c = add_box(doc, 10.0, 0.0, 2.0, 2.0, 2.0);
    let (def, _, _) = doc.make_component(&[c]).unwrap();
    doc.place_instance(def, Transform::scale(Vec3::new(-1.0, 1.0, 1.0)))
        .unwrap();
    assert_eq!(wangungis_io::solid_count(&p), validate_project(&p).checked);
}

#[test]
fn boolean_results_pass_the_checker_and_export_as_lod_2() {
    for (name, s) in boolean_scenes() {
        assert_checker_clean(s.project());
        assert_eq!(validate_project(s.project()).checked, 1, "{name}");
        let v = json(&export_cityjson(s.project(), None).unwrap());
        let o = objects(&v)[0];
        assert_eq!(o["geometry"][0]["lod"], "2", "{name}");
        assert_eq!(o["type"], "Building", "{name}");
    }
}

/// The window frames, of two and four panes, of buildings turned in plan.
/// The corners of the panes lie on one line: on a 1 mm grid val3dity rejects some of
/// these frames (204).
fn turned_frames() -> Scene {
    use wangungis_tools::{FacadeSpec, OpeningKind, OpeningSpec, Panes, Part};
    let mut s = Scene::new(project());
    for n in 0..20 {
        // Each in a tile of its own: an edit copies its tile.
        let key = TileKey { i: n, j: 0 };
        let [x, y, _] = key.center();
        let (sin, cos) = (0.05 + 0.073 * f64::from(n)).sin_cos();
        let outline = rect(0.0, 0.0, 14.0, 11.0)
            .into_iter()
            .map(|[a, b]| [x + a * cos - b * sin, y + a * sin + b * cos])
            .collect();
        s.add_footprints(&[building(outline, vec![], 5.9, &[])])
            .unwrap();
        let o = *s.project().tiles[&key].visible_object_ids().last().unwrap();
        let mut window = OpeningSpec::new(OpeningKind::Window);
        window.width = 1.6 + 0.1 * f64::from(n);
        let spec = FacadeSpec {
            floor_height: 3.0,
            window,
            gap: 0.8,
            margin: 0.5,
            door: None,
        };
        let (wall, ..) = front_wall(&s, key, o);
        s.add_facade(key, o, wall, &spec, true).unwrap();
        // One more above the row, to have an opening to start from.
        let o = *s.project().tiles[&key].visible_object_ids().last().unwrap();
        let (wall, start, along, _) = front_wall(&s, key, o);
        let at = start + along * 5.0 + Vec3::new(0.0, 0.0, 4.2);
        window.sill = 3.9;
        let opening = s.add_opening(key, o, wall, at, window).unwrap();
        let frame = Part::WindowFrame {
            width: 1.0,
            height: 1.0,
            bar: 0.06,
            depth: 0.06,
            panes: [Panes::Two, Panes::Four][n as usize % 2],
        };
        s.fit_opening_parts(&opening, &frame, true).unwrap();
    }
    // The frames alone: val3dity is slow at intersecting each with its building.
    let mut p = Project::open(&s.project().save()).unwrap();
    for key in p.tiles.keys().copied().collect::<Vec<_>>() {
        let doc = p.tile_mut(key).unwrap();
        let wall = NodeId::Object(doc.visible_object_ids()[0]);
        let group = doc.node_parent(wall).unwrap();
        let mut frames = doc.group_members(group).unwrap();
        frames.retain(|&n| n != wall);
        doc.reparent_nodes(&frames, None).unwrap();
        doc.delete_selection(&[NodeId::Group(group)], &[], &[])
            .unwrap();
    }
    Scene::new(p)
}

/// Writes validation samples for `scripts/validate_lod.py --generated`: each as
/// `<name>.city.json` and, for the CityGML schema check, `<name>.gml`.
#[test]
fn writes_samples_when_asked() {
    let Some(dir) = std::env::var_os("WANGUNGIS_LOD_OUT") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let turned = ("turned-frames", turned_frames(), None);
    for (name, s, target) in samples().into_iter().chain([turned]) {
        let p = s.project();
        let json = export_cityjson(p, target.as_ref()).unwrap();
        std::fs::write(dir.join(format!("{name}.city.json")), json).unwrap();
        let gml = wangungis_io::export_citygml(p, target.as_ref()).unwrap();
        std::fs::write(dir.join(format!("{name}.gml")), gml).unwrap();
    }
}

/// A box of `w` x `d` x `h` standing on `z0`.
fn add_box_on(doc: &mut kernel::Document, x: f64, w: f64, z0: f64, h: f64) {
    use kernel::{Plane, Point3};
    let p = |a: f64, b: f64| Point3::new(a, b, z0);
    let ring = [p(x, 0.0), p(x + w, 0.0), p(x + w, 6.0), p(x, 6.0)];
    let sk = doc.add_sketch(Plane::from_polygon(&ring).unwrap());
    let sketch = doc.sketch_mut(sk).unwrap();
    for k in 0..4 {
        sketch.add_segment(ring[k], ring[(k + 1) % 4]).unwrap();
    }
    let region = doc.extrudable_regions(sk).unwrap()[0];
    doc.extrude_region(sk, region, h).unwrap();
}

#[test]
fn stepped_bottoms_after_a_boolean_stay_ground() {
    // Two boxes, the second standing 2 m up: their union has two bottoms at
    // different heights. Only a solid with a roof overhang has an outer
    // ceiling, so both are ground.
    let mut p = project();
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    add_box_on(doc, 0.0, 8.0, 0.0, 3.0);
    add_box_on(doc, 4.0, 8.0, 2.0, 3.0);
    let ids = doc.visible_object_ids();
    doc.attr_set(
        kernel::AttrTarget::Entity(kernel::EntityRef::Object(ids[0])),
        "wangungis",
        "class",
        AttrValue::Text("Building".into()),
    )
    .unwrap();
    let mut s = Scene::new(p);
    let key = TileKey::ORIGIN;
    s.boolean(
        (key, ids[0]),
        (key, ids[1]),
        wangungis_tools::BooleanOp::Union,
    )
    .unwrap();
    let v = json(&export_cityjson(s.project(), None).unwrap());
    let o = v["CityObjects"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    let k = kinds(o);
    assert_eq!(count(&k, "GroundSurface"), 2, "{k:?}");
    assert_eq!(count(&k, "OuterCeilingSurface"), 0);
}

/// FNV-1a: stable across toolchains, unlike `DefaultHasher`.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// A LOD1 building, a roofed LOD2 building and a generic object, no openings.
fn neighbours() -> Scene {
    let id = |s: &str| [("id", AttrValue::Text(s.into()))];
    let mut s = Scene::new(project());
    let generic = Prism {
        attrs: vec![("id".to_owned(), AttrValue::Text("generic".into()))],
        ..building(rect(40.0, 0.0, 6.0, 6.0), vec![], 3.0, &[])
    };
    s.add_footprints(&[
        building(rect(0.0, 0.0, 10.0, 8.0), vec![], 6.0, &id("lod1")),
        generic,
        building(rect(20.0, 0.0, 10.0, 8.0), vec![], 6.0, &id("lod2")),
    ])
    .unwrap();
    let o = last_object(&s);
    s.apply_roof(TileKey::ORIGIN, o, RoofKind::Gable, RIDGE, 0.0)
        .unwrap();
    s
}

#[test]
fn neighbours_keep_their_lod() {
    let mut s = neighbours();
    let before = export_cityjson(s.project(), None).unwrap();
    let before_gml = wangungis_io::export_citygml(s.project(), None).unwrap();
    // The CityGML is as it was before LOD 3; the CityJSON was taken again when its
    // grid went from 1 mm to 0.1 mm.
    assert_eq!(
        (fnv(&before), fnv(&before_gml)),
        (0x0338_fcbb_c60b_97c8, 0x4cd7_9ca5_1aaf_f6e5),
        "{:#x} {:#x}",
        fnv(&before),
        fnv(&before_gml)
    );

    s.add_footprints(&[building(
        rect(60.0, 0.0, 10.0, 8.0),
        vec![],
        6.0,
        &[("id", AttrValue::Text("z-house".into()))],
    )])
    .unwrap();
    let o = last_object(&s);
    openings(&mut s, o, 60.0);
    let after = json(&export_cityjson(s.project(), None).unwrap());
    let before = json(&before);
    for (id, object) in before["CityObjects"].as_object().unwrap() {
        assert_eq!(&after["CityObjects"][id], object, "{id}");
    }
    assert_eq!(after["CityObjects"]["z-house"]["geometry"][0]["lod"], "3");
    let after =
        String::from_utf8(wangungis_io::export_citygml(s.project(), None).unwrap()).unwrap();
    let before_gml = String::from_utf8(before_gml).unwrap();
    // Everything from the first member on, envelope aside.
    let members = |g: &str| g[g.find("<core:cityObjectMember>").unwrap()..].to_owned();
    let kept = members(&before_gml).replace("</core:CityModel>\n", "");
    assert!(members(&after).starts_with(&kept));
}

/// Areas (m2) of the surfaces of one semantic type.
fn areas_of(v: &Value, o: &Value, kind: &str) -> Vec<f64> {
    let verts = real_vertices(v);
    kinds(o)
        .iter()
        .zip(surfaces(o))
        .filter(|(k, _)| *k == kind)
        .map(|(_, face)| {
            let rings: Vec<Vec<[f64; 3]>> = face
                .iter()
                .map(|r| r.iter().map(|&i| verts[i]).collect())
                .collect();
            area_of(&rings)
        })
        .collect()
}

/// Four 1.2 x 1.2 windows and one 0.9 x 2.1 door, each a child of the wall surface.
fn assert_openings(v: &Value, o: &Value, windows: usize) {
    assert_eq!(o["type"], "Building");
    assert_eq!(o["geometry"][0]["lod"], "3");
    let surfaces = o["geometry"][0]["semantics"]["surfaces"]
        .as_array()
        .unwrap();
    let wall = surfaces
        .iter()
        .position(|s| s["type"] == "WallSurface")
        .unwrap();
    let children: Vec<usize> = (0..surfaces.len())
        .filter(|&i| surfaces[i]["type"] == "Window" || surfaces[i]["type"] == "Door")
        .collect();
    assert_eq!(children.len(), windows + 1, "one entry per opening");
    assert_eq!(surfaces[wall]["children"], serde_json::json!(children));
    for i in children {
        assert_eq!(surfaces[i]["parent"], wall);
    }
    // Every entry is used by exactly its own faces.
    let values: Vec<u64> =
        serde_json::from_value(o["geometry"][0]["semantics"]["values"][0].clone()).unwrap();
    for i in surfaces[wall]["children"].as_array().unwrap() {
        assert_eq!(values.iter().filter(|v| *v == i).count(), 1);
    }
    let w = areas_of(v, o, "Window");
    let d = areas_of(v, o, "Door");
    assert_eq!((w.len(), d.len()), (windows, 1));
    assert!(w.iter().all(|a| (a - 1.44).abs() < 0.01), "{w:?}");
    assert!((d[0] - 1.89).abs() < 0.01, "{d:?}");
}

/// Volume (m3) inside the written surfaces.
fn volume(v: &Value, o: &Value) -> f64 {
    let verts = real_vertices(v);
    let base = verts[surfaces(o)[0][0][0]];
    let mut six = 0.0;
    for face in surfaces(o) {
        for ring in face {
            let p = |i: usize| [0, 1, 2].map(|k| verts[ring[i]][k] - base[k]);
            for k in 1..ring.len() - 1 {
                let (a, b, c) = (p(0), p(k), p(k + 1));
                six += a[0] * (b[1] * c[2] - b[2] * c[1])
                    + a[1] * (b[2] * c[0] - b[0] * c[2])
                    + a[2] * (b[0] * c[1] - b[1] * c[0]);
            }
        }
    }
    six / 6.0
}

/// 10 x 8 x 6 less four windows and a door, 0.1 deep.
const HOUSE_M3: f64 = 480.0 - 4.0 * 0.144 - 0.189;

#[test]
fn openings_make_a_lod3_building() {
    let s = lod3_house();
    let v = json(&export_cityjson(s.project(), None).unwrap());
    assert_hygiene(&v);
    let o = objects(&v)[0];
    assert_openings(&v, o, 4);
    let k = kinds(o);
    // The recess sides, sills, heads and reveals are all wall.
    assert_eq!(
        (
            count(&k, "GroundSurface"),
            count(&k, "RoofSurface"),
            count(&k, "WallSurface"),
            k.len()
        ),
        (1, 1, 23, 30),
        "{k:?}"
    );
    assert!((volume(&v, o) - HOUSE_M3).abs() < 0.01);
    assert_checker_clean(s.project());
    assert_eq!(validate_project(s.project()).problems, vec![]);
}

#[test]
fn a_gable_house_with_a_window_keeps_its_roof_type() {
    let s = lod3_gable(0.0);
    let v = json(&export_cityjson(s.project(), None).unwrap());
    let o = objects(&v)[0];
    assert_openings(&v, o, 5);
    assert_eq!(o["attributes"]["roofType"], "1030");
    // The eave height, as before the openings.
    assert_eq!(o["attributes"]["measuredHeight"], 6.0);
    let k = kinds(o);
    assert_eq!(count(&k, "RoofSurface"), 2);
    assert_eq!(count(&k, "GroundSurface"), 1);
    assert_eq!(validate_project(s.project()).problems, vec![]);
}

#[test]
fn overhang_and_openings() {
    let s = lod3_gable(0.5);
    let v = json(&export_cityjson(s.project(), None).unwrap());
    let o = objects(&v)[0];
    assert_openings(&v, o, 5);
    let k = kinds(o);
    // The soffit only: the heads of the recesses look down too, and are wall.
    assert_eq!(count(&k, "OuterCeilingSurface"), 1, "{k:?}");
    assert_eq!(count(&k, "GroundSurface"), 1, "{k:?}");
    assert_eq!(validate_project(s.project()).problems, vec![]);
}

#[test]
fn posed_openings() {
    let mut s = lod3_house();
    let key = TileKey::ORIGIN;
    let o = last_object(&s);
    let inst = s.make_component(key, &[NodeId::Object(o)]).unwrap();
    let node = Movable::Node {
        tile: key,
        node: inst,
    };
    let east = |x: f64| Transform::translation(Vec3::new(x, 0.0, 0.0));
    for x in [30.0, 60.0, 90.0] {
        s.copy(&node, &east(x), NonZeroU32::MIN).unwrap();
    }
    let copies = s.project().tiles[&key].top_level_nodes();
    assert_eq!(copies.len(), 4);
    let turn = |axis: [f64; 3], angle| {
        Transform::rotation(Vec3::new(axis[0], axis[1], axis[2]), angle).unwrap()
    };
    // Turned, mirrored, and tilted out of plumb.
    s.transform_nodes(key, &copies[1..2], &turn([0.0, 0.0, 1.0], 0.5))
        .unwrap();
    // Mirrored in x, about x = 65: the copy stays where it was.
    let mirrored = Transform::scale(Vec3::new(-1.0, 1.0, 1.0)).then(&east(130.0));
    s.transform_nodes(key, &copies[2..3], &mirrored).unwrap();
    s.transform_nodes(key, &copies[3..], &turn([1.0, 0.0, 0.0], 0.3))
        .unwrap();
    let v = json(&export_cityjson(s.project(), None).unwrap());
    assert_hygiene(&v);
    assert_eq!(objects(&v).len(), 4);
    for o in objects(&v) {
        assert_openings(&v, o, 4);
        // The recesses still cut into the solid.
        assert!((volume(&v, o) - HOUSE_M3).abs() < 0.05, "{}", volume(&v, o));
    }
}

/// Every face of a box labelled as a window: nothing to be the parent.
#[test]
fn openings_without_a_wall_face_have_no_parent() {
    let mut p = cube();
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    let id = doc.visible_object_ids()[0];
    let window = doc.add_material(kernel::Material {
        pbr: None,
        name: "wangungis:window".into(),
        color: kernel::Rgba8::rgb(0, 0, 0),
        texture: None,
    });
    let faces: Vec<_> = doc.object(id).unwrap().faces().keys().collect();
    for f in faces {
        doc.paint_face(id, f, Some(window)).unwrap();
    }
    let v = json(&export_cityjson(&p, None).unwrap());
    let semantics = &objects(&v)[0]["geometry"][0]["semantics"];
    assert_eq!(
        semantics["surfaces"],
        serde_json::json!(vec![serde_json::json!({"type": "Window"}); 6])
    );
    assert_eq!(semantics["values"], serde_json::json!([[0, 1, 2, 3, 4, 5]]));
}

/// The LOD 0 export adds a flat MultiSurface facing up, first, to every
/// building, and leaves the plain export as it was.
#[test]
fn lod0_is_the_ground_faces_turned_up() {
    let mut yard = rect(30.0, 5.0, 4.0, 4.0);
    yard.reverse();
    let mut s = Scene::new(project());
    s.add_footprints(&[
        building(rect(5.0, 5.0, 8.0, 6.0), vec![], 6.0, &[]),
        building(rect(25.0, 0.0, 14.0, 14.0), vec![yard], 3.0, &[]),
    ])
    .unwrap();
    let project = s.project();
    let (plain, report) = export_cityjson_report(project, None).unwrap();
    let (with, with_report) =
        wangungis_io::cityjson::export_cityjson_lod0_report(project, None).unwrap();
    assert_eq!(report, with_report);
    assert_eq!(plain, export_cityjson(project, None).unwrap());
    let (plain, with) = (json(&plain), json(&with));
    let mut areas = Vec::new();
    for (name, o) in with["CityObjects"].as_object().unwrap() {
        let geometry = o["geometry"].as_array().unwrap();
        assert_eq!(geometry.len(), 2);
        assert_eq!(geometry[0]["type"], "MultiSurface");
        assert_eq!(geometry[0]["lod"], "0");
        assert!(geometry[0].get("semantics").is_none());
        let solid = &plain["CityObjects"][name]["geometry"][0];
        assert_eq!(geometry[1]["lod"], solid["lod"]);
        let faces: Vec<Vec<Vec<usize>>> =
            serde_json::from_value(geometry[0]["boundaries"].clone()).unwrap();
        assert_eq!(faces.len(), 1);
        let verts = real_vertices(&with);
        let area: f64 = faces[0]
            .iter()
            .map(|ring| {
                let o = verts[ring[0]];
                (0..ring.len())
                    .map(|k| {
                        let (a, b) = (verts[ring[k]], verts[ring[(k + 1) % ring.len()]]);
                        assert!((a[2] - o[2]).abs() < 1e-6);
                        0.5 * ((a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]))
                    })
                    .sum::<f64>()
            })
            .sum();
        // Holes run the other way, so they subtract.
        areas.push(area.round());
    }
    areas.sort_by(f64::total_cmp);
    assert_eq!(areas, [48.0, 180.0]);
}
