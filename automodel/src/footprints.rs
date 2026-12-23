//! Footprint mode of segmentation: the outlines come from a file, the heights
//! from the cloud. A footprint with building points is always modelled and its
//! outline is used exactly; one without is skipped, and so are building points
//! without a footprint. See `SPEC.md`.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Instant;

use serde_json::Value;
use wangungis_geo::Crs;
use wangungis_io::{
    Field, Footprint, MIN_RING_AREA_M2, Source, read_geojson, read_shapefile, to_local,
};
use wangungis_scene::ProjectOrigin;

use crate::segment::{ByCell, near, rasterize, read, write_buildings};
use crate::shape::{self, CELL};
use crate::{ProjectInfo, Result, Skipped, write_json};

/// A footprint is modelled with at least this many class 6 points inside it,
pub const MIN_POINTS: usize = 10;
/// and at least this share of its 0.5 m cells (centre inside) holding one.
pub const MIN_COVER: f64 = 0.1;

/// The shortest side the roof builder takes, and the narrowest spike kept, m.
const LEAST_SIDE_M: f64 = 0.01;
/// Where a neighbour is looked for in front of a side, m: along it, this far
/// from its ends, and these distances outward.
const ALONG_M: f64 = 0.25;
const END_M: f64 = 0.01;
const OUT_M: [f64; 8] = [0.02, 0.1, 0.25, 0.5, 0.75, 1.0, 1.25, 1.5];

/// The only change made to an outline. A needle (the ring goes out to a point
/// and straight back to within [`LEAST_SIDE_M`] of where it left) has no area,
/// and the checker refuses a solid with one. A side under [`LEAST_SIDE_M`]
/// is refused by the roof builder. Of two points that near, the
/// lexicographically smaller one stays, whichever way the ring runs, so that
/// neighbours stay identical. No other corner moves. A ring left with under
/// three points has collapsed.
fn tidy(ring: &mut Vec<[f64; 2]>) {
    let short = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < LEAST_SIDE_M;
    let order = |a: &[f64; 2], b: &[f64; 2]| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1]));
    while ring.len() >= 3 {
        let n = ring.len();
        // (the point that stays, the point that goes, the tip of a needle)
        let found = (0..n)
            .flat_map(|i| {
                let (j, k) = ((i + 1) % n, (i + 2) % n);
                let pair = |a: usize, b: usize, tip: Option<usize>| {
                    let (stay, go) = if order(&ring[a], &ring[b]).is_le() {
                        (a, b)
                    } else {
                        (b, a)
                    };
                    short(ring[a], ring[b]).then_some((stay, go, tip))
                };
                [pair(i, j, None), pair(i, k, Some(j))]
            })
            .flatten()
            // Sides first, then needles, each from the smallest point, so
            // that the result does not depend on where the ring starts.
            .min_by(|a, b| {
                (a.2.is_some().cmp(&b.2.is_some()))
                    .then_with(|| order(&ring[a.0], &ring[b.0]))
                    .then_with(|| order(&ring[a.1], &ring[b.1]))
            });
        let Some((_, go, tip)) = found else {
            break;
        };
        match tip {
            Some(tip) => {
                ring.remove(go.max(tip));
                ring.remove(go.min(tip));
            }
            None => {
                ring.remove(go);
            }
        }
    }
}

/// Twice the signed area, counter-clockwise positive.
fn doubled(ring: &[[f64; 2]]) -> f64 {
    let o = ring.first().copied().unwrap_or_default();
    (0..ring.len())
        .map(|k| {
            let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
            (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
        })
        .sum()
}

/// Tidies the rings of `f`; holes that collapse go. False if nothing with an
/// area is left.
fn usable(f: &mut Footprint) -> bool {
    tidy(&mut f.outer);
    f.holes.iter_mut().for_each(tidy);
    f.holes
        .retain(|h| h.len() >= 3 && -doubled(h) >= 2.0 * MIN_RING_AREA_M2);
    let holes: f64 = f.holes.iter().map(|h| doubled(h)).sum();
    f.outer.len() >= 3 && doubled(&f.outer) + holes >= 2.0 * MIN_RING_AREA_M2
}

/// Side of a square of the footprint index, m, and the most squares one
/// footprint is filed in before it is looked at every time instead.
const BUCKET: f64 = 16.0;
const MOST_BUCKETS: i64 = 256;

/// Footprints by the squares their boxes touch.
struct Index<'a> {
    all: Vec<Option<(&'a Footprint, [f64; 4])>>,
    squares: HashMap<(i64, i64), Vec<usize>>,
    large: Vec<usize>,
}

/// `[min x, min y, max x, max y]`.
fn bounds<'a>(points: impl Iterator<Item = &'a [f64; 2]>) -> [f64; 4] {
    points.fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
        [
            b[0].min(p[0]),
            b[1].min(p[1]),
            b[2].max(p[0]),
            b[3].max(p[1]),
        ]
    })
}

/// The squares a box touches, `None` when there are too many to list.
fn squares(b: [f64; 4]) -> Option<impl Iterator<Item = (i64, i64)>> {
    let [x0, y0, x1, y1] = b.map(|v| (v / BUCKET).floor() as i64);
    let count = (x1 - x0 + 1).saturating_mul(y1 - y0 + 1);
    (count <= MOST_BUCKETS).then(|| (x0..=x1).flat_map(move |x| (y0..=y1).map(move |y| (x, y))))
}

impl<'a> Index<'a> {
    fn new(all: &'a [Option<Footprint>]) -> Index<'a> {
        let all: Vec<_> = all
            .iter()
            .map(|f| f.as_ref().map(|f| (f, bounds(f.outer.iter()))))
            .collect();
        let mut index = Index {
            squares: HashMap::new(),
            large: Vec::new(),
            all,
        };
        for (k, f) in index.all.iter().enumerate() {
            let Some((_, b)) = f else { continue };
            match squares(*b) {
                Some(s) => s.for_each(|s| index.squares.entry(s).or_default().push(k)),
                None => index.large.push(k),
            }
        }
        index
    }

    /// The share of each side of footprint `own` with no other footprint
    /// within [`OUT_M`] outside it.
    fn open(&self, own: usize, outer: &[[f64; 2]]) -> Vec<f32> {
        (0..outer.len())
            .map(|k| {
                let (a, b) = (outer[k], outer[(k + 1) % outer.len()]);
                let l = (b[0] - a[0]).hypot(b[1] - a[1]);
                let out = [(b[1] - a[1]) / l, (a[0] - b[0]) / l];
                let reach = OUT_M[OUT_M.len() - 1];
                let mut area = bounds([a, b].iter());
                area = [
                    area[0] - reach,
                    area[1] - reach,
                    area[2] + reach,
                    area[3] + reach,
                ];
                let mut near: Vec<usize> = match squares(area) {
                    Some(s) => s
                        .filter_map(|s| self.squares.get(&s))
                        .flatten()
                        .chain(&self.large)
                        .copied()
                        .collect(),
                    None => (0..self.all.len()).collect(),
                };
                near.sort_unstable();
                near.dedup();
                let near: Vec<_> = near
                    .into_iter()
                    .filter(|&j| j != own)
                    .filter_map(|j| self.all[j])
                    .filter(|(_, c)| {
                        c[0] <= area[2] && c[2] >= area[0] && c[1] <= area[3] && c[3] >= area[1]
                    })
                    .map(|(f, _)| {
                        std::iter::once(&f.outer)
                            .chain(&f.holes)
                            .collect::<Vec<_>>()
                    })
                    .collect();
                // Evenly along the side, and close to both ends.
                let n = (l / ALONG_M).ceil().max(1.0) as usize;
                let end = (END_M / l).min(0.5);
                let shut = [end, 1.0 - end]
                    .into_iter()
                    .chain((0..n).map(|i| (i as f64 + 0.5) / n as f64))
                    .filter(|t| {
                        let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                        OUT_M.iter().any(|&d| {
                            let q = [p[0] + out[0] * d, p[1] + out[1] * d];
                            near.iter().any(|rings| shape::contains(rings, q))
                        })
                    })
                    .count();
                1.0 - shut as f32 / (n + 2) as f32
            })
            .collect()
    }
}

/// The footprints of `file`, GeoJSON or Shapefile by its extension.
fn source(file: &Path) -> Result<Source> {
    let shp = file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("shp"));
    Ok(if shp {
        read_shapefile(file)?
    } else {
        let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        read_geojson(&bytes)?
    })
}

/// The CRS of the file. A file that names none is in the cloud's: that is also
/// GeoJSON said to be longitude and latitude only by default, with numbers that
/// cannot be either.
fn crs_of(src: &Source, epsg: u32) -> Result<Crs> {
    if let Some(e) = &src.crs_error {
        return Err(format!("the CRS of the footprint file: {e}").into());
    }
    let degrees = src
        .footprints
        .iter()
        .flat_map(|f| &f.outer)
        .all(|p| p[0].abs() <= 180.0 && p[1].abs() <= 90.0);
    match &src.crs {
        Some(crs) if degrees || crs.epsg() != Some(4326) => Ok(crs.clone()),
        _ => Ok(Crs::from_epsg(epsg)?),
    }
}

fn value(field: &Field) -> Option<Value> {
    Some(match field {
        Field::Text(s) => Value::from(s.as_str()),
        Field::Bool(b) => Value::from(*b),
        Field::Number(n) if !n.is_finite() => return None,
        Field::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e18 => Value::from(*n as i64),
        Field::Number(n) => Value::from(*n),
    })
}

/// [`crate::segment::segment`] with the outlines of `file`: writes the same work
/// folder, and in `project.json` what was skipped.
pub fn segment_footprints(las: &Path, work: &Path, file: &Path) -> Result<ProjectInfo> {
    let start = Instant::now();
    let las = std::path::absolute(las)?;
    let file = std::path::absolute(file)?;
    let src = source(&file)?;
    std::fs::create_dir_all(work)?;
    // A cloud without a CRS is in the file's, if that one is in meters.
    let fallback = src
        .crs
        .as_ref()
        .filter(|c| c.is_projected_metric())
        .and_then(Crs::epsg);
    let (cloud, epsg, origin, points) = read(&las, &work.join("survey.wpc"), fallback)?;
    let from = crs_of(&src, epsg)?;
    let (local, refused) = to_local(&src, &from, &ProjectOrigin { epsg, origin });
    // One that cannot be used keeps its place, so that ids do not move.
    let local: Vec<Option<Footprint>> = local
        .into_iter()
        .map(|mut f| usable(&mut f).then_some(f))
        .collect();
    if local.iter().all(Option::is_none) {
        return Err("the footprint file has no usable polygon".into());
    }
    let unusable = src.skipped.len() + refused.len() + local.iter().filter(|f| f.is_none()).count();
    let index = Index::new(&local);

    let mut raster = rasterize(&cloud)?;
    // The cells with their centre inside each footprint. Those outside the
    // raster are not listed.
    let cells: Vec<Vec<usize>> = local
        .iter()
        .map(|f| {
            let Some(f) = f else { return Vec::new() };
            let rings: Vec<&Vec<[f64; 2]>> = std::iter::once(&f.outer).chain(&f.holes).collect();
            let (x, y) = (span(&f.outer, 0, raster.w), span(&f.outer, 1, raster.h));
            let mut own = Vec::new();
            for v in y {
                for u in x.clone() {
                    let i = v * raster.w + u;
                    if shape::contains(&rings, raster.centre(i)) {
                        own.push(i);
                    }
                }
            }
            own
        })
        .collect();
    // All of them first: a side that faces a skipped footprint is not open.
    for (k, own) in cells.iter().enumerate() {
        for &i in own {
            raster.label[i] = k as u32 + 1;
        }
    }

    let by_cell = ByCell::new(&raster, &cloud.roof);
    // Bit 1: inside a footprint. Bit 2: inside a modelled one.
    let mut seen = vec![0u8; cloud.roof.len()];
    let mut buildings = Vec::new();
    let mut skipped = Vec::new();
    for (k, (f, own)) in local.iter().zip(cells).enumerate() {
        let Some(f) = f.clone() else { continue };
        let id = k as u32 + 1;
        let rings: Vec<&Vec<[f64; 2]>> = std::iter::once(&f.outer).chain(&f.holes).collect();
        let mut inside = Vec::new();
        let mut held = Vec::new();
        // Cells with a point inside, centre or not.
        let mut touched = 0usize;
        for v in span(&f.outer, 1, raster.h) {
            for u in span(&f.outer, 0, raster.w) {
                let i = v * raster.w + u;
                let before = inside.len();
                for &q in by_cell.on(i) {
                    let p = cloud.roof[q as usize].p;
                    if shape::contains(&rings, [p[0] as f64, p[1] as f64]) {
                        seen[q as usize] |= 1;
                        inside.push(q);
                    }
                }
                if inside.len() > before {
                    touched += 1;
                    if shape::contains(&rings, raster.centre(i)) {
                        held.push(i);
                    }
                }
            }
        }
        let roof: Vec<_> = inside.iter().map(|&q| cloud.roof[q as usize]).collect();
        let first = f.outer[0];
        let clamp = |v: f64, n: usize| ((v / CELL).floor().max(0.0) as usize).min(n - 1);
        let spare = clamp(first[1], raster.h) * raster.w + clamp(first[0], raster.w);
        let mut b = shape::measure(&raster, id, f.outer, f.holes, &roof, Vec::new(), spare);
        // A footprint that leaves the raster has cells that are not listed.
        let leaves = b.outer.iter().any(|p| {
            p[0] < 0.0
                || p[1] < 0.0
                || p[0] > raster.w as f64 * CELL
                || p[1] > raster.h as f64 * CELL
        });
        let total = if leaves {
            own.len().max((b.area / (CELL * CELL)).round() as usize)
        } else {
            own.len()
        };
        // With no cell centre inside, every cell with a point counts, against
        // as many cells as the area makes.
        let cover = if own.is_empty() {
            touched as f64 / (b.area / (CELL * CELL)).max(1.0)
        } else {
            held.len() as f64 / total as f64
        };
        b.iou = cover.min(1.0);
        // Seen from the footprints themselves: the raster misses a neighbour
        // beyond it or narrower than a cell.
        for (side, open) in b.sides.iter_mut().zip(index.open(k, &b.outer)) {
            side.open = open;
        }
        b.footprint = true;
        b.fields = f
            .fields
            .iter()
            .filter_map(|(name, v)| Some((name.clone(), value(v)?)))
            .collect::<BTreeMap<_, _>>();
        if inside.len() >= MIN_POINTS && b.iou >= MIN_COVER {
            for &q in &inside {
                seen[q as usize] |= 2;
            }
            let at = |i: usize| by_cell.on(i).iter().map(|&q| cloud.roof[q as usize]);
            let around = near(&raster, &b, at);
            buildings.push((b, around));
        } else {
            let reason = if inside.is_empty() {
                "no points"
            } else {
                "few points"
            };
            skipped.push(Skipped {
                id,
                reason: reason.into(),
                points: inside.len() as u64,
                cover: b.iou,
                area: b.area,
                ground: b.ground,
                outer: b.outer,
                holes: b.holes,
                fields: b.fields,
            });
        }
    }

    raster.save(work)?;
    let info = ProjectInfo {
        las,
        epsg,
        origin,
        buildings: write_buildings(work, &buildings)?,
        points,
        covered: seen.iter().filter(|&&s| s & 2 != 0).count() as u64,
        seconds: start.elapsed().as_secs_f64(),
        footprints: Some(file),
        skipped,
        unusable,
    };
    write_json(&work.join("project.json"), &info)?;
    let count = |r: &str| info.skipped.iter().filter(|s| s.reason == r).count();
    eprintln!(
        "{} footprints modelled, {} without points, {} with few points, {} unusable features; \
         {} building points outside every footprint",
        info.buildings.len(),
        count("no points"),
        count("few points"),
        info.unusable,
        seen.iter().filter(|&&s| s == 0).count()
    );
    Ok(info)
}

/// The cells of a raster of `n` along axis `k` that the ring's box touches.
fn span(ring: &[[f64; 2]], k: usize, n: usize) -> std::ops::Range<usize> {
    let v = ring.iter().map(|p| p[k]);
    let lo = v.clone().fold(f64::MAX, f64::min);
    let hi = v.fold(f64::MIN, f64::max);
    // A negative number becomes 0.
    let lo = (lo / CELL).floor() as usize;
    lo.min(n)..((hi / CELL).ceil() as usize).min(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tidied(mut ring: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
        tidy(&mut ring);
        ring.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
        ring
    }

    #[test]
    fn tidy_does_not_depend_on_the_way_a_ring_runs() {
        // A short side, a needle, and two short sides in a row.
        let rings = [
            vec![
                [0.0, 0.0],
                [5.0, 0.0],
                [5.006, 0.004],
                [5.0, 5.0],
                [0.0, 5.0],
            ],
            vec![
                [0.0, 0.0],
                [5.0, 0.0],
                [5.0, 3.0],
                [8.0, 3.0],
                [5.0, 3.002],
                [5.0, 5.0],
                [0.0, 5.0],
            ],
            vec![
                [0.0, 0.0],
                [5.0, 0.0],
                [5.0, 4.99],
                [4.996, 4.995],
                [4.99, 5.0],
                [0.0, 5.0],
            ],
        ];
        for ring in rings {
            let want = tidied(ring.clone());
            assert!(want.len() < ring.len());
            for start in 0..ring.len() {
                let mut turned = ring.clone();
                turned.rotate_left(start);
                assert_eq!(tidied(turned.clone()), want);
                turned.reverse();
                assert_eq!(tidied(turned), want);
            }
        }
    }

    #[test]
    fn needles_and_collapsed_rings_go() {
        // A needle in a ring of four leaves no ring.
        assert!(tidied(vec![[0.0, 0.0], [5.0, 0.0], [9.0, 0.0], [5.0, 0.002]]).len() < 3);
        let square = vec![[0.0, 0.0], [5.0, 0.0], [5.0, 5.0], [0.0, 5.0]];
        let mut f = Footprint {
            outer: square.clone(),
            holes: vec![vec![[1.0, 1.0], [1.0, 1.005], [1.005, 1.0]]],
            fields: Vec::new(),
            feature: 0,
        };
        assert!(usable(&mut f) && f.holes.is_empty() && f.outer == square);
        for outer in [
            vec![[0.0, 0.0], [0.005, 0.0], [0.0, 0.005]],
            vec![[0.0, 0.0], [5.0, 0.0], [9.0, 0.0]],
        ] {
            f.outer = outer;
            assert!(!usable(&mut f));
        }
    }
}
