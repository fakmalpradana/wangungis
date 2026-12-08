//! DXF footprint import: what is read, what is skipped, units, OCS.
#![allow(clippy::field_reassign_with_default)] // dxf entities are built by assigning fields.

use dxf::entities::{Circle, Entity, EntityType, Line, LwPolyline, Polyline, Text, Vertex};
use dxf::enums::{AcadVersion, Units};
use dxf::{Drawing, LwPolylineVertex, Point, Vector};
use proptest::prelude::*;
use wangungis_geo::Crs;
use wangungis_io::footprint::{Field, FootprintError, SkipReason, read_dxf, to_local};
use wangungis_scene::ProjectOrigin;

fn lw(points: &[([f64; 2], f64)], closed: bool) -> LwPolyline {
    let mut p = LwPolyline::default();
    p.vertices = points
        .iter()
        .map(|&(q, bulge)| LwPolylineVertex {
            x: q[0],
            y: q[1],
            bulge,
            ..Default::default()
        })
        .collect();
    p.set_is_closed(closed);
    p
}

fn square(s: f64) -> Vec<([f64; 2], f64)> {
    vec![
        ([0.0, 0.0], 0.0),
        ([s, 0.0], 0.0),
        ([s, s], 0.0),
        ([0.0, s], 0.0),
    ]
}

fn drawing(entities: Vec<Entity>) -> Drawing {
    let mut d = Drawing::new();
    // R12 has no LWPOLYLINE and no $INSUNITS.
    d.header.version = AcadVersion::R2000;
    for e in entities {
        d.add_entity(e);
    }
    d
}

fn ascii(d: &Drawing) -> Vec<u8> {
    let mut out = Vec::new();
    d.save(&mut out).unwrap();
    out
}

fn on_layer(mut e: Entity, layer: &str) -> Entity {
    e.common.layer = layer.to_string();
    e
}

fn lw_entity(p: LwPolyline) -> Entity {
    Entity::new(EntityType::LwPolyline(p))
}

fn area(ring: &[[f64; 2]]) -> f64 {
    let n = ring.len();
    (0..n)
        .map(|k| ring[k][0] * ring[(k + 1) % n][1] - ring[(k + 1) % n][0] * ring[k][1])
        .sum::<f64>()
        / 2.0
}

#[test]
fn closed_lwpolyline_is_one_footprint_with_its_layer() {
    let src = read_dxf(&ascii(&drawing(vec![on_layer(
        lw_entity(lw(&square(10.0), true)),
        "GEDUNG",
    )])))
    .unwrap();
    assert!(src.crs.is_none() && src.crs_error.is_none());
    assert!(src.skipped.is_empty());
    assert_eq!(src.field_names, ["layer"]);
    assert_eq!(src.footprints.len(), 1);
    let f = &src.footprints[0];
    assert_eq!(
        f.outer,
        [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]
    );
    assert!(f.holes.is_empty());
    assert_eq!(
        f.fields,
        [("layer".to_string(), Field::Text("GEDUNG".into()))]
    );
    assert_eq!(f.feature, 0);
}

#[test]
fn binary_dxf_reads_the_same() {
    let d = drawing(vec![lw_entity(lw(&square(10.0), true))]);
    let mut bin = Vec::new();
    d.save_binary(&mut bin).unwrap();
    assert_eq!(read_dxf(&bin).unwrap().footprints.len(), 1);
}

#[test]
fn a_polyline_that_ends_where_it_starts_is_closed_and_loses_the_duplicate() {
    let mut pts = square(10.0);
    pts.push(([0.0, 0.0], 0.0));
    let src = read_dxf(&ascii(&drawing(vec![lw_entity(lw(&pts, false))]))).unwrap();
    assert_eq!(src.footprints[0].outer.len(), 4);
}

#[test]
fn closed_2d_polyline_is_read_and_3d_or_open_ones_are_not() {
    let poly = |closed: bool, flags: i32| {
        let mut p = Polyline::default();
        for q in square(5.0) {
            p.add_vertex(
                &mut Drawing::new(),
                Vertex::new(Point::new(q.0[0], q.0[1], 0.0)),
            );
        }
        p.flags = flags | i32::from(closed);
        Entity::new(EntityType::Polyline(p))
    };
    let src = read_dxf(&ascii(&drawing(vec![
        poly(true, 0),
        poly(false, 0),
        poly(true, 8),
    ])))
    .unwrap();
    assert_eq!(src.footprints.len(), 1);
    assert_eq!(src.footprints[0].outer.len(), 4);
    assert_eq!(
        src.skipped,
        [(1, SkipReason::NotPolygon), (2, SkipReason::NotPolygon)]
    );
}

#[test]
fn a_bulge_becomes_points_on_the_arc() {
    // Bottom edge of a 10 x 5 box bulging down as a half circle (counter-clockwise
    // from (0,0) to (10,0) means the arc passes below the chord).
    let pts = [
        ([0.0, 0.0], 1.0),
        ([10.0, 0.0], 0.0),
        ([10.0, 5.0], 0.0),
        ([0.0, 5.0], 0.0),
    ];
    let src = read_dxf(&ascii(&drawing(vec![lw_entity(lw(&pts, true))]))).unwrap();
    let ring = &src.footprints[0].outer;
    // 4 corners and the arc's inner points: 24 segments make 23 inner points.
    assert!(ring.len() >= 4 + 23, "{}", ring.len());
    let arc: Vec<_> = ring.iter().filter(|p| p[1] < -1e-9).collect();
    assert!(arc.len() >= 22);
    for p in &arc {
        let r = (p[0] - 5.0).hypot(p[1]);
        assert!((r - 5.0).abs() <= 5.0 * 1e-9, "{p:?} r={r}");
    }
    // Lowest point is the bottom of the circle.
    let low = arc.iter().map(|p| p[1]).fold(f64::MAX, f64::min);
    assert!((low + 5.0).abs() < 0.05, "{low}");
    // A negative bulge goes the other way: the arc bulges into the box.
    let flipped = [([0.0, 0.0], -1.0), pts[1], pts[2], pts[3]];
    let src = read_dxf(&ascii(&drawing(vec![lw_entity(lw(&flipped, true))]))).unwrap();
    assert!(src.footprints[0].outer.iter().all(|p| p[1] > -1e-9));
    let (a, b) = (area(ring), area(&src.footprints[0].outer));
    assert!(a > 50.0 && b < 50.0, "{a} {b}");
}

#[test]
fn a_quarter_bulge_has_a_quarter_of_the_segments() {
    // bulge tan(pi/8): 90 degrees, 12 segments, from (0,0) to (10,0).
    let b = (std::f64::consts::PI / 8.0).tan();
    let pts = [([0.0, 0.0], b), ([10.0, 0.0], 0.0), ([5.0, 20.0], 0.0)];
    let src = read_dxf(&ascii(&drawing(vec![lw_entity(lw(&pts, true))]))).unwrap();
    assert_eq!(src.footprints[0].outer.len(), 3 + 11);
}

#[test]
fn circle_is_48_points_on_the_circle() {
    let mut c = Circle::default();
    c.center = Point::new(100.0, 200.0, 0.0);
    c.radius = 7.0;
    let src = read_dxf(&ascii(&drawing(vec![Entity::new(EntityType::Circle(c))]))).unwrap();
    let ring = &src.footprints[0].outer;
    assert_eq!(ring.len(), 48);
    for p in ring {
        assert!(((p[0] - 100.0).hypot(p[1] - 200.0) - 7.0).abs() <= 7.0 * 1e-9);
    }
    let want = std::f64::consts::PI * 49.0;
    let got = area(ring);
    assert!(got < want && (want - got) / want < 0.005, "{got} {want}");
}

#[test]
fn everything_else_is_not_a_polygon_and_degenerate_ones_are_named() {
    let mut line = Line::default();
    line.p2 = Point::new(1.0, 1.0, 0.0);
    let mut text = Text::default();
    text.value = "hello".into();
    let two = [([0.0, 0.0], 0.0), ([1.0, 0.0], 0.0)];
    let src = read_dxf(&ascii(&drawing(vec![
        Entity::new(EntityType::Line(line)),
        Entity::new(EntityType::Text(text)),
        lw_entity(lw(&square(4.0), false)),
        lw_entity(lw(&two, true)),
        lw_entity(lw(&[], true)),
        Entity::new(EntityType::Insert(Default::default())),
        lw_entity(lw(&square(4.0), true)),
    ])))
    .unwrap();
    assert_eq!(src.footprints.len(), 1);
    assert_eq!(src.footprints[0].feature, 6);
    assert_eq!(
        src.skipped,
        [
            (0, SkipReason::NotPolygon),
            (1, SkipReason::NotPolygon),
            (2, SkipReason::NotPolygon),
            (3, SkipReason::Degenerate),
            (4, SkipReason::Empty),
            (5, SkipReason::NotPolygon),
        ]
    );
}

#[test]
fn extrusion_down_mirrors_x_and_a_tilted_plane_is_skipped() {
    let mut down = lw(&square(10.0), true);
    down.extrusion_direction = Vector::new(0.0, 0.0, -1.0);
    let mut tilted = lw(&square(10.0), true);
    tilted.extrusion_direction = Vector::new(0.0, 1.0, 0.0);
    let mut c = Circle::default();
    c.center = Point::new(5.0, 0.0, 0.0);
    c.radius = 1.0;
    c.normal = Vector::new(0.0, 0.0, -1.0);
    let src = read_dxf(&ascii(&drawing(vec![
        lw_entity(down),
        lw_entity(tilted),
        Entity::new(EntityType::Circle(c)),
    ])))
    .unwrap();
    assert_eq!(
        src.footprints[0].outer,
        [[0.0, 0.0], [-10.0, 0.0], [-10.0, 10.0], [0.0, 10.0]]
    );
    assert_eq!(src.skipped, [(1, SkipReason::NotPolygon)]);
    // The circle at x = 5 lands at x = -5.
    let ring = &src.footprints[1].outer;
    let cx = ring.iter().map(|p| p[0]).sum::<f64>() / ring.len() as f64;
    assert!((cx + 5.0).abs() < 1e-9, "{cx}");
}

#[test]
fn paper_space_is_ignored_and_not_counted() {
    let mut paper = lw_entity(lw(&square(3.0), true));
    paper.common.is_in_paper_space = true;
    let src = read_dxf(&ascii(&drawing(vec![
        paper,
        lw_entity(lw(&square(4.0), true)),
    ])))
    .unwrap();
    assert_eq!(src.footprints.len(), 1);
    assert_eq!(src.footprints[0].outer[1], [4.0, 0.0]);
    assert!(src.skipped.is_empty());
}

#[test]
fn the_drawing_unit_comes_from_insunits() {
    let unit = |u: Units| {
        let mut d = drawing(vec![lw_entity(lw(&square(4.0), true))]);
        d.header.default_drawing_units = u;
        read_dxf(&ascii(&d)).unwrap().unit_m
    };
    assert_eq!(unit(Units::Millimeters), Some(0.001));
    assert_eq!(unit(Units::Centimeters), Some(0.01));
    assert_eq!(unit(Units::Meters), Some(1.0));
    assert_eq!(unit(Units::Feet), Some(0.3048));
    assert_eq!(unit(Units::Inches), Some(0.0254));
    assert_eq!(unit(Units::Unitless), None);
    assert_eq!(unit(Units::Kilometers), None);
}

#[test]
fn junk_is_a_parse_error() {
    assert!(matches!(
        read_dxf(b"this is not a drawing"),
        Err(FootprintError::Parse(_))
    ));
}

#[test]
fn millimeter_drawing_in_utm_lands_in_local_meters() {
    let mm = |m: f64| m * 1000.0;
    let pts: Vec<_> = [
        [430_100.0, 9_150_200.0],
        [430_120.0, 9_150_200.0],
        [430_120.0, 9_150_210.0],
        [430_100.0, 9_150_210.0],
    ]
    .iter()
    .map(|p| ([mm(p[0]), mm(p[1])], 0.0))
    .collect();
    let mut d = drawing(vec![lw_entity(lw(&pts, true))]);
    d.header.default_drawing_units = Units::Millimeters;
    let mut src = read_dxf(&ascii(&d)).unwrap();
    src.scale(src.unit_m.unwrap());
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.0, 9_150_000.0, 0.0],
    };
    let (local, skipped) = to_local(&src, &Crs::from_epsg(32749).unwrap(), &origin);
    assert!(skipped.is_empty());
    assert_eq!(local.len(), 1);
    let mut ring = local[0].outer.clone();
    ring.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let want = [
        [100.0, 200.0],
        [100.0, 210.0],
        [120.0, 200.0],
        [120.0, 210.0],
    ];
    for (g, w) in ring.iter().zip(want) {
        assert!(
            (g[0] - w[0]).abs() < 1e-6 && (g[1] - w[1]).abs() < 1e-6,
            "{g:?} {w:?}"
        );
    }
    assert!((area(&local[0].outer) - 200.0).abs() < 1e-6);
}

proptest! {
    #[test]
    fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
        let _ = read_dxf(&bytes);
    }

    #[test]
    fn mutated_dxf_never_panics(seed in proptest::collection::vec((any::<usize>(), any::<u8>()), 1..8)) {
        let mut c = Circle::default();
        c.radius = 3.0;
        let mut bytes = ascii(&drawing(vec![
            lw_entity(lw(&[([0.0, 0.0], 0.5), ([4.0, 0.0], 0.0), ([4.0, 3.0], -0.3)], true)),
            Entity::new(EntityType::Circle(c)),
        ]));
        for (at, b) in seed {
            let i = at % bytes.len();
            bytes[i] = b;
        }
        let _ = read_dxf(&bytes);
    }

    #[test]
    fn any_bulge_gives_finite_points_or_a_skip(bulge in -1e6f64..1e6) {
        let pts = [([0.0, 0.0], bulge), ([10.0, 0.0], 0.0), ([5.0, 8.0], bulge)];
        let src = read_dxf(&ascii(&drawing(vec![lw_entity(lw(&pts, true))]))).unwrap();
        for f in &src.footprints {
            prop_assert!(f.outer.iter().flatten().all(|v| v.is_finite()));
        }
    }
}

#[test]
fn a_donut_of_two_half_circles_is_a_circle() {
    let r = 5.0;
    let pts = [([-r, 0.0], 1.0), ([r, 0.0], 1.0)];
    let src = read_dxf(&ascii(&drawing(vec![lw_entity(lw(&pts, true))]))).unwrap();
    let ring = &src.footprints[0].outer;
    for p in ring {
        assert!((p[0].hypot(p[1]) - r).abs() <= r * 1e-9, "{p:?}");
    }
    let want = std::f64::consts::PI * r * r;
    assert!((want - area(ring)) / want < 0.005, "{}", area(ring));
}

#[test]
fn a_close_but_not_equal_last_vertex_is_kept_in_any_unit() {
    // 1e-5 apart: degrees or millimeters, not a closing duplicate.
    let pts = [
        ([0.0, 0.0], 0.0),
        ([1e-3, 0.0], 0.0),
        ([1e-3, 1e-3], 0.0),
        ([0.0, 1e-5], 0.0),
    ];
    let src = read_dxf(&ascii(&drawing(vec![lw_entity(lw(&pts, false))]))).unwrap();
    assert!(src.footprints.is_empty());
    let mut closed = pts;
    closed[3].0 = [0.0, 1e-3];
    let src = read_dxf(&ascii(&drawing(vec![lw_entity(lw(&closed, true))]))).unwrap();
    assert_eq!(src.footprints[0].outer.len(), 4);
}

#[test]
fn repeated_closing_vertices_are_all_dropped() {
    let mut pts = square(10.0);
    pts.push(([0.0, 0.0], 0.0));
    pts.push(([0.0, 0.0], 0.0));
    let src = read_dxf(&ascii(&drawing(vec![lw_entity(lw(&pts, false))]))).unwrap();
    assert_eq!(src.footprints[0].outer.len(), 4);
}

#[test]
fn nan_extrusion_and_overflowing_geometry_are_skipped() {
    let mut p = lw(&square(10.0), true);
    p.extrusion_direction = Vector::new(f64::NAN, 0.0, 1.0);
    let mut q = lw(&square(10.0), true);
    q.extrusion_direction = Vector::new(0.0, 0.0, f64::NAN);
    let huge = [
        ([0.0, 0.0], 1e300),
        ([1e300, 0.0], 0.0),
        ([1e300, 1e300], 0.0),
    ];
    let mut c = Circle::default();
    c.center = Point::new(f64::INFINITY, 0.0, 0.0);
    c.radius = 1.0;
    let src = read_dxf(&ascii(&drawing(vec![
        lw_entity(p),
        lw_entity(q),
        lw_entity(lw(&huge, true)),
        Entity::new(EntityType::Circle(c)),
    ])))
    .unwrap();
    assert!(src.footprints.is_empty(), "{:?}", src.footprints);
    assert_eq!(src.skipped.len(), 4);
}

#[test]
fn a_mesh_closed_in_n_is_not_a_polygon() {
    let mut p = Polyline::default();
    for q in square(5.0) {
        p.add_vertex(
            &mut Drawing::new(),
            Vertex::new(Point::new(q.0[0], q.0[1], 0.0)),
        );
    }
    p.flags = 32 | 1;
    let src = read_dxf(&ascii(&drawing(vec![Entity::new(EntityType::Polyline(p))]))).unwrap();
    assert_eq!(src.skipped, [(0, SkipReason::NotPolygon)]);
}

/// A header date far past what chrono can hold made the `dxf` crate panic (found by
/// `mutated_dxf_never_panics`). It is an error now, never a panic.
#[test]
fn an_absurd_header_date_is_an_error_not_a_panic() {
    let base = ascii(&drawing(vec![]));
    let text = String::from_utf8(base).unwrap();
    let key = "$TDCREATE\r\n 40\r\n";
    let at = text.find(key).expect("the writer emits the creation date") + key.len();
    let end = at + text[at..].find("\r\n").unwrap();
    let bad = format!("{}24613830597060185391{}", &text[..at], &text[end..]);
    // Ok or Err are both fine; the point is that it returns.
    let _ = read_dxf(bad.as_bytes());
}
