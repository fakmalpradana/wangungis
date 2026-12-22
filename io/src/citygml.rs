//! CityGML 2.0 export, LOD1 to LOD3. The same solids as the CityJSON export (one shared
//! `prepare`), written as hand-made XML; see `io/SPEC.md`.

use std::collections::BTreeSet;
use std::fmt::Write;

use serde_json::Value;
use wangungis_geo::Crs;
use wangungis_lod::Surface;
use wangungis_scene::project::Project;

use crate::ExportError;
use crate::cityjson::{CityJsonReport, PObject, SCALE, prepare, unique};

/// `project` as CityGML 2.0. `target` as for [`crate::export_cityjson`].
pub fn export_citygml(project: &Project, target: Option<&Crs>) -> Result<Vec<u8>, ExportError> {
    export_citygml_report(project, target).map(|(bytes, _)| bytes)
}

/// [`export_citygml`] and what it left out.
pub fn export_citygml_report(
    project: &Project,
    target: Option<&Crs>,
) -> Result<(Vec<u8>, CityJsonReport), ExportError> {
    let p = prepare(project, target)?;
    let mut out = String::from(HEADER);
    let srs = p.epsg.map_or_else(String::new, |code| {
        format!(" srsName=\"urn:ogc:def:crs:EPSG::{code}\"")
    });
    // The box of the very values the posLists print.
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for v in p
        .objects
        .iter()
        .flat_map(|o| o.faces.iter().flatten().flatten())
    {
        for k in 0..3 {
            let x = p.translate[k] + v[k] as f64 * SCALE;
            lo[k] = lo[k].min(x);
            hi[k] = hi[k].max(x);
        }
    }
    let corner = |e: [f64; 3]| e.map(num).join(" ");
    let _ = writeln!(
        out,
        "<gml:boundedBy><gml:Envelope{srs} srsDimension=\"3\"><gml:lowerCorner>{}</gml:lowerCorner><gml:upperCorner>{}</gml:upperCorner></gml:Envelope></gml:boundedBy>",
        corner(lo),
        corner(hi),
    );
    let mut used = BTreeSet::new();
    for o in &p.objects {
        member(&mut out, &mut used, o, p.translate);
    }
    out.push_str("</core:CityModel>\n");
    Ok((out.into_bytes(), p.report()))
}

const HEADER: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
    "<core:CityModel xmlns:core=\"http://www.opengis.net/citygml/2.0\"",
    " xmlns:bldg=\"http://www.opengis.net/citygml/building/2.0\"",
    " xmlns:gen=\"http://www.opengis.net/citygml/generics/2.0\"",
    " xmlns:gml=\"http://www.opengis.net/gml\"",
    " xmlns:xlink=\"http://www.w3.org/1999/xlink\"",
    " xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"",
    " xsi:schemaLocation=\"http://www.opengis.net/citygml/2.0 http://schemas.opengis.net/citygml/2.0/cityGMLBase.xsd",
    " http://www.opengis.net/citygml/building/2.0 http://schemas.opengis.net/citygml/building/2.0/building.xsd",
    " http://www.opengis.net/citygml/generics/2.0 http://schemas.opengis.net/citygml/generics/2.0/generics.xsd\">\n",
);

/// A coordinate to the micrometre, without trailing zeros: the CityJSON value
/// (`translate + grid * scale`) without float noise.
fn num(x: f64) -> String {
    let mut s = format!("{x:.6}");
    if s.contains('.') {
        s.truncate(s.trim_end_matches('0').trim_end_matches('.').len());
    }
    if s == "-0" { "0".to_owned() } else { s }
}

/// Text for element content or an attribute value: XML 1.0 forbids most control
/// characters (dropped); tab and line breaks survive attribute normalisation as references.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c if c < ' ' || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
    out
}

/// An `xs:NCName` limited to `[A-Za-z_][A-Za-z0-9._-]*`.
fn ncname(s: &str) -> String {
    let mut id: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if !id.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        id.insert_str(0, "ID_");
    }
    id
}

fn pos_list(ring: &[[i64; 3]], t: [f64; 3]) -> String {
    debug_assert!(ring.len() >= 3, "ring too short");
    // Closed: the first position comes again, unless the ring already repeats it.
    let closed = ring.len() > 1 && ring.first() == ring.last();
    debug_assert!(!closed, "ring already closed");
    ring.iter()
        .chain(ring.first().filter(|_| !closed))
        .map(|p| {
            (0..3)
                .map(|k| num(t[k] + p[k] as f64 * SCALE))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn polygon(out: &mut String, id: Option<&str>, face: &[Vec<[i64; 3]>], t: [f64; 3]) {
    out.push_str("<gml:Polygon");
    if let Some(id) = id {
        let _ = write!(out, " gml:id=\"{id}\"");
    }
    out.push('>');
    for (n, ring) in face.iter().enumerate() {
        let tag = if n == 0 { "exterior" } else { "interior" };
        let _ = write!(
            out,
            "<gml:{tag}><gml:LinearRing><gml:posList srsDimension=\"3\">{}</gml:posList></gml:LinearRing></gml:{tag}>",
            pos_list(ring, t)
        );
    }
    out.push_str("</gml:Polygon>\n");
}

/// A `gml:Solid` with its polygons inline.
fn solid_inline(out: &mut String, o: &PObject, t: [f64; 3]) {
    out.push_str("<gml:Solid><gml:exterior><gml:CompositeSurface>\n");
    for face in &o.faces {
        out.push_str("<gml:surfaceMember>");
        polygon(out, None, face, t);
        out.push_str("</gml:surfaceMember>\n");
    }
    out.push_str("</gml:CompositeSurface></gml:exterior></gml:Solid>");
}

fn attribute(out: &mut String, name: &str, v: &Value) {
    let (tag, text) = match v {
        Value::Null => return,
        Value::Bool(b) => ("stringAttribute", b.to_string()),
        Value::Number(n) if n.is_f64() => ("doubleAttribute", n.to_string()),
        Value::Number(n) => ("intAttribute", n.to_string()),
        Value::String(s) => ("stringAttribute", s.clone()),
        // Lists and maps have no flat form: their JSON text.
        other => ("stringAttribute", other.to_string()),
    };
    let _ = writeln!(
        out,
        "<gen:{tag} name=\"{}\"><gen:value>{}</gen:value></gen:{tag}>",
        esc(name),
        esc(&text)
    );
}

fn member(out: &mut String, used: &mut BTreeSet<String>, o: &PObject, t: [f64; 3]) {
    let id = unique(used, ncname(&o.id));
    // Any value other than 2 or 3 is written as LOD 1.
    let lod = match o.lod {
        2 | 3 => o.lod,
        _ => 1,
    };
    let tag = if o.building {
        "bldg:Building"
    } else {
        "gen:GenericCityObject"
    };
    let _ = write!(out, "<core:cityObjectMember><{tag} gml:id=\"{id}\">");
    // The element order of the XSD: name, generic attributes, then the type's own.
    if id != o.id {
        let _ = write!(out, "<gml:name>{}</gml:name>", esc(&o.id));
    }
    out.push('\n');
    let measured = o
        .building
        .then(|| o.attrs.get("measuredHeight").filter(|v| v.is_number()))
        .flatten();
    for (k, v) in &o.attrs {
        let own = o.building
            && ((k == "roofType" && o.roof_type.is_some())
                || (k == "measuredHeight" && measured.is_some()));
        if !own {
            attribute(out, k, v);
        }
    }
    if !o.building {
        let _ = write!(out, "<gen:lod{lod}Geometry>");
        solid_inline(out, o, t);
        let _ = writeln!(out, "</gen:lod{lod}Geometry>");
    } else {
        if let Some(code) = o.roof_type {
            let _ = writeln!(out, "<bldg:roofType>{}</bldg:roofType>", esc(code));
        }
        if let Some(h) = measured {
            let _ = writeln!(
                out,
                "<bldg:measuredHeight uom=\"m\">{h}</bldg:measuredHeight>"
            );
        }
        if lod > 1 && o.kinds.len() == o.faces.len() {
            building_surfaces(out, used, &id, lod, o, t);
        } else {
            // LOD 1, or no surface kind per face (cannot happen from `prepare`): the
            // solid inline, with no boundary surfaces and no references.
            let _ = write!(out, "<bldg:lod{lod}Solid>");
            solid_inline(out, o, t);
            let _ = writeln!(out, "</bldg:lod{lod}Solid>");
        }
    }
    let _ = writeln!(out, "</{tag}></core:cityObjectMember>");
}

/// The CityGML boundary surface element of a kind.
fn surface_element(kind: Surface) -> &'static str {
    match kind {
        Surface::Ground => "GroundSurface",
        Surface::OuterCeiling => "OuterCeilingSurface",
        Surface::Wall => "WallSurface",
        Surface::Roof => "RoofSurface",
        Surface::Window => "Window",
        Surface::Door => "Door",
    }
}

/// The solid pointing at the polygons, which sit in one boundary surface per kind;
/// windows and doors are openings of the wall surface. The schema wants the solid
/// first at LOD 2 and last at LOD 3.
fn building_surfaces(
    out: &mut String,
    used: &mut BTreeSet<String>,
    id: &str,
    lod: u8,
    o: &PObject,
    t: [f64; 3],
) {
    let polys: Vec<String> = (1..=o.faces.len())
        .map(|n| unique(used, format!("{id}_p{n}")))
        .collect();
    let mut solid =
        format!("<bldg:lod{lod}Solid><gml:Solid><gml:exterior><gml:CompositeSurface>\n");
    for p in &polys {
        let _ = writeln!(solid, "<gml:surfaceMember xlink:href=\"#{p}\"/>");
    }
    let _ = writeln!(
        solid,
        "</gml:CompositeSurface></gml:exterior></gml:Solid></bldg:lod{lod}Solid>"
    );
    if lod == 2 {
        out.push_str(&solid);
    }
    debug_assert_eq!(o.kinds.len(), o.faces.len());
    let multi = |out: &mut String, faces: &[usize]| {
        let _ = writeln!(out, "<bldg:lod{lod}MultiSurface><gml:MultiSurface>");
        for &n in faces {
            out.push_str("<gml:surfaceMember>");
            polygon(out, Some(&polys[n]), &o.faces[n], t);
            out.push_str("</gml:surfaceMember>\n");
        }
        let _ = write!(out, "</gml:MultiSurface></bldg:lod{lod}MultiSurface>");
    };
    let openings: Vec<usize> = (0..o.kinds.len())
        .filter(|&n| matches!(o.kinds[n], Surface::Window | Surface::Door))
        .collect();
    let mut kinds: BTreeSet<Surface> = o.kinds.iter().copied().collect();
    kinds.retain(|k| !matches!(k, Surface::Window | Surface::Door));
    // The openings need their wall surface, even with no wall face.
    if !openings.is_empty() {
        kinds.insert(Surface::Wall);
    }
    for kind in kinds {
        let name = surface_element(kind);
        let sid = unique(used, format!("{id}_{name}"));
        let _ = write!(out, "<bldg:boundedBy><bldg:{name} gml:id=\"{sid}\">");
        let own: Vec<usize> = (0..o.kinds.len()).filter(|&n| o.kinds[n] == kind).collect();
        if !own.is_empty() {
            multi(out, &own);
        }
        if kind == Surface::Wall {
            for &n in &openings {
                let name = surface_element(o.kinds[n]);
                let oid = unique(used, format!("{id}_{name}"));
                let _ = write!(out, "<bldg:opening><bldg:{name} gml:id=\"{oid}\">");
                multi(out, &[n]);
                let _ = write!(out, "</bldg:{name}></bldg:opening>");
            }
        }
        let _ = writeln!(out, "</bldg:{name}></bldg:boundedBy>");
    }
    if lod == 3 {
        out.push_str(&solid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Map;

    fn building(lod: u8, kinds: Vec<Surface>) -> PObject {
        PObject {
            id: "b".to_owned(),
            building: true,
            lod,
            faces: vec![vec![vec![[0, 0, 0], [1000, 0, 0], [0, 1000, 0]]]],
            kinds,
            attrs: Map::new(),
            roof_type: Some("10<0"),
        }
    }

    fn write(o: &PObject) -> String {
        let mut out = String::new();
        member(&mut out, &mut BTreeSet::new(), o, [0.0; 3]);
        out
    }

    #[test]
    fn a_lod2_building_with_surface_kinds_references_its_polygons() {
        let s = write(&building(2, vec![Surface::Roof]));
        assert!(s.contains("xlink:href=\"#b_p1\""), "{s}");
        assert!(s.contains("<bldg:RoofSurface gml:id=\"b_RoofSurface\">"));
        assert!(
            s.contains("<bldg:roofType>10&lt;0</bldg:roofType>"),
            "escaped"
        );
    }

    #[test]
    fn a_lod2_building_without_kinds_gets_an_inline_solid_and_no_dangling_reference() {
        for kinds in [vec![], vec![Surface::Roof, Surface::Wall]] {
            let s = write(&building(2, kinds));
            assert!(
                !s.contains("xlink:href") && !s.contains("bldg:boundedBy"),
                "{s}"
            );
            assert!(s.contains("<bldg:lod2Solid><gml:Solid>") && s.contains("<gml:Polygon>"));
        }
    }

    #[test]
    fn an_unknown_lod_is_written_as_lod_1() {
        for lod in [0, 9] {
            let s = write(&building(lod, vec![Surface::Roof]));
            assert!(
                s.contains("<bldg:lod1Solid>") && !s.contains("lod2"),
                "{lod}"
            );
        }
    }

    #[test]
    fn without_a_wall_face() {
        let mut o = building(3, vec![Surface::Window, Surface::Door]);
        o.faces = vec![o.faces[0].clone(); 2];
        let s = write(&o);
        assert!(
            s.contains("<bldg:WallSurface gml:id=\"b_WallSurface\"><bldg:opening><bldg:Window "),
            "openings straight in the wall surface: {s}"
        );
        assert!(s.contains("<bldg:opening><bldg:Door "), "{s}");
        assert_eq!(s.matches("<bldg:lod3MultiSurface>").count(), 2, "{s}");
        assert_eq!(s.matches("<bldg:WallSurface ").count(), 1, "{s}");
        assert!(s.find("bldg:boundedBy").unwrap() < s.find("bldg:lod3Solid").unwrap());
    }

    #[test]
    fn surfaces_have_their_own_element_names() {
        assert_eq!(surface_element(Surface::Ground), "GroundSurface");
        assert_eq!(surface_element(Surface::Wall), "WallSurface");
        assert_eq!(surface_element(Surface::Roof), "RoofSurface");
    }

    #[test]
    fn a_ring_is_closed_once() {
        let t = [0.0; 3];
        assert_eq!(
            pos_list(&[[0, 0, 0], [1000, 0, 0], [0, 1000, 0]], t),
            "0 0 0 1 0 0 0 1 0 0 0 0"
        );
    }
}
