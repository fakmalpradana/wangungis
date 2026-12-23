//! A building at a lower level of detail (spec v0.4 LOD3, section 5): LOD 2
//! fills the recesses, LOD 1 extrudes the outline to the mean roof height. Pure
//! geometry on [`Mesh`].

use i_overlay::core::fill_rule::FillRule;
use i_overlay::float::simplify::SimplifyShape;
use kernel::{FaceId, Vec3};
use wangungis_lod::semantics::{WALL_MAX_Z, classify_at, newell_normal};
use wangungis_lod::{MIN_FACE_AREA_M2, MIN_SIDE_M, Surface};

use crate::deform::{Mesh, check, face_triangles};
use crate::opening::{fill_unchecked, find, lowest};
use crate::{EditError, IN_PLANE, ring_area};

#[cfg(test)]
mod tests;

/// The deepest recess without a window or door label that still is one: deeper
/// is the shape of the building (a loggia, a passage).
const MAX_RECESS_M: f64 = 0.5;

const OPENINGS: EditError = EditError::Unsupported("error.lod_openings");
const OUTLINE: EditError = EditError::Unsupported("error.lod_footprint");
const HEIGHT: EditError = EditError::Unsupported("error.lod_height");

/// `mesh` with every rectangular recess filled, the `labelled` ones (windows
/// and doors, by the face of the old solid) at any depth, others down to
/// [`MAX_RECESS_M`]. A labelled face that is no such recess stays; its label is
/// the caller's to take off.
pub(crate) fn to_lod2(mesh: &Mesh, labelled: impl Fn(FaceId) -> bool) -> Result<Mesh, EditError> {
    let mut out = mesh.clone();
    let mut filled = false;
    loop {
        let mut again = false;
        let mut f = 0;
        while f < out.faces.len() {
            let next = find(&out, f)
                .filter(|(_, r)| labelled(out.from[f]) || r.depth <= MAX_RECESS_M + IN_PLANE)
                .and_then(|_| fill_unchecked(&out, f).ok());
            match next {
                // The faces after `f` moved up.
                Some(next) => (out, again, filled) = (next, true, true),
                None => f += 1,
            }
        }
        if !again {
            break;
        }
    }
    // Once, at the end: each filling alone would check the whole mesh again.
    if filled {
        check(&out).map_err(|_| OPENINGS)?;
    }
    Ok(out)
}

fn normal(mesh: &Mesh, face: usize) -> [f64; 3] {
    let ring: Vec<[f64; 3]> = mesh.faces[face]
        .iter()
        .map(|&i| {
            let p: Vec3 = mesh.positions[i] - mesh.positions[mesh.faces[face][0]];
            [p.x, p.y, p.z]
        })
        .collect();
    let n = newell_normal(&ring);
    let length = n.iter().map(|c| c * c).sum::<f64>().sqrt();
    if length > 0.0 {
        n.map(|c| c / length)
    } else {
        [0.0; 3]
    }
}

/// A prism as `roof_solid_polygon` takes it: rings (outer first), bottom, top.
pub(crate) type Block = (Vec<Vec<[f64; 2]>>, f64, f64);

/// The LOD 1 block of the closed solid `mesh`: the outline of everything that
/// faces down (seen from above), up to the mean height of what faces up,
/// weighted by projected area. `overhang`: the solid's soffits are not part of
/// the outline.
pub(crate) fn to_lod1(mesh: &Mesh, overhang: bool) -> Result<Block, EditError> {
    let z0 = (0..mesh.faces.len())
        .map(|f| lowest(mesh, f))
        .fold(f64::INFINITY, f64::min);
    let at = |i: usize| [mesh.positions[i].x, mesh.positions[i].y];

    let mut contours = Vec::new();
    for f in 0..mesh.faces.len() {
        let n = normal(mesh, f);
        if n[2] >= -WALL_MAX_Z
            || (overhang && classify_at(n, lowest(mesh, f), z0) != Some(Surface::Ground))
        {
            continue;
        }
        for ring in std::iter::once(&mesh.faces[f]).chain(&mesh.holes[f]) {
            contours.push(ring.iter().map(|&i| at(i)).collect::<Vec<_>>());
        }
    }
    // Faces all face down, so their windings add up and courtyards stay open.
    let mut shapes = contours.simplify_shape(FillRule::NonZero);
    shapes.retain(|s| {
        s.first()
            .is_some_and(|r| ring_area(r).abs() >= MIN_FACE_AREA_M2)
    });
    let [shape] = &mut shapes[..] else {
        return Err(OUTLINE);
    };
    shape.retain(|r| ring_area(r).abs() >= MIN_FACE_AREA_M2);
    // The overlay works on a grid of its own: back onto the corners it came from.
    for p in shape.iter_mut().flatten() {
        let near = contours
            .iter()
            .flatten()
            .find(|q| (p[0] - q[0]).hypot(p[1] - q[1]) <= IN_PLANE);
        if let Some(q) = near {
            *p = *q;
        }
    }

    let (mut area, mut volume) = (0.0, 0.0);
    let tris = face_triangles(mesh).map_err(|_| OUTLINE)?;
    for (f, tris) in tris.iter().enumerate() {
        if normal(mesh, f)[2] <= WALL_MAX_Z {
            continue;
        }
        for t in tris {
            // Signed, so that a fan over a concave face still sums to it.
            let a = ring_area(&t.map(at));
            // On a plane, the height at the centroid is the mean of the corners.
            let z: f64 = t.iter().map(|&i| mesh.positions[i].z - z0).sum::<f64>() / 3.0;
            area += a;
            volume += a * z;
        }
    }
    let height = volume / area;
    // Also NaN: no face looks up.
    if !(height.is_finite() && height >= MIN_SIDE_M) {
        return Err(HEIGHT);
    }
    Ok((std::mem::take(shape), z0, z0 + height))
}
