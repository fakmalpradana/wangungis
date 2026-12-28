//! Fitting a roof to points. For a fixed kind the roof height over (x, y) is
//! `eave_z + ridge_h * t(x, y)`, so each kind is a robust line fit of z on t.

use std::collections::HashSet;
use std::fmt;

use crate::{
    MIN_SIDE_M, Polyhedron, RECT_TOL_M, RoofKind, near_rectangle, newell_normal,
    roof_solid_polygon_turned, seg_dist, semantics::ROOF_BUILD_MIN_Z,
};

/// Fewest usable points.
pub const MIN_POINTS: usize = 20;
/// Least share of the footprint's 1 m cells that must hold a point.
pub const MIN_COVERAGE: f64 = 0.30;
/// Most points used by the solve; more are thinned evenly.
pub const MAX_POINTS: usize = 20_000;
/// A simpler kind wins when, on the points where it and the best kind differ,
/// its median residual is at most this much worse.
pub const SIMPLER_WINS_M: f64 = 0.05;
/// Largest share of one residual in the score that picks the best kind, so
/// far outliers weigh the same for every kind.
const SCORE_CAP_M: f64 = 1.0;
/// Least slope (tan 30 degrees) of a fitted mansard's lower part, which rises
/// 0.7 of the ridge height over 0.15 of the short side. A flatter one is no
/// mansard: it is how a flat roof with a lower strip along its edge fits.
const MANSARD_MIN_TAN: f64 = 0.577_350_269_189_625_8;

/// Tukey's cut-off in units of the residual scale.
const TUKEY_C: f64 = 4.685;
/// Median absolute deviation to standard deviation.
const MAD_SIGMA: f64 = 1.4826;
const MAX_ITER: usize = 50;
/// Least wall and ridge height of a fit: [`MIN_SIDE_M`] plus room for the
/// rounding of `base_z + height - base_z`, which the roof builder checks.
const MIN_RISE_M: f64 = MIN_SIDE_M + RECT_TOL_M;
/// Rows of the coverage grid beyond which the footprint is not a building.
const MAX_ROWS: f64 = 1e5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoofFit {
    pub kind: RoofKind,
    pub eave_z: f64,
    /// 0 for a flat roof.
    pub ridge_h: f64,
    /// Quarter turns counter-clockwise of the roof on the rectangle, as
    /// [`crate::roof_solid_turned`] takes it: 0 or 1 for a gable, 0..=3 for a
    /// shed, 0 for other kinds and for other footprints.
    pub turn: u8,
    /// Over the inliers: the points the last weighting kept (Tukey weight
    /// above 0).
    pub rmse: f64,
    /// Median absolute residual over all used points.
    pub median: f64,
    /// Points used by the solve.
    pub points: usize,
    /// Share of the footprint's 1 m cells that hold a point.
    pub coverage: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitError {
    TooFewPoints,
    LowCoverage,
    /// No roof kind can be built on this footprint with these heights.
    NoFit,
}

impl fmt::Display for FitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FitError::TooFewPoints => "too few points over the footprint",
            FitError::LowCoverage => "the points cover too little of the footprint",
            FitError::NoFit => "no roof fits the points",
        })
    }
}

impl std::error::Error for FitError {}

/// The x positions where the rings cross the horizontal line at `y`, under
/// the half-open rule.
fn crossings<'a>(rings: &'a [Vec<[f64; 2]>], y: f64) -> impl Iterator<Item = f64> + 'a {
    rings.iter().flat_map(move |r| {
        (0..r.len()).filter_map(move |k| {
            let (a, b) = (r[k], r[(k + 1) % r.len()]);
            ((a[1] > y) != (b[1] > y)).then(|| a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]))
        })
    })
}

/// Even-odd over all rings.
pub(crate) fn inside(rings: &[Vec<[f64; 2]>], p: [f64; 2]) -> bool {
    crossings(rings, p[1]).filter(|&x| x > p[0]).count() % 2 == 1
}

/// Share of the 1 m cells with their centre inside the footprint that hold a
/// point; 1 if there is no such cell (the footprint is then one cell, and the
/// caller has points in it).
pub(crate) fn coverage(rings: &[Vec<[f64; 2]>], pts: &[[f64; 3]]) -> f64 {
    let (mut x0, mut y0, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    for p in rings.iter().flatten() {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        y1 = y1.max(p[1]);
    }
    let rows = (y1 - y0).ceil();
    if !(0.0..=MAX_ROWS).contains(&rows) {
        return 0.0;
    }
    let mut cells = 0.0;
    for j in 0..rows as usize {
        let mut xs: Vec<f64> = crossings(rings, y0 + j as f64 + 0.5).collect();
        xs.sort_by(f64::total_cmp);
        for pair in xs.chunks_exact(2) {
            // Half-open like `inside`: a centre on the right edge is out.
            cells += (pair[1] - x0 - 0.5).ceil() - (pair[0] - x0 - 0.5).ceil();
        }
    }
    if cells < 1.0 {
        return 1.0;
    }
    let held: HashSet<(i64, i64)> = pts
        .iter()
        .map(|p| ((p[0] - x0).floor() as i64, (p[1] - y0).floor() as i64))
        .filter(|&(i, j)| inside(rings, [x0 + i as f64 + 0.5, y0 + j as f64 + 0.5]))
        .collect();
    (held.len() as f64 / cells).min(1.0)
}

/// Height of the roof faces of `solid` over every point (its nearest face if
/// rounding left it outside all of them); `None` if there is no roof face.
pub(crate) fn roof_heights(solid: &Polyhedron, pts: &[[f64; 3]]) -> Vec<Option<f64>> {
    struct Face {
        rings: Vec<Vec<[f64; 2]>>,
        at: [f64; 3],
        n: [f64; 3],
    }
    let faces: Vec<Face> = solid
        .faces
        .iter()
        .zip(&solid.face_holes)
        .filter_map(|(f, holes)| {
            let ring: Vec<[f64; 3]> = f.iter().map(|&i| solid.positions[i]).collect();
            let n = newell_normal(&ring);
            let len = n[0].hypot(n[1]).hypot(n[2]);
            (n[2] / len >= ROOF_BUILD_MIN_Z).then(|| Face {
                rings: std::iter::once(f)
                    .chain(holes)
                    .map(|l| {
                        l.iter()
                            .map(|&i| [solid.positions[i][0], solid.positions[i][1]])
                            .collect()
                    })
                    .collect(),
                at: ring[0],
                n,
            })
        })
        .collect();
    // Only for a point that rounding left outside every face.
    let edge_dist = |f: &Face, q: [f64; 2]| {
        f.rings
            .iter()
            .flat_map(|r| (0..r.len()).map(move |k| seg_dist(q, r[k], r[(k + 1) % r.len()])))
            .fold(f64::INFINITY, f64::min)
    };
    pts.iter()
        .map(|p| {
            let q = [p[0], p[1]];
            let face = faces.iter().find(|f| inside(&f.rings, q)).or_else(|| {
                faces
                    .iter()
                    .min_by(|a, b| edge_dist(a, q).total_cmp(&edge_dist(b, q)))
            });
            face.map(|f| f.at[2] - (f.n[0] * (q[0] - f.at[0]) + f.n[1] * (q[1] - f.at[1])) / f.n[2])
        })
        .collect()
}

/// `t` (0 at the eave, 1 at the top) of every point under the roof of `solid`,
/// built with eave 0 and ridge height `ridge`.
fn roof_t(solid: &Polyhedron, ridge: f64, pts: &[[f64; 3]]) -> Vec<f64> {
    roof_heights(solid, pts)
        .into_iter()
        .map(|z| z.map_or(0.0, |z| (z / ridge).clamp(0.0, 1.0)))
        .collect()
}

pub(crate) fn median(mut v: Vec<f64>) -> f64 {
    let mid = v.len() / 2;
    *v.select_nth_unstable_by(mid, f64::total_cmp).1
}

/// A start that outliers do not drag (Tukey's resistant line): medians of the
/// thirds with the lowest and the highest `t`.
fn start(data: &[(f64, f64)], flat: bool, min_eave: f64) -> (f64, f64) {
    if flat {
        let e = median(data.iter().map(|d| d.1).collect());
        return (e.max(min_eave), 0.0);
    }
    let mut by_t = data.to_vec();
    by_t.sort_by(|a, b| a.0.total_cmp(&b.0));
    let third = by_t.len() / 3;
    let mid = |s: &[(f64, f64)]| {
        (
            median(s.iter().map(|d| d.0).collect()),
            median(s.iter().map(|d| d.1).collect()),
        )
    };
    let (lo, hi) = (mid(&by_t[..third]), mid(&by_t[by_t.len() - third..]));
    let slope = (hi.1 - lo.1) / (hi.0 - lo.0);
    let r = if slope.is_finite() {
        slope.max(MIN_RISE_M)
    } else {
        MIN_RISE_M
    };
    let e = median(data.iter().map(|d| d.1 - r * d.0).collect());
    (e.max(min_eave), r)
}

/// Weighted least squares of `z = e + r t` within the bounds.
fn weighted(data: &[(f64, f64)], w: &[f64], flat: bool, min_eave: f64) -> Option<(f64, f64)> {
    let used = || data.iter().zip(w).filter(|(_, w)| **w > 0.0);
    let sw: f64 = used().map(|(_, w)| w).sum();
    if sw <= 0.0 {
        return None;
    }
    let tm = used().map(|(d, w)| w * d.0).sum::<f64>() / sw;
    let zm = used().map(|(d, w)| w * d.1).sum::<f64>() / sw;
    if flat {
        return Some((zm.max(min_eave), 0.0));
    }
    let stt: f64 = used().map(|(d, w)| w * (d.0 - tm) * (d.0 - tm)).sum();
    let stz: f64 = used().map(|(d, w)| w * (d.0 - tm) * (d.1 - zm)).sum();
    let mut r = if stt > RECT_TOL_M * sw {
        (stz / stt).max(MIN_RISE_M)
    } else {
        MIN_RISE_M
    };
    let mut e = zm - r * tm;
    if e < min_eave {
        e = min_eave;
        let tt: f64 = used().map(|(d, w)| w * d.0 * d.0).sum();
        let tz: f64 = used().map(|(d, w)| w * d.0 * (d.1 - e)).sum();
        if tt > 0.0 {
            r = (tz / tt).max(MIN_RISE_M);
        }
    }
    Some((e, r))
}

struct Line {
    e: f64,
    r: f64,
    rmse: f64,
    median: f64,
    score: f64,
}

/// A kind that can be built, with its roof height at every used point.
struct Candidate {
    fit: RoofFit,
    score: f64,
    z: Vec<f64>,
}

/// Whether `simple` explains the points about as well as `best`. Only the
/// points where the two differ are compared: two kinds often share most of a
/// roof (hip and gable differ at the ends only), and a median over all points
/// would not see the difference.
fn as_good(simple: &Candidate, best: &Candidate, points: &[[f64; 3]]) -> bool {
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for ((p, &za), &zb) in points.iter().zip(&simple.z).zip(&best.z) {
        if (za - zb).abs() > SIMPLER_WINS_M {
            a.push((p[2] - za).abs());
            b.push((p[2] - zb).abs());
        }
    }
    a.is_empty() || median(a) <= median(b) + SIMPLER_WINS_M
}

/// Iteratively reweighted least squares with Tukey weights, the scale from
/// the median absolute residual (floor 1 cm).
fn solve(data: &[(f64, f64)], flat: bool, min_eave: f64) -> Line {
    let residuals =
        |e: f64, r: f64| -> Vec<f64> { data.iter().map(|d| (d.1 - e - r * d.0).abs()).collect() };
    let cut = |res: &[f64]| TUKEY_C * (MAD_SIGMA * median(res.to_vec())).max(MIN_SIDE_M);
    let (mut e, mut r) = start(data, flat, min_eave);
    for _ in 0..MAX_ITER {
        let res = residuals(e, r);
        let c = cut(&res);
        let w: Vec<f64> = res
            .iter()
            .map(|v| {
                let u = v / c;
                if u < 1.0 {
                    (1.0 - u * u) * (1.0 - u * u)
                } else {
                    0.0
                }
            })
            .collect();
        let Some((e2, r2)) = weighted(data, &w, flat, min_eave) else {
            break;
        };
        let moved = (e2 - e).abs().max((r2 - r).abs());
        (e, r) = (e2, r2);
        if moved <= RECT_TOL_M {
            break;
        }
    }
    let res = residuals(e, r);
    let c = cut(&res);
    let (sum, n) = res
        .iter()
        .filter(|v| **v < c)
        .fold((0.0, 0usize), |(s, n), v| (s + v * v, n + 1));
    Line {
        e,
        r,
        rmse: (sum / n.max(1) as f64).sqrt(),
        score: res.iter().map(|v| v.min(SCORE_CAP_M)).sum::<f64>() / res.len() as f64,
        median: median(res),
    }
}

/// The roof kind, eave height and ridge height that best explain `points` over
/// the footprint `rings` (as for [`roof_solid_polygon`]). Only finite points
/// inside the footprint and at least [`MIN_SIDE_M`] above `base_z` count.
/// Deterministic.
pub fn fit_roof(
    rings: &[Vec<[f64; 2]>],
    base_z: f64,
    points: &[[f64; 3]],
) -> Result<RoofFit, FitError> {
    let min_eave = base_z + MIN_RISE_M;
    let used: Vec<[f64; 3]> = points
        .iter()
        .filter(|p| {
            p.iter().all(|c| c.is_finite()) && p[2] > min_eave && inside(rings, [p[0], p[1]])
        })
        .copied()
        .collect();
    if used.len() < MIN_POINTS {
        return Err(FitError::TooFewPoints);
    }
    let coverage = coverage(rings, &used);
    if coverage < MIN_COVERAGE {
        return Err(FitError::LowCoverage);
    }
    let used: Vec<[f64; 3]> = if used.len() > MAX_POINTS {
        (0..MAX_POINTS)
            .map(|k| used[k * used.len() / MAX_POINTS])
            .collect()
    } else {
        used
    };
    let rect = match rings {
        [outer] => near_rectangle(outer),
        _ => None,
    };
    // The short side; only read for a mansard, which only a rectangle gets.
    let short = rect.map_or(f64::INFINITY, |r| {
        let side = |a: usize, b: usize| (r[b][0] - r[a][0]).hypot(r[b][1] - r[a][1]);
        side(0, 1).min(side(1, 2))
    });
    let candidate = |kind: RoofKind, turn: u8| -> Option<Candidate> {
        let build = |base: f64, eave: f64, ridge: f64| {
            roof_solid_polygon_turned(rings, base, eave, kind, ridge, 0.0, turn)
        };
        // Reference ridge heights, lower ones for narrow footprints that would
        // be too steep.
        let (solid, ridge) = [1.0, 0.1, 0.04, MIN_SIDE_M]
            .into_iter()
            .find_map(|h| build(-1.0, 0.0, h).ok().map(|s| (s, h)))?;
        let flat = kind == RoofKind::Flat;
        let t = if flat {
            vec![0.0; used.len()]
        } else {
            roof_t(&solid, ridge, &used)
        };
        let data: Vec<(f64, f64)> = t.into_iter().zip(used.iter().map(|p| p[2])).collect();
        let line = solve(&data, flat, min_eave);
        if kind == RoofKind::Mansard && 0.7 * line.r < MANSARD_MIN_TAN * 0.15 * short {
            return None;
        }
        build(base_z, line.e, line.r).ok()?;
        Some(Candidate {
            fit: RoofFit {
                kind,
                eave_z: line.e,
                ridge_h: line.r,
                turn,
                rmse: line.rmse,
                median: line.median,
                points: used.len(),
                coverage,
            },
            score: line.score,
            z: data.iter().map(|d| line.e + line.r * d.0).collect(),
        })
    };
    // Simplest first, one candidate per kind: its best turn (the lowest on a
    // tie), so that a wrong turn never wins for being of a simpler kind.
    let fits: Vec<Candidate> = [
        (RoofKind::Flat, 1),
        (RoofKind::Shed, 4),
        (RoofKind::Gable, 2),
        (RoofKind::Hip, 1),
        (RoofKind::Mansard, 1),
    ]
    .into_iter()
    .filter_map(|(kind, turns)| {
        (0..if rect.is_some() { turns } else { 1 })
            .filter_map(|turn| candidate(kind, turn))
            .min_by(|a, b| a.score.total_cmp(&b.score))
    })
    .collect();
    let best = fits
        .iter()
        .min_by(|a, b| a.score.total_cmp(&b.score))
        .ok_or(FitError::NoFit)?;
    // `best` is as good as itself, so one is always found.
    fits.iter()
        .find(|f| as_good(f, best, &used))
        .map(|f| f.fit)
        .ok_or(FitError::NoFit)
}
