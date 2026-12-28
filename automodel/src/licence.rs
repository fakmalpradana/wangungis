//! The sign-in check of official builds (ADR-015). The tool reads the licence the
//! app saved and never writes, asks the keychain or goes online. A build without
//! account settings has no check.

use std::path::{Path, PathBuf};

use wangungis_account::{Config, Status, peek_status, unix_now};

const SIGN_IN: &str = "wangungis-automodel needs a signed-in WangunGIS on this computer: \
                       open WangunGIS and sign in, then run this command again.";
const EXPIRED: &str = "Your WangunGIS sign-in has expired: \
                       open WangunGIS and sign in, then run this command again.";

/// Whether the tool may run: `cfg` is `None` in builds without account settings,
/// `dir` is the user folder (`~/.wangungis`).
pub fn check(cfg: Option<&Config>, dir: Option<&Path>, now: u64) -> Result<(), &'static str> {
    let Some(cfg) = cfg else { return Ok(()) };
    match dir.map(|dir| peek_status(cfg, dir, now)) {
        Some(Status::Valid(_)) => Ok(()),
        Some(Status::Expired) => Err(EXPIRED),
        _ => Err(SIGN_IN),
    }
}

/// `check` for this build, this user and the present time.
pub fn require() -> Result<(), &'static str> {
    // The same folder the app uses (`user_dir` in `ui`).
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    let dir = home.map(|h| PathBuf::from(h).join(".wangungis"));
    check(Config::from_build().as_ref(), dir.as_deref(), unix_now())
}
