//! One closed solid from a footprint and several roof parts. In plan, the
//! outline sides, the sides of the parts and the lines where two planes of a
//! part meet are cut into an arrangement on an integer grid; every cell gets
//! the one plane that roofs it, and the walls follow from the differences
//! between neighbouring cells.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use crate::fit::inside;
use crate::polygon::{Layout, layout, validate};
use crate::{
    MIN_FACE_AREA_M2, MIN_SIDE_M, Polyhedron, RECT_TOL_M, RoofError, V2, cross, dot, len, seg_dist,
    sub,
};

/// One part of a roof: a rectangle in plan, its height the lowest of its planes.
#[derive(Debug, Clone, PartialEq)]
pub struct RoofPiece {
    /// Corners in XY, counter-clockwise.
    pub quad: [[f64; 2]; 4],
    /// `z = p[0] + p[1] x + p[2] y`, in the same frame as the rings.
    pub planes: Vec<[f64; 3]>,
}

/// Cells of one roof face smaller than this (m²) go to a neighbour.
const MIN_CELL_AREA_M2: f64 = 0.3;
/// So do cells narrower than this (m), as twice the area over the perimeter.
const MIN_CELL_WIDTH_M: f64 = 0.12;
/// Grid units per metre of the plan arrangement (2^30, under a nanometre).
const GRID: f64 = 1_073_741_824.0;
/// Farthest a footprint may reach from its first corner (m, 2^14). Grid
/// coordinates then stay under 2^45 and their products far inside `i128`.
const MAX_EXTENT_M: f64 = 16_384.0;
/// How far past the footprint's box (m) the parts are cut off.
const BOX_MARGIN_M: f64 = 1.0;
/// Rounds of splitting edges at nodes and crossings before giving up.
const NODE_ROUNDS: usize = 8;

type Grid = [i64; 2];

/// Twice the signed area of the triangle `a b c`, exact.
fn orient(a: Grid, b: Grid, c: Grid) -> i128 {
    let d = |p: Grid, k: usize| i128::from(p[k]) - i128::from(a[k]);
    d(b, 0) * d(c, 1) - d(b, 1) * d(c, 0)
}

/// Whether two segments cross at one point inside both, exact.
fn crosses(a: Grid, b: Grid, c: Grid, d: Grid) -> bool {
    let (s, t) = (orient(a, b, c).signum(), orient(a, b, d).signum());
    let (u, v) = (orient(c, d, a).signum(), orient(c, d, b).signum());
    s * t < 0 && u * v < 0
}

/// Counter-clockwise order of the directions from `o` to `a` and to `b`, exact.
fn by_angle(o: Grid, a: Grid, b: Grid) -> Ordering {
    let lower = |p: Grid| p[1] < o[1] || (p[1] == o[1] && p[0] < o[0]);
    lower(a)
        .cmp(&lower(b))
        .then_with(|| 0.cmp(&orient(o, a, b)))
}

/// Undirected plan edges `(low, high)`, each with the outline side it is on.
type Edges = BTreeMap<(usize, usize), Option<usize>>;

fn key(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

/// A region of the plan: its outer loop (counter-clockwise), the loops of its
/// holes, and a point inside it.
struct Cell {
    outer: Vec<usize>,
    holes: Vec<Vec<usize>>,
    probe: V2,
}

impl Cell {
    fn half_edges(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        std::iter::once(&self.outer)
            .chain(&self.holes)
            .flat_map(|l| (0..l.len()).map(move |k| (l[k], l[(k + 1) % l.len()])))
    }
}

/// The nodes of the plan arrangement, relative to the first outline corner.
struct Plan {
    xy: Vec<V2>,
    grid: Vec<Grid>,
    /// The footprint's rings, local; node `i` is outline point `i` for every
    /// outline point.
    rings: Vec<Vec<V2>>,
    /// Outline sides as node pairs, interior on the left.
    sides: Vec<(usize, usize)>,
}

impl Plan {
    /// The outline's nodes and sides; `NotSimple` if the outline crosses
    /// itself or a hole is not a courtyard of the outer ring.
    fn new(l: &Layout, origin: V2) -> Result<Plan, RoofError> {
        let xy: Vec<V2> = l.pts.iter().map(|&p| sub(p, origin)).collect();
        if xy.iter().flatten().any(|c| c.abs() > MAX_EXTENT_M) {
            return Err(RoofError::NotSimple);
        }
        let plan = Plan {
            grid: xy.iter().map(|&p| to_grid(p)).collect(),
            rings: (0..l.rings.len())
                .map(|r| l.ring(r).iter().map(|&p| sub(p, origin)).collect())
                .collect(),
            sides: (0..l.pts.len()).map(|i| (i, l.next[i])).collect(),
            xy,
        };
        let g = &plan.grid;
        for (i, &(a, b)) in plan.sides.iter().enumerate() {
            for &(c, d) in &plan.sides[..i] {
                if crosses(g[a], g[b], g[c], g[d]) {
                    return Err(RoofError::NotSimple);
                }
            }
        }
        // `noded` would split a side at a corner this close to it, but the
        // ground face would keep the side whole.
        let near = RECT_TOL_M + 2.0 / GRID;
        for &(a, b) in &plan.sides {
            let (pa, pb) = (plan.xy[a], plan.xy[b]);
            if (0..plan.xy.len()).any(|n| n != a && n != b && seg_dist(plan.xy[n], pa, pb) <= near)
            {
                return Err(RoofError::NotSimple);
            }
        }
        for (r, ring) in plan.rings.iter().enumerate().skip(1) {
            let p = ring[0];
            let in_ring = |k: usize| inside(std::slice::from_ref(&plan.rings[k]), p);
            if !in_ring(0) || (1..plan.rings.len()).any(|k| k != r && in_ring(k)) {
                return Err(RoofError::NotSimple);
            }
        }
        Ok(plan)
    }

    /// The node at `p`: an existing one within [`RECT_TOL_M`], else a new one,
    /// moved onto an outline side that is that close.
    fn node(&mut self, mut p: V2) -> usize {
        // ponytail: linear search; a building has a few thousand nodes at most.
        if let Some(i) = self.xy.iter().position(|&q| len(sub(p, q)) <= RECT_TOL_M) {
            return i;
        }
        for &(a, b) in &self.sides {
            let (a, b) = (self.xy[a], self.xy[b]);
            if seg_dist(p, a, b) <= RECT_TOL_M {
                let ab = sub(b, a);
                let t = dot(sub(p, a), ab) / dot(ab, ab);
                p = [a[0] + t * ab[0], a[1] + t * ab[1]];
                break;
            }
        }
        self.xy.push(p);
        self.grid.push(to_grid(p));
        self.xy.len() - 1
    }

    /// Splits `edges` at every node on them and at every crossing, until they
    /// only meet at nodes.
    fn noded(&mut self, mut edges: Edges) -> Result<Edges, RoofError> {
        // Rounding to the grid can put a node a unit off the tolerance.
        let near = RECT_TOL_M + 2.0 / GRID;
        for _ in 0..NODE_ROUNDS {
            let mut changed = false;
            let mut split = Edges::new();
            for (&(a, b), &side) in &edges {
                let (pa, pb) = (self.xy[a], self.xy[b]);
                let ab = sub(pb, pa);
                let mut on: Vec<(f64, usize)> = (0..self.xy.len())
                    .filter(|&n| n != a && n != b && seg_dist(self.xy[n], pa, pb) <= near)
                    .map(|n| (dot(sub(self.xy[n], pa), ab) / dot(ab, ab), n))
                    .filter(|&(t, _)| t > 0.0 && t < 1.0)
                    .collect();
                on.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
                changed |= !on.is_empty();
                let mut from = a;
                for to in on.iter().map(|n| n.1).chain([b]) {
                    let e = split.entry(key(from, to)).or_insert(None);
                    *e = e.or(side);
                    from = to;
                }
            }
            edges = split;
            let list: Vec<(usize, usize)> = edges.keys().copied().collect();
            let mut found = Vec::new();
            for (i, &(a, b)) in list.iter().enumerate() {
                for &(c, d) in &list[..i] {
                    let g = &self.grid;
                    if crosses(g[a], g[b], g[c], g[d]) {
                        // From the exact values, so `t` is in 0..1 however
                        // close to parallel the two are.
                        let (u, v) = (orient(g[c], g[d], g[a]), orient(g[c], g[d], g[b]));
                        let t = u as f64 / (u - v) as f64;
                        let (p, q) = (self.xy[a], self.xy[b]);
                        found.push([p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1])]);
                    }
                }
            }
            changed |= !found.is_empty();
            for p in found {
                self.node(p);
            }
            if !changed {
                return Ok(edges);
            }
        }
        Err(RoofError::Invalid)
    }

    /// Twice the signed area of a loop, exact.
    fn area2(&self, l: &[usize]) -> i128 {
        (1..l.len().saturating_sub(1))
            .map(|k| orient(self.grid[l[0]], self.grid[l[k]], self.grid[l[k + 1]]))
            .sum()
    }

    fn area(&self, cell: &Cell) -> f64 {
        std::iter::once(&cell.outer)
            .chain(&cell.holes)
            .map(|l| self.area2(l) as f64 / (2.0 * GRID * GRID))
            .sum()
    }

    fn dist(&self, a: usize, b: usize) -> f64 {
        len(sub(self.xy[a], self.xy[b]))
    }

    /// Boundary loops of the graph, each with its region on the left. Every
    /// half-edge is in one loop; a loop that passes a node twice is split.
    fn loops(&self, edges: &Edges) -> Vec<Vec<usize>> {
        let mut around: Vec<Vec<usize>> = vec![Vec::new(); self.xy.len()];
        for &(a, b) in edges.keys() {
            around[a].push(b);
            around[b].push(a);
        }
        for (v, list) in around.iter_mut().enumerate() {
            list.sort_by(|&a, &b| by_angle(self.grid[v], self.grid[a], self.grid[b]));
        }
        let mut seen = BTreeSet::new();
        let mut loops = Vec::new();
        for start in edges.keys().flat_map(|&(a, b)| [(a, b), (b, a)]) {
            let (mut u, mut v) = start;
            let mut walk = Vec::new();
            // The next half-edge is a permutation, so the walk comes back.
            while seen.insert((u, v)) {
                walk.push(u);
                let list = &around[v];
                let Some(k) = list.iter().position(|&x| x == u) else {
                    break;
                };
                (u, v) = (v, list[(k + list.len() - 1) % list.len()]);
            }
            let mut path: Vec<usize> = Vec::new();
            for n in walk {
                if let Some(k) = path.iter().position(|&x| x == n) {
                    loops.push(path.split_off(k));
                }
                path.push(n);
            }
            loops.push(path);
        }
        loops.retain(|l| l.len() >= 3);
        loops
    }

    /// A point left of the longest edge of `l`, halfway to whatever is there.
    fn probe(&self, l: &[usize], edges: &Edges) -> Option<V2> {
        let m = l.len();
        let (a, b) = (0..m)
            .map(|k| (l[k], l[(k + 1) % m]))
            .max_by(|x, y| self.dist(x.0, x.1).total_cmp(&self.dist(y.0, y.1)))?;
        let (pa, pb) = (self.xy[a], self.xy[b]);
        let d = self.dist(a, b);
        let mid = [(pa[0] + pb[0]) / 2.0, (pa[1] + pb[1]) / 2.0];
        let n = [(pa[1] - pb[1]) / d, (pb[0] - pa[0]) / d];
        let mut reach = 1.0f64;
        for &(c, e) in edges.keys() {
            if key(c, e) == key(a, b) {
                continue;
            }
            let (pc, v) = (self.xy[c], sub(self.xy[e], self.xy[c]));
            // Which side of the ray each end is on. One value per node, so
            // rounding cannot let the ray slip between two edges at a node.
            let side = |p: V2| cross(n, sub(p, mid));
            let (sc, se) = (side(pc), side(self.xy[e]));
            let t = cross(sub(pc, mid), v) / cross(n, v);
            if sc.min(se) <= 0.0 && sc.max(se) >= 0.0 && sc != se && t > 0.0 {
                reach = reach.min(t);
            }
        }
        Some([mid[0] + n[0] * reach / 2.0, mid[1] + n[1] * reach / 2.0])
    }

    /// The regions of the graph that lie in the footprint.
    fn cells(&self, edges: &Edges) -> Result<Vec<Cell>, RoofError> {
        let mut cells = Vec::new();
        let mut holes = Vec::new();
        for l in self.loops(edges) {
            let area = self.area2(&l);
            let Some(probe) = self.probe(&l, edges) else {
                continue;
            };
            if !inside(&self.rings, probe) {
                continue;
            }
            if area > 0 {
                cells.push(Cell {
                    outer: l,
                    holes: Vec::new(),
                    probe,
                });
            } else if area < 0 {
                holes.push((l, probe));
            }
        }
        for (hole, probe) in holes {
            let around = (0..cells.len())
                .filter(|&i| {
                    let ring: Vec<V2> = cells[i].outer.iter().map(|&n| self.xy[n]).collect();
                    inside(&[ring], probe)
                })
                .min_by_key(|&i| self.area2(&cells[i].outer));
            cells[around.ok_or(RoofError::Invalid)?].holes.push(hole);
        }
        Ok(cells)
    }
}

fn to_grid(p: V2) -> Grid {
    // Saturates; only points far outside the checked extent could.
    [(p[0] * GRID).round() as i64, (p[1] * GRID).round() as i64]
}

fn height(plane: &[f64; 3], p: V2) -> f64 {
    plane[0] + plane[1] * p[0] + plane[2] * p[1]
}

/// Signed distance of `p` left of the line `a`..`b`, or `None` if `a` is `b`.
fn left_of(a: V2, b: V2, p: V2) -> Option<f64> {
    let d = sub(b, a);
    let l = len(d);
    (l > RECT_TOL_M).then(|| cross([d[0] / l, d[1] / l], sub(p, a)))
}

/// A part in local coordinates.
struct Part {
    quad: [V2; 4],
    planes: Vec<[f64; 3]>,
}

impl Part {
    fn new(piece: &RoofPiece, origin: V2) -> Result<Part, RoofError> {
        let quad = piece.quad.map(|p| sub(p, origin));
        let planes: Vec<[f64; 3]> = piece
            .planes
            .iter()
            .map(|p| [height(p, origin), p[1], p[2]])
            .collect();
        let finite = quad.iter().flatten().all(|c| c.is_finite())
            && planes.iter().flatten().all(|c| c.is_finite());
        if !finite || planes.is_empty() {
            return Err(RoofError::Invalid);
        }
        Ok(Part { quad, planes })
    }

    /// Whether the quad has any area; one without it roofs nothing.
    fn solid(&self) -> bool {
        let q = &self.quad;
        let area2 = cross(sub(q[2], q[0]), sub(q[3], q[1]));
        area2 > 2.0 * MIN_FACE_AREA_M2
    }

    /// Whether `p` is in the quad, or at most `slack` outside it.
    fn contains(&self, p: V2, slack: f64) -> bool {
        self.solid()
            && (0..4).all(|k| {
                left_of(self.quad[k], self.quad[(k + 1) % 4], p).is_none_or(|d| d >= -slack)
            })
    }
}

/// The part of a convex polygon where `f` is at least zero.
fn clip(poly: &[V2], f: impl Fn(V2) -> f64) -> Vec<V2> {
    let mut out = Vec::new();
    for k in 0..poly.len() {
        let (a, b) = (poly[k], poly[(k + 1) % poly.len()]);
        let (fa, fb) = (f(a), f(b));
        if fa >= 0.0 {
            out.push(a);
        }
        if (fa >= 0.0) != (fb >= 0.0) {
            let t = fa / (fa - fb);
            out.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
        }
    }
    out
}

/// The plan segments of one part, cut off at `frame`: its sides, and the lines
/// where two of its planes meet and are both the lowest.
fn segments(part: &Part, frame: &[V2; 4]) -> Vec<(V2, V2)> {
    if !part.solid() {
        return Vec::new();
    }
    let mut region = frame.to_vec();
    for k in 0..4 {
        let (a, b) = (part.quad[k], part.quad[(k + 1) % 4]);
        region = clip(&region, |p| left_of(a, b, p).unwrap_or(0.0));
    }
    let mut out: Vec<(V2, V2)> = (0..region.len())
        .map(|k| (region[k], region[(k + 1) % region.len()]))
        .collect();
    let Some(&c) = region.first() else {
        return out;
    };
    let reach = len(sub(frame[2], frame[0]));
    let planes = &part.planes;
    for i in 0..planes.len() {
        for j in 0..i {
            let d: [f64; 3] = std::array::from_fn(|k| planes[i][k] - planes[j][k]);
            let slope = len([d[1], d[2]]);
            // Else the two differ by the same height everywhere: no line.
            if !(slope.is_finite() && slope * reach > RECT_TOL_M) {
                continue;
            }
            let n = [d[1] / slope, d[2] / slope];
            let off = height(&d, c) / slope;
            let o = [c[0] - off * n[0], c[1] - off * n[1]];
            let far = reach + off.abs();
            let mut seg = [
                [o[0] + far * n[1], o[1] - far * n[0]],
                [o[0] - far * n[1], o[1] + far * n[0]],
            ];
            let mut alive = true;
            // Inside the region, and under every other plane.
            let mut cut = |f: &dyn Fn(V2) -> f64| {
                let (a, b) = (f(seg[0]), f(seg[1]));
                if a < -RECT_TOL_M && b < -RECT_TOL_M {
                    alive = false;
                } else if a < -RECT_TOL_M || b < -RECT_TOL_M {
                    let t = (a / (a - b)).clamp(0.0, 1.0);
                    let m = [
                        seg[0][0] + t * (seg[1][0] - seg[0][0]),
                        seg[0][1] + t * (seg[1][1] - seg[0][1]),
                    ];
                    seg[usize::from(b < a)] = m;
                }
            };
            for k in 0..region.len() {
                let (a, b) = (region[k], region[(k + 1) % region.len()]);
                if left_of(a, b, a).is_some() {
                    cut(&|p| left_of(a, b, p).unwrap_or(0.0));
                }
            }
            for (m, q) in planes.iter().enumerate() {
                if m != i && m != j {
                    cut(&|p| height(q, p) - height(&planes[i], p));
                }
            }
            if alive && len(sub(seg[0], seg[1])) > RECT_TOL_M {
                out.push((seg[0], seg[1]));
            }
        }
    }
    out
}

fn root(up: &mut [usize], mut i: usize) -> usize {
    while up[i] != i {
        up[i] = up[up[i]];
        i = up[i];
    }
    i
}

/// Gives every roof face that is too small or too narrow the plane of the
/// neighbour it shares the longest boundary with. Returns the area moved (m²).
fn absorb_thin(plan: &Plan, cells: &[Cell], label: &mut [usize]) -> f64 {
    let owner: BTreeMap<(usize, usize), usize> = cells
        .iter()
        .enumerate()
        .flat_map(|(i, c)| c.half_edges().map(move |e| (e, i)))
        .collect();
    let first = label.to_vec();
    // Every change joins two faces into one, so this ends.
    for _ in 0..cells.len() {
        let mut up: Vec<usize> = (0..cells.len()).collect();
        for (&(a, b), &i) in &owner {
            if let Some(&j) = owner.get(&(b, a))
                && label[i] == label[j]
            {
                let (x, y) = (root(&mut up, i), root(&mut up, j));
                up[x.max(y)] = x.min(y);
            }
        }
        let roots: Vec<usize> = (0..cells.len()).map(|i| root(&mut up, i)).collect();
        // Area, perimeter and boundary length per neighbouring plane.
        let mut faces: BTreeMap<usize, (f64, f64, BTreeMap<usize, f64>)> = BTreeMap::new();
        for (i, cell) in cells.iter().enumerate() {
            let face = faces.entry(roots[i]).or_default();
            face.0 += plan.area(cell);
            for (a, b) in cell.half_edges() {
                let other = owner.get(&(b, a));
                if other.is_some_and(|&j| roots[j] == roots[i]) {
                    continue;
                }
                let d = plan.dist(a, b);
                face.1 += d;
                if let Some(&j) = other {
                    *face.2.entry(label[j]).or_default() += d;
                }
            }
        }
        let thin = faces
            .iter()
            .filter(|(_, f)| {
                !f.2.is_empty() && (f.0 < MIN_CELL_AREA_M2 || 2.0 * f.0 < MIN_CELL_WIDTH_M * f.1)
            })
            .min_by(|a, b| a.1.0.total_cmp(&b.1.0));
        let Some((&r, face)) = thin else {
            break;
        };
        let Some((&to, _)) = face.2.iter().max_by(|a, b| a.1.total_cmp(b.1)) else {
            break;
        };
        for i in 0..cells.len() {
            if roots[i] == r {
                label[i] = to;
            }
        }
    }
    // A cell counts once, and not at all if it is back on its own plane.
    (0..cells.len())
        .filter(|&i| label[i] != first[i])
        .map(|i| plan.area(&cells[i]))
        .sum()
}

/// An edge of the roof: the planes left and right of it going from its lower
/// node number to its higher one, and the outline side it is on.
#[derive(Clone, Copy)]
struct Border {
    left: Option<usize>,
    right: Option<usize>,
    side: Option<usize>,
}

type Borders = BTreeMap<(usize, usize), Border>;

/// The plane left of the walk `a` to `b`.
fn plane_left(borders: &Borders, a: usize, b: usize) -> Option<usize> {
    let e = borders.get(&key(a, b))?;
    if a < b { e.left } else { e.right }
}

fn border(
    a: usize,
    b: usize,
    left: Option<usize>,
    right: Option<usize>,
    side: Option<usize>,
) -> Border {
    if a < b {
        Border { left, right, side }
    } else {
        Border {
            left: right,
            right: left,
            side,
        }
    }
}

/// Splits every edge where the planes on its two sides cross in height, so
/// that each stretch of wall has one higher side.
fn split_crossings(plan: &mut Plan, borders: &mut Borders, planes: &[[f64; 3]]) {
    let edges: Vec<((usize, usize), Border)> = borders.iter().map(|(&k, &e)| (k, e)).collect();
    for ((a, b), e) in edges {
        let (Some(l), Some(r)) = (e.left, e.right) else {
            continue;
        };
        let (pa, pb) = (plan.xy[a], plan.xy[b]);
        let step = |p: V2| height(&planes[l], p) - height(&planes[r], p);
        let (da, db) = (step(pa), step(pb));
        if !(da.abs() > RECT_TOL_M && db.abs() > RECT_TOL_M && (da > 0.0) != (db > 0.0)) {
            continue;
        }
        let t = da / (da - db);
        let p = [pa[0] + t * (pb[0] - pa[0]), pa[1] + t * (pb[1] - pa[1])];
        if len(sub(p, pa)) <= RECT_TOL_M || len(sub(p, pb)) <= RECT_TOL_M {
            continue;
        }
        // Not `node`: the point is on this edge and no other.
        plan.xy.push(p);
        plan.grid.push(to_grid(p));
        let n = plan.xy.len() - 1;
        borders.remove(&(a, b));
        borders.insert(key(a, n), border(a, n, e.left, e.right, e.side));
        borders.insert(key(n, b), border(n, b, e.left, e.right, e.side));
    }
}

/// Removes the nodes an edge merely runs through, so faces and walls are not
/// split there. Outline corners, and points where the two heights meet, stay.
fn dissolve(plan: &Plan, borders: &mut Borders, planes: &[[f64; 3]]) {
    let corners = plan.sides.len();
    let mut around: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for &(a, b) in borders.keys() {
        around.entry(a).or_default().insert(b);
        around.entry(b).or_default().insert(a);
    }
    // The nodes each edge already stands in for.
    let mut gone: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    for v in around.keys().copied().collect::<Vec<_>>() {
        let next: Vec<usize> = around[&v].iter().copied().collect();
        let [a, b] = next[..] else {
            continue;
        };
        let (left, right) = (plane_left(borders, a, v), plane_left(borders, v, a));
        let side = borders.get(&key(a, v)).and_then(|e| e.side);
        let same = v >= corners
            && left == plane_left(borders, v, b)
            && right == plane_left(borders, b, v)
            && side == borders.get(&key(v, b)).and_then(|e| e.side)
            && !borders.contains_key(&key(a, b));
        let behind = [key(a, v), key(v, b)];
        let straight = behind
            .iter()
            .filter_map(|k| gone.get(k))
            .flatten()
            .chain([&v])
            .all(|&n| seg_dist(plan.xy[n], plan.xy[a], plan.xy[b]) <= RECT_TOL_M);
        let meet = |n: usize| match (left, right) {
            (Some(l), Some(r)) => {
                (height(&planes[l], plan.xy[n]) - height(&planes[r], plan.xy[n])).abs()
                    <= RECT_TOL_M
            }
            _ => false,
        };
        if !(same && straight) || (meet(v) && !(meet(a) && meet(b))) {
            continue;
        }
        borders.remove(&key(a, v));
        borders.remove(&key(v, b));
        let mut all = vec![v];
        for k in behind {
            all.extend(gone.remove(&k).unwrap_or_default());
        }
        gone.insert(key(a, b), all);
        borders.insert(key(a, b), border(a, b, left, right, side));
        for (from, to) in [(a, b), (b, a)] {
            if let Some(s) = around.get_mut(&from) {
                s.remove(&v);
                s.insert(to);
            }
        }
    }
}

/// The points of the solid, one per distinct height over each plan node.
struct Heights {
    positions: Vec<[f64; 3]>,
    /// The roof point of a node under a plane.
    top: BTreeMap<(usize, usize), usize>,
    /// Roof points over each node, lowest first.
    column: BTreeMap<usize, Vec<usize>>,
}

impl Heights {
    fn new(
        plan: &Plan,
        borders: &Borders,
        planes: &[[f64; 3]],
        base_z: f64,
        outline: &[V2],
        origin: V2,
    ) -> Result<Heights, RoofError> {
        let mut wanted: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for (&(a, b), e) in borders {
            for plane in [e.left, e.right].into_iter().flatten() {
                wanted.entry(a).or_default().insert(plane);
                wanted.entry(b).or_default().insert(plane);
            }
        }
        let mut h = Heights {
            positions: Vec::new(),
            top: BTreeMap::new(),
            column: BTreeMap::new(),
        };
        for (v, set) in wanted {
            let p = plan.xy[v];
            // An outline corner keeps its own x and y, bit for bit.
            let out = outline
                .get(v)
                .map_or([p[0] + origin[0], p[1] + origin[1]], |&c| c);
            let mut zs: Vec<(f64, usize)> =
                set.iter().map(|&k| (height(&planes[k], p), k)).collect();
            zs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            for (z, plane) in zs {
                if !(z.is_finite() && z - base_z >= MIN_SIDE_M) {
                    return Err(RoofError::BadHeight);
                }
                let column = h.column.entry(v).or_default();
                let at = match column.last() {
                    Some(&i) if z - h.positions[i][2] <= RECT_TOL_M => i,
                    _ => {
                        h.positions.push([out[0], out[1], z]);
                        column.push(h.positions.len() - 1);
                        h.positions.len() - 1
                    }
                };
                h.top.insert((v, plane), at);
            }
        }
        Ok(h)
    }

    fn top(&self, v: usize, plane: Option<usize>) -> Result<usize, RoofError> {
        plane
            .and_then(|p| self.top.get(&(v, p)).copied())
            .ok_or(RoofError::Invalid)
    }

    /// The points over `v` strictly between two heights, walking from `from`.
    fn between(&self, v: usize, from: f64, to: f64) -> Vec<usize> {
        let mut out: Vec<usize> = self
            .column
            .get(&v)
            .into_iter()
            .flatten()
            .copied()
            .filter(|&i| {
                let z = self.positions[i][2];
                z > from.min(to) && z < from.max(to)
            })
            .collect();
        if from > to {
            out.reverse();
        }
        out
    }

    /// Appends to `face` the way from its last point straight up or down to
    /// point `to` over node `v`.
    fn climb(&self, face: &mut Vec<usize>, v: usize, to: usize) {
        if let Some(&from) = face.last()
            && from != to
        {
            face.extend(self.between(v, self.positions[from][2], self.positions[to][2]));
            face.push(to);
        }
    }

    /// The wall between two parts over the edge `a`..`b`, facing the lower one.
    fn inner_wall(&self, a: usize, b: usize, e: &Border) -> Result<Option<Vec<usize>>, RoofError> {
        let (la, lb) = (self.top(a, e.left)?, self.top(b, e.left)?);
        let (ra, rb) = (self.top(a, e.right)?, self.top(b, e.right)?);
        if la == ra && lb == rb {
            return Ok(None);
        }
        let z = |i: usize| self.positions[i][2];
        // The heights swap with no node between: the wall would cross itself.
        if (z(la) - z(ra)) * (z(lb) - z(rb)) < 0.0 {
            return Err(RoofError::Invalid);
        }
        // Walk `a`..`b` with the higher part on the left.
        let (a, b, high_a, high_b, low_a, low_b) = if z(la) + z(lb) > z(ra) + z(rb) {
            (a, b, la, lb, ra, rb)
        } else {
            (b, a, rb, ra, lb, la)
        };
        // `a` and `b` are different nodes, so the two low points differ.
        let mut face = vec![low_a, low_b];
        self.climb(&mut face, b, high_b);
        if high_a != low_a {
            face.push(high_a);
            face.extend(self.between(a, z(high_a), z(low_a)));
        }
        Ok(Some(face))
    }
}

/// Whether some point lies on an edge or in the area of a face it is not a
/// corner of. The validator counts edges and points only, so it cannot see it.
fn touches(p: &Polyhedron) -> bool {
    let pos = &p.positions;
    let d = |a: [f64; 3], b: [f64; 3]| -> [f64; 3] { std::array::from_fn(|k| a[k] - b[k]) };
    let dot3 = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    // ponytail: every point against every face, quadratic like the noding; a
    // box per face drops almost all of them at once.
    p.faces.iter().zip(&p.face_holes).any(|(outer, holes)| {
        let loops = || std::iter::once(outer).chain(holes);
        let edges = || {
            loops().flat_map(|l| (0..l.len()).map(move |k| (pos[l[k]], pos[l[(k + 1) % l.len()]])))
        };
        let (mut lo, mut hi) = (pos[outer[0]], pos[outer[0]]);
        let (o, mut normal) = (pos[outer[0]], [0.0f64; 3]);
        for (a, b) in edges() {
            for k in 0..3 {
                lo[k] = lo[k].min(a[k]);
                hi[k] = hi[k].max(a[k]);
            }
            let (a, b) = (d(a, o), d(b, o));
            normal[0] += (a[1] - b[1]) * (a[2] + b[2]);
            normal[1] += (a[2] - b[2]) * (a[0] + b[0]);
            normal[2] += (a[0] - b[0]) * (a[1] + b[1]);
        }
        let size = dot3(normal, normal).sqrt();
        // The face is looked at along the axis its normal is closest to.
        let drop = (0..3).fold(0, |m, k| {
            if normal[k].abs() > normal[m].abs() {
                k
            } else {
                m
            }
        });
        let (u, v) = ((drop + 1) % 3, (drop + 2) % 3);
        pos.iter().enumerate().any(|(i, &q)| {
            if (0..3).any(|k| q[k] < lo[k] - RECT_TOL_M || q[k] > hi[k] + RECT_TOL_M)
                || dot3(d(q, o), normal).abs() > RECT_TOL_M * size
                || loops().any(|l| l.contains(&i))
            {
                return false;
            }
            // Squared distance to the nearest edge.
            let near = edges().fold(f64::INFINITY, |m, (a, b)| {
                let (ab, aq) = (d(b, a), d(q, a));
                let t = (dot3(aq, ab) / dot3(ab, ab)).clamp(0.0, 1.0);
                let off: [f64; 3] = std::array::from_fn(|k| aq[k] - t * ab[k]);
                m.min(dot3(off, off))
            });
            if near <= RECT_TOL_M * RECT_TOL_M {
                return true;
            }
            // Just past an edge, a point almost in the plane can be seen on
            // either side of it: not inside.
            if near <= 4.0 * RECT_TOL_M * RECT_TOL_M {
                return false;
            }
            let crossed = edges()
                .filter(|(a, b)| {
                    (a[v] > q[v]) != (b[v] > q[v])
                        && a[u] + (q[v] - a[v]) / (b[v] - a[v]) * (b[u] - a[u]) > q[u]
                })
                .count();
            crossed % 2 == 1
        })
    })
}

/// Drops the points no face uses and numbers the rest in order of use.
fn compact(
    positions: &[[f64; 3]],
    mut faces: Vec<Vec<usize>>,
    mut holes: Vec<Vec<Vec<usize>>>,
) -> Polyhedron {
    let mut number = vec![usize::MAX; positions.len()];
    let mut used = Vec::new();
    for lp in faces.iter_mut().chain(holes.iter_mut().flatten()) {
        for i in lp {
            if number[*i] == usize::MAX {
                number[*i] = used.len();
                used.push(positions[*i]);
            }
            *i = number[*i];
        }
    }
    Polyhedron {
        positions: used,
        faces,
        face_holes: holes,
    }
}

/// [`roof_solid_pieces`], optionally leaving thin cells alone. Also returns the
/// plan area (m²) that changed plane because it was thin.
fn build(
    rings: &[Vec<V2>],
    base_z: f64,
    pieces: &[RoofPiece],
    merge_thin: bool,
) -> Result<(Polyhedron, f64), RoofError> {
    if !base_z.is_finite() {
        return Err(RoofError::BadHeight);
    }
    let l = layout(rings)?;
    let origin = l.pts[0];
    let mut plan = Plan::new(&l, origin)?;
    let parts: Vec<Part> = pieces
        .iter()
        .map(|p| Part::new(p, origin))
        .collect::<Result<_, _>>()?;

    let (mut lo, mut hi) = ([0.0f64; 2], [0.0f64; 2]);
    for p in &plan.xy {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k] - BOX_MARGIN_M);
            hi[k] = hi[k].max(p[k] + BOX_MARGIN_M);
        }
    }
    let frame = [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]];

    // The arrangement: outline sides first, then what the parts add.
    let mut edges: Edges = plan
        .sides
        .iter()
        .enumerate()
        .map(|(k, &(a, b))| (key(a, b), Some(k)))
        .collect();
    for part in &parts {
        for (a, b) in segments(part, &frame) {
            // Numbers too large to clip can leave a point far outside (or
            // NaN), which would overflow the exact predicates.
            let near = |p: V2| {
                (0..2).all(|k| p[k] >= lo[k] - BOX_MARGIN_M && p[k] <= hi[k] + BOX_MARGIN_M)
            };
            if !(near(a) && near(b)) {
                return Err(RoofError::Invalid);
            }
            let (a, b) = (plan.node(a), plan.node(b));
            if a != b {
                edges.entry(key(a, b)).or_insert(None);
            }
        }
    }
    let mut edges = plan.noded(edges)?;
    let drop: Vec<(usize, usize)> = edges
        .iter()
        .filter(|&(&(a, b), side)| {
            let (p, q) = (plan.xy[a], plan.xy[b]);
            side.is_none() && !inside(&plan.rings, [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0])
        })
        .map(|(&k, _)| k)
        .collect();
    for k in drop {
        edges.remove(&k);
    }

    // One plane for every cell.
    let cells = plan.cells(&edges)?;
    let mut planes: Vec<[f64; 3]> = Vec::new();
    let mut label = Vec::with_capacity(cells.len());
    for cell in &cells {
        let p = cell.probe;
        // A part that really holds the point wins over one a hair away.
        let holding = |slack| parts.iter().find(|q| q.contains(p, slack));
        let part = holding(0.0)
            .or_else(|| holding(RECT_TOL_M))
            .ok_or(RoofError::Invalid)?;
        let plane = part
            .planes
            .iter()
            .min_by(|a, b| height(a, p).total_cmp(&height(b, p)))
            .ok_or(RoofError::Invalid)?;
        // Planes equal all over the footprint are one, so they make no seam.
        let same = |q: &[f64; 3]| {
            frame
                .iter()
                .all(|&c| (height(q, c) - height(plane, c)).abs() <= RECT_TOL_M)
        };
        label.push(planes.iter().position(same).unwrap_or_else(|| {
            planes.push(*plane);
            planes.len() - 1
        }));
    }
    let moved = if merge_thin {
        absorb_thin(&plan, &cells, &mut label)
    } else {
        0.0
    };

    // Only the outline and the seams between different planes remain.
    let half: BTreeMap<(usize, usize), usize> = cells
        .iter()
        .zip(&label)
        .flat_map(|(c, &p)| c.half_edges().map(move |e| (e, p)))
        .collect();
    let mut borders = Borders::new();
    for (&(a, b), &side) in &edges {
        let (left, right) = (half.get(&(a, b)).copied(), half.get(&(b, a)).copied());
        // No cell on either side is a line that ends inside one: it is left
        // out. On one side only, a cell is missing.
        if side.is_none() && left.is_none() != right.is_none() {
            return Err(RoofError::Invalid);
        }
        if side.is_some() || left != right {
            borders.insert((a, b), Border { left, right, side });
        }
    }
    split_crossings(&mut plan, &mut borders, &planes);
    dissolve(&plan, &mut borders, &planes);
    let mut h = Heights::new(&plan, &borders, &planes, base_z, &l.pts, origin)?;
    let ground0 = h.positions.len();
    h.positions
        .extend(l.pts.iter().map(|p| [p[0], p[1], base_z]));
    let mut faces: Vec<Vec<usize>> = Vec::new();
    let mut holes: Vec<Vec<Vec<usize>>> = Vec::new();
    // Roof.
    let seams: Edges = borders.iter().map(|(&k, e)| (k, e.side)).collect();
    for cell in plan.cells(&seams)? {
        let plane = plane_left(&borders, cell.outer[0], cell.outer[1]);
        if cell
            .half_edges()
            .any(|(a, b)| plane_left(&borders, a, b) != plane)
        {
            return Err(RoofError::Invalid);
        }
        let lift = |l: &Vec<usize>| {
            l.iter()
                .map(|&v| h.top(v, plane))
                .collect::<Result<Vec<_>, _>>()
        };
        faces.push(lift(&cell.outer)?);
        holes.push(cell.holes.iter().map(lift).collect::<Result<_, _>>()?);
    }
    // Walls between parts.
    for (&(a, b), e) in &borders {
        if e.side.is_none()
            && let Some(face) = h.inner_wall(a, b, e)?
        {
            faces.push(face);
            holes.push(Vec::new());
        }
    }
    // One wall per outline side, walking its stretches from its end back.
    for (k, &(a, b)) in plan.sides.iter().enumerate() {
        let along = sub(plan.xy[b], plan.xy[a]);
        let t = |v: usize| dot(sub(plan.xy[v], plan.xy[a]), along);
        let mut stretches: Vec<(usize, usize)> = borders
            .iter()
            .filter(|(_, e)| e.side == Some(k))
            .map(|(&(u, v), _)| if t(u) < t(v) { (u, v) } else { (v, u) })
            .collect();
        stretches.sort_by(|x, y| t(y.0).total_cmp(&t(x.0)));
        let mut at = b;
        let mut face = vec![ground0 + a, ground0 + b];
        for (u, v) in stretches {
            if v != at {
                return Err(RoofError::Invalid);
            }
            let plane = plane_left(&borders, u, v);
            let (tv, tu) = (h.top(v, plane)?, h.top(u, plane)?);
            // A lower part that reaches the side at this point only would
            // touch the wall from inside.
            if v != b
                && let (Some(&from), Some(&low)) = (face.last(), h.column[&v].first())
                && h.positions[low][2] < h.positions[from][2].min(h.positions[tv][2])
            {
                return Err(RoofError::Invalid);
            }
            h.climb(&mut face, v, tv);
            face.push(tu);
            at = u;
        }
        if at != a {
            return Err(RoofError::Invalid);
        }
        let from = face.last().map_or(base_z, |&i| h.positions[i][2]);
        face.extend(h.between(a, from, base_z));
        faces.push(face);
        holes.push(Vec::new());
    }
    // Ground: the outline itself, seen from below.
    let ring = |&(s, e): &(usize, usize)| (s..e).rev().map(|i| ground0 + i).collect::<Vec<_>>();
    faces.push(ring(&l.rings[0]));
    holes.push(l.rings[1..].iter().map(ring).collect());

    let solid = compact(&h.positions, faces, holes);
    validate(&solid)?;
    if touches(&solid) {
        return Err(RoofError::Invalid);
    }
    Ok((solid, moved))
}

/// Walls, ground and roof of a footprint under several parts, as one closed
/// solid. `rings` are as for [`crate::roof_solid_polygon`]; the walls start at
/// `base_z`. Over every point of the footprint the roof is the lowest plane of
/// the first part that contains it; cells too thin to be a face take a
/// neighbour's plane. Where heights differ across a border there is a vertical
/// wall.
///
/// Errors: `NotSimple` for a bad footprint or one reaching over 16 km from its
/// first corner; `BadHeight` if the roof is anywhere under `base_z` +
/// [`MIN_SIDE_M`]; `Invalid` if the parts are not finite or do not cover the
/// footprint, or the solid fails the validator (two higher parts that touch
/// along a vertical line only, say); `TooSteep` as for the other roofs. Never
/// panics.
pub fn roof_solid_pieces(
    rings: &[Vec<[f64; 2]>],
    base_z: f64,
    pieces: &[RoofPiece],
) -> Result<Polyhedron, RoofError> {
    build(rings, base_z, pieces, true).map(|(solid, _)| solid)
}

#[cfg(test)]
mod tests;
