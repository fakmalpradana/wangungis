//! The icon toolbar: eight groups of buttons in up to three rows that each scroll
//! sideways. A grip in front of each group drags it to another place.

use std::path::Path;

use eframe::egui;

use crate::icons::Icon;
use crate::menu::Action;
use crate::{App, TOOLS, camera, icon_button, t, tf};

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

    /// The catalog key of the name on the grip.
    fn name_key(self) -> &'static str {
        match self {
            Group::Select => "toolbar.group_select",
            Group::Draw => "toolbar.group_draw",
            Group::Modify => "toolbar.group_modify",
            Group::Building => "toolbar.group_building",
            Group::Cloud => "toolbar.group_cloud",
            Group::History => "toolbar.group_history",
            Group::Group => "toolbar.group_group",
            Group::View => "toolbar.group_view",
        }
    }
}

pub const MAX_ROWS: usize = 3;

/// Which groups stand in which row. Every group is in it exactly once, in one to
/// `MAX_ROWS` rows, none empty.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    rows: Vec<Vec<Group>>,
}

impl Default for Layout {
    fn default() -> Self {
        Layout {
            rows: vec![Group::ALL.to_vec()],
        }
    }
}

impl Layout {
    /// One line per row, group ids separated by spaces. Whatever the text says,
    /// no group is lost: see the type.
    pub fn parse(text: &str) -> Self {
        let mut rows: Vec<Vec<Group>> = Vec::new();
        let mut named: Vec<Group> = Vec::new();
        for line in text.lines() {
            let mut row = Vec::new();
            for word in line.split_whitespace() {
                if let Some(g) = Group::ALL.into_iter().find(|g| g.id() == word)
                    && !named.contains(&g)
                {
                    named.push(g);
                    row.push(g);
                }
            }
            if row.is_empty() {
                continue;
            }
            if rows.len() < MAX_ROWS {
                rows.push(row);
            } else {
                rows[MAX_ROWS - 1].append(&mut row);
            }
        }
        let Some(last) = rows.last_mut() else {
            return Layout::default();
        };
        last.extend(Group::ALL.into_iter().filter(|g| !named.contains(g)));
        Layout { rows }
    }

    pub fn to_text(&self) -> String {
        self.rows
            .iter()
            .map(|row| row.iter().map(|g| g.id()).collect::<Vec<_>>().join(" ") + "\n")
            .collect()
    }

    pub fn rows(&self) -> &[Vec<Group>] {
        &self.rows
    }

    /// Puts `g` before the `at`th group of `row`, both counted before `g` is taken
    /// out. `row == rows().len()` is a new row. Rows left empty go. Out of range,
    /// or more than `MAX_ROWS` rows: nothing changes.
    pub fn move_to(&mut self, g: Group, row: usize, at: usize) {
        if row > self.rows.len() || at > self.rows.get(row).map_or(0, Vec::len) {
            return;
        }
        let (from, i) = self
            .rows
            .iter()
            .enumerate()
            .find_map(|(r, groups)| Some((r, groups.iter().position(|&x| x == g)?)))
            .expect("every group is in a row");
        let mut rows = self.rows.clone();
        if row == rows.len() {
            rows.push(Vec::new());
        }
        rows[from].remove(i);
        rows[row].insert(if from == row && at > i { at - 1 } else { at }, g);
        rows.retain(|r| !r.is_empty());
        if rows.len() <= MAX_ROWS {
            self.rows = rows;
        }
    }
}

/// The layout kept in `path`. Missing or unreadable means the default.
pub fn read(path: &Path) -> Layout {
    Layout::parse(&std::fs::read_to_string(path).unwrap_or_default())
}

pub(crate) fn grip_id(g: Group) -> egui::Id {
    egui::Id::unique(("toolbar_grip", g.id()))
}

pub(crate) fn new_row_id() -> egui::Id {
    egui::Id::unique("toolbar_new_row")
}

/// What the user asked of the layout; done after the rows are drawn.
#[derive(Clone, Copy)]
enum Change {
    Move(Group, usize, usize),
    Reset,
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
            "toolbar.protractor",
        ],
        Group::Modify => &[
            "toolbar.push_pull",
            "toolbar.offset",
            "toolbar.follow_me",
            "toolbar.move",
            "toolbar.rotate",
            "toolbar.scale",
            "toolbar.mirror",
        ],
        Group::Building => &[
            "toolbar.roof",
            "toolbar.window",
            "toolbar.door",
            "toolbar.facade",
            "toolbar.parts",
            "toolbar.boolean",
        ],
        Group::Cloud => &["toolbar.cloud_slice", "toolbar.cloud_move"],
        Group::View => &["toolbar.section"],
        Group::History | Group::Group => &[],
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
        let dragged = egui::DragAndDrop::payload::<Group>(ui.ctx()).map(|g| *g);
        let (pointer, released) = ui.input(|i| {
            (
                i.pointer.interact_pos(),
                i.pointer.button_released(egui::PointerButton::Primary),
            )
        });
        // Where a drop now would land: row, place, and the line that shows it.
        let mut target = None;
        let mut change = None;
        let layout = self.toolbar.clone();
        for (r, groups) in layout.rows().iter().enumerate() {
            let top = ui.cursor().top();
            let rects = egui::ScrollArea::horizontal()
                .id_salt(("toolbar_row", r))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let mut rects = Vec::new();
                        for (n, &g) in groups.iter().enumerate() {
                            if n > 0 {
                                ui.separator();
                            }
                            let group = ui.scope(|ui| {
                                if let Some(c) = self.grip(ui, g, dragged == Some(g)) {
                                    change = Some(c);
                                }
                                self.toolbar_group(ui, g);
                            });
                            rects.push(group.response.rect);
                        }
                        rects
                    })
                    .inner
                })
                .inner;
            // The whole width of the window takes a drop, also past the last group.
            let row =
                egui::Rect::from_x_y_ranges(ui.clip_rect().x_range(), top..=ui.min_rect().bottom())
                    .expand2(egui::vec2(0.0, ui.spacing().item_spacing.y / 2.0));
            if dragged.is_some()
                && let Some(p) = pointer.filter(|&p| row.contains(p))
            {
                let at = rects.iter().filter(|g| g.center().x < p.x).count();
                let gap = ui.spacing().item_spacing.x;
                let x = match rects.get(at) {
                    Some(next) => next.left() - gap,
                    None => rects.last().map_or(row.left(), |g| g.right() + gap),
                };
                target = Some((r, at, x.clamp(row.left() + 1.0, row.right() - 1.0), row));
            }
        }
        // The group alone in the last row would only get that row again.
        if let Some(g) = dragged
            && layout.rows().len() < MAX_ROWS
            && layout.rows().last().is_none_or(|row| row[..] != [g])
        {
            let size = egui::vec2(ui.available_width(), 24.0);
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            ui.interact(rect, new_row_id(), egui::Sense::hover());
            let over = pointer.is_some_and(|p| rect.contains(p));
            let visuals = ui.visuals();
            let color = if over {
                visuals.selection.stroke.color
            } else {
                visuals.weak_text_color()
            };
            ui.painter().rect_stroke(
                rect,
                4.0,
                egui::Stroke::new(if over { 2.0 } else { 1.0 }, color),
                egui::StrokeKind::Inside,
            );
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                t("toolbar.new_row"),
                egui::FontId::proportional(13.0),
                color,
            );
            if over {
                target = Some((layout.rows().len(), 0, f32::NAN, rect));
            }
        }
        if let Some((_, _, x, row)) = target
            && !x.is_nan()
        {
            ui.painter().vline(
                x,
                row.y_range(),
                egui::Stroke::new(2.0, ui.visuals().selection.stroke.color),
            );
        }
        if released
            && let Some(g) = egui::DragAndDrop::take_payload::<Group>(ui.ctx())
            && let Some((row, at, ..)) = target
        {
            change = Some(Change::Move(*g, row, at));
        }
        if let Some(change) = change {
            let mut next = self.toolbar.clone();
            match change {
                Change::Move(g, row, at) => next.move_to(g, row, at),
                Change::Reset => next = Layout::default(),
            }
            if next != self.toolbar {
                self.set_toolbar(next);
                ui.ctx().request_repaint();
            }
        }
    }

    /// Shows the groups in `layout` and remembers it.
    pub(crate) fn set_toolbar(&mut self, layout: Layout) {
        self.toolbar = layout;
        if let Some(p) = &self.toolbar_file {
            let written = p
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(p, self.toolbar.to_text()));
            if let Err(e) = written {
                self.error = Some(tf("error.toolbar_not_saved", &[&e]));
            }
        }
    }

    /// The dotted handle in front of a group: drags it, and has a menu for those
    /// who do not drag.
    fn grip(&mut self, ui: &mut egui::Ui, g: Group, dragged: bool) -> Option<Change> {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 30.0), egui::Sense::hover());
        let resp = ui.interact(rect, grip_id(g), egui::Sense::click_and_drag());
        // Not the bare group name: the Group button and the View menu have those.
        let name = tf("toolbar.grip", &[&t(g.name_key())]);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        if resp.drag_started_by(egui::PointerButton::Primary) {
            egui::DragAndDrop::set_payload(ui.ctx(), g);
            // This frame's rows are partly drawn without it: show the drag now.
            ui.ctx().request_repaint();
        }
        let color = if dragged {
            ui.visuals().selection.stroke.color
        } else {
            ui.style().interact(&resp).fg_stroke.color
        };
        for x in [-2.0, 2.0] {
            for y in [-6.0, -2.0, 2.0, 6.0] {
                ui.painter()
                    .circle_filled(rect.center() + egui::vec2(x, y), 1.0, color);
            }
        }
        let resp = if dragged {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            resp
        } else {
            resp.on_hover_cursor(egui::CursorIcon::Grab)
                .on_hover_text(&name)
        };
        let mut change = None;
        resp.context_menu(|ui| {
            let rows = self.toolbar.rows();
            // A group alone in its row would only get that row again as a new one.
            let alone = rows.iter().any(|row| row[..] == [g]);
            for r in 0..MAX_ROWS {
                // One past the last row is a new one; further is not to be had.
                let offered = r < rows.len() || (r == rows.len() && !alone);
                let button = egui::Button::new(tf("toolbar.to_row", &[&(r + 1)]));
                if ui.add_enabled(offered, button).clicked() {
                    change = Some(Change::Move(g, r, rows.get(r).map_or(0, Vec::len)));
                    ui.close();
                }
            }
            ui.separator();
            if ui.button(t("toolbar.reset")).clicked() {
                change = Some(Change::Reset);
                ui.close();
            }
        });
        change
    }

    fn toolbar_group(&mut self, ui: &mut egui::Ui, g: Group) {
        let ctx = ui.ctx().clone();
        // A button of a menu command, which shows its key.
        let keys = self.shortcuts.clone();
        let named = |ui: &mut egui::Ui, icon, action, key: &str| {
            icon_button(ui, icon, &keys.label(action, key), false, true)
        };
        for i in tools_of(g) {
            let (key, icon, make, _) = TOOLS[i];
            let label = self.shortcuts.label(Action::Tool(i), key);
            if icon_button(ui, icon, &label, self.tool.same_kind(&make(0.0)), true).clicked() {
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
                if named(ui, Icon::Group, Action::Group, "toolbar.group").clicked() {
                    self.group_picked(wangungis_tools::Scene::group);
                }
                if named(
                    ui,
                    Icon::Component,
                    Action::MakeComponent,
                    "toolbar.component",
                )
                .clicked()
                {
                    self.group_picked(wangungis_tools::Scene::make_component);
                }
                if named(ui, Icon::Dissolve, Action::Dissolve, "toolbar.dissolve").clicked() {
                    self.dissolve_picked();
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
                if named(
                    ui,
                    Icon::ZoomExtents,
                    Action::ZoomExtents,
                    "toolbar.zoom_extents",
                )
                .clicked()
                {
                    self.apply(&ctx, Action::ZoomExtents);
                }
                for (i, (key, ..)) in camera::VIEWS.into_iter().enumerate() {
                    let icon = Icon::view(key).expect("every view has an icon");
                    if named(ui, icon, Action::View(i), key).clicked() {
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

    use Group::{Building, Cloud, Draw, History, Modify, Select, View};

    /// Every group exactly once, in one to three rows, none empty.
    fn check(layout: &Layout) {
        assert!((1..=MAX_ROWS).contains(&layout.rows().len()), "{layout:?}");
        assert!(layout.rows().iter().all(|r| !r.is_empty()), "{layout:?}");
        let all: Vec<Group> = layout.rows().concat();
        assert_eq!(all.len(), Group::ALL.len(), "{layout:?}");
        assert!(Group::ALL.iter().all(|g| all.contains(g)), "{layout:?}");
        assert_eq!(&Layout::parse(&layout.to_text()), layout);
    }

    #[test]
    fn a_text_that_names_nothing_is_the_default() {
        for text in ["", "xx yy", "\n\n \n", "\u{fffd}"] {
            assert_eq!(Layout::parse(text), Layout::default(), "{text:?}");
        }
        assert_eq!(Layout::default().rows(), [Group::ALL.to_vec()]);
        check(&Layout::default());
    }

    #[test]
    fn a_partial_text_keeps_every_group() {
        let layout = Layout::parse("view draw draw\nxx cloud");
        assert_eq!(
            layout.rows(),
            [
                vec![View, Draw],
                vec![Cloud, Select, Modify, Building, History, Group::Group],
            ]
        );
    }

    #[test]
    fn rows_after_the_third_join_it() {
        let layout = Layout::parse("select\ndraw\nmodify\nbuilding\ncloud");
        assert_eq!(layout.rows().len(), 3);
        assert_eq!(layout.rows()[2][..3], [Modify, Building, Cloud]);
        check(&layout);
    }

    #[test]
    fn moves_count_before_the_group_is_taken_out() {
        let mut layout = Layout::default();
        layout.move_to(Draw, 0, 0);
        assert_eq!(layout.rows()[0][..3], [Draw, Select, Modify]);
        let mut layout = Layout::default();
        layout.move_to(Select, 0, 2);
        assert_eq!(layout.rows()[0][..3], [Draw, Select, Modify]);
        // Its own place, either side.
        for at in [0, 1] {
            let mut layout = Layout::default();
            layout.move_to(Select, 0, at);
            assert_eq!(layout, Layout::default());
        }
    }

    #[test]
    fn a_move_never_leaves_an_empty_or_a_fourth_row() {
        let three = Layout::parse("select draw modify building cloud history\ngroup\nview");
        // Alone in row 3, to a new row: the same three rows.
        let mut layout = three.clone();
        layout.move_to(View, 3, 0);
        assert_eq!(layout, three);
        // A fourth row, or out of range: refused.
        for (row, at) in [(3, 0), (4, 0), (0, 7), (1, 2)] {
            let mut layout = three.clone();
            layout.move_to(Select, row, at);
            assert_eq!(layout, three, "{row} {at}");
        }
        let mut layout = three.clone();
        layout.move_to(View, 0, 0);
        assert_eq!(layout.rows().len(), 2);
        check(&layout);
    }

    #[test]
    fn random_texts_and_moves_keep_every_group() {
        // A fixed seed: a failure happens again.
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let mut words: Vec<&str> = Group::ALL.iter().map(|g| g.id()).collect();
        words.extend(["xx", "", "\n", "\r\n", "\t", "Select", "\u{e9}"]);
        for _ in 0..500 {
            let text: Vec<&str> = (0..next(30)).map(|_| words[next(words.len())]).collect();
            let mut layout = Layout::parse(&text.join(" "));
            check(&layout);
            for _ in 0..20 {
                layout.move_to(Group::ALL[next(8)], next(5), next(10));
                check(&layout);
            }
        }
    }
}
