//! The account gate (ADR-015): what the app does with the licence the `account`
//! crate checks. The crate has no UI and no timers; this is both.
//! Without build settings (`Config::from_build` is `None`) there is no gate at all.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use eframe::egui;
use wangungis_account::{self as acct, Config, Device, Error, Licence, Provider, Status, Store};
use wangungis_i18n::{t, tf};

use crate::menu::Action;

/// Seconds between refreshes while the app stays open.
const REFRESH_EVERY: f64 = 24.0 * 3600.0;
/// Seconds between refresh tries while the licence has run out.
const RETRY_LOCKED: f64 = 300.0;
/// The warning starts when less than this is left of the licence.
const WARN_SECS: u64 = 2 * 86400;
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);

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
            let _ = acct::logout(s);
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
    /// saving and exporting always work (ADR-015).
    pub fn lock_window(&mut self, ctx: &egui::Context) -> Option<Action> {
        let Gate::Locked(why) = self.gate() else {
            return None;
        };
        let mut picked = None;
        egui::Modal::new(egui::Id::NULL.with("account_lock")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading(t("account.lock_title"));
            let (key, warn) = match why {
                Lock::SignedOut => ("account.lock_signed_out", false),
                Lock::Expired => ("account.lock_expired", false),
                Lock::Revoked => ("account.lock_revoked", true),
            };
            if warn {
                ui.colored_label(egui::Color32::from_rgb(200, 120, 0), t(key));
            } else {
                ui.label(t(key));
            }
            ui.separator();
            ui.label(t("account.privacy"));
            if ui.link(t("account.privacy_link")).clicked()
                && let Some(c) = &self.cfg
            {
                // Best effort: without a browser the link has nowhere to go.
                let _ = acct::open_browser(&format!("{}/privacy", c.url));
            }
            ui.checkbox(&mut self.consent, t("account.consent"));
            let waiting = self.logging_in.is_some();
            let can = self.consent && !waiting && self.store.is_some();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(can, egui::Button::new(t("account.sign_google")))
                    .clicked()
                {
                    self.start_login(ctx, Provider::Google);
                }
                if ui
                    .add_enabled(can, egui::Button::new(t("account.sign_github")))
                    .clicked()
                {
                    self.start_login(ctx, Provider::GitHub);
                }
            });
            if waiting {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t("account.waiting"));
                    if ui.button(t("dialog.cancel")).clicked() {
                        self.logging_in = None;
                    }
                });
            }
            if let Some(e) = self.login_error.as_ref().or(self.store_error.as_ref()) {
                ui.colored_label(egui::Color32::RED, e);
            }
            ui.separator();
            ui.label(t("account.keep_data"));
            ui.horizontal(|ui| {
                if ui.button(t("menu.save")).clicked() {
                    picked = Some(Action::Save);
                }
                if ui.button(t("menu.export")).clicked() {
                    picked = Some(Action::Export);
                }
            });
        });
        picked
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
            ui.colored_label(egui::Color32::RED, e);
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
