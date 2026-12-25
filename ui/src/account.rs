//! The account gate (ADR-015): what the app does with the licence the `account`
//! crate checks. The crate has no UI and no timers; this is both.
//! Without build settings (`Config::from_build` is `None`) there is no gate at all.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use eframe::egui;
use wangungis_account::{self as acct, Config, Device, Error, Licence, Provider, Status, Store};
use wangungis_i18n::{t, tf};

use crate::icons;
use crate::menu::Action;

/// Seconds between refreshes while the app stays open.
const REFRESH_EVERY: f64 = 24.0 * 3600.0;
/// Seconds between refresh tries while the licence has run out.
const RETRY_LOCKED: f64 = 300.0;
/// The warning starts when less than this is left of the licence.
const WARN_SECS: u64 = 2 * 86400;
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
/// Lock screen sizes in points.
const CARD_W: f32 = 360.0;
const BUTTON_H: f32 = 44.0;
const LOGO: f32 = 18.0;

struct LockArt {
    /// Logo pixel size and the GitHub mark's colour the textures were drawn for.
    key: (usize, egui::Color32),
    app: egui::TextureHandle,
    google: egui::TextureHandle,
    github: egui::TextureHandle,
}

fn rgb(c: u32) -> egui::Color32 {
    egui::Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// Google and GitHub buttons, stacked, in the same style (Google wants equal
/// prominence). Returns which one was clicked. The widget visuals are set in a scope,
/// so egui's own hover, press and disabled looks keep working; a focus ring is drawn on
/// top because the fill alone would not show the keyboard focus.
fn sign_in_buttons(
    ui: &mut egui::Ui,
    can: bool,
    dark: bool,
    art: [egui::TextureId; 3],
) -> (bool, bool) {
    let (fill, hover, press, border, text, ring) = if dark {
        (0x131314, 0x232425, 0x353638, 0x8E918F, 0xE3E3E3, 0xA8C7FA)
    } else {
        (0xFFFFFF, 0xF1F3F4, 0xE0E3E6, 0x747775, 0x1F1F1F, 0x0B57D0)
    };
    ui.scope(|ui| {
        let w = &mut ui.style_mut().visuals.widgets;
        for (state, bg) in [
            (&mut w.noninteractive, fill),
            (&mut w.inactive, fill),
            (&mut w.hovered, hover),
            (&mut w.active, press),
        ] {
            state.bg_fill = rgb(bg);
            state.weak_bg_fill = rgb(bg);
            state.bg_stroke = egui::Stroke::new(1.0, rgb(border));
            state.fg_stroke = egui::Stroke::new(1.0, rgb(text));
            state.corner_radius = 8.0.into();
            state.expansion = 0.0;
        }
        ui.spacing_mut().item_spacing.y = 12.0;
        let width = ui.available_width();
        let mut clicked = [false; 2];
        for (i, (tex, key)) in [
            (art[1], "account.sign_google"),
            (art[2], "account.sign_github"),
        ]
        .into_iter()
        .enumerate()
        {
            let label = egui::RichText::new(t(key)).size(15.0).color(rgb(text));
            let image = egui::Image::new((tex, egui::vec2(LOGO, LOGO)));
            let button = egui::Button::new((egui::Atom::grow(), image, label, egui::Atom::grow()))
                .gap(10.0)
                .min_size(egui::vec2(width, BUTTON_H));
            let r = ui.add_enabled(can, button);
            if r.has_focus() {
                let outer = r.rect.expand(1.0);
                ui.painter().rect_stroke(
                    outer,
                    9.0,
                    egui::Stroke::new(2.0, rgb(ring)),
                    egui::StrokeKind::Outside,
                );
            }
            clicked[i] = r.clicked();
        }
        (clicked[0], clicked[1])
    })
    .inner
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lock {
    SignedOut,
    Expired,
    Revoked,
}

/// What the status means for the app right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Open,
    /// Offline sign-in ends in this many days (at least 1).
    Warn(u64),
    Locked(Lock),
}

impl Gate {
    pub fn from(status: &Status, now: u64) -> Gate {
        match status {
            Status::SignedOut => Gate::Locked(Lock::SignedOut),
            Status::Expired => Gate::Locked(Lock::Expired),
            Status::Revoked => Gate::Locked(Lock::Revoked),
            Status::Valid(l) if l.exp <= now => Gate::Locked(Lock::Expired),
            Status::Valid(l) if l.exp - now < WARN_SECS => {
                Gate::Warn((l.exp - now).div_ceil(86400))
            }
            Status::Valid(_) => Gate::Open,
        }
    }
}

/// The status after a refresh. A network error keeps what we had. A refresh that
/// finds no refresh token (`SignedOut`) cannot renew, but a licence that still
/// verifies stays good until it expires.
fn merge_refresh(current: &Status, result: Result<Status, Error>) -> Status {
    match result {
        Ok(Status::SignedOut) if matches!(current, Status::Valid(_)) => current.clone(),
        Ok(s) => s,
        Err(_) => current.clone(),
    }
}

fn device_name_from(os: &str, user: Option<&str>) -> String {
    match user.filter(|u| !u.is_empty()) {
        Some(u) => format!("{os} \u{b7} {u}"),
        None => os.to_owned(),
    }
}

fn device_name() -> String {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .ok();
    device_name_from(std::env::consts::OS, user.as_deref())
}

/// `YYYY-MM-DD` (UTC) of a Unix time.
fn date(secs: u64) -> String {
    // Civil-from-days (H. Hinnant), valid for the whole range of u64 seconds we meet.
    let z = (secs / 86400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn error_text(e: &Error) -> String {
    match e {
        Error::Denied => t("account.err_denied").into(),
        Error::Timeout => t("account.err_timeout").into(),
        Error::Network => t("account.err_network").into(),
        other => tf("account.failed", &[&other]),
    }
}

/// What a background thread reports. `Login` carries the attempt it belongs to,
/// `Refresh` the epoch (a login or sign-out since then makes it stale).
enum Msg {
    Login(u64, Result<Licence, Error>),
    Refresh(u64, Result<Status, Error>),
    Devices(Result<Vec<Device>, Error>),
    Revoked(Result<(), Error>),
    Export(Result<String, Error>),
    Deleted(Result<(), Error>),
}

pub struct Account {
    cfg: Option<Config>,
    store: Option<Store>,
    status: Status,
    /// Why the store could not be opened, if it could not.
    store_error: Option<String>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    consent: bool,
    login_gen: u64,
    /// The attempt the user is waiting for. `None` after Cancel: a late result is ignored.
    logging_in: Option<u64>,
    login_error: Option<String>,
    epoch: u64,
    refreshing: bool,
    /// egui time of the next refresh; `None` until the first frame.
    next_refresh: Option<f64>,
    window: bool,
    devices: Option<Vec<Device>>,
    busy: bool,
    window_error: Option<String>,
    delete_typed: String,
    export_json: Option<String>,
    art: Option<LockArt>,
}

impl Account {
    /// No gate: the app runs as it always did.
    pub fn off() -> Self {
        Self::new(None, Err(Error::Config("off".into())))
    }

    /// The gate from the build settings, with its files in `dir`.
    pub fn from_build(dir: Option<std::path::PathBuf>) -> Self {
        let store = match dir {
            Some(d) => Store::open(d),
            None => Err(Error::Io("home folder unknown".into())),
        };
        Self::new(Config::from_build(), store)
    }

    /// The offline status is computed at once; `update` starts the refresh.
    pub fn new(cfg: Option<Config>, store: Result<Store, Error>) -> Self {
        let (tx, rx) = channel();
        let (store, store_error) = match store {
            Ok(s) => (Some(s), None),
            Err(e) => (None, Some(error_text(&e))),
        };
        let status = match (&cfg, &store) {
            (Some(c), Some(s)) => acct::status(c, s, acct::unix_now()),
            _ => Status::SignedOut,
        };
        Account {
            cfg,
            store,
            status,
            store_error,
            tx,
            rx,
            consent: false,
            login_gen: 0,
            logging_in: None,
            login_error: None,
            epoch: 0,
            refreshing: false,
            next_refresh: None,
            window: false,
            devices: None,
            busy: false,
            window_error: None,
            delete_typed: String::new(),
            export_json: None,
            art: None,
        }
    }

    #[cfg(test)]
    pub fn configured(&self) -> bool {
        self.cfg.is_some()
    }

    pub fn gate(&self) -> Gate {
        if self.cfg.is_none() {
            return Gate::Open;
        }
        Gate::from(&self.status, acct::unix_now())
    }

    pub fn locked(&self) -> bool {
        matches!(self.gate(), Gate::Locked(_))
    }

    #[cfg(test)]
    pub fn window_open(&self) -> bool {
        self.window
    }

    #[cfg(test)]
    pub fn set_status(&mut self, status: Status) {
        // A refresh already under way must not replace it.
        self.epoch += 1;
        self.status = status;
    }

    /// Opens Help > Account, and asks for the device list.
    pub fn open_window(&mut self, ctx: &egui::Context) {
        self.window = true;
        self.window_error = None;
        self.delete_typed.clear();
        if matches!(self.status, Status::Valid(_)) {
            self.fetch_devices(ctx);
        }
    }

    /// The account data the user asked for, ready for the save window.
    pub fn take_export(&mut self) -> Option<String> {
        self.export_json.take()
    }

    fn email(&self) -> Option<String> {
        self.store.as_ref().and_then(|s| s.email().ok().flatten())
    }

    /// The text to type before the account is deleted: the email, or the account id.
    fn confirm_word(&self) -> Option<String> {
        self.email().or(match &self.status {
            Status::Valid(l) => Some(l.sub.clone()),
            _ => None,
        })
    }

    fn spawn(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce(&Config, &Store) -> Msg + Send + 'static,
    ) {
        let (Some(cfg), Some(store)) = (self.cfg.clone(), self.store.clone()) else {
            return;
        };
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&cfg, &store));
            ctx.request_repaint();
        });
    }

    fn start_refresh(&mut self, ctx: &egui::Context) {
        self.refreshing = true;
        let epoch = self.epoch;
        self.spawn(ctx, move |c, s| {
            Msg::Refresh(epoch, acct::refresh(c, s, acct::unix_now()))
        });
    }

    fn fetch_devices(&mut self, ctx: &egui::Context) {
        self.busy = true;
        self.spawn(ctx, |c, s| Msg::Devices(acct::devices(c, s)));
    }

    fn start_login(&mut self, ctx: &egui::Context, provider: Provider) {
        self.login_gen += 1;
        self.logging_in = Some(self.login_gen);
        self.login_error = None;
        let attempt = self.login_gen;
        let name = device_name();
        self.spawn(ctx, move |c, s| {
            let r = acct::login(c, s, provider, &name, acct::open_browser, LOGIN_TIMEOUT);
            Msg::Login(attempt, r)
        });
    }

    fn recompute(&mut self) {
        if let (Some(c), Some(s)) = (&self.cfg, &self.store) {
            self.status = acct::status(c, s, acct::unix_now());
        }
    }

    pub fn sign_out(&mut self) {
        if let Some(s) = &self.store {
            // A token that could not be removed must not go unnoticed.
            self.login_error = acct::logout(s).err().map(|e| error_text(&e));
        }
        self.epoch += 1;
        self.status = Status::SignedOut;
        self.devices = None;
        self.window = false;
        self.delete_typed.clear();
    }

    /// Once per frame: takes what the threads sent, and starts the 24-hour refresh.
    pub fn update(&mut self, ctx: &egui::Context) {
        if self.cfg.is_none() {
            return;
        }
        while let Ok(msg) = self.rx.try_recv() {
            self.handle(ctx, msg);
        }
        let now = ctx.input(|i| i.time);
        let due = self.next_refresh.is_none_or(|at| now >= at);
        if due && !self.refreshing && self.logging_in.is_none() && self.store.is_some() {
            // Locked after the offline week: retry soon, so coming back online unlocks without a new sign-in.
            let every = if matches!(self.status, Status::Expired) {
                RETRY_LOCKED
            } else {
                REFRESH_EVERY
            };
            self.next_refresh = Some(now + every);
            self.start_refresh(ctx);
        }
        // The timer and the expiry warning need frames while the app sits idle.
        ctx.request_repaint_after(Duration::from_secs(60));
    }

    fn handle(&mut self, ctx: &egui::Context, msg: Msg) {
        match msg {
            Msg::Login(attempt, result) => {
                if self.logging_in == Some(attempt) {
                    self.logging_in = None;
                    match result {
                        Ok(_) => {
                            self.epoch += 1;
                            self.recompute();
                            self.next_refresh = None;
                        }
                        Err(e) => self.login_error = Some(error_text(&e)),
                    }
                } else if result.is_ok()
                    && self.logging_in.is_none()
                    && !matches!(self.status, Status::Valid(_))
                    && let Some(s) = &self.store
                {
                    // Cancelled, and the browser finished anyway: forget it again.
                    let _ = acct::logout(s);
                }
            }
            Msg::Refresh(epoch, result) => {
                self.refreshing = false;
                if epoch == self.epoch {
                    self.status = merge_refresh(&self.status, result);
                }
            }
            Msg::Devices(r) => {
                self.busy = false;
                match r {
                    Ok(list) => self.devices = Some(list),
                    Err(e) => self.window_error = Some(error_text(&e)),
                }
            }
            Msg::Revoked(r) => {
                self.busy = false;
                match r {
                    Ok(()) => self.fetch_devices(ctx),
                    Err(e) => self.window_error = Some(error_text(&e)),
                }
            }
            Msg::Export(r) => {
                self.busy = false;
                match r {
                    Ok(json) => self.export_json = Some(json),
                    Err(e) => self.window_error = Some(error_text(&e)),
                }
            }
            Msg::Deleted(r) => {
                self.busy = false;
                match r {
                    Ok(()) => self.sign_out(),
                    Err(e) => self.window_error = Some(error_text(&e)),
                }
            }
        }
    }

    /// The lock screen, over everything. Returns the project action asked for:
    /// saving and exporting always work (ADR-015). `has_work`: there is something
    /// to save, so the footer with Save and Export shows.
    pub fn lock_window(&mut self, ctx: &egui::Context, has_work: bool) -> Option<Action> {
        let Gate::Locked(why) = self.gate() else {
            return None;
        };
        let dark = ctx.global_style().visuals.dark_mode;
        let ppp = ctx.pixels_per_point();
        // At least 1: a minimized window can report scale 0, and wgpu panics on 0 x 0.
        let px = ((LOGO * ppp).round() as usize).max(1);
        // Google: text #E3E3E3 on #131314, or #1F1F1F on white.
        let text = if dark { rgb(0xE3E3E3) } else { rgb(0x1F1F1F) };
        let (app, google, github) = self.art(ctx, px, text);
        let v = &ctx.global_style().visuals;
        let frame = egui::Frame::new()
            .fill(v.window_fill)
            .stroke(v.window_stroke)
            .shadow(v.popup_shadow)
            .corner_radius(16.0)
            .inner_margin(32.0);
        // The card's margin and the screen's own gap must not push it off the screen.
        let max_h = (ctx.content_rect().height() - 64.0 - 24.0).max(120.0);
        let mut picked = None;
        egui::Modal::new(egui::Id::NULL.with("account_lock"))
            .frame(frame)
            .show(ctx, |ui| {
                // A modal's own room is whatever it had last frame: give the scroll area
                // the full height to grow into, and let it shrink to the content.
                ui.allocate_ui(egui::vec2(CARD_W, max_h), |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(max_h)
                        .show(ui, |ui| {
                            ui.set_width(CARD_W);
                            ui.spacing_mut().item_spacing.y = 0.0;
                            picked = self.lock_body(ui, why, has_work, [app, google, github], dark);
                        });
                });
            });
        picked
    }

    fn lock_body(
        &mut self,
        ui: &mut egui::Ui,
        why: Lock,
        has_work: bool,
        art: [egui::TextureId; 3],
        dark: bool,
    ) -> Option<Action> {
        use egui::RichText;
        let mut picked = None;
        // Quiet text: egui's own weak colour is under 4.5:1 on the card.
        let quiet = if dark { rgb(0xA8A8A8) } else { rgb(0x5F6368) };
        let (key, warn) = match why {
            Lock::SignedOut => ("account.lock_signed_out", false),
            Lock::Expired => ("account.lock_expired", false),
            Lock::Revoked => ("account.lock_revoked", true),
        };
        ui.vertical_centered(|ui| {
            ui.add(egui::Image::new((art[0], egui::vec2(56.0, 56.0))));
            ui.add_space(16.0);
            ui.label(RichText::new(t("account.lock_title")).size(22.0).strong());
            ui.add_space(6.0);
            let msg = RichText::new(t(key));
            // Amber 8A4B00 on white and FFB454 on dark gray both pass 4.5:1.
            let msg = match (warn, dark) {
                (false, _) => msg.color(quiet),
                (true, true) => msg.color(rgb(0xFFB454)),
                (true, false) => msg.color(rgb(0x8A4B00)),
            };
            ui.add(egui::Label::new(msg).halign(egui::Align::Center));
        });
        ui.add_space(24.0);
        ui.checkbox(&mut self.consent, t("account.consent"));
        ui.add_space(4.0);
        // Under the checkbox's text, not its box.
        let indent = ui.spacing().icon_width + ui.spacing().icon_spacing;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(indent);
            let link = ui
                .link(t("account.privacy_link"))
                .on_hover_text(t("account.privacy"));
            if link.clicked()
                && let Some(c) = &self.cfg
            {
                // Best effort: without a browser the link has nowhere to go.
                let _ = acct::open_browser(&format!("{}/privacy", c.url));
            }
        });
        ui.add_space(20.0);
        let waiting = self.logging_in.is_some();
        let can = self.consent && !waiting && self.store.is_some();
        if waiting {
            // As tall as the two buttons, so the card does not jump.
            ui.allocate_ui_with_layout(
                egui::vec2(CARD_W, 2.0 * BUTTON_H + 12.0),
                egui::Layout::top_down(egui::Align::Center),
                |ui| {
                    ui.set_min_height(2.0 * BUTTON_H + 12.0);
                    ui.add_space(6.0);
                    ui.add(egui::Spinner::new().size(24.0));
                    ui.add_space(8.0);
                    ui.label(t("account.waiting"));
                    ui.add_space(8.0);
                    if ui.button(t("dialog.cancel")).clicked() {
                        self.logging_in = None;
                    }
                },
            );
        } else {
            let (google, github) = sign_in_buttons(ui, can, dark, art);
            if google {
                self.start_login(ui.ctx(), Provider::Google);
            } else if github {
                self.start_login(ui.ctx(), Provider::GitHub);
            }
        }
        if let Some(e) = self.login_error.as_ref().or(self.store_error.as_ref()) {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                let red = if dark { rgb(0xF2B8B5) } else { rgb(0xB3261E) };
                ui.add(egui::Label::new(RichText::new(e).color(red)).halign(egui::Align::Center));
            });
        }
        if has_work {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(t("account.keep_data")).small().color(quiet));
            });
            ui.add_space(8.0);
            // Columns take the room they are given: give them one row.
            let row = egui::vec2(CARD_W, ui.spacing().interact_size.y);
            ui.allocate_ui(row, |ui| {
                ui.columns(2, |c| {
                    let right = egui::Layout::right_to_left(egui::Align::Center);
                    if c[0]
                        .with_layout(right, |ui| ui.button(t("menu.save")))
                        .inner
                        .clicked()
                    {
                        picked = Some(Action::Save);
                    }
                    let left = egui::Layout::left_to_right(egui::Align::Center);
                    if c[1]
                        .with_layout(left, |ui| ui.button(t("menu.export")))
                        .inner
                        .clicked()
                    {
                        picked = Some(Action::Export);
                    }
                });
            });
        }
        picked
    }

    /// The textures of the lock screen: app icon, Google, GitHub. The logos are
    /// drawn at the physical pixel size and again when it or the text colour changes.
    fn art(
        &mut self,
        ctx: &egui::Context,
        px: usize,
        mono: egui::Color32,
    ) -> (egui::TextureId, egui::TextureId, egui::TextureId) {
        if self.art.as_ref().is_none_or(|a| a.key != (px, mono)) {
            let app = self.art.take().map_or_else(
                || {
                    let i = crate::app_icon();
                    let img = egui::ColorImage::from_rgba_unmultiplied(
                        [i.width as usize, i.height as usize],
                        &i.rgba,
                    );
                    let opts = egui::TextureOptions::LINEAR
                        .with_mipmap_mode(Some(egui::TextureFilter::Linear));
                    ctx.load_texture("lock_app_icon", img, opts)
                },
                |a| a.app,
            );
            let logo = |name, l| {
                let img = icons::logo_image(l, px, mono);
                ctx.load_texture(name, img, egui::TextureOptions::LINEAR)
            };
            self.art = Some(LockArt {
                key: (px, mono),
                app,
                google: logo("lock_google", icons::Logo::Google),
                github: logo("lock_github", icons::Logo::GitHub),
            });
        }
        let a = self.art.as_ref().expect("just built");
        (a.app.id(), a.google.id(), a.github.id())
    }

    /// A login in flight and an error shown, for the lock screen pictures.
    #[cfg(test)]
    pub fn fake(&mut self, waiting: bool, error: Option<&str>) {
        self.logging_in = waiting.then_some(0);
        self.login_error = error.map(Into::into);
    }

    /// Help > Account.
    pub fn account_window(&mut self, ctx: &egui::Context) {
        if !self.window {
            return;
        }
        let mut open = true;
        egui::Window::new(t("account.title"))
            .id(egui::Id::NULL.with("account_window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                if self.cfg.is_none() {
                    ui.label(t("account.not_configured"));
                } else {
                    self.account_body(ctx, ui);
                }
            });
        if !open {
            self.window = false;
        }
    }

    fn account_body(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let Status::Valid(licence) = self.status.clone() else {
            ui.label(t("account.lock_signed_out"));
            return;
        };
        egui::Grid::new("account_rows").show(ui, |ui| {
            if let Some(email) = self.email() {
                ui.label(t("account.email"));
                ui.label(email);
                ui.end_row();
            }
            ui.label(t("account.plan"));
            ui.label(&licence.plan);
            ui.end_row();
            ui.label(t("account.valid_until"));
            ui.label(date(licence.exp));
            ui.end_row();
        });
        ui.separator();
        ui.strong(t("account.devices"));
        let mut revoke = None;
        match &self.devices {
            // A failed fetch shows its error below, not an endless "working".
            None if self.busy => {
                ui.label(t("account.busy"));
            }
            None => {}
            Some(list) => {
                for d in list {
                    ui.horizontal(|ui| {
                        ui.label(format!("{} ({})", d.name, date(d.last_seen)));
                        if d.current {
                            ui.label(t("account.device_here"));
                        } else if ui
                            .add_enabled(!self.busy, egui::Button::new(t("account.device_signout")))
                            .clicked()
                        {
                            revoke = Some(d.device_id.clone());
                        }
                    });
                }
            }
        }
        if let Some(id) = revoke {
            self.busy = true;
            self.spawn(ctx, move |c, s| {
                Msg::Revoked(acct::revoke_device(c, s, &id))
            });
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.busy, egui::Button::new(t("account.export")))
                .clicked()
            {
                self.busy = true;
                self.spawn(ctx, |c, s| Msg::Export(acct::export(c, s)));
            }
            if ui.button(t("account.signout")).clicked() {
                self.sign_out();
            }
        });
        if self.busy {
            ui.label(t("account.busy"));
        }
        if let Some(e) = &self.window_error {
            ui.colored_label(crate::theme::colors(ui).error, e);
        }
        ui.separator();
        ui.strong(t("account.delete"));
        let word = self.confirm_word().unwrap_or_default();
        ui.label(tf("account.delete_warn", &[&word]));
        ui.text_edit_singleline(&mut self.delete_typed);
        let typed = !word.is_empty() && self.delete_typed.trim() == word;
        if ui
            .add_enabled(
                typed && !self.busy,
                egui::Button::new(t("account.delete_confirm")),
            )
            .clicked()
        {
            self.busy = true;
            self.spawn(ctx, |c, s| {
                // `delete_account` clears the local state itself; `logout` makes it explicit.
                let r = acct::delete_account(c, s).and_then(|()| acct::logout(s));
                Msg::Deleted(r)
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn licence(exp: u64) -> Status {
        Status::Valid(Licence {
            sub: "acc".into(),
            dev: "dev".into(),
            plan: "free".into(),
            iat: 0,
            exp,
        })
    }

    const NOW: u64 = 1_000_000;

    #[test]
    fn gate_follows_the_status() {
        assert_eq!(
            Gate::from(&Status::SignedOut, NOW),
            Gate::Locked(Lock::SignedOut)
        );
        assert_eq!(
            Gate::from(&Status::Expired, NOW),
            Gate::Locked(Lock::Expired)
        );
        assert_eq!(
            Gate::from(&Status::Revoked, NOW),
            Gate::Locked(Lock::Revoked)
        );
        assert_eq!(Gate::from(&licence(NOW + 7 * 86400), NOW), Gate::Open);
        // Exactly 2 days is not yet "under 2 days".
        assert_eq!(Gate::from(&licence(NOW + 2 * 86400), NOW), Gate::Open);
    }

    #[test]
    fn the_warning_counts_whole_days_upward() {
        assert_eq!(
            Gate::from(&licence(NOW + 2 * 86400 - 1), NOW),
            Gate::Warn(2)
        );
        assert_eq!(Gate::from(&licence(NOW + 86400), NOW), Gate::Warn(1));
        assert_eq!(Gate::from(&licence(NOW + 1), NOW), Gate::Warn(1));
    }

    #[test]
    fn a_licence_that_ran_out_while_the_app_was_open_locks() {
        assert_eq!(Gate::from(&licence(NOW), NOW), Gate::Locked(Lock::Expired));
        assert_eq!(
            Gate::from(&licence(NOW - 5), NOW),
            Gate::Locked(Lock::Expired)
        );
    }

    #[test]
    fn refresh_results_merge_into_the_status() {
        let good = licence(NOW + 100);
        let newer = licence(NOW + 900);
        assert_eq!(merge_refresh(&good, Ok(newer.clone())), newer);
        // Offline: keep what we have, locked or not.
        assert_eq!(merge_refresh(&good, Err(Error::Network)), good);
        assert_eq!(
            merge_refresh(&Status::Expired, Err(Error::Network)),
            Status::Expired
        );
        // Revoked by the server wins.
        assert_eq!(merge_refresh(&good, Ok(Status::Revoked)), Status::Revoked);
        // No refresh token to renew with: the licence still counts until it ends.
        assert_eq!(merge_refresh(&good, Ok(Status::SignedOut)), good);
        assert_eq!(
            merge_refresh(&Status::Expired, Ok(Status::SignedOut)),
            Status::SignedOut
        );
    }

    #[test]
    fn the_device_name_is_os_and_user() {
        assert_eq!(
            device_name_from("macos", Some("akmal")),
            "macos \u{b7} akmal"
        );
        assert_eq!(device_name_from("linux", None), "linux");
        assert_eq!(device_name_from("linux", Some("")), "linux");
        assert!(device_name().starts_with(std::env::consts::OS));
    }

    #[test]
    fn dates_are_civil_utc() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(951_782_400), "2000-02-29");
        assert_eq!(date(1_798_675_199), "2026-12-30");
        assert_eq!(date(1_798_675_200), "2026-12-31");
        assert_eq!(date(1_798_761_600), "2027-01-01");
    }

    #[test]
    fn without_settings_there_is_no_gate() {
        let a = Account::off();
        assert!(!a.configured());
        assert_eq!(a.gate(), Gate::Open);
        assert!(!a.locked());
    }
}
