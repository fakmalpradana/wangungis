//! A roof fitted to measured points (a point cloud or a DSM). The fit itself is
//! `wangungis_lod::fit_roof`; here are the solid it is for and what it becomes.

use kernel::{NodeId, ObjectId};
use wangungis_lod::{
    FitError, PiecesFit, Polyhedron, ROOF_PARTS, RoofFit, RoofKind, fit_roof, fit_roof_pieces,
    roof_solid_polygon_turned,
};
use wangungis_scene::project::TileKey;

use crate::{EditError, PrismRings, Scene, roof_builds};

/// The prism a roof is being fitted to, as it was when read. It owns its data,
/// so the fit can run on another thread.
#[derive(Debug, Clone)]
pub struct RoofPrism {
    tile: TileKey,
    object: ObjectId,
    /// Tile-local.
    prism: PrismRings,
}

fn refused(e: FitError) -> EditError {
    EditError::Refused(match e {
        FitError::TooFewPoints => "error.roof_few_points",
        FitError::LowCoverage => "error.roof_low_coverage",
        FitError::NoFit => "error.roof_no_fit",
    })
}

/// Every number of a prism by its bits: the same only if nothing was edited.
fn bits((rings, z_bottom, z_top): &PrismRings) -> Vec<Vec<u64>> {
    rings
        .iter()
        .map(|r| r.iter().flatten().map(|v| v.to_bits()).collect())
        .chain([vec![z_bottom.to_bits(), z_top.to_bits()]])
        .collect()
}

impl RoofPrism {
    pub fn target(&self) -> (TileKey, ObjectId) {
        (self.tile, self.object)
    }

    /// The footprint's bounding box, project-local.
    pub fn bounds(&self) -> ([f64; 2], [f64; 2]) {
        let c = self.tile.center();
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in &self.prism.0[0] {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k] + c[k]);
                hi[k] = hi[k].max(p[k] + c[k]);
            }
        }
        (lo, hi)
    }

    /// A project-local point in the tile's frame.
    pub fn local(&self, p: [f64; 3]) -> [f64; 3] {
        let c = self.tile.center();
        std::array::from_fn(|k| p[k] - c[k])
    }

    /// The roof that best explains `points` (tile-local). `building` are those
    /// classed as building (LAS class 6): they alone are used when they are
    /// enough and cover enough.
    pub fn fit(&self, points: &[[f64; 3]], building: &[[f64; 3]]) -> Result<RoofFit, EditError> {
        let (rings, z_bottom, _) = &self.prism;
        match fit_roof(rings, *z_bottom, building) {
            Err(FitError::TooFewPoints | FitError::LowCoverage) => {
                fit_roof(rings, *z_bottom, points)
            }
            done => done,
        }
        .map_err(refused)
    }

    /// [`RoofPrism::fit`] with a roof of several parts
    /// ([`wangungis_lod::fit_roof_pieces`]). Every solid given to `accept`, and
    /// so the one returned, is one Hew builds.
    pub fn fit_parts(
        &self,
        points: &[[f64; 3]],
        building: &[[f64; 3]],
        mut accept: impl FnMut(&Polyhedron) -> bool,
    ) -> Result<PiecesFit, EditError> {
        let (rings, z_bottom, _) = &self.prism;
        let mut accept = |solid: &Polyhedron| roof_builds(self.tile, solid) && accept(solid);
        match fit_roof_pieces(rings, *z_bottom, building, &mut accept) {
            Err(FitError::TooFewPoints | FitError::LowCoverage) => {
                fit_roof_pieces(rings, *z_bottom, points, &mut accept)
            }
            done => done,
        }
        .map_err(refused)
    }

    /// The edges of the solid `fit` would make, project-local, to draw before
    /// it is applied.
    pub fn outline(&self, fit: &RoofFit) -> Vec<([f64; 3], [f64; 3])> {
        let (rings, z_bottom, _) = &self.prism;
        let Ok(solid) = roof_solid_polygon_turned(
            rings,
            *z_bottom,
            fit.eave_z,
            fit.kind,
            fit.ridge_h,
            0.0,
            fit.turn,
        ) else {
            return Vec::new();
        };
        let c = self.tile.center();
        let at = |i: usize| -> [f64; 3] { std::array::from_fn(|k| solid.positions[i][k] + c[k]) };
        solid
            .faces
            .iter()
            .chain(solid.face_holes.iter().flatten())
            .flat_map(|ring| (0..ring.len()).map(move |k| (ring[k], ring[(k + 1) % ring.len()])))
            // Each edge is in two faces, once in each direction.
            .filter(|(a, b)| a < b)
            .map(|(a, b)| (at(a), at(b)))
            .collect()
    }
}

impl Scene {
    /// The solid `object` as a roof fit needs it; refused as [`Scene::apply_roof`]
    /// refuses it.
    pub fn roof_prism(&self, (tile, object): (TileKey, ObjectId)) -> Result<RoofPrism, EditError> {
        Ok(RoofPrism {
            tile,
            object,
            prism: self.roofable(tile, object)?,
        })
    }

    /// [`Scene::roof_prism`] for what is selected: only a solid. A building group
    /// is refused like its solids, any other node as not a prism.
    pub fn roof_prism_of(&self, tile: TileKey, node: NodeId) -> Result<RoofPrism, EditError> {
        match node {
            NodeId::Object(object) => self.roof_prism((tile, object)),
            _ if self.is_building_node(tile, node) => {
                Err(EditError::Unsupported("error.roof_in_building"))
            }
            _ => Err(EditError::Unsupported("error.roof_not_box")),
        }
    }

    /// The roof that best explains `points` (tile-local) over the prism `sel`.
    pub fn fit_roof_to(
        &self,
        sel: (TileKey, ObjectId),
        points: &[[f64; 3]],
    ) -> Result<RoofFit, EditError> {
        self.roof_prism(sel)?.fit(points, &[])
    }

    /// Whether the solid is still the prism `prism` read, and may be roofed.
    pub fn roof_prism_holds(&self, prism: &RoofPrism) -> bool {
        let (tile, object) = prism.target();
        self.roofable(tile, object)
            .is_ok_and(|now| bits(&now) == bits(&prism.prism))
    }

    /// Sets the top of the prism to the fitted eave and puts the fitted roof on
    /// it, as ONE undo step. The base stays. Refused, with nothing changed, if
    /// the solid is not what `prism` read.
    pub fn apply_fitted_roof(
        &mut self,
        prism: &RoofPrism,
        fit: &RoofFit,
    ) -> Result<ObjectId, EditError> {
        if !self.roof_prism_holds(prism) {
            return Err(EditError::Refused("error.roof_fit_stale"));
        }
        let (tile, object) = prism.target();
        let (rings, z_bottom, _) = prism.prism.clone();
        self.roof_on(
            tile,
            object,
            (rings, z_bottom, fit.eave_z),
            (fit.kind, fit.turn),
            fit.ridge_h,
            0.0,
        )
    }

    /// Puts `solid`, from [`RoofPrism::fit_parts`], in the place of the prism as
    /// ONE undo step. `kind` is the fit's: `None` (several parts) is written as
    /// `wangungis.roof` = [`ROOF_PARTS`]. Refused like
    /// [`Scene::apply_fitted_roof`].
    pub fn apply_roof_solid(
        &mut self,
        prism: &RoofPrism,
        solid: &Polyhedron,
        kind: Option<RoofKind>,
    ) -> Result<ObjectId, EditError> {
        if !self.roof_prism_holds(prism) {
            return Err(EditError::Refused("error.roof_fit_stale"));
        }
        let (tile, object) = prism.target();
        let roof = kind.map_or(ROOF_PARTS, RoofKind::as_str);
        self.put_roof(tile, object, solid, roof, 0.0)
    }
}
