//! The checker against the fixtures `scripts/validate_lod.py` runs the real val3dity on:
//! valid ones are clean, `invalid/<code>-*` reports that code.

use std::path::PathBuf;

use serde_json::Value;
use wangungis_io::check;

fn dir(sub: &str) -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/lod");
    let mut files: Vec<PathBuf> = std::fs::read_dir(root.join(sub))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(".city.json"))
        .collect();
    files.sort();
    files
}

/// Every Solid shell of the file: faces of rings of grid vertices, and the scale.
type Shell = Vec<Vec<Vec<[i64; 3]>>>;

fn solids(path: &PathBuf) -> (Vec<Shell>, f64) {
    let v: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let scale = v["transform"]["scale"][0].as_f64().unwrap();
    let verts: Vec<[i64; 3]> = serde_json::from_value(v["vertices"].clone()).unwrap();
    let mut out = Vec::new();
    for o in v["CityObjects"].as_object().unwrap().values() {
        for g in o["geometry"].as_array().unwrap() {
            assert_eq!(g["type"], "Solid", "{path:?}");
            for shell in g["boundaries"].as_array().unwrap() {
                let faces: Vec<Vec<Vec<usize>>> = serde_json::from_value(shell.clone()).unwrap();
                out.push(
                    faces
                        .iter()
                        .map(|f| {
                            f.iter()
                                .map(|r| r.iter().map(|&i| verts[i]).collect())
                                .collect()
                        })
                        .collect(),
                );
            }
        }
    }
    (out, scale)
}

#[test]
fn valid_fixtures_are_clean() {
    let files = dir("valid");
    assert!(!files.is_empty());
    for path in files {
        let (shells, scale) = solids(&path);
        assert!(!shells.is_empty(), "{path:?}");
        for shell in shells {
            assert_eq!(check(&shell, scale), Ok(vec![]), "{path:?}");
        }
    }
}

#[test]
fn invalid_fixtures_report_their_code() {
    let files = dir("invalid");
    assert!(files.len() >= 11);
    for path in files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let code: u16 = name.split('-').next().unwrap().parse().unwrap();
        let (shells, scale) = solids(&path);
        let found: Vec<u16> = shells
            .iter()
            .flat_map(|s| check(s, scale).unwrap())
            .map(|i| i.code)
            .collect();
        assert!(found.contains(&code), "{name}: {found:?}");
    }
}
