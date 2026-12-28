//! One building in LOD 1, 2 and 3, each in a project of its own.
//!
//! LOD 1 is a prism, LOD 2 a roof fitted to the points, LOD 3 windows, doors,
//! frames and door leaves. The openings are assumed: points hardly reach walls.
//! Colors come from the points.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Instant;

use kernel::{
    AttrTarget, AttrValue, Document, EntityRef, FaceId, Material, NodeId, ObjectId, Point3, Rgba8,
    Transform, Vec3,
};
use wangungis_io::cityjson::validate_project;
use wangungis_lod::semantics::{ROOF_BUILD_MIN_Z, ROOF_MIN_Z};
use wangungis_lod::{
    Leaf, MIN_SIDE_M, Panes, Part, RECT_TOL_M, RoofFit, RoofKind, Surface, near_rectangle,
    newell_normal, rectangle_of, roof_solid_polygon_turned,
};
use wangungis_scene::project::{Project, TileKey};
use wangungis_scene::{NS, ProjectOrigin};
use wangungis_tools::{
    EditError, FacadeSpec, OpeningKind, OpeningRef, OpeningSpec, Prism, ROOF_PARTS, Scene,
};

use crate::{
    Building, LevelReport, ProjectInfo, Pt, Result, building_dir, read_json, read_points,
    write_json,
};

/// Lowest prism: under this a footprint is not a building.
const MIN_HEIGHT_M: f64 = 2.0;
/// Cell of the local roof top, and how far under it a point is a wall point.
const TOP_CELL_M: f64 = 0.5;
const WALL_DROP_M: f64 = 0.7;
/// Median distance of the roof points over which a roof is flagged: about the
/// noise of the cloud plus a tile or a parapet.
const ROOF_POOR_M: f64 = 0.25;
/// How much nearer the points another kind must be to replace the usual fit, and
/// the kinds tried. A mansard is left to the usual fit, which knows its limits.
const ROOF_GAIN_M: f64 = 0.05;
const RETRY_KINDS: [RoofKind; 4] = [
    RoofKind::Flat,
    RoofKind::Shed,
    RoofKind::Gable,
    RoofKind::Hip,
];
/// A point colors a roof face when this close to its plane.
const ROOF_COLOR_M: f64 = 0.5;
/// A point colors a wall when this close to it in plan, and this far over the
/// ground and under the eave (to miss the ground and the roof edge).
const WALL_REACH_M: f64 = 0.5;
const WALL_INSET_M: f64 = 0.3;
/// Fewest points to color one wall of its own.
const WALL_POINTS: usize = 15;
/// Color where no point says: a light neutral grey.
const GREY: [u8; 3] = [200, 196, 190];
const FRAME_COLOR: [u8; 3] = [238, 238, 232];
const LEAF_COLOR: [u8; 3] = [96, 66, 44];
/// Largest distance of a wall face from its outline side: the roof builder
/// moves near rectangles by up to 1 cm, and LOD files round to less.
const ON_WALL_M: f64 = 0.05;
/// A wall corner higher than this over the ground is a top corner: base corners
/// lie on the ground, and no roof builder makes a wall under [`MIN_SIDE_M`].
const ABOVE_BASE_M: f64 = MIN_SIDE_M / 2.0;
/// A roof of several parts may cover this share fewer points than one roof and
/// still be compared with it by the median.
const COVER_SLACK: f64 = 0.01;
/// A side with at least this share open may get openings.
const OPEN_SHARE: f32 = 0.6;
/// The same for a footprint: neighbours touch exactly, so no part of the side
/// may have one.
const FOOTPRINT_OPEN_SHARE: f32 = 1.0;
/// A footprint with less of it covered by points is flagged "partial".
const PARTIAL_COVER: f64 = 0.5;
/// A fitted roof of a footprint whose eave is nearer the ground than this gives
/// way to a flat one, m.
const LEAST_EAVE_M: f64 = 1.0;
/// Squaring a near rectangle may move a footprint's corner by this much, m:
/// coordinates rounded to 1 mm are that far from a true rectangle.
const SQUARED_M: f64 = 5e-4;
/// A footprint's door starts this far over the ground, m: one that starts on it
/// cuts a notch into the ground outline.
const DOOR_STEP_M: f64 = 0.02;
/// val3dity's limit on how far the triangles of one face may be turned, degrees.
const SLIVER_DEG: f64 = 20.0;
/// A triangle lower than this many 0.1 mm grid steps turns that far by rounding
/// alone, and the city's rounding is not this building's: it counts as turned.
const SLIVER_UNITS: f64 = 10.0;

fn open_share(b: &Building) -> f32 {
    if b.footprint {
        FOOTPRINT_OPEN_SHARE
    } else {
        OPEN_SHARE
    }
}
/// Most windows of a building; over it the gap grows, then walls are left plain.
const MAX_WINDOWS: usize = 60;
const GAP_GROWTH: f64 = 1.5;

/// An error of a crate whose errors are not `std::error::Error`.
pub(crate) fn failed(e: impl std::fmt::Debug) -> crate::Error {
    format!("{e:?}").into()
}

/// What a reviewer may override.
#[derive(Debug, Clone, Default)]
pub struct Options {
    pub roof: Option<RoofKind>,
    /// One roof over the whole outline, never several parts.
    pub one_part: bool,
    pub floor_height: Option<f64>,
    pub style: Option<Style>,
    /// Outline side (from `outer[i]`) that gets the door.
    pub door_side: Option<usize>,
}

/// Facade template of LOD 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    House,
    Shophouse,
    Office,
    Hall,
}

impl Style {
    pub fn parse(name: &str) -> Option<Style> {
        match name {
            "house" => Some(Style::House),
            "shophouse" => Some(Style::Shophouse),
            "office" => Some(Style::Office),
            "hall" => Some(Style::Hall),
            _ => None,
        }
    }

    fn sizes(self) -> Sizes {
        let s = |floor, window: (f64, f64, f64), gap, margin, door: (f64, f64)| Sizes {
            floor,
            window,
            gap,
            margin,
            door,
        };
        match self {
            Style::House => s(3.2, (1.2, 1.2, 0.9), 1.6, 0.8, (1.0, 2.1)),
            Style::Shophouse => s(3.6, (1.4, 1.6, 0.8), 0.8, 0.5, (2.4, 2.6)),
            Style::Office => s(3.8, (1.6, 1.6, 0.9), 0.8, 0.6, (1.8, 2.4)),
            Style::Hall => s(7.0, (2.0, 1.0, 2.5), 3.0, 1.5, (3.0, 3.5)),
        }
    }
}

/// Typical floor height, window (width, height, sill), and door (width, height).
#[derive(Clone, Copy)]
struct Sizes {
    floor: f64,
    window: (f64, f64, f64),
    gap: f64,
    margin: f64,
    door: (f64, f64),
}

/// Makes LOD `lod` of building `id` and writes `lod<n>.hew` and `lod<n>.json`.
pub fn level(work: &Path, id: u32, lod: u8, options: &Options) -> Result<LevelReport> {
    let start = Instant::now();
    let info: ProjectInfo = read_json(&work.join("project.json"))?;
    let dir = building_dir(work, id);
    let b: Building = read_json(&dir.join("building.json"))?;
    check(&b)?;
    if lod == 3 {
        check_options(&b, options)?;
    }
    let points = read_points(work, id)?;
    let mut report = match lod {
        1 => level1(&info, &b, &points)?,
        2 => level2(&info, &b, &points, options)?,
        3 => {
            let base = dir.join("lod2.json");
            if options.roof.is_some()
                || options.one_part
                || !base.exists()
                || !dir.join("lod2.hew").exists()
            {
                level(work, id, 2, options)?;
            }
            level3(
                &b,
                &points,
                &dir.join("lod2.hew"),
                read_json(&base)?,
                options,
            )?
        }
        _ => return Err("lod must be 1, 2 or 3".into()),
    };
    report.report.id = id;
    report.report.lod = lod;
    report.report.area = b.area;
    if b.footprint {
        for (flag, set) in [
            ("low", b.roof_mid - b.ground < MIN_HEIGHT_M),
            ("partial", b.iou < PARTIAL_COVER),
        ] {
            if set && !report.report.flags.iter().any(|f| f == flag) {
                report.report.flags.push(flag.into());
            }
        }
    }
    let file = dir.join(format!("lod{lod}.hew"));
    match report.hew.take() {
        Some(bytes) => std::fs::write(&file, bytes)?,
        // A level that could not be made must not leave an older one behind.
        None => remove(&file)?,
    }
    // LOD 3 is made from LOD 2.
    if lod == 2 {
        remove(&dir.join("lod3.hew"))?;
        remove(&dir.join("lod3.json"))?;
    }
    let mut report = report.report;
    report.seconds = start.elapsed().as_secs_f64();
    write_json(&dir.join(format!("lod{lod}.json")), &report)?;
    Ok(report)
}

fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

struct Made {
    report: LevelReport,
    hew: Option<Vec<u8>>,
}

fn check(b: &Building) -> Result<()> {
    let finite = [b.ground, b.roof_mid, b.area].iter().all(|v| v.is_finite())
        && b.outer
            .iter()
            .chain(b.holes.iter().flatten())
            .flatten()
            .all(|v| v.is_finite());
    if !finite || b.outer.len() < 3 || b.sides.len() != b.outer.len() {
        return Err("building.json: bad outline, sides or heights".into());
    }
    Ok(())
}

/// Refuses what LOD 3 cannot do, before it remakes LOD 2.
fn check_options(b: &Building, options: &Options) -> Result<()> {
    if let Some(i) = options.door_side
        && i >= b.outer.len()
    {
        return Err(format!("door side {i}: the outline has {} sides", b.outer.len()).into());
    }
    if let Some(i) = options.door_side
        && b.footprint
        && b.sides[i].open < FOOTPRINT_OPEN_SHARE
    {
        return Err(shut_side(i));
    }
    if options
        .floor_height
        .is_some_and(|h| !(h >= 2.0 && h.is_finite()))
    {
        return Err("floor height must be at least 2 m".into());
    }
    Ok(())
}

/// A footprint gets no door facing a neighbour, asked for or not.
fn shut_side(i: usize) -> crate::Error {
    format!("door side {i}: another footprint is in front of it").into()
}

/// The prism of `b` in a new project, and where it is.
fn block(info: &ProjectInfo, b: &Building) -> Result<(Scene, TileKey, ObjectId)> {
    let origin = ProjectOrigin {
        epsg: info.epsg,
        origin: info.origin,
    };
    let mut s = Scene::new(Project::new(Some(origin)).map_err(failed)?);
    let text = |k: &str, v: String| (k.to_string(), AttrValue::Text(v));
    let cloud = info.las.file_stem().unwrap_or_default().to_string_lossy();
    let source = if b.footprint {
        "footprint"
    } else {
        "point cloud"
    };
    let mut attrs = vec![
        text("class", "Building".into()),
        text("id", format!("b{}", b.id)),
        text("attr.ref", format!("{cloud}-{}", b.id)),
        text("attr.source", source.into()),
    ];
    // Our two above win over fields of the same name.
    for (name, value) in &b.fields {
        let value = match value {
            serde_json::Value::String(v) => AttrValue::Text(v.clone()),
            serde_json::Value::Bool(v) => AttrValue::Bool(*v),
            serde_json::Value::Number(v) => match (v.as_i64(), v.as_f64()) {
                (Some(v), _) => AttrValue::Int(v),
                (None, Some(v)) => AttrValue::Float(v),
                (None, None) => continue,
            },
            _ => continue,
        };
        if name != "ref" && name != "source" {
            attrs.push((format!("attr.{name}"), value));
        }
    }
    let report = s
        .add_footprints(&[Prism {
            outer: b.outer.clone(),
            holes: b.holes.clone(),
            height: (b.roof_mid - b.ground).max(MIN_HEIGHT_M),
            attrs,
        }])
        .map_err(failed)?;
    if let Some((_, e)) = report.failed.first() {
        return Err(format!("outline refused: {e}").into());
    }
    let (tile, object) = solid(&s)?;
    s.transform_nodes(
        tile,
        &[NodeId::Object(object)],
        &Transform::translation(Vec3::new(0.0, 0.0, b.ground)),
    )
    .map_err(failed)?;
    let (tile, object) = solid(&s)?;
    Ok((s, tile, object))
}

/// The one solid the model shows. Not `visible_object_ids`: that also lists the
/// solids of component definitions (frames and leaves).
fn solid(s: &Scene) -> Result<(TileKey, ObjectId)> {
    let mut all = s.project().tiles.iter().flat_map(|(&k, d)| {
        solids(d)
            .into_iter()
            .filter(|&o| !d.node_user_hidden(NodeId::Object(o)))
            .map(move |o| (k, o))
    });
    match (all.next(), all.next()) {
        (Some(one), None) => Ok(one),
        _ => Err("expected one solid in the building file".into()),
    }
}

/// A face of a solid, project-local.
struct Face {
    id: FaceId,
    /// Outer ring, then holes.
    rings: Vec<Vec<[f64; 3]>>,
    normal: [f64; 3],
    label: Option<Surface>,
}

impl Face {
    /// A roof face of the model: not a recess side or an opening.
    fn is_roof(&self) -> bool {
        self.label.is_none() && self.normal[2] >= ROOF_MIN_Z
    }

    fn plan(&self) -> Vec<Vec<[f64; 2]>> {
        self.rings
            .iter()
            .map(|r| r.iter().map(|p| [p[0], p[1]]).collect())
            .collect()
    }

    /// Height of its plane over (x, y). Only for faces that are not upright.
    fn z(&self, p: [f64; 2]) -> f64 {
        let (a, n) = (self.rings[0][0], self.normal);
        a[2] - (n[0] * (p[0] - a[0]) + n[1] * (p[1] - a[1])) / n[2]
    }

    fn points(&self) -> impl Iterator<Item = &[f64; 3]> {
        self.rings[0].iter()
    }
}

fn faces(doc: &Document, object: ObjectId, c: [f64; 3]) -> Result<Vec<Face>> {
    let o = doc.object(object).ok_or("solid is gone")?;
    Ok(o.faces()
        .iter()
        .map(|(id, f)| {
            let ring = |l| {
                o.loop_positions(l)
                    .map(|p: Point3| [p.x + c[0], p.y + c[1], p.z + c[2]])
                    .collect::<Vec<_>>()
            };
            let n = f.plane.normal();
            let label = doc
                .face_material(object, id)
                .and_then(|m| doc.material(m))
                .and_then(|m| Surface::from_label(&m.name));
            Face {
                id,
                rings: std::iter::once(f.outer_loop)
                    .chain(f.inner_loops.iter().copied())
                    .map(ring)
                    .collect(),
                normal: [n.x, n.y, n.z],
                label,
            }
        })
        .collect())
}

fn faces_of(s: &Scene, tile: TileKey, object: ObjectId) -> Result<Vec<Face>> {
    let doc = s.project().tiles.get(&tile).ok_or("tile is gone")?;
    faces(doc, object, tile.center())
}

/// Even-odd over all rings.
fn inside(rings: &[Vec<[f64; 2]>], p: [f64; 2]) -> bool {
    let mut odd = false;
    for r in rings {
        for k in 0..r.len() {
            let (a, b) = (r[k], r[(k + 1) % r.len()]);
            if (a[1] > p[1]) != (b[1] > p[1])
                && a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) > p[0]
            {
                odd = !odd;
            }
        }
    }
    odd
}

fn segment_distance(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let len2 = d[0] * d[0] + d[1] * d[1];
    let t = if len2 > 0.0 {
        (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p[0] - a[0] - t * d[0]).hypot(p[1] - a[1] - t * d[1])
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    let mid = v.len() / 2;
    Some(*v.select_nth_unstable_by(mid, f64::total_cmp).1)
}

/// The points over the outline that are on the roof: wall points lie well under
/// the highest point of their cell.
fn roof_points(b: &Building, points: &[Pt]) -> Vec<[f64; 3]> {
    let rings: Vec<Vec<[f64; 2]>> = std::iter::once(b.outer.clone())
        .chain(b.holes.clone())
        .collect();
    let inner: Vec<[f64; 3]> = points
        .iter()
        .map(|q| q.p.map(f64::from))
        .filter(|p| p.iter().all(|v| v.is_finite()) && inside(&rings, [p[0], p[1]]))
        .collect();
    let cell = |p: &[f64; 3]| {
        (
            (p[0] / TOP_CELL_M).floor() as i64,
            (p[1] / TOP_CELL_M).floor() as i64,
        )
    };
    let mut top = std::collections::HashMap::new();
    for p in &inner {
        let t = top.entry(cell(p)).or_insert(p[2]);
        *t = f64::max(*t, p[2]);
    }
    inner
        .into_iter()
        .filter(|p| p[2] >= top[&cell(p)] - WALL_DROP_M)
        .collect()
}

/// Distance of each point to the model's roof over it (points over no roof face
/// are left out).
fn distances(faces: &[Face], points: &[[f64; 3]]) -> Vec<f64> {
    let roof: Vec<(&Face, Vec<Vec<[f64; 2]>>)> = faces
        .iter()
        .filter(|f| f.is_roof())
        .map(|f| (f, f.plan()))
        .collect();
    points
        .iter()
        .filter_map(|p| {
            let q = [p[0], p[1]];
            let (f, _) = roof.iter().find(|(_, plan)| inside(plan, q))?;
            Some((p[2] - f.z(q)).abs())
        })
        .collect()
}

type RoofFace = (Vec<Vec<[f64; 2]>>, [f64; 3], [f64; 3]);

/// A roof of a kind a reviewer asked for, which [`wangungis_lod::fit_roof`] has
/// no way to be told: build it with a ridge of 1 m, take each point's share of
/// the rise from it, and fit eave and ridge to the heights (least squares with
/// outliers cut). The turn with the smallest median residual wins.
fn forced_fit(
    rings: &[Vec<[f64; 2]>],
    base: f64,
    kind: RoofKind,
    points: &[[f64; 3]],
) -> Option<RoofFit> {
    let turns = match kind {
        RoofKind::Shed => 4,
        RoofKind::Gable => 2,
        _ => 1,
    };
    (0..turns)
        .filter_map(|turn| {
            let (solid, ridge) = [1.0, 0.1, 0.04, 0.01].into_iter().find_map(|h| {
                roof_solid_polygon_turned(rings, -1.0, 0.0, kind, h, 0.0, turn)
                    .ok()
                    .map(|s| (s, h))
            })?;
            // Plan rings, a corner and the normal of every roof face.
            let roof: Vec<RoofFace> = solid
                .faces
                .iter()
                .zip(&solid.face_holes)
                .filter_map(|(f, holes)| {
                    let ring: Vec<[f64; 3]> = f.iter().map(|&i| solid.positions[i]).collect();
                    let n = newell_normal(&ring);
                    let len = n[0].hypot(n[1]).hypot(n[2]);
                    let plan = std::iter::once(f)
                        .chain(holes)
                        .map(|l| {
                            l.iter()
                                .map(|&i| [solid.positions[i][0], solid.positions[i][1]])
                                .collect()
                        })
                        .collect();
                    (n[2] / len >= ROOF_BUILD_MIN_Z).then_some((plan, ring[0], n))
                })
                .collect();
            let data: Vec<(f64, f64)> = points
                .iter()
                .filter_map(|p| {
                    let q = [p[0], p[1]];
                    let (_, a, n) = roof.iter().find(|(plan, ..)| inside(plan, q))?;
                    let t = if kind == RoofKind::Flat {
                        0.0
                    } else {
                        let z = a[2] - (n[0] * (q[0] - a[0]) + n[1] * (q[1] - a[1])) / n[2];
                        (z / ridge).clamp(0.0, 1.0)
                    };
                    Some((t, p[2]))
                })
                .collect();
            if data.len() < wangungis_lod::MIN_POINTS {
                return None;
            }
            let (eave, rise, spread, rmse) = line(&data, kind == RoofKind::Flat, base)?;
            Some(RoofFit {
                kind,
                eave_z: eave,
                ridge_h: rise,
                turn,
                rmse,
                median: spread,
                points: data.len(),
                coverage: 1.0,
            })
        })
        .min_by(|a, b| a.median.total_cmp(&b.median))
}

/// `z = eave + rise * t`: least squares, three times dropping what lies more
/// than 2.5 median residuals off. Returns eave, rise, median and rmse.
fn line(data: &[(f64, f64)], flat: bool, base: f64) -> Option<(f64, f64, f64, f64)> {
    // The roof builder's shortest wall and rise, with room for rounding.
    const MIN_RISE_M: f64 = 0.02;
    let mut kept = data.to_vec();
    let mut fit = (0.0, 0.0);
    for _ in 0..4 {
        let n = kept.len() as f64;
        let (tm, zm) = kept
            .iter()
            .fold((0.0, 0.0), |(a, b), d| (a + d.0 / n, b + d.1 / n));
        let var: f64 = kept.iter().map(|d| (d.0 - tm).powi(2)).sum();
        let rise = if flat {
            0.0
        } else if var > 1e-9 {
            (kept.iter().map(|d| (d.0 - tm) * (d.1 - zm)).sum::<f64>() / var).max(MIN_RISE_M)
        } else {
            MIN_RISE_M
        };
        fit = ((zm - rise * tm).max(base + MIN_RISE_M), rise);
        let res = |d: &(f64, f64)| (d.1 - fit.0 - fit.1 * d.0).abs();
        let cut = (2.5 * median(data.iter().map(res).collect())?).max(0.1);
        kept = data.iter().filter(|d| res(d) <= cut).copied().collect();
        if kept.is_empty() {
            return None;
        }
    }
    let res: Vec<f64> = data
        .iter()
        .map(|d| (d.1 - fit.0 - fit.1 * d.0).abs())
        .collect();
    let rmse = (res.iter().map(|r| r * r).sum::<f64>() / res.len() as f64).sqrt();
    Some((fit.0, fit.1, median(res)?, rmse))
}

fn level1(info: &ProjectInfo, b: &Building, points: &[Pt]) -> Result<Made> {
    let (s, ..) = block(info, b)?;
    finish(s, b, points, LevelReport::default())
}

/// A block with a roof on it, and what the report says of how it was made.
struct Roofed {
    s: Scene,
    /// `wangungis.roof`.
    roof: &'static str,
    parts: usize,
    rmse: Option<f64>,
    /// The flat roof that stands in for none.
    fallback: bool,
    /// Distance of the roof points to the finished solid, ascending.
    off: Vec<f64>,
}

impl Roofed {
    fn new(s: Scene, roof: &'static str, on_roof: &[[f64; 3]]) -> Result<Roofed> {
        let (tile, object) = solid(&s)?;
        let mut off = distances(&faces_of(&s, tile, object)?, on_roof);
        off.sort_by(f64::total_cmp);
        Ok(Roofed {
            s,
            roof,
            parts: 1,
            rmse: None,
            fallback: false,
            off,
        })
    }

    fn median(&self) -> Option<f64> {
        median(self.off.clone())
    }

    /// Whether this roof is kept over `one`: no farther from the points, and not
    /// by leaving points under no roof face.
    fn beats(&self, one: &Roofed) -> bool {
        self.off.len() as f64 >= (1.0 - COVER_SLACK) * one.off.len() as f64
            && self
                .median()
                .is_some_and(|m| one.median().is_none_or(|o| m <= o))
    }
}

fn level2(info: &ProjectInfo, b: &Building, points: &[Pt], options: &Options) -> Result<Made> {
    let on_roof = roof_points(b, points);
    let mut kept = one_roof(info, b, &on_roof, options)?;
    if options.roof.is_none()
        && !options.one_part
        && b.roof_mid - b.ground >= MIN_HEIGHT_M
        && let Some(parts) = part_roofs(info, b, &on_roof)?
        && parts.beats(&kept)
    {
        kept = parts;
    }
    let mut report = LevelReport {
        roof: Some(kept.roof.to_string()),
        roof_parts: kept.parts,
        rmse: kept.rmse,
        median: kept.median(),
        p90: kept.off.len().checked_sub(1).map(|n| kept.off[n * 9 / 10]),
        ..LevelReport::default()
    };
    if kept.fallback {
        report.flags.push("roof_fallback".into());
    }
    if report.median.is_some_and(|m| m > ROOF_POOR_M) {
        report.flags.push("roof_poor".into());
    }
    let mut s = kept.s;
    let (tile, object) = solid(&s)?;
    // LOD 1 from the roof, so that the building has both without LOD 3.
    lower_lods(&mut s, b, tile, object)?;
    finish(s, b, points, report)
}

/// A roof of several parts, if there is one that stays [`LEAST_EAVE_M`] over the
/// ground and leaves a sound building.
fn part_roofs(info: &ProjectInfo, b: &Building, on_roof: &[[f64; 3]]) -> Result<Option<Roofed>> {
    let (s, tile, object) = block(info, b)?;
    let prism = s.roof_prism((tile, object)).map_err(failed)?;
    let local: Vec<[f64; 3]> = on_roof.iter().map(|p| prism.local(*p)).collect();
    let base = b.ground - tile.center()[2];
    // A fresh block with `solid` on it.
    let roofed = |poly: &_, kind| -> Result<Scene> {
        let (mut s, tile, object) = block(info, b)?;
        let prism = s.roof_prism((tile, object)).map_err(failed)?;
        s.apply_roof_solid(&prism, poly, kind).map_err(failed)?;
        Ok(s)
    };
    let fit = prism.fit_parts(&local, &local, |poly| {
        let low = |p: &[f64; 3]| p[2] - base > RECT_TOL_M && p[2] - base < LEAST_EAVE_M;
        if poly.positions.iter().any(low) {
            return false;
        }
        let Ok(mut s) = roofed(poly, None) else {
            return false;
        };
        // What the old roof must not fail at either: LOD 1 from it.
        sound(&s).unwrap_or(false)
            && solid(&s).is_ok_and(|(tile, object)| lower_lods(&mut s, b, tile, object).is_ok())
    });
    let Ok(fit) = fit else { return Ok(None) };
    let roof = fit.kind.map_or(ROOF_PARTS, RoofKind::as_str);
    let mut made = Roofed::new(roofed(&fit.solid, fit.kind)?, roof, on_roof)?;
    made.parts = fit.pieces.len();
    Ok(Some(made))
}

/// One roof over the whole outline.
fn one_roof(
    info: &ProjectInfo,
    b: &Building,
    on_roof: &[[f64; 3]],
    options: &Options,
) -> Result<Roofed> {
    let (mut s, tile, object) = block(info, b)?;
    let c = tile.center();
    let prism = s.roof_prism((tile, object)).map_err(failed)?;
    let local: Vec<[f64; 3]> = on_roof.iter().map(|p| prism.local(*p)).collect();
    let mut rmse = None;
    let rings: Vec<Vec<[f64; 2]>> = std::iter::once(&b.outer)
        .chain(&b.holes)
        .map(|r| r.iter().map(|p| [p[0] - c[0], p[1] - c[1]]).collect())
        .collect();
    let forced = |kind| forced_fit(&rings, b.ground - c[2], kind, &local);
    // The roof builder squares a near rectangle (up to 1 cm), which would move a
    // footprint's corners off its neighbours'. A flat roof keeps them.
    let moves = b.footprint
        && b.holes.is_empty()
        && rectangle_of(&rings[0]).is_none()
        && near_rectangle(&rings[0]).is_some_and(|rect| {
            let off = |c: [f64; 2]| {
                let near = |p: &[f64; 2]| (p[0] - c[0]).hypot(p[1] - c[1]);
                rings[0].iter().map(near).fold(f64::INFINITY, f64::min)
            };
            rect.into_iter().any(|c| off(c) > SQUARED_M)
        });
    let fit = match options.roof {
        _ if moves => None,
        Some(kind) => forced(kind),
        None => {
            let fit = prism.fit(&local, &local).ok();
            // Several roofs in one outline fit no kind well: take the nearest one.
            if fit.as_ref().is_some_and(|f| f.median <= ROOF_POOR_M) {
                fit
            } else {
                let better = fit
                    .as_ref()
                    .map_or(f64::INFINITY, |f| f.median - ROOF_GAIN_M);
                RETRY_KINDS
                    .into_iter()
                    .filter_map(forced)
                    .filter(|f| f.median < better)
                    .min_by(|a, b| a.median.total_cmp(&b.median))
                    .or(fit)
            }
        }
    };
    // A roof at the ground leaves a footprint building no walls.
    let walled = |f: &RoofFit| {
        !b.footprint
            || (b.roof_mid - b.ground >= MIN_HEIGHT_M && f.eave_z + c[2] - b.ground >= LEAST_EAVE_M)
    };
    let mut kind = None;
    let mut tries: Vec<RoofFit> = fit.into_iter().filter(walled).collect();
    let mut others = b.footprint && options.roof.is_none() && !moves;
    let mut next = 0;
    let mut tried = None;
    loop {
        // When the first is missing, has no walls or is refused: the nearest
        // other kind that does.
        if next == tries.len() {
            if !std::mem::take(&mut others) {
                break;
            }
            let mut more: Vec<RoofFit> = RETRY_KINDS
                .into_iter()
                .filter(|&k| Some(k) != tried)
                .filter_map(forced)
                .filter(walled)
                .collect();
            more.sort_by(|a, b| a.median.total_cmp(&b.median));
            tries.extend(more);
            continue;
        }
        let fit = tries[next];
        next += 1;
        tried = Some(fit.kind);
        let (tile, object) = solid(&s)?;
        let prism = s.roof_prism((tile, object)).map_err(failed)?;
        if s.apply_fitted_roof(&prism, &fit).is_ok() {
            // A footprint takes no roof that leaves the solid invalid.
            if !b.footprint || sound(&s)? {
                kind = Some(fit.kind);
                rmse = Some(fit.rmse);
                break;
            }
            s = block(info, b)?.0;
        }
    }
    let fallback = kind.is_none();
    if fallback {
        let flat = RoofFit {
            kind: RoofKind::Flat,
            eave_z: b.ground + (b.roof_mid - b.ground).max(MIN_HEIGHT_M) - c[2],
            ridge_h: 0.0,
            turn: 0,
            rmse: 0.0,
            median: 0.0,
            points: 0,
            coverage: 0.0,
        };
        let (tile, object) = solid(&s)?;
        let prism = s.roof_prism((tile, object)).map_err(failed)?;
        match s.apply_fitted_roof(&prism, &flat) {
            Ok(_) => {}
            // The block is a flat roof already.
            Err(_) if b.footprint => s = block(info, b)?.0,
            Err(e) => return Err(failed(e)),
        }
        kind = Some(RoofKind::Flat);
    }
    let roof = kind.map_or("flat", RoofKind::as_str);
    let mut made = Roofed::new(s, roof, on_roof)?;
    (made.rmse, made.fallback) = (rmse, fallback);
    Ok(made)
}

/// LOD 1 (and 2 from a LOD 3) from the solid. The roof builder refuses some
/// footprints (a side under 1 cm): such a building keeps what it has, and is
/// not left out.
fn lower_lods(s: &mut Scene, b: &Building, tile: TileKey, object: ObjectId) -> Result<()> {
    match s.make_lower_lods(tile, NodeId::Object(object)) {
        Err(e) if !b.footprint => Err(failed(e)),
        _ => Ok(()),
    }
}

/// Whether the roofed solid passes the model check and has no roof sliver.
fn sound(s: &Scene) -> Result<bool> {
    if !validate_project(s.project()).problems.is_empty() {
        return Ok(false);
    }
    let (tile, object) = solid(s)?;
    Ok(faces_of(s, tile, object)?
        .iter()
        .all(|f| !f.is_roof() || !has_sliver(f)))
}

/// Whether three corners of a face span a triangle inside it that is turned by
/// more than [`SLIVER_DEG`] from the face once rounded to the export's 0.1 mm
/// grid. Three corners nearly on a line do that on a face that is flat to a
/// fraction of a millimeter, and val3dity refuses it (204). It triangulates by
/// constrained Delaunay, so a triple counts only when no corner that it can see
/// lies in its circle: corners on an eave line where a neighbour's wall ends are
/// nearly on a line too, and never make a triangle of their own there. A corner
/// that nearly touches the ring's other side pinches the face to nothing, and
/// that side has no other triangle: it always counts.
fn has_sliver(f: &Face) -> bool {
    let n = f.normal;
    // As val3dity does: triangulated with the steepest axis of the normal left out.
    let drop = (0..3)
        .max_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs()))
        .unwrap_or(2);
    let flat = |p: [f64; 3]| [p[(drop + 1) % 3], p[(drop + 2) % 3]];
    let o = f.rings[0][0];
    // In grid units, rounded where the export rounds (its grid starts at the
    // project's origin), then taken from the first corner.
    let grid = |p: &[f64; 3]| [0, 1, 2].map(|k| (p[k] * 1e4).round() - (o[k] * 1e4).round());
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let points: Vec<[f64; 3]> = f.rings.iter().flatten().map(grid).collect();
    let plan: Vec<[f64; 2]> = points.iter().map(|&p| flat(p)).collect();
    let rings: Vec<Vec<[f64; 2]>> = f
        .rings
        .iter()
        .map(|r| r.iter().map(|p| flat(grid(p))).collect())
        .collect();
    let least = SLIVER_DEG.to_radians().cos();
    let count = points.len();
    (0..count).any(|i| {
        (i + 1..count).any(|j| {
            (j + 1..count).any(|k| {
                let t = newell_normal(&[points[i], points[j], points[k]]);
                let len = t[0].hypot(t[1]).hypot(t[2]);
                // How high the triangle stands on its longest side.
                let side = |p: [f64; 3], q: [f64; 3]| {
                    (0..3).map(|m| (p[m] - q[m]).powi(2)).sum::<f64>().sqrt()
                };
                let (p, q, r) = (points[i], points[j], points[k]);
                let longest = side(p, q).max(side(q, r)).max(side(r, p));
                let thin = len < SLIVER_UNITS * longest;
                if !(len > 0.0 && (thin || dot(t, n).abs() < least * len)) {
                    return false;
                }
                let (a, b, c) = (plan[i], plan[j], plan[k]);
                let mid = [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0];
                pinches(&rings, a, b, c)
                    || inside(&rings, mid)
                        && !plan
                            .iter()
                            .any(|&p| in_circle(a, b, c, p) && !crosses(&rings, mid, p))
            })
        })
    })
}

/// Whether the longest side of the triangle is a side of a ring: its third corner
/// then lies nearly on that side.
fn pinches(rings: &[Vec<[f64; 2]>], a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> bool {
    let len = |s: &([f64; 2], [f64; 2])| (s.0[0] - s.1[0]).hypot(s.0[1] - s.1[1]);
    let mut sides = [(a, b), (b, c), (c, a)];
    sides.sort_by(|p, q| len(q).total_cmp(&len(p)));
    let (p, q) = sides[0];
    rings.iter().any(|r| {
        (0..r.len()).any(|k| {
            let s = (r[k], r[(k + 1) % r.len()]);
            s == (p, q) || s == (q, p)
        })
    })
}

/// Twice the area of the triangle, positive when counter-clockwise. The corners
/// are whole grid units, so this is exact.
fn turn_of(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> i128 {
    let d = |p: [f64; 2], q: [f64; 2]| [(p[0] - q[0]) as i128, (p[1] - q[1]) as i128];
    let (u, v) = (d(b, a), d(c, a));
    u[0] * v[1] - u[1] * v[0]
}

/// Whether `p` lies strictly in the circle through three whole-unit corners. Exact.
fn in_circle(a: [f64; 2], b: [f64; 2], c: [f64; 2], p: [f64; 2]) -> bool {
    let row = |q: [f64; 2]| {
        let (x, y) = ((q[0] - p[0]) as i128, (q[1] - p[1]) as i128);
        (x, y, x * x + y * y)
    };
    let (a1, b1, c1) = (row(a), row(b), row(c));
    let det = a1.0 * (b1.1 * c1.2 - b1.2 * c1.1) - a1.1 * (b1.0 * c1.2 - b1.2 * c1.0)
        + a1.2 * (b1.0 * c1.1 - b1.1 * c1.0);
    det * turn_of(a, b, c).signum() > 0
}

/// Whether the way from `from` (inside) to the corner `to` crosses a ring.
fn crosses(rings: &[Vec<[f64; 2]>], from: [f64; 2], to: [f64; 2]) -> bool {
    // `from` is a third of whole units: three times everything is whole.
    let three = |p: [f64; 2]| [(p[0] * 3.0).round(), (p[1] * 3.0).round()];
    let (f, t) = (three(from), three(to));
    rings.iter().any(|r| {
        (0..r.len()).any(|k| {
            let (a, b) = (three(r[k]), three(r[(k + 1) % r.len()]));
            turn_of(f, t, a).signum() * turn_of(f, t, b).signum() < 0
                && turn_of(a, b, f).signum() * turn_of(a, b, t).signum() < 0
        })
    })
}

/// A wall face of the outline: which sides it holds, and its size.
struct Wall {
    face: FaceId,
    sides: Vec<usize>,
    width: f64,
    /// Length-weighted `open` minimum and `street` mean of its sides.
    open: f32,
    street: f32,
}

fn side(b: &Building, i: usize) -> ([f64; 2], [f64; 2], f64) {
    let (p, q) = (b.outer[i], b.outer[(i + 1) % b.outer.len()]);
    let d = [q[0] - p[0], q[1] - p[1]];
    let len = d[0].hypot(d[1]);
    (
        [0.5 * (p[0] + q[0]), 0.5 * (p[1] + q[1])],
        [d[1] / len, -d[0] / len],
        len,
    )
}

/// The upright unlabelled face on each outline side that reaches the ground (a
/// step wall between roof parts does not), sides that share one face taken
/// together.
fn walls(b: &Building, faces: &[Face]) -> Vec<Wall> {
    let mut found: Vec<Wall> = Vec::new();
    let mut lengths: Vec<f64> = Vec::new();
    for i in 0..b.outer.len() {
        let (mid, out, len) = side(b, i);
        if !(len.is_finite() && len > ON_WALL_M) {
            continue;
        }
        let along = [-out[1], out[0]];
        let u = |p: &[f64; 3]| (p[0] - mid[0]) * along[0] + (p[1] - mid[1]) * along[1];
        let on = faces
            .iter()
            .filter(|f| {
                let n = f.normal;
                let a = f.rings[0][0];
                let (lo, hi) = f
                    .points()
                    .map(u)
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| {
                        (l.min(v), h.max(v))
                    });
                f.label.is_none()
                    && n[2].abs() < ROOF_MIN_Z
                    && n[0] * out[0] + n[1] * out[1] > 0.99
                    && ((mid[0] - a[0]) * out[0] + (mid[1] - a[1]) * out[1]).abs() < ON_WALL_M
                    && lo <= 0.0
                    && hi >= 0.0
                    && (low(f) - b.ground).abs() < ON_WALL_M
            })
            // A gable end cut off from its wall lies higher.
            .min_by(|a, b| low(a).total_cmp(&low(b)));
        let Some(f) = on else { continue };
        let width = {
            let (lo, hi) = f
                .points()
                .map(u)
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| {
                    (l.min(v), h.max(v))
                });
            hi - lo
        };
        let (open, street) = (b.sides[i].open, b.sides[i].street);
        match found.iter().position(|w| w.face == f.id) {
            Some(k) => {
                let w = &mut found[k];
                let total = lengths[k] + len;
                w.street =
                    ((f64::from(w.street) * lengths[k] + f64::from(street) * len) / total) as f32;
                w.open = w.open.min(open);
                w.sides.push(i);
                lengths[k] = total;
            }
            None => {
                found.push(Wall {
                    face: f.id,
                    sides: vec![i],
                    width,
                    open,
                    street,
                });
                lengths.push(len);
            }
        }
    }
    found
}

fn low(f: &Face) -> f64 {
    f.points().map(|p| p[2]).fold(f64::INFINITY, f64::min)
}

/// Height of the lowest roof edge over the ground.
fn eave(faces: &[Face], ground: f64) -> f64 {
    faces
        .iter()
        .filter(|f| f.is_roof())
        .map(low)
        .fold(f64::INFINITY, f64::min)
        - ground
}

/// Height of the walls over the ground: of each wall its lowest top corner, and
/// of those the median by width. Without walls, the [`eave`].
fn wall_height(walls: &[Wall], faces: &[Face], ground: f64) -> f64 {
    let mut tops: Vec<(f64, f64)> = walls
        .iter()
        .filter_map(|w| {
            let f = faces.iter().find(|f| f.id == w.face)?;
            let top = f
                .points()
                .map(|p| p[2] - ground)
                .filter(|z| *z > ABOVE_BASE_M)
                .fold(f64::INFINITY, f64::min);
            top.is_finite().then_some((top, w.width))
        })
        .collect();
    tops.sort_by(|a, b| a.0.total_cmp(&b.0));
    let half = tops.iter().map(|t| t.1).sum::<f64>() / 2.0;
    let mut width = 0.0;
    tops.iter()
        .find(|t| {
            width += t.1;
            width >= half
        })
        .map_or_else(|| eave(faces, ground), |t| t.0)
}

fn style(area: f64, eave: f64, front: f64, floor: Option<f64>) -> Style {
    let floors = (eave / floor.unwrap_or(Style::House.sizes().floor))
        .round()
        .max(1.0);
    if area > 600.0 || (floors == 1.0 && eave > 6.0) {
        Style::Hall
    } else if floors >= 4.0 {
        Style::Office
    } else if front < 8.0 && floors >= 2.0 {
        Style::Shophouse
    } else {
        Style::House
    }
}

/// `spec` with a window wider than its wall, so that only the door is cut.
fn door_only(mut spec: FacadeSpec, width: f64) -> FacadeSpec {
    spec.window.width = width + 1.0;
    spec
}

/// The opening spec of a wall: windows of the style, shrunk to the floor.
fn spec(sizes: &Sizes, floor: f64, gap: f64, door: Option<f64>) -> FacadeSpec {
    let mut window = OpeningSpec::new(OpeningKind::Window);
    let (w, h, sill) = sizes.window;
    window.width = w;
    window.sill = sill.min(0.45 * floor);
    window.height = h.min(floor - window.sill - 0.2).max(0.3);
    let door = door.map(|width| {
        let mut d = OpeningSpec::new(OpeningKind::Door);
        d.width = width;
        d.height = sizes.door.1.min(floor - 0.2);
        d.sill = 0.0;
        d
    });
    FacadeSpec {
        floor_height: floor,
        window,
        gap,
        margin: sizes.margin,
        door,
    }
}

fn level3(
    b: &Building,
    points: &[Pt],
    base: &Path,
    lod2: LevelReport,
    options: &Options,
) -> Result<Made> {
    let bytes = std::fs::read(base)?;
    let mut s = Scene::new(Project::open(&bytes).map_err(failed)?);
    let (tile, object) = solid(&s)?;
    let now = faces_of(&s, tile, object)?;
    let all = walls(b, &now);
    let eave = wall_height(&all, &now, b.ground);
    let least = open_share(b);
    let front = all
        .iter()
        .filter(|w| w.open >= least)
        .max_by(|a, b| {
            a.street
                .total_cmp(&b.street)
                .then(a.width.total_cmp(&b.width))
        })
        .map_or(f64::INFINITY, |w| w.width);
    let style = options
        .style
        .unwrap_or_else(|| style(b.area, eave, front, options.floor_height));
    let sizes = style.sizes();
    let floor = options
        .floor_height
        .unwrap_or_else(|| eave / (eave / sizes.floor).round().max(1.0));

    // The wall of the door: the asked one, else the open wall most on a street.
    let door_width = |w: &Wall| sizes.door.0.min(w.width - 0.4);
    let fits_door =
        |w: &Wall| door_width(w) >= 0.7 && floor - 0.2 >= 1.6 && door_width(w).is_finite();
    // A side may share its wall with one in front of a neighbour.
    if b.footprint
        && let Some(i) = options.door_side
        && all.iter().any(|w| w.sides.contains(&i) && w.open < least)
    {
        return Err(shut_side(i));
    }
    let door_wall = match options.door_side {
        Some(i) => all.iter().find(|w| w.sides.contains(&i) && fits_door(w)),
        None => all
            .iter()
            .filter(|w| w.open >= least && fits_door(w))
            .max_by(|a, b| {
                a.street
                    .total_cmp(&b.street)
                    .then(a.width.total_cmp(&b.width))
            }),
    }
    .map(|w| w.sides[0]);

    let mut chosen: Vec<&Wall> = all
        .iter()
        .filter(|w| {
            door_wall.is_some_and(|i| w.sides.contains(&i))
                || (w.open >= least && w.width >= sizes.window.0 + 2.0 * sizes.margin)
        })
        .collect();
    // Door first, then streets and long walls: the window budget goes to them.
    chosen.sort_by(|x, y| {
        let door = |w: &Wall| door_wall.is_some_and(|i| w.sides.contains(&i));
        door(y)
            .cmp(&door(x))
            .then(y.street.total_cmp(&x.street))
            .then(y.width.total_cmp(&x.width))
    });
    let door_of = |w: &Wall| {
        door_wall
            .filter(|i| w.sides.contains(i))
            .map(|_| door_width(w))
    };
    // A closed wall is only cut for an asked door, and gets no window.
    let layout = |w: &Wall, gap: f64| {
        let mut full = spec(&sizes, floor, gap, door_of(w));
        if let Some(d) = &mut full.door
            && b.footprint
        {
            d.sill = DOOR_STEP_M;
        }
        if w.open >= least {
            full
        } else {
            door_only(full, w.width)
        }
    };
    let plan = |s: &Scene, w: &Wall, gap: f64| {
        s.plan_facade(tile, object, w.face, &layout(w, gap), false)
            .map(|p| p.made - usize::from(door_of(w).is_some() && p.made > 0))
            .unwrap_or(0)
    };
    // Past the widest wall's width the gap leaves one window a floor.
    let widest = chosen.iter().map(|w| w.width).fold(0.0, f64::max);
    let mut gap = sizes.gap;
    while gap < widest && chosen.iter().map(|w| plan(&s, w, gap)).sum::<usize>() > MAX_WINDOWS {
        gap *= GAP_GROWTH;
    }
    let mut report = LevelReport {
        roof: lod2.roof,
        rmse: lod2.rmse,
        median: lod2.median,
        roof_parts: lod2.roof_parts,
        p90: lod2.p90,
        flags: lod2.flags,
        ..LevelReport::default()
    };
    let mut windows = 0;
    let mut broken = false;
    // Sides to cut: ids change with every cut, sides do not.
    let order: Vec<(usize, usize, Option<f64>, FacadeSpec)> = chosen
        .iter()
        .map(|w| (w.sides[0], plan(&s, w, gap), door_of(w), layout(w, gap)))
        .collect();
    for (first, count, door, mut facade) in order {
        // Over the budget a wall stays plain; the door's wall keeps the door.
        let over = windows + count > MAX_WINDOWS;
        if over && door.is_none() {
            continue;
        }
        let (tile, object) = solid(&s)?;
        let faces = faces_of(&s, tile, object)?;
        let Some(w) = walls(b, &faces)
            .into_iter()
            .find(|w| w.sides.contains(&first))
        else {
            continue;
        };
        if over {
            facade = door_only(facade, w.width);
        }
        match s.add_facade(tile, object, w.face, &facade, false) {
            Ok(done) => windows += done.made - usize::from(door.is_some() && done.made > 0),
            // Nothing fits this wall: it stays plain.
            Err(EditError::Unsupported("error.facade_none")) => {}
            Err(_) => broken = true,
        }
    }
    if broken {
        report.flags.push("facade_failed".into());
    }

    let (tile, object) = solid(&s)?;
    let cut = faces_of(&s, tile, object)?;
    if !cut
        .iter()
        .any(|f| matches!(f.label, Some(Surface::Window | Surface::Door)))
    {
        report.flags.push("no_opening".into());
        // No LOD 3 solid: `faces` stays 0, so that no summary counts LOD 2 twice.
        report.height = height(&cut, b.ground);
        report.wall_colors = lod2.wall_colors;
        report.problems = lod2.problems;
        return Ok(Made { report, hew: None });
    }
    for (kind, label) in [
        (OpeningKind::Window, Surface::Window),
        (OpeningKind::Door, Surface::Door),
    ] {
        let Some(o) = opening(&s, tile, object, &cut, kind, label) else {
            if cut.iter().any(|f| f.label == Some(label)) {
                report.flags.push("part_failed".into());
            }
            continue;
        };
        let part = match kind {
            OpeningKind::Window => Part::WindowFrame {
                width: o.spec.width,
                height: o.spec.height,
                bar: 0.06,
                depth: 0.06,
                panes: if o.spec.width < 0.9 {
                    Panes::One
                } else {
                    Panes::Two
                },
            },
            OpeningKind::Door => Part::DoorLeaf {
                width: o.spec.width,
                height: o.spec.height,
                bar: 0.1,
                thickness: 0.04,
                leaf: if o.spec.width >= 1.6 {
                    Leaf::Double
                } else {
                    Leaf::Solid
                },
            },
        };
        match s.fit_opening_parts(&o, &part, true) {
            Ok(n) => report.parts += n,
            Err(_) => report.flags.push("part_failed".into()),
        }
    }
    let (tile, object) = solid(&s)?;
    lower_lods(&mut s, b, tile, object)?;
    finish(s, b, points, report)
}

/// One opening of `kind` in the solid, as `fit_opening_parts` wants it. Its
/// wall is the face that `opening_now` accepts, looked for among the unlabelled
/// faces parallel to the back first.
fn opening(
    s: &Scene,
    tile: TileKey,
    object: ObjectId,
    faces: &[Face],
    kind: OpeningKind,
    label: Surface,
) -> Option<OpeningRef> {
    faces
        .iter()
        .filter(|f| f.label == Some(label))
        .find_map(|back| {
            let parallel = |f: &&Face| {
                let dot: f64 = (0..3).map(|k| f.normal[k] * back.normal[k]).sum();
                f.label.is_none() && dot > 0.99
            };
            faces.iter().filter(parallel).find_map(|wall| {
                s.opening_now(&OpeningRef {
                    tile,
                    object,
                    back: back.id,
                    wall: wall.id,
                    // Not read: only the two faces are.
                    at: Point3::new(0.0, 0.0, 0.0),
                    spec: OpeningSpec::new(kind),
                })
            })
        })
}

fn height(faces: &[Face], ground: f64) -> f64 {
    faces
        .iter()
        .flat_map(Face::points)
        .map(|p| p[2])
        .fold(f64::NEG_INFINITY, f64::max)
        - ground
}

/// Colors the file from the points, checks every level, and saves it.
fn finish(s: Scene, b: &Building, points: &[Pt], mut report: LevelReport) -> Result<Made> {
    let mut project = Project::open(&s.project().save()).map_err(failed)?;
    report.wall_colors = paint(&mut project, b, points)?;
    let mut s = Scene::new(project);
    let mut problems = BTreeSet::new();
    let mut unexported = false;
    for lod in [Some(1), Some(2), None] {
        s.show_lod_all(lod);
        for p in validate_project(s.project()).problems {
            problems.extend(p.issues.iter().map(|i| i.code));
            unexported |= !p.exported;
        }
    }
    report.problems = problems.into_iter().collect();
    if unexported {
        report.flags.push("not_exported".into());
    }
    let (tile, object) = solid(&s)?;
    let shown = faces_of(&s, tile, object)?;
    report.faces = shown.len();
    report.height = height(&shown, b.ground);
    let count = |label| shown.iter().filter(|f| f.label == Some(label)).count();
    report.windows = count(Surface::Window);
    report.doors = count(Surface::Door);
    Ok(Made {
        report,
        hew: Some(s.project().save()),
    })
}

fn median_color<'a>(colors: impl Iterator<Item = &'a [u8; 3]>) -> Option<[u8; 3]> {
    let all: Vec<&[u8; 3]> = colors.collect();
    if all.is_empty() {
        return None;
    }
    Some(std::array::from_fn(|k| {
        let mut v: Vec<u8> = all.iter().map(|c| c[k]).collect();
        let mid = v.len() / 2;
        *v.select_nth_unstable(mid).1
    }))
}

/// The palette material of `name` and `color`, added if there is none.
fn material(doc: &mut Document, name: &str, color: [u8; 3]) -> kernel::MaterialId {
    let color = Rgba8::rgb(color[0], color[1], color[2]);
    let found = doc
        .materials()
        .iter()
        .find(|(_, m)| m.name == name && m.color == color && m.texture.is_none())
        .map(|(id, _)| id);
    found.unwrap_or_else(|| {
        doc.add_material(Material {
            pbr: None,
            name: name.to_owned(),
            color,
            texture: None,
        })
    })
}

/// Paints a face, keeping the label in the material name.
fn paint_face(
    doc: &mut Document,
    object: ObjectId,
    face: FaceId,
    label: Option<Surface>,
    color: [u8; 3],
) -> Result<()> {
    let name = match label.and_then(Surface::label) {
        Some(label) => label.to_owned(),
        None => format!("rgb-{:02x}{:02x}{:02x}", color[0], color[1], color[2]),
    };
    let m = material(doc, &name, color);
    if doc.face_material(object, face) != Some(m) {
        doc.paint_face(object, face, Some(m))
            .map_err(|e| format!("paint: {e}"))?;
    }
    Ok(())
}

/// The world solids of a document, whether shown or not.
fn solids(doc: &Document) -> Vec<ObjectId> {
    let mut stack = doc.top_level_nodes();
    let mut out = Vec::new();
    while let Some(node) = stack.pop() {
        match node {
            NodeId::Object(o) => out.push(o),
            NodeId::Group(g) => stack.extend(doc.group_members(g).into_iter().flatten()),
            NodeId::Instance(_) => {}
        }
    }
    out.reverse();
    out
}

/// Roof faces from the points over them, walls from the points beside them,
/// frames and leaves plain; ground and openings as they are. Returns how many
/// walls had points of their own (on the level with the most), and of how many.
fn paint(project: &mut Project, b: &Building, points: &[Pt]) -> Result<[usize; 2]> {
    let points: Vec<([f64; 3], [u8; 3])> =
        points.iter().map(|q| (q.p.map(f64::from), q.rgb)).collect();
    let edges: Vec<([f64; 2], [f64; 2])> = std::iter::once(&b.outer)
        .chain(&b.holes)
        .flat_map(|r| (0..r.len()).map(move |k| (r[k], r[(k + 1) % r.len()])))
        .collect();
    let outline: Vec<Vec<[f64; 2]>> = std::iter::once(b.outer.clone())
        .chain(b.holes.clone())
        .collect();
    let mut walls_from_points = [0, edges.len()];
    for (&tile, doc) in &mut project.tiles {
        let c = tile.center();
        for object in solids(doc) {
            let all = faces(doc, object, c)?;
            let top = b.ground + eave(&all, b.ground);
            let beside = |a: [f64; 2], e: [f64; 2]| {
                points
                    .iter()
                    .filter(move |(p, _)| {
                        p[2] >= b.ground + WALL_INSET_M
                            && p[2] <= top - WALL_INSET_M
                            && segment_distance([p[0], p[1]], a, e) <= WALL_REACH_M
                    })
                    .map(|(_, rgb)| rgb)
            };
            let own: Vec<Option<[u8; 3]>> = edges
                .iter()
                .map(|&(a, e)| {
                    (beside(a, e).count() >= WALL_POINTS)
                        .then(|| median_color(beside(a, e)))
                        .flatten()
                })
                .collect();
            // A dark roof returns few points: its faces without any take the rest's.
            let roof_shared = median_color(
                points
                    .iter()
                    // Not the neighbours' points that the file also holds.
                    .filter(|(p, _)| p[2] > top - WALL_INSET_M && inside(&outline, [p[0], p[1]]))
                    .map(|(_, rgb)| rgb),
            )
            .unwrap_or(GREY);
            let shared =
                median_color(edges.iter().flat_map(|&(a, e)| beside(a, e))).unwrap_or(GREY);
            walls_from_points[0] = walls_from_points[0].max(own.iter().flatten().count());
            for f in &all {
                let color = match f.label {
                    Some(Surface::Window | Surface::Door) => continue,
                    _ if f.is_roof() => {
                        let plan = f.plan();
                        median_color(
                            points
                                .iter()
                                .filter(|(p, _)| {
                                    inside(&plan, [p[0], p[1]])
                                        && (p[2] - f.z([p[0], p[1]])).abs() <= ROOF_COLOR_M
                                })
                                .map(|(_, rgb)| rgb),
                        )
                        .unwrap_or(roof_shared)
                    }
                    None if f.normal[2] <= -ROOF_MIN_Z => continue,
                    _ => {
                        let n = f.rings[0].len() as f64;
                        let mid = f
                            .points()
                            .fold([0.0; 2], |m, p| [m[0] + p[0] / n, m[1] + p[1] / n]);
                        let nearest = (0..edges.len()).min_by(|&x, &y| {
                            segment_distance(mid, edges[x].0, edges[x].1)
                                .total_cmp(&segment_distance(mid, edges[y].0, edges[y].1))
                        });
                        nearest.and_then(|i| own[i]).unwrap_or(shared)
                    }
                };
                paint_face(doc, object, f.id, f.label, color)?;
            }
        }
        for def in doc.component_ids() {
            let part = doc
                .attr_get(&AttrTarget::Entity(EntityRef::Component(def)))
                .ok()
                .flatten()
                .and_then(|d| d.get(NS))
                .and_then(|ns| ns.get("part"))
                .cloned();
            let color = match part {
                Some(AttrValue::Text(p)) if p == "door_leaf" => LEAF_COLOR,
                _ => FRAME_COLOR,
            };
            for member in doc.def_members(def).unwrap_or_default() {
                let ids: Vec<FaceId> = doc
                    .object(member)
                    .map_or_else(Vec::new, |o| o.faces().keys().collect());
                for face in ids {
                    paint_face(doc, member, face, None, color)?;
                }
            }
        }
        // Openings are assumed, which the file must say.
        for object in solids(doc) {
            let open = faces(doc, object, c)?
                .iter()
                .any(|f| matches!(f.label, Some(Surface::Window | Surface::Door)));
            if open {
                doc.attr_set(
                    AttrTarget::Entity(EntityRef::Object(object)),
                    NS,
                    "attr.openings",
                    AttrValue::Text("assumed".into()),
                )
                .map_err(|e| format!("attribute: {e}"))?;
            }
        }
    }
    Ok(walls_from_points)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(ring: &[[f64; 3]]) -> Face {
        // Hew gives no id without a document; the check does not read it.
        Face {
            id: FaceId::default(),
            rings: vec![ring.to_vec()],
            normal: {
                let n = newell_normal(ring);
                let len = n[0].hypot(n[1]).hypot(n[2]);
                n.map(|v| v / len)
            },
            label: None,
        }
    }

    /// A pitched roof with a corner on its eave where a neighbour's wall ends, a
    /// fraction of a millimeter off the line: that is no sliver.
    #[test]
    fn a_neighbours_corner_on_the_eave_is_no_sliver() {
        let slope = |x: f64, y: f64| [x, y, 3.0 + 0.4 * y];
        for off in [-3e-4, -1e-4, 1e-4, 3e-4] {
            let roof = [
                slope(0.0, 0.0),
                slope(4.1237, off),
                slope(12.0, 0.0),
                slope(9.0, 4.0),
                slope(3.0, 4.0),
            ];
            assert!(!has_sliver(&face(&roof)), "{off}");
        }
    }

    /// A triangle whose third corner is nearly on the line of the others is all
    /// the face there is: still a sliver once rounded.
    #[test]
    fn a_needle_face_is_a_sliver() {
        let needle = [
            [0.0, 0.0, 3.0],
            [10.0, 0.0002, 3.0001],
            [5.0, 0.0003, 3.0004],
        ];
        let mut f = face(&needle);
        f.normal = [0.0, 0.0, 1.0];
        assert!(has_sliver(&f));
    }

    /// From the real run: a face whose second corner touches the side opposite.
    #[test]
    fn a_pinched_face_has_a_sliver() {
        let ring = [
            [0.0, 0.0, 0.0],
            [0.384, -0.5861, 0.0],
            [0.3121, -0.9314, 0.1083],
            [1.4582, 4.5713, -1.617],
            [1.0742, 5.1573, -1.617],
        ];
        assert!(has_sliver(&face(&ring)));
    }

    #[test]
    fn circle_and_crossing() {
        let (a, b, c) = ([0.0, 0.0], [10.0, 0.0], [0.0, 10.0]);
        assert!(in_circle(a, b, c, [9.0, 9.0]) && in_circle(a, c, b, [9.0, 9.0]));
        // On the circle, and outside.
        assert!(!in_circle(a, b, c, [10.0, 10.0]) && !in_circle(a, b, c, [11.0, 11.0]));
        let wall = vec![vec![
            [0.0, 0.0],
            [30.0, 0.0],
            [30.0, 30.0],
            [15.0, 3.0],
            [0.0, 30.0],
        ]];
        assert!(crosses(&wall, [3.0, 18.0], [30.0, 30.0]));
        assert!(!crosses(&wall, [3.0, 18.0], [0.0, 0.0]));
    }

    /// A 12 x 12 m L (or the 10 x 7 m rectangle) at 100, 100.
    fn sample(outer: Vec<[f64; 2]>) -> (ProjectInfo, Building) {
        let info = serde_json::from_value(serde_json::json!({
            "las": "a.las", "epsg": 32748, "origin": [693000.0, 9319000.0, 0.0],
            "buildings": [1], "points": 0, "covered": 0, "seconds": 0.0
        }))
        .unwrap();
        let sides = vec![serde_json::json!({"open": 1.0, "street": 0.0}); outer.len()];
        let b = serde_json::from_value(serde_json::json!({
            "id": 1, "shape": "free", "outer": outer, "holes": [], "sides": sides,
            "ground": 1.25, "roof_mid": 5.35, "roof_top": 7.0, "area": 70.0,
            "iou": 1.0, "density": 16.0, "dropped": null
        }))
        .unwrap();
        (info, b)
    }

    fn rect() -> Vec<[f64; 2]> {
        vec![
            [100.0, 100.0],
            [110.0, 100.0],
            [110.0, 107.0],
            [100.0, 107.0],
        ]
    }

    /// With one eave height the walls give the same number, bit for bit, as the
    /// lowest roof edge, so LOD 3 of such a building did not change.
    #[test]
    fn walls_of_one_eave_height_give_the_eave() {
        let l = vec![
            [100.0, 100.0],
            [112.0, 100.0],
            [112.0, 106.0],
            [106.0, 106.0],
            [106.0, 112.0],
            [100.0, 112.0],
        ];
        for (outer, kind) in [
            (rect(), RoofKind::Flat),
            (rect(), RoofKind::Shed),
            (rect(), RoofKind::Gable),
            (rect(), RoofKind::Hip),
            (l.clone(), RoofKind::Flat),
            (l.clone(), RoofKind::Gable),
            (l, RoofKind::Hip),
        ] {
            let (info, b) = sample(outer);
            let (mut s, tile, object) = block(&info, &b).unwrap();
            s.apply_roof(tile, object, kind, 2.0, 0.0).unwrap();
            let (tile, object) = solid(&s).unwrap();
            let faces = faces_of(&s, tile, object).unwrap();
            let found = wall_height(&walls(&b, &faces), &faces, b.ground);
            assert_eq!(
                found.to_bits(),
                eave(&faces, b.ground).to_bits(),
                "{kind:?}"
            );
        }
    }

    /// A step wall between two parts is no outer wall, also right over an
    /// outline side.
    #[test]
    fn a_wall_that_does_not_reach_the_ground_is_not_an_outer_wall() {
        let (_, b) = sample(rect());
        let upright = |y: f64, z0: f64, z1: f64| {
            face(&[
                [100.0, y, z0],
                [110.0, y, z0],
                [110.0, y, z1],
                [100.0, y, z1],
            ])
        };
        let step = upright(100.02, 5.0, 8.0);
        assert!(walls(&b, std::slice::from_ref(&step)).is_empty());
        let both = [step, upright(100.0, 1.25, 5.0)];
        let found = walls(&b, &both);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].sides, [0]);
    }
}
