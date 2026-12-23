//! The raster of the cloud and the outline of one building on it: a rectangle, a
//! right-angled outline or a free one, fitted to the roof points. See `SPEC.md`.
//! Project-local meters; project-local zero is the raster's lower left corner.

use std::collections::BTreeMap;
use std::path::Path;

use crate::{Building, Pt, Result, Shape, Side};

/// Raster cell, m: about 4 roof points per cell at 17 points per square meter.
pub(crate) const CELL: f64 = 0.5;
pub(crate) const ROAD: u8 = 1;
pub(crate) const GROUND: u8 = 2;
/// Any point that is not a building: an empty cell without it is a data void.
pub(crate) const OTHER: u8 = 4;

/// Shortest side of any outline, m.
const MIN_SIDE: f64 = 1.0;
/// Shortest side of a right-angled outline, m: smaller steps are raster noise.
const ORTHO_MIN_SIDE: f64 = 1.5;
/// Overlap with the cells that a building under [`LARGE`] needs as a rectangle and
/// as a right-angled outline. Its raster borders are ragged, so a regular outline
/// is taken long before it is exact.
const SMALL_RECT_IOU: f64 = 0.80;
const SMALL_ORTHO_IOU: f64 = 0.78;
/// A rectangle gives way to right angles that cover this much more.
const NOTCH_GAIN: f64 = 0.08;
/// Below those, a regular outline of a small building still beats the free one
/// down to this overlap, unless the free one is better by more than [`SMALL_LOSS`].
const LEAST_IOU: f64 = 0.60;
const SMALL_LOSS: f64 = 0.25;
/// The same two overlaps for large buildings.
const RECT_IOU: f64 = 0.85;
const ORTHO_IOU: f64 = 0.85;
/// Above [`LARGE`] square meters ragged borders hardly count, and a regular shape
/// far worse than the free one is a curve or a missing wing: it may lose only
/// [`LARGE_LOSS`] of overlap against the free outline there.
const LARGE: f64 = 300.0;
const LARGE_LOSS: f64 = 0.07;
const FREE_IOU: f64 = 0.85;
/// Largest share of a rectangle or right-angled outline that may lie on
/// neighbours' cells: neighbours share walls and raster borders are ragged.
const MAX_FOREIGN: f64 = 0.10;
/// The same share where the alternative is a free outline.
const FALLBACK_FOREIGN: f64 = 0.12;
/// A right-angled outline takes the fewest corners within this of the best overlap.
const CORNER_WORTH: f64 = 0.03;
const CORNER_STEPS: [usize; 7] = [4, 6, 8, 10, 12, 16, ORTHO_CORNERS];
/// The block's direction wins over another that is better by no more than this.
const BLOCK_WORTH: f64 = 0.03;
/// Contours this near a building give its block's direction, m.
const BLOCK: f64 = 30.0;
const BLOCK_SAME_DEG: f64 = 8.0;
/// How far a side of a free outline may be turned to lie along the block or
/// across it, degrees.
const SNAP_DEG: f64 = 20.0;
const ORTHO_CORNERS: usize = 24;
const FREE_CORNERS: usize = 60;
/// Douglas-Peucker tolerance of free outlines and courtyards, m: the raster's
/// teeth are up to 0.7 m.
const FREE_TOL: f64 = 0.9;
/// Coarser tolerance to read the direction of a ragged contour, m.
const DIRECTION_TOL: f64 = 0.7;
/// Share of the contour that must run along two right-angled directions (within
/// [`ALIGNED_DEG`]) for a right-angled outline, so that curves stay free.
const ALIGNED_SHARE: f64 = 0.6;
const ALIGNED_DEG: f64 = 15.0;
/// Percentile of the points across a side that places it: 1% are outliers.
const EDGE_PERCENTILE: f64 = 0.99;
/// How far inside and outside a traced side its roof points are looked for, m.
const BAND_IN: f64 = 1.0;
const BAND_OUT: f64 = 0.6;
/// Points needed to move a side.
const BAND_POINTS: usize = 8;
/// A corner this near the line through its neighbours is no corner, m.
const STRAIGHT_TOL: f64 = 0.01;
/// Largest raster, cells (50 km2).
pub(crate) const MAX_CELLS: usize = 200_000_000;
/// A rectangle's side gives way to a neighbour only down to this width, m.
const TRIM_WIDTH: f64 = 2.0;
/// Smallest courtyard, square meters.
const MIN_HOLE: f64 = 10.0;
/// Courtyards stay this far inside the outline, m.
const HOLE_GAP: f64 = 0.25;
/// Sample spacing of the overlap measure, m.
const SAMPLE: f64 = 0.25;
/// A rectangle side gives way while this share of its outer strip is a neighbour's.
const FOREIGN_SHARE: f64 = 0.25;
/// Outward distances that look for a neighbour, and for street or ground, m.
const NEAR: f64 = 1.5;
const STREET: f64 = 6.0;

/// Half degrees searched on each side of the contour's direction.
const SEARCH_STEPS: i32 = 16;

const MAGIC: &[u8; 8] = b"WGAMRAS1";

type V2 = [f64; 2];

/// Labels, top heights, ground, road and ground flags; `<work>/raster.bin`.
pub struct Raster {
    pub(crate) w: usize,
    pub(crate) h: usize,
    /// Highest roof height per cell, NaN without a roof.
    pub(crate) top: Vec<f32>,
    /// Ground height, filled from the nearest ground cell.
    pub(crate) ground: Vec<f32>,
    pub(crate) flags: Vec<u8>,
    /// Building id, 0 for none.
    pub(crate) label: Vec<u32>,
}

impl Raster {
    pub fn open(work: &Path) -> Result<Raster> {
        let path = work.join("raster.bin");
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let bad = || format!("{}: not a raster of this version", path.display());
        if bytes.len() < 16 || &bytes[..8] != MAGIC {
            return Err(bad().into());
        }
        let u = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let (w, h) = (u(&bytes[8..12]) as usize, u(&bytes[12..16]) as usize);
        let n = w
            .checked_mul(h)
            .filter(|&n| n > 0 && n <= MAX_CELLS)
            .ok_or_else(bad)?;
        if n.checked_mul(13).and_then(|v| v.checked_add(16)) != Some(bytes.len()) {
            return Err(bad().into());
        }
        let (top, rest) = bytes[16..].split_at(4 * n);
        let (ground, rest) = rest.split_at(4 * n);
        let (flags, label) = rest.split_at(n);
        let f = |b: &[u8]| {
            b.chunks_exact(4)
                .map(|c| f32::from_bits(u(c)))
                .collect::<Vec<_>>()
        };
        let (top, ground) = (f(top), f(ground));
        // A roof height may be missing; nothing else.
        if top.iter().any(|v| v.is_infinite()) || ground.iter().any(|v| !v.is_finite()) {
            return Err(bad().into());
        }
        Ok(Raster {
            w,
            h,
            top,
            ground,
            flags: flags.to_vec(),
            label: label.chunks_exact(4).map(u).collect(),
        })
    }

    pub(crate) fn save(&self, work: &Path) -> Result<()> {
        let mut out = Vec::with_capacity(16 + 13 * self.w * self.h);
        out.extend(MAGIC);
        out.extend((self.w as u32).to_le_bytes());
        out.extend((self.h as u32).to_le_bytes());
        for v in self.top.iter().chain(&self.ground) {
            out.extend(v.to_le_bytes());
        }
        out.extend(&self.flags);
        for v in &self.label {
            out.extend(v.to_le_bytes());
        }
        std::fs::write(work.join("raster.bin"), out)?;
        Ok(())
    }

    /// Cell index of a position, or `None` outside the raster.
    pub(crate) fn at(&self, p: V2) -> Option<usize> {
        let (x, y) = ((p[0] / CELL).floor(), (p[1] / CELL).floor());
        (x >= 0.0 && y >= 0.0 && x < self.w as f64 && y < self.h as f64)
            .then(|| y as usize * self.w + x as usize)
    }

    pub(crate) fn centre(&self, i: usize) -> V2 {
        [
            ((i % self.w) as f64 + 0.5) * CELL,
            ((i / self.w) as f64 + 0.5) * CELL,
        ]
    }

    fn label_at(&self, p: V2) -> u32 {
        self.at(p).map_or(0, |i| self.label[i])
    }
}

/// Outline of building `id` again as `shape`, with its sides, iou, area (points
/// unchanged). Used by a reviewer's override.
pub fn reshape(
    raster: &Raster,
    building: &Building,
    points: &[Pt],
    shape: Shape,
) -> Result<Building> {
    crate::check_editable(building)?;
    if points.iter().flat_map(|q| q.p).any(|v| !v.is_finite()) {
        return Err("a point of the building is not finite".into());
    }
    // By label, not indexed by it: a damaged raster may hold any number.
    let mut by_id: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (i, &id) in raster.label.iter().enumerate() {
        if id > 0 {
            by_id.entry(id).or_default().push(i);
        }
    }
    let at = by_id
        .keys()
        .position(|&id| id == building.id)
        .ok_or("the building has no cells")?;
    let all: Vec<Vec<usize>> = by_id.into_values().collect();
    let block = block_directions(raster, &all)[at];
    let cells = &all[at];
    let mut new = outline(raster, building.id, cells, points, block, Some(shape))?;
    new.dropped = building.dropped.clone();
    Ok(new)
}

/// The building on `cells` (those labelled `id`), as `want` or the first shape
/// that passes. `points` may hold neighbours' points: only those on `cells` shape it.
pub(crate) fn outline(
    r: &Raster,
    id: u32,
    cells: &[usize],
    points: &[Pt],
    block: f64,
    want: Option<Shape>,
) -> Result<Building> {
    let region = Region::new(r, id, cells, points, block)?;
    let (shape, (outer, holes, iou)) = match want {
        Some(s) => {
            let c = region
                .shaped(s)
                .ok_or("the building has no outline of that shape")?;
            (s, c)
        }
        None => region
            .choose()
            .ok_or("the building has no simple outline")?,
    };

    let spare: Vec<f64> = region.pts.iter().map(|p| p[2]).collect();
    let mut b = measure(r, id, outer, holes, points, spare, cells[0]);
    (b.shape, b.iou) = (shape, iou);
    Ok(b)
}

/// A building with the outline `outer` and `holes`: its sides, ground, roof
/// heights and area. `spare` gives the heights when no point lies inside, and
/// `spare_cell` the ground when nothing beside the outline is in the raster.
/// The result is `Free` with an iou of 0 until the caller says otherwise.
pub(crate) fn measure(
    r: &Raster,
    id: u32,
    outer: Vec<V2>,
    holes: Vec<Vec<V2>>,
    points: &[Pt],
    spare: Vec<f64>,
    spare_cell: usize,
) -> Building {
    let rings: Vec<&Vec<V2>> = std::iter::once(&outer).chain(&holes).collect();
    let inside: Vec<f64> = points
        .iter()
        .filter(|q| contains(&rings, [q.p[0] as f64, q.p[1] as f64]))
        .map(|q| q.p[2] as f64)
        .collect();
    let mut z = if inside.is_empty() { spare } else { inside };
    z.sort_by(f64::total_cmp);
    let area: f64 = rings.iter().map(|ring| area(ring)).sum();

    let mut ground = f64::INFINITY;
    let sides = (0..outer.len())
        .map(|k| {
            let (a, b) = (outer[k], outer[(k + 1) % outer.len()]);
            let l = dist(a, b);
            let out = [(b[1] - a[1]) / l, (a[0] - b[0]) / l];
            let n = (l / CELL).ceil() as usize;
            let (mut near, mut street, mut steps) = (0, 0, 0);
            for i in 0..n {
                let t = (i as f64 + 0.5) / n as f64;
                let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                let off = |d: f64| [p[0] + out[0] * d, p[1] + out[1] * d];
                if let Some(c) = r.at(off(1.0)) {
                    ground = ground.min(r.ground[c] as f64);
                }
                let neighbour = |d: f64| {
                    let l = r.label_at(off(d));
                    l != 0 && l != id
                };
                near += [0.25, 0.75, 1.25, NEAR].iter().any(|&d| neighbour(d)) as usize;
                for s in 0..(STREET / CELL) as usize {
                    steps += 1;
                    street += r
                        .at(off((s as f64 + 0.5) * CELL))
                        .is_some_and(|c| r.flags[c] & (ROAD | GROUND) != 0)
                        as usize;
                }
            }
            Side {
                open: 1.0 - near as f32 / n as f32,
                street: street as f32 / steps as f32,
            }
        })
        .collect();
    if !ground.is_finite() {
        ground = r.ground[spare_cell] as f64;
    }

    // A skipped footprint may have no points at all.
    let at = |i: usize| z.get(i).copied().unwrap_or(ground);
    Building {
        id,
        shape: Shape::Free,
        sides,
        ground,
        roof_mid: at(z.len() / 2),
        roof_top: at(z.len().saturating_sub(1) * 95 / 100),
        area,
        iou: 0.0,
        density: z.len() as f64 / area,
        outer,
        holes,
        dropped: None,
        footprint: false,
        fields: BTreeMap::new(),
    }
}

/// One ring set with its overlap: outer, holes, iou.
type Candidate = (Vec<V2>, Vec<Vec<V2>>, f64);

struct Region<'a> {
    r: &'a Raster,
    id: u32,
    /// Roof points on the building's cells.
    pts: Vec<[f64; 3]>,
    /// Box of the cells: lower left and upper right.
    min: V2,
    max: V2,
    centre: V2,
    /// Traced cell outline: first loop is the outer one, then courtyards.
    loops: Vec<Vec<V2>>,
    /// Main direction, radians in 0..90 degrees, from the contour's sides.
    direction: f64,
    /// The block's direction, and the one of the smallest rectangle.
    block: f64,
    smallest: f64,
    /// Area of the cells, m2.
    cells_area: f64,
    /// Share of the contour along that direction or across it.
    aligned: f64,
}

impl<'a> Region<'a> {
    fn new(r: &'a Raster, id: u32, cells: &[usize], points: &[Pt], block: f64) -> Result<Self> {
        if cells.is_empty() {
            return Err("the building has no cells".into());
        }
        let pts: Vec<[f64; 3]> = points
            .iter()
            .map(|q| q.p.map(f64::from))
            .filter(|p| r.label_at([p[0], p[1]]) == id)
            .collect();
        if pts.len() < 3 {
            return Err("the building has under three points".into());
        }
        let (min, max, centre) = frame(r, cells);
        let mut region = Region {
            r,
            id,
            pts,
            min,
            max,
            centre,
            loops: Vec::new(),
            direction: 0.0,
            block,
            smallest: 0.0,
            cells_area: cells.len() as f64 * CELL * CELL,
            aligned: 0.0,
        };
        region.loops = region.trace_rotated(0.0);
        if region.loops.is_empty() {
            return Err("the building has no contour".into());
        }
        let coarse = simplify(&region.loops[0], DIRECTION_TOL);
        let quarter = std::f64::consts::FRAC_PI_2;
        let [s, c] = four_fold(&coarse);
        region.direction = sharpest(&region.pts, centre, s.atan2(c) / 4.0).rem_euclid(quarter);
        region.aligned = aligned_share(&coarse, region.direction);
        // Nearly the same: the points know it better than the block's contours.
        if off_axis(block, region.direction).abs() < BLOCK_SAME_DEG.to_radians() {
            region.block = region.direction;
        }
        // A few hundred points fix the smallest rectangle's direction.
        let step = region.pts.len() / 600 + 1;
        let sample: Vec<V2> = region
            .pts
            .iter()
            .step_by(step)
            .map(|p| [p[0], p[1]])
            .collect();
        let size = |angle: f64| {
            let [a, b] = extent(&sample, centre, angle);
            (b[0] - a[0]) * (b[1] - a[1])
        };
        region.smallest = (0..90)
            .map(|d| (d as f64).to_radians())
            .min_by(|&a, &b| size(a).total_cmp(&size(b)))
            .unwrap_or(region.direction);
        Ok(region)
    }

    /// Block first: it wins near ties.
    fn angles(&self) -> [f64; 3] {
        [self.block, self.direction, self.smallest]
    }

    fn shaped(&self, shape: Shape) -> Option<Candidate> {
        match shape {
            Shape::Rect => self.rect(),
            Shape::Ortho => self.ortho(),
            Shape::Free => self.free(),
        }
    }

    fn choose(&self) -> Option<(Shape, Candidate)> {
        let small = self.cells_area < LARGE;
        let (rect, ortho, free) = (self.rect(), self.ortho(), self.free());
        let within = |c: &Candidate, share: f64| {
            let rings: Vec<&Vec<V2>> = std::iter::once(&c.0).chain(&c.1).collect();
            self.foreign(&rings) <= share
        };
        let own = |c: &Candidate| within(c, MAX_FOREIGN);
        let needs = |least: f64| match &free {
            Some(f) => least.max(f.2 - LARGE_LOSS),
            None => least,
        };
        let rect_passes = rect.as_ref().is_some_and(|c| {
            let least = if small {
                SMALL_RECT_IOU
            } else {
                needs(RECT_IOU)
            };
            c.2 >= least && own(c)
        });
        let ortho_passes = ortho.as_ref().is_some_and(|c| {
            let fits = if small {
                c.2 >= SMALL_ORTHO_IOU
            } else {
                c.2 >= needs(ORTHO_IOU) && self.aligned >= ALIGNED_SHARE
            };
            fits && own(c)
        });
        // Both pass: a clearly better fit means there is a wing or a notch.
        let notched = matches!((&rect, &ortho), (Some(a), Some(b)) if b.2 > a.2 + NOTCH_GAIN);
        if rect_passes && !(ortho_passes && notched) {
            return rect.map(|c| (Shape::Rect, c));
        }
        if ortho_passes {
            return ortho.map(|c| (Shape::Ortho, c));
        }
        // A rectangle unless the right angles are clearly better.
        let regular = match (rect, ortho) {
            (Some(a), Some(b)) if b.2 > a.2 + CORNER_WORTH => Some((Shape::Ortho, b)),
            (Some(a), _) => Some((Shape::Rect, a)),
            (None, b) => b.map(|b| (Shape::Ortho, b)),
        };
        let free = free.map(|c| (Shape::Free, c));
        match (regular, free) {
            (Some(a), Some(b)) => {
                let good = small
                    && a.1.2 >= LEAST_IOU
                    && b.1.2 - a.1.2 <= SMALL_LOSS
                    && within(&a.1, FALLBACK_FOREIGN);
                let poor_free = !small && b.1.2 < FREE_IOU && a.1.2 > b.1.2 && own(&a.1);
                Some(if good || poor_free { a } else { b })
            }
            (a, b) => b.or(a),
        }
    }

    /// Loops of the cells as seen in axes turned by `angle`, back in world axes.
    fn trace_rotated(&self, angle: f64) -> Vec<Vec<V2>> {
        loops_of(self.min, self.max, self.centre, angle, |p| {
            self.r.label_at(p) == self.id
        })
    }

    /// The oriented rectangle of the points across, sides giving way to neighbours.
    fn rect(&self) -> Option<Candidate> {
        let all: Vec<V2> = self.pts.iter().map(|p| [p[0], p[1]]).collect();
        let mut best: Option<Candidate> = None;
        for angle in self.angles() {
            let [mut lo, mut hi] = extent(&all, self.centre, angle);
            for axis in 0..2 {
                for high in [false, true] {
                    while hi[axis] - lo[axis] > TRIM_WIDTH {
                        let other = 1 - axis;
                        let n = ((hi[other] - lo[other]) / SAMPLE).ceil() as usize;
                        let mut foreign = 0;
                        for i in 0..n {
                            let mut p = [0.0; 2];
                            p[other] = lo[other] + (i as f64 + 0.5) * SAMPLE;
                            p[axis] = if high {
                                hi[axis] - SAMPLE
                            } else {
                                lo[axis] + SAMPLE
                            };
                            let l = self.r.label_at(turn(
                                [p[0] + self.centre[0], p[1] + self.centre[1]],
                                self.centre,
                                angle,
                            ));
                            foreign += (l != 0 && l != self.id) as usize;
                        }
                        if (foreign as f64) <= FOREIGN_SHARE * n as f64 {
                            break;
                        }
                        if high {
                            hi[axis] -= SAMPLE;
                        } else {
                            lo[axis] += SAMPLE;
                        }
                    }
                }
            }
            let ring = [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]]
                .map(|p| {
                    turn(
                        [p[0] + self.centre[0], p[1] + self.centre[1]],
                        self.centre,
                        angle,
                    )
                })
                .to_vec();
            let holes: Vec<Vec<V2>> = self.loops[1..]
                .iter()
                .map(|l| simplify(l, FREE_TOL))
                .collect();
            if let Some(c) = self.finish(ring, holes)
                && best.as_ref().is_none_or(|b| c.2 > b.2 + BLOCK_WORTH)
            {
                best = Some(c);
            }
        }
        best
    }

    /// Right angles only, in the direction and with the number of corners that
    /// serve best: few corners and the block's direction win near ties.
    fn ortho(&self) -> Option<Candidate> {
        let mut all: Vec<Candidate> = self
            .angles()
            .iter()
            .flat_map(|&a| self.right_angled(a))
            .collect();
        let best = all.iter().map(|c| c.2).max_by(f64::total_cmp)?;
        all.retain(|c| c.2 >= best - CORNER_WORTH);
        let corners = all.iter().map(|c| c.0.len()).min()?;
        all.retain(|c| c.0.len() == corners);
        let best = all.iter().map(|c| c.2).max_by(f64::total_cmp)?;
        all.into_iter().find(|c| c.2 >= best - BLOCK_WORTH)
    }

    /// The contour in axes turned by `angle`, short sides removed down to each
    /// number of corners, each side then placed on the points.
    fn right_angled(&self, angle: f64) -> Vec<Candidate> {
        let loops = self.trace_rotated(angle);
        let local = |l: &[V2]| -> Vec<V2> {
            l.iter()
                .map(|&p| {
                    let q = turn(p, self.centre, -angle);
                    [q[0] - self.centre[0], q[1] - self.centre[1]]
                })
                .collect()
        };
        let world = |ring: Vec<V2>| -> Vec<V2> {
            ring.iter()
                .map(|p| {
                    turn(
                        [p[0] + self.centre[0], p[1] + self.centre[1]],
                        self.centre,
                        angle,
                    )
                })
                .collect()
        };
        let Some(first) = loops.first().map(|l| local(l)) else {
            return Vec::new();
        };
        let pts: Vec<V2> = local(&self.pts.iter().map(|p| [p[0], p[1]]).collect::<Vec<_>>());
        let holes: Vec<Vec<V2>> = loops[1..]
            .iter()
            .filter_map(|l| {
                let mut lines = Lines::of(&local(l))?;
                lines.shorten(ORTHO_MIN_SIDE, ORTHO_CORNERS);
                Some(world(lines.ring()))
            })
            .collect();
        let mut seen = 0;
        let mut out = Vec::new();
        for corners in CORNER_STEPS.into_iter().rev() {
            let Some(mut lines) = Lines::of(&first) else {
                break;
            };
            lines.shorten(ORTHO_MIN_SIDE, corners);
            if lines.at.len() == seen {
                continue;
            }
            seen = lines.at.len();
            let plain = lines.ring();
            lines.fit(&pts);
            lines.shorten(ORTHO_MIN_SIDE, corners);
            out.extend(
                self.finish(world(lines.ring()), holes.clone())
                    .or_else(|| self.finish(world(plain), holes.clone())),
            );
        }
        out
    }

    /// The simplified contour of the cells. Its sides are not moved onto the points:
    /// that pushed them out to the teeth of the staircase and over the neighbours.
    fn free(&self) -> Option<Candidate> {
        let small = self.cells_area < LARGE;
        // Curves of large buildings keep their directions.
        let turns = small || self.aligned >= ALIGNED_SHARE;
        let mut tol = FREE_TOL;
        while simplify(&self.loops[0], tol).len() > FREE_CORNERS {
            tol *= 1.25;
        }
        let holes: Vec<Vec<V2>> = self.loops[1..]
            .iter()
            .map(|l| simplify(l, FREE_TOL))
            .collect();
        // A coarse outline can cross itself at a narrow neck: a finer one then.
        [1.0, 0.5, 0.25]
            .iter()
            .map(|f| simplify(&self.loops[0], tol * f))
            .filter(|ring| ring.len() <= FREE_CORNERS)
            .find_map(|ring| {
                // Snapping may add corners.
                let turned = turns
                    .then(|| self.finish(snapped(&ring, self.block), holes.clone()))
                    .flatten()
                    .filter(|c| c.0.len() <= FREE_CORNERS);
                let plain = self.finish(ring, holes.clone());
                match (turned, plain) {
                    (Some(t), Some(p)) if t.2 >= p.2 - CORNER_WORTH => Some(t),
                    (t, p) => p.or(t),
                }
            })
    }

    /// A cleaned, simple, counter-clockwise outline with the courtyards that fit
    /// in it, and its overlap with the cells.
    fn finish(&self, outer: Vec<V2>, holes: Vec<Vec<V2>>) -> Option<Candidate> {
        let mut outer = clean(outer)?;
        if area(&outer) < 0.0 {
            outer.reverse();
        }
        if !simple(&outer) {
            return None;
        }
        let mut kept: Vec<Vec<V2>> = Vec::new();
        for hole in holes {
            let Some(mut hole) = clean(hole) else {
                continue;
            };
            if area(&hole) > 0.0 {
                hole.reverse();
            }
            let clear = simple(&hole)
                && -area(&hole) >= MIN_HOLE
                && apart(&hole, &outer)
                && hole.iter().all(|&p| contains(&[&outer], p))
                && kept.iter().all(|k| {
                    apart(&hole, k) && !contains(&[k], hole[0]) && !contains(&[&hole], k[0])
                });
            if clear {
                kept.push(hole);
            }
        }
        let rings: Vec<&Vec<V2>> = std::iter::once(&outer).chain(&kept).collect();
        let iou = self.iou(&rings);
        Some((outer, kept, iou))
    }

    /// Box of the cells and the ring together.
    fn bounds(&self, ring: &[V2]) -> (V2, V2) {
        ring.iter().fold((self.min, self.max), |(lo, hi), p| {
            (
                [lo[0].min(p[0]), lo[1].min(p[1])],
                [hi[0].max(p[0]), hi[1].max(p[1])],
            )
        })
    }

    /// Share of the rings' inside that is on a neighbour's cells.
    fn foreign(&self, rings: &[&Vec<V2>]) -> f64 {
        let (mut foreign, mut all) = (0usize, 0usize);
        let (lo, hi) = self.bounds(rings[0]);
        for_samples(rings, lo, hi, |p, inside| {
            let l = self.r.label_at(p);
            foreign += (inside && l != 0 && l != self.id) as usize;
            all += inside as usize;
        });
        foreign as f64 / all.max(1) as f64
    }

    /// Intersection over union of the rings with the cells, by sampling.
    fn iou(&self, rings: &[&Vec<V2>]) -> f64 {
        let (lo, hi) = self.bounds(rings[0]);
        let (mut both, mut any) = (0usize, 0usize);
        for_samples(rings, lo, hi, |p, inside| {
            let cell = self.r.label_at(p) == self.id;
            both += (cell && inside) as usize;
            any += (cell || inside) as usize;
        });
        both as f64 / any.max(1) as f64
    }
}

/// Sine and cosine of four times each side's direction, weighted by its length:
/// sides at right angles to each other add up.
fn four_fold(ring: &[V2]) -> [f64; 2] {
    (0..ring.len()).fold([0.0; 2], |[s, c], k| {
        let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
        let angle = (b[1] - a[1]).atan2(b[0] - a[0]);
        let l = dist(a, b);
        [s + l * (4.0 * angle).sin(), c + l * (4.0 * angle).cos()]
    })
}

/// Difference of two directions that repeat every 90 degrees, in -45..45 degrees.
fn off_axis(angle: f64, axis: f64) -> f64 {
    let quarter = std::f64::consts::FRAC_PI_2;
    let d = (angle - axis).rem_euclid(quarter);
    if d > quarter / 2.0 { d - quarter } else { d }
}

/// Share of the ring's length along `direction` or across it.
fn aligned_share(ring: &[V2], direction: f64) -> f64 {
    let (mut along, mut all) = (0.0, 0.0);
    for k in 0..ring.len() {
        let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
        let l = dist(a, b);
        all += l;
        if off_axis((b[1] - a[1]).atan2(b[0] - a[0]), direction).abs() <= ALIGNED_DEG.to_radians() {
            along += l;
        }
    }
    along / all
}

/// Box and mean of the cells.
fn frame(r: &Raster, cells: &[usize]) -> (V2, V2, V2) {
    let (mut min, mut max, mut sum) = ([f64::MAX; 2], [f64::MIN; 2], [0.0; 2]);
    for &i in cells {
        let c = r.centre(i);
        for k in 0..2 {
            min[k] = min[k].min(c[k] - CELL / 2.0);
            max[k] = max[k].max(c[k] + CELL / 2.0);
            sum[k] += c[k];
        }
    }
    (min, max, sum.map(|v| v / cells.len().max(1) as f64))
}

/// Loops of the cells `member` says yes to, as seen in axes turned by `angle`
/// about `centre`, in world axes: the outer one first, then courtyards.
fn loops_of(min: V2, max: V2, centre: V2, angle: f64, member: impl Fn(V2) -> bool) -> Vec<Vec<V2>> {
    let corners = [min, [max[0], min[1]], max, [min[0], max[1]]].map(|p| turn(p, centre, -angle));
    let lo = [0, 1].map(|k| corners.iter().map(|p| p[k]).fold(f64::MAX, f64::min));
    let hi = [0, 1].map(|k| corners.iter().map(|p| p[k]).fold(f64::MIN, f64::max));
    let [w, h] = [0, 1].map(|k| ((hi[k] - lo[k]) / CELL).ceil() as usize + 2);
    let mut mask = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let p = [
                lo[0] + (x as f64 - 0.5) * CELL,
                lo[1] + (y as f64 - 0.5) * CELL,
            ];
            mask[y * w + x] = member(turn(p, centre, angle));
        }
    }
    let mut loops = trace(&mask, w, h);
    // Outer loop first (largest), courtyards after; islands of a resampled mask go.
    loops.sort_by(|a, b| area(b).total_cmp(&area(a)));
    loops
        .iter()
        .enumerate()
        .filter(|(i, l)| *i == 0 || area(l) * CELL * CELL <= -MIN_HOLE)
        .map(|(_, l)| {
            l.iter()
                .map(|c| {
                    let p = [lo[0] + (c[0] - 1.0) * CELL, lo[1] + (c[1] - 1.0) * CELL];
                    turn(p, centre, angle)
                })
                .collect()
        })
        .collect()
}

/// The direction (radians, 0..90 degrees) of the contours of each building and
/// those within [`BLOCK`] of it. `cells[i]` are the cells of building `i + 1`,
/// sorted.
pub(crate) fn block_directions(r: &Raster, cells: &[Vec<usize>]) -> Vec<f64> {
    let own: Vec<(V2, [f64; 2])> = cells
        .iter()
        .map(|own| {
            if own.is_empty() {
                return ([f64::MAX; 2], [0.0; 2]);
            }
            let (min, max, centre) = frame(r, own);
            let loops = loops_of(min, max, centre, 0.0, |p| {
                r.at(p).is_some_and(|i| own.binary_search(&i).is_ok())
            });
            let sum = loops
                .first()
                .map_or([0.0; 2], |l| four_fold(&simplify(l, DIRECTION_TOL)));
            (centre, sum)
        })
        .collect();
    let bin = |p: V2| ((p[0] / BLOCK) as i64, (p[1] / BLOCK) as i64);
    let mut bins: BTreeMap<(i64, i64), Vec<usize>> = BTreeMap::new();
    for (i, (centre, _)) in own
        .iter()
        .enumerate()
        .filter(|(i, _)| !cells[*i].is_empty())
    {
        bins.entry(bin(*centre)).or_default().push(i);
    }
    own.iter()
        .zip(cells)
        .map(|(&(centre, _), own_cells)| {
            if own_cells.is_empty() {
                return 0.0;
            }
            let (x, y) = bin(centre);
            let (mut s, mut c) = (0.0, 0.0);
            for dx in -1..=1 {
                for dy in -1..=1 {
                    let key = (x.saturating_add(dx), y.saturating_add(dy));
                    for &j in bins.get(&key).into_iter().flatten() {
                        if dist(own[j].0, centre) <= BLOCK {
                            s += own[j].1[0];
                            c += own[j].1[1];
                        }
                    }
                }
            }
            (f64::atan2(s, c) / 4.0).rem_euclid(std::f64::consts::FRAC_PI_2)
        })
        .collect()
}

/// How well a rectangle, or a right-angled outline of up to 8 corners, along
/// `angle` or along the cells' own contour covers the cells (sorted):
/// intersection over union.
pub(crate) fn regularity(r: &Raster, cells: &[usize], angle: f64) -> f64 {
    let (min, max, centre) = frame(r, cells);
    let contour = loops_of(min, max, centre, 0.0, |p| {
        r.at(p).is_some_and(|i| cells.binary_search(&i).is_ok())
    });
    let own = contour.first().map_or(angle, |l| {
        let [s, c] = four_fold(&simplify(l, DIRECTION_TOL));
        f64::atan2(s, c) / 4.0
    });
    regularity_along(r, cells, angle).max(regularity_along(r, cells, own))
}

fn regularity_along(r: &Raster, cells: &[usize], angle: f64) -> f64 {
    let (min, max, centre) = frame(r, cells);
    let local: Vec<V2> = cells
        .iter()
        .map(|&i| turn(r.centre(i), centre, -angle))
        .map(|p| [p[0] - centre[0], p[1] - centre[1]])
        .collect();
    let cell_area = CELL * CELL;
    // Intersection over union with cell centres standing for their cells.
    let overlap = |ring: Vec<V2>| {
        let inside = local.iter().filter(|&&p| contains(&[&ring], p)).count() as f64;
        inside * cell_area / (area(&ring).abs() + (local.len() as f64 - inside) * cell_area)
    };
    let [lo, hi] = extent(&local, [0.0; 2], 0.0);
    let half = CELL / 2.0;
    let rect = overlap(vec![
        [lo[0] - half, lo[1] - half],
        [hi[0] + half, lo[1] - half],
        [hi[0] + half, hi[1] + half],
        [lo[0] - half, hi[1] + half],
    ]);
    let loops = loops_of(min, max, centre, angle, |p| {
        r.at(p).is_some_and(|i| cells.binary_search(&i).is_ok())
    });
    let ortho = loops.first().and_then(|l| {
        let ring: Vec<V2> = l
            .iter()
            .map(|&p| turn(p, centre, -angle))
            .map(|p| [p[0] - centre[0], p[1] - centre[1]])
            .collect();
        let mut lines = Lines::of(&ring)?;
        lines.shorten(ORTHO_MIN_SIDE, 8);
        Some(overlap(lines.ring()))
    });
    rect.max(ortho.map_or(0.0, |o| o - CORNER_WORTH))
}

/// `ring` with each side within [`SNAP_DEG`] of `axis` or across it turned onto
/// it about its middle.
fn snapped(ring: &[V2], axis: f64) -> Vec<V2> {
    let n = ring.len();
    // Each side as its middle and direction.
    let lines: Vec<(V2, f64)> = (0..n)
        .map(|k| {
            let (a, b) = (ring[k], ring[(k + 1) % n]);
            let angle = (b[1] - a[1]).atan2(b[0] - a[0]);
            let off = off_axis(angle, axis);
            let angle = if off.abs() <= SNAP_DEG.to_radians() {
                angle - off
            } else {
                angle
            };
            ([(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0], angle)
        })
        .collect();
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        let ((p, a), (q, b)) = (lines[(k + n - 1) % n], lines[k]);
        let (u, v) = ([a.cos(), a.sin()], [b.cos(), b.sin()]);
        let det = u[0] * v[1] - u[1] * v[0];
        let t = ((q[0] - p[0]) * v[1] - (q[1] - p[1]) * v[0]) / det;
        let meet = [p[0] + u[0] * t, p[1] + u[1] * t];
        if det.abs() > SNAP_DEG.to_radians().sin() && dist(meet, ring[k]) <= 2.0 * FREE_TOL {
            out.push(meet);
        } else {
            // Nearly parallel sides: a step across them at the old corner.
            for (from, along) in [(p, u), (q, v)] {
                let s = (ring[k][0] - from[0]) * along[0] + (ring[k][1] - from[1]) * along[1];
                out.push([from[0] + along[0] * s, from[1] + along[1] * s]);
            }
        }
    }
    out
}

/// The angle near `guess` at which the points' coordinates pile up most sharply:
/// walls along the axes give histograms with steep steps, turned walls smear them.
fn sharpest(pts: &[[f64; 3]], centre: V2, guess: f64) -> f64 {
    let step = pts.len() / 3000 + 1;
    let score = |angle: f64| -> f64 {
        let (s, c) = angle.sin_cos();
        let mut bins = [BTreeMap::new(), BTreeMap::new()];
        for p in pts.iter().step_by(step) {
            let d = [p[0] - centre[0], p[1] - centre[1]];
            for (bin, v) in [d[0] * c + d[1] * s, d[1] * c - d[0] * s]
                .into_iter()
                .enumerate()
            {
                *bins[bin].entry((v / CELL).floor() as i64).or_insert(0u64) += 1;
            }
        }
        bins.iter()
            .flat_map(|b| b.values())
            .map(|&n| (n * n) as f64)
            .sum()
    };
    (-SEARCH_STEPS..=SEARCH_STEPS)
        .map(|k| guess + (k as f64 * 0.5).to_radians())
        .map(|a| (score(a), a))
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map_or(guess, |best| best.1)
}

/// `f(p, inside the rings)` for every [`SAMPLE`] spaced point of the box, by scan lines.
fn for_samples(rings: &[&Vec<V2>], lo: V2, hi: V2, mut f: impl FnMut(V2, bool)) {
    // Samples sit off the cell borders.
    let start = [0, 1].map(|k| (lo[k] / SAMPLE).floor() * SAMPLE + SAMPLE / 2.0);
    let mut crossings = Vec::new();
    let mut y = start[1];
    while y < hi[1] {
        crossings.clear();
        for ring in rings {
            for k in 0..ring.len() {
                let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
                if (a[1] > y) != (b[1] > y) {
                    crossings.push(a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
                }
            }
        }
        crossings.sort_by(f64::total_cmp);
        let mut x = start[0];
        let mut passed = 0;
        while x < hi[0] {
            while passed < crossings.len() && crossings[passed] < x {
                passed += 1;
            }
            f([x, y], passed % 2 == 1);
            x += SAMPLE;
        }
        y += SAMPLE;
    }
}

/// Even-odd test over an outline and its courtyards.
pub(crate) fn contains(rings: &[&Vec<V2>], p: V2) -> bool {
    let mut inside = false;
    for ring in rings {
        for k in 0..ring.len() {
            let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
            if (a[1] > p[1]) != (b[1] > p[1])
                && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
            {
                inside = !inside;
            }
        }
    }
    inside
}

pub(crate) fn dist(a: V2, b: V2) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

pub(crate) fn segment_distance(p: V2, a: V2, b: V2) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let l = d[0] * d[0] + d[1] * d[1];
    let t = if l > 0.0 {
        (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l).clamp(0.0, 1.0)
    } else {
        0.0
    };
    dist(p, [a[0] + t * d[0], a[1] + t * d[1]])
}

/// Signed area, counter-clockwise positive.
fn area(ring: &[V2]) -> f64 {
    let o = ring.first().copied().unwrap_or_default();
    (0..ring.len())
        .map(|k| {
            let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
            (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
        })
        .sum::<f64>()
        / 2.0
}

/// `p` turned by `angle` radians about `c`.
fn turn(p: V2, c: V2, angle: f64) -> V2 {
    let (s, k) = angle.sin_cos();
    let d = [p[0] - c[0], p[1] - c[1]];
    [c[0] + d[0] * k - d[1] * s, c[1] + d[0] * s + d[1] * k]
}

/// Percentile box of the points in axes turned by `angle` about `centre`, relative to it.
fn extent(pts: &[V2], centre: V2, angle: f64) -> [V2; 2] {
    let (s, c) = angle.sin_cos();
    let ends = [0, 1].map(|axis| {
        let mut v: Vec<f64> = pts
            .iter()
            .map(|p| {
                let d = [p[0] - centre[0], p[1] - centre[1]];
                if axis == 0 {
                    d[0] * c + d[1] * s
                } else {
                    d[1] * c - d[0] * s
                }
            })
            .collect();
        v.sort_by(f64::total_cmp);
        let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
        [at(1.0 - EDGE_PERCENTILE), at(EDGE_PERCENTILE)]
    });
    [[ends[0][0], ends[1][0]], [ends[0][1], ends[1][1]]]
}

/// Boundary loops of a cell mask in cell corner coordinates, the cells on the left:
/// outer loops counter-clockwise, holes clockwise. The mask's border must be empty.
fn trace(mask: &[bool], w: usize, h: usize) -> Vec<Vec<V2>> {
    // Directions 0..4 are east, north, west, south; one bit per side leaving a corner.
    const STEP: [[isize; 2]; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];
    let stride = w + 1;
    let mut out = vec![0u8; stride * (h + 1)];
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let i = y * w + x;
            if !mask[i] {
                continue;
            }
            let c = y * stride + x;
            if !mask[i - w] {
                out[c] |= 1;
            }
            if !mask[i + 1] {
                out[c + 1] |= 2;
            }
            if !mask[i + w] {
                out[c + stride + 1] |= 4;
            }
            if !mask[i - 1] {
                out[c + stride] |= 8;
            }
        }
    }
    let mut loops = Vec::new();
    for start in 0..out.len() {
        while out[start] != 0 {
            let mut ring = Vec::new();
            let mut at = start;
            let first = out[start].trailing_zeros() as usize;
            let mut dir = first;
            loop {
                out[at] &= !(1 << dir);
                let step = STEP[dir];
                let corner = [(at % stride) as f64, (at / stride) as f64];
                ring.push((corner, dir));
                at = (at as isize + step[0] + step[1] * stride as isize) as usize;
                // Turn left first: cells that touch at a corner stay in separate
                // loops. The loop is closed when that turn is its first side.
                let open = out[at] | if at == start { 1 << first } else { 0 };
                let next = [1, 0, 3]
                    .map(|t| (dir + t) % 4)
                    .into_iter()
                    .find(|&d| open & (1 << d) != 0);
                match next {
                    Some(d) if !(at == start && d == first) => dir = d,
                    _ => break,
                }
            }
            let n = ring.len();
            let corners: Vec<V2> = (0..n)
                .filter(|&k| ring[k].1 != ring[(k + n - 1) % n].1)
                .map(|k| ring[k].0)
                .collect();
            if corners.len() >= 4 {
                loops.push(corners);
            }
        }
    }
    loops
}

/// Douglas-Peucker on a closed ring.
fn simplify(ring: &[V2], tol: f64) -> Vec<V2> {
    let n = ring.len();
    if n <= 4 {
        return ring.to_vec();
    }
    // Two far apart points split the ring into two chains.
    let far = |from: usize| {
        (0..n)
            .max_by(|&a, &b| dist(ring[a], ring[from]).total_cmp(&dist(ring[b], ring[from])))
            .unwrap_or(0)
    };
    let a = far(0);
    let b = far(a);
    let mut keep = vec![false; n];
    keep[a] = true;
    keep[b] = true;
    let mut stack = vec![(a, b), (b, a)];
    while let Some((i, j)) = stack.pop() {
        let len = (j + n - i) % n;
        let worst = (1..len)
            .map(|k| (i + k) % n)
            .map(|k| (segment_distance(ring[k], ring[i], ring[j]), k))
            .max_by(|x, y| x.0.total_cmp(&y.0));
        if let Some((d, k)) = worst
            && d > tol
        {
            keep[k] = true;
            stack.push((i, k));
            stack.push((k, j));
        }
    }
    (0..n).filter(|&k| keep[k]).map(|k| ring[k]).collect()
}

/// `ring` rounded to millimetres, without sides under [`MIN_SIDE`] or straight
/// corners; `None` with fewer than three corners left.
fn clean(mut ring: Vec<V2>) -> Option<Vec<V2>> {
    for p in &mut ring {
        *p = p.map(|v| (v * 1000.0).round() / 1000.0);
    }
    loop {
        let n = ring.len();
        if n < 3 || ring.iter().flatten().any(|v| !v.is_finite()) {
            return None;
        }
        let short = (0..n)
            .map(|k| (dist(ring[k], ring[(k + 1) % n]), k))
            .min_by(|a, b| a.0.total_cmp(&b.0))?;
        if short.0 < MIN_SIDE {
            ring.remove((short.1 + 1) % n);
            continue;
        }
        let straight = (0..n).find(|&k| {
            segment_distance(ring[k], ring[(k + n - 1) % n], ring[(k + 1) % n]) < STRAIGHT_TOL
        });
        match straight {
            Some(k) => ring.remove(k),
            None => return Some(ring),
        };
    }
}

/// Exact orientation on millimetre coordinates.
fn orient(a: V2, b: V2, c: V2) -> i128 {
    let m = |p: V2| p.map(|v| (v * 1000.0).round() as i128);
    let (a, b, c) = (m(a), m(b), m(c));
    ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).signum()
}

/// Whether two segments share a point. Exact on millimetre coordinates.
fn meet(a: V2, b: V2, c: V2, d: V2) -> bool {
    let (s, t) = (orient(a, b, c), orient(a, b, d));
    let (u, v) = (orient(c, d, a), orient(c, d, b));
    if s == 0 && t == 0 {
        return (0..2)
            .all(|k| a[k].min(b[k]) <= c[k].max(d[k]) && c[k].min(d[k]) <= a[k].max(b[k]));
    }
    s * t <= 0 && u * v <= 0
}

/// No two sides that are not neighbours touch, and no side folds back.
fn simple(ring: &[V2]) -> bool {
    let n = ring.len();
    n >= 3
        && (0..n).all(|i| {
            let (a, b, c) = (ring[i], ring[(i + 1) % n], ring[(i + 2) % n]);
            let folds = orient(a, b, c) == 0
                && (a[0] - b[0]) * (c[0] - b[0]) + (a[1] - b[1]) * (c[1] - b[1]) > 0.0;
            !folds
                && (i + 2..n)
                    .filter(|&j| (j + 1) % n != i)
                    .all(|j| !meet(a, b, ring[j], ring[(j + 1) % n]))
        })
}

/// The rings do not cross and stay [`HOLE_GAP`] apart.
fn apart(a: &[V2], b: &[V2]) -> bool {
    let sides = |r: &[V2]| {
        (0..r.len())
            .map(|k| (r[k], r[(k + 1) % r.len()]))
            .collect::<Vec<_>>()
    };
    sides(a).iter().all(|&(p, q)| {
        sides(b).iter().all(|&(s, t)| {
            !meet(p, q, s, t)
                && segment_distance(p, s, t) >= HOLE_GAP
                && segment_distance(s, p, q) >= HOLE_GAP
        })
    })
}

/// Percentile of the points' distance along `normal` past `a`, among those beside
/// the side from `a` to `a + along * len`.
fn band(pts: &[V2], a: V2, along: V2, normal: V2, len: f64) -> Option<f64> {
    let mut v: Vec<f64> = pts
        .iter()
        .filter_map(|p| {
            let d = [p[0] - a[0], p[1] - a[1]];
            let t = d[0] * along[0] + d[1] * along[1];
            let o = d[0] * normal[0] + d[1] * normal[1];
            (t >= 0.0 && t <= len && (-BAND_IN..=BAND_OUT).contains(&o)).then_some(o)
        })
        .collect();
    if v.len() < BAND_POINTS {
        return None;
    }
    v.sort_by(f64::total_cmp);
    Some(v[((v.len() - 1) as f64 * EDGE_PERCENTILE).round() as usize])
}

/// A right-angled ring as alternating lines: `x` of a vertical side, then `y` of a
/// horizontal one. Side `k` lies on line `k` between lines `k - 1` and `k + 1`.
struct Lines {
    at: Vec<f64>,
}

impl Lines {
    /// From a ring whose sides are along the axes.
    fn of(ring: &[V2]) -> Option<Lines> {
        let n = ring.len();
        if n < 4 || !n.is_multiple_of(2) {
            return None;
        }
        let vertical = |k: usize| {
            let (a, b) = (ring[k], ring[(k + 1) % n]);
            (b[0] - a[0]).abs() < (b[1] - a[1]).abs()
        };
        let first = usize::from(!vertical(0));
        Some(Lines {
            at: (0..n)
                .map(|k| {
                    let v = ring[(k + first) % n];
                    v[k % 2]
                })
                .collect(),
        })
    }

    fn length(&self, k: usize) -> f64 {
        let n = self.at.len();
        (self.at[(k + 1) % n] - self.at[(k + n - 1) % n]).abs()
    }

    /// Removes the shortest side while one is under `min` or there are too many:
    /// the two sides beside it become one, placed by their lengths.
    fn shorten(&mut self, min: f64, corners: usize) {
        while self.at.len() > 4 {
            let n = self.at.len();
            let Some(k) = (0..n).min_by(|&a, &b| self.length(a).total_cmp(&self.length(b))) else {
                return;
            };
            if self.length(k) >= min && n <= corners {
                return;
            }
            let (i, j) = ((k + n - 1) % n, (k + 1) % n);
            let (a, b) = (self.length(i), self.length(j));
            // Two sides without length weigh the same.
            let share = if a + b > 0.0 { a / (a + b) } else { 0.5 };
            self.at[i] = self.at[i] * share + self.at[j] * (1.0 - share);
            let odd = i % 2;
            let (hi, lo) = (k.max(j), k.min(j));
            self.at.remove(hi);
            self.at.remove(lo);
            // Keep vertical lines at even places.
            let kept = i - usize::from(lo < i) - usize::from(hi < i);
            if kept % 2 != odd {
                self.at.rotate_left(1);
            }
        }
    }

    fn ring(&self) -> Vec<V2> {
        let n = self.at.len();
        (0..n)
            .map(|k| {
                let (a, b) = (self.at[(k + n - 1) % n], self.at[k]);
                if k % 2 == 0 { [b, a] } else { [a, b] }
            })
            .collect()
    }

    /// Each line moved outward or inward onto the points beside it.
    fn fit(&mut self, pts: &[V2]) {
        let ring = self.ring();
        let turn = area(&ring).signum();
        let n = ring.len();
        for k in 0..n {
            let (a, b) = (ring[k], ring[(k + 1) % n]);
            let l = dist(a, b);
            if l < MIN_SIDE {
                continue;
            }
            let along = [(b[0] - a[0]) / l, (b[1] - a[1]) / l];
            let normal = [along[1] * turn, -along[0] * turn];
            if let Some(o) = band(pts, a, along, normal, l) {
                self.at[k] = a[k % 2] + normal[k % 2] * o;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sides_without_length_give_a_line_between_them() {
        let mut lines = Lines {
            at: vec![6.0, 4.0, 6.0, 4.0, 6.0, -4.0],
        };
        // Line 2's side and both beside it: two of them have no length.
        lines.shorten(1.0, 24);
        assert_eq!(lines.at.len(), 4);
        assert!(
            lines.at.iter().all(|v| [6.0, 4.0, -4.0].contains(v)),
            "{:?}",
            lines.at
        );
    }

    #[test]
    fn a_raster_reads_back_and_a_cut_one_is_refused() {
        let dir = std::env::temp_dir().join(format!("wangungis-raster-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let r = Raster {
            w: 2,
            h: 1,
            top: vec![3.5, f32::NAN],
            ground: vec![1.0, 2.0],
            flags: vec![0, ROAD],
            label: vec![7, 0],
        };
        r.save(&dir).unwrap();
        let back = Raster::open(&dir).unwrap();
        assert_eq!((back.w, back.h), (2, 1));
        assert!(back.top[0] == 3.5 && back.top[1].is_nan());
        assert_eq!(
            (back.ground, back.flags, back.label),
            (r.ground, r.flags, r.label)
        );
        std::fs::write(dir.join("raster.bin"), b"WGAMRAS1\x02\0\0\0").unwrap();
        assert!(Raster::open(&dir).is_err());
        // Ground that is not a number, and no cells at all.
        for (w, ground) in [(2, f32::NAN), (0, 0.0)] {
            let bad = Raster {
                w,
                h: 1,
                top: vec![3.0; w],
                ground: vec![ground; w],
                flags: vec![0; w],
                label: vec![0; w],
            };
            bad.save(&dir).unwrap();
            assert!(Raster::open(&dir).is_err());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
