//! 3D Tiles export read back: tileset structure, georeferencing, GLB content.
//! With `WANGUNGIS_LOD_OUT=<dir>` it also writes `<dir>/tiles3d-sample/` for the tile validator.

mod common;

use common::*;
use kernel::{Material, NodeId, Rgba8, Transform, Vec3};
use serde_json::Value;
use wangungis_geo::{Crs, Transformer};
use wangungis_io::{ExportError, export, export_3dtiles, geodetic_to_ecef};
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::{Project, TileKey};
use wangungis_tools::Scene;

type V3 = [f64; 3];

fn files(p: &Project) -> Vec<(String, Vec<u8>)> {
    export_3dtiles(p).unwrap()
}

fn tileset(f: &[(String, Vec<u8>)]) -> Value {
    assert_eq!(f[0].0, "tileset.json");
    serde_json::from_slice(&f[0].1).unwrap()
}

fn glb_of<'a>(f: &'a [(String, Vec<u8>)], uri: &str) -> &'a [u8] {
    &f.iter().find(|(n, _)| n == uri).expect(uri).1
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

/// Header and chunks checked; returns the JSON and the BIN chunk.
fn parse_glb(b: &[u8]) -> (Value, &[u8]) {
    assert_eq!(&b[0..4], b"glTF");
    assert_eq!(le32(b, 4), 2);
    assert_eq!(le32(b, 8) as usize, b.len());
    assert_eq!(b.len() % 4, 0);
    let jl = le32(b, 12) as usize;
    assert_eq!(&b[16..20], b"JSON");
    assert_eq!(jl % 4, 0);
    let json: Value = serde_json::from_slice(&b[20..20 + jl]).unwrap();
    let at = 20 + jl;
    let bl = le32(b, at) as usize;
    assert_eq!(&b[at + 4..at + 8], b"BIN\0");
    assert_eq!(bl % 4, 0);
    assert_eq!(at + 8 + bl, b.len());
    (json, &b[at + 8..])
}

fn floats(json: &Value, bin: &[u8], accessor: usize, comps: usize) -> Vec<Vec<f32>> {
    let a = &json["accessors"][accessor];
    let v = &json["bufferViews"][a["bufferView"].as_u64().unwrap() as usize];
    let off = v["byteOffset"].as_u64().unwrap() as usize;
    assert_eq!(off % 4, 0);
    let n = a["count"].as_u64().unwrap() as usize;
    (0..n)
        .map(|i| {
            (0..comps)
                .map(|c| f32::from_bits(le32(bin, off + (i * comps + c) * 4)))
                .collect()
        })
        .collect()
}

struct Prim {
    pos: Vec<Vec<f32>>,
    nor: Vec<Vec<f32>>,
    idx: Vec<u32>,
}

fn prims(glb: &[u8]) -> Vec<Prim> {
    let (json, bin) = parse_glb(glb);
    let mut out = Vec::new();
    for p in json["meshes"][0]["primitives"].as_array().unwrap() {
        let pa = p["attributes"]["POSITION"].as_u64().unwrap() as usize;
        let na = p["attributes"]["NORMAL"].as_u64().unwrap() as usize;
        let ia = p["indices"].as_u64().unwrap() as usize;
        let pos = floats(&json, bin, pa, 3);
        // min/max match the data.
        for c in 0..3 {
            let lo = pos.iter().map(|v| v[c]).fold(f32::INFINITY, f32::min);
            let hi = pos.iter().map(|v| v[c]).fold(f32::NEG_INFINITY, f32::max);
            let acc = &json["accessors"][pa];
            assert_eq!(acc["min"][c].as_f64().unwrap() as f32, lo);
            assert_eq!(acc["max"][c].as_f64().unwrap() as f32, hi);
        }
        let a = &json["accessors"][ia];
        assert_eq!(a["componentType"], 5125);
        let v = &json["bufferViews"][a["bufferView"].as_u64().unwrap() as usize];
        let off = v["byteOffset"].as_u64().unwrap() as usize;
        let idx: Vec<u32> = (0..a["count"].as_u64().unwrap() as usize)
            .map(|i| le32(bin, off + i * 4))
            .collect();
        assert!(idx.iter().all(|&i| (i as usize) < pos.len()));
        assert_eq!(idx.len() % 3, 0);
        out.push(Prim {
            nor: floats(&json, bin, na, 3),
            pos,
            idx,
        });
    }
    out
}

fn triangles(glb: &[u8]) -> usize {
    prims(glb).iter().map(|p| p.idx.len() / 3).sum()
}

fn obj_faces(p: &Project) -> usize {
    let obj = String::from_utf8(export(p, "obj").unwrap()).unwrap();
    obj.lines().filter(|l| l.starts_with("f ")).count()
}

fn matrix(tile: &Value) -> [f64; 16] {
    let m: Vec<f64> = tile["transform"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    m.try_into().unwrap()
}

/// glTF Y-up position to ECEF through `tile.transform`, as a client does.
fn to_ecef(m: &[f64; 16], p: &[f32]) -> V3 {
    let z_up = [f64::from(p[0]), -f64::from(p[2]), f64::from(p[1])];
    std::array::from_fn(|r| m[12 + r] + (0..3).map(|c| m[c * 4 + r] * z_up[c]).sum::<f64>())
}

fn box_of(tile: &Value) -> [f64; 12] {
    let b: Vec<f64> = tile["boundingVolume"]["box"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    b.try_into().unwrap()
}

fn corners(b: &[f64; 12]) -> Vec<V3> {
    (0..8)
        .map(|k| {
            std::array::from_fn(|r| {
                b[r] + (0..3)
                    .map(|a| if k >> a & 1 == 1 { 1.0 } else { -1.0 } * b[3 + a * 3 + r])
                    .sum::<f64>()
            })
        })
        .collect()
}

fn finite(v: &Value) -> bool {
    match v {
        Value::Number(n) => n.as_f64().is_some_and(f64::is_finite),
        Value::Array(a) => a.iter().all(finite),
        Value::Object(o) => o.values().all(finite),
        _ => true,
    }
}

fn two_tiles() -> Project {
    let mut p = project();
    add_box(
        p.tile_mut(TileKey::ORIGIN).unwrap(),
        10.0,
        20.0,
        5.0,
        4.0,
        3.0,
    );
    add_box(
        p.tile_mut(TileKey { i: 1, j: -1 }).unwrap(),
        -7.0,
        3.0,
        6.0,
        2.0,
        9.0,
    );
    add_box(
        p.tile_mut(TileKey { i: -2, j: 0 }).unwrap(),
        1.0,
        1.0,
        3.0,
        3.0,
        3.0,
    );
    p
}

#[test]
fn tileset_structure() {
    let f = files(&two_tiles());
    let t = tileset(&f);
    assert_eq!(t["asset"]["version"], "1.1");
    assert!(finite(&t));
    let kids = t["root"]["children"].as_array().unwrap();
    assert_eq!(kids.len(), 3);
    assert_eq!(f.len(), 4);
    let names: Vec<_> = f.iter().map(|(n, _)| n.as_str()).collect();
    assert!(names.contains(&"tiles/m2_0.glb") && names.contains(&"tiles/1_m1.glb"));
    assert!(names.iter().all(|n| !n.contains('\\')));
    assert!(t["root"].get("transform").is_none());
    assert_eq!(t["root"]["refine"], "ADD");
    assert_eq!(t["root"]["geometricError"], t["geometricError"]);
    let root = box_of(&t["root"]);
    assert!(t["geometricError"].as_f64().unwrap() > 1000.0);
    for k in kids {
        let uri = k["content"]["uri"].as_str().unwrap();
        assert!(names.contains(&uri), "{uri}");
        assert_eq!(k["geometricError"], 0);
        // R^T R = I and det +1.
        let m = matrix(k);
        for a in 0..3 {
            for b in 0..3 {
                let d: f64 = (0..3).map(|r| m[a * 4 + r] * m[b * 4 + r]).sum();
                assert!((d - f64::from(a == b)).abs() < 1e-12, "{a} {b} {d}");
            }
        }
        let col = |c: usize| [m[c * 4], m[c * 4 + 1], m[c * 4 + 2]];
        let n = [
            col(0)[1] * col(1)[2] - col(0)[2] * col(1)[1],
            col(0)[2] * col(1)[0] - col(0)[0] * col(1)[2],
            col(0)[0] * col(1)[1] - col(0)[1] * col(1)[0],
        ];
        let det: f64 = (0..3).map(|r| n[r] * col(2)[r]).sum();
        assert!((det - 1.0).abs() < 1e-12);
        assert_eq!([m[3], m[7], m[11], m[15]], [0.0, 0.0, 0.0, 1.0]);
        // The root box holds every child corner, in ECEF.
        let local = box_of(k);
        for c in corners(&local) {
            let e: V3 = std::array::from_fn(|r| {
                m[12 + r] + (0..3).map(|a| m[a * 4 + r] * c[a]).sum::<f64>()
            });
            for r in 0..3 {
                assert!((e[r] - root[r]).abs() <= root[3 + r * 3 + r], "axis {r}");
            }
        }
        // Box extents are positive.
        assert!(local[3] > 0.0 && local[7] > 0.0 && local[11] > 0.0);
    }
}

#[test]
fn georeference_round_trip() {
    let p = two_tiles();
    let f = files(&p);
    let t = tileset(&f);
    let crs = Crs::from_epsg(ORIGIN.epsg).unwrap();
    let to_geo = Transformer::new(&crs, &Crs::wgs84());
    // Box corners per tile, independent of the exporter.
    let boxes = [
        (TileKey::ORIGIN, 10.0, 20.0, 5.0, 4.0, 3.0),
        (TileKey { i: 1, j: -1 }, -7.0, 3.0, 6.0, 2.0, 9.0),
        (TileKey { i: -2, j: 0 }, 1.0, 1.0, 3.0, 3.0, 3.0),
    ];
    for (key, x, y, w, d, h) in boxes {
        let c = key.center();
        let mut want = Vec::new();
        for (dx, dy, dz) in [(0.0, 0.0, 0.0), (w, 0.0, 0.0), (w, d, 0.0), (0.0, d, 0.0)] {
            for z in [dz, dz + h] {
                let mut ll = [[
                    ORIGIN.origin[0] + c[0] + x + dx,
                    ORIGIN.origin[1] + c[1] + y + dy,
                ]];
                to_geo.transform(&mut ll).unwrap();
                want.push(geodetic_to_ecef(ll[0][0], ll[0][1], ORIGIN.origin[2] + z));
            }
        }
        let uri = format!(
            "tiles/{}_{}.glb",
            if key.i < 0 {
                format!("m{}", -key.i)
            } else {
                key.i.to_string()
            },
            if key.j < 0 {
                format!("m{}", -key.j)
            } else {
                key.j.to_string()
            }
        );
        let tile = t["root"]["children"]
            .as_array()
            .unwrap()
            .iter()
            .find(|k| k["content"]["uri"] == uri.as_str())
            .unwrap();
        let m = matrix(tile);
        let ps = prims(glb_of(&f, &uri));
        for v in ps.iter().flat_map(|p| &p.pos) {
            let e = to_ecef(&m, v);
            let best = want
                .iter()
                .map(|w| (0..3).map(|r| (w[r] - e[r]).powi(2)).sum::<f64>().sqrt())
                .fold(f64::INFINITY, f64::min);
            assert!(best < 1e-3, "{uri}: {best} m");
        }
        // Every corner is used.
        for w in &want {
            assert!(
                ps.iter().flat_map(|p| &p.pos).any(|v| {
                    let e = to_ecef(&m, v);
                    (0..3).map(|r| (w[r] - e[r]).powi(2)).sum::<f64>().sqrt() < 1e-3
                }),
                "{uri}: corner {w:?}"
            );
        }
    }
}

#[test]
fn ecef_anchors() {
    let a = geodetic_to_ecef(0.0, 0.0, 0.0);
    assert!((a[0] - 6_378_137.0).abs() < 1e-3 && a[1].abs() < 1e-3 && a[2].abs() < 1e-3);
    let p = geodetic_to_ecef(0.0, 90.0, 0.0);
    assert!(p[0].abs() < 1e-3 && p[1].abs() < 1e-3 && (p[2] - 6_356_752.314_245).abs() < 1e-3);
    let h = geodetic_to_ecef(90.0, 0.0, 100.0);
    assert!((h[1] - 6_378_237.0).abs() < 1e-3);
}

#[test]
fn glb_is_valid_and_outward() {
    let f = files(&two_tiles());
    for (name, bytes) in f.iter().skip(1) {
        let ps = prims(bytes);
        assert!(!ps.is_empty(), "{name}");
        let (json, _) = parse_glb(bytes);
        assert_eq!(json["asset"]["version"], "2.0");
        assert_eq!(json["asset"]["generator"], "WangunGIS");
        let mut volume = 0.0;
        for p in &ps {
            for t in p.idx.chunks(3) {
                let z_up = |i: u32| {
                    let v = &p.pos[i as usize];
                    [f64::from(v[0]), -f64::from(v[2]), f64::from(v[1])]
                };
                let (a, b, c) = (z_up(t[0]), z_up(t[1]), z_up(t[2]));
                let cr = |u: V3, v: V3| {
                    [
                        u[1] * v[2] - u[2] * v[1],
                        u[2] * v[0] - u[0] * v[2],
                        u[0] * v[1] - u[1] * v[0],
                    ]
                };
                volume += (0..3).map(|k| a[k] * cr(b, c)[k]).sum::<f64>() / 6.0;
                // The stored normal is unit length and agrees with the winding.
                let n = &p.nor[t[0] as usize];
                let len = n.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>().sqrt();
                assert!((len - 1.0).abs() < 1e-6, "{len}");
                let g = cr(
                    [b[0] - a[0], b[1] - a[1], b[2] - a[2]],
                    [c[0] - a[0], c[1] - a[1], c[2] - a[2]],
                );
                let along: f64 = (0..3)
                    .map(|k| g[k] * [f64::from(n[0]), -f64::from(n[2]), f64::from(n[1])][k])
                    .sum();
                assert!(along > 0.0);
            }
        }
        // Positive and close to the box (UTM scale, curvature: well within 2 %).
        let want = if name.contains("0.glb") && name.starts_with("tiles/m2") {
            27.0
        } else if name.starts_with("tiles/1_") {
            108.0
        } else {
            60.0
        };
        assert!(
            volume > 0.0 && (volume / want - 1.0).abs() < 0.02,
            "{name}: {volume}"
        );
    }
}

#[test]
fn hidden_geometry_stays_out() {
    let mut p = project();
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    add_box(doc, 0.0, 0.0, 2.0, 2.0, 2.0);
    let hidden = add_box(doc, 10.0, 0.0, 2.0, 2.0, 2.0);
    doc.set_node_user_hidden(hidden, true);
    let only = {
        let mut q = project();
        add_box(
            q.tile_mut(TileKey::ORIGIN).unwrap(),
            0.0,
            0.0,
            2.0,
            2.0,
            2.0,
        );
        files(&q)
    };
    let f = files(&p);
    assert_eq!(f[1].1, only[1].1);
    // A tile with only hidden geometry has no GLB and no child.
    let far = p.tile_mut(TileKey { i: 1, j: 0 }).unwrap();
    let h2 = add_box(far, 0.0, 0.0, 2.0, 2.0, 2.0);
    far.set_node_user_hidden(h2, true);
    let f = files(&p);
    assert_eq!(f.len(), 2);
    assert_eq!(tileset(&f)["root"]["children"].as_array().unwrap().len(), 1);
    // All hidden: nothing to export.
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    for n in doc.top_level_nodes() {
        doc.set_node_user_hidden(n, true);
    }
    assert!(matches!(
        export_3dtiles(&p),
        Err(ExportError::NothingToExport)
    ));
}

#[test]
fn boolean_operands_are_not_duplicated() {
    for (name, s) in boolean_scenes() {
        let f = files(s.project());
        let total: usize = f.iter().skip(1).map(|(_, b)| triangles(b)).sum();
        assert_eq!(total, obj_faces(s.project()), "{name}");
    }
}

#[test]
fn needs_a_metric_project_crs() {
    let none = Project::new(None).unwrap();
    assert!(matches!(
        export_3dtiles(&none),
        Err(ExportError::NoProjectCrs)
    ));
    let mut p = Project::new(Some(ProjectOrigin {
        epsg: 4326,
        origin: [107.0, -6.0, 0.0],
    }))
    .unwrap();
    add_box(
        p.tile_mut(TileKey::ORIGIN).unwrap(),
        0.0,
        0.0,
        2.0,
        2.0,
        2.0,
    );
    assert!(matches!(export_3dtiles(&p), Err(ExportError::Crs(_))));
}

#[test]
fn empty_project_has_nothing() {
    assert!(matches!(
        export_3dtiles(&project()),
        Err(ExportError::NothingToExport)
    ));
}

/// Writes `<dir>/tiles3d-sample/` for the 3D Tiles validator: a roofed tile and two more tiles.
#[test]
fn writes_samples_when_asked() {
    let Some(dir) = std::env::var_os("WANGUNGIS_LOD_OUT") else {
        return;
    };
    let mut s: Scene = roofed();
    let prisms = [
        building(rect(1000.0, 0.0, 20.0, 12.0), vec![], 6.0, &[]),
        building(l_outline(-1000.0), vec![], 9.0, &[]),
        building(rect(0.0, 1000.0, 15.0, 15.0), vec![], 12.0, &[]),
    ];
    let r = s.add_footprints(&prisms).unwrap();
    assert_eq!(r.added, 3, "{:?}", r.failed);
    let f = files(s.project());
    assert!(f.len() >= 5, "{}", f.len());
    let out = std::path::PathBuf::from(dir).join("tiles3d-sample");
    let _ = std::fs::remove_dir_all(&out);
    for (name, bytes) in f {
        let path = out.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
}

/// Signed volume of every triangle in a GLB, read back in Z-up.
fn signed_volume(glb: &[u8]) -> f64 {
    let mut volume = 0.0;
    for p in prims(glb) {
        for t in p.idx.chunks(3) {
            let v = |i: u32| {
                let q = &p.pos[i as usize];
                [f64::from(q[0]), -f64::from(q[2]), f64::from(q[1])]
            };
            let (a, b, c) = (v(t[0]), v(t[1]), v(t[2]));
            let bc = [
                b[1] * c[2] - b[2] * c[1],
                b[2] * c[0] - b[0] * c[2],
                b[0] * c[1] - b[1] * c[0],
            ];
            volume += (0..3).map(|k| a[k] * bc[k]).sum::<f64>() / 6.0;
        }
    }
    volume
}

#[test]
fn a_mirrored_instance_stays_outward() {
    let mut p = project();
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    let c = add_box(doc, 100.0, 0.0, 2.0, 2.0, 2.0);
    let (def, _, _) = doc.make_component(&[c]).unwrap();
    doc.place_instance(def, Transform::scale(Vec3::new(-1.0, 1.0, 1.0)))
        .unwrap();
    let f = files(&p);
    let (_, glb) = f.iter().find(|(n, _)| n.ends_with(".glb")).unwrap();
    // The component and its mirror: two 8 m³ boxes, both outward.
    let v = signed_volume(glb);
    assert!((v / 16.0 - 1.0).abs() < 0.02, "{v}");
}

/// Paint on a face reaches the file: a red face among default ones, in linear colour, in one
/// primitive however many colours there are.
#[test]
fn painted_faces_keep_their_colour() {
    let mut p = project();
    let doc = p.tile_mut(TileKey::ORIGIN).unwrap();
    let NodeId::Object(o) = add_box(doc, 0.0, 0.0, 4.0, 4.0, 4.0) else {
        unreachable!()
    };
    let red = doc.add_material(Material::solid("red", Rgba8::rgb(255, 0, 0)));
    let dark = doc.add_material(Material::solid("dark", Rgba8::rgb(128, 128, 128)));
    let faces: Vec<_> = doc.object(o).unwrap().faces().keys().collect();
    doc.paint_face(o, faces[0], Some(red)).unwrap();
    doc.paint_face(o, faces[1], Some(dark)).unwrap();
    let f = files(&p);
    let (json, bin) = parse_glb(glb_of(&f, "tiles/0_0.glb"));
    let prims = json["meshes"][0]["primitives"].as_array().unwrap();
    assert_eq!(prims.len(), 1);
    let a = &json["accessors"][prims[0]["attributes"]["COLOR_0"].as_u64().unwrap() as usize];
    assert_eq!(
        (&a["componentType"], &a["type"]),
        (&5123.into(), &"VEC4".into())
    );
    assert_eq!((&a["normalized"], &a["count"]), (&true.into(), &36.into()));
    let view = &json["bufferViews"][a["bufferView"].as_u64().unwrap() as usize];
    let at = view["byteOffset"].as_u64().unwrap() as usize;
    let colours: Vec<[u16; 4]> = bin[at..at + 36 * 8]
        .chunks_exact(8)
        .map(|c| std::array::from_fn(|k| u16::from_le_bytes([c[2 * k], c[2 * k + 1]])))
        .collect();
    let count = |want: [u16; 4]| colours.iter().filter(|c| **c == want).count();
    assert_eq!(count([65535, 0, 0, 65535]), 6, "{colours:?}");
    // sRGB 128 is 0.2159 in linear light.
    assert_eq!(count([14146, 14146, 14146, 65535]), 6, "{colours:?}");
}
