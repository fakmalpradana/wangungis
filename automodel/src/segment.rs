//! Buildings from the class 6 points: a raster of roof heights, cut into regions
//! at height steps and roof valleys, then one outline per region. See `SPEC.md`.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, VecDeque};
use std::path::Path;
use std::time::Instant;

use wangungis_pointcloud::{CloudFile, Progress, import_las};

use crate::shape::{self, CELL, GROUND, MAX_CELLS, OTHER, ROAD, Raster};
use crate::{Building, ProjectInfo, Pt, Result, Shape, building_dir, write_json, write_points};

/// Highest roof height step between two neighbouring cells of one roof, m: a
/// 58 degree roof still passes.
const STEP: f32 = 0.9;
/// Two roof tops stay apart when the lower one stands this far above the saddle
/// between them, m: touching gables split, ripples and tiles do not.
const PROMINENCE: f32 = 0.9;
/// Touching regions with a median step under this (m) across their border may
/// be one roof; together they must cover a regular outline this much better
/// (intersection over union), and stay under this area (m2).
const SOFT_STEP: f32 = 1.2;
const MERGE_GAIN: f64 = 0.05;
const MAX_MERGED: f64 = 250.0;
/// Largest share of an outline that may lie on a larger one.
const MAX_OVERLAPPED: f64 = 0.15;
/// Sample spacing of the overlap between outlines, m.
const SAMPLE: f64 = 0.25;
/// Passes of the 5 x 5 majority filter over the region borders.
const STRAIGHTEN_PASSES: usize = 2;
/// A lone point this far above the next one in its cell is a spike, m.
const SPIKE: f32 = 1.0;
/// Largest hole without any point that is filled as dark roof, cells (400 m2),
/// and the passes that smooth its height.
const VOID_CELLS: usize = 1600;
const SMOOTH_PASSES: usize = 100;
/// Regions smaller or thinner than these go to a neighbour: square meters, and
/// mean width (twice the area over the perimeter), m.
const MIN_AREA: f64 = 12.0;
const MIN_WIDTH: f64 = 1.5;
/// Lowest roof of a building over the ground, m.
const MIN_HEIGHT: f32 = 2.0;
/// Share of a building that a 2.5 m disc must fit into: walls and walkways do not.
const WIDE_SHARE: f64 = 0.4;
const DISC: isize = 2;
/// Roof points this far outside an outline still belong to its building (walls), m.
const GROW: f64 = 1.0;
/// Height of the rows that number the buildings, m.
const ROW: f64 = 25.0;
/// Farthest a point may lie from the project's zero, m, along x, y and z.
const MAX_COORD: f32 = 100_000.0;

/// The points of a cloud that segmentation reads, project-local meters, none with
/// a negative x or y.
#[derive(Default)]
pub struct Cloud {
    /// Class 6.
    pub roof: Vec<Pt>,
    /// Classes 2 and 11.
    pub ground: Vec<[f32; 3]>,
    pub road: Vec<[f32; 3]>,
    /// Where any other point is.
    pub other: Vec<[f32; 2]>,
}

/// What [`find`] made.
pub struct Found {
    pub raster: Raster,
    /// Each building with its points, in id order.
    pub buildings: Vec<(Building, Vec<Pt>)>,
    /// Regions left out: too small, too low, too narrow or without an outline.
    pub dropped: usize,
    /// Roof points on the cells of a kept building.
    pub covered: u64,
}

/// Reads the cloud, finds buildings, writes project.json, raster.bin and every
/// b/<id>/{building.json, points.bin}. Levels of an earlier run are removed.
pub fn segment(las: &Path, work: &Path) -> Result<ProjectInfo> {
    let start = Instant::now();
    let las = std::path::absolute(las)?;
    std::fs::create_dir_all(work)?;
    let (cloud, epsg, origin, points) = read(&las, &work.join("survey.wpc"), None)?;
    let found = find(&cloud)?;
    drop(cloud);

    found.raster.save(work)?;
    let ids = write_buildings(work, &found.buildings)?;
    let info = ProjectInfo {
        las,
        epsg,
        origin,
        buildings: ids,
        points,
        covered: found.covered,
        seconds: start.elapsed().as_secs_f64(),
        footprints: None,
        skipped: Vec::new(),
        unusable: 0,
    };
    write_json(&work.join("project.json"), &info)?;
    eprintln!(
        "{} buildings, {} regions left out, {:.1} m2 of outlines overlap",
        info.buildings.len(),
        found.dropped,
        overlap(found.buildings.iter().map(|b| &b.0))
    );
    Ok(info)
}

/// Writes every b/<id>/{building.json, points.bin}, without older levels.
/// Returns the ids.
pub(crate) fn write_buildings(work: &Path, buildings: &[(Building, Vec<Pt>)]) -> Result<Vec<u32>> {
    let mut ids = Vec::new();
    for (building, near) in buildings {
        let dir = building_dir(work, building.id);
        std::fs::create_dir_all(&dir)?;
        for lod in 1..=3 {
            for ext in ["hew", "json"] {
                match std::fs::remove_file(dir.join(format!("lod{lod}.{ext}"))) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                    _ => {}
                }
            }
        }
        write_json(&dir.join("building.json"), building)?;
        write_points(work, building.id, near)?;
        ids.push(building.id);
    }
    Ok(ids)
}

/// The cloud through the import cache, with its EPSG, origin and class 6 count.
/// `fallback` is the EPSG code of a cloud that has none.
pub(crate) fn read(
    las: &Path,
    cache: &Path,
    fallback: Option<u32>,
) -> Result<(Cloud, u32, [f64; 3], u64)> {
    import_las(las, cache, None, &Progress::default())?;
    let mut file = CloudFile::open(cache)?;
    let epsg = file
        .info
        .epsg
        .or(fallback)
        .ok_or("the cloud has no EPSG code")?;
    let origin = [file.info.min[0].floor(), file.info.min[1].floor(), 0.0];
    let mut cloud = Cloud::default();
    for n in 0..file.info.chunks.len() {
        let chunk = file.info.chunks[n];
        for q in file.read(n, 0, chunk.count)? {
            let w = chunk.world(&q);
            let p = [0, 1, 2].map(|k| (w[k] - origin[k]) as f32);
            // Quantisation can put a point a hair outside the bounds.
            let p = [p[0].max(0.0), p[1].max(0.0), p[2]];
            match q.pos[3] {
                6 => cloud.roof.push(Pt {
                    p,
                    rgb: [q.color[0], q.color[1], q.color[2]],
                }),
                2 => cloud.ground.push(p),
                11 => cloud.road.push(p),
                _ => cloud.other.push([p[0], p[1]]),
            }
        }
    }
    let points = cloud.roof.len() as u64;
    Ok((cloud, epsg, origin, points))
}

/// The buildings of the points.
pub fn find(cloud: &Cloud) -> Result<Found> {
    let mut raster = rasterize(cloud)?;
    let filled = fill_voids(&mut raster);
    let region = connected(&raster, &straighten(&raster, watershed(&raster)));
    let region = merge_small(&raster, region);
    let region = merge_regular(&raster, region, &filled);
    let mut dropped = label(&mut raster, &region);

    let n = raster.w * raster.h;
    let mut cells: Vec<Vec<usize>> = Vec::new();
    for i in 0..n {
        let id = raster.label[i] as usize;
        if id > 0 {
            cells.resize_with(cells.len().max(id), Vec::new);
            cells[id - 1].push(i);
        }
    }
    let by_cell = ByCell::new(&raster, &cloud.roof);
    let at = |i: usize| by_cell.on(i).iter().map(|&k| cloud.roof[k as usize]);

    let blocks = shape::block_directions(&raster, &cells);
    let outline_of = |k: usize| {
        let points: Vec<Pt> = cells[k].iter().flat_map(|&i| at(i)).collect();
        shape::outline(&raster, k as u32 + 1, &cells[k], &points, blocks[k], None).ok()
    };
    // Each building on its own, so all cores work; joined again in id order.
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut made: Vec<(usize, Option<Building>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|t| {
                let (outline_of, n) = (&outline_of, cells.len());
                scope.spawn(move || {
                    (t..n)
                        .step_by(threads)
                        .map(|k| (k, outline_of(k)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect::<Vec<_>>()
            .concat()
    });
    made.sort_by_key(|m| m.0);
    let mut failed: Vec<usize> = made.iter().filter(|m| m.1.is_none()).map(|m| m.0).collect();
    let mut buildings: Vec<Building> = made.into_iter().filter_map(|m| m.1).collect();
    let gone = settle(&mut buildings, |b| {
        let i = b.id as usize - 1;
        let points: Vec<Pt> = cells[i].iter().flat_map(|&i| at(i)).collect();
        let free = Some(Shape::Free);
        shape::outline(&raster, b.id, &cells[i], &points, blocks[i], free).ok()
    });
    failed.extend(gone.iter().map(|&id| id as usize - 1));
    let covered = buildings
        .iter()
        .flat_map(|b| &cells[b.id as usize - 1])
        .map(|&i| by_cell.on(i).len() as u64)
        .sum();
    let buildings = buildings
        .into_iter()
        .map(|b| {
            let points = near(&raster, &b, at);
            (b, points)
        })
        .collect();
    for &k in &failed {
        for &i in &cells[k] {
            raster.label[i] = 0;
        }
    }
    dropped += failed.len();
    Ok(Found {
        raster,
        buildings,
        dropped,
        covered,
    })
}

/// Roof points by the cell they are on.
pub(crate) struct ByCell {
    /// `point[first[i]..first[i + 1]]` are on cell `i`.
    first: Vec<usize>,
    point: Vec<u32>,
}

impl ByCell {
    pub(crate) fn new(raster: &Raster, roof: &[Pt]) -> ByCell {
        let n = raster.w * raster.h;
        let cell_of = |q: &Pt| raster.at([q.p[0] as f64, q.p[1] as f64]);
        let mut first = vec![0usize; n + 1];
        for q in roof {
            if let Some(i) = cell_of(q) {
                first[i + 1] += 1;
            }
        }
        for i in 0..n {
            first[i + 1] += first[i];
        }
        let mut point = vec![0u32; first[n]];
        let mut next = first.clone();
        for (k, q) in roof.iter().enumerate() {
            if let Some(i) = cell_of(q) {
                point[next[i]] = k as u32;
                next[i] += 1;
            }
        }
        ByCell { first, point }
    }

    /// Indices of the roof points on cell `i`.
    pub(crate) fn on(&self, i: usize) -> &[u32] {
        &self.point[self.first[i]..self.first[i + 1]]
    }
}

/// An outline that lies on a larger one follows its own cells instead (`free`);
/// if it still does, or has no free outline, it goes. Returns the ids removed.
fn settle(buildings: &mut Vec<Building>, free: impl Fn(&Building) -> Option<Building>) -> Vec<u32> {
    let mut gone = Vec::new();
    for k in overlapped(buildings) {
        match free(&buildings[k]) {
            Some(better) => buildings[k] = better,
            None => gone.push(buildings[k].id),
        }
    }
    buildings.retain(|b| !gone.contains(&b.id));
    // Without those already gone: they no longer cover anything.
    let still: Vec<u32> = overlapped(buildings)
        .into_iter()
        .map(|k| buildings[k].id)
        .collect();
    buildings.retain(|b| !still.contains(&b.id));
    gone.extend(still);
    gone
}

/// The outlines (by index) more than [`MAX_OVERLAPPED`] of which lies on one
/// larger outline.
fn overlapped(buildings: &[Building]) -> Vec<usize> {
    let mut samples: Vec<((i32, i32), u32)> = Vec::new();
    let mut count = vec![0u32; buildings.len()];
    for (k, b) in buildings.iter().enumerate() {
        for_inside(b, |at| {
            samples.push((at, k as u32));
            count[k] += 1;
        });
    }
    samples.sort_unstable();
    let mut shared: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    for same in samples.chunk_by(|a, b| a.0 == b.0) {
        for (n, &(_, a)) in same.iter().enumerate() {
            for &(_, b) in &same[n + 1..] {
                let smaller = if count[a as usize] <= count[b as usize] {
                    (a, b)
                } else {
                    (b, a)
                };
                *shared.entry(smaller).or_default() += 1;
            }
        }
    }
    let mut out: Vec<usize> = shared
        .into_iter()
        .filter(|&((a, _), n)| n as f64 > MAX_OVERLAPPED * count[a as usize] as f64)
        .map(|((a, _), _)| a as usize)
        .collect();
    out.dedup();
    out
}

/// `f` for every [`SAMPLE`] spaced point inside the outline.
fn for_inside(b: &Building, mut f: impl FnMut((i32, i32))) {
    let rings: Vec<&Vec<[f64; 2]>> = std::iter::once(&b.outer).chain(&b.holes).collect();
    let range = |k: usize| {
        let v = b.outer.iter().map(|p| p[k]);
        let lo = v.clone().fold(f64::MAX, f64::min);
        let hi = v.fold(f64::MIN, f64::max);
        (lo / SAMPLE).floor() as i32..(hi / SAMPLE).ceil() as i32
    };
    for y in range(1) {
        for x in range(0) {
            let p = [(x as f64 + 0.5) * SAMPLE, (y as f64 + 0.5) * SAMPLE];
            if shape::contains(&rings, p) {
                f((x, y));
            }
        }
    }
}

/// The roof points inside the outline grown by [`GROW`].
pub(crate) fn near<I: Iterator<Item = Pt>>(
    r: &Raster,
    b: &Building,
    at: impl Fn(usize) -> I,
) -> Vec<Pt> {
    let mut lo = [f64::MAX; 2];
    let mut hi = [f64::MIN; 2];
    for p in &b.outer {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k] - GROW);
            hi[k] = hi[k].max(p[k] + GROW);
        }
    }
    let cell = |v: f64, n: usize| ((v / CELL).floor().max(0.0) as usize).min(n - 1);
    let rings: Vec<&Vec<[f64; 2]>> = std::iter::once(&b.outer).collect();
    let mut out = Vec::new();
    for y in cell(lo[1], r.h)..=cell(hi[1], r.h) {
        for x in cell(lo[0], r.w)..=cell(hi[0], r.w) {
            out.extend(at(y * r.w + x).filter(|q| {
                let p = [q.p[0] as f64, q.p[1] as f64];
                shape::contains(&rings, p)
                    || (0..b.outer.len()).any(|k| {
                        let (s, t) = (b.outer[k], b.outer[(k + 1) % b.outer.len()]);
                        shape::segment_distance(p, s, t) <= GROW
                    })
            }));
        }
    }
    out
}

/// Square meters covered by more than one outline, sampled every 0.25 m.
pub fn overlap<'a>(buildings: impl Iterator<Item = &'a Building>) -> f64 {
    let mut inside: Vec<(i32, i32)> = Vec::new();
    for b in buildings {
        for_inside(b, |at| inside.push(at));
    }
    inside.sort_unstable();
    let twice = inside.chunk_by(|a, b| a == b).filter(|c| c.len() > 1);
    twice.count() as f64 * SAMPLE * SAMPLE
}

/// Cells with the highest roof height, the ground and the flags.
pub(crate) fn rasterize(cloud: &Cloud) -> Result<Raster> {
    let all = || {
        let xy = |p: &[f32; 3]| [p[0], p[1]];
        (cloud.roof.iter().map(move |q| xy(&q.p)))
            .chain(cloud.ground.iter().map(xy))
            .chain(cloud.road.iter().map(xy))
            .chain(cloud.other.iter().copied())
    };
    let mut max = [0.0f32; 2];
    for p in all() {
        // Not a number fails both tests.
        if !p.iter().all(|v| (0.0..=MAX_COORD).contains(v)) {
            return Err("a point is not finite, too far, or left of or below zero".into());
        }
        max = [max[0].max(p[0]), max[1].max(p[1])];
    }
    if cloud.roof.is_empty() {
        return Err("the cloud has no building points (class 6)".into());
    }
    let heights = cloud.roof.iter().map(|q| q.p[2]);
    let low = cloud.ground.iter().chain(&cloud.road).map(|p| p[2]);
    if !heights.chain(low).all(|z| z.abs() <= MAX_COORD) {
        return Err("a height is not finite or too large".into());
    }
    if cloud.ground.is_empty() && cloud.road.is_empty() {
        return Err("the cloud has no ground points (classes 2 and 11)".into());
    }
    // One empty cell around the data, so that outlines close.
    let [w, h] = max.map(|v| (v as f64 / CELL) as usize + 2);
    let n = w
        .checked_mul(h)
        .filter(|&n| n <= MAX_CELLS)
        .ok_or("the cloud covers too large an area")?;
    let mut r = Raster {
        w,
        h,
        top: Vec::new(),
        ground: Vec::new(),
        flags: vec![0; n],
        label: vec![0; n],
    };
    let index = |x: f32, y: f32| (y as f64 / CELL) as usize * w + (x as f64 / CELL) as usize;

    let mut highest = vec![[f32::NAN; 2]; n];
    for q in &cloud.roof {
        let t = &mut highest[index(q.p[0], q.p[1])];
        let z = q.p[2];
        if t[0].is_nan() || z > t[0] {
            *t = [z, t[0]];
        } else if t[1].is_nan() || z > t[1] {
            t[1] = z;
        }
    }
    r.top = highest
        .iter()
        .map(|&[a, b]| if a - b > SPIKE { b } else { a })
        .collect();

    let mut sum = vec![(0.0f64, 0u32); n];
    for (points, flag) in [(&cloud.ground, GROUND), (&cloud.road, ROAD)] {
        for p in points {
            let i = index(p[0], p[1]);
            sum[i].0 += p[2] as f64;
            sum[i].1 += 1;
            r.flags[i] |= flag;
        }
    }
    for p in &cloud.other {
        r.flags[index(p[0], p[1])] |= OTHER;
    }
    r.ground = sum
        .iter()
        .map(|&(z, c)| {
            if c > 0 {
                (z / c as f64) as f32
            } else {
                f32::NAN
            }
        })
        .collect();
    // Outward from the known cells, so each takes (nearly) the nearest one.
    let mut queue: VecDeque<usize> = (0..n).filter(|&i| !r.ground[i].is_nan()).collect();
    while let Some(i) = queue.pop_front() {
        for j in neighbours(i, w, h) {
            if r.ground[j].is_nan() {
                r.ground[j] = r.ground[i];
                queue.push_back(j);
            }
        }
    }
    Ok(r)
}

/// The up to four cells beside cell `i`.
fn neighbours(i: usize, w: usize, h: usize) -> impl Iterator<Item = usize> {
    let (x, y) = (i % w, i / w);
    [
        (x > 0).then(|| i - 1),
        (x + 1 < w).then(|| i + 1),
        (y > 0).then(|| i - w),
        (y + 1 < h).then(|| i + w),
    ]
    .into_iter()
    .flatten()
}

/// Gives roof heights to the holes in roofs: patches without any point (dark
/// roofs reflect nothing), and single cells with roof on all four sides.
fn fill_voids(r: &mut Raster) -> Vec<bool> {
    let (w, h) = (r.w, r.h);
    let missing: Vec<bool> = r.top.iter().map(|v| v.is_nan()).collect();
    let empty = |r: &Raster, i: usize| r.top[i].is_nan() && r.flags[i] == 0;
    let mut seen = vec![false; w * h];
    for start in 0..w * h {
        if seen[start] || !empty(r, start) {
            continue;
        }
        seen[start] = true;
        let mut patch = vec![start];
        // A patch open to the edge of the data is no hole in a roof.
        let mut edge = false;
        let (mut roof, mut else_) = (0, 0);
        let mut k = 0;
        while k < patch.len() {
            let (x, y) = (patch[k] % w, patch[k] / w);
            edge |= x == 0 || y == 0 || x + 1 == w || y + 1 == h;
            for j in neighbours(patch[k], w, h) {
                if !empty(r, j) {
                    if r.top[j].is_nan() {
                        else_ += 1;
                    } else {
                        roof += 1;
                    }
                } else if !seen[j] {
                    seen[j] = true;
                    patch.push(j);
                }
            }
            k += 1;
        }
        if edge || patch.len() > VOID_CELLS || roof <= else_ {
            continue;
        }
        let mut left = patch.clone();
        while !left.is_empty() {
            // One ring at a time, from the rim inward.
            let ring: Vec<(usize, f32)> = left
                .iter()
                .filter_map(|&i| {
                    let beside: Vec<f32> = neighbours(i, w, h)
                        .map(|j| r.top[j])
                        .filter(|v| !v.is_nan())
                        .collect();
                    (!beside.is_empty())
                        .then(|| (i, beside.iter().sum::<f32>() / beside.len() as f32))
                })
                .collect();
            if ring.is_empty() {
                break;
            }
            for (i, v) in ring {
                r.top[i] = v;
            }
            left.retain(|&i| r.top[i].is_nan());
        }
        // Stretched like a membrane between the rim: no steps or tops of its own.
        for _ in 0..SMOOTH_PASSES {
            for &i in &patch {
                let (mut sum, mut n) = (0.0, 0);
                for j in neighbours(i, w, h) {
                    if !r.top[j].is_nan() {
                        sum += r.top[j];
                        n += 1;
                    }
                }
                if n > 0 {
                    r.top[i] = sum / n as f32;
                }
            }
        }
    }
    let single: Vec<(usize, f32)> = (0..w * h)
        .filter(|&i| r.top[i].is_nan())
        .filter_map(|i| {
            let beside: Vec<f32> = neighbours(i, w, h)
                .map(|j| r.top[j])
                .filter(|v| !v.is_nan())
                .collect();
            (beside.len() == 4).then(|| (i, beside.iter().sum::<f32>() / 4.0))
        })
        .collect();
    for (i, v) in single {
        r.top[i] = v;
    }
    missing
        .iter()
        .zip(&r.top)
        .map(|(&was, v)| was && !v.is_nan())
        .collect()
}

fn root(parent: &mut [u32], mut i: u32) -> u32 {
    while parent[i as usize] != i {
        parent[i as usize] = parent[parent[i as usize] as usize];
        i = parent[i as usize];
    }
    i
}

/// A region number (from 1) per roof cell: flooding from the roof tops down,
/// neighbours joined only without a height step, two tops joined only when the
/// saddle between them is shallow.
fn watershed(r: &Raster) -> Vec<u32> {
    let (w, h) = (r.w, r.h);
    let level = |i: usize| !r.top[i].is_nan();
    let joined = |i: usize, j: usize| (r.top[i] - r.top[j]).abs() <= STEP;
    // 3 x 3 mean over the cells of the same roof, against ripples.
    let smooth: Vec<f32> = (0..w * h)
        .map(|i| {
            if !level(i) {
                return f32::NAN;
            }
            let (x, y) = (i % w, i / w);
            let (mut sum, mut n) = (0.0, 0);
            for v in y.saturating_sub(1)..(y + 2).min(h) {
                for u in x.saturating_sub(1)..(x + 2).min(w) {
                    let j = v * w + u;
                    if level(j) && joined(i, j) {
                        sum += r.top[j];
                        n += 1;
                    }
                }
            }
            sum / n as f32
        })
        .collect();
    let mut order: Vec<usize> = (0..w * h).filter(|&i| level(i)).collect();
    order.sort_by(|&a, &b| smooth[b].total_cmp(&smooth[a]).then(a.cmp(&b)));

    let mut basin = vec![0u32; w * h];
    let mut parent = vec![0u32];
    let mut peak = vec![0.0f32];
    for i in order {
        let mut beside: Vec<(f32, u32)> = neighbours(i, w, h)
            .filter(|&j| basin[j] != 0 && joined(i, j))
            .map(|j| (smooth[j], basin[j]))
            .collect();
        beside.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let Some(&(_, first)) = beside.first() else {
            basin[i] = parent.len() as u32;
            parent.push(basin[i]);
            peak.push(smooth[i]);
            continue;
        };
        basin[i] = first;
        for &(_, other) in &beside[1..] {
            let (a, b) = (root(&mut parent, first), root(&mut parent, other));
            if a != b && peak[a as usize].min(peak[b as usize]) - smooth[i] < PROMINENCE {
                parent[b as usize] = a;
                peak[a as usize] = peak[a as usize].max(peak[b as usize]);
            }
        }
    }
    basin
        .iter()
        .map(|&b| if b == 0 { 0 } else { root(&mut parent, b) })
        .collect()
}

/// Each cell takes the region most common around it, among the cells of its own
/// height: borders between roofs lose their teeth, steps stay where they are.
fn straighten(r: &Raster, mut region: Vec<u32>) -> Vec<u32> {
    for _ in 0..STRAIGHTEN_PASSES {
        let before = region.clone();
        for i in (0..before.len()).filter(|&i| before[i] != 0) {
            let (x, y) = (i % r.w, i / r.w);
            let mut around: BTreeMap<u32, usize> = BTreeMap::new();
            for v in y.saturating_sub(2)..(y + 3).min(r.h) {
                for u in x.saturating_sub(2)..(x + 3).min(r.w) {
                    let j = v * r.w + u;
                    if before[j] != 0 && (r.top[i] - r.top[j]).abs() <= STEP {
                        *around.entry(before[j]).or_default() += 1;
                    }
                }
            }
            let own = around.get(&before[i]).copied().unwrap_or(0);
            if let Some((&most, &n)) = around.iter().max_by_key(|&(&a, &n)| (n, Reverse(a)))
                && n > own
            {
                region[i] = most;
            }
        }
    }
    region
}

/// A new number (from 1) for every 4-connected part of every region: straightening
/// can cut a region in two.
fn connected(r: &Raster, region: &[u32]) -> Vec<u32> {
    let mut out = vec![0u32; region.len()];
    let mut next = 0;
    let mut stack = Vec::new();
    for start in 0..region.len() {
        if region[start] == 0 || out[start] != 0 {
            continue;
        }
        next += 1;
        out[start] = next;
        stack.push(start);
        while let Some(i) = stack.pop() {
            for j in neighbours(i, r.w, r.h) {
                if region[j] == region[i] && out[j] == 0 {
                    out[j] = next;
                    stack.push(j);
                }
            }
        }
    }
    out
}

/// Gives each small or thin region to the neighbour it shares the longest border with.
fn merge_small(r: &Raster, mut region: Vec<u32>) -> Vec<u32> {
    let count = region.iter().max().map_or(0, |&m| m as usize) + 1;
    let mut cells = vec![0usize; count];
    let mut edges = vec![0usize; count];
    let mut beside: Vec<BTreeMap<u32, usize>> = vec![BTreeMap::new(); count];
    for i in 0..region.len() {
        let a = region[i];
        if a == 0 {
            continue;
        }
        cells[a as usize] += 1;
        edges[a as usize] += 4;
        for j in neighbours(i, r.w, r.h) {
            let b = region[j];
            if b == a {
                edges[a as usize] -= 1;
            } else if b != 0 {
                *beside[a as usize].entry(b).or_default() += 1;
            }
        }
    }
    let small = |cells: usize, edges: usize| {
        let area = cells as f64 * CELL * CELL;
        area < MIN_AREA || 2.0 * area / (edges as f64 * CELL) < MIN_WIDTH
    };
    let mut parent: Vec<u32> = (0..count as u32).collect();
    let mut queue: BinaryHeap<Reverse<(usize, u32)>> = (1..count as u32)
        .filter(|&a| cells[a as usize] > 0)
        .map(|a| Reverse((cells[a as usize], a)))
        .collect();
    while let Some(Reverse((size, a))) = queue.pop() {
        let i = a as usize;
        // Grown or gone since it was queued.
        if parent[i] != a || cells[i] != size || !small(cells[i], edges[i]) {
            continue;
        }
        let Some((&b, &shared)) = beside[i].iter().max_by_key(|&(&b, &n)| (n, Reverse(b))) else {
            continue;
        };
        let j = b as usize;
        parent[i] = b;
        cells[j] += cells[i];
        edges[j] = (edges[j] + edges[i]).saturating_sub(2 * shared);
        for (other, n) in std::mem::take(&mut beside[i]) {
            beside[other as usize].remove(&a);
            if other != b {
                *beside[other as usize].entry(b).or_default() += n;
                *beside[j].entry(other).or_default() += n;
            }
        }
        beside[j].remove(&a);
        queue.push(Reverse((cells[j], b)));
    }
    for v in &mut region {
        if *v != 0 {
            *v = root(&mut parent, *v);
        }
    }
    region
}

/// The border two regions share: the height steps across it, and how many of
/// them are beside a filled void.
#[derive(Default)]
struct Border {
    steps: Vec<f32>,
    voids: usize,
}

impl Border {
    /// The data is mostly missing along it.
    fn in_voids(&self) -> bool {
        2 * self.voids > self.steps.len()
    }

    /// No real step: the median is small, or the data is mostly missing there.
    fn is_soft(&self) -> bool {
        let mut steps = self.steps.clone();
        steps.sort_by(f32::total_cmp);
        steps[steps.len() / 2] < SOFT_STEP || self.in_voids()
    }
}

/// A pair to merge: the gain in millionths, the pair, and both regions' versions.
type Offer = (i64, Reverse<(u32, u32)>, u32, u32);

/// Merges touching regions without a real step between them when together they
/// are clearly more regular than apart, the best gain first.
fn merge_regular(r: &Raster, mut region: Vec<u32>, filled: &[bool]) -> Vec<u32> {
    let count = region.iter().max().map_or(0, |&m| m as usize) + 1;
    let mut cells: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut beside: Vec<BTreeMap<u32, Border>> = (0..count).map(|_| BTreeMap::new()).collect();
    for i in 0..region.len() {
        let a = region[i];
        if a == 0 {
            continue;
        }
        cells[a as usize].push(i);
        for j in neighbours(i, r.w, r.h) {
            let b = region[j];
            if b != 0 && b != a {
                let border = beside[a as usize].entry(b).or_default();
                border.steps.push((r.top[i] - r.top[j]).abs());
                border.voids += usize::from(filled[i] || filled[j]);
            }
        }
    }
    let angles = shape::block_directions(r, &cells[1..]);
    let score = |own: &[usize], a: usize| shape::regularity(r, own, angles[a - 1]);
    let mut fit: Vec<f64> = (0..count)
        .map(|a| {
            if cells[a].is_empty() {
                0.0
            } else {
                score(&cells[a], a)
            }
        })
        .collect();
    let mut version = vec![0u32; count];
    let mut queue: BinaryHeap<Offer> = BinaryHeap::new();
    // Queues the pair if merging it gains enough.
    let offer = |queue: &mut BinaryHeap<_>,
                 cells: &[Vec<usize>],
                 fit: &[f64],
                 version: &[u32],
                 border: &Border,
                 a: usize,
                 b: usize| {
        let (m, n) = (cells[a].len(), cells[b].len());
        if (m + n) as f64 * CELL * CELL > MAX_MERGED || !border.is_soft() {
            return;
        }
        let mut union = [cells[a].as_slice(), &cells[b]].concat();
        union.sort_unstable();
        let big = if m >= n { a } else { b };
        let apart = (fit[a] * m as f64 + fit[b] * n as f64) / (m + n) as f64;
        let gain = score(&union, big) - apart;
        // A border through missing data carries no weight of its own.
        let least = if border.in_voids() { 0.0 } else { MERGE_GAIN };
        if gain >= least {
            let gain = (gain * 1e6) as i64;
            queue.push((gain, Reverse((a as u32, b as u32)), version[a], version[b]));
        }
    };
    for (a, around) in beside.iter().enumerate() {
        for (&b, border) in around {
            if (b as usize) > a {
                offer(&mut queue, &cells, &fit, &version, border, a, b as usize);
            }
        }
    }
    while let Some((_, Reverse((a, b)), va, vb)) = queue.pop() {
        let (i, j) = (a as usize, b as usize);
        if version[i] != va || version[j] != vb {
            continue;
        }
        let (keep, gone) = if cells[i].len() >= cells[j].len() {
            (i, j)
        } else {
            (j, i)
        };
        let moved = std::mem::take(&mut cells[gone]);
        for &c in &moved {
            region[c] = keep as u32;
        }
        cells[keep].extend(moved);
        cells[keep].sort_unstable();
        fit[keep] = score(&cells[keep], keep);
        version[keep] += 1;
        version[gone] += 1;
        for (other, border) in std::mem::take(&mut beside[gone]) {
            let o = other as usize;
            let back = beside[o].remove(&(gone as u32));
            if o == keep {
                continue;
            }
            for (from, to, border) in [(keep, o, Some(border)), (o, keep, back)] {
                if let Some(border) = border {
                    let joint = beside[from].entry(to as u32).or_default();
                    joint.steps.extend(border.steps);
                    joint.voids += border.voids;
                }
            }
        }
        beside[keep].remove(&(gone as u32));
        for (&other, border) in &beside[keep] {
            let o = other as usize;
            offer(
                &mut queue,
                &cells,
                &fit,
                &version,
                border,
                keep.min(o),
                keep.max(o),
            );
        }
    }
    region
}

/// Keeps the regions that are buildings and numbers them row by row from the
/// south-west into `r.label`. Returns how many were left out.
fn label(r: &mut Raster, region: &[u32]) -> usize {
    let mut members: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (i, &a) in region.iter().enumerate() {
        if a != 0 {
            members.entry(a).or_default().push(i);
        }
    }
    let total = members.len();
    let disc = |i: usize| {
        let (x, y) = ((i % r.w) as isize, (i / r.w) as isize);
        (-DISC..=DISC).flat_map(move |v| {
            (-DISC..=DISC)
                .filter(move |u| u * u + v * v <= DISC * DISC)
                .map(move |u| (x + u, y + v))
        })
    };
    let index = |(x, y): (isize, isize)| {
        (x >= 0 && y >= 0 && x < r.w as isize && y < r.h as isize)
            .then(|| y as usize * r.w + x as usize)
    };
    let mut wide = vec![false; region.len()];
    let mut kept: Vec<(i64, f64, f64, Vec<usize>)> = Vec::new();
    for (a, cells) in members {
        if (cells.len() as f64) * CELL * CELL < MIN_AREA {
            continue;
        }
        let mut above: Vec<f32> = cells.iter().map(|&i| r.top[i] - r.ground[i]).collect();
        above.sort_by(f32::total_cmp);
        if above[above.len() / 2] < MIN_HEIGHT {
            continue;
        }
        for &i in &cells {
            if disc(i).all(|p| index(p).is_some_and(|j| region[j] == a)) {
                for j in disc(i).filter_map(index) {
                    wide[j] = true;
                }
            }
        }
        if (cells.iter().filter(|&&i| wide[i]).count() as f64) < WIDE_SHARE * cells.len() as f64 {
            continue;
        }
        let sum = cells.iter().fold([0.0; 2], |s, &i| {
            let c = r.centre(i);
            [s[0] + c[0], s[1] + c[1]]
        });
        let [x, y] = sum.map(|v| v / cells.len() as f64);
        kept.push(((y / ROW).floor() as i64, x, y, cells));
    }
    kept.sort_by(|a, b| {
        (a.0.cmp(&b.0))
            .then(a.1.total_cmp(&b.1))
            .then(a.2.total_cmp(&b.2))
    });
    for (n, (_, _, _, cells)) in kept.iter().enumerate() {
        for &i in cells {
            r.label[i] = n as u32 + 1;
        }
    }
    total - kept.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::contains;

    fn square(id: u32, x: f64, side: f64) -> Building {
        Building {
            id,
            shape: Shape::Rect,
            outer: vec![[x, 0.0], [x + side, 0.0], [x + side, side], [x, side]],
            holes: Vec::new(),
            sides: Vec::new(),
            ground: 0.0,
            roof_mid: 3.0,
            roof_top: 3.0,
            area: side * side,
            iou: 1.0,
            density: 1.0,
            dropped: None,
            footprint: false,
            fields: BTreeMap::new(),
        }
    }

    #[test]
    fn an_outline_on_a_larger_one_is_redone_or_goes_alone() {
        // 2 lies half on 1; 3 lies half on 2 only, so it stays when 2 goes.
        let all = vec![
            square(1, 0.0, 10.0),
            square(2, 6.0, 8.0),
            square(3, 12.0, 4.0),
        ];
        assert_eq!(overlapped(&all), [1, 2]);
        let mut kept = all.clone();
        let gone = settle(&mut kept, |b| (b.id == 3).then(|| b.clone()));
        assert_eq!(gone, [2]);
        assert_eq!(kept.iter().map(|b| b.id).collect::<Vec<_>>(), [1, 3]);
        // A free outline that fits beside its neighbour is kept.
        let mut kept = all[..2].to_vec();
        assert!(settle(&mut kept, |_| Some(square(2, 10.0, 8.0))).is_empty());
        assert!(!contains(&[&kept[1].outer], [8.0, 4.0]));
    }

    #[test]
    fn a_region_cut_in_two_gets_two_numbers() {
        let r = Raster {
            w: 3,
            h: 2,
            top: vec![3.0; 6],
            ground: vec![0.0; 6],
            flags: vec![0; 6],
            label: vec![0; 6],
        };
        assert_eq!(connected(&r, &[5, 9, 5, 5, 9, 0]), [1, 2, 3, 1, 2, 0]);
    }

    #[test]
    fn a_hole_is_filled_but_not_a_gap_at_the_edge() {
        // 6 x 6 roof cells with a hole inside and a notch open to the edge.
        let (w, n) = (6, 36);
        let mut r = Raster {
            w,
            h: w,
            top: vec![4.0; n],
            ground: vec![0.0; n],
            flags: vec![0; n],
            label: vec![0; n],
        };
        for i in [2 * w + 2, 2 * w + 3, 4 * w + 5] {
            r.top[i] = f32::NAN;
        }
        let filled = fill_voids(&mut r);
        assert!(filled[2 * w + 2] && (r.top[2 * w + 3] - 4.0).abs() < 1e-3);
        assert!(!filled[4 * w + 5] && r.top[4 * w + 5].is_nan());
    }
}
