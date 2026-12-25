//! Move on the parts of a 2D drawing: a corner, a line or a region, and moving
//! the whole things Select had picked.

use inference::{
    ApertureMode, Axis, ElementRef, PickRay, SnapKind, SnapQuery, SnapSource, SnapWeights,
};
use kernel::{
    AttrTarget, AttrValue, CurveGeom, EntityRef, ImportNode, ImportScene, Material, MeshExtra,
    MeshRecipe, NO_MATERIAL, NodeId, ObjectId, Plane, Point3, Rgba8, SketchCurveKind, SketchId,
    Transform, UvFrame, Vec3,
};
use proptest::prelude::*;
use wangungis_i18n::t;
use wangungis_scene::project::{Project, TileKey, node_points};
use wangungis_scene::{KERNEL_FRAME_BOUND_M, NS, PROJECT_BOUND_M, ProjectOrigin};
use wangungis_tools::tool::{Input, Tool};
use wangungis_tools::{EditError, Hit, Paint, PartKind, PartOwner, PartRef, Prism, Scene};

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
fn a_solids_parts_are_its_own_and_a_drawing_leaves_it_alone() {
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
    assert!(matches!(
        s.part_at(&h).map(|p| p.owner),
        Some(PartOwner::Solid(_))
    ));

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
            Some(found) if matches!(found.owner, PartOwner::Sketch(_)) => found,
            _ => {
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

// Parts of solids. Here the `PartRef` is made by hand from the positions of the
// solid's own corners; `part_at` and the tool are further down.

type Ring = Vec<Point3>;

fn prism(outer: &[[f64; 2]], holes: &[&[[f64; 2]]], height: f64) -> Prism {
    Prism {
        outer: outer.to_vec(),
        holes: holes.iter().map(|h| h.to_vec()).collect(),
        height,
        attrs: vec![
            ("lod".into(), AttrValue::Int(1)),
            ("class".into(), AttrValue::Text("Building".into())),
        ],
    }
}

/// A 4 x 3 x 3 box with its low corner at (10, 10, 0).
fn box_at(x: f64) -> Prism {
    prism(
        &[[x, 10.0], [x + 4.0, 10.0], [x + 4.0, 13.0], [x, 13.0]],
        &[],
        3.0,
    )
}

fn solids(s: &Scene) -> Vec<(TileKey, ObjectId)> {
    s.project()
        .tiles
        .iter()
        .flat_map(|(k, d)| d.visible_object_ids().into_iter().map(move |o| (*k, o)))
        .collect()
}

fn a_box() -> (Scene, TileKey, ObjectId) {
    let mut s = scene();
    s.add_footprints(&[box_at(10.0)]).unwrap();
    let (key, o) = solids(&s)[0];
    (s, key, o)
}

fn object(s: &Scene, key: TileKey, o: ObjectId) -> &kernel::Object {
    s.project().tiles[&key].object(o).unwrap()
}

/// Project-local to tile-local.
fn local(key: TileKey, p: [f64; 3]) -> Point3 {
    let c = key.center();
    Point3::new(p[0] - c[0], p[1] - c[1], p[2] - c[2])
}

fn solid_part(key: TileKey, o: ObjectId, at: &[[f64; 3]]) -> PartRef {
    PartRef {
        tile: key,
        owner: PartOwner::Solid(o),
        kind: match at.len() {
            1 => PartKind::Point,
            2 => PartKind::Edge,
            _ => PartKind::Face,
        },
        points: at.iter().map(|p| local(key, *p)).collect(),
    }
}

fn top(x: f64) -> [[f64; 3]; 4] {
    [
        [x, 10.0, 3.0],
        [x + 4.0, 10.0, 3.0],
        [x + 4.0, 13.0, 3.0],
        [x, 13.0, 3.0],
    ]
}

fn rings(object: &kernel::Object, face: kernel::FaceId) -> Vec<Ring> {
    let f = &object.faces()[face];
    std::iter::once(f.outer_loop)
        .chain(f.inner_loops.iter().copied())
        .map(|l| object.loop_positions(l).collect())
        .collect()
}

/// The faces as `val3d` takes them, on a 1 um grid.
fn grid_faces(object: &kernel::Object) -> Vec<Vec<Vec<[i64; 3]>>> {
    let grid = |p: Point3| [p.x, p.y, p.z].map(|c| (c * 1e6).round() as i64);
    object
        .faces()
        .keys()
        .map(|f| {
            rings(object, f)
                .into_iter()
                .map(|r| r.into_iter().map(grid).collect())
                .collect()
        })
        .collect()
}

fn assert_solid(s: &Scene, key: TileKey, o: ObjectId) {
    let object = object(s, key, o);
    assert_eq!(object.watertight(), kernel::WatertightState::Watertight);
    let issues = wangungis_io::check(&grid_faces(object), 1e-6).unwrap();
    assert!(issues.is_empty(), "{issues:?}");
}

/// Volume by the divergence theorem; hole rings run the other way.
fn volume(object: &kernel::Object) -> f64 {
    let mut six = 0.0;
    for f in object.faces().keys() {
        for r in rings(object, f) {
            for k in 1..r.len() - 1 {
                let v = |p: Point3| p - r[0];
                let cross = v(r[k]).cross(v(r[k + 1]));
                six += (r[0] - Point3::ORIGIN).dot(cross);
            }
        }
    }
    six / 6.0
}

fn assert_volume(s: &Scene, key: TileKey, o: ObjectId, want: f64) {
    let got = volume(object(s, key, o));
    assert!((got - want).abs() < 1e-6, "volume {got}, wanted {want}");
}

/// The one visible solid that is not in `others`.
fn made(s: &Scene, others: &[ObjectId]) -> (TileKey, ObjectId) {
    let new: Vec<_> = solids(s)
        .into_iter()
        .filter(|(_, o)| !others.contains(o))
        .collect();
    assert_eq!(new.len(), 1, "{new:?}");
    new[0]
}

fn depth(s: &mut Scene) -> usize {
    let mut n = 0;
    while s.can_undo() {
        s.undo().unwrap();
        n += 1;
    }
    for _ in 0..n {
        s.redo().unwrap();
    }
    n
}

/// Refused: the same bytes, the same undo depth, and the redo still there.
fn solid_refused(s: &mut Scene, part: &PartRef, delta: Vec3) -> EditError {
    let steps = depth(s);
    rect(s, [40.0, 40.0], [41.0, 41.0]);
    let with = s.project().save();
    s.undo().unwrap();
    let before = s.project().save();
    let err = s.move_part(part, delta).unwrap_err();
    assert_eq!(s.project().save(), before, "bytes after {err:?}");
    assert!(s.can_redo(), "redo after {err:?}");
    s.redo().unwrap();
    assert_eq!(s.project().save(), with, "redo after {err:?}");
    s.undo().unwrap();
    assert_eq!(depth(s), steps, "undo depth after {err:?}");
    err
}

/// The box with a line across the middle of its top face.
fn split_box() -> (Scene, TileKey, ObjectId) {
    let (mut s, key, _) = a_box();
    let up = Vec3::new(0.0, 0.0, 1.0);
    let plane = Plane::from_point_normal(Point3::new(0.0, 0.0, 3.0), up).unwrap();
    let line = (Point3::new(12.0, 10.0, 3.0), Point3::new(12.0, 13.0, 3.0));
    s.draw(Some(key), plane, &[line]).unwrap();
    let (key, o) = solids(&s)[0];
    assert_eq!(object(&s, key, o).faces().len(), 7);
    (s, key, o)
}

const RIDGE: [[f64; 3]; 2] = [[12.0, 10.0, 3.0], [12.0, 13.0, 3.0]];

#[test]
fn a_box_top_line_raised_makes_a_gable() {
    let (mut s, key, o) = split_box();
    s.move_part(&solid_part(key, o, &RIDGE), by(0.0, 0.0, 1.0))
        .unwrap();
    let (_, g) = made(&s, &[o]);
    assert_eq!(object(&s, key, g).faces().len(), 7);
    assert_solid(&s, key, g);
    assert_volume(&s, key, g, 36.0 + 6.0);
    let (bytes, report) = wangungis_io::export_cityjson_report(s.project(), None).unwrap();
    assert!(!bytes.is_empty() && report.skipped_ids.is_empty());
    let checked = wangungis_io::validate_project(s.project());
    assert_eq!(checked.checked, 1);
    assert!(checked.problems.is_empty(), "{:?}", checked.problems);
}

#[test]
fn one_undo_brings_back_the_bytes() {
    let (mut s, key, o) = split_box();
    let before = s.project().save();
    let steps = depth(&mut s);
    s.move_part(&solid_part(key, o, &RIDGE), by(0.0, 0.0, 1.0))
        .unwrap();
    let after = s.project().save();
    assert_eq!(depth(&mut s), steps + 1);
    assert_eq!(s.project().save(), after);
    one_step(&mut s, &before);
    s.redo().unwrap();
    let back = Scene::new(Project::open(&after).unwrap());
    let (k, g) = solids(&back)[0];
    assert_solid(&back, k, g);
    assert_volume(&back, k, g, 42.0);
}

#[test]
fn a_move_too_short_to_see_is_no_step() {
    let (mut s, key, o) = a_box();
    let before = s.project().save();
    s.move_part(&solid_part(key, o, &top(10.0)), by(0.0, 0.0, 1e-5))
        .unwrap();
    assert_eq!(s.project().save(), before);
    assert_eq!(depth(&mut s), 1);
}

#[test]
fn part_lines_of_a_solid_are_the_edges_at_the_moved_corners() {
    let (s, key, o) = a_box();
    let lines = s.part_lines(&solid_part(key, o, &[[14.0, 13.0, 3.0]]), by(0.0, 0.0, 2.0));
    assert_eq!(lines.len(), 3);
    let moved = Point3::new(14.0, 13.0, 5.0);
    for (a, b) in &lines {
        assert!((*a - moved).length() < MM || (*b - moved).length() < MM);
    }
    assert_eq!(
        s.part_lines(&solid_part(key, o, &top(10.0)), by(1.0, 0.0, 0.0))
            .len(),
        8
    );
    assert!(
        s.part_lines(&solid_part(key, o, &[[0.0, 0.0, 0.0]]), by(1.0, 0.0, 0.0))
            .is_empty()
    );
}

const RED: Rgba8 = Rgba8::rgb(200, 0, 0);
const BLUE: Rgba8 = Rgba8::rgb(0, 0, 200);

fn face_where(s: &Scene, key: TileKey, o: ObjectId, pick: impl Fn(Vec3) -> bool) -> kernel::FaceId {
    let object = object(s, key, o);
    let mut all = object.faces().iter();
    all.find(|(_, f)| pick(f.plane.normal())).unwrap().0
}

fn paint(s: &mut Scene, key: TileKey, o: ObjectId, face: kernel::FaceId, color: Rgba8) {
    let source = SnapSource {
        object: o,
        element: ElementRef::Face(face),
        instance: None,
    };
    let paint = Paint {
        texture: None,
        name: "c".into(),
        color,
    };
    s.paint(key, source, Some(&paint)).unwrap();
}

/// The color of every face, by its normal: `None` unpainted.
fn colors(s: &Scene, key: TileKey, o: ObjectId) -> Vec<(Vec3, Option<Rgba8>)> {
    let doc = &s.project().tiles[&key];
    let object = doc.object(o).unwrap();
    object
        .faces()
        .iter()
        .map(|(_, f)| {
            (
                f.plane.normal(),
                f.material.map(|m| doc.material(m).unwrap().color),
            )
        })
        .collect()
}

/// The box as `edit` leaves its document, saved and opened again.
fn tweaked(edit: impl FnOnce(&mut kernel::Document, ObjectId)) -> (Scene, TileKey, ObjectId) {
    let (s, key, o) = a_box();
    let mut project = Project::open(&s.project().save()).unwrap();
    drop(s);
    let doc = project.tile_mut(key).unwrap();
    let o2 = doc.visible_object_ids()[0];
    let _ = o;
    edit(doc, o2);
    let s = Scene::new(project);
    let (key, o) = solids(&s)[0];
    (s, key, o)
}

fn dict(s: &Scene, key: TileKey, o: ObjectId) -> kernel::AttrDict {
    let target = AttrTarget::Entity(EntityRef::Object(o));
    let doc = &s.project().tiles[&key];
    doc.attr_get(&target).unwrap().cloned().unwrap_or_default()
}

const FRAME: UvFrame = UvFrame {
    s: Vec3::new(0.5, 0.0, 0.0),
    t: Vec3::new(0.0, 0.25, 0.0),
    u0: 0.125,
    v0: 0.75,
};

#[test]
fn paint_name_tags_and_attributes_survive() {
    let (mut s, key, o) = tweaked(|doc, o| {
        let target = AttrTarget::Entity(EntityRef::Object(o));
        let mut set = |ns: &str, k: &str, v: AttrValue| {
            doc.attr_set(target.clone(), ns, k, v).unwrap();
        };
        set(NS, "roof", AttrValue::Text("gable".into()));
        set(NS, "roof_overhang", AttrValue::Float(0.5));
        set("other", "kept", AttrValue::Int(7));
        let node = NodeId::Object(o);
        doc.set_node_name(node, Some("House".into())).unwrap();
        doc.add_node_tag(node, vec!["City".into(), "Old".into()])
            .unwrap();
        let green = doc.add_material(Material::solid("g".to_string(), Rgba8::rgb(0, 9, 0)));
        doc.set_object_material(o, Some(green)).unwrap();
        let mut faces = doc.object(o).unwrap().faces().iter();
        let up = faces.find(|(_, f)| f.plane.normal().z > 0.9).unwrap().0;
        doc.set_face_uv_frame(o, up, Some(FRAME)).unwrap();
    });
    let up = face_where(&s, key, o, |n| n.z > 0.9);
    paint(&mut s, key, o, up, RED);
    let east = face_where(&s, key, o, |n| n.x > 0.9);
    paint(&mut s, key, o, east, BLUE);
    let attrs = dict(&s, key, o);
    let tags = s.project().tiles[&key]
        .node_tags(NodeId::Object(o))
        .to_vec();

    // One top corner up: the top folds into two, both red; the two walls
    // under it stay whole.
    s.move_part(&solid_part(key, o, &[[14.0, 13.0, 3.0]]), by(0.0, 0.0, 1.0))
        .unwrap();
    let (_, g) = made(&s, &[o]);
    assert_solid(&s, key, g);
    let got = colors(&s, key, g);
    assert_eq!(got.len(), 7);
    let red: Vec<_> = got.iter().filter(|c| c.1 == Some(RED)).collect();
    assert_eq!(red.len(), 2, "{got:?}");
    assert!(red.iter().all(|c| c.0.z > 0.5));
    let blue: Vec<_> = got.iter().filter(|c| c.1 == Some(BLUE)).collect();
    assert_eq!(blue.len(), 1, "{got:?}");
    assert!(blue[0].0.x > 0.9);
    assert_eq!(got.iter().filter(|c| c.1.is_none()).count(), 4);

    // Both pieces of the folded top carry its texture frame, no other face.
    for f in object(&s, key, g).faces().values() {
        let red = f
            .material
            .map(|m| s.project().tiles[&key].material(m).unwrap().color);
        assert_eq!(f.uv_frame, (red == Some(RED)).then_some(FRAME));
    }
    let doc = &s.project().tiles[&key];
    assert_eq!(doc.object_name(g), Some("House"));
    assert_eq!(doc.node_tags(NodeId::Object(g)), tags.as_slice());
    let base = object(&s, key, g).default_material().unwrap();
    assert_eq!(doc.material(base).unwrap().color, Rgba8::rgb(0, 9, 0));
    let mut want = attrs;
    want.get_mut(NS).unwrap().remove("roof");
    assert_eq!(dict(&s, key, g), want);
    assert_eq!(want[NS]["lod"], AttrValue::Int(1));
    assert_eq!(want[NS]["roof_overhang"], AttrValue::Float(0.5));
}

#[test]
fn an_unnamed_solid_stays_unnamed() {
    let (mut s, key, o) = tweaked(|doc, o| {
        doc.set_node_name(NodeId::Object(o), None).unwrap();
    });
    s.move_part(&solid_part(key, o, &top(10.0)), by(0.0, 0.0, 1.0))
        .unwrap();
    let (_, g) = made(&s, &[o]);
    assert_eq!(s.project().tiles[&key].object_name(g), None);
    assert_volume(&s, key, g, 48.0);
}

#[test]
fn a_wall_with_a_courtyard_keeps_its_hole() {
    let mut s = scene();
    s.add_footprints(&[prism(
        &[[10.0, 10.0], [16.0, 10.0], [16.0, 16.0], [10.0, 16.0]],
        &[&[[12.0, 12.0], [14.0, 12.0], [14.0, 14.0], [12.0, 14.0]]],
        3.0,
    )])
    .unwrap();
    let (key, o) = solids(&s)[0];
    let up = face_where(&s, key, o, |n| n.z > 0.9);
    paint(&mut s, key, o, up, RED);
    let edge = [[10.0, 10.0, 3.0], [16.0, 10.0, 3.0]];
    s.move_part(&solid_part(key, o, &edge), by(0.0, -1.0, 0.0))
        .unwrap();
    let (_, g) = made(&s, &[o]);
    assert_solid(&s, key, g);
    // The top stays one face with its hole; the floor keeps its place.
    let object = object(&s, key, g);
    let holed = object
        .faces()
        .values()
        .filter(|f| !f.inner_loops.is_empty());
    assert_eq!(holed.count(), 2);
    let got = colors(&s, key, g);
    let red: Vec<_> = got.iter().filter(|c| c.1 == Some(RED)).collect();
    assert_eq!(red.len(), 1, "{got:?}");
    assert!(red[0].0.z > 0.9);
}

#[test]
fn inside_an_open_group_the_solid_stays_a_member() {
    let (mut s, key, o) = a_box();
    let group = s.group(key, &[NodeId::Object(o)]).unwrap();
    let NodeId::Group(g) = group else {
        panic!("not a group")
    };
    s.enter(key, group).unwrap();
    let before = s.project().save();
    s.move_part(&solid_part(key, o, &top(10.0)), by(0.0, 0.0, 1.0))
        .unwrap();
    let (_, new) = made(&s, &[o]);
    one_step(&mut s, &before);
    s.redo().unwrap();
    assert!(s.leave().unwrap());
    let doc = &s.project().tiles[&key];
    assert_eq!(doc.group_members(g), Some(vec![NodeId::Object(new)]));
    assert_volume(&s, key, new, 48.0);
    s.enter(key, group).unwrap();
    assert!(s.node_in_scope(key, NodeId::Object(new)));
}

#[test]
fn inside_an_open_component_it_is_refused() {
    let (mut s, key, o) = a_box();
    let instance = s.make_component(key, &[NodeId::Object(o)]).unwrap();
    // Closed: the solid is the definition's.
    let closed = solid_part(key, o, &top(10.0));
    assert_eq!(
        solid_refused(&mut s, &closed, by(0.0, 0.0, 1.0)),
        EditError::OutOfScope
    );
    s.enter(key, instance).unwrap();
    let inside = solids(&s)[0].1;
    let part = solid_part(key, inside, &top(10.0));
    assert_eq!(
        solid_refused(&mut s, &part, by(0.0, 0.0, 1.0)),
        EditError::Unsupported("error.move_in_component")
    );
}

#[test]
fn what_is_out_of_scope_is_refused() {
    let (mut s, key, o) = a_box();
    s.add_footprints(&[box_at(20.0), box_at(3010.0)]).unwrap();
    let all = solids(&s);
    let near = all.iter().find(|(k, n)| *k == key && *n != o).unwrap().1;
    let (far_key, far) = *all.iter().find(|(k, _)| *k != key).unwrap();
    let up = by(0.0, 0.0, 1.0);
    let part = solid_part(key, o, &top(10.0));
    let other = solid_part(far_key, far, &top(3010.0));

    // Hidden.
    s.set_node_hidden(key, NodeId::Object(o), true);
    assert_eq!(solid_refused(&mut s, &part, up), EditError::OutOfScope);
    // Hiding is not an undo step.
    s.set_node_hidden(key, NodeId::Object(o), false);

    // Closed in a group, then outside the open one, then in another tile.
    let group = s.group(key, &[NodeId::Object(o)]).unwrap();
    assert_eq!(solid_refused(&mut s, &part, up), EditError::OutOfScope);
    s.enter(key, group).unwrap();
    let outside = solid_part(key, near, &top(20.0));
    assert_eq!(solid_refused(&mut s, &outside, up), EditError::OutOfScope);
    assert_eq!(solid_refused(&mut s, &other, up), EditError::OutOfScope);
    s.leave().unwrap();

    // Gone.
    s.move_part(&outside, up).unwrap();
    assert_eq!(solid_refused(&mut s, &outside, up), EditError::OutOfScope);
}

#[test]
fn a_corner_that_is_not_there_is_refused() {
    let (mut s, key, o) = a_box();
    let part = solid_part(key, o, &[[14.0, 13.0, 3.5]]);
    assert_eq!(
        solid_refused(&mut s, &part, by(0.0, 0.0, 1.0)),
        EditError::Kernel(t("error.object_missing").into())
    );
    let none = solid_part(key, o, &[]);
    assert!(s.move_part(&none, by(0.0, 0.0, 1.0)).is_err());
}

#[test]
fn refusals_change_nothing() {
    let (mut s, key, o) = a_box();
    let lid = solid_part(key, o, &top(10.0));
    let corner = solid_part(key, o, &[[14.0, 13.0, 3.0]]);
    let tile = KERNEL_FRAME_BOUND_M;
    for (part, delta, want) in [
        (&lid, by(0.0, 0.0, -4.0), "error.move_crossing"),
        (&corner, by(0.0, 0.0, -3.0), "error.move_collapsed"),
        (&corner, by(0.0, 0.0, -2.9995), "error.move_collapsed"),
    ] {
        assert_eq!(
            solid_refused(&mut s, part, delta),
            EditError::Unsupported(want),
            "{delta:?}"
        );
    }
    for delta in [by(tile, 0.0, 0.0), by(0.0, 0.0, tile)] {
        assert!(matches!(
            solid_refused(&mut s, &lid, delta),
            EditError::OutOfTile { .. }
        ));
    }
    assert_eq!(
        solid_refused(&mut s, &lid, by(0.0, 0.0, 2.0 * PROJECT_BOUND_M)),
        EditError::OutOfProject
    );
    assert!(s.move_part(&lid, by(f64::NAN, 0.0, 0.0)).is_err());
}

#[test]
fn a_solid_hidden_by_its_tag_is_out_of_scope() {
    let (mut s, key, o) = a_box();
    s.tag_nodes(key, &[NodeId::Object(o)], "Off").unwrap();
    s.set_tag_hidden("Off", true).unwrap();
    let part = solid_part(key, o, &top(10.0));
    assert_eq!(
        solid_refused(&mut s, &part, by(0.0, 0.0, 1.0)),
        EditError::OutOfScope
    );
}

#[test]
fn a_member_of_a_group_inside_the_open_one_is_out_of_scope() {
    let (mut s, key, o) = a_box();
    let inner = s.group(key, &[NodeId::Object(o)]).unwrap();
    let outer = s.group(key, &[inner]).unwrap();
    s.enter(key, outer).unwrap();
    let part = solid_part(key, o, &top(10.0));
    assert_eq!(
        solid_refused(&mut s, &part, by(0.0, 0.0, 1.0)),
        EditError::OutOfScope
    );
}

#[test]
fn a_component_inside_an_open_group_is_left_alone() {
    let (mut s, key, o) = a_box();
    let instance = s.make_component(key, &[NodeId::Object(o)]).unwrap();
    let group = s.group(key, &[instance]).unwrap();
    s.enter(key, group).unwrap();
    let part = solid_part(key, o, &top(10.0));
    assert_eq!(
        solid_refused(&mut s, &part, by(0.0, 0.0, 1.0)),
        EditError::OutOfScope
    );
}

#[test]
fn a_move_in_an_open_group_saves_and_opens() {
    let (mut s, key, o) = a_box();
    let up = face_where(&s, key, o, |n| n.z > 0.9);
    paint(&mut s, key, o, up, RED);
    let group = s.group(key, &[NodeId::Object(o)]).unwrap();
    s.enter(key, group).unwrap();
    s.move_part(&solid_part(key, o, &top(10.0)), by(0.0, 0.0, 1.0))
        .unwrap();
    let back = Scene::new(Project::open(&s.project().save()).unwrap());
    let (k, new) = solids(&back)[0];
    assert_eq!(solids(&back).len(), 1);
    assert_solid(&back, k, new);
    assert_volume(&back, k, new, 48.0);
    assert_eq!(
        colors(&back, k, new)
            .iter()
            .filter(|c| c.1 == Some(RED))
            .count(),
        1
    );
    let doc = &back.project().tiles[&k];
    let parent = doc.node_parent(NodeId::Object(new)).expect("in a group");
    assert_eq!(doc.group_members(parent), Some(vec![NodeId::Object(new)]));
    assert_eq!(doc.top_level_nodes(), vec![NodeId::Group(parent)]);
}

#[test]
fn a_solid_of_two_lumps_is_refused() {
    let (mut s, key, o) = two_lumps();
    assert_eq!(
        object(&s, key, o).watertight(),
        kernel::WatertightState::Watertight
    );
    assert_eq!(object(&s, key, o).faces().len(), 12);
    let part = solid_part(key, o, &[[14.0, 13.0, 3.0]]);
    assert_eq!(
        solid_refused(&mut s, &part, by(0.0, 0.0, 1.0)),
        EditError::Unsupported("error.move_failed")
    );
}

/// The box's eight corners and `faces` of them ingested in its place, with
/// `extra` claims on it.
fn ingested(faces: usize, extra: MeshExtra) -> (Scene, TileKey, ObjectId) {
    boxes_in_one(&[10.0], faces, extra)
}

/// Two boxes apart, as one object.
fn two_lumps() -> (Scene, TileKey, ObjectId) {
    boxes_in_one(&[10.0, 20.0], 6, MeshExtra::default())
}

/// The box replaced by one object of a box at each of `at` (x), the first
/// `faces` faces of each.
fn boxes_in_one(at: &[f64], faces: usize, extra: MeshExtra) -> (Scene, TileKey, ObjectId) {
    tweaked(|doc, o| {
        let key = TileKey::of([10.0, 10.0]);
        let positions = at
            .iter()
            .flat_map(|&x0| {
                (0..8).map(move |i| {
                    let [x, y] = [[0.0, 10.0], [4.0, 10.0], [4.0, 13.0], [0.0, 13.0]][i % 4];
                    local(key, [x0 + x, y, if i < 4 { 0.0 } else { 3.0 }])
                })
            })
            .collect();
        let all = [
            vec![0, 3, 2, 1],
            vec![4, 5, 6, 7],
            vec![0, 1, 5, 4],
            vec![1, 2, 6, 5],
            vec![2, 3, 7, 6],
            vec![3, 0, 4, 7],
        ];
        let all: Vec<Vec<usize>> = (0..at.len())
            .flat_map(|b| {
                all[..faces]
                    .iter()
                    .map(move |f| f.iter().map(|v| v + 8 * b).collect())
            })
            .collect();
        let faces = all.len();
        let recipe = MeshRecipe {
            name: String::new(),
            positions,
            faces: all,
            face_materials: vec![NO_MATERIAL; faces],
            face_uv_frames: vec![None; faces],
            face_holes: vec![Vec::new(); faces],
            base_material: NO_MATERIAL,
            tags: Vec::new(),
            extra,
        };
        doc.ingest(
            ImportScene {
                geo: None,
                materials: Vec::new(),
                defs: Vec::new(),
                roots: vec![ImportNode::Mesh(recipe)],
                guides: Vec::new(),
                tags: Vec::new(),
                camera: None,
                scenes: Vec::new(),
                section: None,
                view_style: None,
                extra: Default::default(),
            },
            Vec::new(),
        )
        .unwrap();
        doc.delete_selection(&[NodeId::Object(o)], &[], &[])
            .unwrap();
    })
}

#[test]
fn an_open_solid_is_refused() {
    let (mut s, key, o) = ingested(5, MeshExtra::default());
    let part = solid_part(key, o, &[[14.0, 13.0, 3.0]]);
    assert_eq!(
        solid_refused(&mut s, &part, by(0.0, 0.0, 1.0)),
        EditError::Unsupported("error.move_failed")
    );
}

#[test]
fn soft_edges_and_edge_curves_go_along() {
    let key = TileKey::of([10.0, 10.0]);
    let edge = [local(key, [10.0, 10.0, 3.0]), local(key, [14.0, 10.0, 3.0])];
    let middle = local(key, [12.0, 11.5, 3.0]);
    let (mut s, key, o) = ingested(
        6,
        MeshExtra {
            soft_edges: vec![edge],
            edge_curves: vec![(
                edge,
                CurveGeom {
                    center: middle,
                    radius: 2.5,
                },
            )],
            ..MeshExtra::default()
        },
    );
    assert_eq!(soft_and_curved(&s, key, o), (1, 1, 0));
    // The whole top: the chord and its circle go along.
    s.move_part(&solid_part(key, o, &top(10.0)), by(1.0, 0.0, 1.0))
        .unwrap();
    let (_, g) = made(&s, &[o]);
    assert_eq!(soft_and_curved(&s, key, g), (1, 1, 0));
    // One end alone: still soft, no longer a chord of that circle.
    s.move_part(
        &solid_part(key, g, &[[11.0, 10.0, 4.0]]),
        by(-1.0, 0.0, 0.0),
    )
    .unwrap();
    let (_, h) = made(&s, &[g]);
    assert_eq!(soft_and_curved(&s, key, h), (1, 0, 0));
}

#[test]
fn a_neighbour_sharing_a_face_is_not_touched() {
    let (mut s, key, o) = a_box();
    s.add_footprints(&[box_at(14.0)]).unwrap();
    let other = solids(&s).into_iter().find(|(_, n)| *n != o).unwrap().1;
    let up = face_where(&s, key, other, |n| n.z > 0.9);
    paint(&mut s, key, other, up, BLUE);
    let node = NodeId::Object(other);
    s.rename_node(key, node, "Neighbour").unwrap();
    s.tag_nodes(key, &[node], "Kept").unwrap();
    rect(&mut s, [30.0, 30.0], [32.0, 31.0]);
    let shape = |s: &Scene| {
        let doc = &s.project().tiles[&key];
        let object = object(s, key, other);
        let faces: Vec<_> = object.faces().keys().map(|f| rings(object, f)).collect();
        let looks: Vec<_> = object.faces().values().map(|f| f.material).collect();
        let drawn: Vec<_> = sketches(s)
            .into_iter()
            .map(|(k, id)| {
                let sk = s.project().tiles[&k].sketch(id).unwrap();
                let points: Vec<_> = sk.vertices().values().map(|v| v.position).collect();
                (id, points, sk.edges().len())
            })
            .collect();
        assert_eq!(drawn.len(), 1);
        (
            (faces, looks, dict(s, key, other)),
            doc.object_name(other).map(str::to_owned),
            doc.node_tags(node).to_vec(),
            drawn,
        )
    };
    let before = shape(&s);
    assert_eq!(before.1.as_deref(), Some("Neighbour"));
    assert_eq!(before.2, vec![vec!["Kept".to_string()]]);
    s.move_part(&solid_part(key, o, &[[14.0, 13.0, 3.0]]), by(1.0, 0.0, 1.0))
        .unwrap();
    assert_eq!(shape(&s), before);
    let (_, g) = made(&s, &[o, other]);
    assert_solid(&s, key, g);
    assert_eq!(solids(&s).len(), 2);
}

fn soft_and_curved(s: &Scene, key: TileKey, o: ObjectId) -> (usize, usize, usize) {
    let object = object(s, key, o);
    (
        object.edges().values().filter(|e| e.soft).count(),
        object
            .edges()
            .values()
            .filter(|e| e.curve.is_some())
            .count(),
        object
            .faces()
            .values()
            .filter(|f| f.surface.is_some())
            .count(),
    )
}

#[test]
fn a_cylinder_keeps_its_curve_when_its_top_is_raised() {
    let mut s = scene();
    let key = TileKey::of([20.0, 20.0]);
    let n = 24;
    let ring: Vec<Point3> = (0..n)
        .map(|k| {
            let a = std::f64::consts::TAU * f64::from(k) / f64::from(n);
            p(20.0 + 2.0 * a.cos(), 20.0 + 2.0 * a.sin())
        })
        .collect();
    let drawn = s
        .draw_curve(
            key,
            ground(),
            &ring,
            true,
            p(20.0, 20.0),
            SketchCurveKind::Circle,
        )
        .unwrap();
    let sketch = drawn.sketch.unwrap();
    let region = s.project().tiles[&key].extrudable_regions(sketch).unwrap()[0];
    let o = s.extrude(key, sketch, region, 3.0).unwrap();
    let before = soft_and_curved(&s, key, o);
    assert_eq!(before.2, 24, "{before:?}");
    let lid: Vec<[f64; 3]> = ring.iter().map(|q| [q.x, q.y, 3.0]).collect();
    s.move_part(&solid_part(key, o, &lid), by(0.0, 0.0, 1.0))
        .unwrap();
    let (_, g) = made(&s, &[o]);
    assert_solid(&s, key, g);
    assert_eq!(soft_and_curved(&s, key, g), before);
    // Sideways as a whole too: the circle and the cylinder go along.
    let lid: Vec<[f64; 3]> = ring.iter().map(|q| [q.x, q.y, 4.0]).collect();
    let feet: Vec<[f64; 3]> = ring.iter().map(|q| [q.x, q.y, 0.0]).collect();
    let both: Vec<[f64; 3]> = lid.into_iter().chain(feet).collect();
    s.move_part(&solid_part(key, g, &both), by(1.0, 1.0, 0.0))
        .unwrap();
    let (_, h) = made(&s, &[g]);
    assert_eq!(soft_and_curved(&s, key, h), before);
    // One top corner out of the circle: the faces that leave the cylinder
    // drop it, the others keep it.
    let corner = [[ring[0].x + 1.0, ring[0].y + 1.0, 4.0]];
    s.move_part(&solid_part(key, h, &corner), by(0.5, 0.0, 0.0))
        .unwrap();
    let (_, i) = made(&s, &[h]);
    assert_solid(&s, key, i);
    // The caps aside, more faces than before claim no cylinder.
    let claimed = soft_and_curved(&s, key, i).2;
    let faces = object(&s, key, i).faces().len();
    assert!(claimed > 0 && faces - claimed > 2, "{claimed} of {faces}");
}

/// A line drawn on the top face that splits nothing belongs to the solid.
#[test]
fn a_drawing_on_a_face_is_not_lost() {
    for (delta, follows) in [(by(1.0, 0.0, 0.0), true), (by(0.0, 0.0, 1.0), false)] {
        let (mut s, key, _) = a_box();
        let up = Vec3::new(0.0, 0.0, 1.0);
        let plane = Plane::from_point_normal(Point3::new(0.0, 0.0, 3.0), up).unwrap();
        let line = (Point3::new(11.0, 11.0, 3.0), Point3::new(12.0, 12.0, 3.0));
        s.draw(Some(key), plane, &[line]).unwrap();
        let o = solids(&s)[0].1;
        assert_eq!(sketches(&s).len(), 1);
        let owner = |s: &Scene| {
            let (k, sk) = sketches(s)[0];
            s.project().tiles[&k].sketch_owner_object(sk)
        };
        assert_eq!(owner(&s), Some(o));
        let before = s.project().save();
        let part = if follows {
            // The floor's edge: the top stays where it was.
            solid_part(key, o, &[[14.0, 10.0, 0.0], [14.0, 13.0, 0.0]])
        } else {
            solid_part(key, o, &top(10.0))
        };
        s.move_part(&part, delta).unwrap();
        let (_, g) = made(&s, &[o]);
        assert_eq!(edge_count(&s), 1, "the drawing is still there");
        assert_eq!(owner(&s), follows.then_some(g));
        one_step(&mut s, &before);
    }
}

/// The corners of the `pick`-th vertex, edge or face.
fn some_part(object: &kernel::Object, key: TileKey, o: ObjectId, pick: usize) -> PartRef {
    let corners: Vec<Point3> = match pick % 3 {
        0 => {
            let all: Vec<_> = object.vertices().values().map(|v| v.position).collect();
            vec![all[pick / 3 % all.len()]]
        }
        1 => {
            let all: Vec<_> = object.edges().keys().collect();
            let (a, b) = object.edge_endpoints(all[pick / 3 % all.len()]).unwrap();
            vec![a, b]
        }
        _ => {
            let all: Vec<_> = object.faces().keys().collect();
            rings(object, all[pick / 3 % all.len()]).concat()
        }
    };
    PartRef {
        tile: key,
        owner: PartOwner::Solid(o),
        kind: PartKind::Face,
        points: corners,
    }
}

fn a_step() -> impl Strategy<Value = (usize, [f64; 3])> {
    let size = prop_oneof![
        // Too short to be a move at all.
        1 => Just(1e-5),
        3 => Just(0.002),
        3 => 0.05..0.5f64,
        3 => 0.5..1.5f64,
        3 => Just(3.0),
        3 => Just(8.0),
    ];
    // Often along one axis, as users move things.
    let dir = prop_oneof![
        (0..3usize, prop_oneof![Just(1.0), Just(-1.0)]).prop_map(|(k, v)| {
            let mut d = [0.0; 3];
            d[k] = v;
            d
        }),
        prop::array::uniform3(-1.0..1.0f64),
    ];
    (
        any::<usize>(),
        (dir, size).prop_map(|(d, s)| d.map(|c| c * s)),
    )
}

/// Chains of random moves on one painted solid: 8 chains of 32 are 256 moves.
/// `PROPTEST_CASES` runs more.
fn chain_cases() -> u32 {
    std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(chain_cases()))]

    #[test]
    fn a_chain_of_moves_stays_solid_and_undoes_exactly(
        steps in prop::collection::vec(a_step(), 32),
        holed in any::<bool>(),
    ) {
        let mut s = scene();
        let hole: &[&[[f64; 2]]] =
            &[&[[11.0, 11.0], [13.0, 11.0], [13.0, 12.0], [11.0, 12.0]]];
        let outer = [[10.0, 10.0], [14.0, 10.0], [14.0, 13.0], [10.0, 13.0]];
        let shape = prism(&outer, if holed { hole } else { &[] }, 3.0);
        s.add_footprints(&[shape]).unwrap();
        let (key, mut o) = solids(&s)[0];
        let up = face_where(&s, key, o, |n| n.z > 0.9);
        paint(&mut s, key, o, up, RED);
        let east = face_where(&s, key, o, |n| n.x > 0.9);
        paint(&mut s, key, o, east, BLUE);
        let first = s.project().save();
        let start = depth(&mut s);

        let (mut accepted, mut short) = (0, 0);
        for (pick, d) in steps {
            let part = some_part(object(&s, key, o), key, o, pick);
            let before = s.project().save();
            let delta = by(d[0], d[1], d[2]);
            match s.move_part(&part, delta) {
                // Under the 0.1 mm a move starts at: nothing happens.
                Ok(()) if delta.length() < 1e-4 => {
                    short += 1;
                    prop_assert_eq!(s.project().save(), before);
                }
                Ok(()) => {
                    accepted += 1;
                    o = made(&s, &[o]).1;
                    assert_solid(&s, key, o);
                    prop_assert!(colors(&s, key, o).iter().any(|c| c.1 == Some(RED)));
                    prop_assert!(colors(&s, key, o).iter().any(|c| c.1 == Some(BLUE)));
                }
                Err(EditError::Unsupported(
                    "error.move_crossing" | "error.move_collapsed" | "error.move_failed",
                )) => prop_assert_eq!(s.project().save(), before),
                Err(e) => prop_assert!(false, "{:?} for {:?} by {:?}", e, part, d),
            }
        }
        // A quarter of the real moves at least.
        prop_assert!(
            accepted * 4 >= 32 - short,
            "only {} of {} accepted",
            accepted,
            32 - short
        );
        let last = s.project().save();
        prop_assert_eq!(depth(&mut s), start + accepted);
        prop_assert_eq!(s.project().save(), last.clone());
        for _ in 0..accepted {
            s.undo().unwrap();
        }
        prop_assert_eq!(s.project().save(), first);
        for _ in 0..accepted {
            s.redo().unwrap();
        }
        prop_assert_eq!(s.project().save(), last);
    }
}

// The Move tool on parts of solids.

/// Edge lines at the moved corners while hovering, before anything is lifted.
fn hovered(m: &mut Tool, s: &mut Scene, at: [f64; 3]) -> (String, usize) {
    hover(m, s, at);
    (m.hint(), m.preview().lines.len())
}

#[test]
fn move_picks_the_part_under_the_cursor() {
    let (mut s, key, o) = a_box();
    let mut m = Tool::move_tool(APERTURE);
    for (at, kind, hint, points, lines) in [
        (
            [14.0, 10.0, 3.0],
            PartKind::Point,
            "tool.hint.move_point",
            1,
            3,
        ),
        // The midpoint of an edge, and anywhere else on it.
        (
            [12.0, 10.0, 3.0],
            PartKind::Edge,
            "tool.hint.move_edge",
            2,
            5,
        ),
        (
            [13.0, 10.0, 3.0],
            PartKind::Edge,
            "tool.hint.move_edge",
            2,
            5,
        ),
        (
            [11.0, 11.0, 3.0],
            PartKind::Face,
            "tool.hint.move_face",
            4,
            8,
        ),
    ] {
        let h = hit(&mut s, at);
        let part = s.part_at(&h).expect("a part");
        assert_eq!(part.owner, PartOwner::Solid(o), "{at:?}");
        assert_eq!(part.tile, key);
        assert_eq!(part.kind, kind, "{at:?}");
        assert_eq!(part.points.len(), points, "{at:?}");
        let (got, n) = hovered(&mut m, &mut s, at);
        assert_eq!((got.as_str(), n), (t(hint), lines), "{at:?}");
    }
}

/// The hint and the lines when a click would take the whole thing.
fn takes_whole(s: &mut Scene, at: [f64; 3], lines: usize) {
    let h = hit(s, at);
    assert_eq!(s.part_at(&h), None, "{at:?}");
    assert!(s.movable_at(&h).is_some(), "{at:?}");
    let mut m = Tool::move_tool(APERTURE);
    let (hint, n) = hovered(&mut m, s, at);
    assert_eq!((hint.as_str(), n), (t("tool.hint.move_pick"), lines));
    click(&mut m, s, at);
    assert_eq!(m.hint(), t("tool.hint.move_dest"), "{at:?}");
}

#[test]
fn a_closed_group_a_component_and_an_open_surface_move_whole() {
    let mut s = scene();
    s.add_footprints(&[box_at(10.0), box_at(20.0)]).unwrap();
    let (key, _) = solids(&s)[0];
    let nodes = s.project().tiles[&key].top_level_nodes();
    s.group(key, &nodes).unwrap();
    takes_whole(&mut s, [14.0, 10.0, 3.0], 24);

    let (mut s, key, o) = a_box();
    s.make_component(key, &[NodeId::Object(o)]).unwrap();
    takes_whole(&mut s, [14.0, 10.0, 3.0], 12);

    // Five faces of the box: a surface like a terrain.
    let (mut s, _, _) = ingested(5, MeshExtra::default());
    takes_whole(&mut s, [14.0, 10.0, 3.0], 12);
}

#[test]
fn an_open_group_gives_parts_and_an_open_component_does_not() {
    let (mut s, key, o) = a_box();
    let group = s.group(key, &[NodeId::Object(o)]).unwrap();
    s.enter(key, group).unwrap();
    let h = hit(&mut s, [14.0, 10.0, 3.0]);
    assert_eq!(
        s.part_at(&h).map(|p| (p.owner, p.kind)),
        Some((PartOwner::Solid(o), PartKind::Point))
    );

    let (mut s, key, o) = a_box();
    let instance = s.make_component(key, &[NodeId::Object(o)]).unwrap();
    s.enter(key, instance).unwrap();
    let corner = [14.0, 10.0, 3.0];
    let h = hit(&mut s, corner);
    assert_eq!(s.part_at(&h), None);
    // A click says so, instead of taking the whole member.
    let before = s.project().save();
    let mut m = Tool::move_tool(APERTURE);
    let (_, lines) = hovered(&mut m, &mut s, corner);
    assert_eq!(lines, 0, "nothing shown that a click would refuse");
    assert_eq!(
        m.handle(&mut s, Input::Click(ray(corner))),
        Err(EditError::Unsupported("error.move_in_component"))
    );
    assert!(!m.busy());
    assert_eq!(s.project().save(), before);
    // Copying it, and moving it once picked, still work.
    m.handle(&mut s, Input::ToggleCopy).unwrap();
    click(&mut m, &mut s, corner);
    assert!(m.busy());
    let mut pick = Tool::select(APERTURE);
    click(&mut pick, &mut s, corner);
    let mut m = Tool::move_tool(APERTURE);
    m.carry_selection(&s, pick.picked_nodes());
    click(&mut m, &mut s, corner);
    assert!(m.busy());
}

/// C with a part in hand takes the whole solid, however deep the open group is.
#[test]
fn copying_a_part_in_a_nested_open_group_copies_the_solid() {
    let (mut s, key, o) = a_box();
    let inner = s.group(key, &[NodeId::Object(o)]).unwrap();
    let outer = s.group(key, &[inner]).unwrap();
    s.enter(key, outer).unwrap();
    s.enter(key, inner).unwrap();
    let mut m = Tool::move_tool(APERTURE);
    click(&mut m, &mut s, [14.0, 10.0, 3.0]);
    assert_eq!(m.hint(), t("tool.hint.move_point"));
    m.handle(&mut s, Input::ToggleCopy).unwrap();
    assert_eq!(m.hint(), t("tool.hint.move_dest"));
    m.handle(&mut s, Input::LockAxis(Axis::X)).unwrap();
    hover(&mut m, &mut s, [30.0, 10.0, 3.0]);
    m.handle(&mut s, Input::Typed("8".into())).unwrap();
    assert_spans(&s, &[(10.0, 14.0), (18.0, 22.0)]);
}

/// A typed distance is measured on the drawing's plane, also when the cursor
/// rests on something high above it.
#[test]
fn a_typed_distance_ignores_the_height_of_the_snap() {
    let mut s = square();
    s.add_footprints(&[prism(
        &[[20.0, 10.0], [22.0, 10.0], [22.0, 12.0], [20.0, 12.0]],
        &[],
        9.0,
    )])
    .unwrap();
    let mut m = Tool::move_tool(APERTURE);
    click(&mut m, &mut s, [14.0, 10.0, 0.0]);
    assert_eq!(m.hint(), t("tool.hint.move_point"));
    hover(&mut m, &mut s, [20.0, 10.0, 9.0]);
    assert_eq!(snapped(&m).map(|s| s.0), Some(SnapKind::Endpoint));
    m.handle(&mut s, Input::Typed("2".into())).unwrap();
    let doc = s.project().tiles.values().next().unwrap();
    let c = s.project().tiles.keys().next().unwrap().center();
    let sk = doc.sketch(doc.visible_sketch_ids()[0]).unwrap();
    let x = sk.vertices().values().map(|v| v.position.x + c[0]);
    let x = x.fold(f64::MIN, f64::max);
    assert!((x - 16.0).abs() < MM, "{x}");
}

#[test]
fn the_tool_reshapes_a_solid_and_picks_it_up_again() {
    let (mut s, key, o) = a_box();
    let mut m = Tool::move_tool(APERTURE);
    let ridge = [12.0, 10.0, 3.0];
    click(&mut m, &mut s, ridge);
    assert_eq!(m.hint(), t("tool.hint.move_edge"));
    m.handle(&mut s, Input::LockAxis(Axis::Z)).unwrap();
    hover(&mut m, &mut s, [12.0, 10.0, 5.0]);
    let lines = m.preview().lines.clone();
    // The five lines of the edge, already where they go, and the guide.
    assert_eq!(lines.len(), 6, "{lines:?}");
    m.handle(&mut s, Input::Typed("1".into())).unwrap();
    assert!(!m.busy());
    let (_, up) = made(&s, &[o]);
    assert_volume(&s, key, up, 42.0);
    // Nothing of the old solid is held.
    assert!(m.preview().lines.is_empty());

    click(&mut m, &mut s, [12.0, 10.0, 4.0]);
    assert_eq!(m.hint(), t("tool.hint.move_edge"));
    m.handle(&mut s, Input::LockAxis(Axis::Z)).unwrap();
    hover(&mut m, &mut s, [12.0, 10.0, 0.0]);
    m.handle(&mut s, Input::Typed("1".into())).unwrap();
    let (_, back) = made(&s, &[o, up]);
    assert_volume(&s, key, back, 36.0);
}

/// Nothing that travels with the held part may hold it back; what stays still
/// of the same solid is a target.
#[test]
fn a_part_never_snaps_to_itself() {
    let (mut s, _, _) = a_box();
    // Narrow: the middle of an upright is 1.5 m from a still corner.
    let mut m = Tool::move_tool(APERTURE / 4.0);
    // The front edge of the top.
    click(&mut m, &mut s, [12.0, 10.0, 3.0]);
    for moving in [
        [14.0, 10.0, 3.0], // its corner
        [13.0, 10.0, 3.0], // the edge itself
        [14.0, 11.5, 3.0], // an edge at its corner
        [14.0, 10.0, 1.5], // the upright under its corner
        [11.0, 10.0, 1.0], // the front face
        [11.0, 11.0, 3.0], // the top face
    ] {
        hover(&mut m, &mut s, moving);
        // The soft axis through the base is not part of the solid.
        let held = m.preview().snap.filter(|h| h.snap.source.is_some());
        assert_eq!(held.map(|h| h.snap.kind), None, "{moving:?}");
    }
    for still in [
        [14.0, 13.0, 3.0],
        [10.0, 13.0, 3.0],
        [14.0, 10.0, 0.0],
        [10.0, 10.0, 0.0],
    ] {
        hover(&mut m, &mut s, still);
        let (kind, at) = snapped(&m).expect("a still corner");
        assert_eq!(kind, SnapKind::Endpoint, "{still:?}");
        assert!((at - Point3::new(still[0], still[1], still[2])).length() < MM);
    }
    // A face none of whose corners move.
    m.handle(&mut s, Input::Cancel).unwrap();
    click(&mut m, &mut s, [14.0, 13.0, 3.0]);
    hover(&mut m, &mut s, [11.0, 10.0, 1.0]);
    assert_eq!(snapped(&m).map(|s| s.0), Some(SnapKind::OnFace));
}

#[test]
fn without_a_snap_a_solids_part_moves_level() {
    let (mut s, _, _) = a_box();
    let mut m = Tool::move_tool(APERTURE);
    click(&mut m, &mut s, [14.0, 13.0, 3.0]);
    hover(&mut m, &mut s, [17.0, 16.0, 3.0]);
    let (base, cursor) = *m.preview().lines.last().expect("the guide");
    assert!((base.z - 3.0).abs() < MM && (cursor.z - 3.0).abs() < MM);
    assert!((cursor - base).length() > 3.0, "{base:?} {cursor:?}");
}

#[test]
fn a_refused_drop_keeps_the_part_in_hand() {
    let (mut s, _, _) = a_box();
    // Something lower to aim at afterwards.
    s.add_footprints(&[prism(
        &[[20.0, 10.0], [21.0, 10.0], [21.0, 11.0], [20.0, 11.0]],
        &[],
        2.0,
    )])
    .unwrap();
    let was = solids(&s);
    let before = s.project().save();
    let mut m = Tool::move_tool(APERTURE);
    click(&mut m, &mut s, [11.0, 11.0, 3.0]);
    m.handle(&mut s, Input::LockAxis(Axis::Z)).unwrap();
    // The top onto the bottom.
    let refused = m.handle(&mut s, Input::Click(ray([10.0, 10.0, 0.0])));
    assert_eq!(refused, Err(EditError::Unsupported("error.move_collapsed")));
    assert!(m.busy());
    assert_eq!(m.hint(), t("tool.hint.move_face"));
    assert_eq!(s.project().save(), before);
    // Down to the top of the small box: 1 m.
    click(&mut m, &mut s, [21.0, 11.0, 2.0]);
    assert!(!m.busy());
    let tall = solids(&s)
        .into_iter()
        .find(|s| !was.contains(s))
        .expect("a new solid");
    assert_volume(&s, tall.0, tall.1, 24.0);
}

#[test]
fn copy_and_cancel_on_a_solids_part() {
    let (mut s, _, _) = a_box();
    let before = s.project().save();
    let mut m = Tool::move_tool(APERTURE);
    click(&mut m, &mut s, [11.0, 11.0, 3.0]);
    assert_eq!(m.preview().lines.len(), 8);
    m.handle(&mut s, Input::ToggleCopy).unwrap();
    assert_eq!(m.hint(), t("tool.hint.move_dest"));
    assert_eq!(m.preview().lines.len(), 12);
    m.handle(&mut s, Input::ToggleCopy).unwrap();
    assert_eq!(m.hint(), t("tool.hint.move_face"));
    m.handle(&mut s, Input::Cancel).unwrap();
    assert!(!m.busy());
    assert_eq!(s.project().save(), before);

    click(&mut m, &mut s, [11.0, 11.0, 3.0]);
    m.handle(&mut s, Input::ToggleCopy).unwrap();
    m.handle(&mut s, Input::LockAxis(Axis::X)).unwrap();
    hover(&mut m, &mut s, [30.0, 11.0, 3.0]);
    m.handle(&mut s, Input::Typed("8".into())).unwrap();
    assert_spans(&s, &[(10.0, 14.0), (18.0, 22.0)]);
}

/// Undo while a part is held: the app resets the tool, so no old id is used.
#[test]
fn undo_during_a_part_move_drops_the_gesture() {
    let (mut s, key, o) = a_box();
    let mut m = Tool::move_tool(APERTURE);
    click(&mut m, &mut s, [12.0, 10.0, 3.0]);
    m.handle(&mut s, Input::LockAxis(Axis::Z)).unwrap();
    hover(&mut m, &mut s, [12.0, 10.0, 5.0]);
    m.handle(&mut s, Input::Typed("1".into())).unwrap();
    let (_, up) = made(&s, &[o]);
    click(&mut m, &mut s, [12.0, 10.0, 4.0]);
    assert!(m.busy());
    s.undo().unwrap();
    m.reset();
    assert!(!m.busy());
    assert_eq!(m.hint(), t("tool.hint.move_pick"));
    assert!(m.preview().lines.is_empty());
    assert_volume(&s, key, o, 36.0);
    assert!(!solids(&s).contains(&(key, up)));
    let (hint, n) = hovered(&mut m, &mut s, [12.0, 10.0, 3.0]);
    assert_eq!((hint.as_str(), n), (t("tool.hint.move_edge"), 5));
}

#[test]
fn a_face_with_a_hole_is_lifted_with_its_hole() {
    let mut s = scene();
    s.add_footprints(&[prism(
        &[[10.0, 10.0], [16.0, 10.0], [16.0, 16.0], [10.0, 16.0]],
        &[&[[12.0, 12.0], [12.0, 14.0], [14.0, 14.0], [14.0, 12.0]]],
        3.0,
    )])
    .unwrap();
    let (key, o) = solids(&s)[0];
    let mut m = Tool::move_tool(APERTURE / 4.0);
    let top = [11.0, 11.0, 3.0];
    let h = hit(&mut s, top);
    assert_eq!(s.part_at(&h).map(|p| p.points.len()), Some(8));
    click(&mut m, &mut s, top);
    m.handle(&mut s, Input::LockAxis(Axis::Z)).unwrap();
    hover(&mut m, &mut s, [11.0, 11.0, 5.0]);
    m.handle(&mut s, Input::Typed("1".into())).unwrap();
    let (_, up) = made(&s, &[o]);
    assert_volume(&s, key, up, 32.0 * 4.0);
}

/// One facet of a many-sided prism moves alone, its neighbours following.
#[test]
fn a_facet_moves_alone() {
    let n = 24;
    let ring: Vec<[f64; 2]> = (0..n)
        .map(|i| {
            let a = std::f64::consts::TAU * (f64::from(i) + 0.5) / f64::from(n);
            [15.0 + 4.0 * a.cos(), 15.0 + 4.0 * a.sin()]
        })
        .collect();
    let mut s = scene();
    s.add_footprints(&[prism(&ring, &[], 3.0)]).unwrap();
    let (key, o) = solids(&s)[0];
    let was = volume(object(&s, key, o));
    let faces = object(&s, key, o).faces().len();
    // The facet facing -Y, off its middle.
    let y = 15.0 - 4.0 * (std::f64::consts::TAU * 0.5 / f64::from(n)).cos();
    let mut h = hit(&mut s, [15.0, y, 1.4]);
    // The snap reaches for its edges: ask for the face itself.
    let face = object(&s, key, o)
        .faces()
        .iter()
        .find(|(_, f)| f.plane.normal().y < -0.9999)
        .map(|(id, _)| id)
        .unwrap();
    h.snap.kind = SnapKind::OnFace;
    h.snap.source.as_mut().unwrap().element = ElementRef::Face(face);
    let part = s.part_at(&h).unwrap();
    assert_eq!((part.kind.clone(), part.points.len()), (PartKind::Face, 4));
    s.move_part(&part, Vec3::new(0.0, -0.5, 0.0)).unwrap();
    let (_, out) = made(&s, &[o]);
    assert!(volume(object(&s, key, out)) > was);
    assert_eq!(object(&s, key, out).faces().len(), faces, "no facet folds");
}

/// Which snaps name a part of a solid is told by the kind and the element.
#[test]
fn a_center_or_a_crossing_of_two_edges_takes_the_whole() {
    let (mut s, _, _) = a_box();
    let edge = hit(&mut s, [13.0, 10.0, 3.0]);
    assert_eq!(edge.snap.kind, SnapKind::OnEdge);
    let kind = |s: &Scene, kind, crossed: bool| {
        let mut h = edge;
        h.snap.kind = kind;
        h.snap.crossed_edge = h
            .snap
            .source
            .filter(|_| crossed)
            .map(inference::CrossedEdge::Object);
        s.part_at(&h).map(|p| p.kind)
    };
    // An axis or a guide over the edge names no second edge.
    assert_eq!(
        kind(&s, SnapKind::Intersection, false),
        Some(PartKind::Edge)
    );
    assert_eq!(kind(&s, SnapKind::Intersection, true), None);
    assert_eq!(kind(&s, SnapKind::Center, false), None);
    assert_eq!(kind(&s, SnapKind::Quadrant, false), None);
}

/// A tower standing through a slab: along the line where the wall meets the
/// slab's top, Move takes the face the ray is on, not whichever Hew names.
#[test]
fn where_two_faces_meet_the_one_aimed_at_is_taken() {
    let mut s = scene();
    let prism = |lo: f64, hi: f64, height: f64| Prism {
        outer: vec![[lo, lo], [hi, lo], [hi, hi], [lo, hi]],
        holes: vec![],
        height,
        attrs: vec![],
    };
    s.add_footprints(&[prism(0.0, 20.0, 3.0), prism(8.0, 12.0, 10.0)])
        .unwrap();
    // (aimed at, the height or depth all corners of that face share)
    for (at, axis, level) in [([9.0, 7.95, 3.0], 2, 3.0), ([9.0, 8.0, 3.05], 1, 8.0)] {
        let query = SnapQuery {
            ray: ray(at),
            anchor: None,
            lock: None,
            aperture: APERTURE,
            aperture_mode: inference::ApertureMode::Cone,
            constraint_plane: None,
            weights: SnapWeights::default(),
            soft_axis_aperture_scale: None,
            off_plane_points: false,
            see_through_points: false,
        };
        let hit = s.snap(&query).unwrap();
        assert_eq!(hit.snap.kind, SnapKind::OnIntersectionLine, "{at:?}");
        let got = s.part_at(&hit).unwrap();
        assert_eq!(got.kind, PartKind::Face);
        assert!(!got.points.is_empty());
        let c = hit.tile.center();
        for p in &got.points {
            let p = [p.x + c[0], p.y + c[1], p.z + c[2]];
            assert!((p[axis] - level).abs() < MM, "{at:?}: {p:?}");
        }
    }
}
