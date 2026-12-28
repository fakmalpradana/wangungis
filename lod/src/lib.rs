//! Pure geometry of LOD2 roofs: a rectangle becomes a closed solid of walls
//! plus a flat, shed, gable, hip or mansard roof. Footprints that are not rectangles
//! (L, T, U, courtyards) go through a straight skeleton (ADR-016). No kernel,
//! no UI. Also the component shapes ([`Part`]) and the fit of a roof to
//! points ([`fit_roof`]), and roofs of several parts ([`roof_solid_pieces`],
//! [`fit_roof_pieces`]).

use std::fmt;

mod fit;
mod fit_pieces;
mod parts;
mod pieces;
mod polygon;
pub mod semantics;
mod sliver;

pub use fit::{FitError, MAX_POINTS, MIN_COVERAGE, MIN_POINTS, RoofFit, SIMPLER_WINS_M, fit_roof};
pub use fit_pieces::{PiecesFit, fit_roof_pieces, roof_median};
pub use parts::{Leaf, Panes, Part, PartError, Section};
pub use pieces::{RoofPiece, roof_solid_pieces};
pub use polygon::{roof_solid_polygon, roof_solid_polygon_turned};
pub use semantics::{Surface, classify, classify_at, lod_of, newell_normal};
pub use sliver::has_sliver;

/// Largest mismatch (m) of a corner, or of a point from a line, that still
/// counts as "the same": used to accept a rectangle and to drop collinear
/// points. One value for the whole crate.
pub const RECT_TOL_M: f64 = 1e-6;

/// Shortest side (m) of a rectangle that gets a roof. It is also the length
/// under which a hip ridge collapses to a point (square footprint: pyramid).
pub const MIN_SIDE_M: f64 = 0.01;

/// Largest distance (m) of a face point from the face's plane that still
/// counts as planar, in the validator of [`roof_solid_polygon`]. Well under
/// Hew's import gate (1e-3 m) and the 1 cm of val3dity.
pub const PLANE_TOL_M: f64 = 1e-6;

/// Smallest area (m²) of a face of a roof solid; under it the face counts as
/// degenerate and the solid is refused.
pub const MIN_FACE_AREA_M2: f64 = 1e-6;

/// Largest distance (m) a corner or point of a single four-cornered footprint
/// may lie from a true rectangle and still be roofed as one (not for a flat
/// roof, which keeps the exact footprint). Surveyed footprints are off by
/// millimetres, which would send them to the skeleton: there a gable ridge
/// climbs a hair and one end becomes a hip.
pub const NEAR_RECT_M: f64 = 0.01;

/// Shortest side (m) of a footprint that [`near_rectangle`] may move: on a
/// sliver, [`NEAR_RECT_M`] would be a real change of shape.
const NEAR_RECT_SIDE_M: f64 = 1.0;

/// `wangungis.roof` of a roof of several parts, which has no one [`RoofKind`].
pub const ROOF_PARTS: &str = "parts";

/// Kind of roof over a footprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoofKind {
    Flat,
    Shed,
    Gable,
    Hip,
    /// Rectangular footprints only.
    Mansard,
}

impl RoofKind {
    /// Stable name, stored as the `wangungis.roof` attribute.
    pub fn as_str(self) -> &'static str {
        match self {
            RoofKind::Flat => "flat",
            RoofKind::Shed => "shed",
            RoofKind::Gable => "gable",
            RoofKind::Hip => "hip",
            RoofKind::Mansard => "mansard",
        }
    }

    /// Inverse of [`RoofKind::as_str`].
    pub fn parse(name: &str) -> Option<RoofKind> {
        [
            RoofKind::Flat,
            RoofKind::Shed,
            RoofKind::Gable,
            RoofKind::Hip,
            RoofKind::Mansard,
        ]
        .into_iter()
        .find(|k| k.as_str() == name)
    }

    /// The CityGML 2.0 `RoofTypeType` code (CityJSON attribute `roofType`).
    pub fn citygml_roof_type(self) -> &'static str {
        match self {
            RoofKind::Flat => "1000",
            RoofKind::Shed => "1010",
            RoofKind::Gable => "1030",
            RoofKind::Hip => "1040",
            RoofKind::Mansard => "1060",
        }
    }
}

/// A closed 2-manifold of planar polygon faces, counter-clockwise seen from
/// outside, with no duplicate positions. A face may have holes (a courtyard in
/// the bottom or the top): `face_holes[i]` lists the hole loops of `faces[i]`,
/// each wound opposite to the outer loop, as Hew's import expects.
#[derive(Debug, Clone, PartialEq)]
pub struct Polyhedron {
    pub positions: Vec<[f64; 3]>,
    pub faces: Vec<Vec<usize>>,
    /// Parallel to `faces`; an empty entry is a face without holes.
    pub face_holes: Vec<Vec<Vec<usize>>>,
}

/// Why a roof cannot be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoofError {
    /// Not finite, not a rectangle within [`RECT_TOL_M`], or a side shorter
    /// than [`MIN_SIDE_M`].
    NotRectangle,
    /// A height that is not finite, an eave not above the base, or a ridge
    /// height not above zero on a non-flat roof.
    BadHeight,
    /// A ring of the footprint is not a simple polygon: it crosses or touches
    /// itself or another ring, a hole lies outside the outer ring or in
    /// another hole, a ring has under three corners or zero area, or an edge
    /// is shorter than [`MIN_SIDE_M`].
    NotSimple,
    /// The straight skeleton failed numerically on a footprint that looked
    /// simple.
    Skeleton,
    /// A roof face would be steeper than 80 degrees from the horizontal (unit
    /// normal z under [`semantics::ROOF_BUILD_MIN_Z`]): use a lower ridge.
    TooSteep,
    /// The roof kind exists only over a single rectangle (mansard): the
    /// footprint is anything else.
    RectangleOnly,
    /// An eave overhang that is not finite, is negative, is under
    /// [`MIN_SIDE_M`] without being zero, is wider than the footprint's short
    /// side, leaves less than [`MIN_SIDE_M`] between roof and wall top, or is
    /// put on a flat roof.
    BadOverhang,
    /// The solid built from the footprint failed the validator (not closed,
    /// not planar, a degenerate face, or no positive volume) and was
    /// refused.
    Invalid,
}

impl fmt::Display for RoofError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            RoofError::NotRectangle => "footprint is not a rectangle",
            RoofError::BadHeight => "roof height is not valid",
            RoofError::NotSimple => "footprint is not a simple polygon",
            RoofError::Skeleton => "the roof skeleton could not be computed",
            RoofError::TooSteep => "the roof would be steeper than 80 degrees",
            RoofError::RectangleOnly => "this roof kind needs a rectangular footprint",
            RoofError::BadOverhang => "eave overhang is not valid",
            RoofError::Invalid => "the roof solid failed validation",
        })
    }
}

impl std::error::Error for RoofError {}

type V2 = [f64; 2];

fn sub(a: V2, b: V2) -> V2 {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: V2, b: V2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn cross(a: V2, b: V2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn len(a: V2) -> f64 {
    a[0].hypot(a[1])
}

/// A checked rectangle in a frame whose first axis is the long side:
/// `origin + a * u + b * v` for `a` in `0..=l`, `b` in `0..=w`, `l >= w`,
/// `v` the left turn of `u` (so the corners run counter-clockwise). A turned
/// frame ([`Frame::turned`]) no longer has `l >= w`.
#[derive(Clone, Copy)]
struct Frame {
    origin: V2,
    u: V2,
    v: V2,
    l: f64,
    w: f64,
}

impl Frame {
    /// The same rectangle a quarter turn counter-clockwise on: from the next
    /// corner, with the sides swapped.
    fn turned(self) -> Frame {
        Frame {
            origin: [
                self.origin[0] + self.l * self.u[0],
                self.origin[1] + self.l * self.u[1],
            ],
            u: self.v,
            v: [-self.u[0], -self.u[1]],
            l: self.w,
            w: self.l,
        }
    }
}

fn frame(rect: [V2; 4]) -> Result<Frame, RoofError> {
    if rect.iter().flatten().any(|c| !c.is_finite()) {
        return Err(RoofError::NotRectangle);
    }
    // Twice the signed area, relative to the first corner.
    let r = |k: usize| sub(rect[k], rect[0]);
    let mut p = rect;
    if cross(r(1), r(2)) + cross(r(2), r(3)) < 0.0 {
        p = [rect[0], rect[3], rect[2], rect[1]];
    }
    let e = sub(p[1], p[0]);
    let w = sub(p[3], p[0]);
    let l0 = len(e);
    // Positive guards: huge finite corners overflow to inf or NaN here.
    if !(l0.is_finite() && l0 >= MIN_SIDE_M) {
        return Err(RoofError::NotRectangle);
    }
    let u = [e[0] / l0, e[1] / l0];
    let v = [-u[1], u[0]];
    let (along, w0) = (dot(w, u), dot(w, v));
    let far = sub(p[2], [p[1][0] + w[0], p[1][1] + w[1]]);
    // Right angle bounded against both sides, so the corner order does not
    // change the answer.
    let square = dot(e, w).abs() <= RECT_TOL_M * l0.min(len(w));
    let near = len(far) <= RECT_TOL_M;
    if !(square && near && along.abs() <= RECT_TOL_M && w0.is_finite() && w0 >= MIN_SIDE_M) {
        return Err(RoofError::NotRectangle);
    }
    if l0 >= w0 {
        Ok(Frame {
            origin: p[0],
            u,
            v,
            l: l0,
            w: w0,
        })
    } else {
        // Turn the frame a quarter so that the long side comes first.
        Ok(Frame {
            origin: p[1],
            u: v,
            v: [-u[0], -u[1]],
            l: w0,
            w: l0,
        })
    }
}

/// Distance from `p` to the segment `a`..`b`.
pub(crate) fn seg_dist(p: V2, a: V2, b: V2) -> f64 {
    let ab = sub(b, a);
    let q = dot(ab, ab);
    let t = if q > 0.0 {
        (dot(sub(p, a), ab) / q).clamp(0.0, 1.0)
    } else {
        0.0
    };
    len(sub(p, [a[0] + t * ab[0], a[1] + t * ab[1]]))
}

/// `ring` without trailing points that repeat point 0 (so point 0 keeps its
/// place), repeated points, and points strictly between their neighbours on
/// a straight line. A point is dropped only if every original point skipped
/// between the surviving neighbours stays within [`RECT_TOL_M`] of the new
/// segment, so a finely split bowed edge does not drift. A spike (collinear
/// but outside the neighbours' segment) stays.
pub(crate) fn simplify_ring(ring: &[V2]) -> Vec<V2> {
    let mut pts: Vec<V2> = ring.to_vec();
    while pts.len() >= 2 && len(sub(pts[0], pts[pts.len() - 1])) <= RECT_TOL_M {
        pts.pop();
    }
    let total = pts.len();
    let original = pts.clone();
    let mut orig: Vec<usize> = (0..total).collect();
    loop {
        let n = pts.len();
        if n < 3 {
            return pts;
        }
        let drop = (0..n).find(|&k| {
            let (pk, nk) = ((k + n - 1) % n, (k + 1) % n);
            let (a, p, b) = (pts[pk], pts[k], pts[nk]);
            if len(sub(p, a)) <= RECT_TOL_M {
                return true;
            }
            let ab = sub(b, a);
            let l = len(ab);
            if !(l > RECT_TOL_M
                && (cross(ab, sub(p, a)) / l).abs() <= RECT_TOL_M
                && dot(sub(p, a), ab) > 0.0
                && dot(sub(b, p), ab) > 0.0)
            {
                return false;
            }
            // Original points the new segment a..b would stand in for.
            let mut j = (orig[pk] + 1) % total;
            while j != orig[nk] {
                if seg_dist(original[j], a, b) > RECT_TOL_M {
                    return false;
                }
                j = (j + 1) % total;
            }
            true
        });
        match drop {
            Some(k) => {
                pts.remove(k);
                orig.remove(k);
            }
            None => return pts,
        }
    }
}

/// `ring` (closed polygon, last point not repeated) as a rectangle: exactly
/// four corners once repeated and collinear points are dropped, right angles
/// and equal opposite sides within [`RECT_TOL_M`]. The corners come back in
/// the ring's own order and direction. A ring that backtracks along an edge
/// or has a spike is not a rectangle.
pub fn rectangle_of(ring: &[[f64; 2]]) -> Option<[[f64; 2]; 4]> {
    if ring.iter().flatten().any(|c| !c.is_finite()) {
        return None;
    }
    let pts = simplify_ring(ring);
    let rect: [V2; 4] = pts.try_into().ok()?;
    frame(rect).ok()?;
    // The greedy drop above can peel a spike or a bowed edge one point at a
    // time; every original point must still lie on the rectangle's outline.
    let on_outline = |p: V2| {
        (0..4).any(|k| {
            let (a, b) = (rect[k], rect[(k + 1) % 4]);
            let ab = sub(b, a);
            let l = len(ab);
            dot(sub(p, a), ab) >= -RECT_TOL_M * l
                && dot(sub(b, p), ab) >= -RECT_TOL_M * l
                && (cross(ab, sub(p, a)) / l).abs() <= RECT_TOL_M
        })
    };
    ring.iter().all(|&p| on_outline(p)).then_some(rect)
}

/// [`rectangle_of`] if `ring` is one (returned unchanged). Otherwise, for a
/// ring of four corners within [`NEAR_RECT_M`] of a rectangle whose sides are
/// at least 1 m, that rectangle: the mean direction, centre and opposite side
/// lengths, corners in the ring's own order and direction.
pub fn near_rectangle(ring: &[[f64; 2]]) -> Option<[[f64; 2]; 4]> {
    if let Some(rect) = rectangle_of(ring) {
        return Some(rect);
    }
    if ring.iter().flatten().any(|c| !c.is_finite()) {
        return None;
    }
    let p: [V2; 4] = simplify_ring(ring).try_into().ok()?;
    // The two pairs of opposite sides, each summed in one direction.
    let [e0, e1, e2, e3] = [(1, 0), (2, 1), (2, 3), (3, 0)].map(|(a, b)| sub(p[a], p[b]));
    let (a, b) = (
        [e0[0] + e2[0], e0[1] + e2[1]],
        [e1[0] + e3[0], e1[1] + e3[1]],
    );
    let turn = 1f64.copysign(cross(a, b));
    let (l, w) = ((len(e0) + len(e2)) / 2.0, (len(e1) + len(e3)) / 2.0);
    // The second pair turned back a quarter onto the first, each weighed by its
    // length once more: an error across a long side moves its corners more. That
    // is the least squares direction for the four corners.
    let s = l.max(w);
    let d = [
        l / s * a[0] + w / s * turn * b[1],
        l / s * a[1] - w / s * turn * b[0],
    ];
    let n = len(d);
    let u = [d[0] / n, d[1] / n];
    let v = [-turn * u[1], turn * u[0]];
    // Relative to p[0], so large coordinates keep their precision.
    let mid: V2 =
        std::array::from_fn(|k| p[0][k] + p.iter().map(|q| q[k] - p[0][k]).sum::<f64>() / 4.0);
    let rect: [V2; 4] = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)]
        .map(|(s, t)| std::array::from_fn(|k| mid[k] + s * l * u[k] + t * w * v[k]));
    // Written so that a NaN fails each test.
    let close = l.min(w) >= NEAR_RECT_SIDE_M
        && (0..4).all(|k| len(sub(p[k], rect[k])) <= NEAR_RECT_M)
        && ring
            .iter()
            .all(|&q| (0..4).any(|k| seg_dist(q, rect[k], rect[(k + 1) % 4]) <= NEAR_RECT_M));
    (close && frame(rect).is_ok()).then_some(rect)
}

/// An overhang is 0 (none) or a finite length of at least [`MIN_SIDE_M`]
/// (a flat roof takes only 0; a roof needs enough slope too, see
/// [`roof_solid`]).
pub(crate) fn overhang_ok(overhang: f64) -> bool {
    overhang == 0.0 || (overhang.is_finite() && overhang >= MIN_SIDE_M)
}

fn heights_ok(base_z: f64, eave_z: f64, kind: RoofKind, ridge_h: f64) -> bool {
    // Walls under `MIN_SIDE_M` high would make duplicate points and slivers.
    let wall = eave_z - base_z;
    wall.is_finite()
        && wall >= MIN_SIDE_M
        // A rise under `MIN_SIDE_M` (or one lost to rounding over `eave_z`)
        // would make near-horizontal roof faces and collinear gable points.
        && (kind == RoofKind::Flat || {
            let top = eave_z + ridge_h;
            top.is_finite() && ridge_h >= MIN_SIDE_M && top - eave_z >= MIN_SIDE_M
        })
}

/// Walls from `base_z` to `eave_z` plus the roof on top, over `rect`: a
/// rectangle in XY, any rotation and any winding. `ridge_h` is the height of
/// the roof's highest point over the eave and is ignored for a flat roof.
///
/// - Shed: slopes across the short side; the low edge stays at `eave_z`, the
///   other long side rises by `ridge_h`.
/// - Gable: ridge along the long side, over the centre line; the two short
///   walls end in the gable.
/// - Hip: ridge along the long side, pulled in by half the short side from
///   each end. A square becomes a pyramid (no zero-length ridge).
/// - Mansard: a steep lower slope from the eave up to 70 % of `ridge_h`, in
///   by 15 % of the short side on every side, then a hip roof over the
///   smaller rectangle up to `ridge_h`.
///
/// `overhang` (m, 0 or at least [`MIN_SIDE_M`] and at most the short side) pushes the roof out past the
/// walls on all four sides: the roof is built over the rectangle grown by
/// `overhang`, the walls stay on `rect` up to `eave_z`, and a horizontal
/// soffit ring at `eave_z` joins them. There is no fascia: the slope meets the
/// soffit's outer edge. Gable ends (and the shed's sides and high edge) stand
/// vertical on the grown outline. With 0 the output is the plain roof.
/// Mansard inset and steepness use the grown sides. A flat roof takes no
/// overhang, and `overhang * rise / run` of the shallowest eave face (the
/// vertical gap between roof and wall top) must reach [`MIN_SIDE_M`]: else
/// [`RoofError::BadOverhang`].
///
/// When both sides are equal the first edge of `rect` (after the winding is
/// made counter-clockwise) is the long one.
pub fn roof_solid(
    rect: [[f64; 2]; 4],
    base_z: f64,
    eave_z: f64,
    kind: RoofKind,
    ridge_h: f64,
    overhang: f64,
) -> Result<Polyhedron, RoofError> {
    roof_solid_turned(rect, base_z, eave_z, kind, ridge_h, overhang, 0)
}

/// [`roof_solid`] with a gable or shed turned `turn` quarter turns
/// counter-clockwise on the rectangle: an odd turn puts the gable's ridge
/// along the short side, and the four turns of a shed rise toward the four
/// sides. Other kinds ignore `turn`.
pub fn roof_solid_turned(
    rect: [[f64; 2]; 4],
    base_z: f64,
    eave_z: f64,
    kind: RoofKind,
    ridge_h: f64,
    overhang: f64,
    turn: u8,
) -> Result<Polyhedron, RoofError> {
    let mut fr = frame(rect)?;
    if matches!(kind, RoofKind::Shed | RoofKind::Gable) {
        for _ in 0..turn % 4 {
            fr = fr.turned();
        }
    }
    if !heights_ok(base_z, eave_z, kind, ridge_h) {
        return Err(RoofError::BadHeight);
    }
    if !overhang_ok(overhang) {
        return Err(RoofError::BadOverhang);
    }
    let oh = overhang > 0.0;
    if oh && kind == RoofKind::Flat {
        // Roof and soffit would be coplanar: a slab of no thickness.
        return Err(RoofError::BadOverhang);
    }
    // The roof's frame: the same axes, grown by `overhang` on every side.
    let fr2 = if oh {
        Frame {
            origin: [
                fr.origin[0] - overhang * (fr.u[0] + fr.v[0]),
                fr.origin[1] - overhang * (fr.u[1] + fr.v[1]),
            ],
            l: fr.l + 2.0 * overhang,
            w: fr.w + 2.0 * overhang,
            ..fr
        }
    } else {
        fr
    };
    let (l, w) = (fr2.l, fr2.w);
    // The gap between the roof plane and the wall top is overhang * rise /
    // run of the shallowest roof face at the eave; it needs MIN_SIDE_M.
    if oh {
        let (rise, run) = match kind {
            RoofKind::Shed => (ridge_h, w),
            RoofKind::Mansard => (0.7 * ridge_h, 0.15 * w),
            _ => (ridge_h, w / 2.0),
        };
        // Divided first so a huge overhang cannot overflow; a grown frame that
        // is no longer finite, or a NaN, is refused too.
        // ponytail: an overhang wider than the footprint's short side is refused
        // (no real eave is; it also keeps the grown frame far from overflow).
        let grown_ok = overhang <= fr.w.min(fr.l)
            && l.is_finite()
            && w.is_finite()
            && fr2.origin.iter().all(|c| c.is_finite());
        if !(grown_ok && (overhang / run) * rise >= MIN_SIDE_M) {
            return Err(RoofError::BadOverhang);
        }
    }
    let top = eave_z + ridge_h;
    // Mansard: the upper rise (0.3 H) and the inset (0.15 w) need the same
    // minimum as the hip's rise, or the upper faces and break points degenerate.
    // A too-narrow outline is a footprint error, a too-small rise a height error
    // (w and ridge_h are finite here: frame and heights_ok checked them).
    if kind == RoofKind::Mansard {
        if 0.15 * w < MIN_SIDE_M {
            return Err(RoofError::NotRectangle);
        }
        if 0.3 * ridge_h < MIN_SIDE_M {
            return Err(RoofError::BadHeight);
        }
    }
    let at_in = |f: &Frame, a: f64, b: f64, z: f64| -> [f64; 3] {
        [
            f.origin[0] + a * f.u[0] + b * f.v[0],
            f.origin[1] + a * f.u[1] + b * f.v[1],
            z,
        ]
    };
    // The roof's points, over the (grown) frame.
    let at = |a: f64, b: f64, z: f64| at_in(&fr2, a, b, z);
    // 0..4 base corners A B C D on the walls' rectangle, 4..8 the roof's
    // corners at the eave, and with an overhang 8..12 the walls' corners at
    // the eave.
    let corner = |f: &Frame| [(0.0, 0.0), (f.l, 0.0), (f.l, f.w), (0.0, f.w)];
    let mut positions: Vec<[f64; 3]> = corner(&fr)
        .iter()
        .map(|&(a, b)| at_in(&fr, a, b, base_z))
        .collect();
    positions.extend(corner(&fr2).iter().map(|&(a, b)| at(a, b, eave_z)));
    if oh {
        positions.extend(corner(&fr).iter().map(|&(a, b)| at_in(&fr, a, b, eave_z)));
    }
    let (a0, b0, c0, d0) = (0, 1, 2, 3);
    let (a1, b1, c1, d1) = (4, 5, 6, 7);
    // Where the walls end: the roof's eave, or with an overhang their own.
    let (a2, b2, c2, d2) = if oh { (8, 9, 10, 11) } else { (a1, b1, c1, d1) };
    let mut faces = vec![vec![a0, d0, c0, b0]];
    let walls = |faces: &mut Vec<Vec<usize>>| {
        faces.push(vec![a0, b0, b2, a2]);
        faces.push(vec![b0, c0, c2, b2]);
        faces.push(vec![c0, d0, d2, c2]);
        faces.push(vec![d0, a0, a2, d2]);
    };
    let mut push = |p: [f64; 3]| {
        positions.push(p);
        positions.len() - 1
    };
    match kind {
        RoofKind::Flat => {
            walls(&mut faces);
            faces.push(vec![a1, b1, c1, d1]);
        }
        RoofKind::Shed if oh => {
            // The high long side rises to the top; the soffit stays at the
            // eave, so the sides and the high edge are vertical on the
            // grown outline.
            let (c3, d3) = (push(at(l, w, top)), push(at(0.0, w, top)));
            walls(&mut faces);
            faces.push(vec![b1, c1, c3]);
            faces.push(vec![d1, a1, d3]);
            faces.push(vec![c1, d1, d3, c3]);
            faces.push(vec![a1, b1, c3, d3]);
        }
        RoofKind::Shed => {
            // The high long side: eave corners C and D rise to the top.
            positions[c1][2] = top;
            positions[d1][2] = top;
            walls(&mut faces);
            faces.push(vec![a1, b1, c1, d1]);
        }
        RoofKind::Gable => {
            let e = push(at(0.0, w / 2.0, top));
            let f = push(at(l, w / 2.0, top));
            if oh {
                walls(&mut faces);
                faces.push(vec![c1, f, b1]);
                faces.push(vec![a1, e, d1]);
            } else {
                faces.push(vec![a0, b0, b1, a1]);
                faces.push(vec![c0, d0, d1, c1]);
                faces.push(vec![b0, c0, c1, f, b1]);
                faces.push(vec![d0, a0, a1, e, d1]);
            }
            faces.push(vec![a1, b1, f, e]);
            faces.push(vec![c1, d1, e, f]);
        }
        RoofKind::Hip | RoofKind::Mansard => {
            walls(&mut faces);
            // The ring the hip stands on: the eave, or the mansard's break.
            let [a, b, c, d] = if kind == RoofKind::Mansard {
                // ponytail: fixed proportions (break at 70 % of the height,
                // inset 15 % of the short side); upgrade = user parameters.
                let (inset, zb) = (0.15 * w, eave_z + 0.7 * ridge_h);
                let k = [
                    push(at(inset, inset, zb)),
                    push(at(l - inset, inset, zb)),
                    push(at(l - inset, w - inset, zb)),
                    push(at(inset, w - inset, zb)),
                ];
                faces.push(vec![a1, b1, k[1], k[0]]);
                faces.push(vec![b1, c1, k[2], k[1]]);
                faces.push(vec![c1, d1, k[3], k[2]]);
                faces.push(vec![d1, a1, k[0], k[3]]);
                k
            } else {
                [a1, b1, c1, d1]
            };
            // Same top points as a plain hip: the inset rectangle's ridge
            // starts at `inset + (w - 2 inset) / 2 = w / 2`.
            if l - w <= MIN_SIDE_M {
                let p = push(at(l / 2.0, w / 2.0, top));
                faces.push(vec![a, b, p]);
                faces.push(vec![b, c, p]);
                faces.push(vec![c, d, p]);
                faces.push(vec![d, a, p]);
            } else {
                let e = push(at(w / 2.0, w / 2.0, top));
                let f = push(at(l - w / 2.0, w / 2.0, top));
                faces.push(vec![a, b, f, e]);
                faces.push(vec![c, d, e, f]);
                faces.push(vec![b, c, f]);
                faces.push(vec![d, a, e]);
            }
        }
    }
    let mut face_holes = vec![Vec::new(); faces.len()];
    if oh {
        // The soffit, seen from below: the grown outline with the walls'
        // rectangle cut out (wound the other way).
        faces.push(vec![a1, d1, c1, b1]);
        face_holes.push(vec![vec![a2, b2, c2, d2]]);
    }
    let solid = Polyhedron {
        positions,
        faces,
        face_holes,
    };
    polygon::validate(&solid).map(|_| solid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rotated(angle: f64, c: V2, l: f64, w: f64) -> Vec<V2> {
        let (s, k) = angle.sin_cos();
        [[0.0, 0.0], [l, 0.0], [l, w], [0.0, w]]
            .iter()
            .map(|p| [c[0] + p[0] * k - p[1] * s, c[1] + p[0] * s + p[1] * k])
            .collect()
    }

    #[test]
    fn accepts_a_rotated_rectangle_with_extra_collinear_points() {
        let mut ring = rotated(0.7, [500.0, -300.0], 12.0, 5.0);
        let mid = [
            (ring[0][0] + ring[1][0]) / 2.0,
            (ring[0][1] + ring[1][1]) / 2.0,
        ];
        ring.insert(1, mid);
        let rect = rectangle_of(&ring).expect("rectangle");
        assert_eq!(rect.to_vec(), vec![ring[0], ring[2], ring[3], ring[4]]);
    }

    #[test]
    fn rejects_trapezoid_l_shape_and_near_rectangle() {
        let trapezoid = [[0.0, 0.0], [10.0, 0.0], [8.0, 5.0], [2.0, 5.0]];
        assert!(rectangle_of(&trapezoid).is_none());
        let l_shape = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 4.0],
            [4.0, 4.0],
            [4.0, 8.0],
            [0.0, 8.0],
        ];
        assert!(rectangle_of(&l_shape).is_none());
        let off = [[0.0, 0.0], [10.0, 0.0], [10.001, 5.0], [0.0, 5.0]];
        assert!(rectangle_of(&off).is_none());
        assert!(rectangle_of(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]).is_none());
    }

    #[test]
    fn bad_input_is_refused() {
        let r = [[0.0, 0.0], [10.0, 0.0], [10.0, 5.0], [0.0, 5.0]];
        assert_eq!(
            roof_solid(r, 0.0, 3.0, RoofKind::Gable, 0.0, 0.0),
            Err(RoofError::BadHeight)
        );
        assert_eq!(
            roof_solid(r, 0.0, 3.0, RoofKind::Gable, f64::NAN, 0.0),
            Err(RoofError::BadHeight)
        );
        assert_eq!(
            roof_solid(r, 3.0, 3.0, RoofKind::Flat, 0.0, 0.0),
            Err(RoofError::BadHeight)
        );
        assert!(roof_solid(r, 0.0, 3.0, RoofKind::Flat, 0.0, 0.0).is_ok());
        let thin = [[0.0, 0.0], [10.0, 0.0], [10.0, 0.005], [0.0, 0.005]];
        assert_eq!(
            roof_solid(thin, 0.0, 3.0, RoofKind::Flat, 0.0, 0.0),
            Err(RoofError::NotRectangle)
        );
    }

    #[test]
    fn review_cases_are_refused() {
        let r = [[0.0, 0.0], [10.0, 0.0], [10.0, 5.0], [0.0, 5.0]];
        // A rise below 1 cm, or one lost to rounding over the eave.
        assert_eq!(
            roof_solid(r, 0.0, 3.0, RoofKind::Gable, 1e-20, 0.0),
            Err(RoofError::BadHeight)
        );
        assert_eq!(
            roof_solid(r, 0.0, 3.0, RoofKind::Hip, 0.005, 0.0),
            Err(RoofError::BadHeight)
        );
        // Finite corners whose side overflows.
        let huge = [[-1e308, 0.0], [1e308, 0.0], [1e308, 5.0], [-1e308, 5.0]];
        assert_eq!(
            roof_solid(huge, 0.0, 3.0, RoofKind::Flat, 0.0, 0.0),
            Err(RoofError::NotRectangle)
        );
        // A spike out of an edge and a point backtracking past a corner.
        let spike = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 5.0],
            [5.0, 5.0],
            [5.0, 100.0],
            [5.0, 5.0],
            [0.0, 5.0],
        ];
        assert_eq!(rectangle_of(&spike), None);
        let back = [
            [0.0, 0.0],
            [20.0, 0.0],
            [10.0, 0.0],
            [10.0, 5.0],
            [0.0, 5.0],
        ];
        assert_eq!(rectangle_of(&back), None);
        // A bowed edge split finely enough that each point alone looks straight.
        let mut bowed: Vec<[f64; 2]> = (0..=1000)
            .map(|k| {
                let x = k as f64 / 100.0;
                [x, 1e-3 * (x * (10.0 - x)) / 25.0]
            })
            .collect();
        bowed.extend([[10.0, 5.0], [0.0, 5.0]]);
        assert_eq!(rectangle_of(&bowed), None);
    }

    #[test]
    fn hip_over_a_square_is_a_pyramid() {
        let r = [[0.0, 0.0], [6.0, 0.0], [6.0, 6.0], [0.0, 6.0]];
        let p = roof_solid(r, 0.0, 3.0, RoofKind::Hip, 2.0, 0.0).unwrap();
        assert_eq!(p.positions.len(), 9);
        assert_eq!(p.faces.len(), 1 + 4 + 4);
    }
}
