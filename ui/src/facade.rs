//! The rows of settings of the Facade and component library tools.

use eframe::egui;
use wangungis_tools::tool::{Tool, default_parts};
use wangungis_tools::{FacadeSpec, Leaf, OpeningKind, OpeningSpec, Panes, Part, Section};

use crate::{App, t};

/// What the two tools were last set to; not saved.
pub struct Settings {
    pub facade: FacadeSpec,
    pub all_walls: bool,
    /// The door that goes in when the box is ticked.
    pub door: OpeningSpec,
    /// Every part with its own sizes, and the one picked.
    pub parts: [Part; 7],
    pub picked: usize,
    pub all_openings: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let facade = preset(0);
        Settings {
            facade,
            all_walls: false,
            door: facade.door.unwrap_or(OpeningSpec::new(OpeningKind::Door)),
            parts: default_parts(),
            picked: 0,
            all_openings: false,
        }
    }
}

/// The names of the presets, in the order of [`preset`].
pub const PRESETS: [&str; 3] = ["facade.house", "facade.office", "facade.shophouse"];

/// House, office and shophouse.
pub fn preset(i: usize) -> FacadeSpec {
    let (floor_height, [w, h, sill], gap, margin, [dw, dh]) = match i {
        0 => (3.0, [1.2, 1.2, 0.9], 1.2, 0.8, [0.9, 2.1]),
        1 => (3.6, [1.8, 2.0, 0.8], 0.6, 0.6, [1.8, 2.4]),
        _ => (3.5, [1.0, 1.4, 0.9], 0.8, 0.5, [1.6, 2.5]),
    };
    let mut window = OpeningSpec::new(OpeningKind::Window);
    (window.width, window.height, window.sill) = (w, h, sill);
    let mut door = OpeningSpec::new(OpeningKind::Door);
    (door.width, door.height) = (dw, dh);
    FacadeSpec {
        floor_height,
        window,
        gap,
        margin,
        door: Some(door),
    }
}

/// The Facade tool as first taken; the app then gives it its settings.
pub fn facade_tool(aperture: f64) -> Tool {
    Tool::facade(aperture, preset(0), false)
}

/// As [`facade_tool`], for the component library.
pub fn parts_tool(aperture: f64) -> Tool {
    Tool::component(aperture, default_parts()[0], false)
}

const PART_NAMES: [&str; 7] = [
    "part.window_frame",
    "part.door_leaf",
    "part.balcony",
    "part.canopy",
    "part.sill",
    "part.cornice",
    "part.column",
];

/// A length in metres under its name.
fn length(ui: &mut egui::Ui, key: &str, value: &mut f64) {
    ui.label(t(key));
    ui.add(
        egui::DragValue::new(value)
            .speed(0.01)
            .range(0.0..=1000.0)
            .max_decimals(3)
            .suffix(" m")
            // A typed "nan" or "inf" would become the end of the range.
            .custom_parser(|text| {
                let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                text.parse().ok().filter(|v: &f64| v.is_finite())
            }),
    );
}

fn choice<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) {
    for &(v, key) in options {
        ui.selectable_value(value, v, t(key));
    }
}

impl App {
    /// Gives a Facade or component tool just taken what was last set.
    pub(crate) fn apply_part_settings(&mut self) {
        let s = &self.parts;
        self.tool.set_facade(s.facade, s.all_walls);
        self.tool.set_component(s.parts[s.picked], s.all_openings);
    }

    /// The row of the tool in hand, if it is one of the two.
    pub(crate) fn part_rows(&mut self, ui: &mut egui::Ui) {
        if self.tool.facade_settings().is_some() {
            egui::Panel::top("facade").show(ui, |ui| self.facade_row(ui));
        } else if self.tool.component_settings().is_some() {
            egui::Panel::top("library").show(ui, |ui| self.library_row(ui));
        }
    }

    /// A change in a row: the outlines under the parked pointer are stale.
    pub(crate) fn settings_changed(&mut self) {
        self.apply_part_settings();
        self.error = None;
        self.last_pointer = None;
    }

    fn facade_row(&mut self, ui: &mut egui::Ui) {
        let s = &mut self.parts;
        let before = (s.facade, s.all_walls);
        ui.horizontal_wrapped(|ui| {
            for (i, key) in PRESETS.into_iter().enumerate() {
                if ui.button(t(key)).clicked() {
                    s.facade = preset(i);
                    s.door = s.facade.door.unwrap_or(s.door);
                }
            }
            ui.separator();
            length(ui, "facade.floor_height", &mut s.facade.floor_height);
            ui.separator();
            ui.label(t("toolbar.window"));
            let w = &mut s.facade.window;
            length(ui, "info.width", &mut w.width);
            length(ui, "info.height", &mut w.height);
            length(ui, "info.sill", &mut w.sill);
            length(ui, "info.depth", &mut w.depth);
            length(ui, "facade.gap", &mut s.facade.gap);
            length(ui, "facade.margin", &mut s.facade.margin);
            ui.separator();
            let mut door = s.facade.door.is_some();
            ui.checkbox(&mut door, t("toolbar.door"));
            if door {
                length(ui, "info.width", &mut s.door.width);
                length(ui, "info.height", &mut s.door.height);
            }
            s.door.depth = s.facade.window.depth;
            s.facade.door = door.then_some(s.door);
            ui.separator();
            choice(
                ui,
                &mut s.all_walls,
                &[(false, "facade.this_wall"), (true, "facade.all_walls")],
            );
        });
        if (s.facade, s.all_walls) != before {
            self.settings_changed();
        }
    }

    fn library_row(&mut self, ui: &mut egui::Ui) {
        let s = &mut self.parts;
        let before = (s.picked, s.parts[s.picked], s.all_openings);
        ui.horizontal_wrapped(|ui| {
            ui.label(t("part.kind"));
            egui::ComboBox::from_id_salt("part")
                .selected_text(t(PART_NAMES[s.picked]))
                .show_ui(ui, |ui| {
                    for (i, key) in PART_NAMES.into_iter().enumerate() {
                        ui.selectable_value(&mut s.picked, i, t(key));
                    }
                });
            ui.separator();
            match &mut s.parts[s.picked] {
                Part::WindowFrame {
                    bar, depth, panes, ..
                } => {
                    choice(
                        ui,
                        panes,
                        &[
                            (Panes::One, "part.panes_one"),
                            (Panes::Two, "part.panes_two"),
                            (Panes::Four, "part.panes_four"),
                        ],
                    );
                    length(ui, "part.bar", bar);
                    length(ui, "info.depth", depth);
                }
                Part::DoorLeaf {
                    bar,
                    thickness,
                    leaf,
                    ..
                } => {
                    choice(
                        ui,
                        leaf,
                        &[
                            (Leaf::Solid, "part.leaf_solid"),
                            (Leaf::Glazed, "part.leaf_glazed"),
                            (Leaf::Double, "part.leaf_double"),
                        ],
                    );
                    length(ui, "part.bar", bar);
                    length(ui, "part.thickness", thickness);
                }
                Part::Balcony {
                    width,
                    depth,
                    slab,
                    parapet_height,
                    parapet_thickness,
                } => {
                    length(ui, "info.width", width);
                    length(ui, "info.depth", depth);
                    length(ui, "part.slab", slab);
                    length(ui, "part.parapet_height", parapet_height);
                    length(ui, "part.parapet_thickness", parapet_thickness);
                }
                Part::Canopy {
                    width,
                    depth,
                    thickness,
                } => {
                    length(ui, "info.width", width);
                    length(ui, "info.depth", depth);
                    length(ui, "part.thickness", thickness);
                }
                Part::Sill {
                    width,
                    depth,
                    height,
                } => {
                    length(ui, "info.width", width);
                    length(ui, "info.depth", depth);
                    length(ui, "info.height", height);
                }
                // As wide as its wall.
                Part::Cornice { depth, height, .. } => {
                    length(ui, "info.height", height);
                    length(ui, "info.depth", depth);
                }
                Part::Column {
                    section,
                    diameter,
                    height,
                } => {
                    choice(
                        ui,
                        section,
                        &[
                            (Section::Round, "part.round"),
                            (Section::Square, "part.square"),
                        ],
                    );
                    length(ui, "part.diameter", diameter);
                    length(ui, "info.height", height);
                }
            }
            if matches!(
                s.parts[s.picked],
                Part::WindowFrame { .. } | Part::DoorLeaf { .. }
            ) {
                ui.separator();
                ui.checkbox(&mut s.all_openings, t("part.all_openings"));
            }
        });
        if (s.picked, s.parts[s.picked], s.all_openings) != before {
            self.settings_changed();
        }
    }
}
