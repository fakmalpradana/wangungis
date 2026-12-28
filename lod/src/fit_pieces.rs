//! Fitting a roof of several parts to points: the footprint is split by
//! straight cuts along its main directions, each part gets the flat, shed,
//! gable or hip roof that explains its points, and the parts become one solid.
//! Method and constants: `docs/research/atap-banyak-bagian.md`.

use std::collections::BTreeMap;

use crate::fit::{coverage, inside, median, roof_heights};
use crate::polygon::layout;
use crate::{
    FitError, MIN_COVERAGE, MIN_POINTS, MIN_SIDE_M, Polyhedron, RECT_TOL_M, RoofKind, RoofPiece,
    roof_solid_pieces,
};

/// Grid (m) on which only the highest points are kept, and smallest cell that
/// one point stands for in the search.
const CELL_M: f64 = 0.5;
/// A point farther than this (m) under the highest of its cell is a wall,
/// window or ground return, not roof.
const TOP_BAND_M: f64 = 0.7;
/// The search cells are made larger so that there are about this many at most.
const MAX_CELLS: f64 = 1200.0;
/// Largest share of one cell's residual (m) in a cost.
const RESIDUAL_CAP_M: f64 = 0.6;
/// Cost a cut has to save before it is made. Measured on two cities,
/// `docs/research/atap-banyak-bagian.md`.
const SPLIT_PENALTY: f64 = 20.0;
/// When no solid can be built, the penalty grows by this factor...
const PENALTY_GROWTH: f64 = 4.0;
/// ...for this many rounds in all.
const ROUNDS: usize = 3;
/// Small changes of heights and cuts tried in each round.
const NUDGES: u32 = 8;
/// Height step (m) and cut shift (m) of one nudge.
const NUDGE_Z_M: f64 = 0.006;
const NUDGE_XY_M: f64 = 0.07;
/// Fewest search cells on each side of a cut.
const MIN_PART_CELLS: usize = 8;
/// Cuts keep this far (m) from the outermost cells, and are tried this often.
const CUT_MARGIN_M: f64 = 1.5;
const CUT_STEP_M: f64 = 0.5;
/// A cut within this distance (m) of a footprint corner goes through it.
const SNAP_M: f64 = 0.4;
/// Deepest nesting of cuts.
const MAX_DEPTH: usize = 6;
/// Every part has a flat plane this far (m) over its highest cell, so that a
/// slope cannot run away where there are no points.
const FLAT_CAP_M: f64 = 0.3;
/// Least and greatest slope of a fitted gable side; a shed stays under the
/// greatest.
const MIN_SLOPE: f64 = 0.03;
const MAX_SLOPE: f64 = 2.5;
/// Extra cost of one rank of complexity (flat 0, shed 1, gable 2, hip 4), as a
/// share of the number of cells, so the simpler roof wins a near tie.
const RANK_COST: f64 = 0.005;
/// Residual floor (m) of the reweighting, and the residual (m) past which a
/// point counts a fifth.
const WEIGHT_FLOOR_M: f64 = 0.03;
const OUTLIER_M: f64 = 1.0;
const OUTLIER_WEIGHT: f64 = 0.2;
/// Pivot under which the normal equations are singular.
const SINGULAR: f64 = 1e-9;
/// Farthest (m) a footprint may reach from its first corner to be fitted; the
/// search walks it in half metres.
const MAX_SPAN_M: f64 = 1000.0;

/// A cell's point in the frame of the main direction: `u`, `v`, `z`.
type C = [f64; 3];
/// A plane `z = q[0] + q[1] u + q[2] v`.
type Plane = [f64; 3];

/// The roof [`fit_roof_pieces`] built.
#[derive(Debug, Clone, PartialEq)]
pub struct PiecesFit {
    pub solid: Polyhedron,
    pub pieces: Vec<RoofPiece>,
    /// The kind when it is one part, else `None`.
    pub kind: Option<RoofKind>,
    /// Median of |point - roof| over the used points, against `solid`'s roof.
    pub median: f64,
    /// Its 90th percentile.
    pub p90: f64,
    pub points: usize,
}

/// A roof over one part: the lowest of `planes`.
#[derive(Clone)]
struct Roof {
    kind: RoofKind,
    planes: Vec<Plane>,
    cost: f64,
}

fn at(q: &Plane, p: &C) -> f64 {
    q[0] + q[1] * p[0] + q[2] * p[1]
}

fn residual(planes: &[Plane], p: &C) -> f64 {
    let z = planes
        .iter()
        .map(|q| at(q, p))
        .fold(f64::INFINITY, f64::min);
    (p[2] - z).abs()
}

fn total(planes: &[Plane], cells: &[C]) -> f64 {
    cells
        .iter()
        .map(|p| residual(planes, p).min(RESIDUAL_CAP_M))
        .sum()
}

/// Solves the first `n` of three normal equations.
fn solve(mut m: [[f64; 4]; 3], n: usize) -> Option<[f64; 3]> {
    for i in 0..n {
        let k = (i..n).max_by(|&a, &b| m[a][i].abs().total_cmp(&m[b][i].abs()))?;
        m.swap(i, k);
        if m[i][i].abs() < SINGULAR {
            return None;
        }
        let pivot = m[i];
        for (j, row) in m.iter_mut().enumerate().take(n) {
            if j != i {
                let f = row[i] / pivot[i];
                for c in i..4 {
                    row[c] -= f * pivot[c];
                }
            }
        }
    }
    let mut x = [0.0; 3];
    for i in 0..n {
        x[i] = m[i][3] / m[i][i];
    }
    Some(x)
}

/// Least absolute deviations of `z` on the first `n` terms of `basis`, by
/// reweighting.
fn robust(
    cells: &[C],
    n: usize,
    iterations: usize,
    basis: impl Fn(&C) -> [f64; 3],
) -> Option<[f64; 3]> {
    let mut x: Option<[f64; 3]> = None;
    for _ in 0..iterations {
        let mut m = [[0.0; 4]; 3];
        for p in cells {
            let b = basis(p);
            let w = x.map_or(1.0, |x| {
                let r = (p[2] - x[0] * b[0] - x[1] * b[1] - x[2] * b[2]).abs();
                let w = 1.0 / r.max(WEIGHT_FLOOR_M);
                if r > OUTLIER_M { w * OUTLIER_WEIGHT } else { w }
            });
            for i in 0..n {
                for j in 0..n {
                    m[i][j] += w * b[i] * b[j];
                }
                m[i][3] += w * b[i] * p[2];
            }
        }
        x = Some(solve(m, n)?);
    }
    x
}

fn range(cells: &[C], axis: usize) -> (f64, f64) {
    cells
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p[axis]), hi.max(p[axis]))
        })
}

/// From `lo` to `hi` in steps of `step`.
fn steps(lo: f64, hi: f64, step: f64) -> impl Iterator<Item = f64> {
    let n = if hi >= lo {
        ((hi - lo) / step).floor() as usize + 1
    } else {
        0
    };
    (0..n).map(move |k| lo + k as f64 * step)
}

/// A gable with its ridge at `axis = ridge`: cost, ridge height and the slopes
/// (negative) before and after it.
#[derive(Clone, Copy)]
struct Ridge {
    cost: f64,
    r: f64,
    x: [f64; 3],
}

impl Ridge {
    fn fit(cells: &[C], axis: usize, r: f64, iterations: usize) -> Option<Ridge> {
        let basis = |p: &C| [1.0, (r - p[axis]).max(0.0), (p[axis] - r).max(0.0)];
        let x = robust(cells, 3, iterations, basis)?;
        let sloped = |s: f64| s < -MIN_SLOPE && s > -MAX_SLOPE;
        (sloped(x[1]) && sloped(x[2])).then(|| {
            let cost = cells
                .iter()
                .map(|p| {
                    let b = basis(p);
                    (p[2] - x[0] - x[1] * b[1] - x[2] * b[2])
                        .abs()
                        .min(RESIDUAL_CAP_M)
                })
                .sum();
            Ridge { cost, r, x }
        })
    }

    fn best(found: impl Iterator<Item = Ridge>) -> Option<Ridge> {
        found.min_by(|a, b| a.cost.total_cmp(&b.cost))
    }

    fn planes(&self, axis: usize) -> [Plane; 2] {
        let plane = |a: f64, slope: f64| {
            let mut q = [a, 0.0, 0.0];
            q[1 + axis] = slope;
            q
        };
        let [top, before, after] = self.x;
        [
            plane(top + before * self.r, -before),
            plane(top - after * self.r, after),
        ]
    }

    /// The hip over the same ridge line with its ends at `a` and `b` on the
    /// other axis, sloped like the mean of the two sides.
    fn hip(&self, axis: usize, a: f64, b: f64) -> Vec<Plane> {
        let m = -(self.x[1] + self.x[2]) / 2.0;
        let end = |c: f64, slope: f64| {
            let mut q = [c, 0.0, 0.0];
            q[2 - axis] = slope;
            q
        };
        let mut v = self.planes(axis).to_vec();
        v.push(end(self.x[0] - m * a, m));
        v.push(end(self.x[0] + m * b, -m));
        v
    }
}

/// The cheapest of the candidates offered so far.
struct Best {
    roof: Roof,
    cells: f64,
}

impl Best {
    fn offer(&mut self, cells: &[C], kind: RoofKind, rank: f64, planes: Vec<Plane>) {
        let cost = total(&planes, cells) + rank * RANK_COST * self.cells;
        if cost < self.roof.cost {
            self.roof = Roof { kind, planes, cost };
        }
    }
}

/// The best roof over `cells` (not empty); `fine` searches more closely.
fn fit(cells: &[C], fine: bool) -> Roof {
    let iterations = if fine { 8 } else { 4 };
    let mid = median(cells.iter().map(|p| p[2]).collect());
    let mut best = Best {
        roof: Roof {
            kind: RoofKind::Flat,
            planes: vec![[mid, 0.0, 0.0]],
            cost: f64::INFINITY,
        },
        cells: cells.len() as f64,
    };
    best.offer(cells, RoofKind::Flat, 0.0, vec![[mid, 0.0, 0.0]]);
    for axis in 0..2 {
        if let Some(x) = robust(cells, 2, iterations, |p| [1.0, p[axis], 0.0])
            && x[1].abs() < MAX_SLOPE
        {
            let mut q = [x[0], 0.0, 0.0];
            q[1 + axis] = x[1];
            best.offer(cells, RoofKind::Shed, 1.0, vec![q]);
        }
    }
    for axis in 0..2 {
        gable_and_hip(cells, axis, fine, iterations, &mut best);
    }
    best.roof
}

fn gable_and_hip(cells: &[C], axis: usize, fine: bool, iterations: usize, best: &mut Best) {
    let (lo, hi) = range(cells, axis);
    let (olo, ohi) = range(cells, 1 - axis);
    if hi - lo < 2.0 {
        return;
    }
    let ridge_at = |r: f64| Ridge::fit(cells, axis, r, iterations);
    let coarse = if fine { 0.5 } else { 1.0 };
    let mut ridge = Ridge::best(steps(lo + 1.0, hi - 1.0, coarse).filter_map(ridge_at));
    if fine && let Some(g) = ridge {
        let near = (-4..=4).filter_map(|k| ridge_at(g.r + 0.1 * f64::from(k)));
        ridge = Ridge::best(ridge.into_iter().chain(near));
    }
    let Some(g) = ridge else {
        return;
    };
    best.offer(cells, RoofKind::Gable, 2.0, g.planes(axis).to_vec());

    // Hip: move the two ends in one at a time, twice over.
    let half = (olo + ohi) / 2.0;
    let step = if fine { 0.25 } else { 1.0 };
    let (mut a, mut b) = (olo, ohi);
    let cost = |a: f64, b: f64| total(&g.hip(axis, a, b), cells);
    for _ in 0..2 {
        a = steps(olo, half, step)
            .min_by(|&x, &y| cost(x, b).total_cmp(&cost(y, b)))
            .unwrap_or(a);
        b = steps(0.0, ohi - half, step)
            .map(|k| ohi - k)
            .min_by(|&x, &y| cost(a, x).total_cmp(&cost(a, y)))
            .unwrap_or(b);
    }
    let hip = g.hip(axis, a, b);
    best.offer(cells, RoofKind::Hip, 4.0, hip.clone());

    // Fit the two long sides again on the cells they own, then search the ends
    // together.
    let own: Vec<C> = cells
        .iter()
        .copied()
        .filter(|p| at(&hip[0], p).min(at(&hip[1], p)) <= at(&hip[2], p).min(at(&hip[3], p)))
        .collect();
    if own.len() < MIN_PART_CELLS {
        return;
    }
    let near =
        (-4..=4).filter_map(|k| Ridge::fit(&own, axis, g.r + 0.25 * f64::from(k), iterations));
    let Some(g) = Ridge::best(near) else {
        return;
    };
    let step = if fine { 0.5 } else { 1.5 };
    let ends = steps(olo, half, step)
        .flat_map(|a| steps(0.0, ohi - half, step).map(move |k| (a, ohi - k)))
        .map(|(a, b)| g.hip(axis, a, b))
        .map(|v| (total(&v, cells), v))
        .min_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((_, v)) = ends {
        best.offer(cells, RoofKind::Hip, 4.0, v);
    }
}

/// A part of the plan in the frame of the main direction.
struct Leaf {
    lo: [f64; 2],
    hi: [f64; 2],
    roof: Roof,
    /// Highest cell.
    top: f64,
}

/// The cells before and after `axis = c`.
fn sides(cells: &[C], axis: usize, c: f64) -> Option<(Vec<C>, Vec<C>)> {
    let (l, r): (Vec<C>, Vec<C>) = cells.iter().partition(|p| p[axis] < c);
    (l.len() >= MIN_PART_CELLS && r.len() >= MIN_PART_CELLS).then_some((l, r))
}

/// Cost of the two parts a cut would leave.
fn cut_cost(cells: &[C], axis: usize, c: f64) -> f64 {
    sides(cells, axis, c).map_or(f64::INFINITY, |(l, r)| {
        fit(&l, false).cost + fit(&r, false).cost
    })
}

/// Splits greedily while a cut saves more than `penalty`.
fn split(
    cells: Vec<C>,
    lo: [f64; 2],
    hi: [f64; 2],
    penalty: f64,
    depth: usize,
    corners: &[[f64; 2]],
    out: &mut Vec<Leaf>,
) {
    let whole = fit(&cells, true);
    let mut best: Option<(f64, usize, f64)> = None;
    if depth < MAX_DEPTH && cells.len() >= 2 * MIN_PART_CELLS && whole.cost > penalty {
        let quick = fit(&cells, false).cost.min(whole.cost);
        for axis in 0..2 {
            let (a, b) = range(&cells, axis);
            for c in steps(a + CUT_MARGIN_M, b - CUT_MARGIN_M, CUT_STEP_M) {
                let cost = cut_cost(&cells, axis, c);
                if cost.is_finite() && best.is_none_or(|q| cost < q.0) {
                    best = Some((cost, axis, c));
                }
            }
        }
        best = best.filter(|b| b.0 + penalty <= quick);
    }
    if let Some((cost, axis, mut c)) = best {
        // Refine, then go through a corner if one is close.
        let (mut low, found) = (cost, c);
        for k in [-CUT_STEP_M / 2.0, CUT_STEP_M / 2.0] {
            let s = cut_cost(&cells, axis, found + k);
            if s < low {
                (low, c) = (s, found + k);
            }
        }
        let corner = corners
            .iter()
            .map(|p| p[axis])
            .min_by(|a, b| (a - c).abs().total_cmp(&(b - c).abs()));
        if let Some(s) = corner
            && (s - c).abs() < SNAP_M
            && sides(&cells, axis, s).is_some()
        {
            c = s;
        }
        if let Some((l, r)) = sides(&cells, axis, c) {
            let (mut mid_hi, mut mid_lo) = (hi, lo);
            (mid_hi[axis], mid_lo[axis]) = (c, c);
            split(l, lo, mid_hi, penalty, depth + 1, corners, out);
            split(r, mid_lo, hi, penalty, depth + 1, corners, out);
            return;
        }
    }
    let top = cells.iter().map(|p| p[2]).fold(f64::NEG_INFINITY, f64::max);
    out.push(Leaf {
        lo,
        hi,
        roof: whole,
        top,
    });
}

/// The frame of the main direction: `u`, `v` about `origin`.
struct Frame {
    origin: [f64; 2],
    cos: f64,
    sin: f64,
}

impl Frame {
    /// The direction of the outline's sides modulo 90 degrees, each weighted by
    /// its length squared.
    fn of(outline: &[[f64; 2]]) -> Frame {
        let (mut s, mut c) = (0.0, 0.0);
        for k in 0..outline.len() {
            let (p, q) = (outline[k], outline[(k + 1) % outline.len()]);
            let d = [q[0] - p[0], q[1] - p[1]];
            let l = d[0].hypot(d[1]);
            let a = 4.0 * d[1].atan2(d[0]);
            s += l * l * a.sin();
            c += l * l * a.cos();
        }
        let (sin, cos) = (s.atan2(c) / 4.0).sin_cos();
        Frame {
            origin: outline[0],
            cos,
            sin,
        }
    }

    fn uv(&self, p: [f64; 2]) -> [f64; 2] {
        let d = [p[0] - self.origin[0], p[1] - self.origin[1]];
        [
            d[0] * self.cos + d[1] * self.sin,
            d[1] * self.cos - d[0] * self.sin,
        ]
    }

    fn xy(&self, u: f64, v: f64) -> [f64; 2] {
        [
            self.origin[0] + u * self.cos - v * self.sin,
            self.origin[1] + u * self.sin + v * self.cos,
        ]
    }

    fn plane_xy(&self, q: &Plane) -> Plane {
        let x = q[1] * self.cos - q[2] * self.sin;
        let y = q[1] * self.sin + q[2] * self.cos;
        [q[0] - x * self.origin[0] - y * self.origin[1], x, y]
    }

    /// The leaves as parts, cut off at `lo`..`hi`, with the flat cap; a nudge
    /// other than 0 moves heights and cuts a little, to get past a solid that
    /// could not be built.
    fn pieces(&self, leaves: &[Leaf], lo: [f64; 2], hi: [f64; 2], nudge: u32) -> Vec<RoofPiece> {
        let shift = f64::from(nudge / 2) * NUDGE_XY_M;
        leaves
            .iter()
            .enumerate()
            .map(|(i, leaf)| {
                let jitter = |k: usize| {
                    // A different, repeatable step per part and nudge.
                    let s = (i * 7 + k * 3 + nudge as usize * 5) % 11;
                    f64::from(nudge) * (s as f64 - 5.0) * NUDGE_Z_M
                };
                let a: [f64; 2] = std::array::from_fn(|k| (leaf.lo[k] + shift).max(lo[k]));
                let b: [f64; 2] = std::array::from_fn(|k| (leaf.hi[k] + shift).min(hi[k]));
                let mut planes: Vec<Plane> = leaf
                    .roof
                    .planes
                    .iter()
                    .map(|q| self.plane_xy(&[q[0] + jitter(0), q[1], q[2]]))
                    .collect();
                planes.push([leaf.top + FLAT_CAP_M + jitter(1), 0.0, 0.0]);
                RoofPiece {
                    quad: [
                        self.xy(a[0], a[1]),
                        self.xy(b[0], a[1]),
                        self.xy(b[0], b[1]),
                        self.xy(a[0], b[1]),
                    ],
                    planes,
                }
            })
            .collect()
    }
}

/// One point of median height per square cell of side `size`.
fn medians(points: &[C], size: f64) -> Vec<C> {
    let mut cells: BTreeMap<(i64, i64), Vec<C>> = BTreeMap::new();
    for p in points {
        let k = ((p[0] / size).floor() as i64, (p[1] / size).floor() as i64);
        cells.entry(k).or_default().push(*p);
    }
    cells
        .into_values()
        .filter_map(|mut v| {
            v.sort_by(|a, b| a[2].total_cmp(&b[2]));
            v.get(v.len() / 2).copied()
        })
        .collect()
}

/// The points within [`TOP_BAND_M`] of the highest in their cell.
fn highest(points: &[C]) -> Vec<C> {
    let key = |p: &C| {
        (
            (p[0] / CELL_M).floor() as i64,
            (p[1] / CELL_M).floor() as i64,
        )
    };
    let mut top: BTreeMap<(i64, i64), f64> = BTreeMap::new();
    for p in points {
        let e = top.entry(key(p)).or_insert(p[2]);
        *e = e.max(p[2]);
    }
    points
        .iter()
        .filter(|p| p[2] >= top[&key(p)] - TOP_BAND_M)
        .copied()
        .collect()
}

/// The points that count over `rings`, as for [`crate::fit_roof`] before it
/// thins them.
fn over(rings: &[Vec<[f64; 2]>], base_z: f64, points: &[[f64; 3]]) -> Vec<[f64; 3]> {
    let min_z = base_z + MIN_SIDE_M + RECT_TOL_M;
    points
        .iter()
        .filter(|p| p.iter().all(|c| c.is_finite()) && p[2] > min_z && inside(rings, [p[0], p[1]]))
        .copied()
        .collect()
}

/// |point - roof| against the roof faces of `solid`, ascending.
fn distances(solid: &Polyhedron, used: &[[f64; 3]]) -> Vec<f64> {
    let mut off: Vec<f64> = roof_heights(solid, used)
        .into_iter()
        .zip(used)
        .filter_map(|(z, p)| z.map(|z| (p[2] - z).abs()))
        .collect();
    off.sort_by(f64::total_cmp);
    off
}

/// [`PiecesFit::median`] for any `solid` over `rings`: the median of
/// |point - roof| over all the points that count (none are thinned away), so two
/// roofs can be compared. `None` if no point counts.
pub fn roof_median(
    rings: &[Vec<[f64; 2]>],
    base_z: f64,
    solid: &Polyhedron,
    points: &[[f64; 3]],
) -> Option<f64> {
    let off = distances(solid, &over(rings, base_z, points));
    (!off.is_empty()).then(|| median(off))
}

/// Splits the footprint into parts that fit `points`, and builds the solid.
/// `rings`, `base_z` and the points that count are as for [`crate::fit_roof`].
/// `accept` may refuse a solid (a kernel check, say); then the next try is
/// made: small nudges of the same parts, then fewer parts. Deterministic.
///
/// Errors are those of [`crate::fit_roof`]; `NoFit` also covers a footprint
/// that is not simple or reaches over 1 km from its first corner.
pub fn fit_roof_pieces(
    rings: &[Vec<[f64; 2]>],
    base_z: f64,
    points: &[[f64; 3]],
    mut accept: impl FnMut(&Polyhedron) -> bool,
) -> Result<PiecesFit, FitError> {
    let used = over(rings, base_z, points);
    if used.len() < MIN_POINTS {
        return Err(FitError::TooFewPoints);
    }
    let l = layout(rings).map_err(|_| FitError::NoFit)?;
    let frame = Frame::of(&l.ring(0));
    let corners: Vec<[f64; 2]> = l.pts.iter().map(|&p| frame.uv(p)).collect();
    if corners
        .iter()
        .flatten()
        .any(|c| !c.is_finite() || c.abs() > MAX_SPAN_M)
    {
        return Err(FitError::NoFit);
    }
    // After the bounds: it walks the footprint row by row.
    if coverage(rings, &used) < MIN_COVERAGE {
        return Err(FitError::LowCoverage);
    }
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in &corners {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k] - 1.0);
            hi[k] = hi[k].max(p[k] + 1.0);
        }
    }
    let area: f64 = (0..l.pts.len())
        .map(|i| {
            let (a, b) = (corners[i], corners[l.next[i]]);
            (a[0] * b[1] - a[1] * b[0]) / 2.0
        })
        .sum();
    let uv: Vec<C> = used
        .iter()
        .map(|p| {
            let q = frame.uv([p[0], p[1]]);
            [q[0], q[1], p[2]]
        })
        .collect();
    let size = (area.abs() / MAX_CELLS).sqrt().max(CELL_M);
    let cells = medians(&highest(&uv), size);

    let mut penalty = SPLIT_PENALTY;
    for _ in 0..ROUNDS {
        let mut leaves = Vec::new();
        let all = ([-MAX_SPAN_M * 4.0; 2], [MAX_SPAN_M * 4.0; 2]);
        split(
            cells.clone(),
            all.0,
            all.1,
            penalty,
            0,
            &corners,
            &mut leaves,
        );
        for nudge in 0..NUDGES {
            let pieces = frame.pieces(&leaves, lo, hi, nudge);
            let Ok(solid) = roof_solid_pieces(rings, base_z, &pieces) else {
                continue;
            };
            if !accept(&solid) {
                continue;
            }
            let off = distances(&solid, &used);
            if off.is_empty() {
                continue;
            }
            return Ok(PiecesFit {
                kind: match &leaves[..] {
                    [one] => Some(one.roof.kind),
                    _ => None,
                },
                median: median(off.clone()),
                p90: off[(off.len() - 1) * 9 / 10],
                points: used.len(),
                solid,
                pieces,
            });
        }
        penalty *= PENALTY_GROWTH;
    }
    Err(FitError::NoFit)
}
