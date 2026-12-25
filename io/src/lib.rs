//! Footprint import ([`footprint`]) and writing a project to mesh formats other
//! tools read. Hew's writers cover one
//! kernel `Document`; OBJ is ours, as Hew has none and it is the one format here
//! that crosses tiles without merging. Everything is in project-local meters: the project's
//! origin is not added, so that f32 consumers keep their precision.

pub mod citygml;
pub mod cityjson;
pub mod dem;
pub mod footprint;
pub mod tiles3d;
pub mod val3d;

pub use citygml::{export_citygml, export_citygml_report};
pub use cityjson::{
    CityJsonReport, SolidCheck, Validation, Warning, export_cityjson, export_cityjson_report,
    solid_count, validate_project,
};
pub use tiles3d::{export_3dtiles, geodetic_to_ecef};
pub use val3d::{Issue, TooLarge, check};

pub use dem::{
    DEM_MAX_TRIANGLES, Dem, DemError, MAX_DEM_PIXELS, MIN_TRIANGLE_AREA_M2, TerrainPatch,
    auto_step, read_geotiff, read_geotiff_from, terrain,
};

pub use footprint::{
    DXF_AXIS_TOL, Field, Footprint, FootprintError, HeightRule, MIN_RING_AREA_M2,
    MIN_VERTEX_SPACING_M, SkipReason, Source, read_dxf, read_geojson, read_shapefile, to_local,
};

use std::borrow::Cow;
use std::fmt::Write;

use kernel::{Document, InsertOptions, NodeId, Transform, Vec3};
use tessellate::{RenderMesh, TessellateError, tessellate};
use wangungis_scene::project::{Project, def_placements_shown, node_visible};

/// Facets per full turn for a true curve, in the formats that re-facet.
pub(crate) const SEGMENTS_PER_TURN: u32 = 48;

#[derive(Debug)]
pub enum ExportError {
    /// The file name's extension is none of [`FORMATS`].
    UnknownFormat,
    NothingToExport,
    /// CityJSON, CityGML: every solid was open, had several shells, or collapsed on the 1 mm grid.
    Degenerate,
    /// CityJSON, CityGML with a target CRS, but the project has no origin (no CRS).
    NoProjectCrs,
    /// CityJSON, CityGML: a coordinate is not finite or beyond 1e9 m.
    BadCoordinate,
    /// CRS handling failed, or the target is not a projected metric EPSG CRS.
    Crs(String),
    /// Merging the tiles for a Hew writer failed.
    Merge(String),
    Mesh(TessellateError),
    Hew(mesh_export::ExportError),
}

/// Extensions [`export`] takes.
/// `cityjson` is written to `.city.json`, `gml` (CityGML 2.0) to `.gml`.
pub const FORMATS: [&str; 6] = ["obj", "stl", "glb", "3mf", "cityjson", "gml"];

/// `project` as `format`, one of [`FORMATS`] (any case).
pub fn export(project: &Project, format: &str) -> Result<Vec<u8>, ExportError> {
    let format = format.to_ascii_lowercase();
    match format.as_str() {
        "obj" => obj(project),
        "cityjson" => export_cityjson(project, None),
        "gml" => export_citygml(project, None),
        "stl" | "glb" | "3mf" => {
            // Hew's writers take one Document: several tiles are merged into a scratch one,
            // each moved to its place.
            let doc = match project.single() {
                Some(d) => shown(d)?,
                None => Cow::Owned(merge_tiles(project)?),
            };
            // A group may be left with nothing in it.
            let empty =
                |n| doc.leaf_objects_under(n).is_empty() && doc.leaf_instances_under(n).is_empty();
            if doc.top_level_nodes().into_iter().all(empty) {
                return Err(ExportError::NothingToExport);
            }
            mesh_export::export(&doc, &format, SEGMENTS_PER_TURN, false, false)
                .map_err(ExportError::Hew)
        }
        _ => Err(ExportError::UnknownFormat),
    }
}

/// `doc` without what cannot be seen, open groups closed. Hew's writers take hidden solids
/// too, so the lower levels of a building would come out inside the highest one.
// ponytail: hidden members of a component stay in; ceiling = they are rare, upgrade = also
// walk the definitions, as `tile_meshes` does.
fn shown(doc: &Document) -> Result<Cow<'_, Document>, ExportError> {
    let mut closed = doc.session_closed();
    let mut hidden = Vec::new();
    let mut left = closed.top_level_nodes();
    while let Some(node) = left.pop() {
        if !node_visible(&closed, node) {
            hidden.push(node);
        } else if let NodeId::Group(g) = node {
            left.extend(closed.group_members(g).unwrap_or_default());
        }
    }
    if !hidden.is_empty() {
        closed
            .to_mut()
            .delete_selection(&hidden, &[], &[])
            .map_err(|e| ExportError::Merge(e.to_string()))?;
    }
    Ok(closed)
}

/// All tiles in one scratch `Document`, each at its tile center.
fn merge_tiles(project: &Project) -> Result<Document, ExportError> {
    // ponytail: Hew's STL/GLB/3MF writers store f32, so precision is about 0.25 mm at 4 km
    // from the origin and 4 mm at 50 km; ceiling = OBJ and CityJSON keep f64. A later fix
    // would add an export anchor.
    let mut merged = Document::new();
    for (key, doc) in project
        .occupied()
        .filter(|(_, d)| !d.top_level_nodes().is_empty())
    {
        let [x, y, z] = key.center();
        let options = InsertOptions {
            pose: Transform::translation(Vec3::new(x, y, z)),
            provenance: None,
            origin: None,
            drawing: kernel::DrawingInsert::Skip,
            hidden_objects: Default::default(),
        };
        merged
            .insert_document(&*shown(doc)?, &options)
            .map_err(|e| ExportError::Merge(e.to_string()))?;
    }
    Ok(merged)
}

/// Files written next to an export, as `(suffix, bytes)`, so a GIS tool can place the
/// local-meter mesh: `.prj` (the project CRS as WKT; named after the stem, it does not depend
/// on the format) and `.origin.json` (origin and axes; appended to the full file name, since
/// axes and units differ per format). Empty without a finite project origin, for `cityjson` and `gml` (they carry their own CRS) and unknown formats.
pub fn sidecars(project: &Project, format: &str) -> Vec<(&'static str, Vec<u8>)> {
    let format = format.to_ascii_lowercase();
    let Some(o) = project
        .origin
        .filter(|o| format != "cityjson" && o.origin.iter().all(|v| v.is_finite()))
    else {
        return Vec::new();
    };
    // Hew's GLB writer turns Z-up into Y-up: (x, y, z) -> (x, z, -y).
    // Hew's STL is in millimeters; every other format is meters.
    let (unit, up, world) = match format.as_str() {
        "obj" | "3mf" => ("m", "z", "origin + (x, y, z)"),
        "stl" => ("mm", "z", "origin + (x, y, z) / 1000"),
        "glb" => ("m", "y", "origin + (x, -z, y)"),
        _ => return Vec::new(),
    };
    let json = serde_json::json!({
        "epsg": o.epsg, "origin": o.origin, "unit": unit, "up": up, "world": world,
    });
    let mut out = vec![(".origin.json", json.to_string().into_bytes())];
    if let Some(wkt) = wangungis_geo::Crs::epsg_wkt(o.epsg) {
        out.insert(0, (".prj", wkt.as_bytes().to_vec()));
    }
    out
}

/// One tile's visible geometry: each mesh with its pose, if any.
fn tile_meshes(doc: &Document) -> Result<Vec<(RenderMesh, Option<Transform>)>, TessellateError> {
    // An open group or component exports as if closed, as Hew's own writers do.
    let closed = doc.session_closed();
    let doc: &Document = &closed;
    let palette = doc.materials();
    let mut out = Vec::new();
    for node in doc.top_level_nodes() {
        if !node_visible(doc, node) {
            continue;
        }
        for id in doc.leaf_objects_under(node) {
            if node_visible(doc, NodeId::Object(id))
                && let Some(obj) = doc.object(id)
            {
                out.push((tessellate(obj, palette)?, None));
            }
        }
        for inst in doc.leaf_instances_under(node) {
            let (Some(def), Some(pose)) = (doc.instance_def(inst), doc.instance_pose(inst)) else {
                continue;
            };
            if !node_visible(doc, NodeId::Instance(inst)) {
                continue;
            }
            let shown = def_placements_shown(doc, def);
            for ((member, local), shown) in doc.expanded_def_placements(def).into_iter().zip(shown)
            {
                if shown && let Some(obj) = doc.object(member) {
                    out.push((tessellate(obj, palette)?, Some(local.then(&pose))));
                }
            }
        }
    }
    Ok(out)
}

/// Wavefront OBJ: triangles, shared vertices per mesh, one object per solid.
fn obj(project: &Project) -> Result<Vec<u8>, ExportError> {
    let mut text = String::from("# WangunGIS\n# meters, Z up, relative to the project origin\n");
    if let Some(o) = project.origin {
        let _ = writeln!(
            text,
            "# origin EPSG:{} ({:.3}, {:.3}, {:.3})",
            o.epsg, o.origin[0], o.origin[1], o.origin[2]
        );
    }
    let mut base = 1usize;
    let mut solid = 0usize;
    for (key, doc) in &project.tiles {
        let c = key.center();
        for (mesh, pose) in tile_meshes(doc).map_err(ExportError::Mesh)? {
            if mesh.indices.is_empty() {
                continue;
            }
            // A mirroring pose turns a mesh inside out unless the winding flips.
            let mirrored = pose.as_ref().is_some_and(|t| t.determinant() < 0.0);
            solid += 1;
            let _ = writeln!(text, "o solid_{solid}");
            for p in mesh.positions.chunks(3) {
                let local = kernel::Point3::new(p[0].into(), p[1].into(), p[2].into());
                let q = pose.as_ref().map_or(local, |t| t.apply_point(local));
                let _ = writeln!(text, "v {} {} {}", q.x + c[0], q.y + c[1], q.z + c[2]);
            }
            for t in mesh.indices.chunks(3) {
                let at = |k: usize| base + t[k] as usize;
                let (b, c) = if mirrored { (2, 1) } else { (1, 2) };
                let _ = writeln!(text, "f {} {} {}", at(0), at(b), at(c));
            }
            base += mesh.positions.len() / 3;
        }
    }
    if solid == 0 {
        return Err(ExportError::NothingToExport);
    }
    Ok(text.into_bytes())
}
