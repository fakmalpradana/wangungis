//! Buildings in LOD 1, 2 and 3 from a classified point cloud, without the app's
//! window: `segment` finds the buildings, `model` makes each level of one building,
//! `assemble` puts them into one project. See `SPEC.md`.
//!
//! The work folder holds one folder per building, so several processes can work on
//! different buildings at the same time:
//! `<work>/project.json`, `<work>/raster.bin`, `<work>/b/<id>/building.json`,
//! `points.bin`, `lod1.hew`, `lod1.json`, and the same for 2 and 3.

pub mod assemble;
pub mod footprints;
pub mod licence;
pub mod model;
pub mod segment;
pub mod shape;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

/// A class 6 point near a building, project-local meters. 16 bytes on disk.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pt {
    pub p: [f32; 3],
    pub rgb: [u8; 3],
}

/// `<work>/project.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectInfo {
    /// Absolute path of the cloud.
    pub las: PathBuf,
    pub epsg: u32,
    /// World position of project-local zero.
    pub origin: [f64; 3],
    /// Ids in the order found.
    pub buildings: Vec<u32>,
    /// Class 6 points in the cloud, and those within a kept building.
    pub points: u64,
    pub covered: u64,
    pub seconds: f64,
    /// Footprint mode: the file the outlines came from, absolute.
    #[serde(default)]
    pub footprints: Option<PathBuf>,
    /// Footprint mode: footprints that were not modelled, in id order.
    #[serde(default)]
    pub skipped: Vec<Skipped>,
    /// Footprint mode: features of the file that could not be used at all.
    #[serde(default)]
    pub unusable: usize,
}

/// A footprint without enough building points.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Skipped {
    pub id: u32,
    /// "no points" or "few points".
    pub reason: String,
    /// Class 6 points inside it.
    pub points: u64,
    /// Share of its 0.5 m cells that hold one.
    pub cover: f64,
    pub area: f64,
    pub ground: f64,
    pub outer: Vec<[f64; 2]>,
    pub holes: Vec<Vec<[f64; 2]>>,
    pub fields: BTreeMap<String, serde_json::Value>,
}

/// What a footprint was made as.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    /// A rectangle.
    Rect,
    /// Right angles only, in one direction.
    Ortho,
    /// Any simplified outline (curved and skew buildings).
    Free,
}

/// One side of the outer ring: from `outer[i]` to the next point.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Side {
    /// Share of the side with no other building within 1.5 m outside.
    pub open: f32,
    /// Share of road or ground cells in the 6 m outside.
    pub street: f32,
}

/// `<work>/b/<id>/building.json`: what segmentation found, and what a reviewer changed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Building {
    pub id: u32,
    pub shape: Shape,
    /// Counter-clockwise, project-local meters, first point not repeated.
    pub outer: Vec<[f64; 2]>,
    /// Courtyards, clockwise.
    pub holes: Vec<Vec<[f64; 2]>>,
    pub sides: Vec<Side>,
    /// Lowest ground beside the building.
    pub ground: f64,
    /// Median and 95th percentile of the roof points' heights (z, not above ground).
    pub roof_mid: f64,
    pub roof_top: f64,
    pub area: f64,
    /// Overlap of the outline with the building's cells (intersection over union).
    /// Of a footprint: the share of its 0.5 m cells that hold a class 6 point.
    pub iou: f64,
    /// Roof points inside the outline per square meter.
    pub density: f64,
    /// Why it is left out, if it is.
    pub dropped: Option<String>,
    /// The outline is a footprint from a file, used exactly as it is.
    #[serde(default)]
    pub footprint: bool,
    /// The attributes of that footprint.
    #[serde(default)]
    pub fields: BTreeMap<String, serde_json::Value>,
}

/// Refuses to drop or reshape a footprint building.
pub fn check_editable(b: &Building) -> Result<()> {
    if b.footprint {
        return Err(format!(
            "building {} comes from a footprint: a footprint with building points is always \
             modelled and keeps its outline",
            b.id
        )
        .into());
    }
    Ok(())
}

/// `<work>/b/<id>/lod<n>.json`: how one level came out.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LevelReport {
    pub id: u32,
    pub lod: u8,
    pub seconds: f64,
    pub area: f64,
    /// Height of the highest point over the ground.
    pub height: f64,
    pub faces: usize,
    /// LOD 2 and 3: the roof kind, and the fit's numbers in meters.
    pub roof: Option<String>,
    pub rmse: Option<f64>,
    /// Median distance of the roof points to the model's roof.
    pub median: Option<f64>,
    /// LOD 2 and 3: parts of the roof (1 for one roof over the outline), and the
    /// 90th percentile of the same distances as `median`.
    #[serde(default)]
    pub roof_parts: usize,
    #[serde(default)]
    pub p90: Option<f64>,
    pub windows: usize,
    pub doors: usize,
    pub parts: usize,
    /// Walls whose color came from points on them, of all walls.
    pub wall_colors: [usize; 2],
    /// Codes of the model check, empty if it is clean.
    pub problems: Vec<u16>,
    /// Short words a reviewer should look at: see `SPEC.md`.
    pub flags: Vec<String>,
}

pub fn building_dir(work: &Path, id: u32) -> PathBuf {
    work.join("b").join(id.to_string())
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?)
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    std::fs::write(path, serde_json::to_vec_pretty(value)?)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(())
}

pub fn read_points(work: &Path, id: u32) -> Result<Vec<Pt>> {
    let bytes = std::fs::read(building_dir(work, id).join("points.bin"))?;
    if bytes.len() % 16 != 0 {
        return Err("points.bin is cut short".into());
    }
    let f = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    Ok(bytes
        .chunks_exact(16)
        .map(|b| Pt {
            p: [f(&b[0..4]), f(&b[4..8]), f(&b[8..12])],
            rgb: [b[12], b[13], b[14]],
        })
        .collect())
}

pub fn write_points(work: &Path, id: u32, points: &[Pt]) -> Result<()> {
    let mut out = Vec::with_capacity(points.len() * 16);
    for q in points {
        for v in q.p {
            out.extend(v.to_le_bytes());
        }
        out.extend(q.rgb);
        out.push(0);
    }
    std::fs::write(building_dir(work, id).join("points.bin"), out)?;
    Ok(())
}
