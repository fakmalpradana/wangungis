//! The project coordinate system: the dialog's state and checks, and the coordinate
//! readout of the status bar. Everything but `CrsDialog::show` is plain logic that
//! tests run without a GPU. Transforms live in `wangungis-geo` (ADR-012).

use eframe::egui;
use wangungis_geo::{Crs, CrsError, Transformer, search, utm_epsg_for};
use wangungis_i18n::{t, tf};
use wangungis_pointcloud::LasHeader;
use wangungis_scene::ProjectOrigin;

use super::QueuedCloud;
use super::dem;
use super::footprint::Job;

/// How many matches the list shows.
const LIST_LIMIT: usize = 50;

/// What the two origin fields hold.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    /// Easting, northing in the chosen CRS.
    EastNorth,
    /// Latitude, longitude on WGS84, in that order, as maps and the status bar write them.
    LatLon,
}

/// Whether the chosen CRS can be the project's.
#[derive(Debug)]
pub enum Verdict {
    Empty,
    Ok(Box<Crs>),
    /// Degrees. `suggest` is the UTM zone of the place, when one is known.
    Geographic {
        suggest: Option<u32>,
    },
    /// Projected, but not in metres.
    NotMetric,
    Unusable(CrsError),
}

#[derive(Debug, PartialEq)]
pub enum OriginError {
    /// Not two finite numbers.
    Invalid,
    Transform(CrsError),
}

/// Why `CrsDialog::resolve` has nothing.
#[derive(Debug, PartialEq)]
pub enum Problem {
    /// The verdict on the CRS says why.
    Crs,
    Origin(OriginError),
}

/// What a frame of the dialog decided.
pub enum Answer {
    Open,
    Accept(ProjectOrigin),
    /// Take the CRS out of the project.
    Remove,
    Cancel,
    Close,
}

/// The dialog is for setting the CRS, or only for showing it.
pub enum Kind {
    Edit,
    /// The project's origin.
    Show(ProjectOrigin),
    /// The project cannot take one now; the key of the text that says why.
    Refuse(&'static str),
}

pub struct CrsDialog {
    pub kind: Kind,
    query: String,
    hits: Vec<(u32, String)>,
    pub selected: Option<u32>,
    pub mode: Mode,
    pub a: String,
    pub b: String,
    /// E, N of the zero point, when the point clouds already say it.
    pub fixed: Option<[f64; 2]>,
    /// The EPSG the point clouds are held in: no other may be chosen.
    pub required: Option<u32>,
    /// The project holds work: say that it stays where it is.
    pub keeps_model: bool,
    /// The project has a CRS that can be taken out.
    pub removable: bool,
    /// What the project's first import is, kept until the user has answered. Nothing
    /// of it is in the project yet.
    pub pending: Option<Pending>,
}

/// The import that waits for the project's CRS.
pub enum Pending {
    /// A LAS, with what its header says.
    Cloud(Box<(LasHeader, QueuedCloud)>),
    /// Building footprints, already read and set up.
    Footprints(Box<Job>),
    /// A GeoTIFF DEM, already read.
    Dem(Box<dem::Job>),
}

impl Pending {
    /// The file the import comes from, as the dialog names it.
    fn file_name(&self) -> String {
        match self {
            Pending::Cloud(b) => {
                b.1.source
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            }
            Pending::Footprints(job) => job.name.clone(),
            Pending::Dem(job) => job.name.clone(),
        }
    }
}

/// What the dialog starts with.
#[derive(Debug, Clone, PartialEq)]
pub struct Prefill {
    pub selected: Option<u32>,
    pub mode: Mode,
    pub a: String,
    pub b: String,
}

impl Prefill {
    pub fn blank() -> Self {
        Prefill {
            selected: None,
            mode: Mode::EastNorth,
            a: String::new(),
            b: String::new(),
        }
    }
}

/// The dialog's start for a LAS, from its header, with the origin at the middle of its
/// box. See [`prefill_box`].
pub fn prefill(h: &LasHeader) -> Prefill {
    prefill_box(h.crs.as_ref(), [h.min[0], h.min[1]], [h.max[0], h.max[1]])
}

/// The dialog's start for data in `crs` inside the box `min`..`max` (that CRS's x, y),
/// with the origin at the middle of the box. A projected CRS in metres with a code is
/// the choice, and the origin is E, N. Any other CRS (degrees, feet, no code) gives the
/// place in latitude and longitude, and its UTM zone as the choice. Data without a CRS
/// chooses nothing: its E, N are offered for the CRS the user names.
pub fn prefill_box(crs: Option<&Crs>, min: [f64; 2], max: [f64; 2]) -> Prefill {
    let centre = [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0];
    let Some(las) = crs else {
        return Prefill {
            a: format!("{}", centre[0].round()),
            b: format!("{}", centre[1].round()),
            ..Prefill::blank()
        };
    };
    if las.is_projected_metric()
        && let Some(code) = las.epsg()
        && usable(code)
    {
        return Prefill {
            selected: Some(code),
            a: format!("{}", centre[0].round()),
            b: format!("{}", centre[1].round()),
            ..Prefill::blank()
        };
    }
    let mut p = [centre];
    if Transformer::new(las, &Crs::wgs84())
        .transform(&mut p)
        .is_err()
    {
        return Prefill::blank();
    }
    let [lon, lat] = p[0];
    Prefill {
        selected: utm_epsg_for(lon, lat).ok(),
        mode: Mode::LatLon,
        a: format!("{lat:.7}"),
        b: format!("{lon:.7}"),
    }
}

/// Whether a cloud that has just been read must wait for the CRS dialog: the project
/// is new and empty, has no origin, and the cloud is not one the project names itself.
pub fn must_ask(blank: bool, has_origin: bool, restoring: bool) -> bool {
    blank && !has_origin && !restoring
}

/// The CRS list for `query` (a name, or a code with or without `EPSG:`), and the code
/// when the query is a full code that exists.
pub fn find(query: &str) -> (Vec<(u32, String)>, Option<u32>) {
    let q = query.trim();
    let q = match q.get(..5) {
        Some(p) if p.eq_ignore_ascii_case("epsg:") => q[5..].trim(),
        _ => q,
    };
    let hits = search(q, LIST_LIMIT);
    let code = q
        .parse::<u32>()
        .ok()
        .filter(|code| hits.iter().any(|(c, _)| c == code));
    (hits, code)
}

/// Whether a project can take the CRS the code names: projected, in metres.
pub fn usable(code: u32) -> bool {
    matches!(judge(Some(code), None), Verdict::Ok(_))
}

/// The CRS the code names, and whether a project can use it.
pub fn judge(code: Option<u32>, lonlat: Option<[f64; 2]>) -> Verdict {
    let Some(code) = code else {
        return Verdict::Empty;
    };
    let crs = match Crs::from_epsg(code) {
        Ok(crs) => crs,
        Err(e) => return Verdict::Unusable(e),
    };
    if crs.is_projected_metric() {
        Verdict::Ok(Box::new(crs))
    } else if crs.is_geographic() {
        let suggest = lonlat.and_then(|[lon, lat]| utm_epsg_for(lon, lat).ok());
        Verdict::Geographic { suggest }
    } else {
        Verdict::NotMetric
    }
}

// ponytail: a decimal comma is not read ("7,80"): it would be ambiguous with a comma
// between the two numbers. Ceiling: locales that type a comma need their own field.
fn parse_pair(a: &str, b: &str) -> Option<[f64; 2]> {
    let one = |s: &str| s.trim().parse::<f64>().ok().filter(|v| v.is_finite());
    Some([one(a)?, one(b)?])
}

/// The origin in `crs` metres, to whole metres like a LAS's.
pub fn origin_en(crs: &Crs, mode: Mode, a: &str, b: &str) -> Result<[f64; 2], OriginError> {
    let [a, b] = parse_pair(a, b).ok_or(OriginError::Invalid)?;
    let mut p = [[a, b]];
    if mode == Mode::LatLon {
        // The fields are (lat, lon); the transform takes (lon, lat).
        p = [[b, a]];
        Transformer::new(&Crs::wgs84(), crs)
            .transform(&mut p)
            .map_err(OriginError::Transform)?;
    }
    if !p[0].iter().all(|v| v.is_finite()) {
        return Err(OriginError::Transform(CrsError::NonFinite));
    }
    // `+ 0.0` turns -0.0 into 0.0.
    Ok(p[0].map(|v| v.round() + 0.0))
}

/// Longitude and latitude of the origin, when its CRS can say.
pub fn lonlat_of(o: &ProjectOrigin) -> Option<[f64; 2]> {
    let crs = Crs::from_epsg(o.epsg).ok()?;
    let mut p = [[o.origin[0], o.origin[1]]];
    Transformer::new(&crs, &Crs::wgs84())
        .transform(&mut p)
        .ok()?;
    Some(p[0])
}

/// The two field values of `from` in the meaning of `to`, for a CRS that is fine.
fn convert(crs: &Crs, from: Mode, to: Mode, a: &str, b: &str) -> Option<(String, String)> {
    let [x, y] = parse_pair(a, b)?;
    let wgs = Crs::wgs84();
    match (from, to) {
        (Mode::EastNorth, Mode::LatLon) => {
            let mut p = [[x, y]];
            Transformer::new(crs, &wgs).transform(&mut p).ok()?;
            Some((format!("{:.7}", p[0][1]), format!("{:.7}", p[0][0])))
        }
        (Mode::LatLon, Mode::EastNorth) => {
            let [e, n] = origin_en(crs, from, a, b).ok()?;
            Some((format!("{e}"), format!("{n}")))
        }
        _ => None,
    }
}

impl CrsDialog {
    /// A dialog for choosing.
    pub fn edit(start: Prefill, pending: Option<Pending>) -> Self {
        let mut d = CrsDialog {
            kind: Kind::Edit,
            query: start.selected.map_or_else(String::new, |c| c.to_string()),
            hits: Vec::new(),
            selected: start.selected,
            mode: start.mode,
            a: start.a,
            b: start.b,
            fixed: None,
            required: None,
            keeps_model: false,
            removable: false,
            pending,
        };
        d.hits = search(&d.query, LIST_LIMIT);
        d
    }

    /// A window that only tells: `Show` or `Refuse`.
    pub fn telling(kind: Kind) -> Self {
        let mut d = Self::edit(Prefill::blank(), None);
        d.kind = kind;
        d
    }

    /// New search text. A full code that exists is chosen.
    pub fn set_query(&mut self, query: &str) {
        self.query = query.to_owned();
        let (hits, code) = find(query);
        self.hits = hits;
        if code.is_some() {
            self.selected = code;
        }
    }

    /// A place to suggest a UTM zone for, as (lon, lat): the fields in latitude and
    /// longitude mode, or, for a geographic CRS, its own (x, y).
    fn lonlat(&self) -> Option<[f64; 2]> {
        if self.fixed.is_some() {
            return None;
        }
        let [a, b] = parse_pair(&self.a, &self.b)?;
        if self.mode == Mode::LatLon {
            return Some([b, a]);
        }
        let geographic = self
            .selected
            .and_then(|c| Crs::from_epsg(c).ok())
            .is_some_and(|c| c.is_geographic());
        geographic.then_some([a, b])
    }

    /// Takes the suggested UTM zone. The fields hold degrees, so they go on as
    /// latitude and longitude: they are never read as metres.
    pub fn apply_suggestion(&mut self, code: u32) {
        if self.mode != Mode::LatLon {
            // They were (x, y) of a geographic CRS, that is (lon, lat).
            std::mem::swap(&mut self.a, &mut self.b);
            self.mode = Mode::LatLon;
        }
        self.selected = Some(code);
    }

    /// Switches what the fields mean, converting them when the CRS and the numbers
    /// allow, and clearing them when not.
    pub fn set_mode(&mut self, mode: Mode) {
        if mode == self.mode {
            return;
        }
        let converted = match self.verdict() {
            Verdict::Ok(crs) => convert(&crs, self.mode, mode, &self.a, &self.b),
            _ => None,
        };
        (self.a, self.b) = converted.unwrap_or_default();
        self.mode = mode;
    }

    pub fn verdict(&self) -> Verdict {
        judge(self.selected, self.lonlat())
    }

    /// The origin to create the project with.
    pub fn resolve(&self) -> Result<ProjectOrigin, Problem> {
        if !matches!(self.kind, Kind::Edit) {
            return Err(Problem::Crs);
        }
        let Verdict::Ok(crs) = self.verdict() else {
            return Err(Problem::Crs);
        };
        if self.required.is_some_and(|c| self.selected != Some(c)) {
            return Err(Problem::Crs);
        }
        let [e, n] = match self.fixed {
            Some(en) => en,
            None => origin_en(&crs, self.mode, &self.a, &self.b).map_err(Problem::Origin)?,
        };
        Ok(ProjectOrigin {
            epsg: self.selected.expect("a verdict of Ok has a code"),
            origin: [e, n, 0.0],
        })
    }

    /// One frame of the window.
    pub fn show(&mut self, ctx: &egui::Context) -> Answer {
        let mut answer = Answer::Open;
        egui::Window::new(t("crs.title"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                answer = match self.kind {
                    Kind::Edit => self.edit_ui(ui),
                    Kind::Show(o) => Self::show_ui(ui, o),
                    Kind::Refuse(why) => {
                        ui.label(t(why));
                        Self::close_ui(ui)
                    }
                };
            });
        answer
    }

    fn show_ui(ui: &mut egui::Ui, o: ProjectOrigin) -> Answer {
        if let Ok(crs) = Crs::from_epsg(o.epsg) {
            ui.label(format!("EPSG:{} — {}", o.epsg, crs.name()));
        } else {
            ui.label(format!("EPSG:{}", o.epsg));
        }
        ui.label(tf(
            "crs.locked_origin",
            &[
                &format!("{:.3}", o.origin[0]),
                &format!("{:.3}", o.origin[1]),
            ],
        ));
        if let Some([lon, lat]) = lonlat_of(&o) {
            ui.label(tf(
                "crs.locked_lonlat",
                &[&format!("{lat:.7}"), &format!("{lon:.7}")],
            ));
        }
        Self::close_ui(ui)
    }

    fn close_ui(ui: &mut egui::Ui) -> Answer {
        if ui.button(t("dialog.close")).clicked() {
            Answer::Close
        } else {
            Answer::Open
        }
    }

    fn edit_ui(&mut self, ui: &mut egui::Ui) -> Answer {
        if let Some(pending) = &self.pending {
            ui.label(tf("crs.import_hint", &[&pending.file_name()]));
            ui.separator();
        }
        if self.keeps_model {
            ui.label(t("crs.keeps_model"));
            ui.separator();
        }
        ui.label(t("crs.search"));
        let mut query = self.query.clone();
        if ui.text_edit_singleline(&mut query).changed() {
            self.set_query(&query);
        }
        egui::ScrollArea::vertical()
            .max_height(140.0)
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
        ui.separator();
        let red = |ui: &mut egui::Ui, text: String| {
            ui.colored_label(crate::theme::colors(ui).error, text);
        };
        match self.verdict() {
            Verdict::Empty => {
                ui.weak(t("crs.none"));
            }
            Verdict::Ok(crs) => {
                ui.label(crs.name());
            }
            Verdict::Geographic { suggest } => {
                red(ui, t("crs.err_geographic").to_owned());
                if let Some(code) = suggest
                    && ui
                        .button(tf("crs.use_suggested", &[&format!("EPSG:{code}")]))
                        .clicked()
                {
                    self.apply_suggestion(code);
                }
            }
            Verdict::NotMetric => red(ui, t("crs.err_not_metric").to_owned()),
            Verdict::Unusable(e) => red(ui, tf("crs.err_unusable", &[&e])),
        }
        if let Some([e, n]) = self.fixed {
            ui.label(tf(
                "crs.locked_origin",
                &[&format!("{e:.3}"), &format!("{n:.3}")],
            ));
            ui.label(t("crs.origin_from_clouds"));
        } else {
            for (mode, key) in [
                (Mode::EastNorth, "crs.mode_en"),
                (Mode::LatLon, "crs.mode_latlon"),
            ] {
                if ui.radio(self.mode == mode, t(key)).clicked() {
                    self.set_mode(mode);
                }
            }
            ui.horizontal(|ui| {
                let a = ui.add(egui::TextEdit::singleline(&mut self.a).desired_width(120.0));
                let b = ui.add(egui::TextEdit::singleline(&mut self.b).desired_width(120.0));
                if a.changed() || b.changed() {}
            });
        }
        if let Some(c) = self.required
            && self.selected != Some(c)
        {
            red(ui, tf("crs.err_cloud", &[&c]));
        }
        let resolved = self.resolve();
        match &resolved {
            Err(Problem::Origin(OriginError::Invalid)) => red(ui, t("crs.err_origin").to_owned()),
            Err(Problem::Origin(OriginError::Transform(e))) => {
                red(ui, tf("crs.err_origin_transform", &[e]));
            }
            _ => {}
        }
        let mut answer = Answer::Open;
        ui.horizontal(|ui| {
            let ok = ui.add_enabled(resolved.is_ok(), egui::Button::new(t("dialog.ok")));
            if ok.clicked()
                && let Ok(origin) = resolved
            {
                answer = Answer::Accept(origin);
            }
            if self.removable && ui.button(t("crs.remove")).clicked() {
                answer = Answer::Remove;
            }
            if ui.button(t("dialog.cancel")).clicked() {
                answer = Answer::Cancel;
            }
        });
        answer
    }
}

/// What the status bar needs to turn a project-local point into coordinates. Built
/// once per project CRS.
pub struct Readout {
    pub epsg: u32,
    pub name: String,
    wgs84: Option<Transformer>,
}

impl Readout {
    pub fn new(epsg: u32) -> Self {
        match Crs::from_epsg(epsg) {
            Ok(crs) => Readout {
                epsg,
                name: crs.name().to_owned(),
                wgs84: Some(Transformer::new(&crs, &Crs::wgs84())),
            },
            Err(_) => Readout {
                epsg,
                name: format!("EPSG:{epsg}"),
                wgs84: None,
            },
        }
    }
}

/// The coordinates of a project-local point, as the status bar writes them.
///
/// Frame of the points (found by reading `tools`): `Hit.snap.position` is
/// project-local, that is, relative to the project origin: `Scene::resolve` adds
/// the tile center (`TileKey::center`, `tools/src/lib.rs`) to what Hew answers in
/// the tile's own frame, and a cloud's point (`Hit.cloud`) comes from
/// `CloudSet::pick`, in `world - clouds.frame + cloud offset`, where `frame` is the
/// origin's XY and Z once the project has one. So `origin + position` is the world
/// point in the project CRS (`ProjectOrigin::to_world`); the cloud's own moves are
/// part of what is shown.
///
/// With an origin: `E N Z` in the project CRS and, when the CRS can say, latitude and
/// longitude. Without one: `x y z` in local metres.
// ponytail: always metres, whatever the display unit of lengths. Ceiling: a map
// readout in feet needs the unit chosen apart from the lengths.
pub fn label(local: [f64; 3], origin: Option<&ProjectOrigin>, readout: Option<&Readout>) -> String {
    // No "-0.000": round to the millimetre first, and `+ 0.0` turns -0.0 into 0.0.
    let f = |v: f64| format!("{:.3}", (v * 1000.0).round() / 1000.0 + 0.0);
    let Some(o) = origin else {
        return tf(
            "status.coord_local",
            &[&f(local[0]), &f(local[1]), &f(local[2])],
        );
    };
    let w: [f64; 3] = std::array::from_fn(|k| local[k] + o.origin[k]);
    let world = tf("status.coord_world", &[&f(w[0]), &f(w[1]), &f(w[2])]);
    let mut p = [[w[0], w[1]]];
    let wgs = readout
        .filter(|r| r.epsg == o.epsg)
        .and_then(|r| r.wgs84.as_ref())
        .filter(|tr| tr.transform(&mut p).is_ok());
    match wgs {
        Some(_) => format!(
            "{world}  {}",
            tf(
                "status.coord_lonlat",
                &[&format!("{:.7}", p[0][1]), &format!("{:.7}", p[0][0])]
            )
        ),
        None => world,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dialog the way a chosen code and an E, N centre fill it.
    fn dialog(selected: Option<u32>, centre: Option<[f64; 2]>) -> CrsDialog {
        let [a, b] = centre.map_or([String::new(), String::new()], |c| {
            c.map(|v| format!("{v}"))
        });
        CrsDialog::edit(
            Prefill {
                selected,
                a,
                b,
                ..Prefill::blank()
            },
            None,
        )
    }

    /// Yogyakarta.
    const LON: f64 = 110.36;
    const LAT: f64 = -7.80;

    #[test]
    fn a_projected_metric_crs_is_ok() {
        let Verdict::Ok(crs) = judge(Some(32749), None) else {
            panic!("32749 is projected in metres");
        };
        assert_eq!(crs.epsg(), Some(32749));
    }

    #[test]
    fn a_geographic_crs_is_refused_with_its_utm_zone() {
        let Verdict::Geographic { suggest } = judge(Some(4326), Some([LON, LAT])) else {
            panic!("4326 is geographic");
        };
        assert_eq!(suggest, Some(32749));
        let Verdict::Geographic { suggest } = judge(Some(4326), None) else {
            panic!("4326 is geographic");
        };
        assert_eq!(suggest, None);
    }

    #[test]
    fn a_crs_in_feet_is_refused() {
        assert!(matches!(judge(Some(2263), None), Verdict::NotMetric));
    }

    #[test]
    fn unknown_and_empty_codes() {
        assert!(matches!(
            judge(Some(99_999), None),
            Verdict::Unusable(CrsError::UnknownEpsg(99_999))
        ));
        assert!(matches!(judge(None, None), Verdict::Empty));
    }

    #[test]
    fn lon_lat_becomes_whole_metres_in_the_chosen_crs() {
        let crs = Crs::from_epsg(32749).unwrap();
        let [e, n] = origin_en(&crs, Mode::LatLon, "-7.80", "110.36").unwrap();
        let mut raw = [[LON, LAT]];
        Transformer::new(&Crs::wgs84(), &crs)
            .transform(&mut raw)
            .unwrap();
        // Rounding moves it by at most half a metre per axis; nothing else may.
        assert!((e - raw[0][0]).abs() <= 0.5 + 1e-3, "{e} vs {}", raw[0][0]);
        assert!((n - raw[0][1]).abs() <= 0.5 + 1e-3, "{n} vs {}", raw[0][1]);
        assert!((e - e.round()).abs() < 1e-9 && (n - n.round()).abs() < 1e-9);
        // Yogyakarta lies in UTM 49S around 4.4e5 E, 9.14e6 N.
        assert!((4.0e5..4.8e5).contains(&e) && (9.1e6..9.2e6).contains(&n));
    }

    #[test]
    fn east_north_is_taken_as_typed_and_rounded() {
        let crs = Crs::from_epsg(32749).unwrap();
        let [e, n] = origin_en(&crs, Mode::EastNorth, " 434000.4 ", "9138000.6").unwrap();
        assert!((e - 434_000.0).abs() < 1e-9 && (n - 9_138_001.0).abs() < 1e-9);
    }

    #[test]
    fn bad_origin_text_is_refused() {
        let crs = Crs::from_epsg(32749).unwrap();
        for (a, b) in [("", "1"), ("x", "1"), ("1", "inf"), ("NaN", "1")] {
            assert_eq!(
                origin_en(&crs, Mode::EastNorth, a, b),
                Err(OriginError::Invalid),
                "{a:?} {b:?}"
            );
        }
        // Latitude beyond the pole is a transform error, not a number.
        assert!(matches!(
            origin_en(&crs, Mode::LatLon, "95", "110"),
            Err(OriginError::Transform(_))
        ));
    }

    #[test]
    fn typing_a_full_code_selects_it() {
        let mut d = dialog(None, Some([434_000.0, 9_138_000.0]));
        d.set_query("EPSG:32749");
        assert_eq!(d.selected, Some(32749));
        d.set_query("32750");
        assert_eq!(d.selected, Some(32750));
        // A name does not choose anything by itself.
        d.set_query("utm zone 49");
        assert_eq!(d.selected, Some(32750));
        assert!(!d.hits.is_empty());
    }

    #[test]
    fn the_dialog_resolves_only_a_valid_choice() {
        let mut d = dialog(None, Some([434_000.0, 9_138_000.0]));
        assert_eq!(d.resolve(), Err(Problem::Crs));
        d.selected = Some(4326);
        assert_eq!(d.resolve(), Err(Problem::Crs));
        d.selected = Some(32749);
        let o = d.resolve().unwrap();
        assert_eq!(o.epsg, 32749);
        assert!((o.origin[0] - 434_000.0).abs() < 1e-9);
        assert!(o.origin[2].abs() < 1e-12);
        d.a = "x".into();
        assert_eq!(d.resolve(), Err(Problem::Origin(OriginError::Invalid)));
    }

    #[test]
    fn a_geographic_choice_suggests_the_zone_of_the_fields() {
        // As (x, y) of a geographic CRS, the fields are (lon, lat).
        let d = dialog(Some(4326), Some([LON, LAT]));
        assert!(matches!(
            d.verdict(),
            Verdict::Geographic {
                suggest: Some(32749)
            }
        ));
        // In latitude, longitude mode they are (lat, lon).
        let mut d2 = dialog(Some(4326), Some([LAT, LON]));
        d2.mode = Mode::LatLon;
        assert!(matches!(
            d2.verdict(),
            Verdict::Geographic {
                suggest: Some(32749)
            }
        ));
    }

    /// Item 1: degrees are never read as metres after taking the suggestion.
    #[test]
    fn taking_the_suggestion_keeps_degrees_as_latitude_and_longitude() {
        let mut d = dialog(Some(4326), Some([LON, LAT]));
        d.apply_suggestion(32749);
        assert_eq!(d.mode, Mode::LatLon);
        assert_eq!(d.selected, Some(32749));
        assert_eq!((d.a.as_str(), d.b.as_str()), ("-7.8", "110.36"));
        let o = d.resolve().unwrap();
        assert_eq!(o.epsg, 32749);
        assert!((4.2e5..4.4e5).contains(&o.origin[0]), "{o:?}");
        assert!((9.13e6..9.15e6).contains(&o.origin[1]), "{o:?}");
        // From latitude, longitude mode they stay as they are.
        let mut d = dialog(Some(4326), Some([LAT, LON]));
        d.mode = Mode::LatLon;
        d.apply_suggestion(32749);
        assert_eq!((d.a.as_str(), d.b.as_str()), ("-7.8", "110.36"));
    }

    /// Item 9: latitude first, and the other way round is refused, not accepted.
    #[test]
    fn latitude_comes_first_and_swapped_input_is_refused() {
        let crs = Crs::from_epsg(32749).unwrap();
        let [e, n] = origin_en(&crs, Mode::LatLon, "-7.80", "110.36").unwrap();
        let mut want = [[LON, LAT]];
        Transformer::new(&Crs::wgs84(), &crs)
            .transform(&mut want)
            .unwrap();
        assert!((e - want[0][0]).abs() <= 1.0, "{e} vs {}", want[0][0]);
        assert!((n - want[0][1]).abs() <= 1.0, "{n} vs {}", want[0][1]);
        assert!((4.2e5..4.4e5).contains(&e) && (9.13e6..9.15e6).contains(&n));
        assert!(matches!(
            origin_en(&crs, Mode::LatLon, "110.36", "-7.80"),
            Err(OriginError::Transform(CrsError::OutOfRange))
        ));
    }

    /// Item 10: the toggle converts what is there, or clears it.
    #[test]
    fn the_mode_toggle_converts_or_clears() {
        let mut d = dialog(Some(32749), Some([434_000.0, 9_138_000.0]));
        d.set_mode(Mode::LatLon);
        let lat: f64 = d.a.parse().unwrap();
        let lon: f64 = d.b.parse().unwrap();
        assert!((-8.3..-7.3).contains(&lat) && (109.9..110.9).contains(&lon));
        assert_eq!(d.a.split('.').nth(1).unwrap().len(), 7);
        d.set_mode(Mode::EastNorth);
        assert_eq!((d.a.as_str(), d.b.as_str()), ("434000", "9138000"));
        // No valid CRS, or numbers that do not parse: cleared.
        d.selected = Some(4326);
        d.set_mode(Mode::LatLon);
        assert_eq!((d.a.as_str(), d.b.as_str()), ("", ""));
        let mut d = dialog(Some(32749), Some([1.0, 2.0]));
        d.a = "abc".into();
        d.set_mode(Mode::LatLon);
        assert_eq!((d.a.as_str(), d.b.as_str()), ("", ""));
    }

    #[test]
    fn a_show_dialog_resolves_nothing() {
        let mut d = CrsDialog::telling(Kind::Refuse("crs.wait_cloud"));
        d.selected = Some(32749);
        d.a = "434000".into();
        d.b = "9138000".into();
        assert_eq!(d.resolve(), Err(Problem::Crs));
    }

    #[test]
    fn the_epsg_prefix_is_read_in_any_case() {
        let mut d = dialog(None, None);
        for q in ["epsg:32749", "Epsg: 32749", "EPSG:32749"] {
            d.selected = None;
            d.set_query(q);
            assert_eq!(d.selected, Some(32749), "{q}");
        }
        // Not a boundary of its characters: no panic.
        d.set_query("ééééé");
    }

    #[test]
    fn a_non_finite_result_is_refused() {
        let crs = Crs::from_epsg(32749).unwrap();
        // The text "1e999" parses as infinity: not a number to take.
        assert_eq!(
            origin_en(&crs, Mode::EastNorth, "1e999", "1"),
            Err(OriginError::Invalid)
        );
        let [e, _] = origin_en(&crs, Mode::EastNorth, "-0.2", "1").unwrap();
        assert!(e.is_sign_positive(), "no -0");
    }

    /// The decision that makes a first LAS ask instead of creating the origin.
    #[test]
    fn a_first_las_asks_only_in_a_new_empty_project() {
        assert!(must_ask(true, false, false));
        // Work already there, an origin already there, or a cloud the project names.
        assert!(!must_ask(false, false, false));
        assert!(!must_ask(true, true, false));
        assert!(!must_ask(true, false, true));
    }

    fn utm49s() -> ProjectOrigin {
        ProjectOrigin {
            epsg: 32749,
            origin: [434_000.0, 9_138_000.0, 0.0],
        }
    }

    #[test]
    fn the_label_with_an_origin_has_the_crs_and_wgs84() {
        let o = utm49s();
        let r = Readout::new(o.epsg);
        assert_eq!(r.name, "WGS 84 / UTM zone 49S");
        let text = label([1.0, 2.0, 3.0], Some(&o), Some(&r));
        assert!(
            text.starts_with("E 434001.000  N 9138002.000  Z 3.000  "),
            "{text}"
        );
        // "lat°, lon°": both with 7 decimals, at Yogyakarta.
        let tail = text.rsplit("  ").next().unwrap();
        let (lat, lon) = tail.trim_end_matches('°').split_once("°, ").unwrap();
        for part in [lat, lon] {
            assert_eq!(part.split('.').nth(1).unwrap().len(), 7, "{tail}");
        }
        let (lat, lon): (f64, f64) = (lat.parse().unwrap(), lon.parse().unwrap());
        assert!(
            (lat + 7.8).abs() < 0.5 && (lon - 110.4).abs() < 0.5,
            "{tail}"
        );
    }

    #[test]
    fn a_readout_of_another_crs_is_not_used() {
        let o = utm49s();
        let other = Readout::new(32750);
        assert_eq!(
            label([0.0; 3], Some(&o), Some(&other)),
            "E 434000.000  N 9138000.000  Z 0.000"
        );
    }

    #[test]
    fn the_label_without_an_origin_is_local() {
        assert_eq!(
            label([1.0, -2.5, 0.0], None, None),
            "x 1.000  y -2.500  z 0.000"
        );
    }

    #[test]
    fn a_failed_transform_leaves_only_e_n_z() {
        let o = utm49s();
        let r = Readout::new(o.epsg);
        let text = label([f64::NAN, 0.0, 0.0], Some(&o), Some(&r));
        assert!(text.starts_with("E NaN") && !text.contains('°'), "{text}");
        // A CRS the table does not know: no WGS84 either.
        let unknown = Readout::new(99_999);
        let text = label([0.0; 3], Some(&o), Some(&unknown));
        assert_eq!(text, "E 434000.000  N 9138000.000  Z 0.000");
    }

    fn header(crs: Option<Crs>, min: [f64; 2], max: [f64; 2]) -> LasHeader {
        LasHeader {
            crs,
            crs_error: None,
            min: [min[0], min[1], 0.0],
            max: [max[0], max[1], 10.0],
            points: 10,
        }
    }

    #[test]
    fn a_geographic_las_suggests_its_utm_zone_in_latitude_and_longitude() {
        let h = header(
            Some(Crs::from_epsg(4326).unwrap()),
            [110.36, -7.81],
            [110.37, -7.80],
        );
        let p = prefill(&h);
        assert_eq!(p.selected, Some(32749));
        assert_eq!(p.mode, Mode::LatLon);
        // Latitude first, at the middle of the box.
        assert_eq!((p.a.as_str(), p.b.as_str()), ("-7.8050000", "110.3650000"));
        // And it resolves, to whole metres, without any more typing.
        let mut d = CrsDialog::edit(p, None);
        assert!(matches!(d.verdict(), Verdict::Ok(_)));
        let o = d.resolve().unwrap();
        assert_eq!(o.epsg, 32749);
        assert!((4.2e5..4.4e5).contains(&o.origin[0]), "{o:?}");
        d.set_mode(Mode::EastNorth);
        assert!(d.a.parse::<f64>().is_ok());
    }

    #[test]
    fn a_projected_las_in_metres_chooses_itself_and_offers_its_centre() {
        let h = header(
            Some(Crs::from_epsg(32748).unwrap()),
            [710_000.0, 9_316_000.0],
            [710_041.0, 9_316_039.0],
        );
        let p = prefill(&h);
        assert_eq!(p.selected, Some(32748));
        assert_eq!(p.mode, Mode::EastNorth);
        assert_eq!((p.a.as_str(), p.b.as_str()), ("710021", "9316020"));
    }

    #[test]
    fn a_las_without_a_crs_chooses_nothing() {
        let h = header(None, [710_000.0, 9_316_000.0], [710_040.0, 9_316_040.0]);
        let p = prefill(&h);
        assert_eq!(p.selected, None);
        assert_eq!(p.mode, Mode::EastNorth);
        assert_eq!((p.a.as_str(), p.b.as_str()), ("710020", "9316020"));
        assert!(CrsDialog::edit(p, None).resolve().is_err());
    }

    #[test]
    fn feet_are_treated_like_degrees() {
        // NAD83 / New York Long Island (ftUS): a place in New York, not metres.
        let h = header(
            Some(Crs::from_epsg(2263).unwrap()),
            [980_000.0, 190_000.0],
            [981_000.0, 191_000.0],
        );
        let p = prefill(&h);
        assert_eq!(p.mode, Mode::LatLon);
        assert_eq!(p.selected, Some(32618));
        let lat: f64 = p.a.parse().unwrap();
        let lon: f64 = p.b.parse().unwrap();
        assert!((40.0..41.5).contains(&lat) && (-75.0..-73.0).contains(&lon));
    }

    #[test]
    fn a_box_that_cannot_be_placed_prefills_nothing() {
        let h = header(
            Some(Crs::from_epsg(4326).unwrap()),
            [110.0, 95.0],
            [110.0, 99.0],
        );
        assert_eq!(prefill(&h), Prefill::blank());
    }
}
