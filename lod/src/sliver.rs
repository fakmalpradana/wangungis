//! Whether a face would fail val3dity for a turned triangle once exported.

use crate::fit::inside;
use crate::newell_normal;

/// val3dity's limit on how far the triangles of one face may be turned, degrees.
const SLIVER_DEG: f64 = 20.0;
/// A triangle lower than this many 0.1 mm grid steps turns that far by rounding
/// alone, and the city's rounding is not this building's: it counts as turned.
const SLIVER_UNITS: f64 = 10.0;

/// `rings` is the outer ring of a face, then its holes, in project coordinates
/// (the rounding grid starts at their origin), and `normal` its unit normal.
///
/// Whether three corners of a face span a triangle inside it that is turned by
/// more than [`SLIVER_DEG`] from the face once rounded to the export's 0.1 mm
/// grid. Three corners nearly on a line do that on a face that is flat to a
/// fraction of a millimeter, and val3dity refuses it (204). It triangulates by
/// constrained Delaunay, so a triple counts only when no corner that it can see
/// lies in its circle: corners on an eave line where a neighbour's wall ends are
/// nearly on a line too, and never make a triangle of their own there. A corner
/// that nearly touches the ring's other side pinches the face to nothing, and
/// that side has no other triangle: it always counts.
pub fn has_sliver(rings: &[Vec<[f64; 3]>], normal: [f64; 3]) -> bool {
    let n = normal;
    // As val3dity does: triangulated with the steepest axis of the normal left out.
    let drop = (0..3)
        .max_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs()))
        .unwrap_or(2);
    let flat = |p: [f64; 3]| [p[(drop + 1) % 3], p[(drop + 2) % 3]];
    let Some(&o) = rings.first().and_then(|r| r.first()) else {
        return false;
    };
    // In grid units, rounded where the export rounds (its grid starts at the
    // project's origin), then taken from the first corner.
    let grid = |p: &[f64; 3]| [0, 1, 2].map(|k| (p[k] * 1e4).round() - (o[k] * 1e4).round());
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let points: Vec<[f64; 3]> = rings.iter().flatten().map(grid).collect();
    let plan: Vec<[f64; 2]> = points.iter().map(|&p| flat(p)).collect();
    let rings: Vec<Vec<[f64; 2]>> = rings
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
                    || turn_of(a, b, c) != 0
                        && inside(&rings, mid)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn unit_normal(ring: &[[f64; 3]]) -> [f64; 3] {
        let n = newell_normal(ring);
        let len = n[0].hypot(n[1]).hypot(n[2]);
        n.map(|v| v / len)
    }

    fn check(ring: &[[f64; 3]]) -> bool {
        has_sliver(&[ring.to_vec()], unit_normal(ring))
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
            assert!(!check(&roof), "{off}");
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
        assert!(has_sliver(&[needle.to_vec()], [0.0, 0.0, 1.0]));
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
        assert!(check(&ring));
    }

    /// Three corners exactly on a line in plan make no triangle, however the
    /// heights are rounded.
    #[test]
    fn corners_in_line_across_a_face_are_no_sliver() {
        let shed = |x: f64, y: f64| [x, y, 3.0 + x / 3.0];
        let ring = [
            shed(0.0, 0.0),
            shed(10.0, 0.0),
            shed(10.0, 10.0),
            shed(3.0, 10.0),
            shed(3.0, 3.0),
            shed(0.0, 3.0),
        ];
        let len = (1.0_f64 + 1.0 / 9.0).sqrt();
        let normal = [-1.0 / 3.0 / len, 0.0, 1.0 / len];
        assert!(!has_sliver(&[ring.to_vec()], normal));
        assert!(!has_sliver(&[], normal) && !has_sliver(&[vec![]], normal));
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
}
