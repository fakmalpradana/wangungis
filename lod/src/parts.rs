//! Component shapes (window frame, door leaf, balcony and so on) as closed
//! solids in a local frame: +Y out of the wall, +Z up, X = Y cross Z, metres.

use std::f64::consts::TAU;
use std::fmt;

use crate::{MIN_SIDE_M, Polyhedron, polygon::validate_closed};

/// Glass panes of a window frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panes {
    One,
    /// Side by side.
    Two,
    /// 2 x 2.
    Four,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaf {
    Solid,
    Glazed,
    /// One body with a groove at mid width on both faces.
    Double,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Round,
    Square,
}

/// A component and its sizes (m). See the crate SPEC for the anchor of each.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Part {
    WindowFrame {
        width: f64,
        height: f64,
        bar: f64,
        depth: f64,
        panes: Panes,
    },
    DoorLeaf {
        width: f64,
        height: f64,
        bar: f64,
        thickness: f64,
        leaf: Leaf,
    },
    Balcony {
        width: f64,
        depth: f64,
        slab: f64,
        parapet_height: f64,
        parapet_thickness: f64,
    },
    Canopy {
        width: f64,
        depth: f64,
        thickness: f64,
    },
    Sill {
        width: f64,
        depth: f64,
        height: f64,
    },
    Cornice {
        width: f64,
        depth: f64,
        height: f64,
    },
    Column {
        section: Section,
        diameter: f64,
        height: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartError {
    /// A size, edge or wall thickness is not finite or is under
    /// [`MIN_SIDE_M`].
    TooSmall,
    /// The solid failed the validator (sizes so large or uneven that rounding
    /// breaks it).
    Invalid,
}

impl fmt::Display for PartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PartError::TooSmall => "a size of the part is too small",
            PartError::Invalid => "the part solid failed validation",
        })
    }
}

impl std::error::Error for PartError {}

/// Width of the groove of a double door leaf.
const GROOVE_M: f64 = MIN_SIDE_M;
const ROUND_SIDES: usize = 16;

impl Part {
    /// Stable name, stored as the `wangungis.part` attribute.
    pub fn as_str(&self) -> &'static str {
        match self {
            Part::WindowFrame { .. } => "window_frame",
            Part::DoorLeaf { .. } => "door_leaf",
            Part::Balcony { .. } => "balcony",
            Part::Canopy { .. } => "canopy",
            Part::Sill { .. } => "sill",
            Part::Cornice { .. } => "cornice",
            Part::Column { .. } => "column",
        }
    }

    /// Every size and every length derived from the sizes: all must be finite
    /// and at least [`MIN_SIDE_M`].
    fn lengths(&self) -> Vec<f64> {
        match *self {
            Part::WindowFrame {
                width,
                height,
                bar,
                depth,
                panes,
            } => {
                let (nx, nz) = pane_counts(panes);
                vec![
                    width,
                    height,
                    bar,
                    depth,
                    pane(width, bar, nx),
                    pane(height, bar, nz),
                ]
            }
            Part::DoorLeaf {
                width,
                height,
                bar,
                thickness,
                leaf,
            } => {
                let mut v = vec![width, height, bar, thickness];
                match leaf {
                    Leaf::Solid => {}
                    Leaf::Glazed => {
                        v.extend([width - 2.0 * bar, 0.4 * height, 0.6 * height - bar]);
                    }
                    Leaf::Double => v.extend([(width - GROOVE_M) / 2.0, thickness / 4.0]),
                }
                v
            }
            Part::Balcony {
                width,
                depth,
                slab,
                parapet_height,
                parapet_thickness: t,
            } => vec![
                width,
                depth,
                slab,
                parapet_height,
                t,
                width - 2.0 * t,
                depth - t,
            ],
            Part::Canopy {
                width,
                depth,
                thickness,
            } => vec![width, depth, thickness],
            Part::Sill {
                width,
                depth,
                height,
            } => vec![width, depth, height],
            Part::Cornice {
                width,
                depth,
                height,
            } => vec![width, depth / 2.0, height / 2.0],
            Part::Column {
                section,
                diameter,
                height,
            } => {
                let edge = match section {
                    // Side of the polygon.
                    Section::Round => diameter * (TAU / 2.0 / ROUND_SIDES as f64).sin(),
                    Section::Square => diameter,
                };
                // The ledge of base and capital round the shaft, and the
                // shaft between them.
                vec![diameter, height, edge, 0.2 * diameter, height - diameter]
            }
        }
    }

    /// The part as one closed solid with planar faces.
    pub fn solid(&self) -> Result<Polyhedron, PartError> {
        if !self
            .lengths()
            .iter()
            .all(|l| l.is_finite() && *l >= MIN_SIDE_M)
        {
            return Err(PartError::TooSmall);
        }
        let solid = match *self {
            Part::WindowFrame {
                width,
                height,
                bar,
                depth,
                panes,
            } => {
                let (nx, nz) = pane_counts(panes);
                let (pw, ph) = (pane(width, bar, nx), pane(height, bar, nz));
                let mut rings = vec![zx_rect(-width / 2.0, width / 2.0, height)];
                for i in 0..nx {
                    for k in 0..nz {
                        let x = -width / 2.0 + bar + i as f64 * (pw + bar);
                        let z = -height / 2.0 + bar + k as f64 * (ph + bar);
                        rings.push(hole([[z, x], [z + ph, x], [z + ph, x + pw], [z, x + pw]]));
                    }
                }
                prism(1, &rings, 0.0, depth)
            }
            Part::DoorLeaf {
                width,
                height,
                bar,
                thickness: t,
                leaf,
            } => {
                let w = width / 2.0;
                match leaf {
                    Leaf::Solid => prism(1, &[zx_rect(-w, w, height)], 0.0, t),
                    Leaf::Glazed => {
                        let (z0, z1) = (-height / 2.0 + 0.4 * height, height / 2.0 - bar);
                        let (x0, x1) = (-w + bar, w - bar);
                        let glass = hole([[z0, x0], [z1, x0], [z1, x1], [z0, x1]]);
                        prism(1, &[zx_rect(-w, w, height), glass], 0.0, t)
                    }
                    Leaf::Double => {
                        let (g, d) = (GROOVE_M / 2.0, t / 4.0);
                        // Seen from above.
                        let plan = vec![
                            [-w, 0.0],
                            [-g, 0.0],
                            [-g, d],
                            [g, d],
                            [g, 0.0],
                            [w, 0.0],
                            [w, t],
                            [g, t],
                            [g, t - d],
                            [-g, t - d],
                            [-g, t],
                            [-w, t],
                        ];
                        prism(2, &[plan], -height / 2.0, height / 2.0)
                    }
                }
            }
            Part::Balcony {
                width,
                depth,
                slab,
                parapet_height,
                parapet_thickness,
            } => balcony(width, depth, slab, parapet_height, parapet_thickness),
            Part::Canopy {
                width,
                depth,
                thickness: h,
            }
            | Part::Sill {
                width,
                depth,
                height: h,
            } => {
                let w = width / 2.0;
                let plan = vec![[-w, 0.0], [w, 0.0], [w, depth], [-w, depth]];
                prism(2, &[plan], -h, 0.0)
            }
            Part::Cornice {
                width,
                depth: d,
                height: h,
            } => {
                // (y, z): full depth above, half depth below.
                let profile = vec![
                    [0.0, -h],
                    [d / 2.0, -h],
                    [d / 2.0, -h / 2.0],
                    [d, -h / 2.0],
                    [d, 0.0],
                    [0.0, 0.0],
                ];
                prism(0, &[profile], -width / 2.0, width / 2.0)
            }
            Part::Column {
                section,
                diameter,
                height,
            } => column(section, diameter, height),
        };
        match validate_closed(&solid, |_, _| Ok(())) {
            Ok(()) => Ok(solid),
            Err(_) => Err(PartError::Invalid),
        }
    }
}

fn pane_counts(panes: Panes) -> (u8, u8) {
    match panes {
        Panes::One => (1, 1),
        Panes::Two => (2, 1),
        Panes::Four => (2, 2),
    }
}

/// Clear size of one of `n` panes across `size`, with bars round and between.
fn pane(size: f64, bar: f64, n: u8) -> f64 {
    (size - f64::from(n + 1) * bar) / f64::from(n)
}

/// Counter-clockwise rectangle in (z, x), centred on z.
fn zx_rect(x0: f64, x1: f64, height: f64) -> Vec<[f64; 2]> {
    let z = height / 2.0;
    vec![[-z, x0], [z, x0], [z, x1], [-z, x1]]
}

/// A counter-clockwise ring turned into a hole (clockwise).
fn hole(mut ring: [[f64; 2]; 4]) -> Vec<[f64; 2]> {
    ring.reverse();
    ring.to_vec()
}

/// Extrudes `rings` along `axis` from `lo` to `hi`. Ring points are in the two
/// axes after `axis` (cyclic), the outer ring counter-clockwise, holes
/// clockwise.
fn prism(axis: usize, rings: &[Vec<[f64; 2]>], lo: f64, hi: f64) -> Polyhedron {
    let n: usize = rings.iter().map(Vec::len).sum();
    let mut positions = Vec::with_capacity(2 * n);
    for w in [lo, hi] {
        for p in rings.iter().flatten() {
            let mut q = [0.0; 3];
            q[axis] = w;
            q[(axis + 1) % 3] = p[0];
            q[(axis + 2) % 3] = p[1];
            positions.push(q);
        }
    }
    let mut loops = Vec::new();
    let mut start = 0;
    for r in rings {
        loops.push((start..start + r.len()).collect::<Vec<_>>());
        start += r.len();
    }
    let top = |l: &Vec<usize>| l.iter().map(|&i| n + i).collect::<Vec<_>>();
    let bottom = |l: &Vec<usize>| l.iter().rev().copied().collect::<Vec<_>>();
    let mut faces = vec![bottom(&loops[0]), top(&loops[0])];
    let mut face_holes = vec![
        loops[1..].iter().map(bottom).collect(),
        loops[1..].iter().map(top).collect(),
    ];
    for l in &loops {
        for k in 0..l.len() {
            let (i, j) = (l[k], l[(k + 1) % l.len()]);
            faces.push(vec![i, j, n + j, n + i]);
            face_holes.push(Vec::new());
        }
    }
    Polyhedron {
        positions,
        faces,
        face_holes,
    }
}

/// Slab under z = 0 with a U-shaped parapet on it, open towards the wall.
fn balcony(width: f64, depth: f64, slab: f64, h: f64, t: f64) -> Polyhedron {
    let (w, i, d, di, b) = (width / 2.0, width / 2.0 - t, depth, depth - t, -slab);
    let positions = vec![
        // 0..4 bottom.
        [-w, 0.0, b],
        [w, 0.0, b],
        [w, d, b],
        [-w, d, b],
        // 4..8 outer top.
        [-w, 0.0, h],
        [w, 0.0, h],
        [w, d, h],
        [-w, d, h],
        // 8..12 inner top: left front, left back, right back, right front.
        [-i, 0.0, h],
        [-i, di, h],
        [i, di, h],
        [i, 0.0, h],
        // 12..16 inner floor, same order.
        [-i, 0.0, 0.0],
        [-i, di, 0.0],
        [i, di, 0.0],
        [i, 0.0, 0.0],
    ];
    let faces = vec![
        vec![0, 3, 2, 1],
        // Right, front, left.
        vec![1, 2, 6, 5],
        vec![2, 3, 7, 6],
        vec![3, 0, 4, 7],
        // Wall side: the slab and both parapet ends.
        vec![0, 1, 5, 11, 15, 12, 8, 4],
        // Parapet top.
        vec![4, 8, 9, 10, 11, 5, 6, 7],
        // Parapet inner faces.
        vec![8, 12, 13, 9],
        vec![9, 13, 14, 10],
        vec![10, 14, 15, 11],
        // Floor.
        vec![12, 15, 14, 13],
    ];
    let face_holes = vec![Vec::new(); faces.len()];
    Polyhedron {
        positions,
        faces,
        face_holes,
    }
}

/// Base block, shaft, capital block.
fn column(section: Section, diameter: f64, height: f64) -> Polyhedron {
    let block = 0.7 * diameter;
    let square = |r: f64| vec![[-r, -r], [r, -r], [r, r], [-r, r]];
    let shaft = match section {
        Section::Square => square(diameter / 2.0),
        Section::Round => (0..ROUND_SIDES)
            .map(|k| {
                let (s, c) = (TAU * k as f64 / ROUND_SIDES as f64).sin_cos();
                [c * diameter / 2.0, s * diameter / 2.0]
            })
            .collect(),
    };
    let (z1, z2) = (0.5 * diameter, height - 0.5 * diameter);
    let outer = square(block);
    let mut positions = Vec::new();
    let mut ring = |pts: &[[f64; 2]], z: f64| -> Vec<usize> {
        let start = positions.len();
        positions.extend(pts.iter().map(|p| [p[0], p[1], z]));
        (start..positions.len()).collect()
    };
    let (a, b) = (ring(&outer, 0.0), ring(&outer, z1));
    let (s1, s2) = (ring(&shaft, z1), ring(&shaft, z2));
    let (c, d) = (ring(&outer, z2), ring(&outer, height));
    let rev = |l: &[usize]| l.iter().rev().copied().collect::<Vec<_>>();
    // Bottom, ledge of the base, ledge of the capital, top.
    let mut faces = vec![rev(&a), b.clone(), rev(&c), d.clone()];
    let mut face_holes = vec![Vec::new(), vec![rev(&s1)], vec![s2.clone()], Vec::new()];
    for (lo, hi) in [(&a, &b), (&s1, &s2), (&c, &d)] {
        for k in 0..lo.len() {
            let j = (k + 1) % lo.len();
            faces.push(vec![lo[k], lo[j], hi[j], hi[k]]);
            face_holes.push(Vec::new());
        }
    }
    Polyhedron {
        positions,
        faces,
        face_holes,
    }
}
