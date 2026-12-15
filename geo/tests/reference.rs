//! Compare against PROJ 9.5.1 reference points (tests/fixtures/crs, ADR-012).

use std::collections::BTreeMap;

use wangungis_geo::{Crs, Transformer};

/// Plan target for every EPSG except 28992: 1 mm.
const TOL_M: f64 = 1e-3;
/// Plan target for EPSG:28992 (Helmert, not the RDNAPTRANS grid): 1 m.
const TOL_28992_M: f64 = 1.0;
/// Regression guard for 28992: measured 6 mm (ADR-012); fail if it drifts past 5 cm.
const GUARD_28992_M: f64 = 0.05;
/// Round-trip 4326 -> epsg -> 4326, in metres (28992 measured 0.55 mm).
const ROUNDTRIP_M: f64 = 1e-3;
/// Metres per degree of latitude, to express the round-trip in metres.
const M_PER_DEG: f64 = 111_320.0;
/// Every EPSG in the fixture; each must appear in the results.
const FIXTURE_EPSG: [u32; 11] = [
    3857, 32748, 32749, 32750, 23830, 23831, 23832, 23833, 23834, 23835, 28992,
];

#[test]
fn matches_proj_reference() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../tests/fixtures/crs/wgs84_to_projected.csv"
    );
    let text = std::fs::read_to_string(path).unwrap();
    // epsg -> (max forward error, max round-trip error, rows)
    let mut stats: BTreeMap<u32, (f64, f64, usize)> = BTreeMap::new();
    let wgs = Crs::wgs84();
    for line in text.lines().skip(1).filter(|l| !l.trim().is_empty()) {
        let f: Vec<f64> = line.split(',').map(|v| v.parse().unwrap()).collect();
        let (epsg, lon, lat, x, y) = (f[0] as u32, f[1], f[2], f[3], f[4]);
        let crs = Crs::from_epsg(epsg).unwrap();
        let mut p = [[lon, lat]];
        Transformer::new(&wgs, &crs).transform(&mut p).unwrap();
        let err = ((p[0][0] - x).powi(2) + (p[0][1] - y).powi(2)).sqrt();
        Transformer::new(&crs, &wgs).transform(&mut p).unwrap();
        // Euclidean, with the longitude difference scaled by cos(lat).
        let rt = (p[0][1] - lat).hypot((p[0][0] - lon) * lat.to_radians().cos()) * M_PER_DEG;
        assert!(
            err.is_finite() && rt.is_finite(),
            "EPSG:{epsg} non-finite error at {lon},{lat}"
        );
        let e = stats.entry(epsg).or_insert((0.0, 0.0, 0));
        *e = (e.0.max(err), e.1.max(rt), e.2 + 1);
    }
    for code in FIXTURE_EPSG {
        assert!(
            stats.contains_key(&code),
            "EPSG:{code} missing from results {stats:?}"
        );
    }
    assert_eq!(
        stats.len(),
        FIXTURE_EPSG.len(),
        "unexpected EPSG in fixture: {stats:?}"
    );
    for (epsg, (err, rt, n)) in &stats {
        eprintln!("EPSG:{epsg} rows={n} max_err={err:.6} m max_roundtrip={rt:.9} m");
        assert!(*n >= 50, "EPSG:{epsg} only {n} rows");
        let tol = if *epsg == 28992 { TOL_28992_M } else { TOL_M };
        assert!(*err <= tol, "EPSG:{epsg} error {err} m > {tol} m");
        if *epsg == 28992 {
            assert!(
                *err <= GUARD_28992_M,
                "EPSG:28992 regressed: {err} m > {GUARD_28992_M} m"
            );
        }
        assert!(
            *rt <= ROUNDTRIP_M,
            "EPSG:{epsg} round-trip {rt} m > {ROUNDTRIP_M} m"
        );
    }
}

#[test]
fn rd_new_golden_has_towgs84() {
    assert!(Crs::from_epsg(28992).unwrap().proj4().contains("+towgs84"));
}
