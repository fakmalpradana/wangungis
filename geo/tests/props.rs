use proptest::prelude::*;
use wangungis_geo::{Crs, Transformer};

/// Metres per degree of latitude.
const M_PER_DEG: f64 = 111_320.0;
/// 1e-9 degrees on the ground (~0.1 mm).
const DEG_TOL_M: f64 = 1e-9 * M_PER_DEG;
/// Metres: 1 mm.
const M_TOL: f64 = 1e-3;

proptest! {
    #[test]
    fn wgs84_utm49s_roundtrip(lon in 108.0..114.0f64, lat in -10.0..0.0f64) {
        let (w, u) = (Crs::wgs84(), Crs::from_epsg(32749).unwrap());
        let mut p = [[lon, lat]];
        Transformer::new(&w, &u).transform(&mut p).unwrap();
        Transformer::new(&u, &w).transform(&mut p).unwrap();
        let err = (p[0][1] - lat).hypot((p[0][0] - lon) * lat.to_radians().cos()) * M_PER_DEG;
        prop_assert!(err.is_finite() && err < DEG_TOL_M, "err {err} m");
    }

    #[test]
    fn utm49s_dgn95_roundtrip(lon in 108.0..114.0f64, lat in -10.0..0.0f64) {
        let (w, u, d) = (Crs::wgs84(), Crs::from_epsg(32749).unwrap(), Crs::from_epsg(23834).unwrap());
        let mut p = [[lon, lat]];
        Transformer::new(&w, &u).transform(&mut p).unwrap();
        let start = p[0];
        Transformer::new(&u, &d).transform(&mut p).unwrap();
        Transformer::new(&d, &u).transform(&mut p).unwrap();
        let err = (p[0][0] - start[0]).hypot(p[0][1] - start[1]);
        prop_assert!(err.is_finite() && err < M_TOL, "err {err} m");
    }
}
