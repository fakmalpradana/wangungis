//! Move on the parts of a 2D drawing: a corner, a line or a region, and moving
//! the whole things Select had picked.

use inference::{ApertureMode, Axis, PickRay, SnapKind, SnapQuery, SnapWeights};
use kernel::{NodeId, Plane, Point3, SketchId, Transform, Vec3};
use proptest::prelude::*;
use wangungis_i18n::t;
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::{Project, TileKey, node_points};
use wangungis_tools::tool::{Input, Tool};
use wangungis_tools::{EditError, Hit, PartKind, PartOwner, PartRef, Prism, Scene};

const APERTURE: f64 = 0.01;
const MM: f64 = 1e-6;

fn scene() -> Scene {
    let origin = ProjectOrigin {
        epsg: 32749,
        origin: [430_000.123, 9_150_000.456, 12.5],
    };
    Scene::new(Project::new(Some(origin)).unwrap())
}

fn p(x: f64, y: f64) -> Point3 {
    Point3::new(x, y, 0.0)
}

fn ground() -> Plane {
    Plane::from_point_normal(p(0.0, 0.0), Vec3::new(0.0, 0.0, 1.0)).unwrap()
}

/// Draws the closed outline `ring` on the ground.
fn outline(s: &mut Scene, ring: &[Point3]) {
    let segments: Vec<_> = (0..ring.len())
        .map(|k| (ring[k], ring[(k + 1) % ring.len()]))
        .collect();
    s.draw(None, ground(), &segments).unwrap();
}

fn rect(s: &mut Scene, lo: [f64; 2], hi: [f64; 2]) {
    outline(
        s,
        &[
            p(lo[0], lo[1]),
            p(hi[0], lo[1]),
            p(hi[0], hi[1]),
            p(lo[0], hi[1]),
        ],
    );
}

/// 4 x 3 with its low corner at (10, 10).
fn square() -> Scene {
    let mut s = scene();
    rect(&mut s, [10.0, 10.0], [14.0, 13.0]);
    s
}

fn hit(s: &mut Scene, at: [f64; 3]) -> Hit {
    s.snap(&SnapQuery {
        ray: ray(at),
        anchor: None,
        lock: None,
        aperture: APERTURE,
        aperture_mode: ApertureMode::Cone,
        constraint_plane: None,
        weights: SnapWeights::default(),
        soft_axis_aperture_scale: None,
        off_plane_points: false,
        see_through_points: false,
    })
    .expect("something there")
}

fn part(s: &mut Scene, at: [f64; 2], kind: PartKind) -> PartRef {
    let h = hit(s, [at[0], at[1], 0.0]);
    let part = s.part_at(&h).expect("a part");
    assert_eq!(part.kind, kind);
    part
}

fn sketches(s: &Scene) -> Vec<(TileKey, SketchId)> {
    s.project()
        .tiles
        .iter()
        .flat_map(|(k, d)| d.visible_sketch_ids().into_iter().map(move |id| (*k, id)))
        .collect()
}

/// Area of every drawn region, smallest first.
fn areas(s: &Scene) -> Vec<f64> {
    let mut out = Vec::new();
    for (key, id) in sketches(s) {
        let sk = s.project().tiles[&key].sketch(id).unwrap();
        for region in sk.regions().values() {
            let ring = |r: &[kernel::SketchVertexId]| {
                let q: Vec<_> = r.iter().map(|v| sk.vertices()[*v].position).collect();
                (0..q.len())
                    .map(|k| {
                        let (a, b) = (q[k], q[(k + 1) % q.len()]);
                        a.x * b.y - b.x * a.y
                    })
                    .sum::<f64>()
                    .abs()
                    / 2.0
            };
            out.push(ring(&region.outer) - region.holes.iter().map(|h| ring(h)).sum::<f64>());
        }
    }
    out.sort_by(f64::total_cmp);
    out
}

fn assert_areas(s: &Scene, want: &[f64]) {
    let got = areas(s);
    assert!(
        got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a - b).abs() <= MM),
        "{got:?}, wanted {want:?}"
    );
}

fn edge_count(s: &Scene) -> usize {
    sketches(s)
        .into_iter()
        .map(|(k, id)| s.project().tiles[&k].sketch(id).unwrap().edges().len())
        .sum()
}

fn by(x: f64, y: f64, z: f64) -> Vec3 {
    Vec3::new(x, y, z)
}

/// One move, one step: undo gives back `before`, and the step under it is the
/// drawing itself.
fn one_step(s: &mut Scene, before: &[u8]) {
    let after = s.project().save();
    s.undo().unwrap();
    assert_eq!(s.project().save(), before, "undo");
    s.redo().unwrap();
    assert_eq!(s.project().save(), after, "redo");
    s.undo().unwrap();
    assert_eq!(s.project().save(), before, "undo again");
}

fn refused(s: &mut Scene, part: &PartRef, delta: Vec3) -> EditError {
    // Something to redo, which a refusal must leave alone.
    rect(s, [40.0, 40.0], [41.0, 41.0]);
    s.undo().unwrap();
    let before = s.project().save();
    let err = s.move_part(part, delta).unwrap_err();
    assert_eq!(s.project().save(), before);
    assert!(s.redo().unwrap().is_some(), "redo survives");
    s.undo().unwrap();
    assert_eq!(s.project().save(), before);
    err
}

#[test]
fn a_corner_moves_and_its_lines_follow() {
    let mut s = square();
    let corner = part(&mut s, [14.0, 13.0], PartKind::Point);
    assert!(matches!(corner.owner, PartOwner::Sketch(_)));
    assert_eq!(corner.points.len(), 1);
    assert_eq!(s.part_lines(&corner, by(1.0, 1.0, 0.0)).len(), 2);
    let before = s.project().save();
    s.move_part(&corner, by(1.0, 1.0, 0.0)).unwrap();
    assert_areas(&s, &[15.5]);
    assert_eq!(edge_count(&s), 4);
    one_step(&mut s, &before);
}

#[test]
fn an_edge_moves_with_its_neighbours() {
    let mut s = square();
    let side = part(&mut s, [14.0, 11.5], PartKind::Edge);
    assert_eq!(side.points.len(), 2);
    assert_eq!(s.part_lines(&side, by(2.0, 0.0, 0.0)).len(), 3);
    let before = s.project().save();
    s.move_part(&side, by(2.0, 0.0, 0.0)).unwrap();
    assert_areas(&s, &[18.0]);
    assert_eq!(edge_count(&s), 4);
    one_step(&mut s, &before);
}

#[test]
fn an_edge_moved_by_its_own_length() {
    let mut s = square();
    let bottom = part(&mut s, [12.0, 10.0], PartKind::Edge);
    let before = s.project().save();
    s.move_part(&bottom, by(4.0, 0.0, 0.0)).unwrap();
    assert_areas(&s, &[12.0]);
    assert_eq!(edge_count(&s), 4);
    one_step(&mut s, &before);
}

#[test]
fn a_region_moves_but_its_neighbour_only_stretches() {
    let mut s = square();
    rect(&mut s, [14.0, 10.0], [17.0, 13.0]);
    assert_eq!(edge_count(&s), 7);
    let right = part(&mut s, [15.5, 11.5], PartKind::Face);
    assert_eq!(right.points.len(), 4);
    let before = s.project().save();
    s.move_part(&right, by(1.0, 0.0, 0.0)).unwrap();
    // The shared side went along: no gap, no doubled line.
    assert_areas(&s, &[9.0, 15.0]);
    assert_eq!(edge_count(&s), 7);
    one_step(&mut s, &before);
}

#[test]
fn a_whole_drawn_circle_stays_one_curve() {
    let mut s = scene();
    let mut c = Tool::circle(APERTURE);
    let click = |c: &mut Tool, s: &mut Scene, x: f64, y: f64| {
        c.handle(s, Input::Click(ray([x, y, 0.0]))).unwrap();
    };
    click(&mut c, &mut s, 20.0, 20.0);
    c.handle(&mut s, Input::Typed("3".into())).unwrap();
    let curves = |s: &Scene| {
        let (k, id) = sketches(s)[0];
        let sk = s.project().tiles[&k].sketch(id).unwrap();
        let mut seen: Vec<_> = sk
            .edges()
            .keys()
            .map(|e| sk.edge_curve(e).expect("still a curve"))
            .collect();
        seen.sort();
        seen.dedup();
        seen.len()
    };
    assert_eq!(curves(&s), 1);
    let disc = part(&mut s, [20.0, 20.0], PartKind::Face);
    let before = s.project().save();
    s.move_part(&disc, by(5.0, 0.0, 0.0)).unwrap();
    assert_eq!(curves(&s), 1);
    // Every point by 5 m, once.
    let (k, id) = sketches(&s)[0];
    let sk = s.project().tiles[&k].sketch(id).unwrap();
    let xs = sk.vertices().values().map(|v| v.position.x + k.center()[0]);
    let lo = xs.clone().fold(f64::MAX, f64::min);
    let hi = xs.fold(f64::MIN, f64::max);
    assert!(
        (lo - 22.0).abs() < 0.01 && (hi - 28.0).abs() < 0.01,
        "{lo} {hi}"
    );
    one_step(&mut s, &before);
}

#[test]
fn a_drawing_part_stays_on_its_plane() {
    let mut s = square();
    let corner = part(&mut s, [14.0, 13.0], PartKind::Point);
    let before = s.project().save();
    s.move_part(&corner, by(1.0, 1.0, 7.0)).unwrap();
    assert_areas(&s, &[15.5]);
    let (k, id) = sketches(&s)[0];
    let sk = s.project().tiles[&k].sketch(id).unwrap();
    assert!(sk.vertices().values().all(|v| v.position.z.abs() <= MM));
    one_step(&mut s, &before);

    let corner = part(&mut s, [14.0, 13.0], PartKind::Point);
    let err = refused(&mut s, &corner, by(0.0, 0.0, 2.0));
    assert_eq!(err, EditError::Unsupported("error.part_off_plane"));
    assert!(err.to_string().contains(t("error.part_off_plane")));
}

#[test]
fn a_line_shrunk_to_a_point_is_refused() {
    let mut s = square();
    // A corner onto its neighbour, and a side onto the opposite one.
    let shape = EditError::Unsupported("error.part_shape");
    let corner = part(&mut s, [14.0, 13.0], PartKind::Point);
    assert_eq!(refused(&mut s, &corner, by(-4.0, 0.0, 0.0)), shape);
    let side = part(&mut s, [14.0, 11.5], PartKind::Edge);
    assert_eq!(refused(&mut s, &side, by(-4.0, 0.0, 0.0)), shape);
    assert!(shape.to_string().contains(t("error.part_shape")));
}

/// What Hew refuses reads the same, not as its own words.
#[test]
fn a_folded_drawing_is_refused_in_words() {
    let mut s = square();
    let corner = part(&mut s, [10.0, 10.0], PartKind::Point);
    let err = refused(&mut s, &corner, by(5.0, 4.0, 0.0));
    assert_eq!(err, EditError::Unsupported("error.part_shape"));
}

#[test]
fn a_move_past_the_bounds_or_of_a_gone_part_is_refused() {
    let mut s = square();
    let corner = part(&mut s, [14.0, 13.0], PartKind::Point);
    let side = part(&mut s, [14.0, 11.5], PartKind::Edge);
    for delta in [
        by(3_000.0, 0.0, 0.0),
        by(1e9, 0.0, 0.0),
        by(f64::NAN, 0.0, 0.0),
    ] {
        refused(&mut s, &corner, delta);
        refused(&mut s, &side, delta);
    }
    s.move_part(&corner, by(1.0, 1.0, 0.0)).unwrap();
    // Its old points are not there any more.
    refused(&mut s, &corner, by(1.0, 0.0, 0.0));
    let solid = PartRef {
        owner: PartOwner::Solid(Default::default()),
        ..side
    };
    assert_eq!(
        refused(&mut s, &solid, by(1.0, 0.0, 0.0)),
        EditError::OutOfScope
    );
}

#[test]
fn a_solid_has_no_parts_yet_and_is_left_alone_by_a_drawing() {
    let mut s = square();
    // Its corner touches the drawing's corner (14, 13).
    s.add_footprints(&[Prism {
        outer: vec![[14.0, 13.0], [16.0, 13.0], [16.0, 15.0], [14.0, 15.0]],
        holes: vec![],
        height: 3.0,
        attrs: vec![],
    }])
    .unwrap();
    let h = hit(&mut s, [15.0, 14.0, 3.0]);
    assert!(h.snap.source.is_some());
    assert_eq!(s.part_at(&h), None);

    let solid = |s: &Scene| {
        let (k, doc) = s.project().tiles.iter().next().unwrap();
        let [node] = doc.top_level_nodes()[..] else {
            panic!("one solid")
        };
        let NodeId::Object(o) = node else {
            panic!("an object")
        };
        let obj = doc.object(o).unwrap();
        let points: Vec<_> = obj.vertices().values().map(|v| v.position).collect();
        (*k, o, obj.faces().len(), obj.edges().len(), points)
    };
    let was = solid(&s);
    for (at, kind, delta) in [
        ([14.0, 13.0], PartKind::Point, by(-1.0, -1.0, 0.0)),
        ([14.0, 11.5], PartKind::Edge, by(-1.0, 0.0, 0.0)),
        ([11.0, 11.0], PartKind::Face, by(-2.0, -1.0, 0.0)),
    ] {
        let h = hit(&mut s, [at[0], at[1], 0.0]);
        // At the shared corner the snap may name the solid: take the drawing's.
        let found = match s.part_at(&h) {
            Some(found) => found,
            None => {
                let mut h = h;
                h.snap.source = None;
                s.part_at(&h).unwrap()
            }
        };
        assert_eq!(found.kind, kind);
        let before = s.project().save();
        s.move_part(&found, delta).unwrap();
        assert_eq!(solid(&s), was, "{kind:?}");
        one_step(&mut s, &before);
    }
}

// Tool gestures.

fn ray(at: [f64; 3]) -> PickRay {
    let origin = Point3::new(at[0] - 15.0, at[1] - 25.0, at[2] + 40.0);
    PickRay {
        origin,
        direction: Point3::new(at[0], at[1], at[2]) - origin,
    }
}

fn click(t: &mut Tool, s: &mut Scene, at: [f64; 3]) {
    t.handle(s, Input::Click(ray(at))).unwrap();
}

fn hover(t: &mut Tool, s: &mut Scene, at: [f64; 3]) {
    t.handle(s, Input::Hover(ray(at))).unwrap();
}

fn add_box(s: &mut Scene, x: f64) {
    s.add_footprints(&[Prism {
        outer: vec![[x, 10.0], [x + 5.0, 10.0], [x + 5.0, 14.0], [x, 14.0]],
        holes: vec![],
        height: 3.0,
        attrs: vec![],
    }])
    .unwrap();
}

/// Low x and high x of every top-level node, left to right.
fn spans(s: &Scene) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = s
        .project()
        .tiles
        .iter()
        .flat_map(|(k, d)| {
            d.top_level_nodes().into_iter().map(move |n| {
                let x = node_points(d, n).into_iter().map(|p| p.x + k.center()[0]);
                (
                    x.clone().fold(f64::MAX, f64::min),
                    x.fold(f64::MIN, f64::max),
                )
            })
        })
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

fn assert_spans(s: &Scene, want: &[(f64, f64)]) {
    let got = spans(s);
    assert!(
        got.len() == want.len()
            && got
                .iter()
                .zip(want)
                .all(|(a, b)| (a.0 - b.0).abs() <= MM && (a.1 - b.1).abs() <= MM),
        "{got:?}, wanted {want:?}"
    );
}

/// Select both boxes, then take the selection to Move.
fn picked_boxes() -> (Scene, Tool) {
    let mut s = scene();
    add_box(&mut s, 10.0);
    add_box(&mut s, 20.0);
    let mut sel = Tool::select(APERTURE);
    click(&mut sel, &mut s, [12.5, 12.0, 3.0]);
    sel.handle(&mut s, Input::ClickAdd(ray([22.5, 12.0, 3.0])))
        .unwrap();
    let picked = sel.picked_nodes();
    assert_eq!(picked.as_ref().unwrap().1.len(), 2);
    let mut m = Tool::move_tool(APERTURE);
    m.carry_selection(&s, picked);
    (s, m)
}

fn along_x(t: &mut Tool, s: &mut Scene, typed: &str) {
    t.handle(s, Input::LockAxis(Axis::X)).unwrap();
    // Far along +x, to say which way.
    hover(t, s, [90.0, 12.0, 0.0]);
    t.handle(s, Input::Typed(typed.into())).unwrap();
}

#[test]
fn picked_solids_move_together() {
    let (mut s, mut m) = picked_boxes();
    assert!(m.preview().lines.len() >= 24, "both are outlined");
    assert_eq!(m.hint(), t("tool.hint.move_picked"));
    let before = s.project().save();
    // Nowhere near either: a point on the ground is base enough.
    click(&mut m, &mut s, [50.0, 30.0, 0.0]);
    assert!(m.busy());
    along_x(&mut m, &mut s, "3");
    assert!(!m.busy());
    assert_spans(&s, &[(13.0, 18.0), (23.0, 28.0)]);
    // Still picked: move them again.
    assert_eq!(m.hint(), t("tool.hint.move_picked"));
    assert!(m.preview().lines.len() >= 24);
    s.undo().unwrap();
    assert_eq!(s.project().save(), before, "one step");
    s.redo().unwrap();
    click(&mut m, &mut s, [50.0, 30.0, 0.0]);
    along_x(&mut m, &mut s, "1");
    assert_spans(&s, &[(14.0, 19.0), (24.0, 29.0)]);
    // Esc with nothing lifted lets go of them.
    m.handle(&mut s, Input::Cancel).unwrap();
    assert!(m.preview().lines.is_empty());
    click(&mut m, &mut s, [50.0, 30.0, 0.0]);
    assert!(!m.busy());
}

#[test]
fn picked_solids_copy_and_array_as_one_step() {
    let (mut s, mut m) = picked_boxes();
    let before = s.project().save();
    click(&mut m, &mut s, [50.0, 30.0, 0.0]);
    m.handle(&mut s, Input::ToggleCopy).unwrap();
    along_x(&mut m, &mut s, "30");
    assert_eq!(spans(&s).len(), 4);
    m.handle(&mut s, Input::Typed("x3".into())).unwrap();
    assert_eq!(spans(&s).len(), 8);
    assert_eq!(spans(&s).last().unwrap().1, 115.0);
    m.handle(&mut s, Input::Typed("/3".into())).unwrap();
    assert_eq!(spans(&s).len(), 8);
    assert!((spans(&s).last().unwrap().1 - 55.0).abs() <= MM);
    s.undo().unwrap();
    assert_eq!(s.project().save(), before, "one step");
}

#[test]
fn transform_nodes_takes_an_empty_or_doubled_list() {
    let mut s = scene();
    add_box(&mut s, 10.0);
    let (key, doc) = s.project().tiles.iter().next().unwrap();
    let (key, node) = (*key, doc.top_level_nodes()[0]);
    let before = s.project().save();
    let step = Transform::translation(by(1.0, 0.0, 0.0));
    s.transform_nodes(key, &[], &step).unwrap();
    assert_eq!(s.project().save(), before);
    s.transform_nodes(key, &[node, node], &step).unwrap();
    assert_spans(&s, &[(11.0, 16.0)]);
    s.undo().unwrap();
    assert_eq!(s.project().save(), before);
    let far = Transform::translation(by(5_000.0, 0.0, 0.0));
    assert!(s.transform_nodes(key, &[node], &far).is_err());
    assert_eq!(s.project().save(), before);
}

#[test]
fn copy_mode_takes_the_whole_thing() {
    // C before lifting.
    let mut s = square();
    let mut m = Tool::move_tool(APERTURE);
    m.handle(&mut s, Input::ToggleCopy).unwrap();
    hover(&mut m, &mut s, [14.0, 13.0, 0.0]);
    assert_eq!(m.preview().lines.len(), 4, "the whole drawing");
    click(&mut m, &mut s, [14.0, 13.0, 0.0]);
    along_x(&mut m, &mut s, "10");
    assert_areas(&s, &[12.0, 12.0]);

    // C after lifting, and again to give the part back.
    let mut s = square();
    let mut m = Tool::move_tool(APERTURE);
    hover(&mut m, &mut s, [14.0, 13.0, 0.0]);
    assert_eq!(m.preview().lines.len(), 2, "the corner's lines");
    assert_eq!(m.hint(), t("tool.hint.move_point"));
    click(&mut m, &mut s, [14.0, 13.0, 0.0]);
    assert_eq!(m.hint(), t("tool.hint.move_point"));
    m.handle(&mut s, Input::ToggleCopy).unwrap();
    assert_eq!(m.preview().lines.len(), 4);
    assert_eq!(m.hint(), t("tool.hint.move_dest"));
    m.handle(&mut s, Input::ToggleCopy).unwrap();
    assert_eq!(m.preview().lines.len(), 2);
    m.handle(&mut s, Input::ToggleCopy).unwrap();
    along_x(&mut m, &mut s, "10");
    assert_areas(&s, &[12.0, 12.0]);
}

#[test]
fn the_tool_moves_the_part_clicked_and_the_preview_stretches() {
    let mut s = square();
    let mut m = Tool::move_tool(APERTURE);
    assert_eq!(m.hint(), t("tool.hint.move_pick"));
    hover(&mut m, &mut s, [14.0, 11.5, 0.0]);
    assert_eq!(m.hint(), t("tool.hint.move_edge"));
    assert_eq!(m.preview().lines.len(), 3);
    hover(&mut m, &mut s, [12.0, 11.5, 0.0]);
    assert_eq!(m.hint(), t("tool.hint.move_face"));

    click(&mut m, &mut s, [14.0, 13.0, 0.0]);
    hover(&mut m, &mut s, [15.0, 14.0, 0.0]);
    let lines = &m.preview().lines;
    // Two lines to the corner's new place, and the guide from base to cursor.
    assert_eq!(lines.len(), 3, "{lines:?}");
    let new = Point3::new(15.0, 14.0, 0.0);
    assert!(
        lines[..2]
            .iter()
            .all(|(a, b)| (*a - new).length() <= 0.01 || (*b - new).length() <= 0.01),
        "{lines:?}"
    );
    click(&mut m, &mut s, [15.0, 14.0, 0.0]);
    assert!(!m.busy());
    assert_eq!(areas(&s).len(), 1);
    assert!((areas(&s)[0] - 15.5).abs() < 0.2, "{:?}", areas(&s));
}

/// The cursor on the lines that move must not hold them back, but a still corner
/// of the same drawing is a target.
#[test]
fn a_part_snaps_to_the_still_corners_only() {
    let mut s = square();
    rect(&mut s, [20.0, 10.0], [22.0, 13.0]);
    let mut m = Tool::move_tool(APERTURE);
    click(&mut m, &mut s, [14.0, 13.0, 0.0]);
    hover(&mut m, &mut s, [14.0, 11.5, 0.0]);
    assert_eq!(
        m.preview().snap.map(|h| h.snap.kind),
        None,
        "an attached line moves too"
    );
    // Its own still corners, the far ends of the attached lines among them.
    for at in [[10.0, 13.0, 0.0], [14.0, 10.0, 0.0], [20.0, 13.0, 0.0]] {
        hover(&mut m, &mut s, at);
        assert_eq!(
            m.preview().snap.map(|h| h.snap.kind),
            Some(SnapKind::Endpoint),
            "{at:?}"
        );
    }
}

fn snapped(m: &Tool) -> Option<(SnapKind, Point3)> {
    m.preview().snap.map(|h| (h.snap.kind, h.snap.position))
}

/// What only lies on a moving line, without being part of the drawing, still
/// snaps: the origin, and a drawing standing on that line.
#[test]
fn what_is_not_the_drawings_own_still_snaps() {
    let mut s = scene();
    // The bottom line runs through the origin.
    outline(
        &mut s,
        &[p(2.0, 0.0), p(2.0, 3.0), p(-2.0, 3.0), p(-2.0, 0.0)],
    );
    let mut m = Tool::move_tool(APERTURE);
    click(&mut m, &mut s, [2.0, 0.0, 0.0]);
    assert!(m.busy());
    hover(&mut m, &mut s, [0.0, 0.0, 0.0]);
    let got = snapped(&m).expect("the origin");
    assert!((got.1 - p(0.0, 0.0)).length() <= MM, "{got:?}");

    let mut s = square();
    let plane = Plane::from_point_normal(p(0.0, 10.0), by(0.0, -1.0, 0.0)).unwrap();
    let at = |x, z| Point3::new(x, 10.0, z);
    let ring = [at(10.5, 0.0), at(11.5, 0.0), at(11.5, 2.0), at(10.5, 2.0)];
    let segments: Vec<_> = (0..4).map(|k| (ring[k], ring[(k + 1) % 4])).collect();
    s.draw(None, plane, &segments).unwrap();
    // Narrow: the ends of the standing line are only 0.5 m from its middle.
    let mut m = Tool::move_tool(APERTURE / 4.0);
    click(&mut m, &mut s, [14.0, 10.0, 0.0]);
    assert!(m.busy());
    for (target, kind) in [
        ([10.5, 10.0, 0.0], SnapKind::Endpoint),
        ([11.0, 10.0, 0.0], SnapKind::Midpoint),
    ] {
        hover(&mut m, &mut s, target);
        assert_eq!(snapped(&m).map(|s| s.0), Some(kind), "{target:?}");
    }
}

#[test]
fn a_typed_move_off_the_plane_keeps_the_gesture() {
    let mut s = square();
    let before = s.project().save();
    let mut m = Tool::move_tool(APERTURE);
    click(&mut m, &mut s, [14.0, 13.0, 0.0]);
    m.handle(&mut s, Input::LockAxis(Axis::Z)).unwrap();
    hover(&mut m, &mut s, [14.0, 13.0, 4.0]);
    assert_eq!(
        m.handle(&mut s, Input::Typed("1".into())),
        Err(EditError::Unsupported("error.part_off_plane"))
    );
    assert!(m.busy());
    assert_eq!(s.project().save(), before);
}

/// A drawing standing up, without a snap, still moves in its own plane.
#[test]
fn a_standing_drawing_moves_in_its_own_plane() {
    let mut s = scene();
    let plane = Plane::from_point_normal(p(0.0, 20.0), by(0.0, -1.0, 0.0)).unwrap();
    let at = |x, z| Point3::new(x, 20.0, z);
    let ring = [at(10.0, 0.0), at(14.0, 0.0), at(14.0, 3.0), at(10.0, 3.0)];
    let segments: Vec<_> = (0..4).map(|k| (ring[k], ring[(k + 1) % 4])).collect();
    s.draw(None, plane, &segments).unwrap();
    let mut m = Tool::move_tool(APERTURE);
    click(&mut m, &mut s, [14.0, 20.0, 3.0]);
    click(&mut m, &mut s, [15.0, 20.0, 4.0]);
    assert!(!m.busy());
    let (k, id) = sketches(&s)[0];
    let sk = s.project().tiles[&k].sketch(id).unwrap();
    let top = sk
        .vertices()
        .values()
        .map(|v| v.position.z)
        .fold(f64::MIN, f64::max);
    assert!((top - 4.0).abs() < 0.05, "{top}");
}

#[test]
fn a_copy_of_the_whole_drawing_still_arrays() {
    let mut s = square();
    let mut m = Tool::move_tool(APERTURE);
    m.handle(&mut s, Input::ToggleCopy).unwrap();
    click(&mut m, &mut s, [14.0, 13.0, 0.0]);
    along_x(&mut m, &mut s, "10");
    m.handle(&mut s, Input::Typed("x3".into())).unwrap();
    assert_areas(&s, &[12.0; 4]);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// Any part of a drawing, pushed anywhere in its plane: it works and one
    /// undo restores the bytes, or it is refused and the bytes stay.
    #[test]
    fn any_part_move_is_whole_or_nothing(
        rects in proptest::collection::vec((0i32..5, 0i32..5, 1i32..4, 1i32..4), 1..4),
        kind in 0u8..3,
        pick in any::<proptest::sample::Index>(),
        dx in -8i32..8,
        dy in -8i32..8,
        fine in any::<bool>(),
    ) {
        let mut s = scene();
        for (x, y, w, h) in rects {
            let lo = [10.0 + f64::from(x), 10.0 + f64::from(y)];
            // Some outlines cross or repeat earlier ones; a refusal is fine.
            let (a, b) = (p(lo[0], lo[1]), p(lo[0] + f64::from(w), lo[1] + f64::from(h)));
            let ring = [a, p(b.x, a.y), b, p(a.x, b.y)];
            let segments: Vec<_> = (0..4).map(|k| (ring[k], ring[(k + 1) % 4])).collect();
            let _ = s.draw(None, ground(), &segments);
        }
        let (key, id) = sketches(&s)[0];
        let sk = s.project().tiles[&key].sketch(id).unwrap();
        let at = |v| sk.vertices()[v].position;
        let parts: Vec<Vec<Point3>> = match kind {
            0 => sk.vertices().values().map(|v| vec![v.position]).collect(),
            1 => sk.edges().values().map(|e| vec![at(e.from), at(e.to)]).collect(),
            _ => sk
                .regions()
                .values()
                .map(|r| r.outer.iter().chain(r.holes.iter().flatten()).map(|v| at(*v)).collect())
                .collect(),
        };
        prop_assume!(!parts.is_empty());
        let part = PartRef {
            tile: key,
            owner: PartOwner::Sketch(id),
            kind: [PartKind::Point, PartKind::Edge, PartKind::Face][usize::from(kind)].clone(),
            points: parts[pick.index(parts.len())].clone(),
        };
        let scale = if fine { 0.37 } else { 1.0 };
        let delta = by(f64::from(dx) * scale, f64::from(dy) * scale, 0.0);
        let before = s.project().save();
        match s.move_part(&part, delta) {
            Ok(()) => {
                if s.project().save() != before {
                    s.undo().unwrap();
                    prop_assert_eq!(s.project().save(), before);
                }
            }
            Err(_) => prop_assert_eq!(s.project().save(), before),
        }
    }
}

#[test]
fn a_point_part_with_two_points_moves_both() {
    let mut s = square();
    let side = part(&mut s, [14.0, 11.5], PartKind::Edge);
    let both = PartRef {
        kind: PartKind::Point,
        ..side
    };
    let before = s.project().save();
    s.move_part(&both, by(2.0, 0.0, 0.0)).unwrap();
    assert_areas(&s, &[18.0]);
    one_step(&mut s, &before);
}

#[test]
fn an_empty_pick_is_no_pick() {
    let mut s = square();
    let tile = sketches(&s)[0].0;
    let mut m = Tool::move_tool(APERTURE);
    m.carry_selection(&s, Some((tile, Vec::new())));
    assert_eq!(m.hint(), t("tool.hint.move_pick"));
    click(&mut m, &mut s, [50.0, 30.0, 0.0]);
    assert!(!m.busy());
    click(&mut m, &mut s, [14.0, 13.0, 0.0]);
    assert_eq!(m.hint(), t("tool.hint.move_point"));
}

#[test]
fn nodes_outside_the_open_group_are_refused() {
    let mut s = scene();
    add_box(&mut s, 10.0);
    add_box(&mut s, 20.0);
    add_box(&mut s, 30.0);
    add_box(&mut s, 1500.0);
    let nodes: Vec<(TileKey, NodeId)> = s
        .project()
        .tiles
        .iter()
        .flat_map(|(k, d)| d.top_level_nodes().into_iter().map(move |n| (*k, n)))
        .collect();
    assert_eq!(nodes.len(), 4);
    let (key, out) = (nodes[2].0, nodes[2].1);
    let (far_key, far) = nodes[3];
    assert_ne!(key, far_key);
    let group = s.group(key, &[nodes[0].1, nodes[1].1]).unwrap();
    // Carried from before the group opened.
    let mut m = Tool::move_tool(APERTURE);
    m.carry_selection(&s, Some((key, vec![out])));
    s.enter(key, group).unwrap();
    let saved = s.project().save();
    let shift = Transform::translation(by(1.0, 0.0, 0.0));
    for (tile, node) in [(key, out), (far_key, far)] {
        assert_eq!(
            s.transform_nodes(tile, &[node], &shift),
            Err(EditError::OutOfScope)
        );
    }
    for copy in [false, true] {
        click(&mut m, &mut s, [50.0, 30.0, 0.0]);
        if copy {
            m.handle(&mut s, Input::ToggleCopy).unwrap();
        }
        m.handle(&mut s, Input::LockAxis(Axis::X)).unwrap();
        hover(&mut m, &mut s, [90.0, 30.0, 0.0]);
        assert_eq!(
            m.handle(&mut s, Input::Typed("1".into())),
            Err(EditError::OutOfScope)
        );
        m.handle(&mut s, Input::Cancel).unwrap();
        m.carry_selection(&s, Some((key, vec![out])));
    }
    assert_eq!(s.project().save(), saved);
}

#[test]
fn lifted_whole_things_follow_the_cursor() {
    let (mut s, mut m) = picked_boxes();
    let low = |m: &Tool| {
        let ends = m.preview().lines.iter().flat_map(|(a, b)| [a.x, b.x]);
        ends.fold(f64::MAX, f64::min)
    };
    click(&mut m, &mut s, [10.0, 10.0, 0.0]);
    m.handle(&mut s, Input::LockAxis(Axis::X)).unwrap();
    for to in [13.0, 16.0] {
        hover(&mut m, &mut s, [to, 10.0, 0.0]);
        // The guide runs from the base, the lines sit at base + 3 or 6.
        let lines = &m.preview().lines;
        let moved = lines[..lines.len() - 1]
            .iter()
            .flat_map(|(a, b)| [a.x, b.x])
            .fold(f64::MAX, f64::min);
        assert!((moved - to).abs() < 0.05, "{moved} {to} {}", low(&m));
    }
}

/// A box that shares a whole side with the drawing is left exactly as it was,
/// whichever came first.
#[test]
fn a_box_sharing_a_side_is_left_alone() {
    let solid = |s: &Scene| {
        let doc = s.project().tiles.values().next().unwrap();
        let [NodeId::Object(o)] = doc.top_level_nodes()[..] else {
            panic!("one solid")
        };
        let obj = doc.object(o).unwrap();
        let points: Vec<_> = obj.vertices().values().map(|v| v.position).collect();
        (o, obj.faces().len(), obj.edges().len(), points)
    };
    for box_first in [false, true] {
        let mut s = scene();
        let add = |s: &mut Scene| {
            s.add_footprints(&[Prism {
                outer: vec![[14.0, 10.0], [16.0, 10.0], [16.0, 13.0], [14.0, 13.0]],
                holes: vec![],
                height: 3.0,
                attrs: vec![],
            }])
            .unwrap();
        };
        if box_first {
            add(&mut s);
            rect(&mut s, [10.0, 10.0], [14.0, 13.0]);
        } else {
            rect(&mut s, [10.0, 10.0], [14.0, 13.0]);
            add(&mut s);
        }
        let (tile, id) = sketches(&s)[0];
        let c = tile.center();
        let at = |x: f64, y: f64| Point3::new(x - c[0], y - c[1], 0.0);
        let was = solid(&s);
        let corners = [
            at(10.0, 10.0),
            at(14.0, 10.0),
            at(14.0, 13.0),
            at(10.0, 13.0),
        ];
        for (kind, points, delta) in [
            // The shared side, then the region.
            (PartKind::Edge, corners[1..3].to_vec(), by(-1.0, 0.0, 0.0)),
            (PartKind::Face, corners.to_vec(), by(-2.0, 0.0, 0.0)),
        ] {
            let found = PartRef {
                tile,
                owner: PartOwner::Sketch(id),
                kind,
                points,
            };
            // With the box first, the drawing does not hold the shared side's
            // line, only its corners: still a part.
            let before = s.project().save();
            s.move_part(&found, delta).unwrap();
            assert_ne!(s.project().save(), before, "box first: {box_first}");
            assert_eq!(solid(&s), was, "box first: {box_first}");
            one_step(&mut s, &before);
        }
    }
}

/// Far from the origin's tile, on the ground and standing up.
#[test]
fn parts_move_in_another_tile() {
    let ends = |s: &Scene| {
        let (k, id) = sketches(s)[0];
        let c = k.center();
        s.project().tiles[&k]
            .sketch(id)
            .unwrap()
            .vertices()
            .values()
            .map(|v| (v.position.x + c[0], v.position.y + c[1], v.position.z))
            .collect::<Vec<_>>()
    };
    let has = |s: &Scene, x: f64, y: f64, z: f64| {
        ends(s)
            .iter()
            .any(|p| (p.0 - x).abs() <= MM && (p.1 - y).abs() <= MM && (p.2 - z).abs() <= MM)
    };
    let mut s = scene();
    rect(&mut s, [1500.0, 10.0], [1504.0, 13.0]);
    assert_ne!(sketches(&s)[0].0, TileKey::of([0.0, 0.0]));
    let corner = part(&mut s, [1504.0, 13.0], PartKind::Point);
    assert!(
        s.part_lines(&corner, by(1.0, 1.0, 0.0))
            .iter()
            .all(|(a, b)| a.x >= 1499.0 && b.x >= 1499.0)
    );
    s.move_part(&corner, by(1.0, 1.0, 0.0)).unwrap();
    assert!(has(&s, 1505.0, 14.0, 0.0), "{:?}", ends(&s));
    let line = part(&mut s, [1502.0, 10.0], PartKind::Edge);
    s.move_part(&line, by(0.0, -2.0, 0.0)).unwrap();
    assert!(
        has(&s, 1500.0, 8.0, 0.0) && has(&s, 1504.0, 8.0, 0.0),
        "{:?}",
        ends(&s)
    );

    let mut s = scene();
    let plane = Plane::from_point_normal(p(0.0, 20.0), by(0.0, -1.0, 0.0)).unwrap();
    let at = |x, z| Point3::new(x, 20.0, z);
    let ring = [
        at(1500.0, 0.0),
        at(1504.0, 0.0),
        at(1504.0, 3.0),
        at(1500.0, 3.0),
    ];
    let segments: Vec<_> = (0..4).map(|k| (ring[k], ring[(k + 1) % 4])).collect();
    s.draw(None, plane, &segments).unwrap();
    let h = hit(&mut s, [1504.0, 20.0, 3.0]);
    let corner = s.part_at(&h).unwrap();
    let before = s.project().save();
    s.move_part(&corner, by(1.0, 5.0, 1.0)).unwrap();
    assert!(has(&s, 1505.0, 20.0, 4.0), "{:?}", ends(&s));
    one_step(&mut s, &before);
}
