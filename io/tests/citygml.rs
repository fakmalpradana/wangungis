//! CityGML 2.0 export read back with an XML parser, and against the CityJSON export of
//! the same project: same objects, lod, faces, semantics, attributes and coordinates.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::*;
use kernel::AttrValue;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use serde_json::Value;
use wangungis_geo::Crs;
use wangungis_io::{
    ExportError, FORMATS, export, export_citygml, export_citygml_report, export_cityjson,
    export_cityjson_report,
};
use wangungis_scene::project::{Project, TileKey};
use wangungis_tools::{Prism, Scene};

/// A parsed element: names as written (`gml:Polygon`), text with references resolved.
#[derive(Default, Debug)]
struct El {
    name: String,
    attrs: Vec<(String, String)>,
    kids: Vec<El>,
    text: String,
}

impl El {
    fn attr(&self, k: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
    }

    fn kids(&self, name: &str) -> Vec<&El> {
        self.kids.iter().filter(|k| k.name == name).collect()
    }

    fn first(&self, name: &str) -> &El {
        self.kids
            .iter()
            .find(|k| k.name == name)
            .unwrap_or_else(|| panic!("no <{name}> in <{}>", self.name))
    }

    fn all<'a>(&'a self, name: &str, out: &mut Vec<&'a El>) {
        for k in &self.kids {
            if k.name == name {
                out.push(k);
            }
            k.all(name, out);
        }
    }

    fn descendants(&self, name: &str) -> Vec<&El> {
        let mut out = Vec::new();
        self.all(name, &mut out);
        out
    }
}

fn start(e: &BytesStart) -> El {
    El {
        name: String::from_utf8(e.name().as_ref().to_vec()).unwrap(),
        attrs: e
            .attributes()
            .map(|a| {
                let a = a.unwrap();
                (
                    String::from_utf8(a.key.as_ref().to_vec()).unwrap(),
                    a.normalized_value(XmlVersion::Implicit1_0)
                        .unwrap()
                        .into_owned(),
                )
            })
            .collect(),
        ..El::default()
    }
}

/// The root element; panics unless the bytes are well-formed (matching tags, no
/// repeated attributes, valid references) and carry no character XML 1.0 forbids.
fn parse(bytes: &[u8]) -> El {
    let text = std::str::from_utf8(bytes).unwrap();
    assert!(
        text.chars()
            .all(|c| c >= ' ' || matches!(c, '\t' | '\n' | '\r')),
        "control character in the file"
    );
    assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
    let mut reader = Reader::from_str(text);
    let mut stack = vec![El::default()];
    loop {
        match reader.read_event().unwrap() {
            Event::Start(e) => stack.push(start(&e)),
            Event::Empty(e) => {
                let el = start(&e);
                stack.last_mut().unwrap().kids.push(el);
            }
            Event::End(_) => {
                let el = stack.pop().unwrap();
                stack.last_mut().unwrap().kids.push(el);
            }
            Event::Text(t) => stack
                .last_mut()
                .unwrap()
                .text
                .push_str(&t.decode().unwrap()),
            Event::GeneralRef(r) => {
                let s = match r.resolve_char_ref().unwrap() {
                    Some(c) => c.to_string(),
                    None => match &*r.decode().unwrap() {
                        "amp" => "&".to_owned(),
                        "lt" => "<".to_owned(),
                        "gt" => ">".to_owned(),
                        "quot" => "\"".to_owned(),
                        "apos" => "'".to_owned(),
                        other => panic!("entity {other}"),
                    },
                };
                stack.last_mut().unwrap().text.push_str(&s);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    assert_eq!(stack.len(), 1, "unclosed element");
    let mut root = stack.pop().unwrap();
    assert_eq!(root.kids.len(), 1);
    root.kids.pop().unwrap()
}

/// A polygon's rings, exterior first.
type Face = Vec<Vec<[f64; 3]>>;

fn is_ncname(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn tokens(poslist: &El) -> Vec<&str> {
    poslist.text.split_whitespace().collect()
}

/// Rings of a `gml:Polygon`, exterior first, as the file lists them (closed).
fn rings_of(poly: &El) -> Vec<Vec<[f64; 3]>> {
    poly.kids
        .iter()
        .map(|side| {
            assert!(matches!(
                side.name.as_str(),
                "gml:exterior" | "gml:interior"
            ));
            let pl = side.first("gml:LinearRing").first("gml:posList");
            assert_eq!(pl.attr("srsDimension"), Some("3"));
            let t = tokens(pl);
            assert_eq!(t.len() % 3, 0);
            t.chunks(3)
                .map(|c| [0, 1, 2].map(|k| c[k].parse::<f64>().unwrap()))
                .collect()
        })
        .collect()
}

fn members(root: &El) -> Vec<&El> {
    root.kids("core:cityObjectMember")
        .into_iter()
        .map(|m| {
            assert_eq!(m.kids.len(), 1);
            &m.kids[0]
        })
        .collect()
}

/// The id of the CityJSON object a GML object stands for: its `gml:name`, else its `gml:id`.
fn key(o: &El) -> String {
    o.kids("gml:name")
        .first()
        .map_or_else(|| o.attr("gml:id").unwrap().to_owned(), |n| n.text.clone())
}

fn real(cj: &Value, v: usize) -> [f64; 3] {
    let t = |k: usize| cj["transform"]["translate"][k].as_f64().unwrap();
    let s = |k: usize| cj["transform"]["scale"][k].as_f64().unwrap();
    let p = &cj["vertices"][v];
    [0, 1, 2].map(|k| t(k) + p[k].as_i64().unwrap() as f64 * s(k))
}

fn assert_near(got: [f64; 3], want: [f64; 3]) {
    for k in 0..3 {
        assert!((got[k] - want[k]).abs() <= 1e-6, "{got:?} vs {want:?}");
    }
}

/// Faces of a GML object, in the order of its solid, with the boundary surface each sits in
/// (LOD 2 and 3 buildings; `None` elsewhere).
fn gml_faces(o: &El, lod: &str) -> Vec<(Face, Option<String>)> {
    if o.name == "bldg:Building" && (lod == "2" || lod == "3") {
        let multi = format!("bldg:lod{lod}MultiSurface");
        let mut by_id = BTreeMap::new();
        for b in o.kids("bldg:boundedBy") {
            assert_eq!(b.kids.len(), 1);
            let surface = &b.kids[0];
            // The surface itself, and at LOD 3 each of its openings.
            let openings = surface.kids("bldg:opening");
            assert_eq!(
                surface.kids.len(),
                surface.kids(&multi).len() + openings.len()
            );
            for part in std::iter::once(surface).chain(openings.iter().map(|o| &o.kids[0])) {
                for m in part.kids(&multi) {
                    for p in m.descendants("gml:Polygon") {
                        let id = p.attr("gml:id").unwrap();
                        assert!(by_id.insert(id, (p, part.name.clone())).is_none());
                    }
                }
            }
        }
        let solid = o.first(&format!("bldg:lod{lod}Solid"));
        let refs = solid.descendants("gml:surfaceMember");
        let distinct: BTreeSet<_> = refs.iter().map(|m| m.attr("xlink:href")).collect();
        assert_eq!(distinct.len(), refs.len(), "no polygon twice");
        assert_eq!(refs.len(), by_id.len(), "every polygon is referenced once");
        refs.iter()
            .map(|m| {
                let id = m.attr("xlink:href").unwrap().strip_prefix('#').unwrap();
                let (p, s) = &by_id[id];
                (rings_of(p), Some(s.clone()))
            })
            .collect()
    } else {
        let solid = match (o.name.as_str(), lod) {
            ("bldg:Building", _) => o.first("bldg:lod1Solid"),
            (_, "2") => o.first("gen:lod2Geometry"),
            _ => o.first("gen:lod1Geometry"),
        };
        solid
            .descendants("gml:Polygon")
            .into_iter()
            .map(|p| (rings_of(p), None))
            .collect()
    }
}

fn kind_names(cj_object: &Value) -> Option<Vec<String>> {
    let sem = &cj_object["geometry"][0]["semantics"];
    let names: Vec<&str> = sem["surfaces"]
        .as_array()?
        .iter()
        .map(|s| s["type"].as_str().unwrap())
        .collect();
    Some(
        sem["values"][0]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| format!("bldg:{}", names[i.as_u64().unwrap() as usize]))
            .collect(),
    )
}

fn assert_attribute(gml: &El, name: &str, v: &Value) {
    let found: Vec<&El> = gml
        .kids
        .iter()
        .filter(|k| k.name.starts_with("gen:") && k.attr("name") == Some(name))
        .collect();
    if v.is_null() {
        assert!(found.is_empty(), "{name}: null is left out");
        return;
    }
    assert_eq!(found.len(), 1, "attribute {name}");
    let (tag, value) = (&found[0].name, &found[0].first("gen:value").text);
    match v {
        Value::Bool(b) => assert_eq!(
            (tag.as_str(), value.as_str()),
            ("gen:stringAttribute", b.to_string().as_str())
        ),
        Value::Number(n) if n.is_f64() => {
            assert_eq!(tag, "gen:doubleAttribute");
            assert_eq!(value.parse::<f64>().unwrap(), n.as_f64().unwrap());
        }
        Value::Number(n) => {
            assert_eq!(tag, "gen:intAttribute");
            assert_eq!(value.parse::<i64>().unwrap(), n.as_i64().unwrap());
        }
        Value::String(s) => assert_eq!((tag.as_str(), value), ("gen:stringAttribute", s)),
        other => assert_eq!(
            (tag.as_str(), value.as_str()),
            ("gen:stringAttribute", other.to_string().as_str())
        ),
    }
}

/// One project, both exports: the same content.
fn assert_parity(name: &str, p: &Project, target: Option<&Crs>) {
    let (cj_bytes, cj_report) = export_cityjson_report(p, target).unwrap();
    let (gml_bytes, gml_report) = export_citygml_report(p, target).unwrap();
    assert_eq!(cj_report, gml_report, "{name}");
    let cj: Value = serde_json::from_slice(&cj_bytes).unwrap();
    let root = parse(&gml_bytes);
    let objects = members(&root);
    let cj_objects = cj["CityObjects"].as_object().unwrap();
    assert_eq!(objects.len(), cj_objects.len(), "{name}");
    let by_key: BTreeMap<String, &El> = objects.iter().map(|o| (key(o), *o)).collect();
    assert_eq!(by_key.len(), objects.len(), "{name}: keys are distinct");
    for (id, co) in cj_objects {
        let o = by_key[id];
        let building = co["type"] == "Building";
        assert_eq!(
            o.name,
            if building {
                "bldg:Building"
            } else {
                "gen:GenericCityObject"
            }
        );
        let lod = co["geometry"][0]["lod"].as_str().unwrap();
        let faces = gml_faces(o, lod);
        let cj_faces = co["geometry"][0]["boundaries"][0].as_array().unwrap();
        assert_eq!(faces.len(), cj_faces.len(), "{name}/{id}");
        let kinds = kind_names(co);
        for (n, (face, cf)) in faces.iter().zip(cj_faces).enumerate() {
            let cf = cf.as_array().unwrap();
            assert_eq!(face.0.len(), cf.len(), "{name}/{id} face {n}: rings");
            for (ring, cr) in face.0.iter().zip(cf) {
                let cr = cr.as_array().unwrap();
                assert_eq!(ring.len(), cr.len() + 1, "closed ring");
                assert_eq!(ring.first(), ring.last());
                for (g, c) in ring.iter().zip(cr) {
                    assert_near(*g, real(&cj, c.as_u64().unwrap() as usize));
                }
            }
            if let (Some(s), Some(k)) = (&face.1, &kinds) {
                assert_eq!(s, &k[n], "{name}/{id} face {n}: surface kind");
            }
        }
        // Attributes: CityJSON's, with the two building ones in their own elements.
        for (k, v) in co
            .get("attributes")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            match (k.as_str(), building) {
                ("roofType", true) => {
                    assert_eq!(o.first("bldg:roofType").text, v.as_str().unwrap())
                }
                ("measuredHeight", true) => {
                    let h = o.first("bldg:measuredHeight");
                    assert_eq!(h.attr("uom"), Some("m"));
                    assert_eq!(h.text.parse::<f64>().unwrap(), v.as_f64().unwrap());
                }
                _ => assert_attribute(o, k, v),
            }
        }
    }
}

#[test]
fn every_sample_reads_back_like_its_cityjson_twin() {
    for (name, s, target) in samples() {
        assert_parity(name, s.project(), target.as_ref());
    }
}

#[test]
fn the_file_is_deterministic_and_a_format() {
    assert!(FORMATS.contains(&"gml"));
    for (name, s, target) in samples() {
        let p = s.project();
        let a = export_citygml(p, target.as_ref()).unwrap();
        assert_eq!(a, export_citygml(p, target.as_ref()).unwrap(), "{name}");
        if target.is_none() {
            assert_eq!(a, export(p, "GML").unwrap(), "{name}");
        }
    }
}

#[test]
fn the_envelope_names_the_crs_and_holds_every_position() {
    for (name, s, target) in samples() {
        let root = parse(&export_citygml(s.project(), target.as_ref()).unwrap());
        for (k, v) in [
            ("xmlns:core", "http://www.opengis.net/citygml/2.0"),
            ("xmlns:bldg", "http://www.opengis.net/citygml/building/2.0"),
            ("xmlns:gen", "http://www.opengis.net/citygml/generics/2.0"),
            ("xmlns:gml", "http://www.opengis.net/gml"),
            ("xmlns:xlink", "http://www.w3.org/1999/xlink"),
        ] {
            assert_eq!(root.attr(k), Some(v), "{name}");
        }
        assert_eq!(root.name, "core:CityModel");
        let schemas = root.attr("xsi:schemaLocation").unwrap();
        assert_eq!(
            schemas.split_whitespace().collect::<Vec<_>>(),
            [
                "http://www.opengis.net/citygml/2.0",
                "http://schemas.opengis.net/citygml/2.0/cityGMLBase.xsd",
                "http://www.opengis.net/citygml/building/2.0",
                "http://schemas.opengis.net/citygml/building/2.0/building.xsd",
                "http://www.opengis.net/citygml/generics/2.0",
                "http://schemas.opengis.net/citygml/generics/2.0/generics.xsd",
            ]
        );
        assert_eq!(root.kids[0].name, "gml:boundedBy", "{name}: first child");
        let env = root.kids[0].first("gml:Envelope");
        let code = if target.is_some() { 32748 } else { 32749 };
        assert_eq!(
            env.attr("srsName"),
            Some(format!("urn:ogc:def:crs:EPSG::{code}").as_str())
        );
        assert_eq!(env.attr("srsDimension"), Some("3"));
        let corner = |n: &str| -> Vec<f64> {
            tokens(env.first(n))
                .iter()
                .map(|t| t.parse().unwrap())
                .collect()
        };
        let (lo, hi) = (corner("gml:lowerCorner"), corner("gml:upperCorner"));
        assert_eq!((lo.len(), hi.len()), (3, 3));
        let mut polys = Vec::new();
        root.all("gml:posList", &mut polys);
        for pl in polys {
            for c in tokens(pl).chunks(3) {
                for k in 0..3 {
                    let x: f64 = c[k].parse().unwrap();
                    assert!(lo[k] <= x && x <= hi[k], "{name}: {x} outside the envelope");
                }
            }
        }
    }
}

#[test]
fn ids_are_unique_ncnames_and_every_reference_resolves() {
    for (name, s, target) in samples() {
        let root = parse(&export_citygml(s.project(), target.as_ref()).unwrap());
        let mut all = Vec::new();
        collect_all(&root, &mut all);
        let mut ids = BTreeSet::new();
        for e in &all {
            if let Some(id) = e.attr("gml:id") {
                assert!(is_ncname(id), "{name}: {id}");
                assert!(ids.insert(id), "{name}: repeated id {id}");
            }
        }
        for e in &all {
            if let Some(h) = e.attr("xlink:href") {
                assert!(ids.contains(h.strip_prefix('#').unwrap()), "{name}: {h}");
            }
            if e.name == "gml:posList" {
                let t = tokens(e);
                assert!(
                    t.len() >= 12 && t.len().is_multiple_of(3),
                    "{name}: ring too short"
                );
                assert_eq!(t[..3], t[t.len() - 3..], "{name}: ring not closed");
                // Plain decimals, no float noise.
                for x in t {
                    assert!(!x.contains(['e', 'E']), "{x}");
                    assert!(x.split_once('.').is_none_or(|(_, d)| d.len() <= 6), "{x}");
                }
            }
        }
    }
}

fn collect_all<'a>(e: &'a El, out: &mut Vec<&'a El>) {
    out.push(e);
    for k in &e.kids {
        collect_all(k, out);
    }
}

#[test]
fn coordinates_on_the_grid_print_as_millimetres() {
    let s = Scene::new(cube());
    let gml = String::from_utf8(export_citygml(s.project(), None).unwrap()).unwrap();
    // Origin x 430000.123, box from x = 1: no 430001.12299999997.
    assert!(gml.contains("430001.123 "), "{gml}");
    assert!(gml.contains("<gml:lowerCorner>430001.123 9150002.456 12</gml:lowerCorner>"));
}

fn rank(name: &str) -> usize {
    match name {
        "gml:name" => 0,
        n if n.starts_with("gen:") && n.ends_with("Attribute") => 1,
        "bldg:roofType" => 2,
        "bldg:measuredHeight" => 3,
        "bldg:lod1Solid" => 4,
        "bldg:lod2Solid" => 5,
        "bldg:boundedBy" => 6,
        other => panic!("unexpected <{other}>"),
    }
}

fn building_el<'a>(root: &'a El, id: &str) -> &'a El {
    members(root)
        .into_iter()
        .find(|o| key(o) == id)
        .unwrap_or_else(|| panic!("{id}"))
}

fn export_of(name: &str) -> El {
    let (_, s, t) = samples().into_iter().find(|s| s.0 == name).unwrap();
    parse(&export_citygml(s.project(), t.as_ref()).unwrap())
}

#[test]
fn elements_follow_the_schema_sequence() {
    // LOD 1: name (sanitized id), attributes, measuredHeight, lod1Solid.
    let root = export_of("attributes");
    let b = building_el(&root, "b 7/<&>");
    let names: Vec<usize> = b.kids.iter().map(|k| rank(&k.name)).collect();
    assert!(names.windows(2).all(|w| w[0] <= w[1]), "{names:?}");
    assert_eq!(names.first(), Some(&0));
    assert_eq!(names.last(), Some(&4));
    assert!(b.kids("bldg:boundedBy").is_empty(), "LOD 1 has no surfaces");
    assert!(names.contains(&3) && names.contains(&1));

    // LOD 2: roofType, measuredHeight, lod2Solid, then one boundedBy per kind.
    let root = export_of("roofs");
    let b = building_el(&root, "l-hip");
    let names: Vec<usize> = b.kids.iter().map(|k| rank(&k.name)).collect();
    assert!(names.windows(2).all(|w| w[0] <= w[1]), "{names:?}");
    assert_eq!(b.kids[0].name, "bldg:roofType");
    assert_eq!(b.kids[0].text, "1040");
    assert_eq!(b.kids[1].name, "bldg:measuredHeight");
    assert_eq!(b.kids[2].name, "bldg:lod2Solid");
    let surfaces: Vec<&str> = b
        .kids("bldg:boundedBy")
        .iter()
        .map(|k| k.kids[0].name.as_str())
        .collect();
    assert_eq!(
        surfaces,
        ["bldg:GroundSurface", "bldg:RoofSurface", "bldg:WallSurface"]
    );
    for surface in b.kids("bldg:boundedBy") {
        let s = &surface.kids[0];
        assert!(is_ncname(s.attr("gml:id").unwrap()));
        assert_eq!(s.kids.len(), 1);
        assert_eq!(s.kids[0].name, "bldg:lod2MultiSurface");
        assert_eq!(s.kids[0].kids[0].name, "gml:MultiSurface");
    }
    // An eave overhang adds the soffit as an outer ceiling, in schema order
    // (ground, outer ceiling, roof, wall).
    let o = building_el(&root, "gable-overhang");
    let surfaces: Vec<&str> = o
        .kids("bldg:boundedBy")
        .iter()
        .map(|k| k.kids[0].name.as_str())
        .collect();
    assert_eq!(
        surfaces,
        [
            "bldg:GroundSurface",
            "bldg:OuterCeilingSurface",
            "bldg:RoofSurface",
            "bldg:WallSurface"
        ]
    );
    // The solid is a composite surface of references only.
    let solid = b.first("bldg:lod2Solid");
    assert_eq!(solid.kids[0].name, "gml:Solid");
    assert_eq!(solid.kids[0].kids[0].name, "gml:exterior");
    assert_eq!(solid.kids[0].kids[0].kids[0].name, "gml:CompositeSurface");
    assert!(solid.descendants("gml:Polygon").is_empty());

    // A generic object: attributes, then its solid.
    let root = export_of("attributes");
    let g = members(&root)
        .into_iter()
        .find(|o| o.name == "gen:GenericCityObject")
        .unwrap();
    assert_eq!(g.kids[0].name, "gen:stringAttribute");
    assert_eq!(g.kids[1].name, "gen:lod1Geometry");
}

#[test]
fn a_hole_is_an_interior_ring() {
    let root = export_of("courtyard");
    let b = &members(&root)[0];
    let holed: Vec<&El> = b
        .descendants("gml:Polygon")
        .into_iter()
        .filter(|p| !p.kids("gml:interior").is_empty())
        .collect();
    assert_eq!(holed.len(), 2, "ground and roof");
    for p in holed {
        assert_eq!(p.kids[0].name, "gml:exterior");
        assert_eq!(p.kids.len(), 2);
    }
}

#[test]
fn ids_are_sanitized_and_kept_in_gml_name() {
    let root = export_of("attributes");
    let ids: BTreeMap<String, String> = members(&root)
        .into_iter()
        .map(|o| (key(o), o.attr("gml:id").unwrap().to_owned()))
        .collect();
    assert_eq!(ids["b 7/<&>"], "b_7____");
    assert_eq!(ids["7up"], "ID_7up");
    // The id that was already b_7____ is the one that has to give way.
    assert_eq!(ids["b_7____"], "b_7____-2");
    for (original, id) in &ids {
        let named = building_el(&root, original).kids("gml:name").len();
        assert_eq!(named, usize::from(original != id), "{original}");
    }
    // An id that needs nothing has no name element.
    let root = export_of("roofs");
    assert!(building_el(&root, "flat").kids("gml:name").is_empty());
}

#[test]
fn text_is_escaped_and_illegal_characters_are_dropped() {
    let mut s = Scene::new(project());
    let p = Prism {
        attrs: vec![
            ("lod".to_owned(), AttrValue::Int(1)),
            ("class".to_owned(), AttrValue::Text("Building".into())),
            ("height_m".to_owned(), AttrValue::Float(3.0)),
            ("id".to_owned(), AttrValue::Text("x\u{1}y<&\"'\u{c}".into())),
            (
                "attr.n<&>\"".to_owned(),
                AttrValue::Text("a\u{7}b\tc\nd\re<![CDATA[ ]]>&amp;".into()),
            ),
        ],
        ..building(rect(0.0, 0.0, 4.0, 4.0), vec![], 3.0, &[])
    };
    assert_eq!(s.add_footprints(&[p]).unwrap().added, 1);
    let bytes = export_citygml(s.project(), None).unwrap();
    // `parse` refuses a file with a control character.
    let root = parse(&bytes);
    let b = members(&root)[0];
    assert_eq!(b.attr("gml:id"), Some("x_y_____"));
    assert_eq!(key(b), "xy<&\"'");
    let a = b.first("gen:stringAttribute");
    assert_eq!(a.attr("name"), Some("n<&>\""));
    assert_eq!(a.first("gen:value").text, "ab\tc\nd\re<![CDATA[ ]]>&amp;");
}

#[test]
fn nothing_to_write_and_bad_targets_fail_like_cityjson() {
    let empty = project();
    assert!(matches!(
        export_citygml(&empty, None),
        Err(ExportError::NothingToExport)
    ));
    let mut bare = Project::new(None).unwrap();
    add_box(
        bare.tile_mut(TileKey::ORIGIN).unwrap(),
        0.0,
        0.0,
        2.0,
        2.0,
        2.0,
    );
    let utm = Crs::from_epsg(32748).unwrap();
    assert!(matches!(
        export_citygml(&bare, Some(&utm)),
        Err(ExportError::NoProjectCrs)
    ));
    let mut p = project();
    add_box(
        p.tile_mut(TileKey::ORIGIN).unwrap(),
        0.0,
        0.0,
        2.0,
        2.0,
        2.0,
    );
    let degrees = Crs::from_epsg(4326).unwrap();
    assert!(matches!(
        export_citygml(&p, Some(&degrees)),
        Err(ExportError::Crs(_))
    ));
    assert!(export_cityjson(&p, Some(&degrees)).is_err());
}

#[test]
fn without_a_project_crs_the_envelope_has_no_srs_name() {
    let mut bare = Project::new(None).unwrap();
    add_box(
        bare.tile_mut(TileKey::ORIGIN).unwrap(),
        0.0,
        0.0,
        2.0,
        2.0,
        2.0,
    );
    let root = parse(&export_citygml(&bare, None).unwrap());
    let env = root.kids[0].first("gml:Envelope");
    assert_eq!(env.attr("srsName"), None);
    assert_eq!(env.attr("srsDimension"), Some("3"));
    assert_parity("bare", &bare, None);
}

#[test]
fn the_envelope_is_the_box_of_the_printed_positions() {
    for (name, s, target) in samples() {
        let root = parse(&export_citygml(s.project(), target.as_ref()).unwrap());
        let env = root.kids[0].first("gml:Envelope");
        let corner = |n: &str| -> Vec<f64> {
            tokens(env.first(n))
                .iter()
                .map(|t| t.parse().unwrap())
                .collect()
        };
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        let mut lists = Vec::new();
        root.all("gml:posList", &mut lists);
        for pl in lists {
            for c in tokens(pl).chunks(3) {
                for k in 0..3 {
                    let x: f64 = c[k].parse().unwrap();
                    lo[k] = lo[k].min(x);
                    hi[k] = hi[k].max(x);
                }
            }
        }
        assert_eq!(corner("gml:lowerCorner"), lo, "{name}");
        assert_eq!(corner("gml:upperCorner"), hi, "{name}");
    }
}

/// Ids of later objects that equal ids derived from an earlier (or later) roofed building.
#[test]
fn an_object_id_equal_to_a_derived_id_still_gives_unique_ids() {
    for roofed_first in [true, false] {
        let mut s = Scene::new(project());
        let id = |n: &str| [("id", AttrValue::Text(n.into()))];
        let mut prisms = vec![
            building(rect(0.0, 0.0, 10.0, 6.0), vec![], 4.0, &id("x")),
            building(rect(20.0, 0.0, 6.0, 6.0), vec![], 3.0, &id("x_p1")),
            building(rect(40.0, 0.0, 6.0, 6.0), vec![], 3.0, &id("x_RoofSurface")),
            building(rect(60.0, 0.0, 6.0, 6.0), vec![], 3.0, &id("x_p1-2")),
        ];
        if !roofed_first {
            prisms.rotate_left(1);
        }
        assert_eq!(s.add_footprints(&prisms).unwrap().added, 4);
        let tile = TileKey::ORIGIN;
        let ids = s.project().tiles[&tile].visible_object_ids();
        let pick = if roofed_first { ids[0] } else { ids[3] };
        s.apply_roof(tile, pick, wangungis_tools::RoofKind::Hip, 2.5, 0.0)
            .unwrap();
        assert_parity("clash", s.project(), None);
        let root = parse(&export_citygml(s.project(), None).unwrap());
        let mut all = Vec::new();
        collect_all(&root, &mut all);
        let ids: Vec<&str> = all.iter().filter_map(|e| e.attr("gml:id")).collect();
        assert_eq!(ids.len(), ids.iter().collect::<BTreeSet<_>>().len());
        assert!(ids.iter().all(|i| is_ncname(i)));
        let objects: BTreeSet<String> = members(&root).into_iter().map(key).collect();
        assert_eq!(
            objects,
            ["x", "x_p1", "x_RoofSurface", "x_p1-2"]
                .map(String::from)
                .into_iter()
                .collect()
        );
    }
}

#[test]
fn lod3_order_and_openings() {
    let (_, s, _) = samples().into_iter().find(|s| s.0 == "lod3-house").unwrap();
    // Coordinates, kinds and references: the same as the CityJSON twin.
    assert_parity("lod3-house", s.project(), None);
    let root = export_of("lod3-house");
    let b = members(&root)[0];
    assert_eq!(b.name, "bldg:Building");
    let names: Vec<&str> = b.kids.iter().map(|k| k.name.as_str()).collect();
    // The opposite of LOD 2: the surfaces first, then the solid.
    assert_eq!(
        names,
        [
            "bldg:boundedBy",
            "bldg:boundedBy",
            "bldg:boundedBy",
            "bldg:lod3Solid"
        ]
    );
    let wall = &b.kids[2].kids[0];
    assert_eq!(wall.name, "bldg:WallSurface");
    let parts: Vec<&str> = wall.kids.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(parts[0], "bldg:lod3MultiSurface");
    assert_eq!(parts[1..], ["bldg:opening"; 5]);
    let mut openings = Vec::new();
    for o in wall.kids("bldg:opening") {
        assert_eq!(o.kids.len(), 1);
        let part = &o.kids[0];
        assert!(is_ncname(part.attr("gml:id").unwrap()));
        assert_eq!(part.kids.len(), 1);
        assert_eq!(part.kids[0].name, "bldg:lod3MultiSurface");
        assert_eq!(part.kids[0].descendants("gml:Polygon").len(), 1);
        openings.push(part.name.as_str());
    }
    openings.sort_unstable();
    assert_eq!(openings[0], "bldg:Door");
    assert_eq!(openings[1..], ["bldg:Window"; 4]);
}

fn gml(s: &Scene) -> El {
    parse(&export_citygml(s.project(), None).unwrap())
}

fn names(e: &El) -> Vec<&str> {
    e.kids.iter().map(|k| k.name.as_str()).collect()
}

#[test]
fn a_building_with_levels_and_installations() {
    let House { mut s, group } = lod_house();
    // The file does not depend on the level shown.
    s.show_lod(TileKey::ORIGIN, kernel::NodeId::Group(group), 1)
        .unwrap();
    let json: Value = serde_json::from_slice(&export_cityjson(s.project(), None).unwrap()).unwrap();
    let root = gml(&s);
    let all = members(&root);
    assert_eq!(all.len(), 1, "installations sit inside their building");
    let b = all[0];
    assert_eq!(b.name, "bldg:Building");
    // AbstractBuildingType: lod1Solid, lod2Solid, outerBuildingInstallation,
    // boundedBy, lod3Solid.
    assert_eq!(
        names(b),
        [
            "gen:stringAttribute",
            "bldg:roofType",
            "bldg:measuredHeight",
            "bldg:lod1Solid",
            "bldg:lod2Solid",
            "bldg:outerBuildingInstallation",
            "bldg:outerBuildingInstallation",
            "bldg:boundedBy",
            "bldg:boundedBy",
            "bldg:boundedBy",
            "bldg:lod3Solid"
        ]
    );
    let faces = |n: usize| {
        json["CityObjects"]["h"]["geometry"][n]["boundaries"][0]
            .as_array()
            .unwrap()
            .len()
    };
    // LOD 1 inline, no references; LOD 2 and 3 by reference.
    assert_eq!(
        b.first("bldg:lod1Solid").descendants("gml:Polygon").len(),
        6
    );
    assert!(
        b.first("bldg:lod1Solid")
            .descendants("gml:surfaceMember")
            .iter()
            .all(|m| m.attr("xlink:href").is_none())
    );
    let hrefs = |name: &str| -> BTreeSet<String> {
        b.first(name)
            .descendants("gml:surfaceMember")
            .iter()
            .map(|m| m.attr("xlink:href").unwrap()[1..].to_owned())
            .collect()
    };
    let (two, three) = (hrefs("bldg:lod2Solid"), hrefs("bldg:lod3Solid"));
    assert_eq!((two.len(), three.len()), (faces(1), faces(2)));
    assert!(two.is_disjoint(&three));
    // One numbering through both levels.
    let numbered: BTreeSet<String> = (1..=faces(1) + faces(2))
        .map(|n| format!("h_p{n}"))
        .collect();
    assert_eq!(&two | &three, numbered);
    // Each level's solid points at the polygons of its own multi surfaces.
    for (name, want) in [
        ("bldg:lod2MultiSurface", &two),
        ("bldg:lod3MultiSurface", &three),
    ] {
        let got: BTreeSet<String> = b
            .descendants(name)
            .iter()
            .flat_map(|m| m.descendants("gml:Polygon"))
            .map(|p| p.attr("gml:id").unwrap().to_owned())
            .collect();
        assert_eq!(&got, want, "{name}");
    }
    // One surface per kind for both levels, lod2 before lod3 before openings.
    let surfaces: Vec<&El> = b
        .kids("bldg:boundedBy")
        .iter()
        .map(|s| &s.kids[0])
        .collect();
    assert_eq!(
        surfaces.iter().map(|s| &*s.name).collect::<Vec<_>>(),
        ["bldg:GroundSurface", "bldg:RoofSurface", "bldg:WallSurface"]
    );
    for surface in &surfaces {
        assert_eq!(
            names(surface)[..2],
            ["bldg:lod2MultiSurface", "bldg:lod3MultiSurface"]
        );
    }
    assert!(names(surfaces[2])[2..].iter().all(|n| *n == "bldg:opening"));
    assert!(names(surfaces[2]).len() > 4);
    // Installations: the parts, lod3Geometry, the CityJSON keys.
    let parts = b.descendants("bldg:BuildingInstallation");
    assert_eq!(parts.len(), 2);
    let children: BTreeSet<&str> = json["CityObjects"]["h"]["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    let ids: BTreeSet<&str> = parts.iter().map(|p| p.attr("gml:id").unwrap()).collect();
    assert_eq!(ids, children);
    for part in parts {
        assert_eq!(names(part), ["bldg:lod3Geometry"]);
        assert_eq!(part.kids[0].kids[0].name, "gml:Solid");
        assert!(part.descendants("gml:Polygon").len() >= 6);
    }
    let mut every = Vec::new();
    collect_all(&root, &mut every);
    let ids: Vec<&str> = every.iter().filter_map(|e| e.attr("gml:id")).collect();
    assert_eq!(ids.len(), ids.iter().collect::<BTreeSet<_>>().len());
}

/// The box of the file holds the lower levels and the parts too.
#[test]
fn the_envelope_holds_the_installations() {
    let House { s, .. } = lod_house();
    let root = gml(&s);
    let env = root.kids[0].first("gml:Envelope");
    let high: Vec<f64> = tokens(env.first("gml:upperCorner"))
        .iter()
        .map(|t| t.parse().unwrap())
        .collect();
    // The balconies stick out 1.2 m beyond the back wall at y = 8.
    let want = ORIGIN.origin[1] + 9.2;
    assert!((high[1] - want).abs() < 1e-3, "{high:?}");
    let json: Value = serde_json::from_slice(&export_cityjson(s.project(), None).unwrap()).unwrap();
    let high = json["metadata"]["geographicalExtent"][4].as_f64().unwrap();
    assert!((high - want).abs() < 1e-3, "{high}");
}

/// The CityGML twin of the CityJSON test of the same name.
#[test]
fn a_window_on_a_lod_two_building_is_exported_in_lod_three() {
    let (mut s, group) = lod_two_house();
    let two = of_lod(&s, TileKey::ORIGIN, group, 2);
    let (wall, start, along, len) = front_wall(&s, TileKey::ORIGIN, two);
    s.add_opening(
        TileKey::ORIGIN,
        two,
        wall,
        start + along * (0.5 * len) + kernel::Vec3::new(0.0, 0.0, 1.5),
        wangungis_tools::OpeningSpec::new(wangungis_tools::OpeningKind::Window),
    )
    .unwrap();
    let root = gml(&s);
    let b = members(&root)[0];
    let kids = names(b);
    assert!(kids.contains(&"bldg:lod3Solid"), "{kids:?}");
    assert!(!kids.contains(&"bldg:lod2Solid"), "{kids:?}");
    assert_eq!(b.descendants("bldg:Window").len(), 1);
}
