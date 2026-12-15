//! The only place in WangunGIS that does CRS transforms (ADR-012). See `SPEC.md`.

use std::fmt;
use std::sync::OnceLock;

use proj4rs::Proj;
use proj4rs::transform::transform;

/// Why a CRS could not be built or a transform failed.
#[derive(Debug, Clone, PartialEq)]
pub enum CrsError {
    /// Code is not in the `crs-definitions` table (or is above `u16::MAX`).
    UnknownEpsg(u32),
    /// WKT or proj4 text could not be parsed. Carries the reason.
    Unparseable(String),
    /// Non-WGS84 ellipsoid with no datum shift parameters: results would be off by 10s to 100s of metres.
    NoDatumShift(String),
    /// A coordinate was NaN or infinite, on input or output.
    NonFinite,
    /// A coordinate is outside the valid range (latitude, longitude, UTM limits).
    OutOfRange,
    /// The transform engine (`proj4rs`) failed.
    Proj(String),
}

impl fmt::Display for CrsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownEpsg(c) => write!(f, "unknown EPSG code {c}"),
            Self::Unparseable(s) => write!(f, "cannot parse CRS: {s}"),
            Self::NoDatumShift(s) => write!(f, "CRS has no datum shift to WGS84: {s}"),
            Self::NonFinite => write!(f, "coordinate is not finite"),
            Self::OutOfRange => write!(f, "coordinate out of range"),
            Self::Proj(s) => write!(f, "transform failed: {s}"),
        }
    }
}

impl std::error::Error for CrsError {}

/// A coordinate reference system, ready to transform.
#[derive(Clone)]
pub struct Crs {
    epsg: Option<u32>,
    name: String,
    proj4: String,
    proj: Proj,
}

impl fmt::Debug for Crs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Crs")
            .field("epsg", &self.epsg)
            .field("name", &self.name)
            .field("proj4", &self.proj4)
            .finish()
    }
}

impl Crs {
    pub fn from_epsg(code: u32) -> Result<Crs, CrsError> {
        let def = u16::try_from(code)
            .ok()
            .and_then(crs_definitions::from_code)
            .ok_or(CrsError::UnknownEpsg(code))?;
        let name = scan_top(def.wkt)
            .and_then(|t| t.name)
            .unwrap_or_else(|| format!("EPSG:{code}"));
        Self::build(Some(code), name, def.proj4.to_string())
    }

    /// WKT1 or WKT2 text (`.prj`, LAS). A top-level EPSG authority wins; nested ones are ignored.
    /// Without one, the text is converted by `proj4wkt` and `epsg()` is `None`.
    pub fn from_wkt(wkt: &str) -> Result<Crs, CrsError> {
        let top = scan_top(wkt)
            .ok_or_else(|| CrsError::Unparseable("not a balanced WKT CRS".to_string()))?;
        if let Some(code) = top.epsg {
            // ponytail: an authority we cannot resolve falls through to proj4wkt; ceiling = WKT text trusted over the code.
            match Self::from_epsg(code) {
                Err(CrsError::UnknownEpsg(_)) => {}
                other => return other,
            }
        }
        // ponytail: third-party parser is trusted not to panic; the fuzz test in this file guards it.
        let proj4 =
            proj4wkt::wkt_to_projstring(wkt).map_err(|e| CrsError::Unparseable(e.to_string()))?;
        let name = top.name.unwrap_or_else(|| "WKT".to_string());
        Self::build(None, name, proj4)
    }

    /// WKT1 text of an EPSG code, as the table stores it (for a `.prj`). `None` if unknown.
    pub fn epsg_wkt(code: u32) -> Option<&'static str> {
        u16::try_from(code)
            .ok()
            .and_then(crs_definitions::from_code)
            .map(|d| d.wkt)
    }

    pub fn wgs84() -> Crs {
        // 4326 is in the table (unit test `wgs84_is_4326`); no user input reaches this.
        Self::from_epsg(4326).expect("EPSG:4326 is in the crs-definitions table")
    }

    fn build(epsg: Option<u32>, name: String, proj4: String) -> Result<Crs, CrsError> {
        check_datum(&proj4)?;
        let proj = Proj::from_proj_string(&proj4)
            .map_err(|e| CrsError::Unparseable(format!("{proj4}: {e}")))?;
        if !proj.is_normalized_axis() {
            return Err(CrsError::Unparseable(format!(
                "unsupported axis order +axis={}",
                String::from_utf8_lossy(proj.axis())
            )));
        }
        if proj.is_geocent() {
            return Err(CrsError::Unparseable(
                "geocentric CRS is not supported".to_string(),
            ));
        }
        Ok(Crs {
            epsg,
            name,
            proj4,
            proj,
        })
    }

    pub fn epsg(&self) -> Option<u32> {
        self.epsg
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn proj4(&self) -> &str {
        &self.proj4
    }

    pub fn is_geographic(&self) -> bool {
        self.proj.is_latlong()
    }

    /// Projected and one unit = 1 m (feet, survey feet etc. are `false`).
    pub fn is_projected_metric(&self) -> bool {
        !self.proj.is_latlong()
            && !self.proj.is_geocent()
            && (self.proj.to_meter() - 1.0).abs() < 1e-12
    }
}

/// Axis order is always (x|lon, y|lat). Geographic values are degrees.
#[derive(Clone)]
pub struct Transformer {
    from: Crs,
    to: Crs,
}

impl Transformer {
    pub fn new(from: &Crs, to: &Crs) -> Transformer {
        Transformer {
            from: from.clone(),
            to: to.clone(),
        }
    }

    /// In place. Z is not transformed. On any error `pts` is left unchanged.
    pub fn transform(&self, pts: &mut [[f64; 2]]) -> Result<(), CrsError> {
        let src_geo = self.from.proj.is_latlong();
        let dst_geo = self.to.proj.is_latlong();
        let mut buf: Vec<(f64, f64)> = Vec::with_capacity(pts.len());
        for &[x, y] in pts.iter() {
            if !x.is_finite() || !y.is_finite() {
                return Err(CrsError::NonFinite);
            }
            if src_geo {
                if y.abs() > 90.0 || x.abs() > 360.0 {
                    return Err(CrsError::OutOfRange);
                }
                buf.push((x.to_radians(), y.to_radians()));
            } else {
                buf.push((x, y));
            }
        }
        transform(&self.from.proj, &self.to.proj, buf.as_mut_slice())
            .map_err(|e| CrsError::Proj(e.to_string()))?;
        for p in buf.iter_mut() {
            if dst_geo {
                *p = (p.0.to_degrees(), p.1.to_degrees());
            }
            if !p.0.is_finite() || !p.1.is_finite() {
                return Err(CrsError::NonFinite);
            }
        }
        for (dst, src) in pts.iter_mut().zip(&buf) {
            *dst = [src.0, src.1];
        }
        Ok(())
    }
}

/// UTM EPSG code for a lon/lat in degrees: 326zz north, 327zz south.
// ponytail: no Norway/Svalbard zone exceptions; ceiling = wrong zone near 3-12E, 56-64N and 72-84N.
pub fn utm_epsg_for(lon: f64, lat: f64) -> Result<u32, CrsError> {
    if !lon.is_finite() || !lat.is_finite() {
        return Err(CrsError::NonFinite);
    }
    if !(-180.0..=180.0).contains(&lon) || !(-80.0..=84.0).contains(&lat) {
        return Err(CrsError::OutOfRange);
    }
    let zone = (((lon + 180.0) / 6.0).floor() as u32 + 1).min(60);
    Ok(if lat >= 0.0 { 32600 } else { 32700 } + zone)
}

type Entry = (u32, String, String); // code, name, lowercase name

// ponytail: crs-definitions has no iterable list; scan all u16 codes once. Ceiling = first search call pays the scan.
fn table() -> &'static [Entry] {
    static TABLE: OnceLock<Vec<Entry>> = OnceLock::new();
    TABLE.get_or_init(|| {
        (1..=u16::MAX)
            .filter_map(|c| {
                let def = crs_definitions::from_code(c)?;
                let name = scan_top(def.wkt)
                    .and_then(|t| t.name)
                    .unwrap_or_else(|| format!("EPSG:{c}"));
                let lower = name.to_lowercase();
                Some((u32::from(c), name, lower))
            })
            .collect()
    })
}

/// CRS picker lookup: `query` is a code prefix ("327", "EPSG:327") or a case-insensitive name
/// substring ("utm zone 49"). Code ascending. Entries may still fail `Crs::from_epsg` (e.g. NoDatumShift).
pub fn search(query: &str, limit: usize) -> Vec<(u32, String)> {
    let q = query.trim();
    let q = match q.get(..5) {
        Some(p) if p.eq_ignore_ascii_case("epsg:") => q[5..].trim(),
        _ => q,
    };
    if q.is_empty() || limit == 0 {
        return Vec::new();
    }
    let by_code = q.bytes().all(|b| b.is_ascii_digit());
    let q_lower = q.to_lowercase();
    table()
        .iter()
        .filter(|(code, _, lower)| {
            if by_code {
                code.to_string().starts_with(q)
            } else {
                lower.contains(&q_lower)
            }
        })
        .take(limit)
        .map(|(c, n, _)| (*c, n.clone()))
        .collect()
}

// ---- datum safety -------------------------------------------------------------------------

const WGS84_A: f64 = 6_378_137.0;
const WGS84_B: f64 = 6_356_752.314_245;
const GRS80_B: f64 = 6_356_752.314_140;
const A_TOL: f64 = 1e-3;
const B_TOL: f64 = 0.01;

/// `+datum=` names that proj4rs 0.3.1 defines with built-in `towgs84` (src/datums.rs:60-173).
/// NAD27 (datums.rs:77, grid based) is deliberately absent. WGS84 and NAD83 carry a zero shift
/// and are WGS84-like, handled separately.
const DATUMS_WITH_SHIFT: [&str; 14] = [
    "ggrs87",
    "potsdam",
    "carthage",
    "hermannskogel",
    "ire65",
    "nzgd49",
    "osgb36",
    "ch1903",
    "osni52",
    "rassadiran",
    "s_jtsk",
    "beduaram",
    "gunung_segara",
    "rnb72",
];

fn num(key: &str, v: &str) -> Result<f64, CrsError> {
    v.trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or_else(|| CrsError::Unparseable(format!("+{key}={v}")))
}

/// (a, b) of the ellipsoid the proj4 string describes, or `None` when it names one we do not know.
fn ellipsoid_ab(
    kv: &std::collections::HashMap<&str, &str>,
) -> Result<Option<(f64, f64)>, CrsError> {
    if let Some(r) = kv.get("R") {
        let r = num("R", r)?;
        return Ok(Some((r, r)));
    }
    // Base: named ellipsoid, else the datum's, else WGS84 (proj4rs default).
    let named = kv.get("ellps").map(|e| e.to_ascii_lowercase());
    let datum = kv.get("datum").map(|d| d.to_ascii_lowercase());
    let base: Option<(f64, f64)> = match (named.as_deref(), datum.as_deref()) {
        (Some("wgs84"), _) => Some((WGS84_A, WGS84_B)),
        (Some("grs80"), _) => Some((WGS84_A, GRS80_B)),
        (Some(_), _) => None,
        (None, Some("wgs84")) | (None, None) => Some((WGS84_A, WGS84_B)),
        (None, Some("nad83")) => Some((WGS84_A, GRS80_B)),
        (None, Some(_)) => None,
    };
    let a = match kv.get("a") {
        Some(a) => Some(num("a", a)?),
        None => base.map(|(a, _)| a),
    };
    // Shape precedence as in proj4rs: rf, f, es, e, b (ellipsoids.rs find_shape_parameter).
    let b = if let Some(v) = kv.get("rf") {
        a.map(|a| a * (1.0 - 1.0 / num("rf", v).unwrap_or(f64::NAN)))
    } else if let Some(v) = kv.get("f") {
        a.map(|a| a * (1.0 - num("f", v).unwrap_or(f64::NAN)))
    } else if let Some(v) = kv.get("es") {
        a.map(|a| a * (1.0 - num("es", v).unwrap_or(f64::NAN)).sqrt())
    } else if let Some(v) = kv.get("e") {
        a.map(|a| a * (1.0 - num("e", v).unwrap_or(f64::NAN).powi(2)).sqrt())
    } else if let Some(v) = kv.get("b") {
        Some(num("b", v)?)
    } else if kv.contains_key("a") && named.is_none() && datum.is_none() {
        a // `+a` alone is a sphere
    } else {
        // Same flattening as the base, scaled to an explicit `a`.
        base.and_then(|(a0, b0)| a.map(|a| a * b0 / a0))
    };
    for k in ["rf", "f", "es", "e"] {
        if let Some(v) = kv.get(k) {
            num(k, v)?;
        }
    }
    Ok(a.zip(b))
}

fn check_datum(proj4: &str) -> Result<(), CrsError> {
    // Last occurrence of a key wins.
    let mut kv = std::collections::HashMap::new();
    for tok in proj4.split_whitespace() {
        let tok = tok.trim_start_matches('+');
        let (k, v) = tok.split_once('=').unwrap_or((tok, ""));
        kv.insert(k, v);
    }
    // ponytail: no grid support; ceiling = enable proj4rs `nadgrids` feature and ship grids later.
    if let Some(g) = kv.get("nadgrids")
        && g.trim() != "@null"
    {
        return Err(CrsError::NoDatumShift(proj4.to_string()));
    }
    let null_grid = kv.contains_key("nadgrids"); // @null here; proj4rs gives it precedence over towgs84/datum
    let shift = if null_grid {
        false
    } else if let Some(t) = kv.get("towgs84") {
        let vals: Vec<f64> = t
            .split(',')
            .map(|p| num("towgs84", p))
            .collect::<Result<_, _>>()?;
        if vals.len() != 3 && vals.len() != 7 {
            return Err(CrsError::Unparseable(format!(
                "+towgs84={t} needs 3 or 7 values"
            )));
        }
        vals.iter().any(|n| n.abs() > 0.0)
    } else if let Some(d) = kv.get("datum") {
        DATUMS_WITH_SHIFT.contains(&d.to_ascii_lowercase().as_str())
    } else {
        false
    };
    let wgs_like = ellipsoid_ab(&kv)?.is_some_and(|(a, b)| {
        (a - WGS84_A).abs() < A_TOL
            && ((b - WGS84_B).abs() < B_TOL || (b - GRS80_B).abs() < B_TOL || (b - a).abs() < B_TOL) // sphere of WGS84 radius (Web Mercator)
    });
    if wgs_like || shift {
        Ok(())
    } else {
        Err(CrsError::NoDatumShift(proj4.to_string()))
    }
}

// ---- WKT top-level scan -------------------------------------------------------------------

struct Top {
    name: Option<String>,
    epsg: Option<u32>,
}

const CRS_KEYWORDS: [&str; 9] = [
    "PROJCS",
    "GEOGCS",
    "COMPD_CS",
    "PROJCRS",
    "GEOGCRS",
    "GEODCRS",
    "COMPOUNDCRS",
    "PROJECTEDCRS",
    "GEOGRAPHICCRS",
];

/// Bracket-depth scan: the name and the EPSG authority that are direct children of the outermost node.
fn scan_top(wkt: &str) -> Option<Top> {
    let b = wkt.as_bytes();
    let mut stack: Vec<u8> = Vec::new(); // expected closers
    let mut inq = false;
    let (mut top_kw, mut content) = ("", 0usize);
    let (mut child_kw, mut child_start) = ("", 0usize);
    let mut epsg = None;
    let mut closed = None;
    for (i, &c) in b.iter().enumerate() {
        if inq {
            inq = c != b'"'; // a doubled quote closes and reopens
            continue;
        }
        match c {
            b'"' => inq = true,
            b'[' | b'(' => {
                let end = wkt[..i].trim_end().len();
                let start = b[..end]
                    .iter()
                    .rposition(|&ch| !(ch.is_ascii_alphanumeric() || ch == b'_'))
                    .map_or(0, |p| p + 1);
                let kw = &wkt[start..end];
                if stack.is_empty() {
                    if closed.is_some() || !wkt[..start].trim().is_empty() {
                        return None;
                    }
                    top_kw = kw;
                    content = i + 1;
                } else if stack.len() == 1 {
                    child_kw = kw;
                    child_start = i + 1;
                }
                stack.push(if c == b'[' { b']' } else { b')' });
            }
            b']' | b')' => {
                if stack.pop()? != c {
                    return None;
                }
                if stack.len() == 1
                    && epsg.is_none()
                    && (child_kw.eq_ignore_ascii_case("AUTHORITY")
                        || child_kw.eq_ignore_ascii_case("ID"))
                {
                    epsg = parse_epsg_authority(&wkt[child_start..i]);
                } else if stack.is_empty() {
                    closed = Some(i);
                }
            }
            _ => {}
        }
    }
    let end = closed?;
    if inq
        || !stack.is_empty()
        || !wkt[end + 1..].trim().is_empty()
        || !CRS_KEYWORDS.iter().any(|k| k.eq_ignore_ascii_case(top_kw))
    {
        return None;
    }
    let name = read_quoted(wkt[content..].trim_start()).map(|(n, _)| n);
    Some(Top { name, epsg })
}

/// Reads a leading `"..."` string (`""` is an escaped quote); returns it and the rest.
fn read_quoted(s: &str) -> Option<(String, &str)> {
    let mut rest = s.strip_prefix('"')?;
    let mut out = String::new();
    loop {
        let (head, tail) = rest.split_once('"')?;
        out.push_str(head);
        match tail.strip_prefix('"') {
            Some(t) => {
                out.push('"');
                rest = t;
            }
            None => return Some((out, tail)),
        }
    }
}

/// `"EPSG","32749"` or `"EPSG",32749` (plus any trailing fields) -> 32749.
fn parse_epsg_authority(s: &str) -> Option<u32> {
    let (auth, rest) = read_quoted(s.trim())?;
    if !auth.eq_ignore_ascii_case("EPSG") {
        return None;
    }
    let rest = rest.trim_start().strip_prefix(',')?.trim_start();
    let (quoted, rest) = match rest.strip_prefix('"') {
        Some(r) => (true, r),
        None => (false, rest),
    };
    let n = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let (digits, after) = rest.split_at(n);
    let ok = if quoted {
        after.starts_with('"')
    } else {
        after.is_empty() || after.starts_with(|c: char| c.is_whitespace() || c == ',')
    };
    if ok { digits.parse().ok() } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Metres; 1 mm per the plan.
    const TOL_M: f64 = 1e-3;
    /// Metres per degree of latitude, to express degree errors in metres.
    const M_PER_DEG: f64 = 111_320.0;

    /// Euclidean error in metres between two projected points.
    fn dist_m(p: [f64; 2], q: [f64; 2]) -> f64 {
        let d = (p[0] - q[0]).hypot(p[1] - q[1]);
        assert!(d.is_finite(), "non-finite error {p:?} {q:?}");
        d
    }

    /// Euclidean error in metres between two lon/lat points in degrees.
    fn dist_deg_m(p: [f64; 2], q: [f64; 2]) -> f64 {
        let dlat = p[1] - q[1];
        let dlon = (p[0] - q[0]) * q[1].to_radians().cos();
        let d = dlat.hypot(dlon) * M_PER_DEG;
        assert!(d.is_finite(), "non-finite error {p:?} {q:?}");
        d
    }

    const WKT1_UTM49S: &str = r#"PROJCS["WGS 84 / UTM zone 49S",GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563,AUTHORITY["EPSG","7030"]],AUTHORITY["EPSG","6326"]],PRIMEM["Greenwich",0,AUTHORITY["EPSG","8901"]],UNIT["degree",0.0174532925199433,AUTHORITY["EPSG","9122"]],AUTHORITY["EPSG","4326"]],PROJECTION["Transverse_Mercator"],PARAMETER["latitude_of_origin",0],PARAMETER["central_meridian",111],PARAMETER["scale_factor",0.9996],PARAMETER["false_easting",500000],PARAMETER["false_northing",10000000],UNIT["metre",1,AUTHORITY["EPSG","9001"]],AXIS["Easting",EAST],AXIS["Northing",NORTH],AUTHORITY["EPSG","32749"]]"#;

    const WKT2_UTM49S: &str = r#"PROJCRS["WGS 84 / UTM zone 49S",BASEGEOGCRS["WGS 84",DATUM["World Geodetic System 1984",ELLIPSOID["WGS 84",6378137,298.257223563,LENGTHUNIT["metre",1]]],ID["EPSG",4326]],CONVERSION["UTM zone 49S",METHOD["Transverse Mercator",ID["EPSG",9807]],PARAMETER["Longitude of natural origin",111,ANGLEUNIT["degree",0.0174532925199433]]],CS[Cartesian,2],AXIS["(E)",east],AXIS["(N)",north],LENGTHUNIT["metre",1],ID["EPSG",32749]]"#;

    // ESRI style: no AUTHORITY anywhere.
    const ESRI_UTM49S: &str = r#"PROJCS["WGS_1984_UTM_Zone_49S",GEOGCS["GCS_WGS_1984",DATUM["D_WGS_1984",SPHEROID["WGS_1984",6378137.0,298.257223563]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]],PROJECTION["Transverse_Mercator"],PARAMETER["False_Easting",500000.0],PARAMETER["False_Northing",10000000.0],PARAMETER["Central_Meridian",111.0],PARAMETER["Scale_Factor",0.9996],PARAMETER["Latitude_Of_Origin",0.0],UNIT["Meter",1.0]]"#;

    const BESSEL_NO_SHIFT: &str = r#"PROJCS["Test Bessel TM",GEOGCS["GCS_Test",DATUM["D_Test",SPHEROID["Bessel_1841",6377397.155,299.1528128]],PRIMEM["Greenwich",0],UNIT["Degree",0.0174532925199433]],PROJECTION["Transverse_Mercator"],PARAMETER["False_Easting",500000],PARAMETER["False_Northing",0],PARAMETER["Central_Meridian",111],PARAMETER["Scale_Factor",0.9996],PARAMETER["Latitude_Of_Origin",0],UNIT["Meter",1]]"#;

    fn fwd(crs: &Crs, pts: &mut [[f64; 2]]) {
        Transformer::new(&Crs::wgs84(), crs).transform(pts).unwrap();
    }

    #[test]
    fn wgs84_is_4326() {
        let w = Crs::wgs84();
        assert_eq!(w.epsg(), Some(4326));
        assert_eq!(w.name(), "WGS 84");
        assert!(w.is_geographic() && !w.is_projected_metric());
    }

    #[test]
    fn from_epsg_basics() {
        let c = Crs::from_epsg(32749).unwrap();
        assert_eq!(c.name(), "WGS 84 / UTM zone 49S");
        assert!(c.is_projected_metric() && !c.is_geographic());
        assert_eq!(
            Crs::from_epsg(70000).unwrap_err(),
            CrsError::UnknownEpsg(70000)
        );
        assert_eq!(Crs::from_epsg(0).unwrap_err(), CrsError::UnknownEpsg(0));
        assert!(Crs::from_epsg(3857).unwrap().is_projected_metric());
    }

    #[test]
    fn feet_crs_is_not_metric() {
        let c = Crs::from_epsg(2263).unwrap();
        assert!(!c.is_projected_metric() && !c.is_geographic());
    }

    #[test]
    fn epsg_wkt_round_trips() {
        let wkt = Crs::epsg_wkt(32749).unwrap();
        assert_eq!(Crs::from_wkt(wkt).unwrap().epsg(), Some(32749));
        assert_eq!(Crs::epsg_wkt(0), None);
        assert_eq!(Crs::epsg_wkt(70_000), None);
    }

    #[test]
    fn wkt1_top_level_authority_ignores_nested() {
        let c = Crs::from_wkt(WKT1_UTM49S).unwrap();
        assert_eq!(c.epsg(), Some(32749));
        assert_eq!(c.name(), "WGS 84 / UTM zone 49S");
    }

    #[test]
    fn wkt2_id_top_level() {
        assert_eq!(Crs::from_wkt(WKT2_UTM49S).unwrap().epsg(), Some(32749));
    }

    #[test]
    fn nested_only_authority_is_not_top_level() {
        // Only the nested GEOGCS carries EPSG:4326; the top level has none -> must NOT become 4326.
        let g = r#"PROJCS["no auth",GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433],AUTHORITY["EPSG","4326"]],PROJECTION["Transverse_Mercator"],PARAMETER["False_Easting",500000.0],PARAMETER["False_Northing",10000000.0],PARAMETER["Central_Meridian",111.0],PARAMETER["Scale_Factor",0.9996],PARAMETER["Latitude_Of_Origin",0.0],UNIT["Meter",1.0]]"#;
        let c = Crs::from_wkt(g).unwrap();
        assert_eq!(c.epsg(), None);
        assert!(c.is_projected_metric());
    }

    #[test]
    fn esri_prj_without_authority_matches_epsg() {
        let esri = Crs::from_wkt(ESRI_UTM49S).unwrap();
        assert_eq!(esri.epsg(), None);
        assert_eq!(esri.name(), "WGS_1984_UTM_Zone_49S");
        assert!(esri.is_projected_metric());
        let epsg = Crs::from_epsg(32749).unwrap();
        let ll = [[110.36, -7.80], [106.8, -6.2], [111.5, -0.5]];
        let (mut a, mut b) = (ll, ll);
        fwd(&esri, &mut a);
        fwd(&epsg, &mut b);
        for (p, q) in a.iter().zip(&b) {
            assert!(dist_m(*p, *q) < TOL_M, "{p:?} {q:?}");
        }
    }

    #[test]
    fn bad_wkt_is_unparseable() {
        for s in [
            "",
            "garbage",
            "PROJCS[\"x\"",
            "PROJCS[\"x\"]]",
            "FOO[\"x\"]",
            "PROJCS[\"x\"] tail",
            "PROJCS[\"unterminated]",
        ] {
            assert!(
                matches!(Crs::from_wkt(s), Err(CrsError::Unparseable(_))),
                "{s}"
            );
        }
    }

    #[test]
    fn datum_without_shift_is_rejected() {
        assert!(matches!(
            Crs::from_wkt(BESSEL_NO_SHIFT),
            Err(CrsError::NoDatumShift(_))
        ));
        let bad = |s: &str| matches!(check_datum(s), Err(CrsError::NoDatumShift(_)));
        let ok = |s: &str| check_datum(s).is_ok();
        assert!(bad("+proj=utm +zone=49 +south +ellps=bessel +units=m"));
        assert!(bad(
            "+proj=utm +zone=49 +ellps=bessel +towgs84=0,0,0,0,0,0,0"
        ));
        assert!(ok("+proj=utm +zone=49 +ellps=bessel +towgs84=1,2,3"));
        assert!(ok("+proj=utm +zone=49 +datum=potsdam"));
        assert!(ok("+proj=utm +zone=49 +a=6378137 +rf=298.257222101"));
        assert!(bad("+proj=utm +zone=49 +a=6377397.155 +rf=299.1528128"));
        assert!(bad("+proj=utm +zone=49 +a=6377397.155 +b=6356078.963"));
        assert!(ok("+proj=utm +zone=49 +ellps=GRS80"));
        // Shape parameters: f, es, e, and explicit semi-axes override +ellps.
        assert!(ok("+proj=utm +zone=49 +a=6378137 +f=0.0033528106647474805"));
        assert!(ok(
            "+proj=utm +zone=49 +a=6378137 +es=0.0066943799901413165"
        ));
        assert!(ok("+proj=utm +zone=49 +a=6378137 +e=0.0818191910428158"));
        assert!(bad("+proj=utm +zone=49 +a=6377397.155 +es=0.0066743722"));
        assert!(bad(
            "+proj=utm +zone=49 +ellps=WGS84 +a=6377397.155 +rf=299.1528128"
        ));
        assert!(ok(
            "+proj=utm +zone=49 +ellps=bessel +a=6378137 +rf=298.257223563"
        ));
        // Spheres: only WGS84 radius is WGS84-like.
        assert!(ok("+proj=merc +a=6378137 +b=6378137 +nadgrids=@null"));
        assert!(ok("+proj=merc +R=6378137"));
        assert!(bad("+proj=merc +R=6371000"));
        assert!(bad("+proj=merc +a=6371000 +b=6371000"));
        assert!(ok("+proj=merc +R=6371000 +towgs84=1,2,3"));
        // Grids: @null is no shift, anything else is rejected.
        assert!(bad("+proj=utm +zone=49 +ellps=bessel +nadgrids=@null"));
        assert!(bad("+proj=utm +zone=49 +ellps=bessel +nadgrids=x.gsb"));
        assert!(bad(
            "+proj=utm +zone=49 +ellps=GRS80 +towgs84=1,2,3 +nadgrids=x.gsb"
        ));
        // +datum: only datums with built-in towgs84.
        assert!(bad("+proj=utm +zone=14 +datum=NAD27"));
        assert!(bad("+proj=utm +zone=14 +datum=nosuchdatum"));
        assert!(ok("+proj=utm +zone=14 +datum=NAD83"));
        assert!(ok("+proj=utm +zone=14 +datum=WGS84"));
        for d in DATUMS_WITH_SHIFT {
            assert!(ok(&format!("+proj=utm +zone=32 +datum={d}")), "{d}");
        }
        // Explicit zero towgs84 beats +datum (proj4rs precedence) -> no shift.
        assert!(bad("+proj=utm +zone=32 +datum=potsdam +towgs84=0,0,0"));
        // Last towgs84 wins.
        assert!(ok(
            "+proj=utm +zone=49 +ellps=bessel +towgs84=0,0,0 +towgs84=1,2,3"
        ));
        assert!(bad(
            "+proj=utm +zone=49 +ellps=bessel +towgs84=1,2,3 +towgs84=0,0,0"
        ));
        // Malformed towgs84.
        for t in [
            "",
            "1,2",
            "1,2,3,4",
            "1,2,x",
            "1,2,NaN",
            "1,2,inf",
            "1,2,3,4,5,6",
        ] {
            assert!(
                matches!(
                    check_datum(&format!("+proj=utm +zone=49 +ellps=bessel +towgs84={t}")),
                    Err(CrsError::Unparseable(_))
                ),
                "{t}"
            );
        }
        assert!(matches!(
            check_datum("+proj=utm +a=abc +rf=298"),
            Err(CrsError::Unparseable(_))
        ));
    }

    #[test]
    fn datum_whitelist_matches_proj4rs() {
        // Every whitelisted datum must be accepted by proj4rs; NAD27 must stay out.
        for d in DATUMS_WITH_SHIFT {
            assert!(
                Proj::from_proj_string(&format!("+proj=utm +zone=32 +datum={d}")).is_ok(),
                "{d}"
            );
        }
        assert!(!DATUMS_WITH_SHIFT.contains(&"nad27"));
    }

    #[test]
    fn axis_and_geocentric_rejected() {
        let e = Crs::from_epsg(4978).unwrap_err();
        assert!(
            matches!(&e, CrsError::Unparseable(m) if m.contains("geocentric")),
            "{e:?}"
        );
        let c = Crs::build(
            None,
            "t".into(),
            "+proj=utm +zone=49 +south +datum=WGS84 +axis=neu".into(),
        );
        assert!(
            matches!(&c, Err(CrsError::Unparseable(m)) if m.contains("+axis=neu")),
            "{c:?}"
        );
        let c = Crs::build(
            None,
            "t".into(),
            "+proj=tmerc +lon_0=15 +axis=wsu +ellps=WGS84".into(),
        );
        assert!(
            matches!(&c, Err(CrsError::Unparseable(m)) if m.contains("axis")),
            "{c:?}"
        );
        // The CRS we rely on carry no +axis and still work.
        for code in [
            4326, 3857, 32748, 32749, 32750, 23830, 23831, 23832, 23833, 23834, 23835, 28992,
        ] {
            let c = Crs::from_epsg(code).unwrap();
            assert!(!c.proj4().contains("+axis"), "{code}");
        }
    }

    #[test]
    fn scan_top_edge_cases() {
        // Mismatched brackets.
        for s in [
            r#"PROJCS["x"),"#,
            r#"PROJCS["x",UNIT("m"]]"#,
            r#"PROJCS("x"]"#,
            r#"PROJCS["x",A["y")]"#,
        ] {
            assert!(scan_top(s).is_none(), "{s}");
        }
        // Parentheses are legal when matched.
        assert!(
            scan_top(r#"GEOGCS("x",AUTHORITY("EPSG","4326"))"#)
                .unwrap()
                .epsg
                == Some(4326)
        );
        // Escaped quote in the name; brackets inside quotes are inert.
        let t = scan_top(r#"GEOGCS["a ""b"" [c]",AUTHORITY["EPSG","4326"]]"#).unwrap();
        assert_eq!(t.name.as_deref(), Some(r#"a "b" [c]"#));
        assert_eq!(t.epsg, Some(4326));
    }

    #[test]
    fn authority_code_must_be_clean() {
        let p = parse_epsg_authority;
        assert_eq!(p(r#""EPSG","32749""#), Some(32749));
        assert_eq!(p(r#""EPSG",32749"#), Some(32749));
        assert_eq!(p(r#""epsg" , 32749 , "x""#), Some(32749));
        assert_eq!(p(r#""EPSG","32749",extra"#), Some(32749));
        assert_eq!(p(r#""EPSG",32749,"x""#), Some(32749));
        assert_eq!(p(r#""EPSG","32749foo""#), None);
        assert_eq!(p(r#""EPSG","32749"#), None);
        assert_eq!(p(r#""EPSG",32749.5"#), None);
        assert_eq!(p(r#""EPSG",32749foo"#), None);
        assert_eq!(p(r#""EPSG",""#), None);
        assert_eq!(p(r#""EPSG","#), None);
        assert_eq!(p(r#""ESRI","102100""#), None);
        assert_eq!(p(r#""EPSG","99999999999""#), None);
    }

    #[test]
    fn rd_new_has_towgs84_and_is_accepted() {
        let c = Crs::from_epsg(28992).unwrap();
        assert!(c.proj4().contains("+towgs84"));
    }

    #[test]
    fn non_finite_rejected_and_slice_unchanged() {
        let t = Transformer::new(&Crs::wgs84(), &Crs::from_epsg(32749).unwrap());
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut pts = [[110.0, -7.0], [bad, -7.0], [111.0, -8.0]];
            let before = pts;
            assert_eq!(t.transform(&mut pts), Err(CrsError::NonFinite));
            assert_eq!(pts[0].map(f64::to_bits), before[0].map(f64::to_bits));
            assert_eq!(pts[2].map(f64::to_bits), before[2].map(f64::to_bits));
            assert!(pts[1][0].to_bits() == before[1][0].to_bits() || pts[1][0].is_nan());
        }
        let mut pts = [[110.0, -7.0], [110.0, 95.0]];
        let before = pts;
        assert_eq!(t.transform(&mut pts), Err(CrsError::OutOfRange));
        assert_eq!(pts, before);
        let mut empty: [[f64; 2]; 0] = [];
        assert!(t.transform(&mut empty).is_ok());
    }

    #[test]
    fn geographic_output_is_degrees() {
        let utm = Crs::from_epsg(32749).unwrap();
        let mut p = [[110.36, -7.80]];
        fwd(&utm, &mut p);
        Transformer::new(&utm, &Crs::wgs84())
            .transform(&mut p)
            .unwrap();
        assert!(dist_deg_m(p[0], [110.36, -7.80]) < TOL_M);
    }

    #[test]
    fn utm_zones() {
        assert_eq!(utm_epsg_for(110.36, -7.80), Ok(32749));
        assert_eq!(utm_epsg_for(106.8, -6.2), Ok(32748));
        assert_eq!(utm_epsg_for(4.9, 52.37), Ok(32631));
        assert_eq!(utm_epsg_for(180.0, 10.0), Ok(32660));
        assert_eq!(utm_epsg_for(-180.0, 0.0), Ok(32601));
        for (lon, lat) in [(181.0, 0.0), (0.0, 84.5), (0.0, -80.5), (-181.0, 0.0)] {
            assert_eq!(utm_epsg_for(lon, lat), Err(CrsError::OutOfRange));
        }
        assert_eq!(utm_epsg_for(f64::NAN, 0.0), Err(CrsError::NonFinite));
        assert_eq!(utm_epsg_for(0.0, f64::INFINITY), Err(CrsError::NonFinite));
    }

    #[test]
    fn search_finds_codes_and_names() {
        let r = search("32749", 10);
        assert!(r.iter().any(|(c, _)| *c == 32749));
        let r = search("utm zone 49s", 10);
        assert!(r.iter().any(|(c, n)| *c == 32749 && n.contains("49S")));
        assert!(search("EPSG:3274", 100).iter().any(|(c, _)| *c == 32749));
        let r = search("327", 1000);
        assert!(r.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(search("327", 3).len(), 3);
        assert!(search("", 10).is_empty() && search("327", 0).is_empty());
        assert!(search("zzzz-no-such-crs", 10).is_empty());
    }

    proptest::proptest! {
        // The third-party WKT parser must not panic on junk.
        #[test]
        fn from_wkt_never_panics(s in "\\PC{0,200}") {
            let _ = Crs::from_wkt(&s);
        }

        #[test]
        fn from_wkt_never_panics_wkt_like(s in "[A-Z_]{3,8}\\[\"[a-z ]{0,8}\"(,[A-Z]{2,6}\\[[0-9\",.A-Za-z]{0,20}\\]){0,6}\\]?") {
            let _ = Crs::from_wkt(&s);
        }
    }
}
