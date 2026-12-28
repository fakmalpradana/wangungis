//! Surface semantics of a solid: which face is ground, wall, roof or opening.
//! One rule for the exporter, the Entity Info panel and the roof validator.

use crate::{ROOF_PARTS, RoofKind};

/// A face looking down this close to vertical (cosine) is a ground surface.
pub const GROUND_COS: f64 = 0.99;

/// A face looking up with a unit normal z above this is a roof, sloped or
/// flat; anything else not ground is a wall.
pub const ROOF_MIN_Z: f64 = 0.1;

/// The steepest roof the builders make: unit normal z of 80 degrees from
/// the vertical (cos 80). It is a margin over [`ROOF_MIN_Z`], so rounding to
/// the millimetre at export cannot turn a roof into a wall.
pub const ROOF_BUILD_MIN_Z: f64 = 0.173_648_177_666_930_35;

/// Largest |unit normal z| of a wall the builders make: they are vertical.
pub const WALL_MAX_Z: f64 = 1e-6;

/// CityGML surface class of a face. The order (ground, roof, wall, window,
/// door) is the order of the surface list the exporter writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Surface {
    Ground,
    /// The underside of an eave overhang (`bldg:OuterCeilingSurface`).
    OuterCeiling,
    Roof,
    Wall,
    /// Never from the normal: only from a label (see [`Surface::from_label`]).
    Window,
    Door,
}

impl Surface {
    /// The CityJSON semantic surface type.
    pub fn cityjson_type(self) -> &'static str {
        match self {
            Surface::Ground => "GroundSurface",
            Surface::OuterCeiling => "OuterCeilingSurface",
            Surface::Roof => "RoofSurface",
            Surface::Wall => "WallSurface",
            Surface::Window => "Window",
            Surface::Door => "Door",
        }
    }

    /// The material name that marks a face as this kind, as Hew keeps no
    /// attribute on a face. `Wall` is the side of a recess, which its normal
    /// would otherwise read as roof or ground. `None` for the other kinds.
    pub fn label(self) -> Option<&'static str> {
        match self {
            Surface::Wall => Some("wangungis:wall"),
            Surface::Window => Some("wangungis:window"),
            Surface::Door => Some("wangungis:door"),
            Surface::Ground | Surface::OuterCeiling | Surface::Roof => None,
        }
    }

    /// The kind `name` is the label of, matched exactly.
    pub fn from_label(name: &str) -> Option<Surface> {
        [Surface::Wall, Surface::Window, Surface::Door]
            .into_iter()
            .find(|k| k.label() == Some(name))
    }
}

/// Newell normal of a ring (twice the area vector), summed relative to
/// `ring[0]` so large coordinates lose no precision. The outer ring must run
/// counter-clockwise seen from outside, so the normal points outward.
pub fn newell_normal(ring: &[[f64; 3]]) -> [f64; 3] {
    let mut n = [0.0; 3];
    let Some(&c0) = ring.first() else {
        return n;
    };
    for k in 0..ring.len() {
        let (p, q) = (ring[k], ring[(k + 1) % ring.len()]);
        let a = [p[0] - c0[0], p[1] - c0[1], p[2] - c0[2]];
        let b = [q[0] - c0[0], q[1] - c0[1], q[2] - c0[2]];
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    n
}

/// The surface kind of an outward (not necessarily unit) normal: ground when
/// it points down within [`GROUND_COS`], roof when its unit z is above
/// [`ROOF_MIN_Z`], wall otherwise. `None` for a zero or non-finite normal.
///
/// The underside of an overhang (downward, unit z under -0.99) reads as
/// ground here; [`classify_at`] tells it apart for solids with an overhang.
pub fn classify(normal: [f64; 3]) -> Option<Surface> {
    if normal.iter().any(|c| !c.is_finite()) {
        return None;
    }
    let m = normal.iter().fold(0.0_f64, |a, c| a.max(c.abs()));
    if m == 0.0 {
        return None;
    }
    // Scaled first, so squares neither overflow nor vanish.
    let s = normal.map(|c| c / m);
    let z = s[2] / (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt();
    Some(if z < -GROUND_COS {
        Surface::Ground
    } else if z > ROOF_MIN_Z {
        Surface::Roof
    } else {
        Surface::Wall
    })
}

/// A downward face whose lowest point is within this height (m) of the
/// solid's lowest point is ground; a higher one is an outer ceiling.
pub const GROUND_LEVEL_M: f64 = 1e-3;

/// [`classify`] for a solid with an eave overhang (`wangungis.roof_overhang`
/// above 0): a downward face is [`Surface::OuterCeiling`] when its lowest
/// point `face_z_min` is more than [`GROUND_LEVEL_M`] above `solid_z_min`,
/// else [`Surface::Ground`]. Other faces as [`classify`]. Use it only for
/// such solids: on a solid with stepped bottoms (boolean, import) a height
/// rule would misread a lower bottom as a ceiling.
pub fn classify_at(normal: [f64; 3], face_z_min: f64, solid_z_min: f64) -> Option<Surface> {
    match classify(normal)? {
        Surface::Ground if face_z_min - solid_z_min > GROUND_LEVEL_M => Some(Surface::OuterCeiling),
        s => Some(s),
    }
}

/// The LOD of a solid: 2 when it has a known roof kind or [`ROOF_PARTS`] (`wangungis.roof`),
/// else the explicit `wangungis.lod` if it is 1 or 2, else 1.
pub fn lod_of(explicit: Option<i64>, roof: Option<&str>) -> u8 {
    if roof.is_some_and(|r| r == ROOF_PARTS || RoofKind::parse(r).is_some()) {
        2
    } else {
        match explicit {
            Some(2) => 2,
            _ => 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_table() {
        use Surface::*;
        let cases: [([f64; 3], Option<Surface>); 14] = [
            ([0.0, 0.0, -5.0], Some(Ground)),
            ([0.0, 0.0, 5.0], Some(Roof)),
            ([3.0, 0.0, 4.0], Some(Roof)),
            ([99.0, 0.0, 11.0], Some(Roof)),
            ([100.0, 0.0, 5.0], Some(Wall)),
            ([5.0, 0.0, 0.0], Some(Wall)),
            ([3.0, 0.0, -4.0], Some(Wall)),
            ([0.0, 0.0, 1e200], Some(Roof)),
            ([1e200, 0.0, 0.0], Some(Wall)),
            ([0.0, 0.0, -1e-200], Some(Ground)),
            ([1e-200, 1e-200, 1e-200], Some(Roof)),
            ([0.0, 0.0, 0.0], None),
            ([f64::NAN, 0.0, 1.0], None),
            ([0.0, f64::INFINITY, 1.0], None),
        ];
        for (n, want) in cases {
            assert_eq!(classify(n), want, "{n:?}");
        }
    }

    #[test]
    fn newell_normal_of_a_ccw_square_points_up() {
        let r = [
            [1e6, 1e6, 5.0],
            [1e6 + 2.0, 1e6, 5.0],
            [1e6 + 2.0, 1e6 + 2.0, 5.0],
            [1e6, 1e6 + 2.0, 5.0],
        ];
        assert_eq!(newell_normal(&r), [0.0, 0.0, 8.0]);
        assert_eq!(newell_normal(&[]), [0.0; 3]);
    }

    #[test]
    fn lod_table() {
        assert_eq!(lod_of(None, None), 1);
        assert_eq!(lod_of(Some(1), None), 1);
        assert_eq!(lod_of(Some(2), None), 2);
        assert_eq!(lod_of(Some(3), None), 1);
        assert_eq!(lod_of(Some(-1), None), 1);
        assert_eq!(lod_of(Some(1), Some("gable")), 2);
        assert_eq!(lod_of(None, Some("flat")), 2);
        assert_eq!(lod_of(Some(1), Some("pagoda")), 1);
        assert_eq!(lod_of(Some(2), Some("pagoda")), 2);
        assert_eq!(lod_of(Some(1), Some("mansard")), 2);
    }

    #[test]
    fn roof_kind_names_round_trip() {
        for k in [
            RoofKind::Flat,
            RoofKind::Shed,
            RoofKind::Gable,
            RoofKind::Hip,
            RoofKind::Mansard,
        ] {
            assert_eq!(RoofKind::parse(k.as_str()), Some(k));
        }
        assert_eq!(RoofKind::parse("Flat"), None);
        assert_eq!(RoofKind::parse(""), None);
    }

    #[test]
    fn a_roof_of_several_parts_is_lod_two() {
        assert_eq!(crate::lod_of(None, Some(crate::ROOF_PARTS)), 2);
        assert_eq!(crate::lod_of(Some(1), Some(crate::ROOF_PARTS)), 2);
        assert_eq!(RoofKind::parse(crate::ROOF_PARTS), None);
    }

    #[test]
    fn surface_order_and_names() {
        assert!(Surface::Ground < Surface::Roof && Surface::Roof < Surface::Wall);
        assert_eq!(Surface::Ground.cityjson_type(), "GroundSurface");
        assert_eq!(Surface::Roof.cityjson_type(), "RoofSurface");
        assert_eq!(Surface::Wall.cityjson_type(), "WallSurface");
    }

    #[test]
    fn labels_round_trip() {
        for k in [Surface::Wall, Surface::Window, Surface::Door] {
            assert_eq!(k.label().and_then(Surface::from_label), Some(k), "{k:?}");
        }
        for k in [Surface::Ground, Surface::OuterCeiling, Surface::Roof] {
            assert_eq!(k.label(), None, "{k:?}");
        }
        for name in ["Wangungis:window", "", "window"] {
            assert_eq!(Surface::from_label(name), None, "{name:?}");
        }
        assert_eq!(Surface::Window.cityjson_type(), "Window");
        assert_eq!(Surface::Door.cityjson_type(), "Door");
    }
}
