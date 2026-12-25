//! Building footprint import: the window that asks how, the work of turning what
//! the file holds into prisms, the words that report it, and the attributes the
//! Entity Info panel lists. Everything but `ImportDialog::show` is plain logic that
//! tests run without a GPU. Reading and placing the polygons lives in `wangungis-io`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use eframe::egui;
use kernel::{AttrTarget, AttrValue, Document, EntityRef, NodeId};
use wangungis_geo::{Crs, CrsError};
use wangungis_i18n::{t, tf};
use wangungis_io::{Field, Footprint, HeightRule, SkipReason, Source, to_local};
use wangungis_lod::Surface;
use wangungis_scene::{NS, ProjectOrigin};
use wangungis_tools::vcb::{self, Vcb};
use wangungis_tools::{EditError, Prism};

use super::crs;

/// Height used when the user has not typed one (m).
const DEFAULT_HEIGHT_M: &str = "3";
/// Attribute names that usually hold a building's height, best first.
const HEIGHT_NAMES: [&str; 5] = ["height", "tinggi", "h", "building_height", "measuredheight"];
/// Attribute names that usually hold a building's identifier, best first.
const ID_NAMES: [&str; 3] = ["id", "gml_id", "fid"];

/// What the import needs once the user has answered: everything but where it goes.
pub struct Job {
    /// The file's name, for messages.
    pub name: String,
    pub source: Source,
    /// The CRS of the file's coordinates: its own, or the one the user named.
    pub from: Crs,
    pub rule: HeightRule,
    pub id_field: Option<String>,
    /// The file, which a layer is read from again.
    pub path: PathBuf,
    /// A flat layer (LOD 0) rather than buildings.
    pub layer: bool,
}

impl Job {
    /// The box of every outer ring, in the file's CRS. `None`: no footprint.
    pub fn bbox(&self) -> Option<([f64; 2], [f64; 2])> {
        let mut points = self
            .source
            .footprints
            .iter()
            .flat_map(|f| f.outer.iter().copied())
            .filter(|p| p[0].is_finite() && p[1].is_finite());
        let first = points.next()?;
        Some(points.fold((first, first), |(lo, hi), p| {
            (
                [lo[0].min(p[0]), lo[1].min(p[1])],
                [hi[0].max(p[0]), hi[1].max(p[1])],
            )
        }))
    }
}

/// The first of `wanted` (in that order) that `names` has, in any case.
pub fn preselect(names: &[String], wanted: &[&str]) -> Option<String> {
    wanted
        .iter()
        .find_map(|w| names.iter().find(|n| n.eq_ignore_ascii_case(w)))
        .cloned()
}

/// Why the dialog's OK is off.
#[derive(Debug, PartialEq)]
pub enum Problem {
    /// The file holds no polygon to import.
    Nothing,
    /// No CRS, or one that does not exist.
    Crs,
    /// A DXF, whose unit scale gives metres, with a CRS that is not projected in metres.
    DxfCrs,
    /// The height is not a number above 0.
    Height,
    /// A layer is read again from the file alone, so a DXF keeps the unit it states.
    LayerUnit,
}

/// What a frame of the dialog decided.
pub enum Answer {
    Open,
    Accept(Box<Job>),
    Cancel,
}

/// The window that asks how a footprint file comes in.
pub struct ImportDialog {
    name: String,
    source: Source,
    query: String,
    hits: Vec<(u32, String)>,
    /// The EPSG the user names, for a file that names none.
    pub selected: Option<u32>,
    /// The attribute with the height; `None`: one height for all.
    pub height_field: Option<String>,
    /// Typed: the fixed height, or the one for footprints without a usable attribute.
    pub height_text: String,
    pub id_field: Option<String>,
    /// Meters per drawing unit, asked for a DXF only (`None`: not asked).
    pub unit_m: Option<f64>,
    /// A DXF that did not say its unit, so `unit_m` is a guess.
    unit_unknown: bool,
    /// Where the file is; the app sets it.
    pub path: PathBuf,
    /// Import as a layer (LOD 0); off, as buildings.
    pub layer: bool,
}

/// The drawing units a DXF can be read in: symbol and meters per unit.
const UNITS: [(&str, f64); 5] = [
    ("m", 1.0),
    ("cm", 0.01),
    ("mm", 0.001),
    ("ft", 0.3048),
    ("in", 0.0254),
];

impl ImportDialog {
    /// `project_epsg`: the CRS of the open project, offered for a file with none.
    pub fn new(name: String, source: Source, project_epsg: Option<u32>) -> Self {
        let selected = project_epsg.filter(|c| Crs::from_epsg(*c).is_ok());
        let query = selected.map_or_else(String::new, |c| c.to_string());
        let (hits, _) = crs::find(&query);
        let dxf = name.to_ascii_lowercase().ends_with(".dxf");
        ImportDialog {
            unit_m: dxf.then(|| source.unit_m.unwrap_or(1.0)),
            unit_unknown: dxf && source.unit_m.is_none(),
            height_field: preselect(&source.field_names, &HEIGHT_NAMES),
            id_field: preselect(&source.field_names, &ID_NAMES),
            name,
            source,
            query,
            hits,
            selected,
            height_text: DEFAULT_HEIGHT_M.into(),
            path: PathBuf::new(),
            layer: false,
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

    /// The height typed, in metres: a number above 0 (`2,5` reads as 2.5).
    pub fn height(&self) -> Option<f64> {
        match vcb::parse(&self.height_text)? {
            Vcb::One(h) if h.is_finite() && h > 0.0 => Some(h),
            _ => None,
        }
    }

    /// The CRS of the file's coordinates: its own, else the one named. `None`: none
    /// chosen yet.
    fn chosen(&self) -> Option<Result<Crs, CrsError>> {
        match &self.source.crs {
            Some(crs) => Some(Ok(crs.clone())),
            None => self.selected.map(Crs::from_epsg),
        }
    }

    /// Whether the import can go ahead, or what is still missing. Cheap: runs every frame.
    pub fn validate(&self) -> Result<(), Problem> {
        if self.source.footprints.is_empty() {
            return Err(Problem::Nothing);
        }
        let Some(Ok(crs)) = self.chosen() else {
            return Err(Problem::Crs);
        };
        if self.unit_m.is_some() && !crs.is_projected_metric() {
            return Err(Problem::DxfCrs);
        }
        if self.layer {
            let stated = self.source.unit_m.unwrap_or(1.0);
            return match self.unit_m {
                Some(unit) if unit.to_bits() != stated.to_bits() => Err(Problem::LayerUnit),
                _ => Ok(()),
            };
        }
        self.height().map(|_| ()).ok_or(Problem::Height)
    }

    /// The job, with the file's data moved into it (the dialog is left empty, so call
    /// this only on OK). On `Err` nothing is moved.
    pub fn take_job(&mut self) -> Result<Job, Problem> {
        self.validate()?;
        let Some(Ok(from)) = self.chosen() else {
            return Err(Problem::Crs);
        };
        // A layer has no heights to ask for.
        let default = match self.height() {
            Some(h) => h,
            None if self.layer => 0.0,
            None => return Err(Problem::Height),
        };
        let rule = match &self.height_field {
            Some(name) => HeightRule::Attr {
                name: name.clone(),
                default,
            },
            None => HeightRule::Fixed(default),
        };
        if let Some(unit) = self.unit_m {
            self.source.scale(unit);
        }
        let source = std::mem::replace(
            &mut self.source,
            Source {
                crs: None,
                crs_error: None,
                footprints: Vec::new(),
                skipped: Vec::new(),
                field_names: Vec::new(),
                unit_m: None,
            },
        );
        Ok(Job {
            name: self.name.clone(),
            source,
            from,
            rule,
            id_field: self.id_field.clone(),
            path: self.path.clone(),
            layer: self.layer,
        })
    }

    /// One frame of the window.
    pub fn show(&mut self, ctx: &egui::Context) -> Answer {
        let mut answer = Answer::Open;
        egui::Window::new(t("dialog.footprint_title"))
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
        ui.label(tf(
            "footprint.counts",
            &[&self.source.footprints.len(), &self.source.skipped.len()],
        ));
        ui.separator();
        match &self.source.crs {
            Some(crs) => {
                let label = crs.epsg().map_or_else(
                    || crs.name().to_owned(),
                    |e| format!("{} (EPSG:{e})", crs.name()),
                );
                ui.label(tf("footprint.crs_label", &[&label]));
            }
            None => {
                match &self.source.crs_error {
                    Some(why) => red(ui, tf("footprint.crs_error", &[why])),
                    None => red(ui, t("footprint.crs_missing").to_owned()),
                }
                self.crs_picker(ui);
            }
        }
        if let Some(unit) = &mut self.unit_m {
            let shown = UNITS.iter().find(|u| u.1.to_bits() == unit.to_bits());
            egui::ComboBox::from_label(t("footprint.unit"))
                .selected_text(shown.map_or("", |u| u.0))
                .show_ui(ui, |ui| {
                    for (name, m) in UNITS {
                        ui.selectable_value(unit, m, name);
                    }
                });
            if self.unit_unknown {
                ui.weak(t("footprint.unit_unknown"));
            }
        }
        ui.separator();
        ui.radio_value(&mut self.layer, false, t("footprint.as_buildings"));
        ui.radio_value(&mut self.layer, true, t("footprint.as_layer"));
        // A layer is flat and holds no attributes.
        let buildings = !self.layer;
        ui.add_enabled_ui(buildings, |ui| self.building_options(ui));
        let valid = self.validate();
        if valid == Err(Problem::Nothing) {
            red(ui, t("footprint.none").to_owned());
        }
        if valid == Err(Problem::DxfCrs) {
            red(ui, t("footprint.dxf_crs").to_owned());
        }
        if valid == Err(Problem::LayerUnit) {
            red(ui, t("footprint.layer_unit").to_owned());
        }
        ui.separator();
        let mut answer = Answer::Open;
        ui.horizontal(|ui| {
            let ok = ui.add_enabled(valid.is_ok(), egui::Button::new(t("dialog.ok")));
            if ok.clicked()
                && let Ok(job) = self.take_job()
            {
                answer = Answer::Accept(Box::new(job));
            }
            if ui.button(t("dialog.cancel")).clicked() {
                answer = Answer::Cancel;
            }
        });
        answer
    }

    /// Height and ID, which only buildings have.
    fn building_options(&mut self, ui: &mut egui::Ui) {
        egui::ComboBox::from_label(t("footprint.height"))
            .selected_text(
                self.height_field
                    .clone()
                    .unwrap_or_else(|| t("footprint.height_fixed").to_owned()),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.height_field, None, t("footprint.height_fixed"));
                for name in &self.source.field_names {
                    ui.selectable_value(&mut self.height_field, Some(name.clone()), name);
                }
            });
        ui.horizontal(|ui| {
            ui.label(t("footprint.height_default"));
            ui.add(egui::TextEdit::singleline(&mut self.height_text).desired_width(70.0));
        });
        if self.height().is_none() {
            ui.colored_label(crate::theme::colors(ui).error, t("footprint.height_bad"));
        }
        egui::ComboBox::from_label(t("footprint.id"))
            .selected_text(
                self.id_field
                    .clone()
                    .unwrap_or_else(|| t("footprint.id_none").to_owned()),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.id_field, None, t("footprint.id_none"));
                for name in &self.source.field_names {
                    ui.selectable_value(&mut self.id_field, Some(name.clone()), name);
                }
            });
    }

    /// The EPSG search, for a file that names no CRS.
    fn crs_picker(&mut self, ui: &mut egui::Ui) {
        ui.label(t("crs.search"));
        let mut query = self.query.clone();
        if ui.text_edit_singleline(&mut query).changed() {
            self.set_query(&query);
        }
        egui::ScrollArea::vertical()
            .id_salt("footprint-crs")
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

// ---------------------------------------------------------------- placing

/// The footprints of a job placed in a project, ready for `Scene::add_footprints`.
pub struct Built {
    pub prisms: Vec<Prism>,
    /// Per prism: whether it took the default height, for want of a usable attribute.
    pub defaulted: Vec<bool>,
    /// Catalog key of why each footprint that did not make it was left out.
    pub skipped: Vec<&'static str>,
}

/// Moves the job's footprints to the local meters of `origin`, and gives each its
/// height and attributes: `lod` 1, `class` Building, `height_m`, `id` when an ID field
/// is chosen and the footprint has it, and every attribute of the file as `attr.<name>`.
pub fn build(job: &Job, origin: &ProjectOrigin) -> Built {
    let (local, skipped) = to_local(&job.source, &job.from, origin);
    let mut built = Built {
        prisms: Vec::with_capacity(local.len()),
        defaulted: Vec::new(),
        skipped: job
            .source
            .skipped
            .iter()
            .chain(&skipped)
            .map(|(_, why)| skip_key(*why))
            .collect(),
    };
    for fp in local {
        let (height, defaulted) = fp.height(&job.rule);
        built.defaulted.push(defaulted);
        built.prisms.push(Prism {
            attrs: attrs(&fp, height, job.id_field.as_deref()),
            outer: fp.outer,
            holes: fp.holes,
            height,
        });
    }
    built
}

fn attrs(fp: &Footprint, height: f64, id_field: Option<&str>) -> Vec<(String, AttrValue)> {
    let mut out = vec![
        ("lod".to_owned(), AttrValue::Int(1)),
        ("class".to_owned(), AttrValue::Text("Building".into())),
        ("height_m".to_owned(), AttrValue::Float(height)),
    ];
    let find = |name: &str| fp.fields.iter().find(|(k, _)| k == name).map(|(_, v)| v);
    if let Some(field) = id_field
        .and_then(find)
        .filter(|f| !matches!(f, Field::Number(n) if !n.is_finite()))
    {
        out.push(("id".to_owned(), AttrValue::Text(field_text(field))));
    }
    for (name, field) in &fp.fields {
        let value = match field {
            Field::Text(s) => AttrValue::Text(s.clone()),
            // Hew refuses a non-finite number, and with it the whole building.
            Field::Number(n) if !n.is_finite() => continue,
            Field::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e18 => AttrValue::Int(*n as i64),
            Field::Number(n) => AttrValue::Float(*n),
            Field::Bool(b) => AttrValue::Bool(*b),
        };
        out.push((format!("attr.{name}"), value));
    }
    out
}

/// A field as text: a whole number without `.0`.
fn field_text(field: &Field) -> String {
    match field {
        Field::Text(s) => s.clone(),
        Field::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e18 => format!("{}", *n as i64),
        Field::Number(n) => n.to_string(),
        Field::Bool(b) => b.to_string(),
    }
}

/// Catalog key of the words for a footprint left out for `why`. Each is a sentence
/// part with the count as `{0}`.
pub fn skip_key(why: SkipReason) -> &'static str {
    match why {
        SkipReason::NotPolygon => "footprint.skip_not_polygon",
        SkipReason::Empty => "footprint.skip_empty",
        SkipReason::Degenerate => "footprint.skip_degenerate",
        SkipReason::OutOfProject => "footprint.skip_out_of_project",
        SkipReason::Transform => "footprint.skip_transform",
    }
}

/// The same for a prism the scene refused.
pub fn refused_key(e: &EditError) -> &'static str {
    match e {
        EditError::OutOfProject => "footprint.skip_out_of_project",
        _ => "footprint.skip_refused",
    }
}

/// What the status bar says after an import: how many buildings came in and how many
/// did not, and for the latter how many for each reason.
pub fn report(added: usize, skipped: &[&'static str], defaulted: usize) -> String {
    let mut text = tf("footprint.added", &[&added, &skipped.len()]);
    if defaulted > 0 {
        text.push(' ');
        text.push_str(&tf("footprint.used_default", &[&defaulted]));
    }
    if !skipped.is_empty() {
        let mut per: BTreeMap<&str, usize> = BTreeMap::new();
        for key in skipped {
            *per.entry(key).or_default() += 1;
        }
        let list: Vec<String> = per.into_iter().map(|(k, n)| tf(k, &[&n])).collect();
        text.push(' ');
        text.push_str(&tf("footprint.skip_detail", &[&list.join("; ")]));
    }
    text
}

// ---------------------------------------------------------------- Entity Info

/// The `wangungis` attributes of a top-level node as (key, value) lines, in key
/// order, then for a `Building` (by class, or by having a window or a door) one
/// more line: how many of its faces are ground, wall and roof, and how many are
/// windows and doors if any (the rule of the CityJSON semantics). Nothing for a
/// node that has neither.
pub fn entity_rows(doc: &Document, node: NodeId) -> Vec<(String, String)> {
    let entity = match node {
        NodeId::Object(o) => EntityRef::Object(o),
        NodeId::Group(g) => EntityRef::Group(g),
        NodeId::Instance(i) => EntityRef::Instance(i),
    };
    let dict = doc.attr_get(&AttrTarget::Entity(entity)).ok().flatten();
    let keys = dict.as_ref().and_then(|d| d.get(NS));
    let mut rows: Vec<(String, String)> = keys
        .into_iter()
        .flatten()
        .map(|(k, v)| (k.clone(), show(v)))
        .collect();
    let attr = |k: &str| keys.and_then(|keys| keys.get(k));
    let building = matches!(attr("class"), Some(AttrValue::Text(c)) if c == "Building");
    if let NodeId::Object(id) = node
        && let Some(obj) = doc.object(id)
    {
        let (mut walls, mut windows, mut doors) = (0, 0, 0);
        let mut rings = Vec::new();
        for (face, f) in obj.faces() {
            let label = doc
                .face_material(id, face)
                .and_then(|m| doc.material(m))
                .and_then(|m| Surface::from_label(&m.name));
            match label {
                Some(Surface::Window) => windows += 1,
                Some(Surface::Door) => doors += 1,
                Some(_) => walls += 1,
                None => rings.push(
                    obj.loop_positions(f.outer_loop)
                        .map(|p| [p.x, p.y, p.z])
                        .collect::<Vec<_>>(),
                ),
            }
        }
        let open = windows + doors > 0;
        if !building && !open {
            return rows;
        }
        // Only a solid roofed with an overhang has an outer ceiling; any
        // other solid keeps the plain rule (a stepped bottom is ground).
        let overhang = matches!(attr("roof_overhang"), Some(AttrValue::Float(o)) if *o > 0.0);
        let [ground, wall, roof, ceiling] = surface_counts(rings.into_iter(), overhang);
        let wall = wall + walls;
        let mut text = if overhang {
            tf("info.surfaces_value_oh", &[&ground, &wall, &roof, &ceiling])
        } else {
            tf("info.surfaces_value", &[&ground, &wall, &roof])
        };
        if open {
            text = tf("info.surfaces_openings", &[&text, &windows, &doors]);
        }
        rows.push((t("info.surfaces").to_owned(), text));
    }
    rows
}

/// Faces that are ground, wall, roof and (with `overhang`, for a solid roofed
/// with an eave overhang) outer ceiling, from their outer rings
/// (counter-clockwise seen from outside). A face without a surface kind counts
/// nowhere.
fn surface_counts(rings: impl Iterator<Item = Vec<[f64; 3]>>, overhang: bool) -> [usize; 4] {
    let rings: Vec<_> = rings.collect();
    let z_of = |r: &[[f64; 3]]| r.iter().map(|p| p[2]).fold(f64::INFINITY, f64::min);
    let low = rings.iter().map(|r| z_of(r)).fold(f64::INFINITY, f64::min);
    let mut n = [0; 4];
    for ring in &rings {
        let normal = wangungis_lod::newell_normal(ring);
        let kind = if overhang {
            wangungis_lod::classify_at(normal, z_of(ring), low)
        } else {
            wangungis_lod::classify(normal)
        };
        match kind {
            Some(Surface::Ground) => n[0] += 1,
            Some(Surface::Wall) => n[1] += 1,
            Some(Surface::Roof) => n[2] += 1,
            Some(Surface::OuterCeiling) => n[3] += 1,
            // Openings come from labels, which the caller counts, never from a normal.
            Some(Surface::Window | Surface::Door) | None => {}
        }
    }
    n
}

/// A value as one line of text.
fn show(value: &AttrValue) -> String {
    match value {
        AttrValue::Text(s) => s.clone(),
        AttrValue::Int(i) => i.to_string(),
        AttrValue::Float(f) => f.to_string(),
        AttrValue::Bool(b) => b.to_string(),
        other => other.to_json().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entity_rows_count_surfaces_of_a_building_only() {
        use wangungis_scene::project::Project;
        use wangungis_tools::{RoofKind, Scene};
        let origin = ProjectOrigin {
            epsg: 32749,
            origin: [430_000.0, 9_150_000.0, 0.0],
        };
        let prism = |x: f64, class: Option<&str>| Prism {
            outer: vec![[x, 0.0], [x + 10.0, 0.0], [x + 10.0, 6.0], [x, 6.0]],
            holes: vec![],
            height: 3.0,
            attrs: class
                .map(|c| vec![("class".to_owned(), AttrValue::Text(c.into()))])
                .unwrap_or_default(),
        };
        let mut s = Scene::new(Project::new(Some(origin)).unwrap());
        s.add_footprints(&[prism(0.0, Some("Building")), prism(30.0, None)])
            .unwrap();
        let key = *s.project().tiles.keys().next().unwrap();
        let ids = s.project().tiles[&key].visible_object_ids();
        let rows = |s: &Scene, o| {
            entity_rows(&s.project().tiles[&key], NodeId::Object(o))
                .into_iter()
                .find(|r| r.0 == t("info.surfaces"))
                .map(|r| r.1)
        };
        // Which of the two is the building: the one with a class.
        let has_class = |s: &Scene, o| {
            entity_rows(&s.project().tiles[&key], NodeId::Object(o))
                .iter()
                .any(|r| r.0 == "class")
        };
        let building = *ids.iter().find(|&&o| has_class(&s, o)).unwrap();
        let plain = *ids.iter().find(|&&o| !has_class(&s, o)).unwrap();
        // A box has 1 ground, 4 walls, 1 flat top.
        assert_eq!(
            rows(&s, building),
            Some(tf("info.surfaces_value", &[&1, &4, &1]))
        );
        assert_eq!(rows(&s, plain), None);
        // With a gable roof: 1 ground, 4 walls (two are gables), 2 roof planes.
        let roofed = s
            .apply_roof(key, building, RoofKind::Gable, 2.5, 0.0)
            .unwrap();
        assert_eq!(
            rows(&s, roofed),
            Some(tf("info.surfaces_value", &[&1, &4, &2]))
        );
        // A roofed solid that is not a building gets no row.
        let roofed = s.apply_roof(key, plain, RoofKind::Gable, 2.5, 0.0).unwrap();
        assert_eq!(rows(&s, roofed), None);
    }

    /// A building group with its levels is not measured as three buildings.
    #[test]
    fn entity_rows_of_a_building_group_count_no_surfaces() {
        use wangungis_scene::project::Project;
        use wangungis_tools::{RoofKind, Scene};
        let mut s = Scene::new(Project::new(None).unwrap());
        s.add_footprints(&[Prism {
            outer: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 6.0], [0.0, 6.0]],
            holes: vec![],
            height: 3.0,
            attrs: vec![("class".to_owned(), AttrValue::Text("Building".into()))],
        }])
        .unwrap();
        let key = *s.project().tiles.keys().next().unwrap();
        let id = s.project().tiles[&key].visible_object_ids()[0];
        let roofed = s.apply_roof(key, id, RoofKind::Gable, 2.5, 0.0).unwrap();
        s.make_lower_lods(key, NodeId::Object(roofed)).unwrap();
        let doc = &s.project().tiles[&key];
        let group = doc.node_parent(NodeId::Object(roofed)).unwrap();
        let rows = entity_rows(doc, NodeId::Group(group));
        assert!(rows.iter().all(|r| r.0 != t("info.surfaces")), "{rows:?}");
    }

    #[test]
    fn entity_rows_count_the_soffit_of_an_overhang() {
        use wangungis_scene::project::Project;
        use wangungis_tools::{RoofKind, Scene};
        let origin = ProjectOrigin {
            epsg: 32749,
            origin: [430_000.0, 9_150_000.0, 0.0],
        };
        let mut s = Scene::new(Project::new(Some(origin)).unwrap());
        s.add_footprints(&[Prism {
            outer: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 6.0], [0.0, 6.0]],
            holes: vec![],
            height: 3.0,
            attrs: vec![("class".to_owned(), AttrValue::Text("Building".into()))],
        }])
        .unwrap();
        let key = *s.project().tiles.keys().next().unwrap();
        let id = s.project().tiles[&key].visible_object_ids()[0];
        let roofed = s.apply_roof(key, id, RoofKind::Gable, 2.5, 0.5).unwrap();
        let row = entity_rows(&s.project().tiles[&key], NodeId::Object(roofed))
            .into_iter()
            .find(|r| r.0 == t("info.surfaces"))
            .map(|r| r.1);
        // 1 ground, 4 walls + 2 gable ends on the grown outline, 2 roof planes, 1 soffit.
        assert_eq!(row, Some(tf("info.surfaces_value_oh", &[&1, &6, &2, &1])));
    }

    #[test]
    fn entity_rows_count_windows_and_doors() {
        use wangungis_scene::project::Project;
        use wangungis_tools::{OpeningKind, OpeningSpec, Scene};
        let origin = ProjectOrigin {
            epsg: 32749,
            origin: [430_000.0, 9_150_000.0, 0.0],
        };
        // With and without a class: openings make a building either way.
        for class in [true, false] {
            let mut s = Scene::new(Project::new(Some(origin)).unwrap());
            s.add_footprints(&[Prism {
                outer: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 6.0], [0.0, 6.0]],
                holes: vec![],
                height: 3.0,
                attrs: class
                    .then(|| ("class".to_owned(), AttrValue::Text("Building".into())))
                    .into_iter()
                    .collect(),
            }])
            .unwrap();
            let key = *s.project().tiles.keys().next().unwrap();
            let mut id = s.project().tiles[&key].visible_object_ids()[0];
            for (x, kind) in [(2.0, OpeningKind::Window), (6.0, OpeningKind::Door)] {
                let object = s.project().tiles[&key].object(id).unwrap();
                // The front wall (y = 0), not the back of an earlier recess.
                let wall = object
                    .faces()
                    .iter()
                    .find(|(_, f)| {
                        let p = object.loop_positions(f.outer_loop).next().unwrap();
                        f.plane.normal().y < -0.999 && (p.y + key.center()[1]).abs() < 1e-6
                    })
                    .unwrap()
                    .0;
                let c = key.center();
                let at = kernel::Point3::new(x - c[0], -c[1], 1.5);
                id = s
                    .add_opening(key, id, wall, at, OpeningSpec::new(kind))
                    .unwrap()
                    .object;
            }
            let row = entity_rows(&s.project().tiles[&key], NodeId::Object(id))
                .into_iter()
                .find(|r| r.0 == t("info.surfaces"))
                .map(|r| r.1);
            // Ground, 4 walls + 4 window sides + 3 door sides, flat roof.
            let base = tf("info.surfaces_value", &[&1, &11, &1]);
            assert_eq!(
                row,
                Some(tf("info.surfaces_openings", &[&base, &1, &1])),
                "class: {class}"
            );
        }
    }

    #[test]
    fn surfaces_are_counted_by_kind() {
        let rect = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 6.0], [0.0, 6.0]];
        let rings = |kind, ridge| {
            let p = wangungis_lod::roof_solid_polygon(
                std::slice::from_ref(&rect),
                0.0,
                3.0,
                kind,
                ridge,
                0.0,
            )
            .unwrap();
            p.faces
                .iter()
                .map(|f| f.iter().map(|&i| p.positions[i]).collect::<Vec<_>>())
                .collect::<Vec<_>>()
        };
        // Gable: bottom; two long walls and two gable walls; two roof planes.
        let gable = rings(wangungis_lod::RoofKind::Gable, 2.5);
        assert_eq!(surface_counts(gable.into_iter(), false), [1, 4, 2, 0]);
        let flat = rings(wangungis_lod::RoofKind::Flat, 0.0);
        assert_eq!(surface_counts(flat.into_iter(), false), [1, 4, 1, 0]);
        // A raised downward face: ground under the plain rule, outer ceiling
        // only when the solid has an overhang.
        let raised = vec![
            vec![
                [0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [1.0, 1.0, 0.0],
                [1.0, 0.0, 0.0],
            ],
            vec![
                [0.0, 0.0, 2.0],
                [0.0, 1.0, 2.0],
                [1.0, 1.0, 2.0],
                [1.0, 0.0, 2.0],
            ],
        ];
        assert_eq!(
            surface_counts(raised.clone().into_iter(), false),
            [2, 0, 0, 0]
        );
        assert_eq!(surface_counts(raised.into_iter(), true), [1, 0, 0, 1]);
        // A ring with no area counts nowhere.
        let line = vec![vec![[0.0; 3], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]]];
        assert_eq!(surface_counts(line.into_iter(), false), [0, 0, 0, 0]);
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn source(field_names: &[&str], crs: Option<Crs>) -> Source {
        Source {
            crs,
            crs_error: None,
            footprints: vec![Footprint {
                outer: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
                holes: vec![],
                fields: vec![],
                feature: 0,
            }],
            skipped: vec![],
            field_names: names(field_names),
            unit_m: None,
        }
    }

    fn dialog(field_names: &[&str], crs: Option<Crs>, project: Option<u32>) -> ImportDialog {
        ImportDialog::new("a.geojson".into(), source(field_names, crs), project)
    }

    #[test]
    fn height_and_id_fields_are_preselected_in_any_case() {
        let d = dialog(
            &["Name", "TINGGI", "Fid", "gml_id"],
            Some(Crs::wgs84()),
            None,
        );
        assert_eq!(d.height_field.as_deref(), Some("TINGGI"));
        // `id` is not there: `gml_id` comes before `fid` in the list of wanted names.
        assert_eq!(d.id_field.as_deref(), Some("gml_id"));
        let d = dialog(&["a", "MeasuredHeight", "H"], Some(Crs::wgs84()), None);
        // `h` ranks above `measuredheight`.
        assert_eq!(d.height_field.as_deref(), Some("H"));
        let d = dialog(&["a", "b"], Some(Crs::wgs84()), None);
        assert_eq!((d.height_field, d.id_field), (None, None));
    }

    #[test]
    fn ok_needs_a_crs_a_polygon_and_a_height_above_zero() {
        // A file without a CRS: none chosen, then one chosen.
        let mut d = dialog(&[], None, None);
        assert_eq!(d.validate().err(), Some(Problem::Crs));
        d.set_query("32749");
        assert_eq!(d.selected, Some(32749));
        assert!(d.validate().is_ok());
        // A code that does not exist is no CRS.
        d.selected = Some(1);
        assert_eq!(d.validate().err(), Some(Problem::Crs));
        d.selected = Some(32749);
        for bad in ["0", "-2", "", "abc", "1e3", "0,0"] {
            d.height_text = bad.into();
            assert_eq!(d.validate().err(), Some(Problem::Height), "{bad:?}");
        }
        // A file with its own CRS needs none.
        let d = dialog(&[], Some(Crs::wgs84()), None);
        assert!(d.validate().is_ok());
        // No polygon, nothing to import.
        let mut empty = source(&[], Some(Crs::wgs84()));
        empty.footprints.clear();
        let d = ImportDialog::new("e".into(), empty, None);
        assert_eq!(d.validate().err(), Some(Problem::Nothing));
    }

    #[test]
    fn a_decimal_comma_is_a_height() {
        let mut d = dialog(&[], Some(Crs::wgs84()), None);
        d.height_text = "2,5".into();
        assert_eq!(d.height(), Some(2.5));
        let job = d.take_job().unwrap();
        assert_eq!(job.rule, HeightRule::Fixed(2.5));
        d.height_text = " 8ft ".into();
        assert!((d.height().unwrap() - 2.4384).abs() < 1e-9);
    }

    #[test]
    fn the_project_crs_is_offered_for_a_file_without_one() {
        let d = dialog(&[], None, Some(32748));
        assert_eq!(d.selected, Some(32748));
        assert!(d.validate().is_ok());
        // One the table does not know is not offered.
        let d = dialog(&[], None, Some(1));
        assert_eq!(d.selected, None);
        // A file that has its own CRS ignores the project's.
        let mut d = dialog(&[], Some(Crs::wgs84()), Some(32748));
        assert_eq!(d.take_job().unwrap().from.epsg(), Some(4326));
    }

    #[test]
    fn a_height_field_makes_an_attribute_rule() {
        let mut d = dialog(&["height"], Some(Crs::wgs84()), None);
        assert_eq!(
            d.take_job().unwrap().rule,
            HeightRule::Attr {
                name: "height".into(),
                default: 3.0
            }
        );
        let mut d = dialog(&["height"], Some(Crs::wgs84()), None);
        d.height_field = None;
        assert_eq!(d.take_job().unwrap().rule, HeightRule::Fixed(3.0));
    }

    #[test]
    fn the_box_of_a_job_covers_every_outer_ring() {
        let mut d = dialog(&[], Some(Crs::wgs84()), None);
        d.source.footprints.push(Footprint {
            outer: vec![[-5.0, 2.0], [1.0, 20.0], [3.0, 4.0]],
            holes: vec![],
            fields: vec![],
            feature: 1,
        });
        let job = d.take_job().unwrap();
        assert_eq!(job.bbox(), Some(([-5.0, 0.0], [10.0, 20.0])));
        d.source.footprints.clear();
        let job = Job {
            source: d.source.clone(),
            ..job
        };
        assert_eq!(job.bbox(), None);
    }

    fn fields(list: Vec<(&str, Field)>) -> Footprint {
        Footprint {
            outer: vec![],
            holes: vec![],
            fields: list.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
            feature: 0,
        }
    }

    #[test]
    fn attributes_follow_the_file_and_keep_integers_whole() {
        let fp = fields(vec![
            ("name", Field::Text("Balai".into())),
            ("floors", Field::Number(3.0)),
            ("height", Field::Number(9.5)),
            ("old", Field::Bool(true)),
            ("bad", Field::Number(f64::NAN)),
            ("code", Field::Number(1e30)),
        ]);
        let got = attrs(&fp, 9.5, Some("floors"));
        let want = vec![
            ("lod".to_owned(), AttrValue::Int(1)),
            ("class".to_owned(), AttrValue::Text("Building".into())),
            ("height_m".to_owned(), AttrValue::Float(9.5)),
            ("id".to_owned(), AttrValue::Text("3".into())),
            ("attr.name".to_owned(), AttrValue::Text("Balai".into())),
            ("attr.floors".to_owned(), AttrValue::Int(3)),
            ("attr.height".to_owned(), AttrValue::Float(9.5)),
            ("attr.old".to_owned(), AttrValue::Bool(true)),
            ("attr.code".to_owned(), AttrValue::Float(1e30)),
        ];
        assert_eq!(got, want);
        // An ID field the footprint lacks writes no `id`.
        let got = attrs(&fp, 1.0, Some("nope"));
        assert!(got.iter().all(|(k, _)| k != "id"));
        let got = attrs(&fp, 1.0, None);
        assert!(got.iter().all(|(k, _)| k != "id"));
    }

    #[test]
    fn a_job_takes_the_data_and_leaves_the_dialog_intact_on_refusal() {
        let mut d = dialog(&[], None, None);
        assert_eq!(d.take_job().err(), Some(Problem::Crs));
        assert_eq!(d.source.footprints.len(), 1, "nothing moved");
        d.set_query("32749");
        let job = d.take_job().unwrap();
        assert_eq!(job.source.footprints.len(), 1);
        assert!(d.source.footprints.is_empty());
        // Vertices that are not finite do not make the box.
        let mut d = dialog(&[], Some(Crs::wgs84()), None);
        d.source.footprints[0].outer.push([f64::NAN, f64::INFINITY]);
        assert_eq!(
            d.take_job().unwrap().bbox(),
            Some(([0.0, 0.0], [10.0, 10.0]))
        );
        let mut d = dialog(&[], Some(Crs::wgs84()), None);
        d.source.footprints[0].outer = vec![[f64::NAN, 0.0]];
        assert_eq!(d.take_job().unwrap().bbox(), None);
    }

    #[test]
    fn a_dxf_asks_its_unit_and_scales_before_the_job() {
        let mut s = source(&[], None);
        s.unit_m = Some(0.001);
        let mut d = ImportDialog::new("a.DXF".into(), s, None);
        assert_eq!(d.unit_m, Some(0.001));
        assert!(!d.unit_unknown);
        d.set_query("32749");
        let job = d.take_job().unwrap();
        assert_eq!(job.source.footprints[0].outer[2], [0.01, 0.01]);
        // A DXF that says nothing is read as meters, and the window says so.
        let d = ImportDialog::new("a.dxf".into(), source(&[], None), None);
        assert_eq!(d.unit_m, Some(1.0));
        assert!(d.unit_unknown);
        // Metres only: a geographic or feet CRS would be scaled twice or in degrees.
        let mut d = ImportDialog::new("a.dxf".into(), source(&[], Some(Crs::wgs84())), None);
        assert_eq!(d.validate().err(), Some(Problem::DxfCrs));
        assert_eq!(d.take_job().err(), Some(Problem::DxfCrs));
        d.source.crs = Crs::from_epsg(32749).ok();
        assert_eq!(d.validate(), Ok(()));
        // GeoJSON and Shapefile are not asked.
        assert_eq!(dialog(&[], None, None).unit_m, None);
    }

    #[test]
    fn an_id_that_is_not_finite_is_left_out() {
        let fp = fields(vec![("n", Field::Number(f64::INFINITY))]);
        assert!(attrs(&fp, 1.0, Some("n")).iter().all(|(k, _)| k != "id"));
    }

    #[test]
    fn skipped_reasons_and_refusals_have_their_own_words() {
        use SkipReason::*;
        let keys: Vec<_> = [NotPolygon, Empty, Degenerate, OutOfProject, Transform]
            .into_iter()
            .map(skip_key)
            .collect();
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), 5);
        assert_eq!(
            refused_key(&EditError::OutOfProject),
            skip_key(OutOfProject)
        );
        assert_eq!(
            refused_key(&EditError::Kernel("x".into())),
            "footprint.skip_refused"
        );
    }
}
