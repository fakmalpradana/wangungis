//! Footprint import: GeoJSON and Shapefile reading, CRS handling, cleaning.

use std::path::{Path, PathBuf};

use proptest::prelude::*;
use shapefile::dbase::{self, FieldValue, TableWriterBuilder};
use shapefile::{Point, PointZ, Polygon, PolygonRing, PolygonZ};
use wangungis_geo::Crs;
use wangungis_io::footprint::{
    Field, Footprint, FootprintError, HeightRule, MIN_RING_AREA_M2, MIN_VERTEX_SPACING_M,
    SkipReason, Source, read_geojson, read_shapefile, to_local,
};
use wangungis_scene::{PROJECT_BOUND_M, ProjectOrigin};

const ORIGIN: ProjectOrigin = ProjectOrigin {
    epsg: 32749,
    origin: [430_000.0, 9_150_000.0, 0.0],
};

/// A legacy GeoJSON holding `features` in UTM 49S, so that no CRS change runs.
fn utm_collection(features: &str) -> Vec<u8> {
    format!(
        r#"{{"type":"FeatureCollection",
            "crs":{{"type":"name","properties":{{"name":"urn:ogc:def:crs:EPSG::32749"}}}},
            "features":[{features}]}}"#
    )
    .into_bytes()
}

fn feature(geometry: &str, props: &str) -> String {
    format!(r#"{{"type":"Feature","properties":{props},"geometry":{geometry}}}"#)
}

fn polygon_json(rings: &[&[[f64; 2]]]) -> String {
    let rings: Vec<String> = rings
        .iter()
        .map(|r| {
            let pts: Vec<String> = r.iter().map(|p| format!("[{},{}]", p[0], p[1])).collect();
            format!("[{}]", pts.join(","))
        })
        .collect();
    format!(
        r#"{{"type":"Polygon","coordinates":[{}]}}"#,
        rings.join(",")
    )
}

/// A square of side `s` with its corner at `(x, y)` in UTM, closed, CCW.
fn square(x: f64, y: f64, s: f64) -> Vec<[f64; 2]> {
    vec![[x, y], [x + s, y], [x + s, y + s], [x, y + s], [x, y]]
}

fn local(src: &Source) -> (Vec<Footprint>, Vec<(usize, SkipReason)>) {
    to_local(src, src.crs.as_ref().expect("a CRS"), &ORIGIN)
}

fn area(ring: &[[f64; 2]]) -> f64 {
    let n = ring.len();
    (0..n)
        .map(|k| ring[k][0] * ring[(k + 1) % n][1] - ring[(k + 1) % n][0] * ring[k][1])
        .sum::<f64>()
        / 2.0
}

fn one_polygon(rings: &[&[[f64; 2]]]) -> Source {
    read_geojson(&utm_collection(&feature(&polygon_json(rings), "{}"))).unwrap()
}

// ------------------------------------------------------------------ GeoJSON

#[test]
fn feature_collection_polygons_parts_and_skips() {
    let outer = square(430_000.0, 9_150_000.0, 100.0);
    let hole = [
        [430_040.0, 9_150_040.0],
        [430_040.0, 9_150_060.0],
        [430_060.0, 9_150_060.0],
        [430_060.0, 9_150_040.0],
        [430_040.0, 9_150_040.0],
    ];
    let a = square(430_200.0, 9_150_000.0, 10.0);
    let b = square(430_300.0, 9_150_000.0, 10.0);
    let multi = format!(
        r#"{{"type":"MultiPolygon","coordinates":[[{}],[{}]]}}"#,
        serde_ring(&a),
        serde_ring(&b)
    );
    let features = [
        feature(
            &polygon_json(&[&outer, &hole]),
            r#"{"name":"Hall","floors":3,"old":true,"note":null,"tags":["a","b"],"meta":{"k":1}}"#,
        ),
        feature(&multi, r#"{"name":"Twin"}"#),
        feature(r#"{"type":"Point","coordinates":[430000,9150000]}"#, "{}"),
        r#"{"type":"Feature","properties":{},"geometry":null}"#.to_string(),
    ]
    .join(",");
    let src = read_geojson(&utm_collection(&features)).unwrap();
    assert_eq!(src.crs.as_ref().and_then(Crs::epsg), Some(32749));
    assert!(src.crs_error.is_none());
    assert_eq!(src.footprints.len(), 3);
    assert_eq!(src.footprints[0].holes.len(), 1);
    assert_eq!(src.footprints[1].feature, 1);
    assert_eq!(src.footprints[2].feature, 1);
    assert_eq!(
        src.skipped,
        vec![(2, SkipReason::NotPolygon), (3, SkipReason::Empty)]
    );
    let f = &src.footprints[0].fields;
    let get = |k: &str| f.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    assert_eq!(get("name"), Some(Field::Text("Hall".into())));
    assert_eq!(get("floors"), Some(Field::Number(3.0)));
    assert_eq!(get("old"), Some(Field::Bool(true)));
    assert_eq!(get("note"), None, "null is not stored");
    assert_eq!(get("tags"), Some(Field::Text(r#"["a","b"]"#.into())));
    assert_eq!(get("meta"), Some(Field::Text(r#"{"k":1}"#.into())));
    for name in ["name", "floors", "old", "tags", "meta"] {
        assert!(src.field_names.contains(&name.to_string()), "{name}");
    }
    assert!(!src.field_names.contains(&"note".to_string()));

    let (kept, skipped) = local(&src);
    assert!(skipped.is_empty());
    assert_eq!(kept.len(), 3);
    assert_eq!(kept[0].holes.len(), 1);
    assert!((area(&kept[0].outer) - 10_000.0).abs() < 1e-6);
    assert!((area(&kept[0].holes[0]) + 400.0).abs() < 1e-6, "hole is CW");
    assert_eq!(kept[0].outer.len(), 4, "closing duplicate gone");
    assert!(kept[0].outer.iter().all(|p| p[0] >= 0.0 && p[0] <= 100.0));
}

fn serde_ring(r: &[[f64; 2]]) -> String {
    let pts: Vec<String> = r.iter().map(|p| format!("[{},{}]", p[0], p[1])).collect();
    format!("[{}]", pts.join(","))
}

#[test]
fn feature_and_bare_geometry_and_collection() {
    let sq = square(430_000.0, 9_150_000.0, 10.0);
    let crs = r#""crs":{"type":"name","properties":{"name":"EPSG:32749"}}"#;
    let bare = format!(
        r#"{{"type":"Polygon",{crs},"coordinates":[{}]}}"#,
        serde_ring(&sq)
    );
    let src = read_geojson(bare.as_bytes()).unwrap();
    assert_eq!((src.footprints.len(), src.skipped.len()), (1, 0));
    assert_eq!(src.crs.as_ref().and_then(Crs::epsg), Some(32749));

    let feat = format!(
        r#"{{"type":"Feature",{crs},"properties":{{"h":2}},"geometry":{}}}"#,
        polygon_json(&[&sq])
    );
    let src = read_geojson(feat.as_bytes()).unwrap();
    assert_eq!(src.footprints.len(), 1);
    assert_eq!(
        src.footprints[0].fields,
        vec![("h".into(), Field::Number(2.0))]
    );

    let gc = format!(
        r#"{{"type":"Feature",{crs},"properties":{{}},"geometry":{{"type":"GeometryCollection","geometries":[
            {{"type":"Point","coordinates":[1,2]}},{},{}]}}}}"#,
        polygon_json(&[&sq]),
        polygon_json(&[&square(430_100.0, 9_150_000.0, 5.0)])
    );
    let src = read_geojson(gc.as_bytes()).unwrap();
    assert_eq!(src.footprints.len(), 2);
    assert!(src.footprints.iter().all(|f| f.feature == 0));

    for empty in [
        r#"{"type":"Polygon","coordinates":[]}"#,
        r#"{"type":"MultiPolygon","coordinates":[]}"#,
        r#"{"type":"GeometryCollection","geometries":[{"type":"Polygon","coordinates":[]}]}"#,
    ] {
        let doc = format!(r#"{{"type":"Feature",{crs},"properties":{{}},"geometry":{empty}}}"#);
        let src = read_geojson(doc.as_bytes()).unwrap();
        assert_eq!(src.skipped, vec![(0, SkipReason::Empty)], "{empty}");
    }

    let only_points = format!(
        r#"{{"type":"Feature",{crs},"properties":{{}},"geometry":{{"type":"GeometryCollection","geometries":[
            {{"type":"Point","coordinates":[1,2]}}]}}}}"#
    );
    let src = read_geojson(only_points.as_bytes()).unwrap();
    assert_eq!(src.skipped, vec![(0, SkipReason::NotPolygon)]);
}

#[test]
fn position_z_is_ignored_and_garbage_is_an_error() {
    let z = r#"{"type":"Polygon","coordinates":[[[0,0,5],[10,0,5],[10,10,5],[0,10,5],[0,0,5]]]}"#;
    let src = read_geojson(z.as_bytes()).unwrap();
    assert_eq!(src.footprints[0].outer[1], [10.0, 0.0]);
    assert!(read_geojson(b"not json").is_err());
    assert!(read_geojson(&[0xff, 0xfe]).is_err());
    assert!(read_geojson(br#"{"type":"Nonsense"}"#).is_err());
}

#[test]
fn default_crs_is_wgs84_and_legacy_names_are_honored() {
    let sq = r#"{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,0]]]}"#;
    let src = read_geojson(sq.as_bytes()).unwrap();
    assert_eq!(src.crs.as_ref().and_then(Crs::epsg), Some(4326));
    let with = |name: &str| {
        let doc = format!(
            r#"{{"type":"Feature","crs":{{"type":"name","properties":{{"name":"{name}"}}}},"properties":{{}},"geometry":{sq}}}"#
        );
        read_geojson(doc.as_bytes()).unwrap()
    };
    for name in [
        "urn:ogc:def:crs:OGC:1.3:CRS84",
        "urn:ogc:def:crs:OGC::CRS84",
        "urn:ogc:def:crs:EPSG::4326",
        "EPSG:4326",
    ] {
        assert_eq!(
            with(name).crs.as_ref().and_then(Crs::epsg),
            Some(4326),
            "{name}"
        );
    }
    for name in [
        "urn:ogc:def:crs:EPSG::32749",
        "EPSG:32749",
        "urn:ogc:def:crs:EPSG:6.6:32749",
    ] {
        assert_eq!(
            with(name).crs.as_ref().and_then(Crs::epsg),
            Some(32749),
            "{name}"
        );
    }
    for name in [
        "urn:ogc:def:crs:EPSG::99999",
        "EPSG:abc",
        "something else",
        "EPSG:32749foo",
        "EPSG:+32749",
        "urn:ogc:def:crs:EPSG::32749::x",
        "urn:ogc:def:crs:EPSG:32749",
        "urn:ogc:def:crs:EPSG:a:b:32749",
        "urn:ogc:def:crs:OGC:1.3:CRS84x",
        "xcrs84",
        "urn:ogc:def:crs:OGC:2:CRS84",
    ] {
        let s = with(name);
        assert!(s.crs.is_none() && s.crs_error.is_some(), "{name}");
        assert_eq!(s.footprints.len(), 1, "still read");
    }
    for crs in ["null", r#"{"type":"link","properties":{"href":"x"}}"#] {
        let doc = format!(r#"{{"type":"Feature","crs":{crs},"properties":{{}},"geometry":{sq}}}"#);
        let s = read_geojson(doc.as_bytes()).unwrap();
        assert!(s.crs.is_none() && s.crs_error.is_some(), "{crs}");
    }
}

// ----------------------------------------------------------------- cleaning

#[test]
fn bowtie_becomes_two_triangles() {
    let bow = [
        [430_000.0, 9_150_000.0],
        [430_010.0, 9_150_010.0],
        [430_010.0, 9_150_000.0],
        [430_000.0, 9_150_010.0],
        [430_000.0, 9_150_000.0],
    ];
    let src = one_polygon(&[&bow]);
    let (kept, skipped) = local(&src);
    assert!(skipped.is_empty());
    assert_eq!(kept.len(), 2);
    for f in &kept {
        assert_eq!(f.outer.len(), 3);
        assert!((area(&f.outer) - 25.0).abs() < 1e-6, "{}", area(&f.outer));
        assert_eq!(f.feature, 0);
    }
}

#[test]
fn orientation_is_fixed_whatever_the_input() {
    let mut cw = square(430_000.0, 9_150_000.0, 10.0);
    cw.reverse();
    let mut hole = vec![
        [430_003.0, 9_150_003.0],
        [430_007.0, 9_150_003.0],
        [430_007.0, 9_150_007.0],
        [430_003.0, 9_150_007.0],
        [430_003.0, 9_150_003.0],
    ];
    // Hole wound the same way as the outer ring: it is still a hole.
    for h in [hole.clone(), {
        hole.reverse();
        hole.clone()
    }] {
        let src = one_polygon(&[&cw, &h]);
        let (kept, _) = local(&src);
        assert_eq!(kept.len(), 1);
        assert!(area(&kept[0].outer) > 99.0);
        assert!(area(&kept[0].holes[0]) < -15.0);
    }
}

#[test]
fn duplicates_and_slivers_and_degenerates() {
    // Repeated vertices, one 0.5 mm away.
    let ring = [
        [430_000.0, 9_150_000.0],
        [430_000.0, 9_150_000.0],
        [430_000.000_5, 9_150_000.0],
        [430_010.0, 9_150_000.0],
        [430_010.0, 9_150_010.0],
        [430_000.0, 9_150_010.0],
        [430_000.0, 9_150_000.0],
    ];
    let (kept, _) = local(&one_polygon(&[&ring]));
    assert_eq!(kept[0].outer.len(), 4);

    // A hole under the minimum area is filled in.
    let tiny = [
        [430_001.0, 9_150_001.0],
        [430_001.05, 9_150_001.0],
        [430_001.05, 9_150_001.05],
        [430_001.0, 9_150_001.05],
        [430_001.0, 9_150_001.0],
    ];
    const { assert!(0.05 * 0.05 < MIN_RING_AREA_M2) };
    let (kept, _) = local(&one_polygon(&[
        &square(430_000.0, 9_150_000.0, 10.0),
        &tiny,
    ]));
    assert!(kept[0].holes.is_empty());

    // Under the minimum area, collinear, and two points: Degenerate.
    let sliver = square(430_000.0, 9_150_000.0, 0.05);
    let line = [
        [430_000.0, 9_150_000.0],
        [430_005.0, 9_150_000.0],
        [430_010.0, 9_150_000.0],
        [430_000.0, 9_150_000.0],
    ];
    let two = [[430_000.0, 9_150_000.0], [430_010.0, 9_150_000.0]];
    for ring in [&sliver[..], &line[..], &two[..]] {
        let (kept, skipped) = local(&one_polygon(&[ring]));
        assert!(kept.is_empty());
        assert_eq!(skipped, vec![(0, SkipReason::Degenerate)]);
    }
}

#[test]
fn outside_the_project_is_skipped_not_clipped() {
    let near = square(430_000.0, 9_150_000.0, 10.0);
    let far = square(430_000.0 + PROJECT_BOUND_M - 5.0, 9_150_000.0, 10.0);
    let edge = square(430_000.0 + PROJECT_BOUND_M - 20.0, 9_150_000.0, 10.0);
    let features = [near, far, edge]
        .iter()
        .map(|r| feature(&polygon_json(&[r]), "{}"))
        .collect::<Vec<_>>()
        .join(",");
    let src = read_geojson(&utm_collection(&features)).unwrap();
    let (kept, skipped) = local(&src);
    assert_eq!(skipped, vec![(1, SkipReason::OutOfProject)]);
    assert_eq!(
        kept.iter().map(|f| f.feature).collect::<Vec<_>>(),
        vec![0, 2]
    );
    assert!(
        kept.iter()
            .flat_map(|f| &f.outer)
            .flatten()
            .all(|v| v.abs() <= PROJECT_BOUND_M)
    );
}

#[test]
fn nothing_not_finite_reaches_the_output() {
    let f = |outer: Vec<[f64; 2]>| Footprint {
        outer,
        holes: vec![],
        fields: vec![],
        feature: 0,
    };
    let src = Source {
        crs: Some(Crs::from_epsg(32749).unwrap()),
        crs_error: None,
        footprints: vec![
            f(vec![[f64::NAN, 0.0], [1.0, 0.0], [1.0, 1.0]]),
            f(vec![[0.0, 0.0], [f64::INFINITY, 0.0], [1.0, 1.0]]),
            f(vec![
                [430_000.0, 9_150_000.0],
                [430_010.0, 9_150_000.0],
                [430_010.0, 9_150_010.0],
            ]),
        ],
        skipped: vec![],
        field_names: vec![],
        unit_m: None,
    };
    let wgs = Crs::wgs84();
    for from in [src.crs.clone().unwrap(), wgs] {
        let (kept, skipped) = to_local(&src, &from, &ORIGIN);
        assert!(
            kept.iter()
                .flat_map(|f| &f.outer)
                .flatten()
                .all(|v| v.is_finite())
        );
        assert!(
            skipped
                .iter()
                .take(2)
                .all(|(_, why)| *why == SkipReason::Transform)
        );
    }
    // A project CRS that is not projected meters refuses everything.
    let geographic = ProjectOrigin {
        epsg: 4326,
        origin: [0.0; 3],
    };
    let (kept, skipped) = to_local(&src, src.crs.as_ref().unwrap(), &geographic);
    assert!(kept.is_empty());
    assert_eq!(skipped.len(), 3);
    assert!(skipped.iter().all(|(_, why)| *why == SkipReason::Transform));
}

#[test]
fn different_crs_is_transformed() {
    // A WGS84 square near lon 110.5, lat -7.8 (UTM 49S) into a UTM 49S project.
    let doc = r#"{"type":"Polygon","coordinates":[[[110.5,-7.8],[110.5001,-7.8],[110.5001,-7.7999],[110.5,-7.7999],[110.5,-7.8]]]}"#;
    let src = read_geojson(doc.as_bytes()).unwrap();
    let to = Crs::from_epsg(32749).unwrap();
    let mut pts = [[110.5, -7.8]];
    wangungis_geo::Transformer::new(&Crs::wgs84(), &to)
        .transform(&mut pts)
        .unwrap();
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [pts[0][0] - 3.0, pts[0][1] - 4.0, 0.0],
    };
    let (kept, skipped) = to_local(&src, src.crs.as_ref().unwrap(), &origin);
    assert!(skipped.is_empty());
    let near = kept[0]
        .outer
        .iter()
        .any(|p| (p[0] - 3.0).abs() < 1e-3 && (p[1] - 4.0).abs() < 1e-3);
    assert!(near, "{:?}", kept[0].outer);
}

// ----------------------------------------------------- accuracy vs. pyproj

/// WGS84 -> projected within 1 mm of PROJ (`tests/fixtures/crs`), through the
/// whole import: a triangle with one vertex on each fixture point.
#[test]
fn fixture_points_land_within_1_mm_of_pyproj() {
    let csv =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/crs/wgs84_to_projected.csv");
    let text = std::fs::read_to_string(csv).unwrap();
    let mut checked = 0;
    let mut worst: f64 = 0.0;
    for line in text.lines().skip(1) {
        let v: Vec<f64> = line.split(',').map(|s| s.parse().unwrap()).collect();
        let (epsg, lon, lat, x, y) = (v[0] as u32, v[1], v[2], v[3], v[4]);
        // RD New is checked against PROJ's Helmert to 1 m in `geo`, not 1 mm.
        if epsg == 28992 || lat.abs() > 79.0 {
            continue;
        }
        let d = 1e-4;
        let doc = format!(
            r#"{{"type":"Polygon","coordinates":[[[{lon},{lat}],[{},{lat}],[{lon},{}],[{lon},{lat}]]]}}"#,
            lon + d,
            lat + d
        );
        let src = read_geojson(doc.as_bytes()).unwrap();
        let origin = ProjectOrigin {
            epsg,
            origin: [x - 7.0, y - 5.0, 0.0],
        };
        let (kept, skipped) = to_local(&src, src.crs.as_ref().unwrap(), &origin);
        assert!(skipped.is_empty(), "{line}: {skipped:?}");
        let best = kept[0]
            .outer
            .iter()
            .map(|p| (p[0] - 7.0).hypot(p[1] - 5.0))
            .fold(f64::MAX, f64::min);
        worst = worst.max(best);
        assert!(best <= 1e-3, "{line}: {best} m");
        checked += 1;
    }
    eprintln!("{checked} fixture points, worst {worst:.6} m");
    assert!(checked >= 400);
}

// ---------------------------------------------------------------- Shapefile

const PRJ_UTM49S: &str = r#"PROJCS["WGS 84 / UTM zone 49S",GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563,AUTHORITY["EPSG","7030"]],AUTHORITY["EPSG","6326"]],PRIMEM["Greenwich",0,AUTHORITY["EPSG","8901"]],UNIT["degree",0.0174532925199433,AUTHORITY["EPSG","9122"]],AUTHORITY["EPSG","4326"]],PROJECTION["Transverse_Mercator"],PARAMETER["latitude_of_origin",0],PARAMETER["central_meridian",111],PARAMETER["scale_factor",0.9996],PARAMETER["false_easting",500000],PARAMETER["false_northing",10000000],UNIT["metre",1,AUTHORITY["EPSG","9001"]],AUTHORITY["EPSG","32749"]]"#;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("wangungis-fp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
    fn path(&self, file: &str) -> PathBuf {
        self.0.join(file)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn table() -> TableWriterBuilder {
    TableWriterBuilder::new()
        .add_character_field("NAME".try_into().unwrap(), 20)
        .add_numeric_field("FLOORS".try_into().unwrap(), 8, 0)
        .add_numeric_field("HEIGHT".try_into().unwrap(), 10, 2)
        .add_logical_field("OLD".try_into().unwrap())
        .add_date_field("BUILT".try_into().unwrap())
        .add_character_field("EMPTY".try_into().unwrap(), 10)
}

fn record(name: &str, floors: f64, height: f64, old: bool) -> dbase::Record {
    let mut r = dbase::Record::default();
    r.insert("NAME".into(), FieldValue::Character(Some(name.into())));
    r.insert("FLOORS".into(), FieldValue::Numeric(Some(floors)));
    r.insert("HEIGHT".into(), FieldValue::Numeric(Some(height)));
    r.insert("OLD".into(), FieldValue::Logical(Some(old)));
    r.insert(
        "BUILT".into(),
        FieldValue::Date(Some(dbase::Date::new(7, 3, 1999).unwrap())),
    );
    r.insert("EMPTY".into(), FieldValue::Character(None));
    r
}

fn pt(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn write_polygons(dir: &TempDir) -> PathBuf {
    let shp = dir.path("b.shp");
    let mut w = shapefile::Writer::from_path(&shp, table()).unwrap();
    let with_hole = Polygon::with_rings(vec![
        PolygonRing::Outer(vec![
            pt(430_000.0, 9_150_000.0),
            pt(430_000.0, 9_150_100.0),
            pt(430_100.0, 9_150_100.0),
            pt(430_100.0, 9_150_000.0),
        ]),
        PolygonRing::Inner(vec![
            pt(430_040.0, 9_150_040.0),
            pt(430_060.0, 9_150_040.0),
            pt(430_060.0, 9_150_060.0),
            pt(430_040.0, 9_150_060.0),
        ]),
    ]);
    w.write_shape_and_record(&with_hole, &record("Hall", 3.0, 9.5, true))
        .unwrap();
    // Two parts; the hole belongs to the second.
    let two = Polygon::with_rings(vec![
        PolygonRing::Outer(vec![
            pt(430_200.0, 9_150_000.0),
            pt(430_200.0, 9_150_010.0),
            pt(430_210.0, 9_150_010.0),
            pt(430_210.0, 9_150_000.0),
        ]),
        PolygonRing::Outer(vec![
            pt(430_300.0, 9_150_000.0),
            pt(430_300.0, 9_150_050.0),
            pt(430_350.0, 9_150_050.0),
            pt(430_350.0, 9_150_000.0),
        ]),
        PolygonRing::Inner(vec![
            pt(430_310.0, 9_150_010.0),
            pt(430_320.0, 9_150_010.0),
            pt(430_320.0, 9_150_020.0),
            pt(430_310.0, 9_150_020.0),
        ]),
    ]);
    w.write_shape_and_record(&two, &record("Twin", 1.0, 3.0, false))
        .unwrap();
    drop(w);
    shp
}

#[test]
fn shapefile_polygons_holes_parts_and_fields() {
    let dir = TempDir::new("poly");
    let shp = write_polygons(&dir);
    std::fs::write(dir.path("b.prj"), PRJ_UTM49S).unwrap();
    let src = read_shapefile(&shp).unwrap();
    assert_eq!(src.crs.as_ref().and_then(Crs::epsg), Some(32749));
    assert!(src.crs_error.is_none());
    assert!(src.skipped.is_empty());
    // One footprint per record; the second one's parts split in `to_local`.
    assert_eq!(src.footprints.len(), 2);
    assert_eq!(src.footprints[0].holes.len(), 1);
    assert_eq!(src.footprints[1].holes.len(), 2);
    assert_eq!(src.field_names.len(), 6);
    let f = &src.footprints[0].fields;
    let get = |k: &str| f.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    assert_eq!(get("NAME"), Some(Field::Text("Hall".into())));
    assert_eq!(get("FLOORS"), Some(Field::Number(3.0)));
    assert_eq!(get("HEIGHT"), Some(Field::Number(9.5)));
    assert_eq!(get("OLD"), Some(Field::Bool(true)));
    assert_eq!(get("BUILT"), Some(Field::Text("1999-03-07".into())));
    assert_eq!(get("EMPTY"), None);
    assert_eq!(
        src.footprints[0].height(&HeightRule::Attr {
            name: "height".into(),
            default: 6.0
        }),
        (9.5, false)
    );

    let (kept, skipped) = local(&src);
    assert!(skipped.is_empty());
    assert_eq!(kept.len(), 3);
    assert_eq!(
        [0, 1, 1],
        [kept[0].feature, kept[1].feature, kept[2].feature]
    );
    assert!((area(&kept[0].outer) - 10_000.0).abs() < 1e-6);
    assert!(area(&kept[0].outer) > 0.0 && area(&kept[0].holes[0]) < 0.0);
    let holed = kept.iter().filter(|f| f.holes.len() == 1).count();
    assert_eq!(
        holed, 2,
        "the hole stayed with the second part's outer ring"
    );
    let small = kept.iter().find(|f| f.holes.is_empty()).unwrap();
    assert!((area(&small.outer) - 100.0).abs() < 1e-6);
}

#[test]
fn shapefile_without_prj_or_dbf_and_uppercase_extensions() {
    let dir = TempDir::new("bare");
    let shp = write_polygons(&dir);
    let src = read_shapefile(&shp).unwrap();
    assert!(src.crs.is_none() && src.crs_error.is_none());
    assert_eq!(src.footprints.len(), 2);

    std::fs::write(dir.path("b.prj"), PRJ_UTM49S).unwrap();
    std::fs::rename(dir.path("b.prj"), dir.path("b.PRJ")).unwrap();
    std::fs::rename(dir.path("b.dbf"), dir.path("b.DBF")).unwrap();
    let src = read_shapefile(&shp).unwrap();
    assert_eq!(src.crs.as_ref().and_then(Crs::epsg), Some(32749));
    assert!(!src.footprints[0].fields.is_empty());

    std::fs::remove_file(dir.path("b.DBF")).unwrap();
    let src = read_shapefile(&shp).unwrap();
    assert_eq!(src.footprints.len(), 2);
    assert!(src.footprints[0].fields.is_empty() && src.field_names.is_empty());

    std::fs::write(dir.path("b.PRJ"), "not wkt").unwrap();
    let src = read_shapefile(&shp).unwrap();
    assert!(src.crs.is_none() && src.crs_error.is_some());
    assert_eq!(src.footprints.len(), 2);
}

#[test]
fn shapefile_polygon_z_and_other_shape_types() {
    let dir = TempDir::new("z");
    let shp = dir.path("z.shp");
    let mut w = shapefile::Writer::from_path(&shp, table()).unwrap();
    let z = PolygonZ::new(PolygonRing::Outer(vec![
        PointZ::new(430_000.0, 9_150_000.0, 7.0, 0.0),
        PointZ::new(430_000.0, 9_150_010.0, 7.0, 0.0),
        PointZ::new(430_010.0, 9_150_010.0, 7.0, 0.0),
        PointZ::new(430_010.0, 9_150_000.0, 7.0, 0.0),
    ]));
    w.write_shape_and_record(&z, &record("z", 1.0, 2.0, false))
        .unwrap();
    drop(w);
    std::fs::write(dir.path("z.prj"), PRJ_UTM49S).unwrap();
    let src = read_shapefile(&shp).unwrap();
    assert_eq!(src.footprints.len(), 1);
    let (kept, _) = local(&src);
    assert!((area(&kept[0].outer) - 100.0).abs() < 1e-6);

    let pts = dir.path("p.shp");
    let mut w = shapefile::Writer::from_path(&pts, table()).unwrap();
    for i in 0..3 {
        w.write_shape_and_record(
            &pt(430_000.0 + f64::from(i), 9_150_000.0),
            &record("p", 1.0, 2.0, false),
        )
        .unwrap();
    }
    drop(w);
    let src = read_shapefile(&pts).unwrap();
    assert!(src.footprints.is_empty());
    assert_eq!(
        src.skipped,
        vec![
            (0, SkipReason::NotPolygon),
            (1, SkipReason::NotPolygon),
            (2, SkipReason::NotPolygon)
        ]
    );
}

#[test]
fn shapefile_nesting_does_not_depend_on_winding_tags() {
    let dir = TempDir::new("nest");
    let shp = dir.path("n.shp");
    let mut w = shapefile::Writer::from_path(&shp, table()).unwrap();
    let big = vec![
        pt(430_000.0, 9_150_000.0),
        pt(430_100.0, 9_150_000.0),
        pt(430_100.0, 9_150_100.0),
        pt(430_000.0, 9_150_100.0),
    ];
    let hole = vec![
        pt(430_040.0, 9_150_040.0),
        pt(430_060.0, 9_150_040.0),
        pt(430_060.0, 9_150_060.0),
        pt(430_040.0, 9_150_060.0),
    ];
    // Tags the wrong way round: the big ring is "Inner", the hole is "Outer".
    let wrong = Polygon::with_rings(vec![
        PolygonRing::Inner(big.clone()),
        PolygonRing::Outer(hole.clone()),
    ]);
    w.write_shape_and_record(&wrong, &record("wrong", 1.0, 1.0, false))
        .unwrap();
    // Two disjoint outer rings, and a hole in the second.
    let far: Vec<Point> = big.iter().map(|p| pt(p.x + 300.0, p.y)).collect();
    let far_hole: Vec<Point> = hole.iter().map(|p| pt(p.x + 300.0, p.y)).collect();
    let two = Polygon::with_rings(vec![
        PolygonRing::Outer(big.clone()),
        PolygonRing::Outer(far),
        PolygonRing::Inner(far_hole),
    ]);
    w.write_shape_and_record(&two, &record("two", 1.0, 1.0, false))
        .unwrap();
    drop(w);
    std::fs::write(dir.path("n.prj"), PRJ_UTM49S).unwrap();
    let src = read_shapefile(&shp).unwrap();
    assert_eq!(src.footprints.len(), 2);
    let (kept, skipped) = local(&src);
    assert!(skipped.is_empty());
    let of = |i: usize| {
        kept.iter()
            .filter(move |f| f.feature == i)
            .collect::<Vec<_>>()
    };
    let wrong = of(0);
    assert_eq!(wrong.len(), 1);
    assert_eq!(wrong[0].holes.len(), 1);
    assert!((area(&wrong[0].outer) - 10_000.0).abs() < 1e-6);
    assert!((area(&wrong[0].holes[0]) + 400.0).abs() < 1e-6);
    let two = of(1);
    assert_eq!(two.len(), 2);
    let mut shapes: Vec<(usize, f64)> = two
        .iter()
        .map(|f| (f.holes.len(), area(&f.outer)))
        .collect();
    shapes.sort_by_key(|s| s.0);
    assert_eq!(shapes[0].0, 0);
    assert_eq!(shapes[1].0, 1);
    assert!(shapes.iter().all(|s| (s.1 - 10_000.0).abs() < 1e-6));
    for f in &kept {
        assert_simple(f);
    }
}

#[test]
fn shapefile_missing_or_broken_is_an_error() {
    let dir = TempDir::new("bad");
    assert!(matches!(
        read_shapefile(&dir.path("nope.shp")),
        Err(FootprintError::Unreadable(_))
    ));
    std::fs::write(dir.path("junk.shp"), b"not a shapefile at all, really not").unwrap();
    assert!(matches!(
        read_shapefile(&dir.path("junk.shp")),
        Err(FootprintError::Parse(_))
    ));
}

#[test]
fn dbf_with_another_record_count_is_a_parse_error() {
    let dir = TempDir::new("count");
    let shp = write_polygons(&dir);
    // A dbf of one record next to a shapefile of two shapes.
    let other = dir.path("other.shp");
    let mut w = shapefile::Writer::from_path(&other, table()).unwrap();
    let sq = Polygon::new(PolygonRing::Outer(vec![
        pt(0.0, 0.0),
        pt(0.0, 1.0),
        pt(1.0, 1.0),
        pt(1.0, 0.0),
    ]));
    w.write_shape_and_record(&sq, &record("x", 1.0, 1.0, false))
        .unwrap();
    drop(w);
    std::fs::copy(dir.path("other.dbf"), dir.path("b.dbf")).unwrap();
    assert!(matches!(
        read_shapefile(&shp),
        Err(FootprintError::Parse(_))
    ));
}

#[test]
fn a_directory_named_like_a_sibling_is_not_one() {
    let dir = TempDir::new("dirsib");
    let shp = write_polygons(&dir);
    std::fs::remove_file(dir.path("b.dbf")).unwrap();
    std::fs::create_dir(dir.path("b.DBF")).unwrap();
    assert!(read_shapefile(&shp).is_ok());
}

// ------------------------------------------------------------------- height

#[test]
fn height_rules() {
    let fp = |fields: Vec<(&str, Field)>| Footprint {
        outer: vec![],
        holes: vec![],
        fields: fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        feature: 0,
    };
    let rule = HeightRule::Attr {
        name: "h".into(),
        default: 6.0,
    };
    assert_eq!(
        fp(vec![("h", Field::Number(12.5))]).height(&rule),
        (12.5, false)
    );
    assert_eq!(
        fp(vec![("H", Field::Number(12.5))]).height(&rule),
        (12.5, false)
    );
    assert_eq!(
        fp(vec![("h", Field::Text(" 7,25 ".into()))]).height(&rule),
        (7.25, false)
    );
    assert_eq!(
        fp(vec![("h", Field::Text("7.25".into()))]).height(&rule),
        (7.25, false)
    );
    for bad in [
        Field::Number(0.0),
        Field::Number(-3.0),
        Field::Number(f64::NAN),
        Field::Number(f64::INFINITY),
        Field::Text("tall".into()),
        Field::Text("".into()),
        Field::Bool(true),
    ] {
        assert_eq!(fp(vec![("h", bad)]).height(&rule), (6.0, true));
    }
    assert_eq!(fp(vec![]).height(&rule), (6.0, true));
    assert_eq!(fp(vec![]).height(&HeightRule::Fixed(4.0)), (4.0, false));
}

// ----------------------------------------------------------------- property

fn orient(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn crosses(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    orient(a, b, c) * orient(a, b, d) < 0.0 && orient(c, d, a) * orient(c, d, b) < 0.0
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Distance from `p` to segment `a`-`b`, and where along it (0..1).
fn to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> (f64, f64) {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (dist(p, [a[0] + t * dx, a[1] + t * dy]), t)
}

fn inside(ring: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut inside = false;
    for k in 0..ring.len() {
        let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
    }
    inside
}

/// Panics unless the footprint is a simple polygon the kernel can take: rings
/// wound right and big enough, no repeated or crowded vertices, no edge crossing,
/// touching or overlapping another, holes strictly inside the outer ring.
fn assert_simple(f: &Footprint) {
    if let Err(why) = simple(f) {
        panic!("{why}: {f:?}");
    }
}

fn simple(f: &Footprint) -> Result<(), String> {
    let rings: Vec<&Vec<[f64; 2]>> = std::iter::once(&f.outer).chain(&f.holes).collect();
    if area(&f.outer) < MIN_RING_AREA_M2 {
        return Err("outer ring too small or clockwise".into());
    }
    for h in &f.holes {
        if area(h) > -MIN_RING_AREA_M2 {
            return Err("hole too small or counter-clockwise".into());
        }
        if !h.iter().all(|p| inside(&f.outer, *p)) {
            return Err("hole not inside the outer ring".into());
        }
    }
    let all: Vec<[f64; 2]> = rings.iter().flat_map(|r| r.iter().copied()).collect();
    for (i, a) in all.iter().enumerate() {
        if !a.iter().all(|v| v.is_finite()) {
            return Err("not finite".into());
        }
        for b in &all[i + 1..] {
            if dist(*a, *b) < 1e-9 {
                return Err("repeated vertex".into());
            }
        }
    }
    for r in &rings {
        for k in 0..r.len() {
            if dist(r[k], r[(k + 1) % r.len()]) < MIN_VERTEX_SPACING_M {
                return Err("consecutive vertices too close".into());
            }
        }
    }
    let edges: Vec<([f64; 2], [f64; 2])> = rings
        .iter()
        .flat_map(|r| (0..r.len()).map(move |k| (r[k], r[(k + 1) % r.len()])))
        .collect();
    for (i, e) in edges.iter().enumerate() {
        for (j, g) in edges.iter().enumerate() {
            if i < j && crosses(e.0, e.1, g.0, g.1) {
                return Err("edges cross".into());
            }
            if i != j {
                // A vertex of `g` strictly inside `e`: touching or collinear overlap.
                for p in [g.0, g.1] {
                    let (d, t) = to_segment(p, e.0, e.1);
                    if d < 1e-9 && t > 0.0 && t < 1.0 {
                        return Err("vertex on another edge".into());
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn near_edge_spike_and_thin_strip_stay_simple() {
    let rings_of = |outer: &[[f64; 2]], holes: &[Vec<[f64; 2]>]| {
        let src = Source {
            crs: Some(Crs::from_epsg(32749).unwrap()),
            crs_error: None,
            footprints: vec![Footprint {
                outer: outer.to_vec(),
                holes: holes.to_vec(),
                fields: vec![],
                feature: 0,
            }],
            skipped: vec![],
            field_names: vec![],
            unit_m: None,
        };
        local(&src).0
    };
    let o = |x: f64, y: f64| [430_000.0 + x, 9_150_000.0 + y];
    // A spike 0.4 mm wide, 5 m long, on the top edge.
    let spike = [
        o(0.0, 0.0),
        o(10.0, 0.0),
        o(10.0, 10.0),
        o(5.0004, 10.0),
        o(5.0002, 15.0),
        o(5.0, 10.0),
        o(0.0, 10.0),
    ];
    let kept = rings_of(&spike, &[]);
    assert!(!kept.is_empty());
    kept.iter().for_each(assert_simple);
    // A thin outer strip (0.7 mm) between the outer ring and a hole.
    let outer = [o(0.0, 0.0), o(10.0, 0.0), o(10.0, 10.0), o(0.0, 10.0)];
    let hole = vec![o(0.0007, 1.0), o(9.0, 1.0), o(9.0, 9.0), o(0.0007, 9.0)];
    let kept = rings_of(&outer, &[hole]);
    assert!(!kept.is_empty());
    for f in &kept {
        assert_simple(f);
        assert!(area(&f.outer) > 99.0, "the outer ring stays the outer ring");
    }
    // A hole whose own merge leaves it two points: dropped, never promoted.
    let sliver_hole = vec![
        o(4.0, 4.0),
        o(4.0004, 4.0),
        o(4.0004, 4.0004),
        o(4.0, 4.0004),
    ];
    let kept = rings_of(&outer, &[sliver_hole]);
    assert_eq!(kept.len(), 1);
    assert!(kept[0].holes.is_empty() && area(&kept[0].outer) > 99.0);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    /// Whatever random ring goes in, what comes out is simple.
    #[test]
    fn cleaned_footprints_are_simple(
        pts in proptest::collection::vec((0.0..100.0f64, 0.0..100.0f64), 3..14),
        hole in proptest::collection::vec((20.0..80.0f64, 20.0..80.0f64), 0..8),
    ) {
        let ring = |p: &[(f64, f64)]| -> Vec<[f64; 2]> {
            p.iter().map(|&(x, y)| [430_000.0 + x, 9_150_000.0 + y]).collect()
        };
        let outer = ring(&pts);
        let holes: Vec<Vec<[f64; 2]>> = if hole.len() >= 3 { vec![ring(&hole)] } else { vec![] };
        let src = Source {
            crs: Some(Crs::from_epsg(32749).unwrap()),
            crs_error: None,
            footprints: vec![Footprint { outer, holes, fields: vec![], feature: 0 }],
            skipped: vec![],
            field_names: vec![],
            unit_m: None,
        };
        let (kept, skipped) = local(&src);
        prop_assert!(kept.is_empty() == !skipped.is_empty());
        for f in &kept {
            prop_assert_eq!(simple(f), Ok(()), "{:?}", f);
        }
    }

    /// Points a millimeter or less apart, on a coarse grid: the shapes that
    /// merging close vertices can turn into crossings.
    #[test]
    fn crowded_vertices_stay_simple(
        pts in proptest::collection::vec((0..6u32, 0..6u32, -1.5..1.5f64, -1.5..1.5f64, any::<bool>()), 3..10),
    ) {
        let mut outer = Vec::new();
        for (gx, gy, jx, jy, twin) in &pts {
            let p = [430_000.0 + f64::from(*gx) * 4.0, 9_150_000.0 + f64::from(*gy) * 4.0];
            outer.push(p);
            if *twin {
                outer.push([p[0] + jx * 1e-3, p[1] + jy * 1e-3]);
            }
        }
        let src = Source {
            crs: Some(Crs::from_epsg(32749).unwrap()),
            crs_error: None,
            footprints: vec![Footprint { outer, holes: vec![], fields: vec![], feature: 0 }],
            skipped: vec![],
            field_names: vec![],
            unit_m: None,
        };
        let (kept, _) = local(&src);
        for f in &kept {
            prop_assert_eq!(simple(f), Ok(()), "{:?}", f);
        }
    }
}
