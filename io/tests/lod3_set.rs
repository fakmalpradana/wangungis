//! The LOD3 test set of the v0.4 plan (section 9): 50 buildings made through
//! `Scene` as a user would, each with LOD 1, 2 and 3, each in a tile of its own (an
//! edit copies its tile, so one tile for all is slow). With `WANGUNGIS_LOD_OUT=<dir>`
//! it also writes `lod3-set.city.json` and `lod3-set.gml` for the validators.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::*;
use kernel::{AttrValue, FaceId, GroupId, NodeId, ObjectId, Point3, Vec3};
use serde_json::Value;
use wangungis_io::{export_citygml_report, export_cityjson_report, validate_project};
use wangungis_scene::project::TileKey;
use wangungis_tools::tool::default_parts;
use wangungis_tools::{
    FacadeSpec, OpeningKind, OpeningSpec, Panes, Part, PartPlace, Prism, RoofKind, Scene,
};

const COUNT: usize = 50;
const SEED: u64 = 0x5eed_10d3;

/// The tile of building `n`.
fn tile(n: usize) -> TileKey {
    TileKey {
        i: (n % 10) as i32,
        j: (n / 10) as i32,
    }
}

/// splitmix64: the same set on every machine.
struct Rng(u64);

impl Rng {
    /// A multiple of 0.5 m in `lo..=hi`.
    fn half(&mut self, lo: f64, hi: f64) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        let steps = ((hi - lo) * 2.0) as u64 + 1;
        lo + (z % steps) as f64 * 0.5
    }
}

struct Footprint {
    shape: &'static str,
    outer: Vec<[f64; 2]>,
    holes: Vec<Vec<[f64; 2]>>,
    /// A point of the plan, for a column on a flat roof.
    inside: [f64; 2],
}

fn footprint(n: usize, rng: &mut Rng) -> Footprint {
    let [x, y, _] = tile(n).center();
    let (w, d) = (rng.half(12.0, 16.0), rng.half(9.0, 12.0));
    let (a, b) = ((w / 3.0).floor(), (d / 2.0).floor());
    let (shape, outline, inside): (_, Vec<[f64; 2]>, _) = match n % 6 {
        0 => ("rect", rect(0.0, 0.0, w, d), [w / 2.0, d / 2.0]),
        1 => ("rotated", rect(0.0, 0.0, w, d), [w / 2.0, d / 2.0]),
        2 => (
            "L",
            vec![
                [0.0, 0.0],
                [w, 0.0],
                [w, b],
                [2.0 * a, b],
                [2.0 * a, d],
                [0.0, d],
            ],
            [2.0, 2.0],
        ),
        3 => (
            "T",
            vec![
                [0.0, 0.0],
                [w, 0.0],
                [w, b],
                [2.0 * a, b],
                [2.0 * a, d + 2.0],
                [a, d + 2.0],
                [a, b],
                [0.0, b],
            ],
            [2.0, 2.0],
        ),
        4 => (
            "U",
            vec![
                [0.0, 0.0],
                [w, 0.0],
                [w, d],
                [2.0 * a, d],
                [2.0 * a, b],
                [a, b],
                [a, d],
                [0.0, d],
            ],
            [2.0, 2.0],
        ),
        _ => ("courtyard", rect(0.0, 0.0, w + 4.0, d + 4.0), [2.0, 2.0]),
    };
    let turn: f64 = if shape == "rotated" {
        rng.half(0.5, 2.5) * 0.3
    } else {
        0.0
    };
    let place = |p: [f64; 2]| {
        let (sin, cos) = turn.sin_cos();
        [x + p[0] * cos - p[1] * sin, y + p[0] * sin + p[1] * cos]
    };
    let holes = if shape == "courtyard" {
        let mut hole = rect(4.0, 4.0, w - 4.0, d - 4.0);
        hole.reverse();
        vec![hole]
    } else {
        Vec::new()
    };
    Footprint {
        shape,
        outer: outline.into_iter().map(place).collect(),
        holes: holes
            .into_iter()
            .map(|h| h.into_iter().map(place).collect())
            .collect(),
        inside: place(inside),
    }
}

/// The one solid of the building of `o`, or `o` while it has no group.
fn solid_of(s: &Scene, key: TileKey, group: GroupId) -> ObjectId {
    let solids = group_solids(s, key, group);
    assert_eq!(solids.len(), 1);
    solids[0]
}

/// A point `u` metres along the front wall and `z` up it, and the wall's outward
/// normal.
fn on_wall(s: &Scene, key: TileKey, o: ObjectId, u: f64, z: f64) -> (FaceId, Point3, Vec3, f64) {
    let (wall, start, along, len) = front_wall(s, key, o);
    let at = start + along * u + Vec3::new(0.0, 0.0, z);
    (wall, at, Vec3::new(along.y, -along.x, 0.0), len)
}

/// Windows and doors of a solid as the model has them: faces labelled so.
fn model_openings(s: &Scene, key: TileKey, o: ObjectId) -> (usize, usize) {
    let doc = &s.project().tiles[&key];
    let named = |name: &str| {
        doc.object(o)
            .unwrap()
            .faces()
            .keys()
            .filter(|&f| {
                doc.face_material(o, f)
                    .and_then(|m| doc.material(m))
                    .is_some_and(|m| m.name == name)
            })
            .count()
    };
    (named("wangungis:window"), named("wangungis:door"))
}

struct Built {
    id: String,
    group: GroupId,
    openings: (usize, usize),
    parts: usize,
}

/// One building: footprint, roof, a door and a window with their frame and leaf,
/// windows all round, the other parts, then LOD 2 and 1.
fn build(s: &mut Scene, n: usize, rng: &mut Rng, used: &mut BTreeSet<&'static str>) -> Built {
    let key = tile(n);
    let plan = footprint(n, rng);
    used.insert(plan.shape);
    let id = format!("b{n:02}");
    let height = if n.is_multiple_of(2) { 6.0 } else { 9.0 };
    let report = s
        .add_footprints(&[Prism {
            outer: plan.outer,
            holes: plan.holes,
            height,
            attrs: vec![
                ("class".into(), AttrValue::Text("Building".into())),
                ("id".into(), AttrValue::Text(id.clone())),
                ("height_m".into(), AttrValue::Float(height)),
            ],
        }])
        .unwrap();
    assert_eq!(report.added, 1, "{id}: {:?}", report.failed);
    let o = *s.project().tiles[&key].visible_object_ids().last().unwrap();
    let kind = [
        RoofKind::Flat,
        RoofKind::Shed,
        RoofKind::Gable,
        RoofKind::Hip,
        RoofKind::Mansard,
    ][n % 5];
    let rectangle = matches!(plan.shape, "rect" | "rotated");
    // Mansard is for rectangles only.
    let kind = if kind == RoofKind::Mansard && !rectangle {
        RoofKind::Flat
    } else {
        kind
    };
    used.insert(kind.as_str());
    let overhang =
        if rectangle && matches!(kind, RoofKind::Gable | RoofKind::Hip) && n.is_multiple_of(2) {
            0.4
        } else {
            0.0
        };
    let o = s
        .apply_roof(key, o, kind, rng.half(1.5, 2.5), overhang)
        .unwrap_or_else(|e| panic!("{id} {} {kind:?}: {e:?}", plan.shape));

    used.extend(["window_frame", "door_leaf"]);
    let parts = default_parts();
    // The door first, so that the facade leaves it its place.
    let (.., len) = front_wall(s, key, o);
    let (wall, at, ..) = on_wall(s, key, o, len / 2.0, 1.2);
    let door = s
        .add_opening(key, o, wall, at, OpeningSpec::new(OpeningKind::Door))
        .unwrap();
    s.fit_opening_parts(&door, &parts[1], false).unwrap();
    let group = s.project().tiles[&key]
        .node_parent(NodeId::Object(door.object))
        .unwrap();
    let o = solid_of(s, key, group);
    let (wall, at, ..) = on_wall(s, key, o, 1.5, 1.5);
    let window = s
        .add_opening(key, o, wall, at, OpeningSpec::new(OpeningKind::Window))
        .unwrap();
    let Part::WindowFrame {
        width,
        height: h,
        bar,
        depth,
        ..
    } = parts[0]
    else {
        panic!("a window frame first");
    };
    let frame = Part::WindowFrame {
        width,
        height: h,
        bar,
        depth,
        panes: [Panes::One, Panes::Two, Panes::Four][n % 3],
    };
    s.fit_opening_parts(&window, &frame, false).unwrap();
    let o = solid_of(s, key, group);
    let spec = FacadeSpec {
        floor_height: 3.0,
        window: OpeningSpec::new(OpeningKind::Window),
        gap: rng.half(1.0, 2.0),
        margin: rng.half(0.5, 1.0),
        door: None,
    };
    let (wall, ..) = front_wall(s, key, o);
    let facade = s.add_facade(key, o, wall, &spec, true).unwrap();
    assert!(facade.made > 0, "{id}");

    let mut count = 2;
    let mut add = |s: &mut Scene, object: ObjectId, at: Point3, outward: Vec3, part: &Part| {
        let place = PartPlace {
            tile: key,
            object: Some(object),
            at,
            outward,
        };
        s.add_part(&place, part)
            .unwrap_or_else(|e| panic!("{id} {}: {e:?}", part.as_str()));
        used.insert(part.as_str());
        count += 1;
    };
    let o = solid_of(s, key, group);
    let (.., len) = front_wall(s, key, o);
    for (part, u, z) in [
        (parts[2], len / 2.0, 3.0),
        (parts[3], len / 2.0, 2.4),
        (parts[4], 1.5, 0.85),
        (parts[5], len / 2.0, height - 0.4),
    ] {
        // A cornice is as wide as its wall.
        let part = match part {
            Part::Cornice { depth, height, .. } => Part::Cornice {
                width: len,
                depth,
                height,
            },
            other => other,
        };
        let (_, at, outward, _) = on_wall(s, key, o, u, z);
        add(s, o, at, outward, &part);
    }
    if kind == RoofKind::Flat {
        let c = key.center();
        let at = Point3::new(plan.inside[0] - c[0], plan.inside[1] - c[1], height - c[2]);
        add(s, o, at, Vec3::new(0.0, 1.0, 0.0), &parts[6]);
    }
    let openings = model_openings(s, key, o);
    assert_eq!(openings, (1 + facade.made, 1), "{id}");
    s.make_lower_lods(key, NodeId::Object(o))
        .unwrap_or_else(|e| panic!("{id} {} {kind:?}: {e:?}", plan.shape));
    Built {
        id,
        group,
        openings,
        parts: count,
    }
}

fn the_set() -> (Scene, Vec<Built>) {
    let mut s = Scene::new(project());
    let mut rng = Rng(SEED);
    let mut used = BTreeSet::new();
    let built: Vec<Built> = (0..COUNT)
        .map(|n| build(&mut s, n, &mut rng, &mut used))
        .collect();
    // Every shape, every roof, every part.
    let want = [
        "rect",
        "rotated",
        "L",
        "T",
        "U",
        "courtyard",
        "flat",
        "shed",
        "gable",
        "hip",
        "mansard",
        "window_frame",
        "door_leaf",
        "balcony",
        "canopy",
        "sill",
        "cornice",
        "column",
    ];
    assert_eq!(used, want.into_iter().collect());
    // Some are looked at from further away: the file must not care.
    for (n, b) in built.iter().enumerate() {
        if n % 3 != 0 {
            s.show_lod(tile(n), NodeId::Group(b.group), (n % 3) as u8)
                .unwrap();
        }
    }
    assert_eq!(s.project().tiles.len(), COUNT);
    (s, built)
}

/// Windows and doors among the surfaces of one geometry.
fn surfaces(g: &Value) -> (usize, usize) {
    let count = |kind: &str| {
        g["semantics"]["surfaces"]
            .as_array()
            .map_or(0, |a| a.iter().filter(|s| s["type"] == kind).count())
    };
    (count("Window"), count("Door"))
}

#[test]
fn fifty_lod3_buildings_with_three_levels_each() {
    let (s, built) = the_set();
    let (bytes, report) = export_cityjson_report(s.project(), None).unwrap();
    let (gml, gml_report) = export_citygml_report(s.project(), None).unwrap();
    assert_eq!(report, gml_report);
    let parts: usize = built.iter().map(|b| b.parts).sum();
    assert_eq!(
        (report.objects, &report.skipped_ids),
        (COUNT + parts, &vec![])
    );

    let v: Value = serde_json::from_slice(&bytes).unwrap();
    let mut types = BTreeMap::new();
    for o in v["CityObjects"].as_object().unwrap().values() {
        *types.entry(o["type"].as_str().unwrap()).or_insert(0) += 1;
    }
    assert_eq!(
        types,
        BTreeMap::from([("Building", COUNT), ("BuildingInstallation", parts)])
    );
    for b in &built {
        let o = &v["CityObjects"][&b.id];
        let geometry = o["geometry"].as_array().unwrap();
        let lods: Vec<&Value> = geometry.iter().map(|g| &g["lod"]).collect();
        assert_eq!(lods, ["1", "2", "3"], "{}", b.id);
        assert_eq!(o["children"].as_array().unwrap().len(), b.parts, "{}", b.id);
        assert_eq!(surfaces(&geometry[2]), b.openings, "{}", b.id);
        assert_eq!(surfaces(&geometry[1]), (0, 0), "{}", b.id);
        assert!(geometry[0].get("semantics").is_none(), "{}", b.id);
    }
    // The same openings in CityGML.
    let text = std::str::from_utf8(&gml).unwrap();
    let (windows, doors) = built
        .iter()
        .fold((0, 0), |(w, d), b| (w + b.openings.0, d + b.openings.1));
    assert_eq!(text.matches("<bldg:Window ").count(), windows);
    assert_eq!(text.matches("<bldg:Door ").count(), doors);
    assert_eq!(text.matches("<bldg:Building ").count(), COUNT);
    assert_eq!(text.matches("<bldg:BuildingInstallation ").count(), parts);

    // The model check finds nothing at any level (it looks at what is shown).
    let mut s = s;
    for lod in [1, 2, 3] {
        s.show_lod_all(Some(lod));
        let checked = validate_project(s.project());
        let seen = if lod == 3 { COUNT + parts } else { COUNT };
        assert_eq!(checked.checked, seen, "LOD {lod}");
        assert!(checked.problems.is_empty(), "{:?}", checked.problems);
    }

    if let Some(dir) = std::env::var_os("WANGUNGIS_LOD_OUT") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("lod3-set.city.json"), bytes).unwrap();
        std::fs::write(dir.join("lod3-set.gml"), gml).unwrap();
    }
}
