//! WangunGIS account client (ADR-015). See SPEC.md.

mod client;
mod config;
mod error;
mod http;
mod login;
mod store;
mod token;

pub use client::{
    Device, Status, delete_account, devices, export, logout, peek_status, refresh, revoke_device,
    status, unix_now,
};
pub use config::Config;
pub use error::{Error, VerifyError};
pub use login::{Provider, login};
pub use store::Store;
pub use token::{Licence, verify};

/// Opens the system browser without waiting for it. Pass this as the `open` argument of `login`.
// ponytail: no WSL handling (xdg-open may be missing there); no browser choice.
pub fn open_browser(url: &str) -> std::io::Result<()> {
    use std::process::Command;
    if !config::safe_url(url) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "url must be http(s) without whitespace, quotes or control characters",
        ));
    }
    let mut cmd;
    if cfg!(target_os = "macos") {
        cmd = Command::new("open");
        cmd.arg(url);
    } else if cfg!(target_os = "windows") {
        // Not `cmd /c start`: `&` in the URL would split the command.
        cmd = Command::new("rundll32");
        cmd.args(["url.dll,FileProtocolHandler", url]);
    } else {
        cmd = Command::new("xdg-open");
        cmd.arg(url);
    }
    cmd.spawn().map(drop)
}

/// GET through the same agent as the real calls. For the ignored TLS smoke test.
#[doc(hidden)]
pub fn http_smoke(url: &str) -> Result<(u16, String), Error> {
    http::call(url, http::Verb::Get, None)
}
