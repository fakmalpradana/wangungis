//! GeoTIFF DEM import: the window that asks how, and the checks behind its OK. Everything
//! but `ImportDialog::show` is plain logic that tests run without a GPU. Reading the file
//! and cutting the terrain lives in `wangungis-io`.

use eframe::egui;
use wangungis_geo::{Crs, CrsError};
use wangungis_i18n::{t, tf};
use wangungis_io::{DEM_MAX_TRIANGLES, Dem, auto_step};

use super::crs;

/// What the import needs once the user has answered: everything but where it goes.
pub struct Job {
    /// The file's name, for messages.
    pub name: String,
    pub dem: Dem,
    /// The CRS of the file's coordinates: its own, or the one the user named.
    pub from: Crs,
    pub step: usize,
}

impl Job {
    /// The box of the four corner pixel centres, in the file's CRS (the DEM may be
    /// rotated). `None`: an empty raster, or a corner that is not finite.
    pub fn bbox(&self) -> Option<([f64; 2], [f64; 2])> {
        if self.dem.width == 0 || self.dem.height == 0 {
            return None;
        }
        let (w, h) = (self.dem.width as f64 - 1.0, self.dem.height as f64 - 1.0);
        let t = self.dem.transform;
        let corners = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)]
            .map(|(c, r)| [t[0] + c * t[1] + r * t[2], t[3] + c * t[4] + r * t[5]]);
        if corners.iter().flatten().any(|v| !v.is_finite()) {
            return None;
        }
        Some(
            corners
                .iter()
                .fold((corners[0], corners[0]), |(lo, hi), p| {
                    (
                        [lo[0].min(p[0]), lo[1].min(p[1])],
                        [hi[0].max(p[0]), hi[1].max(p[1])],
                    )
                }),
        )
    }
}

/// Why the dialog's OK is off.
#[derive(Debug, PartialEq)]
pub enum Problem {
    /// No CRS, or one that does not exist.
    Crs,
    /// A CRS that is neither projected in metres nor geographic.
    CrsKind,
    /// The grid step is not a whole number from 1 up.
    Step,
    /// The step gives more than `DEM_MAX_TRIANGLES`.
    TooMany,
}

/// What a frame of the dialog decided.
pub enum Answer {
    Open,
    Accept,
    Cancel,
}

/// The window that asks how a DEM comes in.
pub struct ImportDialog {
    name: String,
    dem: Dem,
    query: String,
    hits: Vec<(u32, String)>,
    /// The EPSG the user names, for a file that names none.
    pub selected: Option<u32>,
    /// Typed: every how-manieth row and column is a vertex.
    pub step_text: String,
}

impl ImportDialog {
    /// `project_epsg`: the CRS of the open project, offered for a file with none.
    pub fn new(name: String, dem: Dem, project_epsg: Option<u32>) -> Self {
        let selected = project_epsg.filter(|c| Crs::from_epsg(*c).is_ok());
        let query = selected.map_or_else(String::new, |c| c.to_string());
        ImportDialog {
            hits: crs::find(&query).0,
            step_text: auto_step(&dem, DEM_MAX_TRIANGLES).to_string(),
            name,
            dem,
            query,
            selected,
        }
    }

    pub fn set_query(&mut self, query: &str) {
        self.query = query.to_owned();
        let (hits, code) = crs::find(query);
        self.hits = hits;
        if code.is_some() {
            self.selected = code;
        }
    }

    /// The grid step typed: a whole number from 1 up.
    pub fn step(&self) -> Option<usize> {
        self.step_text.trim().parse().ok().filter(|s| *s >= 1)
    }

    /// The triangles `step` gives when every cell is valid (as `wangungis_io::terrain`
    /// counts them: every `step`-th row and column, and the last).
    pub fn triangles(&self, step: usize) -> usize {
        if step == 0 {
            return 0;
        }
        let cells = |n: u32| (n as usize).saturating_sub(1).div_ceil(step);
        2usize
            .saturating_mul(cells(self.dem.width))
            .saturating_mul(cells(self.dem.height))
    }

    /// The distance between neighbouring vertices in the file's units: the larger of the
    /// column and row spacing, each with `step` clamped to the raster's span.
    pub fn spacing(&self, step: usize) -> f64 {
        let t = self.dem.transform;
        let span = |n: u32| step.min((n as usize).saturating_sub(1)) as f64;
        (t[1].hypot(t[4]) * span(self.dem.width)).max(t[2].hypot(t[5]) * span(self.dem.height))
    }

    /// The CRS of the file's coordinates: its own, else the one named. `None`: none
    /// chosen yet.
    fn chosen(&self) -> Option<Result<Crs, CrsError>> {
        match &self.dem.crs {
            Some(crs) => Some(Ok(crs.clone())),
            None => self.selected.map(Crs::from_epsg),
        }
    }

    /// Whether the import can go ahead, or what is still missing. Cheap: runs every frame.
    pub fn validate(&self) -> Result<(), Problem> {
        match self.chosen() {
            Some(Ok(c)) if c.is_projected_metric() || c.is_geographic() => {}
            Some(Ok(_)) => return Err(Problem::CrsKind),
            _ => return Err(Problem::Crs),
        }
        let step = self.step().ok_or(Problem::Step)?;
        if self.triangles(step) > DEM_MAX_TRIANGLES {
            return Err(Problem::TooMany);
        }
        Ok(())
    }

    /// The job, with the DEM moved into it. `None` when `validate` fails.
    pub fn into_job(self) -> Option<Job> {
        self.validate().ok()?;
        let from = self.chosen()?.ok()?;
        Some(Job {
            step: self.step()?,
            name: self.name,
            dem: self.dem,
            from,
        })
    }

    /// One frame of the window.
    pub fn show(&mut self, ctx: &egui::Context) -> Answer {
        let mut answer = Answer::Open;
        egui::Window::new(t("dialog.dem_title"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| answer = self.ui(ui));
        answer
    }

    fn ui(&mut self, ui: &mut egui::Ui) -> Answer {
        let red = |ui: &mut egui::Ui, text: String| {
            ui.colored_label(crate::theme::colors(ui).error, text);
        };
        ui.strong(&self.name);
        ui.label(tf("dem.size", &[&self.dem.width, &self.dem.height]));
        ui.separator();
        match &self.dem.crs {
            Some(crs) => {
                let label = crs.epsg().map_or_else(
                    || crs.name().to_owned(),
                    |e| format!("{} (EPSG:{e})", crs.name()),
                );
                ui.label(tf("footprint.crs_label", &[&label]));
            }
            None => {
                match &self.dem.crs_error {
                    Some(why) => red(ui, tf("footprint.crs_error", &[why])),
                    None => red(ui, t("footprint.crs_missing").to_owned()),
                }
                self.crs_picker(ui);
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(t("dem.step"));
            ui.add(egui::TextEdit::singleline(&mut self.step_text).desired_width(70.0));
        });
        let valid = self.validate();
        if let Some(step) = self.step() {
            ui.label(tf("dem.estimate", &[&self.triangles(step)]));
            // Metres only when the grid is in metres; degrees say little.
            if let Some(Ok(crs)) = self.chosen()
                && crs.is_projected_metric()
            {
                let cell = (self.spacing(step) * 100.0).round() / 100.0;
                ui.label(tf("dem.cell", &[&cell]));
            }
        }
        match &valid {
            Err(Problem::CrsKind) => red(ui, t("dem.crs_bad").to_owned()),
            Err(Problem::Step) => red(ui, t("dem.step_bad").to_owned()),
            Err(Problem::TooMany) => red(ui, tf("dem.too_many", &[&DEM_MAX_TRIANGLES])),
            _ => {}
        }
        ui.separator();
        let mut answer = Answer::Open;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(valid.is_ok(), egui::Button::new(t("dialog.ok")))
                .clicked()
            {
                answer = Answer::Accept;
            }
            if ui.button(t("dialog.cancel")).clicked() {
                answer = Answer::Cancel;
            }
        });
        answer
    }

    /// The EPSG search, for a file that names no CRS.
    fn crs_picker(&mut self, ui: &mut egui::Ui) {
        ui.label(t("crs.search"));
        let mut query = self.query.clone();
        if ui.text_edit_singleline(&mut query).changed() {
            self.set_query(&query);
        }
        egui::ScrollArea::vertical()
            .id_salt("dem-crs")
            .max_height(120.0)
            .show(ui, |ui| {
                for (code, name) in &self.hits {
                    let on = self.selected == Some(*code);
                    if ui
                        .selectable_label(on, format!("EPSG:{code} — {name}"))
                        .clicked()
                    {
                        self.selected = Some(*code);
                    }
                }
            });
        match self.chosen() {
            None => {
                ui.weak(t("crs.none"));
            }
            Some(Ok(crs)) => {
                ui.label(crs.name());
            }
            Some(Err(e)) => {
                ui.colored_label(
                    crate::theme::colors(ui).error,
                    tf("crs.err_unusable", &[&e]),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dem(w: u32, h: u32, crs: Option<Crs>) -> Dem {
        Dem {
            width: w,
            height: h,
            values: vec![0.0; (w * h) as usize],
            transform: [500_000.5, 2.0, 0.0, 9_000_000.5, 0.0, -2.0],
            crs,
            crs_error: None,
        }
    }

    fn dialog(w: u32, h: u32, crs: Option<Crs>, project: Option<u32>) -> ImportDialog {
        ImportDialog::new("a.tif".into(), dem(w, h, crs), project)
    }

    #[test]
    fn the_step_is_prefilled_to_fit_the_budget() {
        // 1000 x 1000 is 1.99 million triangles: step 2 gives 0.5 million.
        let d = dialog(1000, 1000, Some(Crs::from_epsg(32749).unwrap()), None);
        let step = d.step().unwrap();
        assert!(step >= 2 && d.triangles(step) <= DEM_MAX_TRIANGLES);
        assert!(d.validate().is_ok());
        // A small DEM needs no thinning.
        assert_eq!(dialog(10, 10, Some(Crs::wgs84()), None).step_text, "1");
    }

    #[test]
    fn the_estimate_matches_the_library() {
        let d = dialog(11, 7, None, None);
        // Rows 0, 3, 6 and columns 0, 4, 8, 10 for step 4 and 3.
        assert_eq!(d.triangles(1), 2 * 10 * 6);
        assert_eq!(d.triangles(4), 2 * 3 * 2);
        assert_eq!(d.triangles(100), 2);
        let real = wangungis_io::terrain(
            &dem(11, 7, Some(Crs::from_epsg(32749).unwrap())),
            &Crs::from_epsg(32749).unwrap(),
            &wangungis_scene::ProjectOrigin {
                epsg: 32749,
                origin: [500_010.0, 8_999_994.0, 0.0],
            },
            4,
        )
        .unwrap();
        let n: usize = real.iter().map(|p| p.triangles.len()).sum();
        assert_eq!(n, d.triangles(4));
    }

    #[test]
    fn ok_needs_a_crs_a_step_and_a_budget() {
        let mut d = dialog(100, 100, None, None);
        assert_eq!(d.validate(), Err(Problem::Crs));
        d.set_query("32749");
        assert_eq!(d.selected, Some(32749));
        assert_eq!(d.validate(), Ok(()));
        // A code that does not exist is no CRS.
        d.selected = Some(1);
        assert_eq!(d.validate(), Err(Problem::Crs));
        d.selected = Some(32749);
        for bad in ["0", "", "abc", "-1", "1.5", "1e2"] {
            d.step_text = bad.into();
            assert_eq!(d.validate(), Err(Problem::Step), "{bad:?}");
        }
        // 1000 x 1000 at step 1 is over the budget; step 2 is not.
        let mut big = dialog(1000, 1000, Some(Crs::wgs84()), None);
        big.step_text = "1".into();
        assert_eq!(big.validate(), Err(Problem::TooMany));
        big.step_text = " 2 ".into();
        assert_eq!(big.validate(), Ok(()));
        // Not metric and not degrees: feet.
        let feet = Crs::from_epsg(2263).unwrap();
        assert!(!feet.is_projected_metric() && !feet.is_geographic());
        let d = dialog(10, 10, Some(feet), None);
        assert_eq!(d.validate(), Err(Problem::CrsKind));
        assert!(d.into_job().is_none());
    }

    #[test]
    fn the_project_crs_is_offered_for_a_file_without_one() {
        assert_eq!(dialog(5, 5, None, Some(32748)).selected, Some(32748));
        assert_eq!(dialog(5, 5, None, Some(1)).selected, None);
        // A file that has its own CRS ignores the project's.
        let job = dialog(5, 5, Some(Crs::wgs84()), Some(32748))
            .into_job()
            .unwrap();
        assert_eq!(job.from.epsg(), Some(4326));
    }

    #[test]
    fn a_job_carries_the_data_and_the_box_of_the_corners() {
        let job = dialog(11, 6, Some(Crs::from_epsg(32749).unwrap()), None)
            .into_job()
            .unwrap();
        assert_eq!((job.dem.width, job.step), (11, 1));
        // 10 columns of 2 m to the east, 5 rows of 2 m to the south of (500000.5, 9000000.5).
        assert_eq!(
            job.bbox(),
            Some(([500_000.5, 8_999_990.5], [500_020.5, 9_000_000.5]))
        );
        assert!(dialog(5, 5, None, None).into_job().is_none());
    }

    #[test]
    fn the_box_is_none_for_an_empty_raster_or_a_corner_that_is_not_finite() {
        let job = |w, h, transform| {
            let mut d = dem(w, h, Some(Crs::wgs84()));
            d.transform = transform;
            Job {
                name: "a".into(),
                dem: d,
                from: Crs::wgs84(),
                step: 1,
            }
        };
        let ok = [0.0, 1.0, 0.0, 0.0, 0.0, -1.0];
        assert!(job(3, 3, ok).bbox().is_some());
        assert_eq!(job(0, 3, ok).bbox(), None);
        assert_eq!(job(3, 0, ok).bbox(), None);
        // Only the far corner is bad: it is not dropped to keep the rest.
        assert_eq!(job(3, 3, [0.0, 1.0, 0.0, 0.0, 0.0, f64::NAN]).bbox(), None);
        assert_eq!(
            job(3, 3, [f64::INFINITY, 1.0, 0.0, 0.0, 0.0, -1.0]).bbox(),
            None
        );
        // A single pixel is a point.
        assert_eq!(job(1, 1, ok).bbox(), Some(([0.0, 0.0], [0.0, 0.0])));
    }

    #[test]
    fn the_count_is_zero_for_step_zero_and_cannot_wrap() {
        let d = dialog(10, 10, None, None);
        assert_eq!(d.triangles(0), 0);
        let mut huge = dialog(2, 2, None, None);
        huge.dem.width = u32::MAX;
        huge.dem.height = u32::MAX;
        assert!(huge.triangles(1) > DEM_MAX_TRIANGLES);
        assert_eq!(
            huge.triangles(1),
            2usize.saturating_mul((u32::MAX as usize - 1).saturating_mul(u32::MAX as usize - 1))
        );
        huge.step_text = "1".into();
        huge.selected = Some(32749);
        assert_eq!(huge.validate(), Err(Problem::TooMany));
    }

    #[test]
    fn spacing_is_the_larger_axis_with_the_step_clamped_to_the_span() {
        // 2 m columns, 3 m rows.
        let mut d = dialog(11, 5, None, None);
        d.dem.transform = [0.0, 2.0, 0.0, 0.0, 0.0, -3.0];
        assert_eq!(d.spacing(1), 3.0);
        // Step 4 is the whole of the 4 row spans, and 4 of 10 column spans.
        assert_eq!(d.spacing(4), 12.0);
        // Step 100 clamps to 10 columns (20 m) and 4 rows (12 m).
        assert_eq!(d.spacing(100), 20.0);
        // Rotated: the length of each axis vector counts.
        d.dem.transform = [0.0, 3.0, 4.0, 0.0, 4.0, 3.0];
        assert_eq!(d.spacing(1), 5.0);
    }
}
