//! WangunGIS desktop shell: open a `.hew` or `.wangun` project, navigate, draw
//! with Line and Rectangle, Push/Pull, undo. A `.hew` reaching past the kernel
//! frame bound is split into kernel tiles on open.
//! All editing logic lives in `tools`; this file turns pixels into rays and
//! keys into tool inputs. The 3D view renders into an offscreen texture shown
//! as an egui image, so the renderer owns its depth buffer.
//! Usage: wangungis [file.hew | file.wangun]

mod account;
mod camera;
mod crs;
mod dem;
mod facade;
mod fonts;
mod footprint;
mod icons;
mod layers;
mod menu;
mod roof;
mod shortcuts;
#[cfg(test)]
mod smoke;
mod texture;
mod theme;
mod toolbar;
mod validate;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, TryRecvError};

use camera::Orbit;
use eframe::{egui, egui_wgpu};
use icons::Icon;
use inference::{ApertureMode, Axis, FacePolicy, PickRay, SnapKind};
use kernel::{NodeId, Point3, Vec3};
use menu::Action;
use shortcuts::{Chord, Shortcuts};
use wangungis_geo::Crs;
use wangungis_i18n::{Lang, t, tf};
use wangungis_pointcloud::{
    CloudFile, ColorMode, ImportError, LasHeader, MAX_DRAW_BUDGET, MAX_POINT_SIZE, MIN_DRAW_BUDGET,
    MIN_POINT_SIZE, Progress, SavedCloud, SavedClouds, View as CloudView, class_color,
    needs_reprojection, saved_clouds_path,
};
use wangungis_render::{FaceStyle, OverlayLines, Projection, Renderer, TagColors, TileMesh};
use wangungis_scene::project::{Project, TileKey, node_visible};
use wangungis_scene::{PROJECT_BOUND_M, ProjectOrigin};
use wangungis_tools::tool::{Input, Preview, Target, Tool};
use wangungis_tools::vcb::Unit;
use wangungis_tools::{
    Aperture, OpeningKind, OpeningRef, OpeningSpec, OutlineRow, Paint, Pull, PullPreview, Scene,
    SectionPlane,
};

/// egui-wgpu 0.37 `register_native_texture` requires Rgba8Unorm; the golden
/// tests in `render` use the same format.
const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// How far from the cursor a snap reaches, in viewport units.
const SNAP_REACH: f32 = 8.0;
/// Half-size of the snap marker, in viewport units.
const MARKER: f64 = 6.0;
/// Half-length (m) of the drawn project axes.
const AXIS_LEN: f64 = 500.0;
/// The Paint Bucket's ready colors: name key and color.
const PAINTS: [(&str, [u8; 3]); 12] = [
    ("paint.concrete", [190, 190, 185]),
    ("paint.plaster", [240, 238, 230]),
    ("paint.brick", [170, 85, 60]),
    ("paint.roof_tile", [175, 75, 45]),
    ("paint.wood", [150, 105, 65]),
    ("paint.stone", [150, 140, 125]),
    ("paint.steel", [120, 130, 140]),
    ("paint.glass", [150, 200, 220]),
    ("paint.asphalt", [70, 70, 75]),
    ("paint.grass", [110, 160, 80]),
    ("paint.yellow", [235, 200, 80]),
    ("paint.blue", [70, 110, 170]),
];
/// Seconds between autosaves of a project with unsaved changes.
const AUTOSAVE_S: f64 = 60.0;
/// Point cloud caches are trimmed to this size at startup, oldest first.
const CACHE_LIMIT: u64 = 5 * 1024 * 1024 * 1024;

fn main() -> eframe::Result {
    let path = std::env::args().nth(1);
    // The menu starts in the saved language, which `App::new` reads again later.
    if let Some(p) = user_file("lang") {
        wangungis_i18n::set(read_lang(&p));
    }
    // Before the event loop: Windows needs the menu in the message hook (ADR-013).
    let bar = menu::Bar::build(
        &user_file("shortcuts.json").map_or_else(Shortcuts::default, |p| {
            // `App::new` reads it again, and reports a broken file.
            Shortcuts::read(&p).0
        }),
    );
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_title("WangunGIS")
            .with_icon(app_icon()),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    // A stencil beside 32-bit depth, where the GPU has one: cut solids are filled.
    if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        let base = setup.device_descriptor.clone();
        setup.device_descriptor = std::sync::Arc::new(move |adapter| {
            let mut wanted = base(adapter);
            wanted.required_features |= adapter.features() & wgpu::Features::DEPTH32FLOAT_STENCIL8;
            wanted
        });
    }
    // Tests have the stand-in `Bar`, which has no hook.
    #[cfg(all(target_os = "windows", not(test)))]
    bar.hook(&mut options);
    eframe::run_native(
        "WangunGIS",
        options,
        Box::new(move |cc| {
            bar.attach(cc);
            Ok(Box::new(App::new(cc, path, bar)))
        }),
    )
}

/// The tools, in toolbar and menu order: label key, icon, constructor, default key.
/// A tool's stable name in `shortcuts.json` is its label key's last part.
type ToolMaker = fn(f64) -> Tool;

const TOOLS: [(&str, Icon, ToolMaker, Option<egui::Key>); 26] = [
    (
        "toolbar.select",
        Icon::Select,
        Tool::select,
        Some(egui::Key::Space),
    ),
    ("toolbar.line", Icon::Line, Tool::line, Some(egui::Key::L)),
    (
        "toolbar.rectangle",
        Icon::Rectangle,
        Tool::rectangle,
        Some(egui::Key::R),
    ),
    (
        "toolbar.circle",
        Icon::Circle,
        Tool::circle,
        Some(egui::Key::C),
    ),
    (
        "toolbar.polygon",
        Icon::Polygon,
        Tool::polygon,
        Some(egui::Key::G),
    ),
    ("toolbar.arc", Icon::Arc, Tool::arc, Some(egui::Key::A)),
    (
        "toolbar.push_pull",
        Icon::PushPull,
        Tool::push_pull,
        Some(egui::Key::P),
    ),
    (
        "toolbar.offset",
        Icon::Offset,
        Tool::offset,
        Some(egui::Key::F),
    ),
    ("toolbar.follow_me", Icon::FollowMe, Tool::follow_me, None),
    ("toolbar.roof", Icon::Roof, Tool::roof, None),
    ("toolbar.boolean", Icon::Boolean, Tool::boolean, None),
    ("toolbar.tape", Icon::Tape, Tool::tape, Some(egui::Key::T)),
    (
        "toolbar.protractor",
        Icon::Protractor,
        Tool::protractor,
        Some(egui::Key::D),
    ),
    (
        "toolbar.move",
        Icon::Move,
        Tool::move_tool,
        Some(egui::Key::M),
    ),
    (
        "toolbar.rotate",
        Icon::Rotate,
        Tool::rotate,
        Some(egui::Key::Q),
    ),
    (
        "toolbar.scale",
        Icon::Scale,
        Tool::scale,
        Some(egui::Key::S),
    ),
    (
        "toolbar.mirror",
        Icon::Mirror,
        Tool::mirror,
        Some(egui::Key::X),
    ),
    (
        "toolbar.paint",
        Icon::Paint,
        Tool::paint,
        Some(egui::Key::B),
    ),
    (
        "toolbar.cloud_slice",
        Icon::CloudSlice,
        Tool::cloud_slice,
        Some(egui::Key::K),
    ),
    (
        "toolbar.cloud_move",
        Icon::CloudMove,
        Tool::cloud_move,
        Some(egui::Key::J),
    ),
    ("toolbar.section", Icon::Section, Tool::section, None),
    (
        "toolbar.erase",
        Icon::Eraser,
        Tool::eraser,
        Some(egui::Key::E),
    ),
    ("toolbar.window", Icon::Window, Tool::window, None),
    ("toolbar.door", Icon::Door, Tool::door, None),
    ("toolbar.facade", Icon::Facade, facade::facade_tool, None),
    ("toolbar.parts", Icon::Parts, facade::parts_tool, None),
];

/// Window, taskbar and Dock icon (ADR-011). The PNG is embedded and tested.
fn app_icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-256.png"))
        .expect("embedded assets/icon-256.png is a valid PNG")
}

/// One tile's numbers for the status bar and zoom extents.
struct TileStats {
    objects: usize,
    triangles: usize,
    bounds: Option<([f32; 3], [f32; 3])>,
}

/// What is waiting for the answer to "discard unsaved changes?".
#[derive(Debug, Clone, Copy, PartialEq)]
enum Leaving {
    New,
    Open,
    Close,
}

/// The autosave file. One per user: a second window overwrites the first's.
// ponytail: per-window files when two open projects at once is a real use.
fn default_autosave() -> Option<PathBuf> {
    user_file("autosave.bin")
}

fn ready_paint((name, [r, g, b]): (&str, [u8; 3])) -> Paint {
    Paint {
        texture: None,
        name: name.into(),
        color: kernel::Rgba8::rgb(r, g, b),
    }
}

/// A ready color with its name in the language of the moment.
fn named_paint((key, rgb): (&'static str, [u8; 3])) -> (&'static str, [u8; 3]) {
    (t(key), rgb)
}

fn user_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(home).join(".wangungis"))
}

fn user_file(name: &str) -> Option<PathBuf> {
    user_dir().map(|d| d.join(name))
}

/// The display unit kept in `path`. Missing or unknown means meters: this is
/// a preference, nothing depends on it surviving.
// ponytail: per user, not per project. Lengths are stored in meters either way,
// so a project moves between users unchanged. Per project needs a format change.
fn read_unit(path: &Path) -> Unit {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    Unit::ALL
        .into_iter()
        .find(|u| u.label() == text.trim())
        .unwrap_or_default()
}

/// The language kept in `path`. Missing or unknown means Indonesian.
fn read_lang(path: &Path) -> Lang {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    Lang::from_code(text.trim()).unwrap_or(Lang::Id)
}

/// Where the open project lives on disk.
#[derive(Default)]
struct Source {
    /// `None` for a project that was never saved.
    path: Option<PathBuf>,
    /// The file holds a project container, not a plain `.hew`.
    container: bool,
}

/// What to pick once `node` has its lower levels: a solid may be in a building
/// group now, a group is picked as it was.
fn picked_after(doc: &kernel::Document, node: NodeId) -> NodeId {
    match node {
        NodeId::Object(_) => doc.node_parent(node).map_or(node, NodeId::Group),
        _ => node,
    }
}

struct Viewport {
    size: [u32; 2],
    color: wgpu::Texture,
    depth: wgpu::TextureView,
    id: egui::TextureId,
}

struct App {
    rs: egui_wgpu::RenderState,
    renderer: Renderer,
    view: Option<Viewport>,
    orbit: Orbit,
    /// Zoom extents on the next frame, once the viewport aspect is known.
    fit_pending: bool,
    scene: Scene,
    tool: Tool,
    /// Lengths are shown in this, and bare typed lengths read in it.
    unit: Unit,
    /// What the Paint Bucket puts on; `None` takes paint off.
    paint: Option<Paint>,
    texture: texture::Picker,
    /// The sizes last used by the Window and Door tools, by `OpeningKind`. Not
    /// saved: a new run starts at the defaults.
    openings: [OpeningSpec; 2],
    /// Those of the Facade and component tools.
    parts: facade::Settings,
    /// `None`: the unit is not remembered, as when the home folder is unknown.
    unit_file: Option<PathBuf>,
    /// Same for the language.
    lang_file: Option<PathBuf>,
    /// Which toolbar groups stand in which row.
    toolbar: toolbar::Layout,
    /// Same for the toolbar.
    toolbar_file: Option<PathBuf>,
    /// The keys in force, where they are kept, and their window while open.
    shortcuts: Shortcuts,
    shortcuts_file: Option<PathBuf>,
    shortcuts_window: Option<shortcuts::Window>,
    /// Where the theme choice is kept.
    theme_file: Option<PathBuf>,
    /// The theme the viewport was last drawn in.
    theme: egui::Theme,
    /// How faces are drawn and picked. Not saved.
    face_style: FaceStyle,
    /// The View menu's "Color by tag". Like the face style, not saved.
    color_by_tag: bool,
    /// What the meshes were coloured with, while it is on.
    tag_colors: TagColors,
    /// A colour chosen in the Tags panel, written when the pointer is let go.
    tag_color_held: Option<(String, [u8; 3])>,
    section_shown: Option<SectionPlane>,
    /// What the user is typing for the tool.
    typed: String,
    /// The Outliner's lines and what is open in it, refreshed when something changed.
    outline_rows: Vec<OutlineRow>,
    outline_expanded: BTreeSet<(TileKey, NodeId)>,
    outline_rename: String,
    /// The project's tags, refreshed when something changed.
    tag_rows: Vec<(String, bool, Option<[u8; 3]>)>,
    /// New tag and per-row rename text in the Tags panel.
    tag_name: String,
    tag_renames: BTreeMap<String, String>,
    stats: BTreeMap<TileKey, TileStats>,
    source: Source,
    /// Differs from the file: edited, or split on open.
    unsaved: bool,
    split_on_open: bool,
    overlay_shown: Option<Preview>,
    /// The solid preview of the Push/Pull under way, and the pull it last worked out.
    pull: Option<(PullPreview, Pull)>,
    last_pointer: Option<egui::Pos2>,
    moved_since_click: bool,
    /// Where the box selection being dragged started, on screen.
    boxing: Option<egui::Pos2>,
    /// A file window waiting for the end of the frame.
    dialog: Option<Dialog>,
    /// What to do once the Save As window this question opened has saved.
    after_save: Option<Leaving>,
    /// The window saying which files go where.
    formats_open: bool,
    /// The window asking which format to export to.
    export_open: bool,
    /// The window that checks every solid for geometry errors.
    validation: validate::Check,
    /// The coordinate system window, and the cloud it holds back.
    crs_dialog: Option<crs::CrsDialog>,
    /// The CRS was set in this session, and since then the project was not saved
    /// and no data came in: it may still be changed or removed.
    crs_editable: bool,
    /// The CRS that came with the import that is the project's first undo step:
    /// undoing that import takes it out, and redoing puts it back.
    import_crs: Option<ProjectOrigin>,
    /// The window that asks how a footprint file comes in.
    footprint_dialog: Option<footprint::ImportDialog>,
    /// The window that asks how a DEM comes in.
    dem_dialog: Option<dem::ImportDialog>,
    /// The roof being fitted to points, or fitted and waiting for Apply.
    roof_fit: Option<roof::State>,
    /// "From points" fits one roof, not several parts. Not saved.
    roof_one: bool,
    /// The status bar's way from project-local points to coordinates.
    readout: Option<crs::Readout>,
    /// The import under way, and those waiting for it.
    cloud_import: Option<CloudImport>,
    cloud_queue: Vec<QueuedCloud>,
    /// Clouds the project names whose files could not be read this time. Kept, so
    /// that saving does not forget a disk that is only unplugged.
    clouds_missing: Vec<SavedCloud>,
    /// Footprint layers (LOD 0), and the last id given to one.
    layers: Vec<layers::FootprintLayer>,
    layer_ids: u32,
    /// `None`: imports are off, as when the home folder is unknown.
    cache_dir: Option<PathBuf>,
    /// Screen scale, as a point's size is in screen points.
    ppp: f32,
    ctrl_held: bool,
    /// Another key or button went down while Ctrl was held.
    ctrl_chord: bool,
    error: Option<String>,
    /// What just succeeded, until the next input replaces it.
    notice: Option<String>,
    /// This GPU cannot fill a cut, and the user has been told.
    no_fill_told: bool,
    /// `None`: autosave is off, as when the home folder is unknown.
    autosave: Option<PathBuf>,
    /// When the last autosave ran, and whether anything changed since.
    autosaved_at: f64,
    autosave_stale: bool,
    /// An autosave left by a session that did not end cleanly.
    recovery: bool,
    leaving: Option<Leaving>,
    /// The user answered: the window may close.
    closing: bool,
    /// The CJK face follows the language: new fonts are installed on the next frame.
    fonts_stale: bool,
    /// The OS menu bar, if the platform has one.
    bar: menu::Bar,
    /// Input for the text box that has the keyboard, from menu items the OS
    /// took the keys of. Fed into the next frame.
    forward: Vec<egui::Event>,
    about_open: bool,
    /// The account gate (ADR-015); off in dev builds and tests.
    account: account::Account,
    /// Account data fetched for the user, until the save window has taken it.
    account_data: Option<String>,
    /// What the window title says now, so that it is sent only when it changes.
    title: String,
    #[cfg(test)]
    view_rect: egui::Rect,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, path: Option<String>, bar: menu::Bar) -> Self {
        let rs = cc
            .wgpu_render_state
            .clone()
            .expect("eframe started with the wgpu renderer");
        // The language first: `with_render_state` already names the default paint.
        let lang_file = user_file("lang");
        if let Some(p) = &lang_file {
            wangungis_i18n::set(read_lang(p));
        }
        cc.egui_ctx
            .set_fonts(fonts::definitions(wangungis_i18n::current()));
        let mut app = Self::with_render_state(rs);
        app.bar = bar;
        app.account = account::Account::from_build(user_dir());
        app.lang_file = lang_file;
        app.autosave = default_autosave();
        app.recovery = app.autosave.as_ref().is_some_and(|p| p.exists());
        app.cache_dir = user_file("cache");
        if let Some(dir) = &app.cache_dir {
            // Best effort: nothing is open yet, and a failed cleanup must not stop startup.
            let _ = wangungis_pointcloud::prune_cache(dir, CACHE_LIMIT, &[]);
        }
        app.unit_file = user_file("unit");
        if let Some(p) = &app.unit_file {
            app.unit = read_unit(p);
            app.tool.set_unit(app.unit);
        }
        app.theme_file = user_file("theme");
        let choice = app
            .theme_file
            .as_deref()
            .map(theme::read)
            .unwrap_or_default();
        theme::install(&cc.egui_ctx, choice);
        app.shortcuts_file = user_file("shortcuts.json");
        app.toolbar_file = user_file("toolbar");
        if let Some(p) = &app.toolbar_file {
            app.toolbar = toolbar::read(p);
        }
        // Last: a project's clouds need the folders above.
        if let Some(path) = path {
            app.open_path(Path::new(&path));
        }
        // After the project, as opening one clears the message. Its own error,
        // if it has one, is the one to show.
        let failed = app.error.take();
        app.read_shortcuts();
        app.error = failed.or(app.error.take());
        app
    }

    /// The user's keys. A file that cannot be read leaves the defaults, said
    /// once, and stays as it is until a key is changed.
    fn read_shortcuts(&mut self) {
        let Some(path) = &self.shortcuts_file else {
            return;
        };
        let (keys, broken) = Shortcuts::read(path);
        self.shortcuts = keys;
        if broken {
            self.error = Some(tf("error.shortcuts_broken", &[&path.display()]));
        }
    }

    fn with_render_state(rs: egui_wgpu::RenderState) -> Self {
        let renderer = Renderer::new(&rs.device, COLOR_FORMAT);
        App {
            rs,
            renderer,
            view: None,
            orbit: Orbit::default(),
            fit_pending: false,
            scene: empty_scene(),
            tool: Tool::select(0.01),
            unit: Unit::default(),
            openings: [OpeningKind::Window, OpeningKind::Door].map(OpeningSpec::new),
            parts: Default::default(),
            paint: Some(ready_paint(named_paint(PAINTS[0]))),
            texture: Default::default(),
            unit_file: None,
            toolbar: Default::default(),
            toolbar_file: None,
            shortcuts: Default::default(),
            shortcuts_file: None,
            shortcuts_window: None,
            theme_file: None,
            theme: egui::Theme::Light,
            face_style: FaceStyle::default(),
            color_by_tag: false,
            tag_colors: TagColors::new(),
            tag_color_held: None,
            section_shown: None,
            lang_file: None,
            typed: String::new(),
            outline_rows: Vec::new(),
            outline_expanded: BTreeSet::new(),
            outline_rename: String::new(),
            tag_rows: Vec::new(),
            tag_name: String::new(),
            tag_renames: BTreeMap::new(),
            stats: BTreeMap::new(),
            source: Source::default(),
            unsaved: false,
            split_on_open: false,
            overlay_shown: None,
            pull: None,
            last_pointer: None,
            moved_since_click: false,
            boxing: None,
            dialog: None,
            after_save: None,
            formats_open: false,
            export_open: false,
            validation: validate::Check::default(),
            crs_dialog: None,
            crs_editable: false,
            import_crs: None,
            footprint_dialog: None,
            dem_dialog: None,
            roof_fit: None,
            roof_one: false,
            readout: None,
            cloud_import: None,
            cloud_queue: Vec::new(),
            clouds_missing: Vec::new(),
            layers: Vec::new(),
            layer_ids: 0,
            cache_dir: None,
            ppp: 1.0,
            ctrl_held: false,
            ctrl_chord: false,
            error: None,
            notice: None,
            no_fill_told: false,
            autosave: None,
            autosaved_at: 0.0,
            autosave_stale: false,
            recovery: false,
            leaving: None,
            closing: false,
            fonts_stale: false,
            bar: Default::default(),
            forward: Vec::new(),
            about_open: false,
            account: account::Account::off(),
            account_data: None,
            title: String::new(),
            #[cfg(test)]
            view_rect: egui::Rect::NOTHING,
        }
    }

    /// Starts over on `scene`: every tile uploaded, tool and typing cleared.
    fn adopt(&mut self, scene: Scene) {
        self.scene = scene;
        self.drop_pull();
        self.scene.set_face_policy(face_policy(self.face_style));
        self.validation.clear(self.scene.project());
        self.renderer.clear_tiles();
        self.renderer.clear_clouds();
        self.cancel_cloud_imports();
        self.clouds_missing.clear();
        self.layers.clear();
        self.renderer.clear_layers();
        self.crs_dialog = None;
        self.crs_editable = false;
        self.import_crs = None;
        self.footprint_dialog = None;
        self.dem_dialog = None;
        self.drop_roof_fit();
        self.texture.held = None;
        self.stats.clear();
        self.tag_color_held = None;
        if self.color_by_tag {
            self.tag_colors = self.scene.tag_colors();
        }
        self.tool.reset();
        self.typed.clear();
        self.camera_moved();
        let keys: Vec<TileKey> = self.scene.project().tiles.keys().copied().collect();
        for key in keys {
            self.upload(key);
        }
        self.scene.take_dirty();
        // The ids belong to the project before.
        self.outline_expanded.clear();
        self.refresh_lists();
        // The projection is how this session looks, not part of a project.
        self.orbit = Orbit {
            parallel: self.orbit.parallel,
            ..Orbit::default()
        };
    }

    /// Runs `what`, after asking when that would lose changes.
    fn leave(&mut self, what: Leaving) {
        if self.unsaved {
            self.leaving = Some(what);
        } else {
            self.do_leave(what);
        }
    }

    fn do_leave(&mut self, what: Leaving) {
        self.leaving = None;
        match what {
            Leaving::New => self.new_project(),
            Leaving::Open => self.dialog = Some(Dialog::Open),
            Leaving::Close => {
                // The user chose to lose the changes, or there were none.
                self.drop_autosave();
                self.closing = true;
            }
        }
    }

    fn drop_autosave(&mut self) {
        self.autosave_stale = false;
        if let Some(p) = &self.autosave {
            // Absent is fine: nothing was autosaved yet.
            let _ = std::fs::remove_file(p);
            let _ = std::fs::remove_file(saved_clouds_path(p));
            let _ = std::fs::remove_file(layers::companion_path(p));
        }
    }

    /// Writes the autosave when it is due. Not during a gesture: the kernel may
    /// be mid-edit, and the write is a visible pause on a big model.
    fn run_autosave(&mut self, now: f64) {
        let due = self.autosave_stale
            && !self.tool.busy()
            && now - self.autosaved_at >= AUTOSAVE_S
            && !self.recovery;
        let Some(path) = self.autosave.clone().filter(|_| due) else {
            return;
        };
        self.autosaved_at = now;
        let bytes = self.scene.project().save();
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| write_atomic(&path, &bytes))
            .map_err(|e| e.to_string())
            .and_then(|()| {
                // Both, whatever becomes of the first.
                let (clouds, layers) = (
                    self.write_saved_clouds(&path),
                    self.write_saved_layers(&path),
                );
                clouds.and(layers)
            });
        match written {
            Ok(()) => self.autosave_stale = false,
            Err(e) => self.error = Some(tf("error.autosave_failed", &[&e])),
        }
    }

    /// Takes the autosave of the last session as an unsaved new project.
    fn recover(&mut self) {
        self.recovery = false;
        let Some(path) = self.autosave.clone() else {
            return;
        };
        let opened = std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|b| Project::open(&b).map_err(|e| format!("{e:?}")));
        match opened {
            Ok(project) => {
                self.adopt(Scene::new(project));
                self.source = Source::default();
                self.unsaved = true;
                self.split_on_open = false;
                self.fit_pending = true;
                self.load_saved_clouds(&path);
                self.load_saved_layers(&path);
            }
            Err(e) => self.error = Some(tf("error.autosave_unreadable", &[&e])),
        }
    }

    fn discard_recovery(&mut self) {
        self.recovery = false;
        self.drop_autosave();
    }

    fn new_project(&mut self) {
        self.error = None;
        self.notice = None;
        self.adopt(empty_scene());
        self.source = Source::default();
        self.unsaved = false;
        self.split_on_open = false;
    }

    fn open_path(&mut self, path: &Path) {
        self.error = None;
        self.notice = None;
        let opened = std::fs::read(path)
            .map_err(|e| tf("error.read_failed", &[&path.display(), &e]))
            .and_then(|bytes| {
                Project::open(&bytes)
                    .map(|p| (p, Project::is_container(&bytes)))
                    .map_err(|e| tf("error.open_failed", &[&format!("{e:?}")]))
            });
        match opened {
            Ok((project, container)) => {
                self.split_on_open = !container && project.single().is_none();
                self.unsaved = self.split_on_open;
                self.source = Source {
                    path: Some(path.to_owned()),
                    container,
                };
                self.adopt(Scene::new(project));
                self.fit_pending = true;
                self.load_saved_clouds(path);
                self.load_saved_layers(path);
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Simpan: over the file it came from, or asks where for a new project.
    fn save(&mut self) {
        match self.source.path.clone() {
            Some(path) => self.save_to(&path),
            None => self.dialog = Some(Dialog::SaveAs),
        }
    }

    /// Writes the project to `chosen`, in the format its tile count calls for. The
    /// file window has already asked about replacing `chosen`. It has not asked
    /// about a name changed here, so that one never replaces anything.
    fn save_to(&mut self, chosen: &Path) {
        // Only what was put down gets saved, not what is still on its way.
        self.cancel_gesture();
        self.notice = None;
        let project = self.scene.project();
        let single = project.single().is_some();
        let target = save_target(&self.source, chosen, single);
        if target != chosen && self.source.path.as_deref() != Some(&target) && target.exists() {
            self.error = Some(tf("error.save_exists", &[&target.display()]));
            return;
        }
        let kept = match keep_old_format(&target) {
            Ok(kept) => kept,
            Err(e) => {
                self.error = Some(tf("error.save_backup_failed", &[&target.display(), &e]));
                return;
            }
        };
        match write_atomic(&target, &project.save()) {
            Ok(()) => {
                // What the file says from now on.
                self.crs_editable = false;
                self.notice = kept.map(|k| {
                    let name = k.file_name().unwrap_or_default().to_string_lossy();
                    tf("status.old_format_kept", &[&name])
                });
                self.source = Source {
                    path: Some(target),
                    container: !single,
                };
                self.split_on_open = false;
                self.error = None;
                // Saved means all of it: closing must still ask otherwise.
                let project = self.source.path.clone().expect("set just above");
                // Both, whatever becomes of the first.
                let clouds = self
                    .write_saved_clouds(&project)
                    .map_err(|e| tf("error.save_clouds_failed", &[&e]));
                let layers = self
                    .write_saved_layers(&project)
                    .map_err(|e| tf("error.save_layers_failed", &[&e]));
                match clouds.and(layers) {
                    Ok(()) => {
                        self.unsaved = false;
                        self.drop_autosave();
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            Err(e) => {
                // The target is as it was, so its copy is only in the way.
                if let Some(kept) = kept {
                    let _ = std::fs::remove_file(kept);
                }
                self.error = Some(tf("error.save_failed", &[&target.display(), &e]));
            }
        }
    }

    /// Writes the companion file beside `project`, or removes it when no cloud is
    /// left.
    fn write_saved_clouds(&self, project: &Path) -> Result<(), String> {
        let file = saved_clouds_path(project);
        let dir = project.parent().unwrap_or(Path::new(""));
        let mut saved = self.scene.clouds.saved(dir);
        saved.clouds.extend(self.clouds_missing.iter().cloned());
        if saved.clouds.is_empty() {
            return match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            };
        }
        let bytes = serde_json::to_vec_pretty(&saved).map_err(|e| e.to_string())?;
        write_atomic(&file, &bytes).map_err(|e| e.to_string())
    }

    /// Takes a cloud out of the project. With the last one gone, what was placed by
    /// it goes too, so that the next cloud starts clean.
    fn remove_cloud(&mut self, id: u32) {
        self.cancel_gesture();
        self.scene.clouds.remove(id);
        self.unsaved = true;
        self.autosave_stale = true;
        if self.scene.clouds.is_empty() && self.clouds_missing.is_empty() {
            self.scene.clouds.frame = [0.0; 3];
            self.scene.clouds.slice = None;
            self.scene.clouds.slice_on = false;
        }
    }

    /// Starts moving one cloud, whichever point is clicked as the base.
    fn start_cloud_move(&mut self, id: u32) {
        self.switch_tool(Tool::cloud_move);
        self.tool.set_cloud_target(id);
    }

    /// Puts a moved cloud back where the LAS has it, as one undo step.
    fn reset_cloud_offset(&mut self, id: u32) {
        self.cancel_gesture();
        if let Some(from) = self.scene.clouds.offset_of(id)
            && let Err(e) = self.scene.move_cloud(id, from, [0.0; 3])
        {
            self.error = Some(e.to_string());
        }
        self.sync_edits();
    }

    /// Ends what the tool holds, the way Esc does: a gesture may have moved something
    /// on its way, and only the tool knows where it came from.
    fn cancel_gesture(&mut self) {
        self.boxing = None;
        // Cancel never refuses.
        let _ = self.tool.handle(&mut self.scene, Input::Cancel);
    }

    /// Reads the companion file of a project just opened, if it has one.
    fn load_saved_clouds(&mut self, project: &Path) {
        let file = saved_clouds_path(project);
        let Ok(bytes) = std::fs::read(&file) else {
            return;
        };
        let saved: SavedClouds = match serde_json::from_slice(&bytes) {
            Ok(saved) => saved,
            Err(e) => {
                self.error = Some(tf("error.file_unreadable", &[&file.display(), &e]));
                return;
            }
        };
        self.scene.clouds.apply_saved(&saved);
        let dir = project.parent().unwrap_or(Path::new(""));
        for cloud in saved.clouds {
            self.cloud_queue.push(QueuedCloud {
                source: dir.join(cloud.path),
                visible: cloud.visible,
                restoring: true,
                point_size: cloud.point_size.unwrap_or(saved.point_size),
                offset: cloud.offset,
                hidden_classes: cloud.hidden_classes,
                color_mode: cloud.color_mode,
            });
            self.next_cloud_import();
        }
    }

    /// Imports a LAS in the background. One at a time; the rest wait their turn.
    fn import_cloud(&mut self, source: PathBuf) {
        self.cloud_queue.push(QueuedCloud {
            source,
            visible: true,
            restoring: false,
            point_size: self.scene.clouds.point_size,
            offset: [0.0; 3],
            hidden_classes: Vec::new(),
            color_mode: ColorMode::File,
        });
        self.next_cloud_import();
    }

    /// The EPSG the clouds of this project are held in: the origin's, or else the first
    /// cloud's. `None`: nothing to reproject to.
    fn project_epsg(&self) -> Option<u32> {
        let from_origin = self.scene.project().origin.map(|o| o.epsg);
        from_origin.or_else(|| self.scene.clouds.clouds().iter().find_map(|c| c.info.epsg))
    }

    /// What to do with a LAS whose header has been read. Nothing of it is imported yet.
    fn fit_cloud(&self, header: &LasHeader, queued: &QueuedCloud) -> Fit {
        let source = queued.source.display();
        if let Some(why) = &header.crs_error {
            return Fit::Refuse(tf("cloud.crs_unusable", &[&source, why]));
        }
        if self.project_epsg().is_some() {
            return Fit::Import;
        }
        let brand_new = self.import_undone()
            || self.source.path.is_none() && !self.unsaved && !self.scene.can_undo();
        let blank = brand_new && self.scene.clouds.is_empty();
        if crs::must_ask(blank, false, queued.restoring) {
            return Fit::Ask;
        }
        // Nothing to reproject to: only coordinates in metres can stay as they are.
        match &header.crs {
            Some(las) if !las.is_projected_metric() => {
                Fit::Refuse(tf("cloud.crs_needs_origin", &[&source, &crs_label(las)]))
            }
            _ => Fit::Import,
        }
    }

    fn next_cloud_import(&mut self) {
        // The window that sets the coordinate system keeps the rest waiting.
        let asking = self
            .crs_dialog
            .as_ref()
            .is_some_and(|d| matches!(d.kind, crs::Kind::Edit));
        // The footprint and DEM windows may be about to make the project's CRS: a LAS
        // must not beat them to it.
        if self.cloud_import.is_some()
            || asking
            || self.footprint_dialog.is_some()
            || self.dem_dialog.is_some()
        {
            return;
        }
        while !self.cloud_queue.is_empty() {
            let queued = self.cloud_queue.remove(0);
            // ponytail: the header is read on the UI thread; it reads no points. Ceiling:
            // a file on a slow network share stalls one frame.
            let header = match wangungis_pointcloud::read_header(&queued.source) {
                Ok(header) => header,
                Err(e) => {
                    let message = format!("{}: {e}", queued.source.display());
                    self.cloud_failed(queued, message);
                    continue;
                }
            };
            match self.fit_cloud(&header, &queued) {
                Fit::Import => {
                    if self.start_import(queued, header) {
                        return;
                    }
                }
                Fit::Ask => {
                    self.crs_dialog = Some(crs::CrsDialog::edit(
                        crs::prefill(&header),
                        Some(crs::Pending::Cloud(Box::new((header, queued)))),
                    ));
                    return;
                }
                Fit::Refuse(message) => self.cloud_failed(queued, message),
            }
        }
    }

    /// Starts the import of a LAS the project can take, reprojected to the project's CRS.
    /// `false`: it could not start, was reported, and the queue may go on.
    fn start_import(&mut self, queued: QueuedCloud, header: LasHeader) -> bool {
        let source = queued.source.clone();
        let Some(dir) = self.cache_dir.clone() else {
            self.cloud_failed(queued, t("error.no_cache_dir").into());
            return false;
        };
        let target = self.project_epsg();
        let reprojected = match (&header.crs, target.map(Crs::from_epsg)) {
            (_, Some(Err(e))) => {
                let message = tf("cloud.crs_unusable", &[&source.display(), &e]);
                self.cloud_failed(queued, message);
                return false;
            }
            (Some(from), Some(Ok(to))) if needs_reprojection(from, &to) => Some(tf(
                "cloud.reprojected",
                &[&crs_label(from), &target.unwrap_or_default()],
            )),
            _ => None,
        };
        let progress = Arc::new(Progress::default());
        let (tx, done) = std::sync::mpsc::channel();
        let job = CloudImport {
            queued,
            no_crs: header.crs.is_none(),
            reprojected,
            progress: Arc::clone(&progress),
            done,
        };
        std::thread::spawn(move || {
            // A closed receiver means the project moved on: nothing to tell.
            let _ = tx.send(open_or_import_cloud(&source, &dir, target, &progress));
        });
        self.cloud_import = Some(job);
        true
    }

    /// A LAS that did not come in. Only what the project already named is worth
    /// remembering.
    fn cloud_failed(&mut self, queued: QueuedCloud, message: String) {
        self.error = Some(message);
        if queued.restoring {
            self.clouds_missing.push(SavedCloud {
                path: queued.source,
                visible: queued.visible,
                point_size: Some(queued.point_size),
                offset: queued.offset,
                hidden_classes: queued.hidden_classes,
                color_mode: queued.color_mode,
            });
        }
    }

    fn cancel_cloud_imports(&mut self) {
        self.cloud_queue.clear();
        if let Some(job) = self.cloud_import.take() {
            job.progress.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Picks up an import that has finished.
    fn poll_cloud_import(&mut self) {
        let Some(job) = &self.cloud_import else {
            return;
        };
        let answer = match job.done.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(answer) => answer,
            // The thread died without answering.
            Err(TryRecvError::Disconnected) => Err(ImportError::Panicked),
        };
        let job = self.cloud_import.take().expect("checked above");
        match answer {
            Ok(file) => {
                let notes = ImportNotes {
                    no_crs: job.no_crs,
                    reprojected: job.reprojected,
                };
                self.place_cloud(file, job.queued, notes);
            }
            Err(ImportError::Cancelled) => self.notice = Some(t("cloud.cancelled").into()),
            Err(e) => {
                let message = format!("{}: {e}", job.queued.source.display());
                self.cloud_failed(job.queued, message);
            }
        }
        self.next_cloud_import();
    }

    /// Puts a cloud, already in the project's CRS, into the project. One with work in it
    /// and no origin keeps its coordinates, so that the work stays beside it; the first
    /// cloud then sets the frame, which a CRS set later takes as its origin.
    fn place_cloud(&mut self, file: CloudFile, queued: QueuedCloud, notes: ImportNotes) {
        let QueuedCloud {
            source,
            visible,
            restoring,
            point_size,
            offset,
            hidden_classes,
            color_mode,
        } = queued;
        let center: [f64; 3] = std::array::from_fn(|k| {
            if k == 2 {
                0.0
            } else {
                ((file.info.min[k] + file.info.max[k]) / 2.0).round()
            }
        });
        let mut said = Vec::new();
        if let Some(o) = self.scene.project().origin {
            self.scene.clouds.frame = o.origin;
        } else if self.scene.clouds.is_empty() && self.scene.clouds.frame == [0.0; 3] {
            self.scene.clouds.frame = center;
            said.push(t("cloud.note_no_origin").to_owned());
        }
        if notes.no_crs {
            said.push(t("cloud.note_no_crs").to_owned());
        }
        said.extend(notes.reprojected);
        let points = file.info.points;
        let id = self.scene.clouds.add(file, source);
        self.scene.clouds.set_visible(id, visible);
        self.scene.clouds.set_point_size(id, point_size);
        self.scene.clouds.set_color_mode(id, color_mode);
        for class in hidden_classes {
            self.scene.clouds.set_class_visible(id, class, false);
        }
        // From a file that may have been edited: as far as a move could take it.
        if offset.iter().all(|v| v.abs() <= PROJECT_BOUND_M) {
            self.scene.clouds.set_offset(id, offset);
        } else {
            said.push(t("cloud.note_offset_ignored").to_owned());
        }
        self.fit_pending = true;
        if !restoring {
            self.unsaved = true;
            self.autosave_stale = true;
            self.crs_editable = false;
        }
        let said = if said.is_empty() {
            String::new()
        } else {
            format!(" {}", said.join(" "))
        };
        self.notice = Some(tf("cloud.loaded", &[&points, &said]));
    }

    /// Brings the clouds up to this view: takes in what was read, decides what to
    /// draw, uploads what changed.
    fn update_clouds(&mut self, cam: &wangungis_render::Camera, viewport: [u32; 2]) {
        let height = f64::from(viewport[1].max(1));
        let (focal_px, parallel) = match cam.projection {
            Projection::Perspective { fovy } => {
                (height / (2.0 * (f64::from(fovy) / 2.0).tan()), false)
            }
            Projection::Parallel { height: m } => (height / f64::from(m), true),
        };
        let view = CloudView {
            eye: cam.eye,
            view_proj: cam.view_proj_at_eye(),
            focal_px,
            parallel,
            scale: f64::from(self.ppp),
        };
        let clouds = &mut self.scene.clouds;
        clouds.poll();
        clouds.plan(&view);
        if let Some(e) = clouds.error.take() {
            self.error = Some(e);
        }
        for id in clouds.take_removed() {
            self.renderer.remove_cloud(id);
        }
        let device = &self.rs.device;
        let renderer = &mut self.renderer;
        clouds.take_changed(|chunk| renderer.set_cloud_chunk(device, chunk));
        renderer.prepare_clouds(
            &self.rs.queue,
            cam,
            clouds.draws(),
            viewport,
            self.ppp,
            clouds.active_slice(),
        );
    }

    /// Writes the project to `target` as the format its extension names.
    fn export_to(&mut self, target: &Path) {
        self.notice = None;
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        // CityJSON is `.city.json`; any `.json` is taken as it.
        let format = if name.ends_with(".json") {
            Some("cityjson".to_owned())
        } else {
            target
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .filter(|e| wangungis_io::FORMATS.contains(&e.as_str()))
        };
        let Some(format) = format else {
            self.error = Some(tf(
                "error.bad_export_name",
                &[&wangungis_io::FORMATS.join(", ")],
            ));
            return;
        };
        let mut skipped = 0;
        let written = if format == "cityjson" || format == "gml" {
            let report = if format == "gml" {
                wangungis_io::export_citygml_report(self.scene.project(), None)
            } else {
                wangungis_io::export_cityjson_report(self.scene.project(), None)
            };
            report.map(|(bytes, r)| {
                skipped = r.skipped;
                bytes
            })
        } else {
            wangungis_io::export(self.scene.project(), &format)
        }
        .map_err(|e| match e {
            wangungis_io::ExportError::NothingToExport => t("error.export_nothing").to_string(),
            wangungis_io::ExportError::Degenerate => t("error.export_degenerate").to_string(),
            other => tf("error.export_failed", &[&format!("{other:?}")]),
        })
        .and_then(|bytes| write_atomic(target, &bytes).map_err(|e| e.to_string()));
        // Georeference files beside the mesh: the export stands even if one fails.
        let mut sidecar_error = None;
        if written.is_ok() {
            for (suffix, bytes) in wangungis_io::sidecars(self.scene.project(), &format) {
                let path = sidecar_path(target, suffix);
                if let Err(e) = write_atomic(&path, &bytes) {
                    let msg = format!("{}: {e}", path.display());
                    sidecar_error.get_or_insert_with(|| tf("error.export_sidecar", &[&msg]));
                }
            }
        }
        match written {
            Ok(()) if sidecar_error.is_some() => self.error = sidecar_error,
            Ok(()) => {
                self.error = None;
                self.notice = Some(if skipped > 0 {
                    tf("status.exported_skipped", &[&target.display(), &skipped])
                } else {
                    tf("status.exported", &[&target.display()])
                });
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Writes the project as a 3D Tiles tileset into the empty folder `dir`.
    fn export_3dtiles_to(&mut self, dir: &Path) {
        self.notice = None;
        let empty = std::fs::read_dir(dir).map(|mut d| d.next().is_none());
        if !empty.as_ref().is_ok_and(|e| *e) {
            self.error = Some(match empty {
                Ok(_) => tf("error.export_folder_not_empty", &[&dir.display()]),
                Err(e) => e.to_string(),
            });
            return;
        }
        let written = wangungis_io::export_3dtiles(self.scene.project())
            .map_err(|e| match e {
                wangungis_io::ExportError::NothingToExport => t("error.export_nothing").to_string(),
                other => tf("error.export_failed", &[&format!("{other:?}")]),
            })
            .and_then(|files| {
                // Tiles first, tileset.json (first in the list) last: a failure part way
                // leaves no tileset pointing at missing tiles.
                for (name, bytes) in files.iter().rev() {
                    let path = dir.join(name);
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    write_atomic(&path, bytes).map_err(|e| e.to_string())?;
                }
                Ok(files.len() - 1)
            });
        match written {
            Ok(tiles) => {
                self.error = None;
                self.notice = Some(tf("status.exported_3dtiles", &[&dir.display(), &tiles]));
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Acts on what a file window answered. `None`: it was cancelled.
    fn answer_dialog(&mut self, dialog: Dialog, path: Option<PathBuf>) {
        let after_save = self.after_save.take();
        let account_data = if dialog == Dialog::AccountData {
            self.account_data.take()
        } else {
            None
        };
        let Some(path) = path else {
            return;
        };
        match dialog {
            Dialog::Open => self.open_path(&path),
            Dialog::SaveAs => {
                self.save_to(&path);
                if let Some(what) = after_save.filter(|_| !self.unsaved) {
                    self.do_leave(what);
                }
            }
            // Not every system's file window adds the extension.
            Dialog::Export(ext) if path.extension().is_none() => {
                self.export_to(&path.with_extension(ext));
            }
            Dialog::Export(_) => self.export_to(&path),
            Dialog::Export3dTiles => self.export_3dtiles_to(&path),
            Dialog::ImportCloud => self.import_cloud(path),
            Dialog::ImportFootprints => self.open_footprints(&path),
            Dialog::ImportDem => self.open_dem(&path),
            Dialog::ImportTexture => self.import_texture(&path),
            Dialog::RoofDsm => self.fit_roof_from_dsm(&path),
            Dialog::AccountData => {
                let written = write_atomic(&path, account_data.unwrap_or_default().as_bytes());
                match written {
                    Ok(()) => {
                        self.error = None;
                        self.notice = Some(tf("account.exported", &[&path.display()]));
                    }
                    Err(e) => self.error = Some(tf("account.failed", &[&e])),
                }
            }
        }
    }

    /// Shows the OS file window, which holds this frame until it closes.
    // ponytail: blocking. Nothing else can happen meanwhile, as in any modal window.
    #[cfg(not(test))]
    fn run_dialog(&mut self, dialog: Dialog) {
        let single = self.scene.project().single().is_some();
        let opened_at = std::time::Instant::now();
        self.bar.suspend();
        let picked = dialog.window(self.source.path.as_deref(), single);
        self.bar.resume();
        // rfd answers a missing portal and zenity the same as a cancel. Nobody
        // cancels this fast.
        // ponytail: timing guess, as rfd gives no error to read.
        #[cfg(target_os = "linux")]
        if picked.is_none() && opened_at.elapsed().as_millis() < 150 {
            self.error = Some(t("error.no_file_window").into());
        }
        #[cfg(not(target_os = "linux"))]
        let _ = opened_at;
        self.answer_dialog(dialog, picked);
    }

    /// Rebuilds one tile's mesh and numbers from its document.
    fn upload(&mut self, key: TileKey) {
        let Some(doc) = self.scene.project().tiles.get(&key) else {
            return;
        };
        let colors = self.color_by_tag.then_some(&self.tag_colors);
        match TileMesh::from_document_by_tag(doc, colors) {
            Ok(mesh) => {
                self.renderer
                    .add_tile(&self.rs.device, &self.rs.queue, key.center(), &mesh);
                self.stats.insert(
                    key,
                    TileStats {
                        objects: doc
                            .visible_object_ids()
                            .into_iter()
                            .filter(|id| node_visible(doc, NodeId::Object(*id)))
                            .count(),
                        triangles: mesh.triangle_count(),
                        bounds: mesh.bounds(),
                    },
                );
            }
            Err(e) => {
                self.error = Some(tf(
                    "error.mesh_failed",
                    &[&format!("{key:?}"), &format!("{e:?}")],
                ));
            }
        }
    }

    /// Re-uploads whatever the last edit touched.
    fn sync_edits(&mut self) {
        if self.scene.take_clouds_moved() {
            self.unsaved = true;
            self.autosave_stale = true;
        }
        let mut dirty = self.scene.take_dirty();
        if !dirty.is_empty() {
            // It was a copy of the tile before.
            self.drop_pull();
            self.refresh_lists();
            self.validation.changed(self.scene.project());
            self.unsaved = true;
            self.autosave_stale = true;
            self.check_roof_fit();
            // Guides are in the overlay.
            self.overlay_shown = None;
            // A colour reaches tiles the edit did not touch.
            if self.color_by_tag {
                let colors = self.scene.tag_colors();
                if colors != self.tag_colors {
                    self.tag_colors = colors;
                    dirty.extend(self.scene.project().tiles.keys().copied());
                }
            }
        }
        for key in dirty {
            self.upload(key);
        }
    }

    fn feed(&mut self, input: Input) {
        let slice_before = (self.scene.clouds.slice, self.scene.clouds.slice_on);
        if !matches!(input, Input::Hover(_)) {
            self.notice = None;
        }
        match input {
            Input::Hover(_) => self.moved_since_click = true,
            // What a click picked sits pixels from the pointer, because of
            // snapping. That is no direction until the mouse moves.
            Input::Click(_) | Input::ClickAdd(_) => self.moved_since_click = false,
            // Anything else changes what the parked pointer means to the tool.
            _ if self.moved_since_click => self.last_pointer = None,
            _ => {}
        }
        let section_before = self.scene.project().section();
        let guides = self.scene.guide_lines().len();
        match self.tool.handle(&mut self.scene, input) {
            Ok(()) if self.scene.guide_lines().len() > guides => {
                self.notice = Some(t("status.guide_made").into());
            }
            Ok(()) => {}
            Err(e) => self.error = Some(e.to_string()),
        }
        if let Some(done) = self.tool.take_notice() {
            self.notice = Some(done);
        }
        if let Some(spec) = self.tool.opening_spec() {
            self.openings[spec.kind as usize] = spec;
        }
        // The box is saved with the project.
        // So is the section plane.
        if (self.scene.clouds.slice, self.scene.clouds.slice_on) != slice_before
            || self.scene.project().section() != section_before
        {
            self.unsaved = true;
            self.autosave_stale = true;
        }
        self.sync_edits();
    }

    fn switch_tool(&mut self, make: fn(f64) -> Tool) {
        let picked = self.tool.picked_nodes();
        let opening = self.selected_opening();
        self.cancel_gesture();
        self.drop_roof_fit();
        self.tool = make(0.01);
        if let Some(fresh) = self.tool.opening_spec() {
            self.tool
                .set_opening_spec(self.openings[fresh.kind as usize]);
        }
        self.apply_part_settings();
        self.tool.carry_selection(&self.scene, picked);
        self.tool.carry_opening(&self.scene, opening);
        let [x, y, z] = self.orbit.eye();
        self.tool
            .show_section(&mut self.scene, Some(Point3::new(x, y, z)));
        self.tool.set_unit(self.unit);
        self.tool.set_paint(self.paint.clone());
        self.typed.clear();
        self.error = None;
        // The parked pointer has something to tell the new tool.
        self.last_pointer = None;
    }

    fn set_paint(&mut self, paint: Option<Paint>) {
        self.tool.set_paint(paint.clone());
        self.paint = paint;
    }

    /// The colors, shown while the Paint Bucket is the tool.
    fn paint_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(t("paint.label"));
            for ready in PAINTS {
                let [r, g, b] = ready.1;
                let swatch = egui::Button::new("")
                    .fill(egui::Color32::from_rgb(r, g, b))
                    .min_size(egui::vec2(20.0, 20.0));
                if ui.add(swatch).on_hover_text(t(ready.0)).clicked() {
                    self.set_paint(Some(ready_paint(named_paint(ready))));
                }
            }
            let held = self.paint.as_ref().map(|p| p.color);
            let mut rgb = held.map_or([255; 3], |c| [c.r, c.g, c.b]);
            if ui.color_edit_button_srgb(&mut rgb).changed() {
                let name = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
                self.set_paint(Some(ready_paint((&name, rgb))));
            }
            if ui.button(t("paint.clear")).clicked() {
                self.set_paint(None);
            }
            ui.label(self.paint.as_ref().map_or(t("paint.none"), |p| &p.name));
            self.texture_picker(ui);
        });
    }

    fn set_lang(&mut self, lang: Lang) {
        // The picked preset is renamed into the new language; a custom color keeps its name.
        let preset = self
            .paint
            .as_ref()
            .filter(|p| p.texture.is_none())
            .and_then(|p| PAINTS.iter().find(|(key, _)| t(key) == p.name).copied());
        let face = fonts::cjk_face(wangungis_i18n::current());
        wangungis_i18n::set(lang);
        self.fonts_stale |= fonts::cjk_face(lang) != face;
        if let Some(preset) = preset {
            self.paint = Some(ready_paint(named_paint(preset)));
        }
        if let Some(p) = &self.lang_file {
            let written = p
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(p, lang.code()));
            if let Err(e) = written {
                self.error = Some(tf("error.lang_not_saved", &[&e]));
            }
        }
    }

    fn set_unit(&mut self, unit: Unit) {
        self.unit = unit;
        self.tool.set_unit(unit);
        if let Some(p) = &self.unit_file {
            let written = p
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(p, unit.label()));
            if let Err(e) = written {
                self.error = Some(tf("error.unit_not_saved", &[&e]));
            }
        }
    }

    fn set_theme(&mut self, ctx: &egui::Context, choice: egui::ThemePreference) {
        ctx.set_theme(choice);
        ctx.request_repaint();
        if let Some(p) = &self.theme_file {
            let written = p
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(p, theme::code(choice)));
            if let Err(e) = written {
                self.error = Some(tf("error.theme_not_saved", &[&e]));
            }
        }
    }

    /// Runs `edit` on what Select holds, then starts the tool over: the ids it
    /// held may be gone. A node the edit hands back is picked.
    fn on_picked(
        &mut self,
        edit: impl FnOnce(
            &mut Scene,
            TileKey,
            &[kernel::NodeId],
        ) -> Result<Option<NodeId>, wangungis_tools::EditError>,
    ) {
        self.notice = None;
        let Some((tile, nodes)) = self.tool.picked_nodes() else {
            self.error = Some(t("error.pick_first").into());
            return;
        };
        let made = match edit(&mut self.scene, tile, &nodes) {
            Ok(made) => {
                self.error = None;
                made
            }
            Err(e) => {
                self.error = Some(e.to_string());
                None
            }
        };
        self.tool.reset();
        self.sync_edits();
        if let Some(node) = made {
            self.tool.pick_node(&self.scene, tile, node);
        }
    }

    /// Group or Component, by `make`.
    fn group_picked(
        &mut self,
        make: fn(&mut Scene, TileKey, &[NodeId]) -> Result<NodeId, wangungis_tools::EditError>,
    ) {
        if matches!(self.tool.selected(), Some(Target::Region { .. })) {
            self.notice = None;
            self.error = Some(t("error.group_drawing").into());
            return;
        }
        self.on_picked(|s, t, n| make(s, t, n).map(Some));
    }

    fn dissolve_picked(&mut self) {
        self.on_picked(|s, t, n| s.dissolve(t, n).map(|()| None));
    }

    /// What the side panel lists. Walks the project: not for every frame.
    fn refresh_lists(&mut self) {
        self.tag_rows = self.scene.tags();
        self.outline_rows = self.scene.outline_rows(&self.outline_expanded);
    }

    fn outline_toggle(&mut self, tile: TileKey, node: NodeId) {
        if !self.outline_expanded.remove(&(tile, node)) {
            self.outline_expanded.insert((tile, node));
        }
        self.outline_rows = self.scene.outline_rows(&self.outline_expanded);
    }

    /// Picks the top-level node a row sits under: what is inside needs opening.
    fn outline_pick(&mut self, tile: TileKey, top: NodeId) {
        self.error = None;
        self.typed.clear();
        self.tool.pick_node(&self.scene, tile, top);
    }

    fn outline_open(&mut self, tile: TileKey, top: NodeId) {
        self.outline_pick(tile, top);
        if !matches!(top, NodeId::Object(_)) {
            self.enter_picked();
        }
    }

    fn set_node_visible(&mut self, tile: TileKey, node: NodeId, visible: bool) {
        self.scene.set_node_hidden(tile, node, !visible);
        self.tool.reset();
        self.sync_edits();
    }

    /// Every building at `lod`, or at the highest it has.
    fn show_lod_all(&mut self, lod: Option<u8>) {
        if self.scene.session().is_some() {
            self.error = Some(wangungis_tools::EditError::OutOfScope.to_string());
            return;
        }
        self.scene.show_lod_all(lod);
        self.error = None;
        self.notice = Some(match lod {
            Some(lod) => tf("status.lod_shown", &[&lod]),
            None => t("status.lod_highest").into(),
        });
        // What was picked may be out of sight now.
        self.tool.reset();
        self.sync_edits();
    }

    /// The picked building at `lod`; it stays picked.
    fn show_lod(&mut self, lod: u8) {
        self.on_picked(|s, t, n| match n {
            [node] => s.show_lod(t, *node, lod).map(|()| Some(*node)),
            _ => Err(wangungis_tools::EditError::OutOfScope),
        });
        if self.error.is_none() {
            self.notice = Some(tf("status.lod_shown", &[&lod]));
        }
    }

    /// LOD 2 and 1 of the picked building, which is then picked as a whole.
    fn make_lower_lods(&mut self) {
        self.on_picked(|s, t, n| {
            let [node] = *n else {
                return Err(wangungis_tools::EditError::OutOfScope);
            };
            s.make_lower_lods(t, node)?;
            let doc = s.project().tiles.get(&t);
            Ok(Some(doc.map_or(node, |d| picked_after(d, node))))
        });
        if self.error.is_none() {
            self.notice = Some(t("status.lods_made").into());
        }
    }

    fn rename_picked(&mut self, name: &str) {
        let name = name.to_owned();
        self.on_picked(move |s, t, n| match n {
            [node] => s.rename_node(t, *node, &name).map(|()| None),
            _ => Err(wangungis_tools::EditError::Unsupported("error.rename_many")),
        });
    }

    fn outline_panel(&mut self, ui: &mut egui::Ui) {
        let zoom = self
            .shortcuts
            .label(crate::menu::Action::ZoomSelection, "menu.zoom_selection");
        enum Action {
            Toggle(TileKey, NodeId),
            Pick(TileKey, NodeId),
            Open(TileKey, NodeId),
            Visible(TileKey, NodeId, bool),
            Rename,
            /// The row's node, or what is picked already.
            Zoom(Option<(TileKey, NodeId)>),
        }
        let mut action = None;
        egui::CollapsingHeader::new(t("panel.outliner"))
            .default_open(true)
            .show(ui, |ui| {
                let picked = self.tool.picked_nodes();
                let many_tiles = self.scene.project().tiles.len() > 1;
                let height = ui.spacing().interact_size.y;
                // Only the lines in view are laid out: a city has tens of thousands.
                egui::ScrollArea::vertical()
                    .id_salt("outliner")
                    .max_height(280.0)
                    .auto_shrink([false, true])
                    .show_rows(ui, height, self.outline_rows.len(), |ui, lines| {
                        for row in &self.outline_rows[lines] {
                            ui.horizontal(|ui| {
                                ui.add_space(row.depth as f32 * 12.0);
                                if row.has_children {
                                    let mark = if row.expanded { "-" } else { "+" };
                                    if ui.small_button(mark).clicked() {
                                        action = Some(Action::Toggle(row.tile, row.node));
                                    }
                                }
                                let mut visible = !row.hidden;
                                if ui.checkbox(&mut visible, "").changed() {
                                    action = Some(Action::Visible(row.tile, row.node, visible));
                                }
                                let held = picked
                                    .as_ref()
                                    .is_some_and(|(t, n)| *t == row.tile && n.contains(&row.node));
                                let text = if many_tiles {
                                    format!("{} [{},{}]", row.name, row.tile.i, row.tile.j)
                                } else {
                                    row.name.clone()
                                };
                                let line = ui.selectable_label(held, text);
                                line.context_menu(|ui| {
                                    if ui.button(&zoom).clicked() {
                                        action = Some(Action::Zoom(Some((row.tile, row.top))));
                                        ui.close();
                                    }
                                });
                                if line.double_clicked() {
                                    action = Some(Action::Open(row.tile, row.top));
                                } else if line.clicked() {
                                    action = Some(Action::Pick(row.tile, row.top));
                                }
                            });
                        }
                    });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.outline_rename).desired_width(120.0),
                    );
                    if ui
                        .add_enabled(picked.is_some(), egui::Button::new(t("panel.rename")))
                        .clicked()
                    {
                        action = Some(Action::Rename);
                    }
                });
                if ui
                    .add_enabled(self.has_selection(), egui::Button::new(&zoom))
                    .clicked()
                {
                    action = Some(Action::Zoom(None));
                }
            });
        match action {
            Some(Action::Toggle(tile, node)) => self.outline_toggle(tile, node),
            Some(Action::Pick(tile, top)) => self.outline_pick(tile, top),
            Some(Action::Open(tile, top)) => self.outline_open(tile, top),
            Some(Action::Visible(tile, node, visible)) => {
                self.set_node_visible(tile, node, visible);
            }
            Some(Action::Rename) => {
                let name = std::mem::take(&mut self.outline_rename);
                self.rename_picked(&name);
            }
            Some(Action::Zoom(row)) => {
                if let Some((tile, top)) = row {
                    self.outline_pick(tile, top);
                }
                self.zoom_selection();
            }
            None => {}
        }
    }

    fn tag_picked(&mut self, name: &str) {
        let name = name.to_owned();
        self.on_picked(move |s, t, n| s.tag_nodes(t, n, &name).map(|()| None));
    }

    fn untag_picked(&mut self, name: &str) {
        let name = name.to_owned();
        self.on_picked(move |s, t, n| s.untag_nodes(t, n, &name).map(|()| None));
    }

    fn set_tag_visible(&mut self, name: &str, visible: bool) {
        match self.scene.set_tag_hidden(name, !visible) {
            Ok(()) => self.error = None,
            Err(e) => self.error = Some(e.to_string()),
        }
        self.tool.reset();
        self.sync_edits();
    }

    fn set_tag_color(&mut self, name: &str, color: Option<[u8; 3]>) {
        match self.scene.set_tag_color(name, color) {
            Ok(()) => self.error = None,
            Err(e) => self.error = Some(e.to_string()),
        }
        self.sync_edits();
    }

    fn rename_tag(&mut self, old: &str, new: &str) {
        match self.scene.rename_tag(old, new) {
            Ok(()) => self.error = None,
            Err(e) => self.error = Some(e.to_string()),
        }
        self.tool.reset();
        self.sync_edits();
    }

    fn delete_tag(&mut self, name: &str) {
        match self.scene.delete_tag(name) {
            Ok(()) => self.error = None,
            Err(e) => self.error = Some(e.to_string()),
        }
        self.tool.reset();
        self.sync_edits();
    }

    fn tags_panel(&mut self, ui: &mut egui::Ui) {
        enum Action {
            Visible(String, bool),
            Give(String),
            Take(String),
            Rename(String, String),
            Delete(String),
            Color(String, Option<[u8; 3]>),
        }

        let mut action = None;
        egui::CollapsingHeader::new(t("panel.tags"))
            .default_open(true)
            .show(ui, |ui| {
                let picked = self.tool.picked_nodes().is_some();
                if !picked {
                    ui.label(t("error.pick_first"));
                }
                for (name, hidden, color) in self.tag_rows.clone() {
                    ui.horizontal_wrapped(|ui| {
                        let mut visible = !hidden;
                        if ui.checkbox(&mut visible, "").changed() {
                            action = Some(Action::Visible(name.clone(), visible));
                        }
                        ui.label(&name);
                        if ui
                            .add_enabled(picked, egui::Button::new(t("panel.tag_give")))
                            .clicked()
                        {
                            action = Some(Action::Give(name.clone()));
                        }
                        if ui
                            .add_enabled(picked, egui::Button::new(t("panel.tag_take")))
                            .clicked()
                        {
                            action = Some(Action::Take(name.clone()));
                        }
                        if ui.button(t("panel.tag_delete")).clicked() {
                            action = Some(Action::Delete(name.clone()));
                        }
                    });
                    ui.horizontal(|ui| {
                        let held = self.tag_color_held.as_ref().filter(|h| h.0 == name);
                        let mut rgb = held.map(|h| h.1).or(color).unwrap_or([200; 3]);
                        let swatch = ui.color_edit_button_srgb(&mut rgb);
                        if swatch.on_hover_text(t("panel.tag_color")).changed() {
                            self.tag_color_held = Some((name.clone(), rgb));
                        }
                        let clear = egui::Button::new(t("panel.tag_color_clear"));
                        if ui.add_enabled(color.is_some(), clear).clicked() {
                            action = Some(Action::Color(name.clone(), None));
                        }
                    });
                    ui.horizontal(|ui| {
                        let rename = self.tag_renames.entry(name.clone()).or_insert(name.clone());
                        ui.add(egui::TextEdit::singleline(rename).desired_width(120.0));
                        if ui.button(t("panel.rename")).clicked() {
                            action = Some(Action::Rename(name.clone(), rename.clone()));
                        }
                    });
                    ui.separator();
                }
                ui.label(t("panel.tag_new"));
                ui.add(egui::TextEdit::singleline(&mut self.tag_name).id(tag_name_id()));
                if ui
                    .add_enabled(picked, egui::Button::new(t("panel.tag_create")))
                    .clicked()
                {
                    action = Some(Action::Give(std::mem::take(&mut self.tag_name)));
                }
            });

        // A drag in the picker is one undo step: wait until it ends.
        if action.is_none()
            && !ui.input(|i| i.pointer.any_down())
            && let Some((name, rgb)) = self.tag_color_held.take()
        {
            action = Some(Action::Color(name, Some(rgb)));
        }

        match action {
            Some(Action::Color(name, color)) => self.set_tag_color(&name, color),
            Some(Action::Visible(name, visible)) => self.set_tag_visible(&name, visible),
            Some(Action::Give(name)) => self.tag_picked(&name),
            Some(Action::Take(name)) => self.untag_picked(&name),
            Some(Action::Rename(old, new)) => {
                self.rename_tag(&old, &new);
                if self.error.is_none() {
                    self.tag_renames.remove(&old);
                }
            }
            Some(Action::Delete(name)) => {
                self.delete_tag(&name);
                if self.error.is_none() {
                    self.tag_renames.remove(&name);
                }
            }
            None => {}
        }
    }

    /// Opens the one group or component that is picked.
    fn enter_picked(&mut self) {
        self.on_picked(|s, t, n| match n {
            [node] => s.enter(t, *node).map(|()| None),
            _ => Err(wangungis_tools::EditError::Unsupported("error.edit_many")),
        });
    }

    fn leave_session(&mut self) {
        self.notice = None;
        match self.scene.leave() {
            Ok(_) => self.error = None,
            Err(e) => self.error = Some(e.to_string()),
        }
        self.tool.reset();
        self.sync_edits();
    }

    /// What is open for editing, for the status bar.
    // ponytail: an open group shows as "Grup", Hew gives no name while it is hidden.
    fn session_label(&self) -> Option<String> {
        let (tile, stack) = self.scene.session()?;
        let names: Vec<_> = stack
            .into_iter()
            .map(|n| self.scene.node_name(tile, n))
            .collect();
        Some(tf("status.editing", &[&names.join(" > ")]))
    }

    /// The window or door picked, if it is still there.
    fn selected_opening(&self) -> Option<OpeningRef> {
        self.scene.opening_now(&self.tool.selected_opening()?)
    }

    fn delete_picked(&mut self) {
        if let Some(o) = self.selected_opening() {
            self.notice = None;
            match self.scene.remove_opening(&o) {
                Ok(()) => {
                    self.error = None;
                    self.tool.reset();
                    self.sync_edits();
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        } else if self.tool.picked_nodes().is_some() {
            self.on_picked(|s, t, n| s.delete_nodes(t, n).map(|()| None));
        }
    }

    /// Runs a menu action. Menu clicks, native menu shortcuts and, without a native
    /// menu, the Cmd/Ctrl keys all come here: one place per action.
    fn apply(&mut self, ctx: &egui::Context, action: Action) {
        if action.is_text_edit() && ctx.text_edit_focused() {
            self.forward_to_text(ctx, action);
            return;
        }
        // Windows that ask something own the input; these can still be used.
        if self.modal()
            && !matches!(
                action,
                Action::Quit | Action::About | Action::SetLang(_) | Action::SetTheme(_)
            )
        {
            return;
        }
        // Locked: the project can still be saved and exported (ADR-015), nothing else.
        if self.account.locked()
            && !matches!(
                action,
                Action::Quit
                    | Action::SetLang(_)
                    | Action::SetTheme(_)
                    | Action::Save
                    | Action::SaveAs
                    | Action::Export
                    | Action::Export3dTiles
            )
        {
            return;
        }
        match action {
            Action::New => self.leave(Leaving::New),
            Action::Open => self.leave(Leaving::Open),
            Action::Save => self.save(),
            Action::SaveAs => self.dialog = Some(Dialog::SaveAs),
            Action::Export => self.export_open = true,
            Action::Export3dTiles => self.dialog = Some(Dialog::Export3dTiles),
            Action::ImportCloud => self.dialog = Some(Dialog::ImportCloud),
            Action::ImportFootprints => self.dialog = Some(Dialog::ImportFootprints),
            Action::ImportDem => self.dialog = Some(Dialog::ImportDem),
            Action::ProjectCrs => self.open_crs_dialog(),
            Action::Formats => self.formats_open = true,
            Action::Validate => {
                self.validation.open = true;
                self.validation.run(self.scene.project());
            }
            Action::Undo => self.undo(),
            Action::Redo => self.redo(),
            // Cmd+G, or whatever key deletes, is not for the model while a text box
            // has the keyboard.
            Action::Delete | Action::Group | Action::MakeComponent | Action::Dissolve
                if ctx.text_edit_focused() => {}
            Action::Delete => self.delete_picked(),
            Action::Group => self.group_picked(Scene::group),
            Action::MakeComponent => self.group_picked(Scene::make_component),
            Action::Dissolve => self.dissolve_picked(),
            // Only a text box has anything to cut, copy, paste or select.
            Action::Cut | Action::Copy | Action::Paste | Action::SelectAll => {}
            Action::Tool(i) => self.switch_tool(TOOLS[i].2),
            Action::ZoomExtents => self.fit_pending = true,
            Action::ZoomSelection => self.zoom_selection(),
            Action::ShowLod(lod) => self.show_lod_all((lod > 0).then_some(lod)),
            Action::ResetToolbar => self.set_toolbar(Default::default()),
            Action::Shortcuts => {
                self.shortcuts_window.get_or_insert_default();
            }
            Action::View(i) => {
                let (_, yaw, pitch) = camera::VIEWS[i];
                self.orbit.yaw = yaw;
                self.orbit.pitch = pitch;
                self.camera_moved();
            }
            Action::SetLang(lang) => self.set_lang(lang),
            Action::SetTheme(choice) => self.set_theme(ctx, choice),
            Action::ColorByTag => {
                self.color_by_tag = !self.color_by_tag;
                self.tag_colors = if self.color_by_tag {
                    self.scene.tag_colors()
                } else {
                    TagColors::new()
                };
                // How it looks only: the project is not changed.
                self.drop_pull();
                let keys: Vec<TileKey> = self.scene.project().tiles.keys().copied().collect();
                for key in keys {
                    self.upload(key);
                }
                self.camera_moved();
            }
            Action::Style(style) => {
                self.face_style = style;
                self.renderer.set_face_style(style);
                self.scene.set_face_policy(face_policy(style));
                self.overlay_shown = None;
                self.camera_moved();
            }
            Action::SectionActive => self.change_section(|s| {
                Some(SectionPlane {
                    active: !s.active,
                    ..s
                })
            }),
            Action::SectionFlip => self.change_section(|s| {
                Some(SectionPlane {
                    normal: s.normal.map(|v| -v),
                    ..s
                })
            }),
            Action::SectionDelete => self.change_section(|_| None),
            Action::Parallel(parallel) => {
                self.orbit.parallel = parallel;
                self.camera_moved();
            }
            Action::About => self.about_open = true,
            Action::Account => self.account.open_window(ctx),
            Action::Quit => self.leave(Leaving::Close),
        }
    }

    /// The OS menu took Cmd+Z and the like from the text box that has the keyboard:
    /// the box gets the same input back, as egui would have made it.
    fn forward_to_text(&mut self, ctx: &egui::Context, action: Action) {
        let key = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let command = egui::Modifiers::COMMAND;
        match action {
            Action::Undo => self.forward.push(key(egui::Key::Z, command)),
            Action::Redo => self
                .forward
                .push(key(egui::Key::Z, command | egui::Modifiers::SHIFT)),
            Action::SelectAll => self.forward.push(key(egui::Key::A, command)),
            Action::Cut => self.forward.push(egui::Event::Cut),
            Action::Copy => self.forward.push(egui::Event::Copy),
            // egui-winit reads the clipboard and sends the text next frame.
            Action::Paste => ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste),
            _ => {}
        }
        ctx.request_repaint();
    }

    /// What the menu may do now.
    fn menu_state(&self, ctx: &egui::Context) -> menu::Enabled {
        // A text box has its own undo, which the menu key must reach.
        let typing = ctx.text_edit_focused();
        // A window that asks something holds the project's actions back (`apply`).
        let free = !self.modal();
        // Saving stays on while locked; editing does not.
        let editing = free && !self.account.locked();
        let picked = self.tool.picked_nodes().is_some();
        let drawing = matches!(self.tool.selected(), Some(Target::Region { .. }));
        menu::Enabled {
            theme: ctx.options(|o| o.theme_preference),
            save: free && (self.unsaved || self.source.path.is_none()),
            undo: typing || (editing && self.scene.can_undo()),
            redo: typing || (editing && self.scene.can_redo()),
            delete: editing && !typing && (picked || self.selected_opening().is_some()),
            group: editing && !typing && (picked || drawing),
            zoom_selection: free && self.has_selection(),
            parallel: self.orbit.parallel,
            face_style: self.face_style,
            color_by_tag: self.color_by_tag,
            section: self.scene.project().section().map(|s| s.active),
        }
    }

    /// A menu command on the section plane; nothing without one.
    fn change_section(&mut self, to: impl FnOnce(SectionPlane) -> Option<SectionPlane>) {
        let Some(section) = self.scene.project().section() else {
            return;
        };
        if let Err(e) = self.scene.set_section(to(section)) {
            self.error = Some(e.to_string());
            return;
        }
        // The tool shows the plane as it last saw it.
        if self.tool.same_kind(&Tool::section(0.0)) {
            self.switch_tool(Tool::section);
        }
        self.unsaved = true;
        self.autosave_stale = true;
    }

    /// The project's file name, or "new project".
    fn project_name(&self) -> std::borrow::Cow<'_, str> {
        self.source
            .path
            .as_deref()
            .and_then(Path::file_name)
            .map_or(t("toolbar.new_project").into(), |n| n.to_string_lossy())
    }

    /// The window title: the project, and a dot while it has unsaved changes.
    fn window_title(&self) -> String {
        let dot = if self.unsaved { " \u{2022}" } else { "" };
        format!("{}{dot} \u{2014} WangunGIS", self.project_name())
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        let mut open = self.about_open;
        egui::Window::new(t("menu.about"))
            // Fixed: the title changes with the language, and so would the id.
            .id(egui::Id::NULL.with("about_window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.heading("WangunGIS");
                ui.label(tf("about.version", &[&env!("CARGO_PKG_VERSION")]));
                ui.label(t("about.license"));
            });
        self.about_open = open;
    }

    fn undo(&mut self) {
        let had = self.scene.can_undo();
        self.history(|s| s.undo());
        if !had {
            return;
        }
        let Some(o) = self.import_crs else { return };
        if self.scene.can_undo() {
            return;
        }
        match self.scene.project().origin {
            // Clouds and layers were converted to it since: it stays.
            Some(now) if now == o => {
                if self.no_other_data() && self.scene.set_origin(None).is_ok() {
                    self.drop_roof_fit();
                }
            }
            // Something else was undone here: the import is out of the history.
            _ => self.import_crs = None,
        }
    }

    fn redo(&mut self) {
        // An import waits for its CRS: the undone one would bring another.
        if (self.crs_dialog.as_ref()).is_some_and(|d| d.pending.is_some()) {
            return;
        }
        let undone = self.import_undone();
        self.history(|s| s.redo());
        if undone && self.scene.can_undo() {
            // Checked when it was set the first time.
            if let Err(e) = self.scene.set_origin(self.import_crs) {
                self.error = Some(tf("error.origin_failed", &[&e]));
            }
        }
    }

    /// Nothing but the drawing holds coordinates of the project's CRS.
    fn no_other_data(&self) -> bool {
        self.scene.clouds.is_empty()
            && self.clouds_missing.is_empty()
            && self.layers.is_empty()
            && self.cloud_import.is_none()
            && self.cloud_queue.is_empty()
    }

    /// The first import is undone, its CRS with it, and nothing was done since: the
    /// project is as empty as a new one, but redo can bring the import back.
    fn import_undone(&self) -> bool {
        self.import_crs.is_some()
            && self.scene.project().origin.is_none()
            && !self.scene.can_undo()
            && self.scene.can_redo()
    }

    /// Before the project takes another CRS than an undone import's: redo would bring
    /// the import back at the wrong place, so its history goes.
    fn forget_undone_import(&mut self) {
        if self.import_undone() {
            let queue = std::mem::take(&mut self.cloud_queue);
            self.adopt(empty_scene());
            self.cloud_queue = queue;
            self.unsaved = true;
        }
        self.import_crs = None;
    }

    fn history(
        &mut self,
        step: fn(&mut Scene) -> Result<Option<TileKey>, wangungis_tools::EditError>,
    ) {
        self.cancel_gesture();
        match step(&mut self.scene) {
            Ok(_) => self.error = None,
            Err(e) => self.error = Some(e.to_string()),
        }
        // Ids held by a gesture may be stale now.
        self.tool.reset();
        self.typed.clear();
        self.last_pointer = None;
        self.sync_edits();
    }

    fn tile_count(&self) -> usize {
        self.scene.project().occupied().count()
    }

    fn bounds(&self) -> Option<([f64; 3], [f64; 3])> {
        let placed: Vec<PlacedBounds> = self
            .stats
            .iter()
            .map(|(k, s)| (k.center(), s.bounds))
            .collect();
        let layers = self.layers.iter().filter(|l| l.visible);
        union_bounds(&placed)
            .into_iter()
            .chain(self.scene.clouds.bounds())
            .chain(layers.filter_map(|l| l.data.as_ref()?.mesh.bounds()))
            .reduce(|a, b| {
                (
                    std::array::from_fn(|k| a.0[k].min(b.0[k])),
                    std::array::from_fn(|k| a.1[k].max(b.1[k])),
                )
            })
    }

    /// Whether Select holds something. Asked every frame, so it measures nothing.
    fn has_selection(&self) -> bool {
        self.tool.picked_nodes().is_some()
            || self.tool.selected().is_some()
            || self.selected_opening().is_some()
    }

    /// The box around what is picked, hidden or not: whole things, else the face,
    /// region, window or door. Project-local.
    fn selection_bounds(&self) -> Option<([f64; 3], [f64; 3])> {
        let mut found: Option<([f64; 3], [f64; 3])> = None;
        let mut add = |p: Point3| {
            let p = [p.x, p.y, p.z];
            let (lo, hi) = found.get_or_insert((p, p));
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        };
        if let Some((tile, nodes)) = self.tool.picked_nodes() {
            // Not the outline the view draws: that one stops at a few thousand lines.
            let doc = self.scene.project().tiles.get(&tile)?;
            let c = tile.center();
            let mut object = |o, pose: Option<&kernel::Transform>| {
                let Some(object) = doc.object(o) else { return };
                for edge in object.edges().keys() {
                    let Some((a, b)) = object.edge_endpoints(edge) else {
                        continue;
                    };
                    for p in [a, b] {
                        let p = pose.map_or(p, |t| t.apply_point(p));
                        add(Point3::new(p.x + c[0], p.y + c[1], p.z + c[2]));
                    }
                }
            };
            for node in nodes {
                for o in doc.leaf_objects_under(node) {
                    object(o, None);
                }
                for i in doc.leaf_instances_under(node) {
                    let (Some(def), Some(pose)) = (doc.instance_def(i), doc.instance_pose(i))
                    else {
                        continue;
                    };
                    for (member, local) in doc.expanded_def_placements(def) {
                        object(member, Some(&local.then(&pose)));
                    }
                }
            }
        } else if self.has_selection() {
            // Select draws the outline of just what it holds.
            for &(a, b) in &self.tool.preview().lines {
                add(a);
                add(b);
            }
        }
        found
    }

    /// Frames what is picked, seen from the same side. Nothing picked: nothing.
    fn zoom_selection(&mut self) {
        let (Some((lo, hi)), Some(view)) = (self.selection_bounds(), &self.view) else {
            return;
        };
        let aspect = view.size[0] as f32 / view.size[1] as f32;
        self.orbit.fit(lo, hi, aspect);
        self.camera_moved();
    }

    /// Keys and typed text, unless a text box has them.
    fn handle_keys(&mut self, ctx: &egui::Context) {
        // A bare tap of Ctrl flips copying, like the C key; Ctrl+Z or Ctrl+S do not.
        // Tools without copying ignore it. Tracked even while a text box has the
        // keyboard, so a chord there does not look like a tap afterwards.
        let (ctrl, chord) = ctx.input(|i| {
            let pressed = i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key { pressed: true, .. }
                        | egui::Event::PointerButton { pressed: true, .. }
                        | egui::Event::Copy
                        | egui::Event::Cut
                        | egui::Event::Paste(_)
                )
            });
            (i.modifiers.ctrl, pressed)
        });
        // Held last frame counts: Ctrl can go up in the frame the key goes down.
        self.ctrl_chord |= (ctrl || self.ctrl_held) && chord;
        let tapped = self.ctrl_held && !ctrl && !self.ctrl_chord;
        if !ctrl {
            self.ctrl_chord = false;
        }
        self.ctrl_held = ctrl;
        // Only a text box keeps the keyboard, and it has no use for this one.
        // Locked, the keys are for the lock window; only the shortcuts of `apply` go on.
        if ctx.text_edit_focused() || self.account.locked() {
            // A native menu has the Cmd/Ctrl shortcuts: the OS never sends them
            // here. Without one, all but the text box's own (Undo, Cut...) work.
            if !self.bar.native() {
                let keys: Vec<_> = ctx.input(|i| {
                    i.events
                        .iter()
                        .filter_map(|e| match e {
                            egui::Event::Key {
                                key,
                                pressed: true,
                                repeat: false,
                                modifiers,
                                ..
                            } => Some((*key, *modifiers)),
                            _ => None,
                        })
                        .collect()
                });
                for (key, m) in keys {
                    if let Some(action) = self.shortcut_action(key, m)
                        && !action.is_text_edit()
                    {
                        ctx.input_mut(|i| i.consume_key(m, key));
                        self.apply(ctx, action);
                    }
                }
            }
            return;
        }
        // Tab must not park focus. On a button, keys stop reaching the tools and
        // Enter presses it.
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
            m.move_focus(egui::FocusDirection::None);
        });
        if tapped {
            self.feed(Input::ToggleCopy);
        }
        for ev in ctx.input(|i| i.events.clone()) {
            match ev {
                egui::Event::Text(text) => {
                    for ch in text.chars() {
                        // A lone x starts an array only when there is a copy to
                        // repeat; otherwise it is the Mirror key.
                        let mirror = self.typed.is_empty()
                            && matches!(ch, 'x' | 'X')
                            && !self.tool.takes_array();
                        if typed_accepts(&self.typed, ch) && !mirror {
                            self.typed.push(ch);
                        }
                    }
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } => self.handle_key(ctx, key, modifiers, repeat),
                _ => {}
            }
        }
    }

    /// The menu action of a Cmd/Ctrl chord. Ctrl+Alt+key is not one.
    fn shortcut_action(&self, key: egui::Key, m: egui::Modifiers) -> Option<Action> {
        (m.command && !m.alt)
            .then(|| {
                self.shortcuts.action(Chord {
                    command: true,
                    shift: m.shift,
                    key,
                })
            })
            .flatten()
    }

    fn handle_key(
        &mut self,
        ctx: &egui::Context,
        key: egui::Key,
        m: egui::Modifiers,
        repeat: bool,
    ) {
        use egui::Key as K;
        // Holding a key may repeat undo and backspace, nothing that ends a gesture.
        if repeat && !(key == K::Backspace || (key == K::Z && m.command)) {
            return;
        }
        if m.command {
            // With a native menu, the OS hands these keys to the menu, which runs
            // the same action: running them here too would do it twice.
            if !self.bar.native()
                && let Some(action) = self.shortcut_action(key, m)
            {
                self.apply(ctx, action);
            }
            return;
        }
        match key {
            K::Enter if !self.typed.is_empty() => {
                let text = std::mem::take(&mut self.typed);
                self.error = None;
                self.feed(Input::Typed(text));
            }
            K::Enter if self.tool.takes_enter() => {
                self.error = None;
                self.feed(Input::Typed(String::new()));
            }
            K::Backspace if !self.typed.is_empty() => {
                self.typed.pop();
            }
            K::Delete | K::Backspace => self.delete_picked(),
            // Esc during a box drops the box and nothing else.
            K::Escape if self.boxing.take().is_some() => {}
            K::Escape => {
                // Nothing left for Esc to cancel: it leaves the open group.
                let idle = self.typed.is_empty()
                    && !self.tool.busy()
                    && self.tool.picked_nodes().is_none();
                self.typed.clear();
                self.error = None;
                self.feed(Input::Cancel);
                if idle && self.scene.session().is_some() {
                    self.leave_session();
                }
            }
            K::ArrowRight => self.feed(Input::LockAxis(Axis::X)),
            K::ArrowLeft => self.feed(Input::LockAxis(Axis::Y)),
            K::ArrowUp => self.feed(Input::LockAxis(Axis::Z)),
            K::ArrowDown => self.feed(Input::LockNormal),
            // The Roof tool reads these letters as the roof kind.
            K::F | K::S | K::G | K::H | K::M
                if self.typed.is_empty() && self.tool.roof_kind().is_some() =>
            {
                let kind = match key {
                    K::F => "f",
                    K::S => "s",
                    K::G => "g",
                    K::M => "m",
                    _ => "h",
                };
                self.feed(Input::Typed(kind.into()));
            }
            // The Boolean tool reads these letters as the operation.
            K::U | K::S | K::I if self.typed.is_empty() && self.tool.boolean_op().is_some() => {
                let op = match key {
                    K::U => "u",
                    K::S => "s",
                    _ => "i",
                };
                self.feed(Input::Typed(op.into()));
            }
            // C copies in the tools that can, whatever C is the shortcut of.
            K::C if self.typed.is_empty() && self.tool.can_copy() => self.feed(Input::ToggleCopy),
            // After a copy, x starts a count: the text event follows this one.
            K::X if self.typed.is_empty() && self.tool.takes_array() => {}
            // Letters that are units only count as shortcuts with nothing typed.
            // Alt or Ctrl with a key is the system's, or nobody's.
            _ if self.typed.is_empty() && !m.alt && !m.ctrl => {
                if let Some(action) = self.shortcuts.letter(key, m.shift_only()) {
                    self.apply(ctx, action);
                }
            }
            _ => {}
        }
    }

    fn drop_pull(&mut self) {
        self.pull = None;
        self.renderer.clear_preview();
    }

    /// Shows what the Push/Pull under way would make, as a solid: once a frame at
    /// most, and only when the pull changed. Where it cannot, the overlay's lines
    /// are all there is.
    fn refresh_pull(&mut self) {
        let Some(pull) = self.tool.pull() else {
            self.drop_pull();
            return;
        };
        if self.pull.as_ref().is_some_and(|(_, last)| *last == pull) {
            return;
        }
        // One copy of the tile for as long as the same things are held.
        let held = self.pull.take();
        let preview = match held.filter(|(_, last)| last.targets == pull.targets) {
            Some((preview, _)) => Some(preview),
            None => pull
                .targets
                .first()
                .and_then(|t| PullPreview::new(&self.scene, t.tile())),
        };
        let Some(mut preview) = preview else {
            self.renderer.clear_preview();
            return;
        };
        let origin = preview.tile().center();
        let (rs, renderer) = (&self.rs, &mut self.renderer);
        let shown = preview.run(&pull, |doc, changed| {
            let (objects, sketches) = (&changed.objects, &changed.sketches);
            let colors = self.color_by_tag.then_some(&self.tag_colors);
            let mesh = TileMesh::from_parts_by_tag(doc, objects, sketches, colors).ok()?;
            renderer.set_preview(&rs.device, &rs.queue, origin, &mesh, objects, sketches);
            Some(())
        });
        if shown.flatten().is_none() {
            self.renderer.clear_preview();
        }
        self.pull = Some((preview, pull));
    }

    /// Pushes the tool's preview and the snap marker to the renderer, when
    /// they changed.
    fn refresh_overlay(&mut self, viewport_h: f32) {
        let preview = self.tool.preview();
        if self.overlay_shown.as_ref() == Some(preview) {
            return;
        }
        let p3 = |p: Point3| [p.x, p.y, p.z];
        let colors = theme::of(self.theme);
        let mut groups = axes_overlay(colors);
        groups.push(OverlayLines {
            color: colors.guide,
            lines: self
                .scene
                .guide_lines()
                .iter()
                .map(|(a, b)| (p3(*a), p3(*b)))
                .collect(),
        });
        let inferred = preview
            .snap
            .is_some_and(|h| matches!(h.snap.kind, SnapKind::Parallel | SnapKind::Perpendicular));
        groups.push(OverlayLines {
            color: if self.tool.same_kind(&Tool::section(0.0)) {
                colors.section
            } else if inferred {
                colors.guide
            } else {
                colors.preview
            },
            lines: preview
                .lines
                .iter()
                .map(|(a, b)| (p3(*a), p3(*b)))
                .collect(),
        });
        groups.push(OverlayLines {
            color: colors.preview,
            lines: self.roof_ghost(),
        });
        // No fill without faces: the cut shows as its outline.
        if self.face_style == FaceStyle::Wireframe {
            groups.push(OverlayLines {
                color: colors.guide,
                lines: self
                    .scene
                    .cut_outline()
                    .iter()
                    .map(|(a, b)| (p3(*a), p3(*b)))
                    .collect(),
            });
        }
        if let Some(hit) = preview.snap {
            let at = p3(hit.snap.position);
            let eye = self.orbit.eye();
            let d = (0..3).map(|k| (at[k] - eye[k]).powi(2)).sum::<f64>().sqrt();
            let r = MARKER * self.orbit.m_per_unit(d, viewport_h);
            groups.push(OverlayLines {
                color: snap_color(colors, hit.snap.kind),
                lines: (0..3)
                    .map(|k| {
                        let (mut a, mut b) = (at, at);
                        a[k] -= r;
                        b[k] += r;
                        (a, b)
                    })
                    .collect(),
            });
        }
        self.renderer.set_overlay(&self.rs.device, &groups);
        self.overlay_shown = Some(preview.clone());
    }

    /// (Re)creates the offscreen target when the panel size changes.
    fn ensure_view(&mut self, size: [u32; 2]) {
        if self.view.as_ref().is_some_and(|v| v.size == size) {
            return;
        }
        let device = &self.rs.device;
        let tex = |format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("viewport"),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let color = tex(
            COLOR_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let depth = tex(
            self.renderer.depth_format(),
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        )
        .create_view(&Default::default());
        let cv = color.create_view(&Default::default());
        let mut egui_renderer = self.rs.renderer.write();
        let id = match &self.view {
            Some(v) => {
                egui_renderer.update_egui_texture_from_wgpu_texture(
                    device,
                    &cv,
                    wgpu::FilterMode::Linear,
                    v.id,
                );
                v.id
            }
            None => egui_renderer.register_native_texture(device, &cv, wgpu::FilterMode::Linear),
        };
        self.view = Some(Viewport {
            size,
            color,
            depth,
            id,
        });
    }

    fn render(&mut self) {
        let Some(size) = self.view.as_ref().map(|v| v.size) else {
            return;
        };
        // The far plane stays behind the whole model, whatever the camera is close to.
        if let Some((lo, hi)) = self.bounds() {
            self.orbit.cover(lo, hi);
        }
        let cam = self.orbit.camera(size[0] as f32 / size[1] as f32);
        let section = self.scene.project().section();
        self.renderer.set_section(section);
        // The outline in the overlay follows the plane.
        if section != self.section_shown {
            self.section_shown = section;
            self.overlay_shown = None;
        }
        if section.is_some_and(|s| s.active) && !self.renderer.can_fill() && !self.no_fill_told {
            self.no_fill_told = true;
            self.notice = Some(t("status.no_section_fill").into());
        }
        self.update_clouds(&cam, size);
        let Some(v) = &self.view else { return };
        self.renderer.prepare(&self.rs.queue, &cam);
        let cv = v.color.create_view(&Default::default());
        let mut enc = self.rs.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("viewport"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &cv,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(self.renderer.clear_color()),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(self.renderer.depth_attachment(&v.depth)),
                ..Default::default()
            });
            self.renderer.draw(&mut pass);
        }
        self.rs.queue.submit([enc.finish()]);
    }
}

fn empty_scene() -> Scene {
    Scene::new(Project::new(None).expect("an empty project without origin is always valid"))
}

/// How snapping and picking treat faces drawn in `style`.
fn face_policy(style: FaceStyle) -> FacePolicy {
    match style {
        FaceStyle::Shaded | FaceStyle::Textured => FacePolicy::Opaque,
        FaceStyle::XRay => FacePolicy::SeeThrough,
        FaceStyle::Wireframe => FacePolicy::Absent,
    }
}

/// The project axes, so an empty view still has a reference.
fn axes_overlay(colors: &theme::Colors) -> Vec<OverlayLines> {
    (0..3)
        .map(|k| {
            let (mut a, mut b) = ([0.0; 3], [0.0; 3]);
            a[k] = -AXIS_LEN;
            b[k] = AXIS_LEN;
            OverlayLines {
                color: colors.axes[k],
                lines: vec![(a, b)],
            }
        })
        .collect()
}

fn snap_color(colors: &theme::Colors, kind: SnapKind) -> [f32; 3] {
    match kind {
        SnapKind::Endpoint | SnapKind::Center | SnapKind::Quadrant => colors.snap_end,
        SnapKind::Midpoint | SnapKind::Tangent => colors.snap_mid,
        SnapKind::Intersection | SnapKind::OnIntersectionLine => colors.snap_cross,
        SnapKind::OnEdge => colors.snap_edge,
        SnapKind::OnFace => colors.snap_face,
        SnapKind::OnAxis => colors.snap_axis,
        SnapKind::OnGuide | SnapKind::Parallel | SnapKind::Perpendicular => colors.guide,
    }
}

/// What the snap is, by the pointer, kept inside the view.
fn paint_tip(ui: &egui::Ui, view: egui::Rect, at: egui::Pos2, text: &str) {
    let painter = ui.painter_at(view);
    let white = egui::Color32::WHITE;
    let text = painter.layout_no_wrap(text.into(), egui::FontId::proportional(12.0), white);
    let margin = 4.0;
    let size = text.size();
    let pos = egui::pos2(
        (at.x + 14.0).min(view.right() - size.x - margin),
        (at.y + 16.0).min(view.bottom() - size.y - margin),
    );
    let back = egui::Rect::from_min_size(pos, size).expand(3.0);
    painter.rect_filled(back, 3.0, egui::Color32::from_black_alpha(190));
    painter.galley(pos, text, white);
}

/// Whether the pointer went further than egui lets a click wander. A slow click
/// is a drag to egui, and its jitter must not make a box.
fn dragged_far(ctx: &egui::Context, from: egui::Pos2, to: egui::Pos2) -> bool {
    from.distance(to) > ctx.options(|o| o.input_options.max_click_dist)
}

/// The box being dragged: solid from left to right (only what is inside), dashed
/// from right to left (also what it touches).
fn box_shapes(from: egui::Pos2, to: egui::Pos2, color: egui::Color32) -> Vec<egui::Shape> {
    let r = egui::Rect::from_two_pos(from, to);
    let stroke = egui::Stroke::new(1.5, color);
    let path = [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
        r.left_top(),
    ];
    if to.x < from.x {
        egui::Shape::dashed_line(&path, stroke, 6.0, 4.0)
    } else {
        vec![egui::Shape::line(path.to_vec(), stroke)]
    }
}

/// What a snap is called on screen. A point of a cloud is not a model's corner.
fn hit_label(hit: &wangungis_tools::Hit) -> &'static str {
    if hit.cloud.is_some() {
        t("snap.cloud_point")
    } else {
        snap_label(hit.snap.kind)
    }
}

fn snap_label(kind: SnapKind) -> &'static str {
    match kind {
        SnapKind::Endpoint => t("snap.endpoint"),
        SnapKind::Midpoint => t("snap.midpoint"),
        SnapKind::Center => t("snap.center"),
        SnapKind::Quadrant => t("snap.quadrant"),
        SnapKind::Intersection => t("snap.intersection"),
        SnapKind::OnIntersectionLine => t("snap.on_intersection_line"),
        SnapKind::Tangent => t("snap.tangent"),
        SnapKind::OnGuide => t("snap.on_guide"),
        SnapKind::OnEdge => t("snap.on_edge"),
        SnapKind::OnFace => t("snap.on_face"),
        SnapKind::OnAxis => t("snap.on_axis"),
        SnapKind::Parallel => t("snap.parallel"),
        SnapKind::Perpendicular => t("snap.perpendicular"),
    }
}

/// Whether `ch` extends the value being typed. Digits, punctuation and array
/// marks always start a value; unit letters only continue one, since alone they
/// mean tools.
fn typed_accepts(typed: &str, ch: char) -> bool {
    match ch {
        '0'..='9' | '.' | ',' | ';' | '-' | '+' | 'x' | 'X' | '*' | '/' => true,
        'm' | 'M' | 'c' | 'C' | 'f' | 'F' | 't' | 'T' | 's' | 'S' | 'd' | 'D' | '°' | ':' | ' ' => {
            !typed.is_empty()
        }
        _ => false,
    }
}

/// Where a save aimed at `chosen` goes. A single-tile project is a plain `.hew`,
/// anything else a `.wangun`. The opened file is overwritten only when it already
/// holds that kind, so a `.hew` that was split or grew tiles is never replaced by
/// a container.
fn save_target(source: &Source, chosen: &Path, single: bool) -> PathBuf {
    let same_kind = source.path.as_deref() == Some(chosen) && source.container != single;
    if same_kind {
        chosen.to_owned()
    } else if single {
        chosen.with_extension("hew")
    } else {
        wangun_path(chosen)
    }
}

/// A file window the user can open.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Dialog {
    Open,
    SaveAs,
    /// Writes the model; the extension, without its first dot, as in [`EXPORTS`].
    Export(&'static str),
    /// Picks an empty folder for a 3D Tiles tileset.
    Export3dTiles,
    ImportCloud,
    ImportFootprints,
    ImportDem,
    /// A DSM to fit a roof to.
    RoofDsm,
    /// An image for the Paint Bucket.
    ImportTexture,
    /// Saves the account data the server sent (Help > Account).
    AccountData,
}

/// The ASPRS name of a LAS class (LAS 1.4). Literal keys, so that unused ones show.
fn class_name(class: u8) -> String {
    let key = match class {
        0 => t("cloud.class.never"),
        1 => t("cloud.class.unclassified"),
        2 => t("cloud.class.ground"),
        3 => t("cloud.class.low_veg"),
        4 => t("cloud.class.med_veg"),
        5 => t("cloud.class.high_veg"),
        6 => t("cloud.class.building"),
        7 => t("cloud.class.low_point"),
        9 => t("cloud.class.water"),
        10 => t("cloud.class.rail"),
        11 => t("cloud.class.road"),
        13 => t("cloud.class.wire_guard"),
        14 => t("cloud.class.wire_conductor"),
        15 => t("cloud.class.tower"),
        16 => t("cloud.class.insulator"),
        17 => t("cloud.class.bridge"),
        18 => t("cloud.class.high_noise"),
        n => return tf("cloud.class_n", &[&n]),
    };
    key.to_owned()
}

/// A LAS waiting to be imported.
struct QueuedCloud {
    source: PathBuf,
    visible: bool,
    /// The project's companion file names it, so it changes nothing to save.
    restoring: bool,
    point_size: f32,
    offset: [f64; 3],
    /// LAS classes the project had hidden.
    hidden_classes: Vec<u8>,
    color_mode: ColorMode,
}

/// What to do with a LAS whose header has been read.
enum Fit {
    Import,
    /// The project has no CRS yet: the dialog sets it first.
    Ask,
    Refuse(String),
}

/// What `place_cloud` tells the user about how a cloud came in.
struct ImportNotes {
    no_crs: bool,
    /// Already worded: from which CRS to which.
    reprojected: Option<String>,
}

/// "EPSG:n", or the name of a CRS that has no code.
fn crs_label(crs: &Crs) -> String {
    crs.epsg()
        .map_or_else(|| crs.name().to_owned(), |e| format!("EPSG:{e}"))
}

/// A LAS on its way to becoming a cache.
struct CloudImport {
    queued: QueuedCloud,
    no_crs: bool,
    reprojected: Option<String>,
    progress: Arc<Progress>,
    done: Receiver<Result<CloudFile, ImportError>>,
}

/// The cache of `source` in `dir` with its points in the CRS `target_epsg`, built first
/// when there is none that opens.
fn open_or_import_cloud(
    source: &Path,
    dir: &Path,
    target_epsg: Option<u32>,
    progress: &Progress,
) -> Result<CloudFile, ImportError> {
    let target = target_epsg
        .map(|e| Crs::from_epsg(e).map_err(|e| ImportError::Reproject(e.to_string())))
        .transpose()?;
    let cache =
        wangungis_pointcloud::cache_path(source, dir, target_epsg).map_err(ImportError::Io)?;
    if let Ok(file) = CloudFile::open(&cache) {
        // Mark it as used now, so pruning drops the caches nobody opens. Best effort.
        if let Ok(f) = std::fs::File::options().write(true).open(&cache) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
        return Ok(file);
    }
    wangungis_pointcloud::import_las(source, &cache, target.as_ref(), progress)?;
    CloudFile::open(&cache)
}

impl Dialog {
    /// Blocks on the OS window. `current`: the open project's file, to start beside
    /// it. `single`: a project of one tile, which every format can hold.
    #[cfg(not(test))]
    fn window(self, current: Option<&Path>, single: bool) -> Option<PathBuf> {
        let mut window = rfd::FileDialog::new();
        if let Some(dir) = current.and_then(Path::parent) {
            window = window.set_directory(dir);
        }
        let stem = current
            .and_then(Path::file_stem)
            .map_or(t("dialog.default_name").into(), |n| n.to_string_lossy());
        match self {
            Dialog::Open => window
                .set_title(t("dialog.open_title"))
                .add_filter(t("format.filter_project"), &["hew", "wangun"])
                .pick_file(),
            Dialog::SaveAs if single => window
                .set_title(t("dialog.save_title"))
                .set_file_name(format!("{stem}.hew"))
                .add_filter(t("format.filter_single"), &["hew"])
                .save_file(),
            Dialog::SaveAs => window
                .set_title(t("dialog.save_title"))
                .set_file_name(format!("{stem}.wangun"))
                .add_filter(t("format.filter_multi"), &["wangun"])
                .save_file(),
            Dialog::Export(ext) => {
                let name = EXPORTS.iter().find(|e| e.1 == self).map_or(ext, |e| e.0);
                window
                    .set_title(t("dialog.export_title"))
                    .set_file_name(format!("{stem}.{ext}"))
                    .add_filter(name, &[ext.rsplit('.').next().unwrap_or(ext)])
                    .save_file()
            }
            Dialog::Export3dTiles => window
                .set_title(t("dialog.export_3dtiles_title"))
                .pick_folder(),
            Dialog::ImportCloud => window
                .set_title(t("dialog.import_title"))
                .add_filter(t("format.filter_las"), &["las", "laz", "LAS", "LAZ"])
                .pick_file(),
            Dialog::ImportFootprints => window
                .set_title(t("dialog.footprint_title"))
                .add_filter(
                    "GeoJSON (.geojson, .json)",
                    &["geojson", "json", "GEOJSON", "JSON"],
                )
                .add_filter("Shapefile (.shp)", &["shp", "SHP"])
                .add_filter("DXF (.dxf)", &["dxf", "DXF"])
                .pick_file(),
            Dialog::AccountData => window
                .set_title(t("account.export_title"))
                .set_file_name("wangungis-account.json")
                .add_filter("JSON (.json)", &["json"])
                .save_file(),
            Dialog::ImportDem => window
                .set_title(t("dialog.dem_title"))
                .add_filter("GeoTIFF (.tif, .tiff)", &["tif", "tiff", "TIF", "TIFF"])
                .pick_file(),
            Dialog::RoofDsm => window
                .set_title(t("dialog.dsm_title"))
                .add_filter("GeoTIFF (.tif, .tiff)", &["tif", "tiff", "TIF", "TIFF"])
                .pick_file(),
            Dialog::ImportTexture => window
                .set_title(t("dialog.texture_title"))
                .add_filter(
                    t("format.filter_image"),
                    &["png", "jpg", "jpeg", "PNG", "JPG", "JPEG"],
                )
                .pick_file(),
        }
    }
}

/// What File > Export offers: name, the file window it opens, description key. The macOS file
/// window shows no list of types, so the choice is made before it opens.
const EXPORTS: [(&str, Dialog, &str); 7] = [
    ("glTF (.glb)", Dialog::Export("glb"), "format.glb"),
    ("3D Tiles 1.1", Dialog::Export3dTiles, "format.3dtiles"),
    (
        "CityJSON (.city.json)",
        Dialog::Export("city.json"),
        "format.cityjson",
    ),
    ("CityGML 2.0 (.gml)", Dialog::Export("gml"), "format.gml"),
    ("Wavefront OBJ (.obj)", Dialog::Export("obj"), "format.obj"),
    ("3MF (.3mf)", Dialog::Export("3mf"), "format.3mf"),
    ("STL (.stl)", Dialog::Export("stl"), "format.stl"),
];

/// What the file windows can read and write, as the Format window shows it: action key, extension, description key.
const FILE_FORMATS: [(&str, &str, &str); 12] = [
    ("format.action_open_save", ".hew", "format.hew"),
    ("format.action_open_save", ".wangun", "format.wangun"),
    ("format.action_export", ".obj", "format.obj"),
    ("format.action_export", ".glb", "format.glb"),
    ("format.action_export", ".stl", "format.stl"),
    ("format.action_export", ".3mf", "format.3mf"),
    ("format.action_export", ".city.json", "format.cityjson"),
    ("format.action_export", ".gml", "format.gml"),
    ("format.action_export", "3D Tiles", "format.3dtiles"),
    ("format.action_import", ".las, .laz", "format.las"),
    (
        "format.action_import",
        ".geojson, .shp, .dxf",
        "format.footprint",
    ),
    ("format.action_import", ".tif, .tiff", "format.dem"),
];

/// Where a sidecar goes: `.prj` replaces the export's last extension (`house.obj` -> `house.prj`);
/// anything else is appended to the full name (`house.obj.origin.json`), so formats do not clash.
fn sidecar_path(target: &Path, suffix: &str) -> PathBuf {
    let base = if suffix == ".prj" {
        target.with_extension("")
    } else {
        target.to_path_buf()
    };
    let mut name = base.into_os_string();
    name.push(suffix);
    name.into()
}

/// Copies a project of the format v0.4 reads to `<name>.v0.4.bak` beside it, before
/// a save replaces it with one that v0.4 cannot open. Never over another file.
/// `None` when there is nothing to keep.
fn keep_old_format(target: &Path) -> std::io::Result<Option<PathBuf>> {
    // Read whole, so that a disk error stops the save instead of hiding the format.
    let old = match std::fs::read(target) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !Project::is_older_format(&old) {
        return Ok(None);
    }
    for n in 1.. {
        let mut name = target.as_os_str().to_owned();
        name.push(if n == 1 {
            ".v0.4.bak".to_owned()
        } else {
            format!(".v0.4-{n}.bak")
        });
        let kept = PathBuf::from(name);
        let mut copy = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&kept)
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let copied = std::io::Write::write_all(&mut copy, &old).and_then(|()| copy.sync_all());
        if let Err(e) = copied {
            let _ = std::fs::remove_file(&kept);
            return Err(e);
        }
        return Ok(Some(kept));
    }
    unreachable!("some number is free")
}

/// Writes through a temporary file, so a failed write cannot damage `target`.
fn write_atomic(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = target.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    // create_new: never clobber a file that happens to have this name.
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| {
            std::io::Write::write_all(&mut f, bytes)?;
            f.sync_all()
        });
    match written.and_then(|()| std::fs::rename(&tmp, target)) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Removes only our own partial file; a pre-existing one failed
            // create_new above and keeps its name.
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                let _ = std::fs::remove_file(&tmp);
            }
            Err(e)
        }
    }
}

/// `kota.hew` (any case) to `kota.wangun`; other names get `.wangun` appended.
fn wangun_path(source: &std::path::Path) -> std::path::PathBuf {
    let is_hew = source
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("hew"));
    let mut name = if is_hew {
        source.with_extension("").into_os_string()
    } else {
        source.as_os_str().to_owned()
    };
    name.push(".wangun");
    name.into()
}

/// The snap reach tracks the view: SNAP_REACH units at any window height, a
/// cone from the eye or in parallel a cylinder along the view.
fn aperture(orbit: &Orbit, viewport_h: f32) -> Aperture {
    if orbit.parallel {
        return Aperture {
            size: orbit.m_per_unit(0.0, viewport_h) * f64::from(SNAP_REACH),
            mode: ApertureMode::Cylinder,
        };
    }
    let t = (camera::FOVY as f64 / 2.0).tan();
    (2.0 * t * SNAP_REACH as f64 / viewport_h.max(1.0) as f64)
        .atan()
        .into()
}

/// Tile center plus that tile's own bounds (`TileMesh::bounds`).
/// Project-local bounds of all tiles: each tile's own bounds shifted by its
/// center. `None` when every tile is empty.
type PlacedBounds = ([f64; 3], Option<([f32; 3], [f32; 3])>);

fn union_bounds(tiles: &[PlacedBounds]) -> Option<([f64; 3], [f64; 3])> {
    tiles
        .iter()
        .filter_map(|(c, b)| {
            b.map(|(lo, hi)| {
                (
                    std::array::from_fn(|k| c[k] + f64::from(lo[k])),
                    std::array::from_fn(|k| c[k] + f64::from(hi[k])),
                )
            })
        })
        .reduce(|(alo, ahi): ([f64; 3], [f64; 3]), (blo, bhi)| {
            (
                std::array::from_fn(|k| alo[k].min(blo[k])),
                std::array::from_fn(|k| ahi[k].max(bhi[k])),
            )
        })
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if std::mem::take(&mut self.fonts_stale) {
            ui.ctx()
                .set_fonts(fonts::definitions(wangungis_i18n::current()));
        }
        let ctx = ui.ctx().clone();
        for action in self.bar.poll() {
            self.apply(&ctx, action);
        }
        self.shell(ui);
        // After the frame, so that what it changed (Undo became possible) shows now.
        let on = self.menu_state(&ctx);
        let capturing = self.capturing_shortcut();
        self.bar.sync(on, &self.shortcuts, capturing);
    }
}

/// The Tags panel's new-tag box. Fixed so that the tests can give it the keyboard.
fn tag_name_id() -> egui::Id {
    egui::Id::NULL.with("tag_name")
}

/// A square toolbar button drawn from `icons`. The tooltip and the accessible
/// label are `label`; a disabled button ignores clicks.
fn icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    selected: bool,
    enabled: bool,
) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, enabled, selected, label)
        });
        if ui.is_rect_visible(rect) {
            let v = ui.style().interact_selectable(&resp, selected);
            let painter = ui.painter();
            painter.rect(
                rect,
                v.corner_radius,
                v.weak_bg_fill,
                v.bg_stroke,
                egui::StrokeKind::Inside,
            );
            icons::paint(painter, rect.shrink(4.0), icon, v.fg_stroke.color);
        }
        resp.on_hover_text(label).on_disabled_hover_text(label)
    })
    .inner
}

impl App {
    /// One frame of the whole window. The smoke test drives this directly.
    fn shell(&mut self, ui: &mut egui::Ui) {
        let (now, close_asked) = ui.ctx().input(|i| (i.time, i.viewport().close_requested()));
        if close_asked && !self.closing {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.leave(Leaving::Close);
        }
        if self.closing {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let title = self.window_title();
        if title != self.title {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        let forward = std::mem::take(&mut self.forward);
        ui.ctx().input_mut(|i| i.events.extend(forward));
        self.run_autosave(now);
        if self.autosave_stale {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(AUTOSAVE_S));
        }
        // Before the windows: a row waiting for its key takes the keys first.
        self.capture_shortcut(ui.ctx());
        self.dialogs(ui.ctx());
        if self.modal() {
            // Keys and clicks answer the dialog, not the tool.
            ui.ctx().input_mut(|i| i.events.clear());
        }
        self.handle_keys(ui.ctx());
        if !self.bar.native() {
            let on = self.menu_state(ui.ctx());
            let picked = egui::Panel::top("menubar")
                .show(ui, |ui| {
                    egui::MenuBar::new()
                        .ui(ui, |ui| {
                            let picked = menu::show(ui, on, &self.shortcuts);
                            ui.label(format!(
                                "{}{}",
                                self.project_name(),
                                if self.unsaved { " *" } else { "" }
                            ));
                            picked
                        })
                        .inner
                })
                .inner;
            if let Some(action) = picked {
                self.apply(ui.ctx(), action);
            }
        }
        egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        if self.tool.same_kind(&Tool::paint(0.0)) {
            egui::Panel::top("paints").show(ui, |ui| self.paint_row(ui));
        }
        if self.placed().is_some() {
            egui::Panel::top("texture").show(ui, |ui| self.texture_row(ui));
        } else {
            self.texture.held = None;
        }
        self.part_rows(ui);
        self.roof_fit_row(ui);
        // An error can be longer than what the status bar has left, so it takes the
        // full width of the hint row, and wraps there.
        egui::Panel::bottom("hint").show(ui, |ui| match &self.error {
            Some(e) => ui.colored_label(theme::colors(ui).error, e),
            None => ui.label(self.tool.hint()),
        });
        // Coordinates are always metres, whatever unit lengths are shown in.
        let origin = self.scene.project().origin;
        if let Some(o) = origin
            && self.readout.as_ref().is_none_or(|r| r.epsg != o.epsg)
        {
            self.readout = Some(crs::Readout::new(o.epsg));
        }
        let coord = self.tool.preview().snap.map(|hit| {
            let p = hit.snap.position;
            crs::label([p.x, p.y, p.z], origin.as_ref(), self.readout.as_ref())
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(t("status.value"));
                ui.monospace(if self.typed.is_empty() {
                    "-"
                } else {
                    &self.typed
                });
                let mut unit = self.unit;
                egui::ComboBox::from_id_salt("unit")
                    .selected_text(unit.label())
                    .width(48.0)
                    .show_ui(ui, |ui| {
                        for u in Unit::ALL {
                            ui.selectable_value(&mut unit, u, u.label());
                        }
                    });
                if unit != self.unit {
                    self.set_unit(unit);
                }
                ui.separator();
                if let Some(m) = self.tool.measure() {
                    ui.label(tf("status.distance", &[&self.unit.format(m)]));
                    ui.separator();
                }
                if let Some(a) = self.tool.angle() {
                    ui.label(tf("status.angle", &[&format!("{a:.2}")]));
                    ui.separator();
                }
                if self.tool.copying() {
                    ui.colored_label(theme::colors(ui).warn, t("status.copying"));
                    ui.separator();
                }
                if let Some(open) = self.session_label() {
                    ui.colored_label(theme::colors(ui).info, open);
                    ui.separator();
                }
                if self.tool.keeping() {
                    ui.colored_label(theme::colors(ui).warn, t("status.new_solid"));
                    ui.separator();
                }
                if let Some(hit) = self.tool.preview().snap {
                    ui.label(hit_label(&hit));
                    ui.separator();
                }
                if let Some(coord) = &coord {
                    ui.label(coord);
                    ui.separator();
                }
                if let account::Gate::Warn(days) = self.account.gate() {
                    ui.colored_label(
                        theme::colors(ui).warn,
                        tf("account.expiry_warning", &[&days]),
                    );
                    ui.separator();
                }
                if let Some(n) = &self.notice {
                    ui.label(n);
                    ui.separator();
                }
                ui.label(tf(
                    "status.stats",
                    &[
                        &self.tile_count(),
                        &self.stats.values().map(|s| s.objects).sum::<usize>(),
                        &self.stats.values().map(|s| s.triangles).sum::<usize>(),
                    ],
                ));
                ui.separator();
                match (origin, &self.readout) {
                    (Some(o), Some(r)) => ui
                        .label(tf("status.crs", &[&o.epsg]))
                        .on_hover_text(&r.name),
                    _ => ui.label(t("status.no_origin")),
                };
                if self.split_on_open {
                    ui.separator();
                    ui.colored_label(
                        theme::colors(ui).warn,
                        tf("status.split", &[&self.tile_count()]),
                    );
                }
                if self.unsaved {
                    ui.separator();
                    ui.colored_label(theme::colors(ui).warn, t("status.unsaved"));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let dt = ui.input(|i| i.stable_dt);
                    ui.label(format!("{:.1} ms/frame", dt * 1000.0));
                });
            });
        });
        egui::Panel::right("tags")
            .default_size(250.0)
            .resizable(true)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    self.cloud_panel(ui);
                    self.layer_panel(ui);
                    self.outline_panel(ui);
                    self.tags_panel(ui);
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let size = ui.available_size();
                let ppp = ui.ctx().pixels_per_point();
                self.ppp = ppp;
                let max = self.rs.device.limits().max_texture_dimension_2d as f32;
                let px = [size.x, size.y].map(|v| (v * ppp).round().clamp(1.0, max) as u32);
                if self.view.as_ref().is_some_and(|v| v.size != px) {
                    self.camera_moved();
                }
                self.ensure_view(px);
                if std::mem::take(&mut self.fit_pending)
                    && let Some((lo, hi)) = self.bounds()
                {
                    self.orbit.fit(lo, hi, px[0] as f32 / px[1] as f32);
                    self.camera_moved();
                }
                let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                #[cfg(test)]
                {
                    self.view_rect = rect;
                }
                if self.modal() || self.account.locked() {
                    self.boxing = None;
                } else {
                    self.navigate(ui, &resp, size);
                    // The panels above were drawn before this input: show it now.
                    if self.pointer_input(&resp, rect, size) {
                        ui.ctx().request_repaint();
                    }
                }
                // Following the system, the theme changes with no action of ours.
                let theme = ui.ctx().theme();
                if theme != self.theme {
                    self.theme = theme;
                    self.renderer.set_colors(theme::of(theme).view);
                    self.overlay_shown = None;
                }
                self.refresh_overlay(size.y);
                self.refresh_pull();
                self.render();
                if self.scene.clouds.busy() || self.layers.iter().any(|l| l.loading()) {
                    ui.ctx().request_repaint();
                }
                if let Some(v) = &self.view {
                    egui::Image::new((v.id, size)).paint_at(ui, rect);
                }
                if let (Some(from), Some(to)) = (self.boxing, ui.input(|i| i.pointer.latest_pos()))
                    && dragged_far(ui.ctx(), from, to)
                {
                    let color = theme::colors(ui).select_box;
                    ui.painter_at(rect).extend(box_shapes(from, to, color));
                }
                // Left over from before a view drag, it would follow the pointer.
                if !self.view_drag(&resp)
                    && let (Some(hit), Some(at)) = (self.tool.preview().snap, resp.hover_pos())
                {
                    paint_tip(ui, rect, at, hit_label(&hit));
                }
            });
        #[cfg(not(test))]
        if let Some(dialog) = self.dialog.take() {
            self.run_dialog(dialog);
        }
    }

    /// The clouds in the project. Nothing shows until there is one.
    fn cloud_panel(&mut self, ui: &mut egui::Ui) {
        if self.scene.clouds.is_empty() && self.clouds_missing.is_empty() {
            return;
        }
        egui::CollapsingHeader::new(t("cloud.panel"))
            .default_open(true)
            .show(ui, |ui| {
                let rows: Vec<_> = self
                    .scene
                    .clouds
                    .clouds()
                    .iter()
                    .map(|c| {
                        (
                            c.id,
                            c.name(),
                            c.info.points,
                            c.visible,
                            c.point_size,
                            c.offset,
                            c.info.classes.clone(),
                            c.color_mode,
                        )
                    })
                    .collect();
                for (id, name, points, mut visible, mut size, offset, classes, mode) in rows {
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut visible, &name).changed() {
                            self.scene.clouds.set_visible(id, visible);
                            self.unsaved = true;
                        }
                        if ui
                            .small_button(t("cloud.remove"))
                            .on_hover_text(t("cloud.remove_tip"))
                            .clicked()
                        {
                            self.remove_cloud(id);
                        }
                    });
                    ui.weak(tf(
                        "cloud.points",
                        &[&if points < 1_000_000 {
                            format!("{:.2}", points as f64 / 1e6)
                        } else {
                            format!("{:.1}", points as f64 / 1e6)
                        }],
                    ));
                    if ui
                        .add(
                            egui::Slider::new(&mut size, MIN_POINT_SIZE..=MAX_POINT_SIZE)
                                .text(t("cloud.point_size")),
                        )
                        .changed()
                    {
                        self.scene.clouds.set_point_size(id, size);
                        self.unsaved = true;
                        self.autosave_stale = true;
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label(t("cloud.color"));
                        let modes = [
                            (t("cloud.color_file"), ColorMode::File),
                            (t("cloud.color_height"), ColorMode::Height),
                            (t("cloud.color_class"), ColorMode::Class),
                        ];
                        for (label, to) in modes {
                            if ui.selectable_label(mode == to, label).clicked() && mode != to {
                                self.scene.clouds.set_color_mode(id, to);
                                self.unsaved = true;
                                self.autosave_stale = true;
                            }
                        }
                    });
                    egui::CollapsingHeader::new(t("cloud.classes"))
                        .id_salt(("cloud_classes", id))
                        .default_open(false)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let all = [
                                    (t("cloud.classes_show"), true),
                                    (t("cloud.classes_hide"), false),
                                ];
                                for (label, show) in all {
                                    if ui.small_button(label).clicked() {
                                        for &class in classes.keys() {
                                            self.scene.clouds.set_class_visible(id, class, show);
                                        }
                                        self.unsaved = true;
                                        self.autosave_stale = true;
                                    }
                                }
                            });
                            for (&class, &count) in &classes {
                                let mut shown = self.scene.clouds.class_visible(id, class);
                                let label = tf("cloud.class_row", &[&class_name(class), &count]);
                                ui.horizontal(|ui| {
                                    // The colour the class has under `cloud.color_class`.
                                    let [r, g, b] = class_color(class);
                                    let (swatch, _) = ui.allocate_exact_size(
                                        egui::vec2(10.0, 10.0),
                                        egui::Sense::hover(),
                                    );
                                    let fill = egui::Color32::from_rgb(r, g, b);
                                    ui.painter().rect_filled(swatch, 2.0, fill);
                                    if ui.checkbox(&mut shown, label).changed() {
                                        self.scene.clouds.set_class_visible(id, class, shown);
                                        self.unsaved = true;
                                        self.autosave_stale = true;
                                    }
                                });
                            }
                        });
                    ui.horizontal(|ui| {
                        if ui
                            .small_button(t("cloud.move"))
                            .on_hover_text(t("cloud.move_tip"))
                            .clicked()
                        {
                            self.start_cloud_move(id);
                        }
                        if offset != [0.0; 3]
                            && ui
                                .small_button(t("cloud.reset"))
                                .on_hover_text(t("cloud.reset_tip"))
                                .clicked()
                        {
                            self.reset_cloud_offset(id);
                        }
                    });
                    if offset != [0.0; 3] {
                        ui.colored_label(
                            theme::colors(ui).warn,
                            tf(
                                "cloud.offset",
                                &[
                                    &format!("{:.3}", offset[0]),
                                    &format!("{:.3}", offset[1]),
                                    &format!("{:.3}", offset[2]),
                                ],
                            ),
                        );
                    }
                }
                for missing in self.clouds_missing.clone() {
                    ui.colored_label(
                        theme::colors(ui).error,
                        tf("cloud.missing", &[&missing.path.display()]),
                    );
                }
                let clouds = &mut self.scene.clouds;
                let mut budget = clouds.draw_budget as f64 / 1e6;
                let changed = ui
                    .add(
                        egui::Slider::new(
                            &mut budget,
                            MIN_DRAW_BUDGET as f64 / 1e6..=MAX_DRAW_BUDGET as f64 / 1e6,
                        )
                        .text(t("cloud.budget")),
                    )
                    .on_hover_text(t("cloud.budget_tip"))
                    .changed();
                if changed {
                    clouds.draw_budget = (budget * 1e6) as u64;
                    self.unsaved = true;
                }
                if ui.checkbox(&mut clouds.snap, t("cloud.snap")).changed() {
                    self.unsaved = true;
                }
                ui.separator();
                let has_box = clouds.slice.is_some();
                ui.add_enabled_ui(has_box, |ui| {
                    if ui
                        .checkbox(&mut clouds.slice_on, t("cloud.slice_on"))
                        .changed()
                    {
                        self.unsaved = true;
                        self.last_pointer = None;
                    }
                });
                if ui
                    .add_enabled(clouds.slice_on, egui::Button::new(t("cloud.show_all")))
                    .on_hover_text(t("cloud.show_all_tip"))
                    .clicked()
                {
                    clouds.slice_on = false;
                    self.unsaved = true;
                    self.last_pointer = None;
                }
                if !has_box {
                    ui.weak(t("cloud.slice_hint"));
                }
            });
    }

    /// How far an import has come, with its way out.
    fn import_window(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.cloud_import else {
            return;
        };
        let p = &job.progress;
        let (done, total) = (
            p.done.load(Ordering::Relaxed),
            p.total.load(Ordering::Relaxed),
        );
        let phase = match p.phase.load(Ordering::Relaxed) {
            wangungis_pointcloud::PHASE_SCAN => t("cloud.phase_scan"),
            wangungis_pointcloud::PHASE_WRITE => t("cloud.phase_write"),
            _ => t("cloud.phase_shuffle"),
        };
        let mut cancel = false;
        egui::Window::new(t("cloud.import_title"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-12.0, -40.0))
            .show(ctx, |ui| {
                ui.label(
                    job.queued
                        .source
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                );
                ui.add(
                    egui::ProgressBar::new(done as f32 / total.max(1) as f32)
                        .text(phase)
                        .desired_width(240.0),
                );
                cancel = ui.button(t("dialog.cancel")).clicked();
            });
        if cancel {
            p.cancel.store(true, Ordering::Relaxed);
        }
        // Nothing else asks for a frame while the thread works.
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    /// The window explaining the formats.
    fn formats_window(&mut self, ctx: &egui::Context) {
        let mut open = self.formats_open;
        egui::Window::new(t("dialog.formats_title"))
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                egui::Grid::new("formats").striped(true).show(ui, |ui| {
                    ui.strong(t("format.col_action"));
                    ui.strong(t("format.col_format"));
                    ui.strong(t("format.col_what"));
                    ui.end_row();
                    for (action, format, what) in FILE_FORMATS {
                        ui.label(t(action));
                        ui.monospace(format);
                        ui.label(t(what));
                        ui.end_row();
                    }
                });
            });
        self.formats_open = open;
    }

    /// The window asking which format to export to. Modal, and drawn after the lock screen,
    /// which offers Export too.
    fn export_window(&mut self, ctx: &egui::Context) {
        if !self.export_open {
            return;
        }
        let mut picked = None;
        let modal = egui::Modal::new(egui::Id::NULL.with("export_format")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.0).clamp(240.0, 560.0));
            ui.heading(t("dialog.export_title"));
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 160.0).max(120.0))
                .show(ui, |ui| {
                    for (name, dialog, what) in EXPORTS {
                        ui.horizontal(|ui| {
                            let button = egui::Button::new(name).min_size(egui::vec2(170.0, 0.0));
                            if ui.add(button).clicked() {
                                picked = Some(dialog);
                            }
                            ui.add(egui::Label::new(t(what)).wrap());
                        });
                        ui.add_space(4.0);
                    }
                });
            ui.separator();
            ui.button(t("dialog.cancel")).clicked()
        });
        if picked.is_some() || modal.inner || modal.should_close() {
            self.export_open = false;
            self.dialog = picked.or(self.dialog);
        }
    }

    /// The account windows: the lock screen, and Help > Account.
    fn account_windows(&mut self, ctx: &egui::Context) {
        self.account.update(ctx);
        if self.dialog.is_none()
            && let Some(json) = self.account.take_export()
        {
            self.account_data = Some(json);
            self.dialog = Some(Dialog::AccountData);
        }
        // The lock screen covers the Account window, and has the same answer.
        let has_work = self.account.locked()
            && (!self.blank_project() || self.stats.values().any(|s| s.objects > 0));
        if let Some(action) = self.account.lock_window(ctx, has_work) {
            self.apply(ctx, action);
        } else if !self.account.locked() {
            self.account.account_window(ctx);
        }
    }

    fn modal(&self) -> bool {
        self.recovery
            || self.leaving.is_some()
            || self.crs_dialog.is_some()
            || self.footprint_dialog.is_some()
            || self.dem_dialog.is_some()
            || self.export_open
    }

    /// Nothing in the project yet: no file, no edit, no cloud read or coming.
    fn blank_project(&self) -> bool {
        (self.import_undone()
            || self.source.path.is_none() && !self.unsaved && !self.scene.can_undo())
            && self.scene.clouds.is_empty()
            && self.layers.is_empty()
            && self.cloud_import.is_none()
            && self.cloud_queue.is_empty()
            && !self
                .crs_dialog
                .as_ref()
                .is_some_and(|d| d.pending.is_some())
            && self.footprint_dialog.is_none()
            && self.dem_dialog.is_none()
    }

    /// The File menu's coordinate system window: to set the CRS of a project that has
    /// none, to change or remove one set this way since, else to show it.
    fn open_crs_dialog(&mut self) {
        // One window at a time: it may hold a cloud.
        if self.crs_dialog.is_some() || self.footprint_dialog.is_some() || self.dem_dialog.is_some()
        {
            return;
        }
        self.crs_dialog = Some(self.crs_dialog_now());
    }

    /// The coordinate system window as the project stands.
    fn crs_dialog_now(&self) -> crs::CrsDialog {
        let origin = self.scene.project().origin;
        if let Some(o) = origin
            && !self.crs_editable
        {
            return crs::CrsDialog::telling(crs::Kind::Show(o));
        }
        // A cloud on its way was reprojected to what the project says now.
        // One that waits for this window has not been, and will be.
        if self.cloud_import.is_some() {
            return crs::CrsDialog::telling(crs::Kind::Refuse("crs.wait_cloud"));
        }
        let clouds = &self.scene.clouds;
        // Clouds keep the coordinates they came with: the zero point is theirs, and
        // so is the CRS, or reopening would move them.
        // ponytail: a cloud whose CRS has no EPSG code says no CRS here. Ceiling: a
        // different one chosen moves it when it is read again.
        if !self.clouds_missing.is_empty() {
            return crs::CrsDialog::telling(crs::Kind::Refuse("crs.cloud_missing"));
        }
        // A cloud in another CRS than the first was converted to the first's.
        let required = clouds.clouds().iter().find_map(|c| c.info.epsg);
        let fixed = (!clouds.is_empty()).then(|| {
            let at = origin.map_or(clouds.frame, |o| o.origin);
            [at[0], at[1]]
        });
        let mut start = crs::Prefill::blank();
        if let Some(o) = origin {
            start.a = o.origin[0].to_string();
            start.b = o.origin[1].to_string();
        }
        start.selected = required.or(origin.map(|o| o.epsg));
        let mut dialog = crs::CrsDialog::edit(start, None);
        dialog.fixed = fixed;
        dialog.required = required;
        dialog.removable = origin.is_some();
        dialog.keeps_model = fixed.is_some()
            || self.scene.can_undo()
            || self.source.path.is_some()
            || !self.layers.is_empty()
            || self.stats.values().any(|s| s.objects > 0);
        dialog
    }

    /// The window stays open while the user works: whether the project may still take
    /// what it answers. If not, the window now says how things stand.
    fn crs_answer_holds(&mut self, d: &crs::CrsDialog) -> bool {
        // One that holds an import keeps others out until it is answered.
        if d.pending.is_some() {
            return true;
        }
        let now = self.crs_dialog_now();
        let holds = matches!(now.kind, crs::Kind::Edit)
            && now.fixed == d.fixed
            && now.required == d.required;
        if !holds {
            self.crs_dialog = Some(now);
            // What waited for the answer waits no more.
            self.next_cloud_import();
        }
        holds
    }

    /// Puts `origin` on the project, where it stands. `false`: refused and reported.
    fn set_crs(&mut self, origin: Option<ProjectOrigin>) -> bool {
        if let Err(e) = self.scene.set_origin(origin) {
            self.error = Some(tf("error.origin_failed", &[&e]));
            return false;
        }
        // Both were made with the origin before.
        self.drop_pull();
        self.drop_roof_fit();
        self.crs_editable = true;
        self.unsaved = true;
        self.autosave_stale = true;
        true
    }

    /// Reads a footprint file and opens the window that asks how it comes in.
    fn open_footprints(&mut self, path: &Path) {
        // The windows that ask something come first, one at a time.
        if self.crs_dialog.is_some() || self.footprint_dialog.is_some() || self.dem_dialog.is_some()
        {
            return;
        }
        self.error = None;
        self.notice = None;
        match layers::read_source(path) {
            Ok(source) => {
                let name = path
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                let epsg = self.scene.project().origin.map(|o| o.epsg);
                let mut dialog = footprint::ImportDialog::new(name, source, epsg);
                dialog.path = path.to_owned();
                self.footprint_dialog = Some(dialog);
            }
            Err(e) => self.error = Some(layers::read_error(path, e)),
        }
    }

    /// Reads a GeoTIFF DEM and opens the window that asks how it comes in.
    // ponytail: read on the UI thread, like the footprints. Ceiling: a DEM near the
    // 100 million pixel limit stalls the window for seconds (see ui/SPEC.md).
    fn open_dem(&mut self, path: &Path) {
        if self.crs_dialog.is_some() || self.footprint_dialog.is_some() || self.dem_dialog.is_some()
        {
            return;
        }
        self.error = None;
        self.notice = None;
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        match wangungis_io::read_geotiff(path) {
            Ok(dem) => {
                let epsg = self.scene.project().origin.map(|o| o.epsg);
                self.dem_dialog = Some(dem::ImportDialog::new(name, dem, epsg));
            }
            Err(e) => self.error = Some(tf("dem.failed", &[&name, &e])),
        }
    }

    /// The DEM window, and what it decided.
    fn dem_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.dem_dialog.take() else {
            return;
        };
        match d.show(ctx) {
            dem::Answer::Open => self.dem_dialog = Some(d),
            dem::Answer::Accept => self.dem_ok_with(d),
            dem::Answer::Cancel => self.cancel_footprints(),
        }
    }

    /// OK in the DEM window, which is only enabled for input that is valid.
    fn dem_ok_with(&mut self, d: dem::ImportDialog) {
        if let Some(job) = d.into_job() {
            self.start_dem(job);
        } else {
            self.next_cloud_import();
        }
    }

    /// Puts the terrain in the project, asking for its CRS first when it has none and
    /// nothing in it. The imports held back by the DEM window go on unless the CRS
    /// window now holds them.
    fn start_dem(&mut self, job: dem::Job) {
        if let Some(origin) = self.scene.project().origin {
            self.place_dem(&job, origin);
        } else if !self.blank_project() {
            self.notice = None;
            self.error = Some(tf("dem.crs_needs_origin", &[&job.name]));
        } else if let Some((min, max)) = job.bbox() {
            self.crs_dialog = Some(crs::CrsDialog::edit(
                crs::prefill_box(Some(&job.from), min, max),
                Some(crs::Pending::Dem(Box::new(job))),
            ));
        } else {
            self.notice = None;
            self.error = Some(tf("dem.failed", &[&job.name, &t("dem.empty")]));
        }
        self.next_cloud_import();
    }

    /// Cuts the DEM of `job` to terrain in the project, whose origin is `origin`: one
    /// undo step.
    fn place_dem(&mut self, job: &dem::Job, origin: ProjectOrigin) {
        let patches = match wangungis_io::terrain(&job.dem, &job.from, &origin, job.step) {
            Ok(p) if p.is_empty() => {
                self.notice = None;
                self.error = Some(tf("dem.failed", &[&job.name, &t("dem.empty")]));
                return;
            }
            Ok(p) => p,
            Err(e) => {
                self.notice = None;
                self.error = Some(tf("dem.failed", &[&job.name, &e]));
                return;
            }
        };
        let patches: Vec<_> = patches
            .into_iter()
            .map(|p| wangungis_tools::TerrainPatch {
                tile: p.tile,
                positions: p.positions,
                triangles: p.triangles,
            })
            .collect();
        match self.scene.add_terrain(&patches) {
            Ok(report) => {
                self.error = None;
                if report.triangles > 0 {
                    self.crs_editable = false;
                    self.sync_edits();
                    self.fit_pending = true;
                }
                self.notice = Some(tf("dem.added", &[&report.triangles, &report.failed.len()]));
            }
            Err(e) => {
                self.notice = None;
                self.error = Some(tf("dem.failed", &[&job.name, &e]));
            }
        }
    }

    /// The footprint window, and what it decided.
    fn footprint_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.footprint_dialog.take() else {
            return;
        };
        match d.show(ctx) {
            footprint::Answer::Open => self.footprint_dialog = Some(d),
            footprint::Answer::Accept(job) => self.start_footprints(*job),
            footprint::Answer::Cancel => self.cancel_footprints(),
        }
    }

    /// Cancel in the footprint window: nothing is imported, and the imports it held
    /// back go on.
    fn cancel_footprints(&mut self) {
        self.notice = Some(t("cloud.cancelled").into());
        self.next_cloud_import();
    }

    /// Puts the footprints in the project, asking for its CRS first when it has none
    /// and nothing in it. The imports held back by the footprint window go on unless the
    /// CRS window now holds them.
    fn start_footprints(&mut self, job: footprint::Job) {
        if let Some(origin) = self.scene.project().origin {
            self.place_footprints(job, origin);
        } else if !self.blank_project() {
            // Work but no origin: the user says where it lies, not the file.
            self.error = Some(tf("footprint.crs_needs_origin", &[&job.name]));
        } else if let Some((min, max)) = job.bbox() {
            self.crs_dialog = Some(crs::CrsDialog::edit(
                crs::prefill_box(Some(&job.from), min, max),
                Some(crs::Pending::Footprints(Box::new(job))),
            ));
        } else {
            // No vertex with finite coordinates: nothing to place.
            self.error = Some(t("footprint.none").into());
        }
        self.next_cloud_import();
    }

    /// Puts the footprints of `job` in the project, whose origin is `origin`: as a
    /// layer, or extruded in one undo step.
    fn place_footprints(&mut self, job: footprint::Job, origin: ProjectOrigin) {
        if job.layer {
            self.add_layer(job, origin);
            return;
        }
        let built = footprint::build(&job, &origin);
        match self.scene.add_footprints(&built.prisms) {
            Ok(report) => {
                let mut skipped = built.skipped;
                skipped.extend(report.failed.iter().map(|(_, e)| footprint::refused_key(e)));
                // A prism the scene refused did not get a height at all.
                let defaulted = built
                    .defaulted
                    .iter()
                    .enumerate()
                    .filter(|(i, d)| **d && !report.failed.iter().any(|(f, _)| f == i))
                    .count();
                if report.added > 0 {
                    self.crs_editable = false;
                    self.sync_edits();
                    self.fit_pending = true;
                }
                self.notice = Some(footprint::report(report.added, &skipped, defaulted));
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    /// What the one selected object says about itself: its `wangungis` attributes.
    fn entity_rows(&self) -> Option<Vec<(String, String)>> {
        if let Some(OpeningRef { spec, .. }) = self.selected_opening() {
            let kind = match spec.kind {
                OpeningKind::Window => t("toolbar.window"),
                OpeningKind::Door => t("toolbar.door"),
            };
            let mut rows = vec![(t("info.opening_kind").to_owned(), kind.to_owned())];
            rows.extend(
                [
                    ("info.width", spec.width),
                    ("info.height", spec.height),
                    ("info.sill", spec.sill),
                    ("info.depth", spec.depth),
                ]
                .map(|(key, m)| (t(key).to_owned(), self.unit.format(m))),
            );
            return Some(rows);
        }
        let (tile, nodes) = self.tool.picked_nodes()?;
        let [node] = nodes[..] else {
            return None;
        };
        let doc = self.scene.project().tiles.get(&tile)?;
        Some(footprint::entity_rows(doc, node))
    }

    /// Entity Info: shown while exactly one object, window or door is selected.
    /// Read-only but for the LOD buttons of a building.
    fn info_window(&mut self, ctx: &egui::Context) {
        let Some(rows) = self.entity_rows() else {
            return;
        };
        let lods = self.tool.picked_nodes().and_then(|(tile, nodes)| {
            let [node] = nodes[..] else { return None };
            self.scene.building_lods(tile, node)
        });
        let (mut show, mut make) = (None, false);
        egui::Window::new(t("info.title"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::LEFT_BOTTOM, egui::vec2(12.0, -40.0))
            .show(ctx, |ui| {
                if rows.is_empty() {
                    ui.weak(t("info.none"));
                }
                egui::ScrollArea::vertical()
                    .max_height(200.0)
                    .show(ui, |ui| {
                        egui::Grid::new("entity-info")
                            .max_col_width(260.0)
                            .show(ui, |ui| {
                                for (key, value) in &rows {
                                    ui.label(key);
                                    ui.add(egui::Label::new(value).wrap());
                                    ui.end_row();
                                }
                            });
                    });
                let Some(lods) = lods else {
                    return;
                };
                ui.horizontal(|ui| {
                    ui.label(t("info.lod"));
                    for (lod, present) in (1u8..).zip(lods.present) {
                        let button = egui::Button::new(lod.to_string()).selected(lods.shown == lod);
                        if ui.add_enabled(present, button).clicked() {
                            show = Some(lod);
                        }
                    }
                });
                make = ui.button(t("info.make_lods")).clicked();
            });
        if let Some(lod) = show {
            self.show_lod(lod);
        }
        if make {
            self.make_lower_lods();
        }
    }

    /// What the footprint window's OK button does, as far as the input allows.
    #[cfg(test)]
    fn footprint_ok(&mut self) {
        let Some(mut d) = self.footprint_dialog.take() else {
            return;
        };
        match d.take_job() {
            Ok(job) => self.start_footprints(job),
            Err(_) => self.footprint_dialog = Some(d),
        }
    }

    /// What the footprint window's Cancel button does.
    #[cfg(test)]
    fn footprint_cancel(&mut self) {
        if self.footprint_dialog.take().is_some() {
            self.cancel_footprints();
        }
    }

    /// What the DEM window's OK button does, as far as the input allows.
    #[cfg(test)]
    fn dem_ok(&mut self) {
        if self
            .dem_dialog
            .as_ref()
            .is_some_and(|d| d.validate().is_ok())
            && let Some(d) = self.dem_dialog.take()
        {
            self.dem_ok_with(d);
        }
    }

    /// What the DEM window's Cancel button does.
    #[cfg(test)]
    fn dem_cancel(&mut self) {
        if self.dem_dialog.take().is_some() {
            self.cancel_footprints();
        }
    }

    /// What the dialog's OK button does, as far as the input allows.
    #[cfg(test)]
    fn crs_ok(&mut self) {
        let Some(d) = self.crs_dialog.take() else {
            return;
        };
        match d.resolve() {
            Ok(origin) => self.accept_crs(d, origin),
            Err(_) => self.crs_dialog = Some(d),
        }
    }

    /// Sets `origin` on the project, then imports what waited, reprojected to it.
    fn accept_crs(&mut self, mut d: crs::CrsDialog, origin: ProjectOrigin) {
        if !self.crs_answer_holds(&d) {
            return;
        }
        self.forget_undone_import();
        let first = !self.scene.can_undo();
        if !self.set_crs(Some(origin)) {
            self.crs_dialog = Some(d);
            return;
        }
        match d.pending.take() {
            Some(crs::Pending::Cloud(b)) => {
                let (header, queued) = *b;
                self.start_import(queued, header);
            }
            Some(crs::Pending::Footprints(job)) => {
                self.place_footprints(*job, origin);
                self.import_crs = (first && self.scene.can_undo()).then_some(origin);
            }
            Some(crs::Pending::Dem(job)) => {
                self.place_dem(&job, origin);
                self.import_crs = (first && self.scene.can_undo()).then_some(origin);
            }
            None => {}
        }
        self.next_cloud_import();
    }

    /// The window's "remove" button.
    fn remove_crs(&mut self, d: &crs::CrsDialog) {
        if !self.crs_answer_holds(d) {
            return;
        }
        self.set_crs(None);
        self.next_cloud_import();
    }

    /// The coordinate system window, and what it decided.
    fn crs_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.crs_dialog.take() else {
            return;
        };
        match d.show(ctx) {
            crs::Answer::Open => self.crs_dialog = Some(d),
            crs::Answer::Close => self.next_cloud_import(),
            crs::Answer::Accept(origin) => self.accept_crs(d, origin),
            crs::Answer::Remove => self.remove_crs(&d),
            crs::Answer::Cancel => self.cancel_crs(&d),
        }
    }

    /// Cancel on a dialog that holds a cloud cancels the import, and the ones behind it.
    fn cancel_crs(&mut self, d: &crs::CrsDialog) {
        match &d.pending {
            Some(crs::Pending::Cloud(_)) => {
                self.notice = Some(t("cloud.cancelled").into());
                self.cloud_queue.clear();
            }
            Some(crs::Pending::Footprints(_) | crs::Pending::Dem(_)) => {
                self.notice = Some(t("cloud.cancelled").into());
            }
            None => {}
        }
        self.next_cloud_import();
    }

    /// The questions that must be answered before going on.
    fn dialogs(&mut self, ctx: &egui::Context) {
        self.formats_window(ctx);
        if self.validation.open
            && let Some((tile, node)) = self.validation.show(ctx, self.scene.project())
        {
            self.outline_pick(tile, node);
        }
        self.about_window(ctx);
        self.shortcuts_window(ctx);
        self.crs_window(ctx);
        self.footprint_window(ctx);
        self.dem_window(ctx);
        self.info_window(ctx);
        self.account_windows(ctx);
        self.export_window(ctx);
        self.poll_cloud_import();
        self.poll_layers();
        self.import_window(ctx);
        let window = |title: &str| {
            egui::Window::new(title.to_owned())
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        };
        if self.recovery {
            window(t("dialog.recover_title")).show(ctx, |ui| {
                ui.label(t("dialog.recover_text"));
                ui.horizontal(|ui| {
                    if ui.button(t("dialog.recover")).clicked() {
                        self.recover();
                    }
                    if ui.button(t("dialog.discard")).clicked() {
                        self.discard_recovery();
                    }
                });
            });
        }
        if let Some(what) = self.leaving {
            window(t("dialog.unsaved_title")).show(ctx, |ui| {
                ui.label(t("dialog.unsaved_text"));
                ui.horizontal(|ui| {
                    if ui.button(t("dialog.save")).clicked() {
                        self.save();
                        if self.dialog.is_some() {
                            // Never saved: goes on once the file window has.
                            self.after_save = Some(what);
                            self.leaving = None;
                        } else if !self.unsaved {
                            self.do_leave(what);
                        } else {
                            // The reason is in the status bar.
                            self.leaving = None;
                        }
                    }
                    if ui.button(t("dialog.discard")).clicked() {
                        self.unsaved = false;
                        self.do_leave(what);
                    }
                    if ui.button(t("dialog.cancel")).clicked() {
                        self.leaving = None;
                    }
                });
            });
        }
    }

    /// Middle-drag, or Alt + left-drag on a trackpad: orbit; with Shift: pan.
    /// Scroll: zoom toward what is under the cursor. The plain left button belongs to
    /// the tool, and Alt pressed during a box selection does not take it over.
    fn navigate(&mut self, ui: &egui::Ui, resp: &egui::Response, size: egui::Vec2) {
        let m = ui.input(|i| i.modifiers);
        let held = self.view_drag(resp);
        let d = resp.drag_delta();
        // A held button that does not move changes nothing, and must not spin.
        if held && d != egui::Vec2::ZERO {
            if m.shift {
                self.orbit.pan(d.x, d.y, size.y);
            } else {
                self.orbit.orbit(d.x, d.y);
            }
            self.camera_moved();
        }
        if let Some(at) = resp.hover_pos() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                let at = at - resp.rect.min;
                let (eye, dir) = self.orbit.ray(at.x, at.y, size.x, size.y);
                let depth = self.depth_under(eye, dir, size.y);
                self.orbit.zoom_toward(scroll / 50.0, (eye, dir), depth);
                self.camera_moved();
            }
        }
    }

    /// Whether a drag is moving the view: the middle button, or Alt and the left one.
    fn view_drag(&self, resp: &egui::Response) -> bool {
        resp.dragged_by(egui::PointerButton::Middle)
            || (resp.ctx.input(|i| i.modifiers.alt)
                && self.boxing.is_none()
                && resp.dragged_by(egui::PointerButton::Primary))
    }

    /// How far ahead of the eye the face or cloud point on the ray is; `dir` is from
    /// [`Orbit::ray`].
    fn depth_under(&mut self, eye: [f64; 3], dir: [f64; 3], viewport_h: f32) -> Option<f64> {
        let ray = PickRay {
            origin: Point3::new(eye[0], eye[1], eye[2]),
            direction: Vec3::new(dir[0], dir[1], dir[2]),
        };
        // `dir` is 1 ahead and this long.
        let len = dir.iter().map(|v| v * v).sum::<f64>().sqrt();
        // Wireframe faces cannot be picked, but zooming still goes to them.
        let face = self.scene.surface_depth(&ray).map(|d| d / len);
        let cloud = self
            .scene
            .cloud_under(ray, aperture(&self.orbit, viewport_h))
            .map(|h| {
                let p = h.snap.position;
                let to = [p.x - eye[0], p.y - eye[1], p.z - eye[2]];
                (0..3).map(|k| to[k] * dir[k]).sum::<f64>() / (len * len)
            });
        face.into_iter().chain(cloud).reduce(f64::min)
    }

    /// The same pixel now means another ray, and the marker another size.
    fn camera_moved(&mut self) {
        self.overlay_shown = None;
        self.last_pointer = None;
    }

    /// Feeds the tool. Returns whether it got anything.
    fn pointer_input(&mut self, resp: &egui::Response, rect: egui::Rect, size: egui::Vec2) -> bool {
        let mut fed = false;
        self.tool.set_aperture(aperture(&self.orbit, size.y));
        let ray_at = |orbit: &Orbit, p: egui::Pos2| {
            let (eye, dir) = orbit.ray(p.x - rect.min.x, p.y - rect.min.y, size.x, size.y);
            PickRay {
                origin: Point3::new(eye[0], eye[1], eye[2]),
                direction: Vec3::new(dir[0], dir[1], dir[2]),
            }
        };
        // No snapping while the view is being dragged: it is of no use then, and on a
        // city it costs more than drawing the frame. The first frame after the
        // button is let go snaps again, as `camera_moved` forgot the pointer.
        if !self.view_drag(resp)
            && let Some(p) = resp.hover_pos()
            && self.last_pointer != Some(p)
        {
            self.last_pointer = Some(p);
            self.feed(Input::Hover(ray_at(&self.orbit, p)));
            fed = true;
        }
        let navigating = resp.ctx.input(|i| i.modifiers.alt);
        let picked_before = self.tool.picked_nodes();
        if resp.clicked_by(egui::PointerButton::Primary)
            && !navigating
            && let Some(p) = resp.interact_pointer_pos()
        {
            self.error = None;
            // A click answers instead of the value; left over, it would block
            // the tool letters and feed the next Enter.
            self.typed.clear();
            let ray = ray_at(&self.orbit, p);
            let shift = resp.ctx.input(|i| i.modifiers.shift);
            self.feed(if shift {
                Input::ClickAdd(ray)
            } else {
                Input::Click(ray)
            });
            fed = true;
        }
        // Both clicks picked the same thing, so it opens. A quick click on it after
        // some other click is only a pick.
        let picked = self.tool.picked_nodes();
        if resp.double_clicked_by(egui::PointerButton::Primary)
            && !navigating
            && !resp.ctx.input(|i| i.modifiers.shift)
            && self.tool.same_kind(&Tool::select(0.0))
            && picked == picked_before
            && picked.is_some_and(|(_, n)| {
                use kernel::NodeId as N;
                matches!(n[..], [N::Group(_) | N::Instance(_)])
            })
        {
            self.enter_picked();
            fed = true;
        }
        fed | self.box_drag(resp, rect, size)
    }

    /// Box selection with Select: a plain left drag over the view. Returns whether
    /// a box was taken.
    fn box_drag(&mut self, resp: &egui::Response, rect: egui::Rect, size: egui::Vec2) -> bool {
        let primary = egui::PointerButton::Primary;
        let (start, at, m) = resp.ctx.input(|i| {
            (
                i.pointer.press_origin(),
                i.pointer.latest_pos(),
                i.modifiers,
            )
        });
        if resp.drag_started_by(primary) && !m.alt && self.tool.same_kind(&Tool::select(0.0)) {
            self.boxing = start;
        }
        let Some(from) = self.boxing else {
            return false;
        };
        if !resp.drag_stopped_by(primary) {
            // The pointer or the button went away unseen: nothing may stay stuck.
            if at.is_none() || !resp.dragged_by(primary) {
                self.boxing = None;
            }
            return false;
        }
        self.boxing = None;
        let Some(to) = at.filter(|p| rect.contains(*p)) else {
            return false;
        };
        if !dragged_far(&resp.ctx, from, to) || from.x == to.x || from.y == to.y {
            return false;
        }
        let volume =
            self.orbit
                .box_volume(from - rect.min.to_vec2(), to - rect.min.to_vec2(), size);
        self.error = None;
        self.typed.clear();
        // Right to left also takes what the box only touches.
        let crossing = to.x < from.x;
        let left_out = self.tool.pick_box(&self.scene, &volume, crossing, m.shift);
        self.notice = left_out.then(|| t("status.box_one_tile").into());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A group stays picked, also one inside a group; a solid that got a
    /// building group gives way to it.
    #[test]
    fn what_is_picked_after_making_lower_levels() {
        let mut s = Scene::new(Project::new(None).unwrap());
        for x in [0.0, 10.0] {
            s.add_footprints(&[wangungis_tools::Prism {
                outer: vec![[x, 0.0], [x + 4.0, 0.0], [x + 4.0, 3.0], [x, 3.0]],
                holes: vec![],
                height: 3.0,
                attrs: vec![],
            }])
            .unwrap();
        }
        let tile = *s.project().tiles.keys().next().unwrap();
        let solids = s.project().tiles[&tile].top_level_nodes();
        let inner = s.group(tile, &solids[..1]).unwrap();
        let outer = s.group(tile, &[inner, solids[1]]).unwrap();
        let doc = &s.project().tiles[&tile];
        assert_eq!(picked_after(doc, inner), inner);
        assert_eq!(picked_after(doc, outer), outer);
        assert_eq!(picked_after(doc, solids[0]), inner);
    }

    #[test]
    fn a_window_box_is_solid_and_a_crossing_box_dashed() {
        let (a, b) = (egui::pos2(10.0, 20.0), egui::pos2(110.0, 80.0));
        let color = egui::Color32::WHITE;
        let solid = box_shapes(a, b, color);
        assert!(matches!(&solid[..], [egui::Shape::Path(p)] if p.points.len() == 5));
        assert!(box_shapes(b, a, color).len() > 10, "one segment per dash");
    }

    #[test]
    fn app_icon_is_256_rgba_with_transparent_corner_and_opaque_centre() {
        let i = app_icon();
        assert_eq!((i.width, i.height), (256, 256));
        assert_eq!(i.rgba.len(), 256 * 256 * 4);
        assert_eq!(i.rgba[3], 0, "corner pixel (0,0) must be transparent");
        let centre_opaque = (120..136)
            .flat_map(|y| (120..136).map(move |x| (y * 256 + x) * 4 + 3))
            .any(|a| i.rgba[a] == 255);
        assert!(centre_opaque, "centre must contain opaque pixels");
    }

    #[test]
    fn bounds_union_shifts_each_tile_by_its_center() {
        let b = Some(([-1.0f32, -2.0, 0.0], [1.0f32, 2.0, 3.0]));
        let got = union_bounds(&[
            ([0.0; 3], b),
            ([2_000.0, -1_000.0, 0.0], b),
            ([9_000.0, 9_000.0, 0.0], None),
        ]);
        assert_eq!(got, Some(([-1.0, -1_002.0, 0.0], [2_001.0, 2.0, 3.0])));
        assert_eq!(union_bounds(&[([5.0; 3], None)]), None);
    }

    #[test]
    fn wangun_path_replaces_only_a_hew_extension() {
        let w = |p: &str| wangun_path(std::path::Path::new(p));
        assert_eq!(w("/d/kota.hew"), std::path::PathBuf::from("/d/kota.wangun"));
        assert_eq!(w("/d/KOTA.HEW"), std::path::PathBuf::from("/d/KOTA.wangun"));
        assert_eq!(
            w("/d/kota.v1"),
            std::path::PathBuf::from("/d/kota.v1.wangun")
        );
        assert_eq!(w("/d/kota"), std::path::PathBuf::from("/d/kota.wangun"));
        assert_eq!(
            w("/d/x.wangun"),
            std::path::PathBuf::from("/d/x.wangun.wangun")
        );
    }

    #[test]
    fn save_never_turns_a_hew_into_a_container() {
        let on_disk = |p: &str, container| Source {
            path: Some(p.into()),
            container,
        };
        let t = |s: &Source, chosen: &str, single| save_target(s, Path::new(chosen), single);
        // Same kind: overwrite what was opened.
        assert_eq!(
            t(&on_disk("/d/a.hew", false), "/d/a.hew", true),
            PathBuf::from("/d/a.hew")
        );
        assert_eq!(
            t(&on_disk("/d/a.wangun", true), "/d/a.wangun", false),
            PathBuf::from("/d/a.wangun")
        );
        // A .hew that was split or grew tiles goes beside it.
        assert_eq!(
            t(&on_disk("/d/a.hew", false), "/d/a.hew", false),
            PathBuf::from("/d/a.wangun")
        );
        // Another name is a Save As.
        assert_eq!(
            t(&on_disk("/d/a.hew", false), "/d/other.hew", true),
            PathBuf::from("/d/other.hew")
        );
        assert_eq!(
            t(&on_disk("/d/a.wangun", true), "/d/other", false),
            PathBuf::from("/d/other.wangun")
        );
        // Never saved: the kind decides the extension.
        let new = Source::default();
        assert_eq!(t(&new, "/d/b.hew", true), PathBuf::from("/d/b.hew"));
        assert_eq!(t(&new, "/d/b", true), PathBuf::from("/d/b.hew"));
        assert_eq!(t(&new, "/d/b.hew", false), PathBuf::from("/d/b.wangun"));
    }

    #[test]
    fn sidecar_path_swaps_the_last_extension() {
        let p = |t: &str, s: &str| sidecar_path(Path::new(t), s);
        assert_eq!(p("/a/house.obj", ".prj"), Path::new("/a/house.prj"));
        assert_eq!(p("/a/my.house.glb", ".prj"), Path::new("/a/my.house.prj"));
        assert_eq!(
            p("/a/house.obj", ".origin.json"),
            Path::new("/a/house.obj.origin.json")
        );
        assert_ne!(
            p("/a/house.stl", ".origin.json"),
            p("/a/house.obj", ".origin.json")
        );
    }

    #[test]
    fn write_atomic_replaces_and_leaves_no_temp() {
        let dir = std::env::temp_dir().join(format!("wangungis-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("a.hew");
        write_atomic(&target, b"one").unwrap();
        write_atomic(&target, b"two").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unit_letters_only_continue_a_value() {
        assert!(typed_accepts("", '5') && typed_accepts("", '-') && typed_accepts("", ','));
        assert!(!typed_accepts("", 'm') && !typed_accepts("", 'c') && !typed_accepts("", ' '));
        assert!(typed_accepts("", 'x') && typed_accepts("", '*') && typed_accepts("", '/'));
        assert!(typed_accepts("5", 'x') && typed_accepts("250", 'c') && typed_accepts("5", ' '));
        assert!(!typed_accepts("5", 'l') && !typed_accepts("", 'p'));
        assert!(typed_accepts("10", 'f') && typed_accepts("10f", 't'));
        assert!(typed_accepts("1", ':') && !typed_accepts("", ':'));
        assert!(!typed_accepts("", 'f') && !typed_accepts("", 't'));
    }

    #[test]
    fn every_snap_kind_is_named_apart_and_has_a_color() {
        let mut names: Vec<_> = SnapKind::ALL.iter().map(|k| snap_label(*k)).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), SnapKind::COUNT);
        for k in SnapKind::ALL {
            let colors = theme::of(egui::Theme::Light);
            assert_ne!(snap_color(colors, k), [0.0; 3], "{k:?}");
        }
    }

    #[test]
    fn the_unit_is_remembered_and_junk_means_meters() {
        let dir = std::env::temp_dir().join(format!("wangungis-unit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("unit");
        assert_eq!(read_unit(&file), Unit::M, "no file yet");
        for (text, want) in [("mm", Unit::Mm), ("ft\n", Unit::Ft), ("parsec", Unit::M)] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(read_unit(&file), want, "{text:?}");
        }
        std::fs::write(&file, [0xff, 0xfe]).unwrap();
        assert_eq!(read_unit(&file), Unit::M, "not text");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_language_is_remembered_and_junk_means_indonesian() {
        let dir = std::env::temp_dir().join(format!("wangungis-lang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("lang");
        assert_eq!(read_lang(&file), Lang::Id, "no file yet");
        for (text, want) in [
            ("en", Lang::En),
            ("zh-Hans\n", Lang::ZhHans),
            ("klingon", Lang::Id),
        ] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(read_lang(&file), want, "{text:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
