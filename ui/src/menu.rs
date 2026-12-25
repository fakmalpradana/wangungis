//! The menu bar (ADR-013). One table, `tree`, describes it. macOS and Windows build
//! a native menu from it with `muda`; Linux draws the same table with egui.
//! Every click and every Cmd/Ctrl shortcut becomes an `Action`, and `App::apply`
//! runs it.

use eframe::egui;
use wangungis_i18n::{Lang, t};
use wangungis_render::FaceStyle;

/// Fixed text in both languages, so that anyone can find it.
pub const LANG_MENU: &str = "Bahasa / Language";
/// Fixed text too: the draft language may be the one in doubt.
pub const DRAFT_TIP: &str = "Draf terjemahan mesin, belum ditinjau penutur asli.\nMachine-translated draft, not yet reviewed by a native speaker.";
pub const DRAFT_NOTE: &str = "* draf mesin / machine draft";

/// What a menu entry does. `Tool` and `View` index `TOOLS` and `camera::VIEWS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    New,
    Open,
    Save,
    SaveAs,
    Export,
    Export3dTiles,
    Validate,
    ImportCloud,
    ImportFootprints,
    ImportDem,
    ProjectCrs,
    Formats,
    Undo,
    Redo,
    Delete,
    Group,
    MakeComponent,
    Dissolve,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Tool(usize),
    ZoomExtents,
    /// Frames what is picked; Shift+Z, which is no Cmd/Ctrl accelerator.
    ZoomSelection,
    View(usize),
    /// Parallel projection, or perspective: a checked pair.
    Parallel(bool),
    /// The section plane: on or off, its other side, gone.
    SectionActive,
    SectionFlip,
    SectionDelete,
    /// How faces are drawn and picked: one of four checked entries.
    Style(FaceStyle),
    /// Every building at this LOD; 0 is the highest of each.
    ShowLod(u8),
    ResetToolbar,
    SetTheme(egui::ThemePreference),
    SetLang(Lang),
    Account,
    About,
    Quit,
}

// Ids exist for the native menu only; Linux uses them in tests alone.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
impl Action {
    /// The menu item's id: its `Debug` text, which `parse` reads back.
    pub fn id(self) -> String {
        format!("{self:?}")
    }

    pub fn parse(id: &str) -> Option<Action> {
        Self::all().into_iter().find(|a| a.id() == id)
    }

    /// Every action there can be.
    fn all() -> Vec<Action> {
        use Action::*;
        [
            New,
            Open,
            Save,
            SaveAs,
            Export,
            Export3dTiles,
            Validate,
            ImportCloud,
            ImportFootprints,
            ImportDem,
            ProjectCrs,
            Formats,
            Undo,
            Redo,
            Delete,
            Group,
            MakeComponent,
            Dissolve,
            Cut,
            Copy,
            Paste,
            SelectAll,
            ZoomExtents,
            ZoomSelection,
            ResetToolbar,
            Account,
            About,
            Quit,
            SectionActive,
            SectionFlip,
            SectionDelete,
        ]
        .into_iter()
        .chain((0..crate::TOOLS.len()).map(Tool))
        .chain((0..crate::camera::VIEWS.len()).map(View))
        .chain((0..=3).map(ShowLod))
        .chain(THEMES.map(|(choice, _)| SetTheme(choice)))
        .chain([false, true].map(Parallel))
        .chain(STYLES.map(|(style, _)| Style(style)))
        .chain(Lang::ALL.into_iter().map(SetLang))
        .collect()
    }

    /// These edit text when a text box has the keyboard: the OS menu steals their
    /// keys from egui, so `App::apply` hands them back.
    pub fn is_text_edit(self) -> bool {
        self.is_clipboard() || matches!(self, Action::Undo | Action::Redo)
    }

    /// Only ever for a text box.
    pub fn is_clipboard(self) -> bool {
        matches!(
            self,
            Action::Cut | Action::Copy | Action::Paste | Action::SelectAll
        )
    }
}

/// Cmd (Ctrl off macOS) plus a key, and Shift if `shift`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Accel {
    pub key: egui::Key,
    pub shift: bool,
}

impl Accel {
    pub fn modifiers(self) -> egui::Modifiers {
        if self.shift {
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT
        } else {
            egui::Modifiers::COMMAND
        }
    }
}

/// The View menu's face style group, with each entry's catalog key.
const STYLES: [(FaceStyle, &str); 4] = [
    (FaceStyle::Shaded, "view.style_shaded"),
    (FaceStyle::Textured, "view.style_textured"),
    (FaceStyle::XRay, "view.style_xray"),
    (FaceStyle::Wireframe, "view.style_wireframe"),
];

/// The View menu's theme group, with each entry's catalog key.
const THEMES: [(egui::ThemePreference, &str); 3] = [
    (egui::ThemePreference::System, "menu.theme_system"),
    (egui::ThemePreference::Light, "menu.theme_light"),
    (egui::ThemePreference::Dark, "menu.theme_dark"),
];

pub struct Item {
    pub action: Action,
    /// Catalog keys of the label and of the hover text (egui menu only).
    pub label: &'static str,
    pub tip: Option<&'static str>,
    pub accel: Option<Accel>,
}

impl Item {
    fn new(action: Action, label: &'static str) -> Self {
        Item {
            action,
            label,
            tip: None,
            accel: None,
        }
    }

    fn tip(mut self, tip: &'static str) -> Self {
        self.tip = Some(tip);
        self
    }

    fn cmd(mut self, key: egui::Key) -> Self {
        self.accel = Some(Accel { key, shift: false });
        self
    }

    fn cmd_shift(mut self, key: egui::Key) -> Self {
        self.accel = Some(Accel { key, shift: true });
        self
    }
}

pub enum Entry {
    Item(Item),
    Sep,
    /// The submenu of the 16 languages.
    Language,
    /// macOS: Hide, Hide Others, Show All, which the system words itself.
    HideGroup,
}

pub struct Menu {
    /// Catalog key; empty for the macOS app menu, which the system names.
    pub title: &'static str,
    pub entries: Vec<Entry>,
}

/// The whole menu bar. `mac` puts About, Language and Quit in the app menu, where
/// macOS users look for them.
pub fn tree(mac: bool) -> Vec<Menu> {
    use Entry::{HideGroup, Item as I, Language, Sep};
    use egui::Key as K;
    let quit = || I(Item::new(Action::Quit, "menu.quit").cmd(K::Q));
    let about = || I(Item::new(Action::About, "menu.about"));
    let mut file = vec![
        I(Item::new(Action::New, "menu.new")
            .tip("menu.new_tip")
            .cmd(K::N)),
        I(Item::new(Action::Open, "menu.open")
            .tip("menu.open_tip")
            .cmd(K::O)),
        I(Item::new(Action::Save, "menu.save")
            .tip("menu.save_tip")
            .cmd(K::S)),
        I(Item::new(Action::SaveAs, "menu.save_as")
            .tip("menu.save_as_tip")
            .cmd_shift(K::S)),
        I(Item::new(Action::Export, "menu.export").tip("menu.export_tip")),
        I(Item::new(Action::Export3dTiles, "menu.export_3dtiles").tip("menu.export_3dtiles_tip")),
        I(Item::new(Action::Validate, "menu.validate").tip("menu.validate_tip")),
        I(Item::new(Action::ImportCloud, "menu.import_cloud").tip("menu.import_cloud_tip")),
        I(Item::new(Action::ImportFootprints, "menu.import_footprint")
            .tip("menu.import_footprint_tip")),
        I(Item::new(Action::ImportDem, "menu.import_dem").tip("menu.import_dem_tip")),
        I(Item::new(Action::ProjectCrs, "menu.project_crs").tip("menu.project_crs_tip")),
    ];
    let edit = vec![
        I(Item::new(Action::Undo, "menu.undo").cmd(K::Z)),
        I(Item::new(Action::Redo, "menu.redo").cmd_shift(K::Z)),
        Sep,
        I(Item::new(Action::Cut, "menu.cut").cmd(K::X)),
        I(Item::new(Action::Copy, "menu.copy").cmd(K::C)),
        I(Item::new(Action::Paste, "menu.paste").cmd(K::V)),
        I(Item::new(Action::SelectAll, "menu.select_all").cmd(K::A)),
        Sep,
        I(Item::new(Action::Delete, "menu.delete")),
        Sep,
        I(Item::new(Action::Group, "toolbar.group").cmd(K::G)),
        I(Item::new(Action::MakeComponent, "toolbar.component")),
        I(Item::new(Action::Dissolve, "toolbar.dissolve").cmd_shift(K::G)),
    ];
    let mut view = vec![
        I(Item::new(Action::ZoomExtents, "toolbar.zoom_extents")),
        I(Item::new(Action::ZoomSelection, "menu.zoom_selection")),
        Sep,
    ];
    view.extend(
        crate::camera::VIEWS
            .iter()
            .enumerate()
            .map(|(i, v)| I(Item::new(Action::View(i), v.0))),
    );
    view.extend([
        Sep,
        I(Item::new(Action::Parallel(false), "view.perspective")),
        I(Item::new(Action::Parallel(true), "view.parallel")),
    ]);
    view.extend([
        Sep,
        I(Item::new(Action::SectionActive, "view.section_active")),
        I(Item::new(Action::SectionFlip, "view.section_flip")),
        I(Item::new(Action::SectionDelete, "view.section_delete")),
    ]);
    view.push(Sep);
    view.extend(STYLES.map(|(style, key)| I(Item::new(Action::Style(style), key))));
    view.extend([
        Sep,
        I(Item::new(Action::ShowLod(1), "menu.show_lod1")),
        I(Item::new(Action::ShowLod(2), "menu.show_lod2")),
        I(Item::new(Action::ShowLod(3), "menu.show_lod3")),
        I(Item::new(Action::ShowLod(0), "menu.show_lod_highest")),
    ]);
    view.push(Sep);
    view.extend(THEMES.map(|(choice, key)| I(Item::new(Action::SetTheme(choice), key))));
    view.extend([Sep, I(Item::new(Action::ResetToolbar, "toolbar.reset"))]);
    // A single letter is a tool key: it stays in the label, not on a native
    // accelerator, which would take the letter from the text boxes.
    let tools = crate::TOOLS
        .iter()
        .enumerate()
        .map(|(i, tool)| I(Item::new(Action::Tool(i), tool.0)))
        .collect();
    let mut help = vec![
        I(Item::new(Action::Formats, "menu.formats").tip("menu.formats_tip")),
        I(Item::new(Action::Account, "menu.account")),
    ];
    let mut menus = Vec::new();
    if mac {
        menus.push(Menu {
            title: "",
            entries: vec![about(), Sep, Language, Sep, HideGroup, Sep, quit()],
        });
    } else {
        file.extend([Sep, Language, Sep, quit()]);
        help.extend([Sep, about()]);
    }
    menus.extend([
        Menu {
            title: "menu.file",
            entries: file,
        },
        Menu {
            title: "menu.edit",
            entries: edit,
        },
        Menu {
            title: "menu.view",
            entries: view,
        },
        Menu {
            title: "menu.tools",
            entries: tools,
        },
        Menu {
            title: "menu.help",
            entries: help,
        },
    ]);
    menus
}

/// The action a Cmd/Ctrl shortcut stands for. egui's key handling uses it where
/// the OS does not deliver shortcuts to a native menu.
pub fn shortcut(key: egui::Key, shift: bool) -> Option<Action> {
    tree(false)
        .into_iter()
        .flat_map(|m| m.entries)
        .find_map(|e| match e {
            Entry::Item(Item {
                action,
                accel: Some(a),
                ..
            }) if a.key == key && a.shift == shift => Some(action),
            _ => None,
        })
}

/// What the menu can do now; disabled entries are grayed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Enabled {
    pub save: bool,
    pub undo: bool,
    pub redo: bool,
    pub delete: bool,
    /// Group and Component: also on for a drawing, which gets told why not.
    pub group: bool,
    pub zoom_selection: bool,
    /// The theme chosen: its entry is marked.
    pub theme: egui::ThemePreference,
    /// Which projection is checked.
    pub parallel: bool,
    /// Which face style is checked.
    pub face_style: FaceStyle,
    /// Whether the section plane is on; `None` without one.
    pub section: Option<bool>,
}

impl Enabled {
    fn allows(self, action: Action) -> bool {
        match action {
            Action::Save => self.save,
            Action::Undo => self.undo,
            Action::Redo => self.redo,
            Action::Delete | Action::Dissolve => self.delete,
            Action::Group | Action::MakeComponent => self.group,
            Action::ZoomSelection => self.zoom_selection,
            Action::SectionActive | Action::SectionFlip | Action::SectionDelete => {
                self.section.is_some()
            }
            _ => true,
        }
    }
}

/// A menu's title as shown.
fn title(menu: &Menu) -> &'static str {
    if menu.title.is_empty() {
        "WangunGIS"
    } else {
        t(menu.title)
    }
}

/// A language's name in the menu: native, marked while its catalog is a draft.
fn lang_label(lang: Lang) -> String {
    if lang.machine_draft() {
        format!("{} *", lang.native_name())
    } else {
        lang.native_name().to_owned()
    }
}

/// The menu as egui widgets (Linux), returning what was clicked. Cut, Copy, Paste
/// and Select All are left out: clicking the menu takes the keyboard from the text
/// box they would act on, and egui handles those keys itself.
// ponytail: compiled everywhere so that the tests keep it honest, drawn only
// where `Bar::native` is false: Linux, and tests.
pub fn show(ui: &mut egui::Ui, on: Enabled) -> Option<Action> {
    let mut picked = None;
    for menu in tree(false) {
        ui.menu_button(title(&menu), |ui| {
            // No separator first or twice, which the left-out entries could leave.
            let mut after_sep = true;
            for entry in &menu.entries {
                match entry {
                    Entry::Sep => {
                        if !after_sep {
                            ui.separator();
                        }
                        after_sep = true;
                        continue;
                    }
                    Entry::Item(it) if it.action.is_clipboard() => continue,
                    Entry::Item(it) => picked = picked.or(item(ui, it, on)),
                    Entry::Language => picked = picked.or(language(ui)),
                    Entry::HideGroup => {}
                }
                after_sep = false;
            }
        });
    }
    picked
}

fn item(ui: &mut egui::Ui, it: &Item, on: Enabled) -> Option<Action> {
    if let Action::SetTheme(choice) = it.action {
        let clicked = ui.radio(on.theme == choice, t(it.label)).clicked();
        return clicked.then(|| {
            ui.close();
            it.action
        });
    }
    if let Action::Style(style) = it.action {
        let clicked = ui.radio(on.face_style == style, t(it.label)).clicked();
        return clicked.then(|| {
            ui.close();
            it.action
        });
    }
    if it.action == Action::SectionActive {
        let mut checked = on.section == Some(true);
        let box_ = egui::Checkbox::new(&mut checked, t(it.label));
        return ui
            .add_enabled(on.allows(it.action), box_)
            .clicked()
            .then(|| {
                ui.close();
                it.action
            });
    }
    if let Action::Parallel(parallel) = it.action {
        return ui
            .radio(on.parallel == parallel, t(it.label))
            .clicked()
            .then(|| {
                ui.close();
                it.action
            });
    }
    let mut button = egui::Button::new(t(it.label));
    if let Some(a) = it.accel {
        button = button.shortcut_text(
            ui.ctx()
                .format_shortcut(&egui::KeyboardShortcut::new(a.modifiers(), a.key)),
        );
    }
    let mut resp = ui.add_enabled(on.allows(it.action), button);
    if let Some(tip) = it.tip {
        resp = resp.on_hover_text(t(tip));
    }
    resp.clicked().then(|| {
        ui.close();
        it.action
    })
}

fn language(ui: &mut egui::Ui) -> Option<Action> {
    let mut picked = None;
    ui.menu_button(LANG_MENU, |ui| {
        for lang in Lang::ALL {
            let radio = ui.radio(wangungis_i18n::current() == lang, lang_label(lang));
            let radio = if lang.machine_draft() {
                radio.on_hover_text(DRAFT_TIP)
            } else {
                radio
            };
            if radio.clicked() {
                picked = Some(Action::SetLang(lang));
                ui.close();
            }
        }
        ui.separator();
        ui.weak(DRAFT_NOTE);
    });
    picked
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn muda_code(key: egui::Key) -> Option<muda::accelerator::Code> {
    format!("Key{}", key.name()).parse().ok()
}

/// The native menu bar. A stand-in with the same calls where there is none: Linux,
/// and tests, which have no NSApp or window to hang a menu on.
#[cfg(not(all(any(target_os = "macos", target_os = "windows"), not(test))))]
#[derive(Default)]
pub struct Bar;

#[cfg(not(all(any(target_os = "macos", target_os = "windows"), not(test))))]
impl Bar {
    pub fn build() -> Self {
        Bar
    }
    pub fn attach(&self, _cc: &eframe::CreationContext<'_>) {}
    /// Whether the OS menu exists, and so receives the Cmd/Ctrl shortcuts.
    pub fn native(&self) -> bool {
        false
    }
    pub fn sync(&mut self, _on: Enabled) {}
    #[cfg_attr(test, allow(dead_code))]
    pub fn suspend(&mut self) {}
    #[cfg_attr(test, allow(dead_code))]
    pub fn resume(&mut self) {}
    pub fn poll(&mut self) -> Vec<Action> {
        Vec::new()
    }
}

#[cfg(all(any(target_os = "macos", target_os = "windows"), not(test)))]
pub use native::Bar;

#[cfg(all(any(target_os = "macos", target_os = "windows"), not(test)))]
mod native {
    use std::rc::Rc;
    #[cfg(target_os = "windows")]
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::{Arc, Mutex};

    use muda::accelerator::{Accelerator, Modifiers};
    use muda::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};

    use super::*;

    /// Something whose text follows the language.
    enum Text {
        Item(MenuItem),
        Check(CheckMenuItem),
        Sub(Submenu),
    }

    impl Text {
        fn set(&self, text: &str) {
            match self {
                Text::Item(i) => i.set_text(text),
                Text::Check(c) => c.set_text(text),
                Text::Sub(s) => s.set_text(text),
            }
        }
    }

    struct Built {
        menu: Rc<Menu>,
        texts: Vec<(Text, &'static str)>,
        gated: Vec<(Action, MenuItem)>,
        /// Every item with a Cmd/Ctrl accelerator.
        accelerated: Vec<MenuItem>,
        /// The main window, once `attach` knows it; the Windows hook reads it.
        #[cfg(target_os = "windows")]
        hwnd: Arc<AtomicIsize>,
        langs: Vec<(Lang, CheckMenuItem)>,
        themes: Vec<(egui::ThemePreference, CheckMenuItem)>,
        /// The projection pair, by whether it is the parallel one.
        projections: Vec<(bool, CheckMenuItem)>,
        styles: Vec<(FaceStyle, CheckMenuItem)>,
        section: Option<CheckMenuItem>,
        on: Option<Enabled>,
        shown: Lang,
        /// Menu clicks, filled by muda's handler.
        queue: Arc<Mutex<Vec<Action>>>,
    }

    /// `Bar::default()` is empty until `build`: `App` exists before the window does.
    #[derive(Default)]
    pub struct Bar(Option<Built>);

    impl Bar {
        /// Builds the menu. Call on the main thread, before `run_native`.
        pub fn build() -> Self {
            let menu = Menu::new();
            let mut b = Built {
                menu: Rc::new(menu),
                texts: Vec::new(),
                gated: Vec::new(),
                accelerated: Vec::new(),
                #[cfg(target_os = "windows")]
                hwnd: Arc::default(),
                langs: Vec::new(),
                themes: Vec::new(),
                projections: Vec::new(),
                styles: Vec::new(),
                section: None,
                on: None,
                shown: wangungis_i18n::current(),
                queue: Arc::default(),
            };
            for m in tree(cfg!(target_os = "macos")) {
                let sub = Submenu::new(title(&m), true);
                for entry in &m.entries {
                    let appended = match entry {
                        Entry::Sep => sub.append(&PredefinedMenuItem::separator()),
                        Entry::Item(Item {
                            action: action @ Action::SetTheme(choice),
                            label,
                            ..
                        }) => {
                            // `sync` puts the mark.
                            let c =
                                CheckMenuItem::with_id(action.id(), t(label), true, false, None);
                            let appended = sub.append(&c);
                            b.themes.push((*choice, c));
                            appended
                        }
                        Entry::Item(Item {
                            action: action @ Action::Style(style),
                            label,
                            ..
                        }) => {
                            let c =
                                CheckMenuItem::with_id(action.id(), t(label), true, false, None);
                            let appended = sub.append(&c);
                            b.styles.push((*style, c.clone()));
                            b.texts.push((Text::Check(c), label));
                            appended
                        }
                        Entry::Item(it) if it.action == Action::SectionActive => {
                            let c = CheckMenuItem::with_id(
                                it.action.id(),
                                t(it.label),
                                false,
                                false,
                                None,
                            );
                            let appended = sub.append(&c);
                            b.section = Some(c.clone());
                            b.texts.push((Text::Check(c), it.label));
                            appended
                        }
                        Entry::Item(it) if matches!(it.action, Action::Parallel(_)) => {
                            let parallel = it.action == Action::Parallel(true);
                            let c = CheckMenuItem::with_id(
                                it.action.id(),
                                t(it.label),
                                true,
                                !parallel,
                                None,
                            );
                            let appended = sub.append(&c);
                            b.projections.push((parallel, c.clone()));
                            b.texts.push((Text::Check(c), it.label));
                            appended
                        }
                        Entry::Item(it) => {
                            let accel = it.accel.map(|a| {
                                let mut mods = if cfg!(target_os = "macos") {
                                    Modifiers::META
                                } else {
                                    Modifiers::CONTROL
                                };
                                if a.shift {
                                    mods |= Modifiers::SHIFT;
                                }
                                Accelerator::new(
                                    mods,
                                    muda_code(a.key).expect("every accelerator key has a code"),
                                )
                            });
                            let mi = MenuItem::with_id(it.action.id(), t(it.label), true, accel);
                            if it.accel.is_some() {
                                b.accelerated.push(mi.clone());
                            }
                            if matches!(
                                it.action,
                                Action::Save
                                    | Action::Undo
                                    | Action::Redo
                                    | Action::Delete
                                    | Action::Group
                                    | Action::MakeComponent
                                    | Action::Dissolve
                                    | Action::SectionFlip
                                    | Action::SectionDelete
                            ) {
                                b.gated.push((it.action, mi.clone()));
                            }
                            let appended = sub.append(&mi);
                            b.texts.push((Text::Item(mi), it.label));
                            appended
                        }
                        Entry::Language => {
                            let ls = Submenu::new(LANG_MENU, true);
                            for lang in Lang::ALL {
                                let c = CheckMenuItem::with_id(
                                    Action::SetLang(lang).id(),
                                    lang_label(lang),
                                    true,
                                    lang == b.shown,
                                    None,
                                );
                                let _ = ls.append(&c);
                                b.langs.push((lang, c));
                            }
                            sub.append(&ls)
                        }
                        Entry::HideGroup => sub.append_items(&[
                            &PredefinedMenuItem::hide(None),
                            &PredefinedMenuItem::hide_others(None),
                            &PredefinedMenuItem::show_all(None),
                        ]),
                    };
                    appended.expect("a menu item can be appended");
                }
                b.menu.append(&sub).expect("a submenu can be appended");
                if !m.title.is_empty() {
                    b.texts.push((Text::Sub(sub), m.title));
                }
            }
            Bar(Some(b))
        }

        /// Hooks the menu to the window. Call when eframe creates it.
        pub fn attach(&self, cc: &eframe::CreationContext<'_>) {
            let Some(b) = &self.0 else { return };
            let (queue, ctx) = (b.queue.clone(), cc.egui_ctx.clone());
            MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
                if let Some(a) = Action::parse(&e.id.0) {
                    queue.lock().expect("menu queue").push(a);
                }
                // Wakes egui: nothing else asks for a frame on a menu click.
                ctx.request_repaint();
            })));
            #[cfg(target_os = "macos")]
            b.menu.init_for_nsapp();
            #[cfg(target_os = "windows")]
            {
                use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                if let Ok(h) = cc.window_handle()
                    && let RawWindowHandle::Win32(w) = h.as_raw()
                {
                    // SAFETY: the handle is the live window eframe just created.
                    unsafe { b.menu.init_for_hwnd(w.hwnd.get()) }.expect("menu on the window");
                    b.hwnd.store(w.hwnd.get(), Ordering::Relaxed);
                }
            }
        }

        /// Windows delivers shortcuts through the message loop, not the menu:
        /// this asks the menu to translate each key before winit sees it.
        #[cfg(target_os = "windows")]
        pub fn hook(&self, options: &mut eframe::NativeOptions) {
            use winit::platform::windows::EventLoopBuilderExtWindows;
            let Some(b) = &self.0 else { return };
            let (menu, main) = (b.menu.clone(), b.hwnd.clone());
            options.event_loop_builder = Some(Box::new(move |builder| {
                let menu = menu.clone();
                builder.with_msg_hook(move |msg| {
                    use windows_sys::Win32::UI::WindowsAndMessaging::{MSG, TranslateAcceleratorW};
                    let msg = msg as *const MSG;
                    // Only the main window's keys: other windows have their own.
                    // SAFETY: winit passes a valid MSG for the duration of the call.
                    unsafe {
                        let main = main.load(Ordering::Relaxed);
                        main != 0
                            && (*msg).hwnd as isize == main
                            && TranslateAcceleratorW((*msg).hwnd, menu.haccel() as _, msg) != 0
                    }
                });
            }));
        }

        pub fn native(&self) -> bool {
            self.0.is_some()
        }

        /// Grays and relabels what changed; the OS menu is touched only then.
        pub fn sync(&mut self, on: Enabled) {
            let Some(b) = &mut self.0 else { return };
            if b.on != Some(on) {
                for (action, item) in &b.gated {
                    item.set_enabled(on.allows(*action));
                }
                b.on = Some(on);
            }
            let lang = wangungis_i18n::current();
            if b.shown != lang {
                for (text, key) in &b.texts {
                    text.set(t(key));
                }
                for (choice, c) in &b.themes {
                    if let Some((_, key)) = THEMES.iter().find(|(t, _)| t == choice) {
                        c.set_text(t(key));
                    }
                }
                b.shown = lang;
            }
            // A click on a checked item unchecks it: put the marks right every time.
            for (choice, c) in &b.themes {
                if c.is_checked() != (*choice == on.theme) {
                    c.set_checked(*choice == on.theme);
                }
            }
            if let Some(c) = &b.section {
                c.set_enabled(on.section.is_some());
                c.set_checked(on.section == Some(true));
            }
            for (parallel, c) in &b.projections {
                if c.is_checked() != (*parallel == on.parallel) {
                    c.set_checked(*parallel == on.parallel);
                }
            }
            for (style, c) in &b.styles {
                if c.is_checked() != (*style == on.face_style) {
                    c.set_checked(*style == on.face_style);
                }
            }
            for (l, c) in &b.langs {
                if c.is_checked() != (*l == lang) {
                    c.set_checked(*l == lang);
                }
            }
        }

        /// Before a blocking OS file window (`rfd`): its nested AppKit loop would give
        /// our accelerators the keys meant for its file name box, and the actions
        /// would then run on the project once it returns.
        // ponytail: whether a disabled item really lets the key through to the panel
        // is checked by hand in the native-window test (docs/user/uji-asap.md).
        pub fn suspend(&mut self) {
            if let Some(b) = &self.0 {
                for item in &b.accelerated {
                    item.set_enabled(false);
                }
            }
        }

        /// After it: the items come back (the next `sync` regrays the gated ones),
        /// and anything clicked or typed meanwhile is dropped.
        pub fn resume(&mut self) {
            if let Some(b) = &mut self.0 {
                for item in &b.accelerated {
                    item.set_enabled(true);
                }
                b.on = None;
                b.queue.lock().expect("menu queue").clear();
            }
        }

        pub fn poll(&mut self) -> Vec<Action> {
            self.0
                .as_ref()
                .map(|b| std::mem::take(&mut *b.queue.lock().expect("menu queue")))
                .unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(mac: bool) -> Vec<Item> {
        tree(mac)
            .into_iter()
            .flat_map(|m| m.entries)
            .filter_map(|e| match e {
                Entry::Item(i) => Some(i),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn ids_round_trip() {
        let all = Action::all();
        let mut seen = std::collections::BTreeSet::new();
        for a in &all {
            assert!(seen.insert(a.id()), "{a:?} shares its id");
            assert_eq!(Action::parse(&a.id()), Some(*a));
        }
        assert_eq!(Action::parse("nonsense"), None);
        // Every entry of both layouts is an action that can come back.
        for mac in [false, true] {
            for i in items(mac) {
                assert!(all.contains(&i.action), "{:?} is not in all()", i.action);
            }
        }
    }

    #[test]
    fn every_action_is_in_the_menu_once_per_layout() {
        for mac in [false, true] {
            let items = items(mac);
            let mut seen = Vec::new();
            for i in &items {
                assert!(!seen.contains(&i.action), "{:?} twice", i.action);
                seen.push(i.action);
            }
            // Languages come from the Language entry, the rest are all there.
            for a in Action::all() {
                if !matches!(a, Action::SetLang(_)) {
                    assert!(seen.contains(&a), "mac={mac}: {a:?} has no entry");
                }
            }
            let langs = tree(mac)
                .into_iter()
                .flat_map(|m| m.entries)
                .filter(|e| matches!(e, Entry::Language))
                .count();
            assert_eq!(langs, 1, "one Language submenu");
        }
    }

    #[test]
    fn labels_exist_and_no_accelerator_twice() {
        for mac in [false, true] {
            let mut accels = Vec::new();
            for m in tree(mac) {
                // A catalog key that is missing reads back as itself.
                assert_ne!(title(&m), m.title, "{}", m.title);
                for e in m.entries {
                    let Entry::Item(i) = e else { continue };
                    assert_ne!(t(i.label), i.label, "{}", i.label);
                    if let Some(tip) = i.tip {
                        assert_ne!(t(tip), tip, "{tip}");
                    }
                    if let Some(a) = i.accel {
                        assert!(!accels.contains(&a), "{a:?} on two entries");
                        accels.push(a);
                    }
                }
            }
        }
    }

    #[test]
    fn single_letter_tools_have_no_accelerator() {
        for i in items(false) {
            if matches!(i.action, Action::Tool(_) | Action::View(_)) {
                assert!(i.accel.is_none(), "{:?}", i.action);
            }
        }
        assert_eq!(
            items(false)
                .iter()
                .filter(|i| matches!(i.action, Action::Tool(_)))
                .count(),
            crate::TOOLS.len()
        );
    }

    #[test]
    fn shortcuts_find_their_actions() {
        use egui::Key as K;
        assert_eq!(shortcut(K::Z, false), Some(Action::Undo));
        assert_eq!(shortcut(K::Z, true), Some(Action::Redo));
        assert_eq!(shortcut(K::S, true), Some(Action::SaveAs));
        assert_eq!(shortcut(K::G, false), Some(Action::Group));
        assert_eq!(shortcut(K::G, true), Some(Action::Dissolve));
        assert_eq!(shortcut(K::L, false), None);
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn every_accelerator_has_a_native_key_code() {
        for i in items(true) {
            if let Some(a) = i.accel {
                assert!(muda_code(a.key).is_some(), "{:?}", a.key);
            }
        }
    }

    #[test]
    fn the_egui_menu_lists_its_titles() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            show(ui, Enabled::default());
        });
        out.textures_delta.clear();
        let text: String = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        for m in tree(false) {
            assert!(text.contains(title(&m)), "{} missing in {text}", m.title);
        }
    }
}
