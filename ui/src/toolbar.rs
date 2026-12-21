//! The icon toolbar: eight groups of buttons in one row that scrolls sideways.

use eframe::egui;

use crate::icons::Icon;
use crate::menu::Action;
use crate::{App, TOOLS, camera, icon_button, t};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// `Group` is the group and component commands.
#[allow(clippy::enum_variant_names)]
pub enum Group {
    Select,
    Draw,
    Modify,
    Building,
    Cloud,
    History,
    Group,
    View,
}

impl Group {
    /// The default order.
    pub const ALL: [Group; 8] = [
        Group::Select,
        Group::Draw,
        Group::Modify,
        Group::Building,
        Group::Cloud,
        Group::History,
        Group::Group,
        Group::View,
    ];

    /// The name in the layout file.
    // Only the layout file, still to come, reads it.
    #[allow(dead_code)]
    pub fn id(self) -> &'static str {
        match self {
            Group::Select => "select",
            Group::Draw => "draw",
            Group::Modify => "modify",
            Group::Building => "building",
            Group::Cloud => "cloud",
            Group::History => "history",
            Group::Group => "group",
            Group::View => "view",
        }
    }
}

/// The indices into `TOOLS` of the tools of `g`, in toolbar order.
pub fn tools_of(g: Group) -> Vec<usize> {
    let keys: &[&str] = match g {
        Group::Select => &["toolbar.select", "toolbar.erase", "toolbar.paint"],
        Group::Draw => &[
            "toolbar.line",
            "toolbar.rectangle",
            "toolbar.circle",
            "toolbar.polygon",
            "toolbar.arc",
            "toolbar.tape",
        ],
        Group::Modify => &[
            "toolbar.push_pull",
            "toolbar.offset",
            "toolbar.follow_me",
            "toolbar.move",
            "toolbar.rotate",
            "toolbar.scale",
        ],
        Group::Building => &["toolbar.roof", "toolbar.boolean"],
        Group::Cloud => &["toolbar.cloud_slice", "toolbar.cloud_move"],
        Group::History | Group::Group | Group::View => &[],
    };
    keys.iter()
        .map(|key| {
            TOOLS
                .iter()
                .position(|tool| tool.0 == *key)
                .expect("every key names a tool")
        })
        .collect()
}

impl App {
    pub(crate) fn toolbar(&mut self, ui: &mut egui::Ui) {
        // A solid bar takes room below the buttons instead of covering them, and only
        // when the row does not fit.
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        // A plain mouse wheel has no sideways motion.
        ui.style_mut().always_scroll_the_only_direction = true;
        egui::ScrollArea::horizontal().show(ui, |ui| {
            ui.horizontal(|ui| {
                for (n, g) in Group::ALL.into_iter().enumerate() {
                    if n > 0 {
                        ui.separator();
                    }
                    self.toolbar_group(ui, g);
                }
            });
        });
    }

    fn toolbar_group(&mut self, ui: &mut egui::Ui, g: Group) {
        let ctx = ui.ctx().clone();
        for i in tools_of(g) {
            let (key, icon, make) = TOOLS[i];
            if icon_button(ui, icon, t(key), self.tool.same_kind(&make(0.0)), true).clicked() {
                self.apply(&ctx, Action::Tool(i));
            }
        }
        match g {
            Group::Draw => {
                if icon_button(
                    ui,
                    Icon::ClearGuides,
                    t("toolbar.clear_guides"),
                    false,
                    true,
                )
                .clicked()
                {
                    match self.scene.delete_guides() {
                        Ok(()) => self.error = None,
                        Err(e) => self.error = Some(e.to_string()),
                    }
                    self.sync_edits();
                }
            }
            Group::History => {
                if icon_button(
                    ui,
                    Icon::Undo,
                    t("toolbar.undo"),
                    false,
                    self.scene.can_undo(),
                )
                .clicked()
                {
                    // Not `apply`: a click took the keyboard from any text box, so this is the
                    // project's undo, never a text box's.
                    self.undo();
                }
                if icon_button(
                    ui,
                    Icon::Redo,
                    t("toolbar.redo"),
                    false,
                    self.scene.can_redo(),
                )
                .clicked()
                {
                    self.redo();
                }
            }
            Group::Group => {
                if icon_button(ui, Icon::Group, t("toolbar.group"), false, true).clicked() {
                    self.on_picked(|s, t, n| s.group(t, n));
                }
                if icon_button(ui, Icon::Component, t("toolbar.component"), false, true).clicked() {
                    self.on_picked(|s, t, n| s.make_component(t, n));
                }
                if icon_button(ui, Icon::Dissolve, t("toolbar.dissolve"), false, true).clicked() {
                    self.on_picked(|s, t, n| s.dissolve(t, n));
                }
                if icon_button(
                    ui,
                    Icon::EditContents,
                    t("toolbar.edit_contents"),
                    false,
                    true,
                )
                .clicked()
                {
                    self.enter_picked();
                }
                if self.scene.session().is_some()
                    && icon_button(ui, Icon::Leave, t("toolbar.leave"), false, true).clicked()
                {
                    self.leave_session();
                }
            }
            Group::View => {
                if icon_button(
                    ui,
                    Icon::ZoomExtents,
                    t("toolbar.zoom_extents"),
                    false,
                    true,
                )
                .clicked()
                {
                    self.apply(&ctx, Action::ZoomExtents);
                }
                for (i, (key, ..)) in camera::VIEWS.into_iter().enumerate() {
                    let icon = Icon::view(key).expect("every view has an icon");
                    if icon_button(ui, icon, t(key), false, true).clicked() {
                        self.apply(&ctx, Action::View(i));
                    }
                }
            }
            Group::Select | Group::Modify | Group::Building | Group::Cloud => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_in_exactly_one_group() {
        let mut all: Vec<usize> = Group::ALL.into_iter().flat_map(tools_of).collect();
        all.sort_unstable();
        assert_eq!(all, (0..TOOLS.len()).collect::<Vec<_>>());
    }
}
