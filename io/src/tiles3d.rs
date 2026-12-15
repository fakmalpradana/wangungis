//! 3D Tiles 1.1 export: one glTF tile per kernel tile, placed on the WGS84 ellipsoid.
//! See `io/SPEC.md` for the layout, the georeferencing and its limits.

use std::collections::BTreeMap;

use kernel::Point3;
use serde_json::{Value, json};
use wangungis_geo::{Crs, Transformer};

use crate::{ExportError, tile_meshes};
use wangungis_scene::project::Project;

/// WGS84 semi-major axis (m) and flattening.
const WGS84_A: f64 = 6_378_137.0;
const WGS84_F: f64 = 1.0 / 298.257_223_563;
/// Smallest box half-extent (m): a flat or empty axis still has a volume.
const MIN_HALF_M: f64 = 1e-3;
/// Padding (m) of the root box, so rounding never leaves a child corner outside.
const ROOT_PAD_M: f64 = 1e-3;
/// Colour of a face with no vertex colour.
const GREY: f32 = 0.8;

type V3 = [f64; 3];

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// WGS84 geodetic position (degrees, ellipsoidal height in m) as Earth-centred, Earth-fixed meters.
pub fn geodetic_to_ecef(lon_deg: f64, lat_deg: f64, h: f64) -> [f64; 3] {
    let (lon, lat) = (lon_deg.to_radians(), lat_deg.to_radians());
    let e2 = WGS84_F * (2.0 - WGS84_F);
    let (sl, cl) = lat.sin_cos();
    let n = WGS84_A / (1.0 - e2 * sl * sl).sqrt();
    [
        (n + h) * cl * lon.cos(),
        (n + h) * cl * lon.sin(),
        (n * (1.0 - e2) + h) * sl,
    ]
}

/// Local east-north-up frame at a point: origin and unit axes in ECEF.
struct Frame {
    t: V3,
    e: V3,
    n: V3,
    u: V3,
}

impl Frame {
    fn at(lon_deg: f64, lat_deg: f64, h: f64) -> Frame {
        let (lon, lat) = (lon_deg.to_radians(), lat_deg.to_radians());
        let (sl, cl) = lat.sin_cos();
        let (so, co) = lon.sin_cos();
        Frame {
            t: geodetic_to_ecef(lon_deg, lat_deg, h),
            e: [-so, co, 0.0],
            n: [-sl * co, -sl * so, cl],
            u: [cl * co, cl * so, sl],
        }
    }

    /// ECEF point as (east, north, up) meters from the frame origin.
    fn enu(&self, p: V3) -> V3 {
        let d = sub(p, self.t);
        [dot(d, self.e), dot(d, self.n), dot(d, self.u)]
    }

    /// (east, north, up) as ECEF.
    fn ecef(&self, p: V3) -> V3 {
        std::array::from_fn(|k| self.t[k] + p[0] * self.e[k] + p[1] * self.n[k] + p[2] * self.u[k])
    }

    /// `tile.transform`: column-major 4x4, ENU to ECEF.
    fn matrix(&self) -> [f64; 16] {
        let (e, n, u, t) = (self.e, self.n, self.u, self.t);
        [
            e[0], e[1], e[2], 0.0, n[0], n[1], n[2], 0.0, u[0], u[1], u[2], 0.0, t[0], t[1], t[2],
            1.0,
        ]
    }
}

/// Triangles of one colour, flat-shaded: three vertices per triangle.
#[derive(Default)]
struct Prim {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn crs_err(e: impl std::fmt::Display) -> ExportError {
    ExportError::Crs(e.to_string())
}

fn index_name(v: i32) -> String {
    if v < 0 {
        format!("m{}", v.unsigned_abs())
    } else {
        v.to_string()
    }
}

/// `project` as a 3D Tiles 1.1 tileset: `(relative path with '/', bytes)` for `tileset.json`
/// and `tiles/<i>_<j>.glb` (negative indices as `m3`).
///
/// Needs a project origin whose CRS is projected and metric. Heights are taken as ellipsoidal
/// (no geoid). Every vertex goes projected -> lon/lat -> ECEF -> the tile's ENU frame in f64;
/// only the final tile-local position is stored as f32.
// ponytail: the whole output is built in memory. Ceiling = very large projects; upgrade = a
// streaming sink that writes each tile as it is made.
pub fn export_3dtiles(project: &Project) -> Result<Vec<(String, Vec<u8>)>, ExportError> {
    let origin = project.origin.ok_or(ExportError::NoProjectCrs)?;
    if !origin.origin.iter().all(|v| v.is_finite()) {
        return Err(ExportError::BadCoordinate);
    }
    let crs = Crs::from_epsg(origin.epsg).map_err(crs_err)?;
    if !crs.is_projected_metric() {
        return Err(ExportError::Crs(
            "the project CRS must be a projected metric CRS".into(),
        ));
    }
    let to_geo = Transformer::new(&crs, &Crs::wgs84());
    let o = origin.origin;

    let mut files = Vec::new();
    let mut children = Vec::new();
    // ECEF extent of every tile box corner.
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for (key, doc) in &project.tiles {
        let meshes = tile_meshes(doc).map_err(ExportError::Mesh)?;
        if meshes.iter().all(|(m, _)| m.indices.is_empty()) {
            continue;
        }
        let c = key.center();
        let base = [o[0] + c[0], o[1] + c[1], o[2] + c[2]];
        let mut centre = [[base[0], base[1]]];
        to_geo.transform(&mut centre).map_err(crs_err)?;
        if !base.iter().chain(&centre[0]).all(|v| v.is_finite()) {
            return Err(ExportError::BadCoordinate);
        }
        let frame = Frame::at(centre[0][0], centre[0][1], base[2]);

        let mut prims: BTreeMap<[u32; 3], Prim> = BTreeMap::new();
        for (mesh, pose) in &meshes {
            // Vertices, once per mesh: tile-local -> pose -> projected -> lon/lat -> ECEF -> ENU.
            let mut xy = Vec::with_capacity(mesh.positions.len() / 3);
            let mut z = Vec::with_capacity(xy.capacity());
            for p in mesh.positions.chunks_exact(3) {
                let q = Point3::new(p[0].into(), p[1].into(), p[2].into());
                let q = pose.as_ref().map_or(q, |t| t.apply_point(q));
                xy.push([base[0] + q.x, base[1] + q.y]);
                z.push(base[2] + q.z);
            }
            to_geo.transform(&mut xy).map_err(crs_err)?;
            // glTF is Y-up: (east, north, up) is stored as (e, u, -n), a rotation (det +1), so the
            // winding stays counter-clockwise seen from outside. A mirroring pose flips it once.
            let vertex: Vec<[f32; 3]> = xy
                .iter()
                .zip(&z)
                .map(|(ll, h)| {
                    let [e, n, u] = frame.enu(geodetic_to_ecef(ll[0], ll[1], *h));
                    let v = [e as f32, u as f32, (-n) as f32];
                    // A bad coordinate is an error, never a silently dropped triangle.
                    v.iter()
                        .all(|c| c.is_finite())
                        .then_some(v)
                        .ok_or(ExportError::BadCoordinate)
                })
                .collect::<Result<_, _>>()?;
            let mirrored = pose.as_ref().is_some_and(|t| t.determinant() < 0.0);
            for g in mesh.groups.iter().filter(|g| !g.back) {
                let tris = &mesh.indices[g.start as usize..(g.start + g.count) as usize];
                for t in tris.chunks_exact(3) {
                    let [a, b, c] = if mirrored {
                        [t[0], t[2], t[1]]
                    } else {
                        [t[0], t[1], t[2]]
                    };
                    let (a, b, c) = (a as usize, b as usize, c as usize);
                    let tri = [vertex[a], vertex[b], vertex[c]];
                    let w = |p: [f32; 3]| p.map(f64::from);
                    let nrm = cross(sub(w(tri[1]), w(tri[0])), sub(w(tri[2]), w(tri[0])));
                    let len = dot(nrm, nrm).sqrt();
                    if !len.is_finite() || len <= 1e-12 {
                        continue;
                    }
                    let nf = nrm.map(|v| (v / len) as f32);
                    let col = mesh.colors.get(a * 3..a * 3 + 3).map_or([GREY; 3], |s| {
                        // glTF wants baseColorFactor in [0, 1]; a bad colour falls back to grey.
                        [s[0], s[1], s[2]].map(|c| {
                            if c.is_finite() {
                                c.clamp(0.0, 1.0)
                            } else {
                                GREY
                            }
                        })
                    });
                    let prim = prims.entry(col.map(f32::to_bits)).or_default();
                    prim.positions.extend(tri);
                    prim.normals.extend([nf; 3]);
                }
            }
        }
        prims.retain(|_, p| !p.positions.is_empty());
        if prims.is_empty() {
            continue;
        }

        // Box in the tile's Z-up frame (e, n, u), from the stored vertices.
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for p in prims.values().flat_map(|p| &p.positions) {
            let enu = [f64::from(p[0]), -f64::from(p[2]), f64::from(p[1])];
            for k in 0..3 {
                min[k] = min[k].min(enu[k]);
                max[k] = max[k].max(enu[k]);
            }
        }
        let mid: V3 = std::array::from_fn(|k| (min[k] + max[k]) / 2.0);
        let half: V3 = std::array::from_fn(|k| ((max[k] - min[k]) / 2.0).max(MIN_HALF_M));
        for corner in 0..8 {
            let s = |k: usize| if corner >> k & 1 == 1 { 1.0 } else { -1.0 };
            let ecef = frame.ecef(std::array::from_fn(|k| mid[k] + s(k) * half[k]));
            for k in 0..3 {
                lo[k] = lo[k].min(ecef[k]);
                hi[k] = hi[k].max(ecef[k]);
            }
        }

        let name = format!("{}_{}", index_name(key.i), index_name(key.j));
        let uri = format!("tiles/{name}.glb");
        let list: Vec<([f32; 3], &Prim)> = prims
            .iter()
            .map(|(bits, p)| (bits.map(|b| srgb_to_linear(f32::from_bits(b))), p))
            .collect();
        files.push((uri.clone(), glb(&list)));
        children.push(json!({
            "boundingVolume": { "box": [
                mid[0], mid[1], mid[2], half[0], 0.0, 0.0, 0.0, half[1], 0.0, 0.0, 0.0, half[2],
            ] },
            "geometricError": 0,
            "transform": frame.matrix(),
            "content": { "uri": uri },
        }));
    }
    if children.is_empty() {
        return Err(ExportError::NothingToExport);
    }

    let lo = lo.map(|v| v - ROOT_PAD_M);
    let hi = hi.map(|v| v + ROOT_PAD_M);
    let mid: V3 = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0);
    let half: V3 = std::array::from_fn(|k| (hi[k] - lo[k]) / 2.0);
    let diagonal = (0..3).map(|k| (2.0 * half[k]).powi(2)).sum::<f64>().sqrt();
    let tileset = json!({
        "asset": { "version": "1.1" },
        "geometricError": diagonal,
        "root": {
            "boundingVolume": { "box": [
                mid[0], mid[1], mid[2], half[0], 0.0, 0.0, 0.0, half[1], 0.0, 0.0, 0.0, half[2],
            ] },
            "geometricError": diagonal,
            "refine": "ADD",
            "children": children,
        },
    });
    let bytes = serde_json::to_vec(&tileset).map_err(crs_err)?;
    files.insert(0, ("tileset.json".to_owned(), bytes));
    Ok(files)
}

/// A binary glTF 2.0 with one mesh: a primitive per `(linear colour, triangles)`.
// ponytail: lengths are cast to u32 unchecked; ceiling = a single tile over 4 GiB
// (~170 M triangles), far beyond a kernel tile; upgrade = split the tile into several GLBs.
fn glb(prims: &[([f32; 3], &Prim)]) -> Vec<u8> {
    let mut bin: Vec<u8> = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    let mut primitives = Vec::new();
    let mut materials = Vec::new();
    for (k, (colour, p)) in prims.iter().enumerate() {
        let n = p.positions.len();
        let mut view = |bytes: Vec<u8>, target: u32| {
            views.push(json!({
                "buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len(), "target": target,
            }));
            bin.extend(bytes);
            views.len() - 1
        };
        let flat = |v: &[[f32; 3]]| -> Vec<u8> {
            v.iter().flatten().flat_map(|f| f.to_le_bytes()).collect()
        };
        let pos = view(flat(&p.positions), 34962);
        let nor = view(flat(&p.normals), 34962);
        let idx = view((0..n as u32).flat_map(u32::to_le_bytes).collect(), 34963);
        let min: Vec<f32> = (0..3)
            .map(|c| {
                p.positions
                    .iter()
                    .map(|v| v[c])
                    .fold(f32::INFINITY, f32::min)
            })
            .collect();
        let max: Vec<f32> = (0..3)
            .map(|c| {
                p.positions
                    .iter()
                    .map(|v| v[c])
                    .fold(f32::NEG_INFINITY, f32::max)
            })
            .collect();
        let base = accessors.len();
        accessors.push(json!({
            "bufferView": pos, "componentType": 5126, "count": n, "type": "VEC3",
            "min": min, "max": max,
        }));
        accessors.push(json!({
            "bufferView": nor, "componentType": 5126, "count": n, "type": "VEC3",
        }));
        accessors.push(json!({
            "bufferView": idx, "componentType": 5125, "count": n, "type": "SCALAR",
        }));
        primitives.push(json!({
            "attributes": { "POSITION": base, "NORMAL": base + 1 },
            "indices": base + 2, "material": k, "mode": 4,
        }));
        materials.push(json!({
            "pbrMetallicRoughness": {
                "baseColorFactor": [colour[0], colour[1], colour[2], 1.0],
                "metallicFactor": 0.0, "roughnessFactor": 1.0,
            },
        }));
    }
    let doc: Value = json!({
        "asset": { "version": "2.0", "generator": "WangunGIS" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0 }],
        "meshes": [{ "primitives": primitives }],
        "materials": materials,
        "accessors": accessors,
        "bufferViews": views,
        "buffers": [{ "byteLength": bin.len() }],
    });
    let mut json_chunk = doc.to_string().into_bytes();
    json_chunk.resize(json_chunk.len().next_multiple_of(4), b' ');
    bin.resize(bin.len().next_multiple_of(4), 0);
    let total = 12 + 8 + json_chunk.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend(0x4654_6C67u32.to_le_bytes());
    out.extend(2u32.to_le_bytes());
    out.extend((total as u32).to_le_bytes());
    out.extend((json_chunk.len() as u32).to_le_bytes());
    out.extend(0x4E4F_534Au32.to_le_bytes());
    out.extend(json_chunk);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(0x004E_4942u32.to_le_bytes());
    out.extend(bin);
    out
}
