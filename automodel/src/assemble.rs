//! Every kept building's highest level in one project, with its CityJSON and a
//! summary.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kernel::{InsertOptions, Transform};
use serde::Serialize;
use wangungis_io::cityjson::{export_cityjson_report, validate_project};
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::Project;
use wangungis_tools::Scene;

use crate::model::failed;
use crate::{Building, LevelReport, ProjectInfo, Result, building_dir, read_json, write_json};

/// Storey of the gross floor area estimate.
const STOREY_M: f64 = 3.2;

/// `<out>.summary.json`.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Summary {
    /// Buildings in the project.
    pub count: usize,
    pub dropped: usize,
    /// Kept buildings with no level made yet: not in the project.
    pub unmodelled: Vec<u32>,
    pub footprint_area: f64,
    /// Footprint area times storeys of 3.2 m, an estimate.
    pub gross_floor_area: f64,
    /// Faces of LOD 1, 2 and 3, summed over the buildings.
    pub faces: [usize; 3],
    pub windows: usize,
    pub doors: usize,
    pub parts: usize,
    /// Seconds spent making LOD 1, 2 and 3, summed and per building made.
    pub seconds: [f64; 3],
    pub mean_seconds: [f64; 3],
    pub roofs: BTreeMap<String, usize>,
    /// 50th and 90th percentile over the buildings of the median distance of
    /// the roof points to the model's roof.
    pub roof_median_p50: Option<f64>,
    pub roof_median_p90: Option<f64>,
    pub flags: BTreeMap<String, usize>,
    /// Buildings whose level has model check codes.
    pub with_problems: Vec<u32>,
    /// Solids the CityJSON export left out.
    pub cityjson_skipped: usize,
    /// Codes of the saved project after reopening it.
    pub problems: Vec<u16>,
    /// Bytes of the written files by name.
    pub files: BTreeMap<String, u64>,
}

fn with_suffix(out: &Path, suffix: &str) -> PathBuf {
    let mut name = out.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// The report of one level, if it was made.
pub fn report(work: &Path, id: u32, lod: u8) -> Result<Option<LevelReport>> {
    let path = building_dir(work, id).join(format!("lod{lod}.json"));
    path.exists().then(|| read_json(&path)).transpose()
}

/// Puts the buildings of `work` together and writes `<out>.hew`,
/// `<out>.hew.pointcloud.json`, `<out>.city.json` and `<out>.summary.json`.
pub fn assemble(work: &Path, out: &Path) -> Result<Summary> {
    let info: ProjectInfo = read_json(&work.join("project.json"))?;
    let origin = ProjectOrigin {
        epsg: info.epsg,
        origin: info.origin,
    };
    let mut all = Project::new(Some(origin)).map_err(failed)?;
    let mut sum = Summary::default();
    let mut medians = Vec::new();
    let mut made = [0usize; 3];
    for &id in &info.buildings {
        let dir = building_dir(work, id);
        let b: Building = read_json(&dir.join("building.json"))?;
        if b.dropped.is_some() {
            sum.dropped += 1;
            continue;
        }
        let reports: Vec<Option<LevelReport>> = (1..=3)
            .map(|lod| report(work, id, lod))
            .collect::<Result<_>>()?;
        let Some(file) = (1..=3)
            .rev()
            .map(|lod| dir.join(format!("lod{lod}.hew")))
            .find(|f| f.exists())
        else {
            sum.unmodelled.push(id);
            continue;
        };
        let part = Project::open(&std::fs::read(&file)?)
            .map_err(|e| format!("{}: {e:?}", file.display()))?;
        for (&key, doc) in &part.tiles {
            if doc.top_level_nodes().is_empty() {
                continue;
            }
            all.tile_mut(key)
                .map_err(failed)?
                .insert_document(
                    &doc.session_closed(),
                    &InsertOptions {
                        pose: Transform::IDENTITY,
                        provenance: None,
                    },
                )
                .map_err(|e| format!("building {id}: {e}"))?;
        }
        sum.count += 1;
        sum.footprint_area += b.area;
        for (k, r) in reports.iter().enumerate() {
            let Some(r) = r else { continue };
            sum.faces[k] += r.faces;
            sum.seconds[k] += r.seconds;
            made[k] += 1;
        }
        // The highest level made, also one that found no opening.
        let Some(r) = reports.iter().flatten().last() else {
            continue;
        };
        let floors = (r.height / STOREY_M).round().max(1.0);
        sum.gross_floor_area += b.area * floors;
        sum.windows += r.windows;
        sum.doors += r.doors;
        sum.parts += r.parts;
        if let Some(roof) = &r.roof {
            *sum.roofs.entry(roof.clone()).or_default() += 1;
        }
        medians.extend(r.median);
        for f in &r.flags {
            *sum.flags.entry(f.clone()).or_default() += 1;
        }
        if !r.problems.is_empty() {
            sum.with_problems.push(id);
        }
    }
    if sum.count == 0 {
        return Err("no building has a level yet: run `lod` first".into());
    }
    sum.mean_seconds = std::array::from_fn(|k| sum.seconds[k] / made[k].max(1) as f64);
    medians.sort_by(f64::total_cmp);
    let at = |share: f64| {
        let n = medians.len().checked_sub(1)?;
        Some(medians[(share * n as f64).round() as usize])
    };
    (sum.roof_median_p50, sum.roof_median_p90) = (at(0.5), at(0.9));

    // Insertion shows every level of a group: show the highest only.
    let mut s = Scene::new(all);
    s.show_lod_all(None);
    let hew = with_suffix(out, ".hew");
    std::fs::write(&hew, s.project().save()).map_err(|e| format!("{}: {e}", hew.display()))?;
    let saved = Project::open(&std::fs::read(&hew)?).map_err(failed)?;
    let mut codes: Vec<u16> = validate_project(&saved)
        .problems
        .iter()
        .flat_map(|p| p.issues.iter().map(|i| i.code))
        .collect();
    codes.sort_unstable();
    codes.dedup();
    sum.problems = codes;

    let (city, cityjson) = export_cityjson_report(&saved, None).map_err(failed)?;
    sum.cityjson_skipped = cityjson.skipped;
    let city_path = with_suffix(out, ".city.json");
    std::fs::write(&city_path, city)?;

    let cloud = serde_json::json!({
        "frame": info.origin,
        "clouds": [{"path": info.las, "visible": true, "point_size": 3.0, "offset": [0.0, 0.0, 0.0],
            "hidden_classes": [], "color_mode": "File"}],
        "point_size": 3.0, "draw_budget": 2_000_000, "snap": true,
        "slice": null, "slice_on": false
    });
    let cloud_path = with_suffix(out, ".hew.pointcloud.json");
    write_json(&cloud_path, &cloud)?;

    for path in [&hew, &cloud_path, &city_path] {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        sum.files
            .insert(name.into_owned(), std::fs::metadata(path)?.len());
    }
    write_json(&with_suffix(out, ".summary.json"), &sum)?;
    Ok(sum)
}
