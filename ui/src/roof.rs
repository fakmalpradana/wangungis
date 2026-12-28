//! The Roof tool's "From points" row (#72): a roof fitted to the visible point
//! clouds or to a DSM. Reading and fitting run on their own thread, as a cloud
//! import does; nothing changes until Apply.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use eframe::egui;
use wangungis_geo::{Crs, Transformer};
use wangungis_i18n::{t, tf};
use wangungis_io::cityjson::validate_project;
use wangungis_pointcloud::Area;
use wangungis_scene::ProjectOrigin;
use wangungis_scene::project::node_visible;
use wangungis_tools::{BestRoof, EditError, NotParts, RoofKind, RoofPrism};

use super::{App, Dialog};

/// Most points read for one fit, to bound memory; the fit thins further.
const READ_CAP: u64 = 4_000_000;
/// LAS class of buildings.
const BUILDING: u8 = 6;

pub enum Source {
    Cloud(Area),
    Dsm(PathBuf, ProjectOrigin),
}

/// A fit and what it was made of.
pub struct Found {
    pub(crate) roof: BestRoof,
    /// Points read and points there were to read.
    pub(crate) read: u64,
    pub(crate) total: u64,
    /// The EPSG taken for a DSM that names no CRS.
    assumed: Option<u32>,
    /// Read from a DSM, whose heights were placed with the project's CRS.
    dsm: bool,
}

pub enum Failure {
    Edit(EditError),
    Cloud(String),
    Dsm(String),
}

pub enum State {
    Running(Box<RoofPrism>, String, Receiver<Result<Found, Failure>>),
    Done(Box<RoofPrism>, Found),
}

pub(crate) struct Dsm {
    /// Project-local.
    pub(crate) points: Vec<[f64; 3]>,
    /// Cells read, and cells in the window: fewer read means it was thinned.
    pub(crate) read: u64,
    pub(crate) total: u64,
    pub(crate) assumed: Option<u32>,
}

/// The cell centres of a DSM over the project-local rectangle, moved to the
/// project's CRS and origin as the DEM import does. Nodata cells are left out.
/// A file that names no CRS is taken to be in the project's.
pub(crate) fn dsm_points(
    path: &Path,
    origin: &ProjectOrigin,
    min: [f64; 2],
    max: [f64; 2],
    cap: u64,
) -> Result<Dsm, String> {
    let dem = wangungis_io::read_geotiff(path).map_err(|e| e.to_string())?;
    let to = Crs::from_epsg(origin.epsg).map_err(|e| e.to_string())?;
    let (from, assumed) = match (&dem.crs, &dem.crs_error) {
        (Some(c), _) => (c.clone(), None),
        (None, Some(why)) => return Err(why.clone()),
        (None, None) => (to.clone(), Some(origin.epsg)),
    };
    if !(from.is_projected_metric() || from.is_geographic()) {
        return Err(t("dem.crs_bad").into());
    }
    let same = from.epsg().is_some() && from.epsg() == to.epsg();
    // The rectangle in the file's CRS, by its corners and edge middles, then in pixels.
    let at = |k: usize, i: usize| origin.origin[k] + [min[k], (min[k] + max[k]) / 2.0, max[k]][i];
    let mut ring: Vec<[f64; 2]> = (0..9).map(|i| [at(0, i % 3), at(1, i / 3)]).collect();
    if !same {
        Transformer::new(&to, &from)
            .transform(&mut ring)
            .map_err(|e| e.to_string())?;
    }
    let tr = dem.transform;
    // Not zero: `read_geotiff` refuses a singular transform.
    let det = tr[1] * tr[5] - tr[2] * tr[4];
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in &ring {
        let (dx, dy) = (p[0] - tr[0], p[1] - tr[3]);
        let pixel = [
            (tr[5] * dx - tr[2] * dy) / det,
            (tr[1] * dy - tr[4] * dx) / det,
        ];
        for k in 0..2 {
            lo[k] = lo[k].min(pixel[k]);
            hi[k] = hi[k].max(pixel[k]);
        }
    }
    let size = [dem.width as usize, dem.height as usize];
    // One pixel more on each side for the bend of a reprojected edge.
    let range = |k: usize| {
        let first = (lo[k].floor() - 1.0).max(0.0) as usize;
        let end = (hi[k].ceil() + 2.0).clamp(0.0, size[k] as f64) as usize;
        first.min(end)..end
    };
    let (cols, rows) = (range(0), range(1));
    let total = cols.len() as u64 * rows.len() as u64;
    let step = ((total as f64 / cap as f64).sqrt().ceil() as usize).max(1);
    let (mut xy, mut z) = (Vec::new(), Vec::new());
    let mut read = 0;
    for r in rows.step_by(step) {
        for c in cols.clone().step_by(step) {
            read += 1;
            let Some(&v) = dem.values.get(r * size[0] + c).filter(|v| v.is_finite()) else {
                continue;
            };
            let (c, r) = (c as f64, r as f64);
            xy.push([tr[0] + c * tr[1] + r * tr[2], tr[3] + c * tr[4] + r * tr[5]]);
            z.push(v - origin.origin[2]);
        }
    }
    if !same {
        Transformer::new(&from, &to)
            .transform(&mut xy)
            .map_err(|e| e.to_string())?;
    }
    let points = xy
        .iter()
        .zip(z)
        .map(|(p, z)| [p[0] - origin.origin[0], p[1] - origin.origin[1], z])
        .filter(|p| (0..2).all(|k| p[k] >= min[k] && p[k] <= max[k]))
        .collect();
    Ok(Dsm {
        points,
        read,
        total,
        assumed,
    })
}

/// The whole job of the thread; `one` asks for one roof only. `origin` is the
/// project's.
fn fit(
    prism: &RoofPrism,
    source: Source,
    one: bool,
    origin: Option<ProjectOrigin>,
) -> Result<Found, Failure> {
    let (min, max) = prism.bounds();
    let dsm = matches!(source, Source::Dsm(..));
    let (mut all, mut building) = (Vec::new(), Vec::new());
    let (read, total, assumed) = match source {
        Source::Cloud(area) => {
            let got = area
                .read(READ_CAP)
                .map_err(|e| Failure::Cloud(e.to_string()))?;
            for (p, class) in got.points {
                let p = prism.local(p);
                all.push(p);
                if class == BUILDING {
                    building.push(p);
                }
            }
            (got.read, got.total, None)
        }
        Source::Dsm(path, origin) => {
            let got = dsm_points(&path, &origin, min, max, READ_CAP).map_err(Failure::Dsm)?;
            all.extend(got.points.iter().map(|&p| prism.local(p)));
            (got.read, got.total, got.assumed)
        }
    };
    let roof = if one {
        prism
            .fit(&all, &building)
            .map(|fit| BestRoof::One(fit, None))
    } else {
        prism.fit_best(&all, &building, |solid| {
            // The model check of the export, whose grid starts at the origin.
            prism.trial(solid).is_some_and(|mut trial| {
                trial.set_origin(origin).is_ok() && validate_project(&trial).problems.is_empty()
            })
        })
    }
    .map_err(Failure::Edit)?;
    Ok(Found {
        roof,
        read,
        total,
        assumed,
        dsm,
    })
}

fn kind_name(kind: RoofKind) -> &'static str {
    t(match kind {
        RoofKind::Flat => "roof.flat",
        RoofKind::Shed => "roof.shed",
        RoofKind::Gable => "roof.gable",
        RoofKind::Hip => "roof.hip",
        RoofKind::Mansard => "roof.mansard",
    })
}

impl App {
    /// The lines of the fitted roof, to draw over the model.
    pub(crate) fn roof_ghost(&self) -> Vec<([f64; 3], [f64; 3])> {
        match &self.roof_fit {
            Some(State::Done(prism, found)) => match &found.roof {
                BestRoof::Parts(parts) => prism.outline_solid(&parts.solid),
                BestRoof::One(fit, _) => prism.outline(fit),
            },
            _ => Vec::new(),
        }
    }

    pub(crate) fn drop_roof_fit(&mut self) {
        if self.roof_fit.take().is_some() {
            self.overlay_shown = None;
        }
    }

    /// After an edit: drops a fit, running or done, whose solid is no longer
    /// what it read.
    pub(crate) fn check_roof_fit(&mut self) {
        let Some(State::Running(prism, ..) | State::Done(prism, _)) = &self.roof_fit else {
            return;
        };
        if !self.scene.roof_prism_holds(prism) {
            self.drop_roof_fit();
            self.notice = Some(t("error.roof_fit_stale").into());
        }
    }

    /// Drops a fit, running or done, once the tool is no longer on its solid:
    /// another one picked, none, or it was hidden.
    fn check_roof_aim(&mut self) {
        let Some(State::Running(prism, ..) | State::Done(prism, _)) = &self.roof_fit else {
            return;
        };
        let (tile, object) = prism.target();
        let node = kernel::NodeId::Object(object);
        let seen = self.scene.project().tiles.get(&tile);
        if self.tool.roof_target() != Some((tile, node))
            || !seen.is_some_and(|doc| node_visible(doc, node))
        {
            self.drop_roof_fit();
        }
    }

    /// Reads and fits in the background for the solid the Roof tool has.
    fn start_roof_fit(&mut self, source: impl FnOnce(&Self, &RoofPrism) -> Source, name: String) {
        self.drop_roof_fit();
        self.error = None;
        self.notice = None;
        let Some((tile, node)) = self.tool.roof_target() else {
            self.error = Some(t("rooffit.pick_first").into());
            return;
        };
        let prism = match self.scene.roof_prism_of(tile, node) {
            Ok(prism) => Box::new(prism),
            Err(e) => {
                self.error = Some(e.to_string());
                return;
            }
        };
        let source = source(self, &prism);
        let (tx, done) = std::sync::mpsc::channel();
        let (job, one) = ((*prism).clone(), self.roof_one);
        let origin = self.scene.project().origin;
        std::thread::spawn(move || {
            // A closed receiver: the fit is no longer wanted.
            let _ = tx.send(fit(&job, source, one, origin));
        });
        self.roof_fit = Some(State::Running(prism, name, done));
    }

    pub(crate) fn fit_roof_from_clouds(&mut self) {
        self.start_roof_fit(
            |app, prism| {
                let (min, max) = prism.bounds();
                Source::Cloud(app.scene.clouds.area(min, max))
            },
            String::new(),
        );
    }

    pub(crate) fn fit_roof_from_dsm(&mut self, path: &Path) {
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let Some(origin) = self.scene.project().origin else {
            self.drop_roof_fit();
            self.error = Some(tf("dem.crs_needs_origin", &[&name]));
            return;
        };
        let path = path.to_owned();
        self.start_roof_fit(move |_, _| Source::Dsm(path, origin), name);
    }

    /// Takes in a fit that has finished.
    pub(crate) fn poll_roof_fit(&mut self) {
        let Some(State::Running(_, _, done)) = &self.roof_fit else {
            return;
        };
        let answer = match done.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(answer) => answer,
            // The thread died without answering.
            Err(TryRecvError::Disconnected) => {
                Err(Failure::Edit(EditError::Refused("error.roof_no_fit")))
            }
        };
        let Some(State::Running(prism, name, _)) = self.roof_fit.take() else {
            return;
        };
        match answer {
            Ok(found) => {
                self.roof_fit = Some(State::Done(prism, found));
                self.overlay_shown = None;
            }
            Err(Failure::Edit(e)) => self.error = Some(e.to_string()),
            Err(Failure::Cloud(why)) => self.error = Some(tf("rooffit.read_failed", &[&why])),
            Err(Failure::Dsm(why)) => self.error = Some(tf("dem.failed", &[&name, &why])),
        }
    }

    /// Puts the fitted roof on its solid, unless the solid or the selection has
    /// changed since it was read.
    pub(crate) fn apply_roof_fit(&mut self) {
        let Some(State::Done(prism, found)) = &self.roof_fit else {
            return;
        };
        let (tile, object) = prism.target();
        let selected = self.tool.roof_target() == Some((tile, kernel::NodeId::Object(object)));
        let dsm = found.dsm;
        let applied = if !selected {
            Err(EditError::Refused("error.roof_fit_stale"))
        } else {
            match &found.roof {
                BestRoof::Parts(parts) => {
                    self.scene.apply_roof_solid(prism, &parts.solid, parts.kind)
                }
                BestRoof::One(fit, _) => self.scene.apply_fitted_roof(prism, fit),
            }
        };
        self.drop_roof_fit();
        match applied {
            Ok(made) => {
                self.crs_editable &= !dsm;
                self.tool
                    .set_roof_target((tile, kernel::NodeId::Object(made)));
                self.error = None;
                self.notice = Some(t("rooffit.applied").into());
                self.sync_edits();
            }
            Err(e) => {
                self.notice = None;
                self.error = Some(e.to_string());
            }
        }
    }

    /// The row under the toolbar while the Roof tool is on.
    pub(crate) fn roof_fit_row(&mut self, ui: &mut egui::Ui) {
        // First, so that a fit nobody waits for any more says nothing.
        self.check_roof_aim();
        self.poll_roof_fit();
        if self.tool.roof_kind().is_none() {
            return;
        }
        let seen = self.scene.clouds.clouds().iter().any(|c| c.visible);
        let (mut from_cloud, mut from_dsm, mut apply) = (false, false, false);
        let mut one = self.roof_one;
        egui::Panel::top("roof_fit").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(t("rooffit.title"));
                ui.selectable_value(&mut one, false, t("rooffit.parts"));
                ui.selectable_value(&mut one, true, t("rooffit.one"));
                ui.separator();
                from_cloud = ui
                    .add_enabled(seen, egui::Button::new(t("rooffit.cloud")))
                    .clicked();
                from_dsm = ui.button(t("rooffit.dsm")).clicked();
                match &self.roof_fit {
                    Some(State::Running(..)) => {
                        ui.spinner();
                        ui.label(t("rooffit.reading"));
                        ui.ctx().request_repaint();
                    }
                    Some(State::Done(_, found)) => {
                        ui.separator();
                        let unit = self.unit;
                        match &found.roof {
                            BestRoof::Parts(parts) => {
                                let kind = parts.kind.map_or_else(|| t("rooffit.parts"), kind_name);
                                ui.label(tf(
                                    "rooffit.parts_result",
                                    &[
                                        &kind,
                                        &parts.pieces.len(),
                                        &unit.format(parts.median),
                                        &unit.format(parts.p90),
                                        &parts.points,
                                    ],
                                ));
                            }
                            BestRoof::One(fit, why) => {
                                if let Some(why) = why {
                                    ui.label(t(match why {
                                        NotParts::NoParts => "rooffit.no_parts",
                                        NotParts::Farther => "rooffit.parts_farther",
                                    }));
                                }
                                ui.label(tf(
                                    "rooffit.result",
                                    &[
                                        &kind_name(fit.kind),
                                        &unit.format(fit.eave_z),
                                        &unit.format(fit.ridge_h),
                                    ],
                                ));
                                ui.label(tf(
                                    "rooffit.quality",
                                    &[
                                        &unit.format(fit.rmse),
                                        &unit.format(fit.median),
                                        &fit.points,
                                        &format!("{:.0}", fit.coverage * 100.0),
                                    ],
                                ));
                            }
                        }
                        ui.label(tf("rooffit.read", &[&found.read, &found.total]));
                        if let Some(epsg) = found.assumed {
                            ui.label(tf("rooffit.assumed_crs", &[&epsg]));
                        }
                        apply = ui.button(t("rooffit.apply")).clicked();
                    }
                    None => {}
                }
            });
        });
        // Another choice drops the fit made with the old one.
        if one != self.roof_one {
            self.roof_one = one;
            self.drop_roof_fit();
            (apply, self.error) = (false, None);
        }
        if from_cloud {
            self.fit_roof_from_clouds();
        }
        if from_dsm {
            self.dialog = Some(Dialog::RoofDsm);
        }
        if apply {
            self.apply_roof_fit();
        }
    }
}
