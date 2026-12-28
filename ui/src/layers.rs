//! Footprint layers (LOD 0): flat polygons that are shown and nothing more. Not part
//! of the project file nor of undo: like point clouds, they live in a companion file
//! beside the project, `<project>.footprints.json`, which `wangungis-automodel`
//! writes too. Not picked, not snapped to.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use eframe::egui;
use serde_json::{Value, json};
use wangungis_geo::Crs;
use wangungis_i18n::{t, tf};
use wangungis_io::{Field, FootprintError, Source, to_local};
use wangungis_render::{LayerMesh, LayerPolygon};
use wangungis_scene::{PROJECT_BOUND_M, ProjectOrigin};

use super::{App, footprint, write_atomic};

/// A property with a polygon's height, in the project CRS's metres like the origin.
const GROUND_Z: &str = "ground_z";

/// A layer read and placed in the project.
pub struct Loaded {
    pub polygons: Vec<LayerPolygon>,
    pub mesh: LayerMesh,
    /// Features of the file that are not in the layer.
    pub skipped: usize,
}

pub struct FootprintLayer {
    pub id: u32,
    pub path: PathBuf,
    pub visible: bool,
    /// The CRS of the file's coordinates. `None`: the one the file names.
    pub epsg: Option<u32>,
    /// `None` while it is read, and for good when that failed: the layer stays, so
    /// that saving does not forget a disk that is only unplugged.
    pub data: Option<Loaded>,
    /// Just imported, not reopened with its project: the view goes to it.
    fresh: bool,
    loading: Option<Receiver<Result<Loaded, String>>>,
}

impl FootprintLayer {
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }

    #[cfg(test)]
    pub fn missing(path: &Path) -> Self {
        Self {
            id: 0,
            path: path.to_owned(),
            visible: true,
            epsg: None,
            data: None,
            fresh: false,
            loading: None,
        }
    }

    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }
}

/// The reader for the file's extension, as the import dialog and a reopened layer use it.
pub fn read_source(path: &Path) -> Result<Source, FootprintError> {
    let ext = |want| {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(want))
    };
    if ext("shp") {
        return wangungis_io::read_shapefile(path);
    }
    let bytes = std::fs::read(path).map_err(|e| FootprintError::Unreadable(e.to_string()))?;
    if ext("dxf") {
        wangungis_io::read_dxf(&bytes)
    } else {
        wangungis_io::read_geojson(&bytes)
    }
}

/// What to say when `path` did not read.
pub fn read_error(path: &Path, e: FootprintError) -> String {
    let (key, why) = match e {
        FootprintError::Unreadable(why) => ("footprint.read_unreadable", why),
        FootprintError::Parse(why) => ("footprint.read_parse", why),
    };
    tf(key, &[&path.display(), &why])
}

/// The height of a footprint in the project: its `ground_z` over the origin's, else 0.
fn height(fields: &[(String, Field)], origin: &ProjectOrigin) -> f64 {
    fields
        .iter()
        .find_map(|(k, v)| match v {
            Field::Number(z) if k == GROUND_Z => Some(z - origin.origin[2]),
            _ => None,
        })
        // Also drops what is not finite.
        .filter(|z| z.abs() <= PROJECT_BOUND_M)
        .unwrap_or(0.0)
}

/// Places the source's footprints in the project of `origin` and builds what is drawn.
fn build(source: &Source, from: &Crs, origin: &ProjectOrigin) -> Loaded {
    let (local, skipped) = to_local(source, from, origin);
    let polygons: Vec<_> = local
        .into_iter()
        .map(|f| LayerPolygon {
            z: height(&f.fields, origin),
            outer: f.outer,
            holes: f.holes,
        })
        .collect();
    let mesh = LayerMesh::new(&polygons);
    Loaded {
        polygons,
        mesh,
        skipped: source.skipped.len() + skipped.len(),
    }
}

/// Reads a layer's file again. A DXF is taken in the unit it states, else metres.
fn reload(path: &Path, epsg: Option<u32>, origin: &ProjectOrigin) -> Result<Loaded, String> {
    let mut source = read_source(path).map_err(|e| read_error(path, e))?;
    if let Some(unit) = source.unit_m {
        source.scale(unit);
    }
    let failed = |why: String| tf("layer.failed", &[&path.display(), &why]);
    let from = match epsg {
        Some(code) => Crs::from_epsg(code).map_err(|e| failed(e.to_string()))?,
        None => source
            .crs
            .clone()
            .ok_or_else(|| failed(t("footprint.crs_missing").to_owned()))?,
    };
    Ok(build(&source, &from, origin))
}

// ---------------------------------------------------------------- companion file

/// Where the layers of `project` are listed.
pub fn companion_path(project: &Path) -> PathBuf {
    let mut name = project.as_os_str().to_owned();
    name.push(".footprints.json");
    name.into()
}

/// (path as written, visible, epsg) per layer.
fn parse(bytes: &[u8]) -> Result<Vec<(PathBuf, bool, Option<u32>)>, String> {
    let value: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let layers = value["layers"].as_array().ok_or("no \"layers\" list")?;
    layers
        .iter()
        .map(|l| {
            let path = l["path"].as_str().ok_or("a layer without \"path\"")?;
            let epsg = l["epsg"].as_u64().and_then(|c| u32::try_from(c).ok());
            Ok((path.into(), l["visible"].as_bool().unwrap_or(true), epsg))
        })
        .collect()
}

// ---------------------------------------------------------------- the app

impl App {
    fn push_layer(
        &mut self,
        path: PathBuf,
        visible: bool,
        epsg: Option<u32>,
        fresh: bool,
        work: impl FnOnce() -> Result<Loaded, String> + Send + 'static,
    ) {
        // Autosave and Save As write from other folders.
        let path = std::path::absolute(&path).unwrap_or(path);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // A closed receiver means the layer is gone: nothing to tell.
            let _ = tx.send(work());
        });
        self.layer_ids += 1;
        self.layers.push(FootprintLayer {
            id: self.layer_ids,
            path,
            visible,
            epsg,
            data: None,
            fresh,
            loading: Some(rx),
        });
    }

    /// The footprints of an import, as a new layer of the project of `origin`.
    pub(super) fn add_layer(&mut self, job: footprint::Job, origin: ProjectOrigin) {
        // Its polygons are converted with this CRS.
        self.crs_editable = false;
        // The file's own CRS stays the file's: its WKT may hold more than its code.
        let code = job.from.epsg();
        let own = (job.source.crs.as_ref()).is_some_and(|c| c.epsg() == code);
        let epsg = code.filter(|c| !own && Crs::from_epsg(*c).is_ok());
        let footprint::Job {
            path, source, from, ..
        } = job;
        self.push_layer(path, true, epsg, true, move || {
            Ok(build(&source, &from, &origin))
        });
        self.unsaved = true;
        self.autosave_stale = true;
        self.error = None;
    }

    /// Reads the companion file of a project just opened, if it has one.
    pub(super) fn load_saved_layers(&mut self, project: &Path) {
        let file = companion_path(project);
        let bytes = match std::fs::read(&file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                self.error = Some(tf("error.file_unreadable", &[&file.display(), &e]));
                return;
            }
        };
        let saved = match parse(&bytes) {
            Ok(saved) => saved,
            Err(e) => {
                self.error = Some(tf("error.file_unreadable", &[&file.display(), &e]));
                return;
            }
        };
        let dir = project.parent().unwrap_or(Path::new(""));
        let origin = self.scene.project().origin;
        for (path, visible, epsg) in saved {
            let path = dir.join(path);
            let source = path.clone();
            self.push_layer(path, visible, epsg, false, move || match origin {
                Some(origin) => reload(&source, epsg, &origin),
                None => Err(tf("footprint.crs_needs_origin", &[&source.display()])),
            });
        }
    }

    /// Writes the companion file beside `project`, or removes it when no layer is
    /// left. One that does not read is not ours to remove.
    pub(super) fn write_saved_layers(&self, project: &Path) -> Result<(), String> {
        let file = companion_path(project);
        if self.layers.is_empty() {
            if std::fs::read(&file).is_ok_and(|b| parse(&b).is_ok()) {
                std::fs::remove_file(&file).map_err(|e| e.to_string())?;
            }
            return Ok(());
        }
        let project = std::path::absolute(project).map_err(|e| e.to_string())?;
        let dir = project.parent().unwrap_or(Path::new(""));
        let layers: Vec<_> = self
            .layers
            .iter()
            .map(|l| {
                let path = l.path.strip_prefix(dir).unwrap_or(&l.path);
                let path = path
                    .to_str()
                    .ok_or_else(|| tf("layer.failed", &[&path.display(), &"UTF-8"]))?;
                Ok(json!({ "path": path, "visible": l.visible, "epsg": l.epsg }))
            })
            .collect::<Result<_, String>>()?;
        // One that does not read may still hold someone's list: put aside, not lost.
        if std::fs::read(&file).is_ok_and(|b| parse(&b).is_err()) {
            let mut aside = file.clone().into_os_string();
            aside.push(".bak");
            std::fs::rename(&file, aside).map_err(|e| e.to_string())?;
        }
        let bytes =
            serde_json::to_vec_pretty(&json!({ "layers": layers })).map_err(|e| e.to_string())?;
        write_atomic(&file, &bytes).map_err(|e| e.to_string())
    }

    /// Takes in the layers that have been read.
    pub(super) fn poll_layers(&mut self) {
        for i in 0..self.layers.len() {
            let Some(rx) = &self.layers[i].loading else {
                continue;
            };
            let answer = match rx.try_recv() {
                Err(TryRecvError::Empty) => continue,
                Ok(answer) => answer,
                // The thread died without answering.
                Err(TryRecvError::Disconnected) => Err(tf(
                    "layer.failed",
                    &[&self.layers[i].path.display(), &"panic"],
                )),
            };
            self.layers[i].loading = None;
            match answer {
                Ok(data) => {
                    // A reopened project fits its view to what it holds, once.
                    let first = self.bounds().is_none();
                    if self.layers[i].fresh {
                        let counts: [&dyn std::fmt::Display; 2] =
                            [&data.polygons.len(), &data.skipped];
                        self.notice = Some(tf("layer.added", &counts));
                    }
                    self.fit_pending |= self.layers[i].fresh || first;
                    self.layers[i].data = Some(data);
                    self.show_layer(i);
                }
                Err(e) => self.error = Some(e),
            }
        }
    }

    /// Puts layer `i` on the GPU, or takes it off, as its visibility says.
    fn show_layer(&mut self, i: usize) {
        let layer = &self.layers[i];
        match &layer.data {
            Some(data) if layer.visible => {
                self.renderer
                    .set_layer(&self.rs.device, layer.id, &data.mesh)
            }
            _ => self.renderer.remove_layer(layer.id),
        }
    }

    pub(super) fn set_layer_visible(&mut self, id: u32, visible: bool) {
        if let Some(i) = self.layers.iter().position(|l| l.id == id) {
            self.layers[i].visible = visible;
            self.show_layer(i);
            self.unsaved = true;
            self.autosave_stale = true;
        }
    }

    pub(super) fn remove_layer(&mut self, id: u32) {
        self.layers.retain(|l| l.id != id);
        self.renderer.remove_layer(id);
        self.unsaved = true;
        self.autosave_stale = true;
    }

    pub(super) fn zoom_layer(&mut self, id: u32) {
        let bounds = self
            .layers
            .iter()
            .find(|l| l.id == id)
            .and_then(|l| l.data.as_ref()?.mesh.bounds());
        let (Some((lo, hi)), Some(view)) = (bounds, &self.view) else {
            return;
        };
        let aspect = view.size[0] as f32 / view.size[1] as f32;
        self.orbit.fit(lo, hi, aspect);
        self.camera_moved();
    }

    /// The footprint layers of the project. Nothing shows until there is one.
    pub(super) fn layer_panel(&mut self, ui: &mut egui::Ui) {
        if self.layers.is_empty() {
            return;
        }
        egui::CollapsingHeader::new(t("layer.panel"))
            .default_open(true)
            .show(ui, |ui| {
                let rows: Vec<_> = self
                    .layers
                    .iter()
                    .map(|l| {
                        let count = l.data.as_ref().map(|d| d.polygons.len());
                        (
                            l.id,
                            l.name(),
                            l.visible,
                            l.loading(),
                            count,
                            l.path.clone(),
                        )
                    })
                    .collect();
                for (id, name, mut visible, loading, count, path) in rows {
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut visible, &name).changed() {
                            self.set_layer_visible(id, visible);
                        }
                        if count.is_some() && ui.small_button(t("layer.zoom")).clicked() {
                            self.zoom_layer(id);
                        }
                        if ui
                            .small_button(t("layer.remove"))
                            .on_hover_text(t("layer.remove_tip"))
                            .clicked()
                        {
                            self.remove_layer(id);
                        }
                    });
                    match count {
                        Some(n) => ui.weak(tf("layer.count", &[&n])),
                        None if loading => ui.weak(t("layer.loading")),
                        None => ui.colored_label(
                            crate::theme::colors(ui).error,
                            tf("layer.missing", &[&path.display()]),
                        ),
                    };
                }
            });
    }
}
