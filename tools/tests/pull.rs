//! The solid preview of Push/Pull is what the click makes: the tile without what
//! changed, plus what changed taken from the preview's copy, has the very points
//! and faces of the tile after the pull.

use std::collections::BTreeSet;
use std::time::Duration;

use inference::{ElementRef, SnapSource};
use kernel::{Document, NodeId, ObjectId, Plane, Point3, SketchId, Vec3};
use proptest::prelude::*;
use wangungis_scene::project::{Project, TileKey};
use wangungis_tools::tool::Target;
use wangungis_tools::{Pull, PullPreview, Scene};

fn horizontal(z: f64) -> Plane {
    Plane::from_point_normal(Point3::new(0.0, 0.0, z), Vec3::new(0.0, 0.0, 1.0)).unwrap()
}

fn rect(s: &mut Scene, [x, y, z]: [f64; 3], w: f64, d: f64) {
    let p = |a: f64, b: f64| Point3::new(x + a, y + b, z);
    let r = [p(0.0, 0.0), p(w, 0.0), p(w, d), p(0.0, d)];
    let ring: Vec<_> = (0..4).map(|k| (r[k], r[(k + 1) % 4])).collect();
    let _ = s.draw(None, horizontal(z), &ring);
}

/// Boxes of 3 m side by side, drawings on their roofs and on the ground.
#[derive(Debug, Clone)]
struct Setup {
    boxes: u8,
    /// Each: on which box, and where on its roof. It may reach over the edge.
    roof: Vec<(u8, u8, u8)>,
    ground: bool,
    /// The first solid becomes a group, which is then opened.
    open_group: bool,
}

fn setup() -> impl Strategy<Value = Setup> {
    (
        1u8..4,
        prop::collection::vec((0u8..3, 0u8..4, 0u8..4), 0..3),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(boxes, roof, ground, open_group)| Setup {
            boxes,
            roof,
            ground,
            open_group,
        })
}

fn build(setup: &Setup) -> Scene {
    let mut s = Scene::new(Project::new(None).unwrap());
    for i in 0..setup.boxes {
        rect(&mut s, [f64::from(i) * 8.0, 0.0, 0.0], 4.0, 4.0);
    }
    let tile = *s.project().tiles.keys().next().unwrap();
    for (sketch, region) in regions(&s) {
        s.extrude(tile, sketch, region, 3.0).unwrap();
    }
    for &(on, x, y) in &setup.roof {
        let at = [
            f64::from(on % setup.boxes) * 8.0 + 0.5 * f64::from(x),
            0.5 * f64::from(y),
            3.0,
        ];
        rect(&mut s, at, 1.5, 1.25);
    }
    if setup.ground {
        rect(&mut s, [1.0, 8.0, 0.0], 3.0, 2.0);
        rect(&mut s, [6.0, 8.0, 0.0], 2.0, 2.0);
    }
    if setup.open_group {
        let first = s.project().tiles[&tile].visible_object_ids()[0];
        let group = s.group(tile, &[NodeId::Object(first)]).unwrap();
        s.enter(tile, group).unwrap();
    }
    s
}

fn regions(s: &Scene) -> Vec<(SketchId, kernel::SketchRegionId)> {
    let doc = s.project().tiles.values().next().unwrap();
    let mut out = Vec::new();
    for sketch in doc.visible_sketch_ids() {
        for region in doc.extrudable_regions(sketch).unwrap_or_default() {
            out.push((sketch, region));
        }
    }
    out
}

/// Every solid face and region of the tile, whether or not it may be pulled:
/// refusals are to agree as well.
fn targets(s: &Scene) -> Vec<Target> {
    let (&tile, doc) = s.project().tiles.iter().next().unwrap();
    let mut out = Vec::new();
    for object in doc.visible_object_ids() {
        for face in doc.object(object).unwrap().faces().keys() {
            let source = SnapSource {
                object,
                element: ElementRef::Face(face),
                instance: None,
            };
            out.push(Target::Solid { tile, source });
        }
    }
    for (sketch, region) in regions(s) {
        out.push(Target::Region {
            tile,
            sketch,
            region,
        });
    }
    out
}

/// The exact points of every face and line of the named solids and sketches.
fn drawn(
    doc: &Document,
    object: impl Fn(ObjectId) -> bool,
    sketch: impl Fn(SketchId) -> bool,
) -> Vec<String> {
    let at = |p: Point3| {
        format!(
            "{:x} {:x} {:x}",
            p.x.to_bits(),
            p.y.to_bits(),
            p.z.to_bits()
        )
    };
    // A loop from whichever vertex, the same way round.
    let ring = |points: Vec<String>| {
        (0..points.len())
            .map(|k| [&points[k..], &points[..k]].concat().join(";"))
            .min()
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    for node in doc.top_level_nodes() {
        for id in doc.leaf_objects_under(node) {
            if !object(id) || !doc.visible_object_ids().contains(&id) {
                continue;
            }
            let o = doc.object(id).unwrap();
            for face in o.faces().values() {
                let loops = std::iter::once(face.outer_loop).chain(face.inner_loops.clone());
                let mut loops: Vec<String> = loops
                    .map(|l| ring(o.loop_positions(l).map(at).collect()))
                    .collect();
                loops[1..].sort();
                out.push(format!("face {}", loops.join(" | ")));
            }
        }
    }
    for id in doc.visible_sketch_ids() {
        if !sketch(id) {
            continue;
        }
        let sk = doc.sketch(id).unwrap();
        for e in sk.edges().values() {
            let mut ends = [e.from, e.to].map(|v| at(sk.vertices()[v].position));
            ends.sort();
            out.push(format!("line {}", ends.join(";")));
        }
        let areas = sk.regions().iter().filter(|(_, r)| !r.faceless).count();
        out.extend((0..areas).map(|_| "area".to_owned()));
    }
    out.sort();
    out
}

#[derive(Debug, Clone)]
struct Try {
    picks: Vec<prop::sample::Index>,
    /// Half metres: past -6 goes through a box.
    halves: i8,
    keep: bool,
}

fn pulls() -> impl Strategy<Value = Vec<Try>> {
    let one = (
        prop::collection::vec(any::<prop::sample::Index>(), 1..4),
        -10i8..10,
        prop::bool::weighted(0.25),
    )
        .prop_map(|(picks, halves, keep)| Try {
            picks,
            halves,
            keep,
        });
    prop::collection::vec(one, 1..6)
}

/// Runs each pull on one preview, as during a drag, against a click on a fresh
/// copy of the same scene. Returns how many the click took.
fn check(setup: &Setup, tries: &[Try]) -> Result<u32, TestCaseError> {
    let base = build(setup);
    let saved = base.project().save();
    let tile: TileKey = *base.project().tiles.keys().next().unwrap();
    let all = targets(&base);
    let mut preview = PullPreview::new(&base, tile).unwrap();
    preview.limit = Duration::MAX;
    let mut taken = 0;
    for t in tries {
        let mut picked = Vec::new();
        for i in &t.picks {
            let target = all[i.index(all.len())];
            if !picked.contains(&target) {
                picked.push(target);
            }
        }
        let pull = Pull {
            targets: picked,
            distance: f64::from(t.halves) * 0.5,
            keep: t.keep,
        };
        if pull.distance == 0.0 {
            continue;
        }
        let shown = preview.run(&pull, |doc, changed| {
            let old = &base.project().tiles[&tile];
            let mut out = drawn(
                old,
                |o| !changed.objects.contains(&o),
                |s| !changed.sketches.contains(&s),
            );
            out.extend(drawn(
                doc,
                |o| changed.objects.contains(&o),
                |s| changed.sketches.contains(&s),
            ));
            out.sort();
            out
        });
        let mut real = build(setup);
        let done = real.push_pull_many(&pull.targets, pull.distance, pull.keep);
        match shown {
            None => prop_assert!(done.is_err(), "no preview of {pull:?}"),
            Some(shown) => {
                prop_assert!(done.is_ok(), "preview of a refused {pull:?}: {done:?}");
                let doc = &real.project().tiles[&tile];
                prop_assert_eq!(shown, drawn(doc, |_| true, |_| true), "{:?}", pull);
                taken += 1;
            }
        }
    }
    prop_assert_eq!(base.project().save(), saved);
    prop_assert!(!base.can_redo());
    Ok(taken)
}

/// Ten thousand pulls and more in release.
const CASES: u32 = if cfg!(debug_assertions) { 64 } else { 6_400 };

proptest! {
    #![proptest_config(ProptestConfig::with_cases(CASES))]

    #[test]
    fn a_preview_is_what_the_click_makes(setup in setup(), tries in pulls()) {
        check(&setup, &tries)?;
    }
}

fn top_face(s: &Scene, object: ObjectId) -> Target {
    targets(s)
        .into_iter()
        .find(|t| match *t {
            Target::Solid { tile, source } => {
                source.object == object
                    && s.face_shape(tile, source)
                        .is_some_and(|(p, _)| p.normal().z > 0.9)
            }
            Target::Region { .. } => false,
        })
        .unwrap()
}

/// The named kinds of pull, which the random ones need not all meet.
#[test]
fn out_in_through_many_kept_and_grouped_pulls_preview() {
    for open_group in [false, true] {
        let setup = Setup {
            boxes: 2,
            roof: vec![(0, 1, 1)],
            ground: true,
            open_group,
        };
        let s = build(&setup);
        let tile = *s.project().tiles.keys().next().unwrap();
        let faces: Vec<Target> = targets(&s);
        let mut preview = PullPreview::new(&s, tile).unwrap();
        preview.limit = Duration::MAX;
        let mut shown = 0;
        for keep in [false, true] {
            for distance in [2.0, -1.0, -3.0, -5.0] {
                for &target in &faces {
                    let pull = Pull {
                        targets: vec![target],
                        distance,
                        keep,
                    };
                    let got = preview.run(&pull, |_, _| ()).is_some();
                    let want = build(&setup)
                        .push_pull_many(&pull.targets, distance, keep)
                        .is_ok();
                    assert_eq!(got, want, "{open_group} {pull:?}");
                    shown += u32::from(got);
                }
            }
        }
        assert!(shown > 8, "{shown}");
    }
}

#[test]
fn a_refused_distance_leaves_no_residue() {
    let setup = Setup {
        boxes: 1,
        roof: vec![],
        ground: false,
        open_group: false,
    };
    let s = build(&setup);
    let tile = *s.project().tiles.keys().next().unwrap();
    let solid = s.project().tiles[&tile].visible_object_ids()[0];
    let top = top_face(&s, solid);
    let mut preview = PullPreview::new(&s, tile).unwrap();
    preview.limit = Duration::MAX;
    let pull = |distance, keep| Pull {
        targets: vec![top],
        distance,
        keep,
    };
    let count = |doc: &Document, _: &wangungis_tools::Changed| drawn(doc, |_| true, |_| true);
    let first = preview.run(&pull(1.0, false), count).unwrap();
    // Out of the project, then a second face that does not exist.
    assert_eq!(preview.run(&pull(1e12, false), count), None);
    let mut bad = pull(1.0, false);
    bad.targets.push(Target::Solid {
        tile,
        source: SnapSource {
            object: solid,
            element: ElementRef::Face(Default::default()),
            instance: None,
        },
    });
    assert_eq!(preview.run(&bad, count), None);
    assert_eq!(preview.run(&pull(1.0, false), count).unwrap(), first);
    let through: BTreeSet<_> = preview
        .run(&pull(-1.0, false), |_, c| c.objects.clone())
        .unwrap();
    assert!(through.contains(&solid));
}

#[test]
fn past_the_time_limit_the_drag_gets_no_more_previews() {
    let setup = Setup {
        boxes: 1,
        roof: vec![],
        ground: false,
        open_group: false,
    };
    let s = build(&setup);
    let tile = *s.project().tiles.keys().next().unwrap();
    let solid = s.project().tiles[&tile].visible_object_ids()[0];
    let pull = Pull {
        targets: vec![top_face(&s, solid)],
        distance: 1.0,
        keep: false,
    };
    let mut preview = PullPreview::new(&s, tile).unwrap();
    preview.limit = Duration::ZERO;
    assert!(preview.run(&pull, |_, _| ()).is_some());
    assert!(preview.run(&pull, |_, _| ()).is_none());
}
