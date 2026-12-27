//! The keys of the commands (GH 52): one table, the menu's, with the user's
//! differences from `~/.wangungis/shortcuts.json`, and the window that edits them.

use std::collections::BTreeMap;
use std::path::Path;

use eframe::egui;
use wangungis_i18n::{t, tf};

use crate::App;
use crate::menu::{self, Action};

/// A key with Cmd (Ctrl off macOS), Shift, both or neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub command: bool,
    pub shift: bool,
    pub key: egui::Key,
}

impl Chord {
    pub const fn plain(key: egui::Key) -> Self {
        Chord {
            command: false,
            shift: false,
            key,
        }
    }

    pub const fn shift(key: egui::Key) -> Self {
        Chord {
            shift: true,
            ..Chord::plain(key)
        }
    }

    pub const fn cmd(key: egui::Key) -> Self {
        Chord {
            command: true,
            ..Chord::plain(key)
        }
    }

    pub const fn cmd_shift(key: egui::Key) -> Self {
        Chord {
            shift: true,
            ..Chord::cmd(key)
        }
    }

    pub fn modifiers(self) -> egui::Modifiers {
        let mut m = egui::Modifiers::NONE;
        if self.command {
            m |= egui::Modifiers::COMMAND;
        }
        if self.shift {
            m |= egui::Modifiers::SHIFT;
        }
        m
    }

    /// As shown to the user: `Shift+Z`, `Cmd+S` (`Ctrl+S` off macOS).
    pub fn text(self) -> String {
        let command = if cfg!(target_os = "macos") {
            "Cmd+"
        } else {
            "Ctrl+"
        };
        let key = if self.key == egui::Key::Space {
            t("shortcut.space")
        } else {
            self.key.name()
        };
        format!(
            "{}{}{key}",
            if self.command { command } else { "" },
            if self.shift { "Shift+" } else { "" },
        )
    }

    /// As kept in the file, the same on every system: `cmd+shift+S`.
    fn code(self) -> String {
        format!(
            "{}{}{}",
            if self.command { "cmd+" } else { "" },
            if self.shift { "shift+" } else { "" },
            self.key.name()
        )
    }

    fn parse(text: &str) -> Option<Self> {
        let (command, rest) = match text.strip_prefix("cmd+") {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let (shift, rest) = match rest.strip_prefix("shift+") {
            Some(rest) => (true, rest),
            None => (false, rest),
        };
        Some(Chord {
            command,
            shift,
            key: egui::Key::from_name(rest)?,
        })
    }

    /// Whether a command may have it: a letter, Space or a function key, and not
    /// one that text boxes or the system (`mac`: macOS) use. The other keys
    /// belong to the value box and to every tool.
    pub fn bindable(self, mac: bool) -> bool {
        use egui::Key as K;
        let name = self.key.name();
        let letter = name.len() == 1 && name.as_bytes()[0].is_ascii_uppercase();
        let function = matches!(
            self.key,
            K::F1
                | K::F2
                | K::F3
                | K::F4
                | K::F5
                | K::F6
                | K::F7
                | K::F8
                | K::F9
                | K::F10
                | K::F11
                | K::F12
        );
        // Cut, copy, paste, select all, undo, redo, Quit, the input method; and
        // on macOS Hide and Minimize.
        let taken = self.command
            && (matches!(
                self.key,
                K::X | K::C | K::V | K::A | K::Z | K::Y | K::Q | K::Space
            ) || (mac && matches!(self.key, K::H | K::M)));
        (letter || function || self.key == K::Space) && !taken
    }
}

/// The entries that are text boxes' and the system's: always these keys.
fn fixed(action: Action) -> Option<Chord> {
    use egui::Key as K;
    Some(match action {
        Action::Undo => Chord::cmd(K::Z),
        Action::Redo => Chord::cmd_shift(K::Z),
        Action::Cut => Chord::cmd(K::X),
        Action::Copy => Chord::cmd(K::C),
        Action::Paste => Chord::cmd(K::V),
        Action::SelectAll => Chord::cmd(K::A),
        Action::Quit => Chord::cmd(K::Q),
        _ => return None,
    })
}

/// The stable name of a command, which the file uses; `None` for those whose key
/// cannot be changed, and for the languages. A `/`, so that it is never taken for
/// a catalog key.
pub fn name(action: Action) -> Option<String> {
    use wangungis_render::FaceStyle as S;
    Some(
        match action {
            Action::New => "menu/new",
            Action::Open => "menu/open",
            Action::Save => "menu/save",
            Action::SaveAs => "menu/save_as",
            Action::Export => "menu/export",
            Action::Export3dTiles => "menu/export_3dtiles",
            Action::Validate => "menu/validate",
            Action::ImportCloud => "menu/import_cloud",
            Action::ImportFootprints => "menu/import_footprint",
            Action::ImportDem => "menu/import_dem",
            Action::ProjectCrs => "menu/project_crs",
            Action::Formats => "menu/formats",
            Action::Delete => "menu/delete",
            Action::Group => "menu/group",
            Action::MakeComponent => "menu/component",
            Action::Dissolve => "menu/dissolve",
            // From the label key, not the place in the list.
            Action::Tool(i) => {
                return crate::TOOLS[i]
                    .0
                    .split_once('.')
                    .map(|(_, n)| format!("tool/{n}"));
            }
            Action::View(i) => return Some(crate::camera::VIEWS[i].0.replace('.', "/")),
            Action::ZoomExtents => "view/zoom_extents",
            Action::ZoomSelection => "view/zoom_selection",
            Action::Parallel(false) => "view/perspective",
            Action::Parallel(true) => "view/parallel",
            Action::SectionActive => "view/section_active",
            Action::SectionFlip => "view/section_flip",
            Action::SectionDelete => "view/section_delete",
            Action::Style(S::Shaded) => "view/style_shaded",
            Action::Style(S::Textured) => "view/style_textured",
            Action::Style(S::XRay) => "view/style_xray",
            Action::Style(S::Wireframe) => "view/style_wireframe",
            Action::ColorByTag => "view/color_by_tag",
            Action::ShowLod(0) => "view/show_lod_highest",
            Action::ShowLod(n) => return Some(format!("view/show_lod{n}")),
            Action::ResetToolbar => "view/reset_toolbar",
            Action::SetTheme(egui::ThemePreference::System) => "view/theme_system",
            Action::SetTheme(egui::ThemePreference::Light) => "view/theme_light",
            Action::SetTheme(egui::ThemePreference::Dark) => "view/theme_dark",
            Action::Shortcuts => "help/shortcuts",
            Action::Account => "help/account",
            Action::About => "help/about",
            Action::Undo
            | Action::Redo
            | Action::Cut
            | Action::Copy
            | Action::Paste
            | Action::SelectAll
            | Action::Quit
            | Action::SetLang(_) => return None,
        }
        .to_owned(),
    )
}

/// The key of a command as it is without a file: v0.4's.
fn default_chord(action: Action) -> Option<Chord> {
    use egui::Key as K;
    Some(match action {
        Action::New => Chord::cmd(K::N),
        Action::Open => Chord::cmd(K::O),
        Action::Save => Chord::cmd(K::S),
        Action::SaveAs => Chord::cmd_shift(K::S),
        Action::Group => Chord::cmd(K::G),
        Action::Dissolve => Chord::cmd_shift(K::G),
        Action::ZoomSelection => Chord::shift(K::Z),
        Action::Tool(i) => Chord::plain(crate::TOOLS[i].3?),
        _ => return None,
    })
}

/// Every command whose key can be changed, in menu order, with its default.
fn commands() -> Vec<(Action, Option<Chord>)> {
    menu::tree(false)
        .into_iter()
        .flat_map(|m| m.entries)
        .filter_map(|e| match e {
            menu::Entry::Item(i) if name(i.action).is_some() => {
                Some((i.action, default_chord(i.action)))
            }
            _ => None,
        })
        .collect()
}

/// The keys in force. No chord ever belongs to two commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcuts {
    keys: Vec<(Action, Option<Chord>)>,
}

impl Default for Shortcuts {
    fn default() -> Self {
        Shortcuts { keys: commands() }
    }
}

impl Shortcuts {
    /// The file's differences on the defaults; `None` if it is not such a file.
    /// Unknown names and keys that cannot be used are ignored. A key asked for
    /// twice stays with the first command in menu order, and a choice in the
    /// file beats another command's default.
    pub fn parse(text: &str, mac: bool) -> Option<Self> {
        let file: BTreeMap<String, Option<String>> = serde_json::from_str(text).ok()?;
        // `Some` for a command the file speaks of.
        let chosen: Vec<(Action, Option<Option<Chord>>)> = commands()
            .into_iter()
            .map(|(action, _)| {
                let said = name(action).and_then(|n| file.get(&n));
                let chosen = said.and_then(|v| match v {
                    None => Some(None),
                    Some(text) => Chord::parse(text).filter(|c| c.bindable(mac)).map(Some),
                });
                (action, chosen)
            })
            .collect();
        let mut taken: Vec<Chord> = Vec::new();
        let mut free = |c: Option<Chord>| {
            let c = c.filter(|c| !taken.contains(c));
            taken.extend(c);
            c
        };
        let mine: Vec<Option<Option<Chord>>> =
            chosen.iter().map(|(_, c)| c.map(&mut free)).collect();
        let keys = commands()
            .into_iter()
            .zip(mine)
            .map(|((action, default), mine)| (action, mine.unwrap_or_else(|| free(default))))
            .collect();
        Some(Shortcuts { keys })
    }

    /// Only what differs from the defaults.
    pub fn to_text(&self) -> String {
        let diff: BTreeMap<String, Option<String>> = self
            .keys
            .iter()
            .filter(|(a, c)| *c != default_chord(*a))
            .filter_map(|(a, c)| Some((name(*a)?, c.map(Chord::code))))
            .collect();
        serde_json::to_string_pretty(&diff).expect("a map of strings is JSON")
    }

    /// The keys kept in `path`, and whether there is a file that cannot be read
    /// as such. It is left alone until the next change.
    pub fn read(path: &Path) -> (Self, bool) {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text, cfg!(target_os = "macos"))
                .map_or_else(|| (Self::default(), true), |keys| (keys, false)),
            Err(e) => (Self::default(), e.kind() != std::io::ErrorKind::NotFound),
        }
    }

    pub fn chord(&self, action: Action) -> Option<Chord> {
        fixed(action).or_else(|| self.keys.iter().find(|k| k.0 == action)?.1)
    }

    /// The command of `chord`.
    pub fn action(&self, chord: Chord) -> Option<Action> {
        let mine = self.keys.iter().find(|k| k.1 == Some(chord)).map(|k| k.0);
        mine.or_else(|| {
            [
                Action::Undo,
                Action::Redo,
                Action::Cut,
                Action::Copy,
                Action::Paste,
                Action::SelectAll,
                Action::Quit,
            ]
            .into_iter()
            .find(|a| fixed(*a) == Some(chord))
        })
    }

    /// The command of a key without Cmd/Ctrl. Shift+key that no command has
    /// counts as the key alone, as it always did.
    pub fn letter(&self, key: egui::Key, shift: bool) -> Option<Action> {
        shift
            .then(|| self.action(Chord::shift(key)))
            .flatten()
            .or_else(|| self.action(Chord::plain(key)))
    }

    /// Gives `action` the key, or none; whoever had it is left without.
    pub fn set(&mut self, action: Action, chord: Option<Chord>) {
        for k in &mut self.keys {
            if k.0 == action {
                k.1 = chord;
            } else if chord.is_some() && k.1 == chord {
                k.1 = None;
            }
        }
    }

    /// The label of `action`'s button or entry: the text of `key`, and its key.
    pub fn label(&self, action: Action, key: &str) -> String {
        match self.chord(action) {
            Some(c) => format!("{} ({})", t(key), c.text()),
            None => t(key).to_owned(),
        }
    }
}

/// The shortcut window's state.
#[derive(Default)]
pub struct Window {
    search: String,
    /// The command waiting for its new key.
    capture: Option<Action>,
    /// A key asked for that another command has.
    conflict: Option<(Action, Chord)>,
    /// A key that was refused.
    refused: Option<String>,
}

/// The search box. Fixed so that the tests can give it the keyboard.
pub fn search_id() -> egui::Id {
    egui::Id::unique("shortcut_search")
}

/// What a letter also means inside a tool, which wins while that tool is active.
fn note(chord: Option<Chord>) -> Option<&'static str> {
    use egui::Key as K;
    let c = chord.filter(|c| !c.command)?;
    Some(match c.key {
        K::F | K::G | K::H | K::M => "shortcut.note_roof",
        K::S => "shortcut.note_roof_boolean",
        K::U | K::I => "shortcut.note_boolean",
        K::C => "shortcut.note_copy",
        _ => return None,
    })
}

/// A button that reads `text` and is announced as `name`.
fn named_button(ui: &mut egui::Ui, text: &str, name: String) -> bool {
    let resp = ui.button(text);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
    resp.clicked()
}

impl App {
    /// While a row waits for its key, the keys of this frame are for it alone.
    pub(crate) fn capture_shortcut(&mut self, ctx: &egui::Context) {
        let held = self.account.locked() || self.modal();
        let Some(w) = &mut self.shortcuts_window else {
            return;
        };
        let Some(action) = w.capture else { return };
        if held {
            w.capture = None;
            return;
        }
        let events: Vec<egui::Event> = ctx.input_mut(|i| {
            let (mine, rest): (Vec<_>, _) =
                std::mem::take(&mut i.events).into_iter().partition(|e| {
                    matches!(
                        e,
                        egui::Event::Key { pressed: true, .. }
                            | egui::Event::Text(_)
                            | egui::Event::Copy
                            | egui::Event::Cut
                            | egui::Event::Paste(_)
                    )
                });
            i.events = rest;
            mine
        });
        for event in events {
            // A chord typed here is not a tap of Ctrl (see `handle_keys`).
            self.ctrl_chord = true;
            let (chord, alt) = match event {
                egui::Event::Key {
                    key,
                    modifiers: m,
                    repeat: false,
                    ..
                } => {
                    use egui::Key as K;
                    if matches!(
                        key,
                        K::ShiftLeft
                            | K::ShiftRight
                            | K::ControlLeft
                            | K::ControlRight
                            | K::AltLeft
                            | K::AltRight
                            | K::SuperLeft
                            | K::SuperRight
                    ) {
                        continue;
                    }
                    if key == K::Escape {
                        self.stop_capture();
                        return;
                    }
                    let chord = Chord {
                        command: m.command,
                        shift: m.shift,
                        key,
                    };
                    // Alt, and Ctrl beside Cmd on macOS, are not offered.
                    (chord, m.alt || (m.ctrl && (!m.command || m.mac_cmd)))
                }
                // egui turns these chords into commands of their own.
                egui::Event::Copy => (Chord::cmd(egui::Key::C), false),
                egui::Event::Cut => (Chord::cmd(egui::Key::X), false),
                egui::Event::Paste(_) => (Chord::cmd(egui::Key::V), false),
                _ => continue,
            };
            self.press_shortcut(action, chord, alt);
            return;
        }
    }

    /// Whether a row waits for its key.
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) fn capturing_shortcut(&self) -> bool {
        self.shortcuts_window
            .as_ref()
            .is_some_and(|w| w.capture.is_some())
    }

    fn stop_capture(&mut self) {
        if let Some(w) = &mut self.shortcuts_window {
            w.capture = None;
            w.refused = None;
        }
    }

    /// The new key for `action`: set, or asked about, or refused.
    fn press_shortcut(&mut self, action: Action, chord: Chord, alt: bool) {
        let Some(w) = &mut self.shortcuts_window else {
            return;
        };
        if alt || !chord.bindable(cfg!(target_os = "macos")) {
            let alt = if alt { "Alt+" } else { "" };
            w.refused = Some(format!("{alt}{}", chord.text()));
            return;
        }
        w.capture = None;
        w.refused = None;
        match self.shortcuts.action(chord) {
            Some(owner) if owner != action => w.conflict = Some((action, chord)),
            _ => {
                self.shortcuts.set(action, Some(chord));
                self.save_shortcuts();
            }
        }
    }

    fn save_shortcuts(&mut self) {
        let Some(path) = &self.shortcuts_file else {
            return;
        };
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| crate::write_atomic(path, self.shortcuts.to_text().as_bytes()));
        if let Err(e) = written {
            self.error = Some(tf("error.shortcuts_not_saved", &[&e]));
        }
    }

    pub(crate) fn shortcuts_window(&mut self, ctx: &egui::Context) {
        let Some(mut w) = self.shortcuts_window.take() else {
            return;
        };
        let mut open = true;
        // What was clicked: a key to give (`None`: none) to a command.
        let mut set: Option<(Action, Option<Chord>)> = None;
        let mut reset_all = false;
        egui::Window::new(t("shortcut.title"))
            // Fixed: the title changes with the language, and so would the id.
            .id(egui::Id::NULL.with("shortcuts_window"))
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let label = ui.label(t("shortcut.search"));
                    ui.add(egui::TextEdit::singleline(&mut w.search).id(search_id()))
                        .labelled_by(label.id);
                    reset_all = ui.button(t("shortcut.reset_all")).clicked();
                });
                let warn = crate::theme::colors(ui).warn;
                if let Some(action) = w.capture {
                    ui.colored_label(warn, tf("shortcut.press", &[&command_name(action)]));
                }
                if let Some(key) = &w.refused {
                    ui.colored_label(warn, tf("shortcut.fixed", &[key]));
                }
                if let Some((action, chord)) = w.conflict {
                    let owner = self.shortcuts.action(chord).map(command_name);
                    ui.colored_label(
                        warn,
                        tf(
                            "shortcut.conflict",
                            &[&chord.text(), &owner.unwrap_or_default()],
                        ),
                    );
                    ui.horizontal(|ui| {
                        if ui.button(t("shortcut.replace")).clicked() {
                            set = Some((action, Some(chord)));
                            w.conflict = None;
                        }
                        if ui.button(t("shortcut.cancel")).clicked() {
                            w.conflict = None;
                        }
                    });
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| self.shortcut_rows(ui, &mut w, &mut set));
            });
        if reset_all {
            self.shortcuts = Default::default();
            w.conflict = None;
            self.save_shortcuts();
        }
        if let Some((action, chord)) = set {
            self.shortcuts.set(action, chord);
            self.save_shortcuts();
        }
        self.shortcuts_window = open.then_some(w);
    }

    fn shortcut_rows(
        &self,
        ui: &mut egui::Ui,
        w: &mut Window,
        set: &mut Option<(Action, Option<Chord>)>,
    ) {
        let needle = w.search.trim().to_lowercase();
        for m in menu::tree(false) {
            let rows: Vec<_> = m
                .entries
                .iter()
                .filter_map(|e| match e {
                    menu::Entry::Item(i) if name(i.action).is_some() => Some(i),
                    _ => None,
                })
                .filter(|i| {
                    let key = self.shortcuts.chord(i.action).map(Chord::text);
                    needle.is_empty()
                        || t(i.label).to_lowercase().contains(&needle)
                        || key.is_some_and(|k| k.to_lowercase() == needle)
                })
                .collect();
            if rows.is_empty() {
                continue;
            }
            ui.strong(t(m.title));
            egui::Grid::new(("shortcut_rows", m.title))
                .striped(true)
                .num_columns(4)
                .show(ui, |ui| {
                    for item in rows {
                        let label = t(item.label);
                        let chord = self.shortcuts.chord(item.action);
                        ui.vertical(|ui| {
                            // Else the grid shrinks the column to a word a line.
                            ui.add(egui::Label::new(label).extend());
                            if let Some(note) = note(chord) {
                                ui.weak(t(note));
                            }
                        });
                        let key = chord.map_or_else(|| t("shortcut.none").to_owned(), Chord::text);
                        if named_button(ui, &key, format!("{label}: {key}")) {
                            w.capture = Some(item.action);
                            w.conflict = None;
                            w.refused = None;
                            // The keys are for the row, not for the search box.
                            ui.memory_mut(|m| m.surrender_focus(search_id()));
                        }
                        let clear = t("shortcut.clear");
                        if named_button(ui, clear, format!("{clear}: {label}")) {
                            *set = Some((item.action, None));
                            w.capture = None;
                        }
                        let reset = t("shortcut.reset");
                        if named_button(ui, reset, format!("{reset}: {label}")) {
                            w.capture = None;
                            w.conflict = None;
                            // A default that is taken is asked about like any key.
                            match default_chord(item.action) {
                                Some(c)
                                    if self
                                        .shortcuts
                                        .action(c)
                                        .is_some_and(|o| o != item.action) =>
                                {
                                    w.conflict = Some((item.action, c));
                                }
                                c => *set = Some((item.action, c)),
                            }
                        }
                        ui.end_row();
                    }
                });
        }
    }
}

/// The menu's text for a command.
fn command_name(action: Action) -> String {
    menu::tree(false)
        .into_iter()
        .flat_map(|m| m.entries)
        .find_map(|e| match e {
            menu::Entry::Item(i) if i.action == action => Some(t(i.label).to_owned()),
            _ => None,
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Key as K;
    use proptest::prelude::*;

    fn tool(label: &str) -> Action {
        Action::Tool(crate::TOOLS.iter().position(|t| t.0 == label).unwrap())
    }

    #[test]
    fn an_empty_file_is_the_v04_keys_and_the_new_tools() {
        // Written out on purpose: the keys of v0.4, by stable name, and
        // the tools added since.
        let v04 = [
            ("menu/new", "cmd+N"),
            ("menu/open", "cmd+O"),
            ("menu/save", "cmd+S"),
            ("menu/save_as", "cmd+shift+S"),
            ("menu/group", "cmd+G"),
            ("menu/dissolve", "cmd+shift+G"),
            ("view/zoom_selection", "shift+Z"),
            ("tool/select", "Space"),
            ("tool/line", "L"),
            ("tool/rectangle", "R"),
            ("tool/circle", "C"),
            ("tool/polygon", "G"),
            ("tool/arc", "A"),
            ("tool/push_pull", "P"),
            ("tool/offset", "F"),
            ("tool/tape", "T"),
            ("tool/move", "M"),
            ("tool/rotate", "Q"),
            ("tool/scale", "S"),
            ("tool/paint", "B"),
            ("tool/cloud_slice", "K"),
            ("tool/cloud_move", "J"),
            ("tool/erase", "E"),
            ("tool/mirror", "X"),
            ("tool/protractor", "D"),
        ];
        let keys = Shortcuts::parse("{}", true).unwrap();
        assert_eq!(keys, Shortcuts::default());
        let mut have: Vec<(String, String)> = keys
            .keys
            .iter()
            .filter_map(|(a, c)| Some((name(*a)?, (*c)?.code())))
            .collect();
        let mut want: Vec<(String, String)> =
            v04.map(|(n, c)| (n.to_owned(), c.to_owned())).to_vec();
        have.sort();
        want.sort();
        assert_eq!(have, want);
        for (action, chord) in [
            (Action::Undo, Chord::cmd(K::Z)),
            (Action::Redo, Chord::cmd_shift(K::Z)),
            (Action::Cut, Chord::cmd(K::X)),
            (Action::Copy, Chord::cmd(K::C)),
            (Action::Paste, Chord::cmd(K::V)),
            (Action::SelectAll, Chord::cmd(K::A)),
            (Action::Quit, Chord::cmd(K::Q)),
        ] {
            assert_eq!(keys.action(chord), Some(action));
            assert_eq!(keys.chord(action), Some(chord));
        }
        assert_eq!(keys.to_text(), "{}");
    }

    /// Fails for a tool without a stable name, or with one another has.
    #[test]
    fn every_tool_has_a_stable_name_of_its_own() {
        let mut seen = std::collections::BTreeSet::new();
        for (i, t) in crate::TOOLS.iter().enumerate() {
            let name = name(Action::Tool(i));
            assert!(name.is_some(), "{} has no stable name", t.0);
            assert!(seen.insert(name), "{} shares its name", t.0);
        }
        // Every entry of the window has one too.
        let mut all = std::collections::BTreeSet::new();
        for (action, _) in commands() {
            assert!(all.insert(name(action)), "{action:?} shares its name");
        }
        assert!(Action::all().into_iter().all(|a| {
            matches!(a, Action::SetLang(_)) || fixed(a).is_some() || name(a).is_some()
        }));
    }

    #[test]
    fn fixed_and_system_keys_cannot_be_bound() {
        for mac in [false, true] {
            for key in [
                K::Enter,
                K::Escape,
                K::Tab,
                K::Backspace,
                K::Delete,
                K::ArrowLeft,
                K::Num1,
                K::Comma,
                K::Minus,
            ] {
                assert!(!Chord::plain(key).bindable(mac), "{key:?}");
                assert!(!Chord::cmd(key).bindable(mac), "{key:?}");
            }
            for key in [K::X, K::C, K::V, K::A, K::Z, K::Y, K::Q, K::Space] {
                assert!(!Chord::cmd(key).bindable(mac), "{key:?}");
                assert!(!Chord::cmd_shift(key).bindable(mac), "{key:?}");
                assert!(Chord::plain(key).bindable(mac), "{key:?}");
            }
            assert!(Chord::shift(K::F5).bindable(mac));
        }
        // Hide and Minimize are macOS's alone.
        assert!(!Chord::cmd(K::H).bindable(true) && Chord::cmd(K::H).bindable(false));
        assert!(!Chord::cmd(K::M).bindable(true) && Chord::cmd(K::M).bindable(false));
    }

    #[test]
    fn a_file_cannot_give_a_key_twice() {
        // Two choices: the first in menu order keeps it. A choice beats a default.
        let text = r#"{"menu/new": "cmd+J", "menu/open": "cmd+J", "menu/export": "L",
            "tool/nothing": "W", "menu/save": "cmd+Z", "menu/save_as": "nonsense"}"#;
        let keys = Shortcuts::parse(text, true).unwrap();
        assert_eq!(keys.action(Chord::cmd(K::J)), Some(Action::New));
        assert_eq!(keys.chord(Action::Open), None);
        assert_eq!(keys.action(Chord::plain(K::L)), Some(Action::Export));
        assert_eq!(keys.chord(tool("toolbar.line")), None);
        // A fixed key, or one that is no key, leaves the default.
        assert_eq!(keys.chord(Action::Save), Some(Chord::cmd(K::S)));
        assert_eq!(keys.chord(Action::SaveAs), Some(Chord::cmd_shift(K::S)));
        assert_eq!(keys.action(Chord::plain(K::W)), None);
        for broken in ["", "[]", "{\"menu/new\": 3}", "{"] {
            assert_eq!(Shortcuts::parse(broken, true), None, "{broken:?}");
        }
    }

    #[test]
    fn shift_counts_as_the_letter_until_it_is_bound() {
        let mut keys = Shortcuts::default();
        let line = tool("toolbar.line");
        assert_eq!(keys.letter(K::L, true), Some(line));
        assert_eq!(keys.letter(K::Z, false), None);
        assert_eq!(keys.letter(K::Z, true), Some(Action::ZoomSelection));
        keys.set(Action::Export, Some(Chord::shift(K::L)));
        assert_eq!(keys.letter(K::L, true), Some(Action::Export));
        assert_eq!(keys.letter(K::L, false), Some(line));
    }

    proptest! {
        /// Any run of changes: one command for a chord, never a fixed key, and the
        /// file gives the same keys back.
        #[test]
        fn random_changes_keep_the_table_sound(
            changes in prop::collection::vec(
                (0usize..200, 0usize..16, any::<bool>(), any::<bool>(), 0usize..4),
                0..60,
            ),
            mac in any::<bool>(),
        ) {
            const KEYS: [egui::Key; 16] = [
                K::L, K::Z, K::S, K::C, K::G, K::H, K::M, K::Q, K::Space, K::X,
                K::F1, K::N, K::Enter, K::Num1, K::Delete, K::Y,
            ];
            let commands = commands();
            let mut keys = Shortcuts::default();
            for (who, key, command, shift, what) in changes {
                let (action, default) = commands[who % commands.len()];
                let chord = Chord { command, shift, key: KEYS[key] };
                match what {
                    0 => keys.set(action, None),
                    1 => keys.set(action, default.filter(|c| c.bindable(mac))),
                    2 if who % 50 == 0 => keys = Shortcuts::default(),
                    _ if chord.bindable(mac) => keys.set(action, Some(chord)),
                    _ => {}
                }
                let held: Vec<Chord> = keys.keys.iter().filter_map(|k| k.1).collect();
                for (i, c) in held.iter().enumerate() {
                    prop_assert!(!held[i + 1..].contains(c), "{c:?} twice");
                }
                // The defaults hold Cmd keys that are bindable on both systems.
                prop_assert!(held.iter().all(|c| c.bindable(mac)), "{held:?}");
                prop_assert_eq!(Shortcuts::parse(&keys.to_text(), mac), Some(keys.clone()));
            }
        }
    }
}
