//! `Scene::add_terrain`: open surfaces through Hew's importer, one undo step
//! across tiles, refusals that leave nothing behind, and speed.

use std::time::Instant;

use kernel::{AttrTarget, AttrValue, Document, EntityRef, ObjectId};
use wangungis_scene::project::{Project, TileKey};
use wangungis_scene::{KERNEL_FRAME_BOUND_M, NS, PROJECT_BOUND_M, ProjectOrigin};
use wangungis_tools::{EditError, Scene, TerrainPatch};

const UTM49S: ProjectOrigin = ProjectOrigin {
    epsg: 32749,
    origin: [430_000.123, 9_150_000.456, 12.5],
};

fn scene() -> Scene {
    Scene::new(Project::new(Some(UTM49S)).unwrap())
}

/// A `cells` x `cells` grid, `extent` m wide, centered on the tile center,
/// two CCW triangles per cell, with some relief.
fn patch(tile: TileKey, cells: usize, extent: f64) -> TerrainPatch {
    let n = cells + 1;
    let pitch = extent / cells as f64;
    let mut positions = Vec::with_capacity(n * n);
    for j in 0..n {
        for i in 0..n {
            let (x, y) = (
                i as f64 * pitch - extent / 2.0,
                j as f64 * pitch - extent / 2.0,
            );
            positions.push([x, y, 30.0 * (x / 50.0).sin() * (y / 70.0).cos()]);
        }
    }
    let at = |i: usize, j: usize| (j * n + i) as u32;
    let mut triangles = Vec::with_capacity(2 * cells * cells);
    for j in 0..cells {
        for i in 0..cells {
            triangles.push([at(i, j), at(i + 1, j), at(i + 1, j + 1)]);
            triangles.push([at(i, j), at(i + 1, j + 1), at(i, j + 1)]);
        }
    }
    TerrainPatch {
        tile,
        positions,
        triangles,
    }
}

fn objects(p: &Project) -> Vec<(TileKey, ObjectId)> {
    p.tiles
        .iter()
        .flat_map(|(k, d)| d.visible_object_ids().into_iter().map(move |o| (*k, o)))
        .collect()
}

fn attr(doc: &Document, o: ObjectId, key: &str) -> Option<AttrValue> {
    let dict = doc
        .attr_get(&AttrTarget::Entity(EntityRef::Object(o)))
        .ok()??;
    dict.get(NS)?.get(key).cloned()
}

fn undo_depth(s: &mut Scene) -> usize {
    let mut n = 0;
    while s.can_undo() {
        s.undo().unwrap();
        n += 1;
    }
    n
}

fn two_tiles() -> Vec<TerrainPatch> {
    vec![
        patch(TileKey { i: 0, j: 0 }, 10, 400.0),
        patch(TileKey { i: 1, j: 0 }, 6, 300.0),
    ]
}

#[test]
fn two_tiles_are_one_undo_step_and_class_is_terrain() {
    let mut s = scene();
    let patches = two_tiles();
    let report = s.add_terrain(&patches).unwrap();
    assert!(report.failed.is_empty());
    assert_eq!(report.triangles, 200 + 72);
    let objs = objects(s.project());
    assert_eq!(objs.len(), 2);
    for (key, o) in &objs {
        let doc = &s.project().tiles[key];
        assert_eq!(
            attr(doc, *o, "class"),
            Some(AttrValue::Text("Terrain".into()))
        );
    }
    // An open surface: a sheet, not a solid, and not broken.
    for doc in s.project().tiles.values() {
        let h = doc.health_report(None);
        assert_eq!(h.solids, 0);
        assert_eq!(h.counts().surfaces(), 1, "{h:?}");
        assert_eq!(h.counts().needing_attention(), 0, "{h:?}");
    }
    // Exactly the triangles given, nothing merged away.
    let doc = &s.project().tiles[&TileKey::ORIGIN];
    let o = doc.visible_object_ids()[0];
    assert_eq!(doc.object(o).unwrap().faces().len(), 200);
    assert_eq!(undo_depth(&mut s), 1);
    assert!(objects(s.project()).is_empty());
    s.redo().unwrap();
    assert_eq!(objects(s.project()).len(), 2);
    assert!(!s.can_redo());
}

#[test]
fn the_surface_keeps_its_heights_and_faces_up() {
    let mut s = scene();
    s.add_terrain(&two_tiles()[..1]).unwrap();
    let doc = &s.project().tiles[&TileKey::ORIGIN];
    let o = doc.visible_object_ids()[0];
    let object = doc.object(o).unwrap();
    let (mut zlo, mut zhi) = (f64::MAX, f64::MIN);
    for (_, f) in object.faces().iter() {
        assert!(f.plane.normal().z > 0.0, "a face looks down");
        for p in object.loop_positions(f.outer_loop) {
            zlo = zlo.min(p.z);
            zhi = zhi.max(p.z);
        }
    }
    assert!(zlo < -10.0 && zhi > 10.0, "{zlo} {zhi}");
}

#[test]
fn a_refused_patch_leaves_nothing_and_the_others_go_on() {
    let mut s = scene();
    let good = patch(TileKey { i: 0, j: 0 }, 4, 100.0);
    let mut far = patch(TileKey { i: 2, j: 0 }, 4, 100.0);
    far.positions[0][0] = KERNEL_FRAME_BOUND_M + 10.0;
    let mut bad_index = patch(TileKey { i: 3, j: 0 }, 4, 100.0);
    bad_index.triangles[0][0] = 9999;
    let mut nan = patch(TileKey { i: 4, j: 0 }, 4, 100.0);
    nan.positions[3][2] = f64::NAN;
    let mut high = patch(TileKey { i: 5, j: 0 }, 4, 100.0);
    high.positions[3][2] = PROJECT_BOUND_M + 1.0;
    let empty = TerrainPatch {
        triangles: vec![],
        ..patch(TileKey { i: 6, j: 0 }, 1, 10.0)
    };
    // Collinear: Hew cannot fit a plane, the whole mesh is skipped.
    let flat = TerrainPatch {
        tile: TileKey { i: 7, j: 0 },
        positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
        triangles: vec![[0, 1, 2]],
    };
    let tiles = s.project().tiles.len();
    let report = s
        .add_terrain(&[good, far, bad_index, nan, high, empty, flat])
        .unwrap();
    assert_eq!(report.triangles, 32);
    let failed: Vec<usize> = report.failed.iter().map(|(i, _)| *i).collect();
    assert_eq!(failed, vec![1, 2, 3, 4, 5, 6]);
    assert!(matches!(report.failed[0].1, EditError::OutOfTile { .. }));
    assert_eq!(report.failed[3].1, EditError::OutOfProject);
    assert_eq!(objects(s.project()).len(), 1);
    // Tiles made for refused patches are gone.
    assert_eq!(s.project().tiles.len(), tiles);
    assert_eq!(undo_depth(&mut s), 1);
}

#[test]
fn nothing_added_means_no_undo_step_and_redo_survives() {
    let mut s = scene();
    s.add_terrain(&two_tiles()[..1]).unwrap();
    s.undo().unwrap();
    assert!(s.can_redo());
    let mut bad = patch(TileKey::ORIGIN, 2, 10.0);
    bad.triangles[0][1] = 77;
    let report = s.add_terrain(&[bad]).unwrap();
    assert_eq!(report.triangles, 0);
    assert!(!s.can_undo());
    assert!(s.can_redo());
    // Adding something clears redo.
    s.add_terrain(&two_tiles()[..1]).unwrap();
    assert!(!s.can_redo());
}

#[test]
fn a_hew_refusal_rolls_back_without_a_step() {
    let mut s = scene();
    let flat = TerrainPatch {
        tile: TileKey::ORIGIN,
        positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
        triangles: vec![[0, 1, 2]],
    };
    let report = s.add_terrain(&[flat]).unwrap();
    assert_eq!(report.triangles, 0);
    assert_eq!(report.failed.len(), 1);
    assert!(objects(s.project()).is_empty());
    assert!(!s.can_undo());
}

#[test]
fn terrain_and_footprints_undo_independently() {
    use wangungis_tools::Prism;
    let mut s = scene();
    s.add_terrain(&two_tiles()).unwrap();
    s.add_footprints(&[Prism {
        outer: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
        holes: vec![],
        height: 5.0,
        attrs: vec![],
    }])
    .unwrap();
    assert_eq!(objects(s.project()).len(), 3);
    s.undo().unwrap();
    assert_eq!(objects(s.project()).len(), 2);
    s.undo().unwrap();
    assert!(objects(s.project()).is_empty());
    s.redo().unwrap();
    s.redo().unwrap();
    assert_eq!(objects(s.project()).len(), 3);
}

#[test]
fn saved_and_reopened_terrain_is_intact() {
    let mut s = scene();
    s.add_terrain(&two_tiles()).unwrap();
    let bytes = s.project().save();
    let again = Project::open(&bytes).unwrap();
    assert_eq!(objects(&again).len(), 2);
    for (key, o) in objects(&again) {
        assert_eq!(
            attr(&again.tiles[&key], o, "class"),
            Some(AttrValue::Text("Terrain".into()))
        );
    }
}

#[test]
fn a_dem_from_io_lands_in_the_scene() {
    use wangungis_geo::Crs;
    use wangungis_io::{Dem, terrain};
    let dem = Dem {
        width: 41,
        height: 41,
        values: (0..41 * 41).map(|k| (k % 41) as f64 * 0.5).collect(),
        // 50 m pixels from x = -20 km: a 2 km square, over 3 x 3 tiles.
        transform: [
            UTM49S.origin[0] - 1_000.0,
            50.0,
            0.0,
            UTM49S.origin[1] + 1_000.0,
            0.0,
            -50.0,
        ],
        crs: None,
        crs_error: None,
    };
    let patches: Vec<TerrainPatch> = terrain(&dem, &Crs::from_epsg(32749).unwrap(), &UTM49S, 1)
        .unwrap()
        .into_iter()
        .map(|p| TerrainPatch {
            tile: p.tile,
            positions: p.positions,
            triangles: p.triangles,
        })
        .collect();
    assert_eq!(patches.len(), 9);
    let mut s = scene();
    let report = s.add_terrain(&patches).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.triangles, 2 * 40 * 40);
    assert_eq!(objects(s.project()).len(), 9);
    assert_eq!(undo_depth(&mut s), 1);
}

/// Ingest time of one tile of `triangles` triangles, in seconds.
fn time_ingest(triangles: usize) -> f64 {
    let cells = ((triangles / 2) as f64).sqrt().round() as usize;
    let p = patch(TileKey::ORIGIN, cells, 900.0);
    let mut s = scene();
    let t = Instant::now();
    let report = s.add_terrain(&[p]).unwrap();
    let secs = t.elapsed().as_secs_f64();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.triangles, 2 * cells * cells);
    eprintln!(
        "terrain ingest, one tile: {} triangles in {secs:.2} s",
        report.triangles
    );
    // What else a big surface costs: undo and redo, saving, tessellating (OBJ export).
    let t = Instant::now();
    s.undo().unwrap();
    s.redo().unwrap();
    let undo_redo = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let saved = s.project().save().len();
    let save = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let obj = wangungis_io::export(s.project(), "obj").unwrap().len();
    let tess = t.elapsed().as_secs_f64();
    eprintln!(
        "  undo+redo {undo_redo:.2} s, save {save:.2} s ({} MB), tessellate+OBJ {tess:.2} s ({} MB)",
        saved >> 20,
        obj >> 20
    );
    secs
}

#[test]
fn a_busy_tile_is_fast_enough() {
    let (n, limit) = if cfg!(debug_assertions) {
        (2_000, 120.0)
    } else {
        (50_000, 30.0)
    };
    assert!(time_ingest(n) <= limit);
}

/// `cargo test --release -p wangungis-tools --test terrain -- --ignored --nocapture`
#[test]
#[ignore]
fn ingest_timing_sweep() {
    for n in [50_000, 100_000, 200_000, 400_000] {
        time_ingest(n);
    }
}

#[test]
fn two_fans_touching_at_one_vertex_are_accepted() {
    // Cells (0,0) and (1,1) of a 2 x 2 grid, as a DEM with nodata around
    // them gives: they meet in the middle vertex only.
    let p = |x: f64, y: f64| [x, y, 1.0];
    let patch = TerrainPatch {
        tile: TileKey::ORIGIN,
        positions: vec![
            p(0.0, 0.0),
            p(10.0, 0.0),
            p(10.0, 10.0),
            p(0.0, 10.0),
            p(20.0, 10.0),
            p(20.0, 20.0),
            p(10.0, 20.0),
        ],
        triangles: vec![[0, 1, 2], [0, 2, 3], [2, 4, 5], [2, 5, 6]],
    };
    let mut s = scene();
    let report = s.add_terrain(&[patch]).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.triangles, 4);
}
