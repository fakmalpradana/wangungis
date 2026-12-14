use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use crate::config::Config;
use crate::error::{Error, VerifyError};
use crate::http::{Verb, call, is_revoked, json, ok_body};
use crate::store::Store;
use crate::token::{Licence, verify};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    SignedOut,
    Valid(Licence),
    Expired,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Device {
    pub device_id: String,
    pub name: String,
    pub last_seen: u64,
    pub current: bool,
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Offline state from the stored licence. Any problem other than expiry reads as `SignedOut`.
pub fn status(cfg: &Config, store: &Store, sys_now: u64) -> Status {
    let (Ok(Some(token)), Ok(dev)) = (store.licence(), store.device_id()) else {
        return Status::SignedOut;
    };
    match verify(&token, &cfg.keys, &dev, store.guarded_now(sys_now)) {
        Ok(l) => Status::Valid(l),
        Err(VerifyError::Expired) => Status::Expired,
        Err(_) => Status::SignedOut,
    }
}

/// Verifies a licence from the server in memory. Uses the raw system clock: a fresh
/// token is the way out of a guarded clock.
pub(crate) fn check(
    cfg: &Config,
    store: &Store,
    token: &str,
    sys_now: u64,
) -> Result<Licence, Error> {
    Ok(verify(token, &cfg.keys, &store.device_id()?, sys_now)?)
}

/// Stores a verified licence and anchors the clock guard on local time (not `iat`, so a
/// steady client/server skew cannot lock the user out).
pub(crate) fn persist(store: &Store, token: &str, sys_now: u64) -> Result<(), Error> {
    store.set_licence(token)?;
    store.reset_clock(sys_now)
}

pub(crate) fn accept(
    cfg: &Config,
    store: &Store,
    token: &str,
    sys_now: u64,
) -> Result<Licence, Error> {
    let l = check(cfg, store, token, sys_now)?;
    persist(store, token, sys_now)?;
    Ok(l)
}

fn require_token(store: &Store) -> Result<String, Error> {
    store
        .refresh_token()?
        .ok_or(Error::Server("revoked".into()))
}

/// POST /licence/refresh. `Error::Network` means keep the offline status.
pub fn refresh(cfg: &Config, store: &Store, sys_now: u64) -> Result<Status, Error> {
    let Some(rt) = store.refresh_token()? else {
        return Ok(Status::SignedOut);
    };
    let body = serde_json::json!({ "refresh_token": rt }).to_string();
    let (code, text) = call(
        &format!("{}/licence/refresh", cfg.url),
        Verb::Post(Some(body)),
        None,
    )?;
    if is_revoked(code, &text) {
        logout(store)?;
        return Ok(Status::Revoked);
    }
    #[derive(Deserialize)]
    struct R {
        licence: String,
    }
    let r: R = json(&ok_body(code, text)?)?;
    accept(cfg, store, &r.licence, sys_now)?;
    Ok(status(cfg, store, sys_now))
}

pub fn devices(cfg: &Config, store: &Store) -> Result<Vec<Device>, Error> {
    let rt = require_token(store)?;
    let (code, text) = call(&format!("{}/devices", cfg.url), Verb::Get, Some(&rt))?;
    #[derive(Deserialize)]
    struct R {
        devices: Vec<Device>,
    }
    Ok(json::<R>(&ok_body(code, text)?)?.devices)
}

pub fn revoke_device(cfg: &Config, store: &Store, device_id: &str) -> Result<(), Error> {
    let rt = require_token(store)?;
    let body = serde_json::json!({ "device_id": device_id }).to_string();
    let (code, text) = call(
        &format!("{}/devices/revoke", cfg.url),
        Verb::Post(Some(body)),
        Some(&rt),
    )?;
    ok_body(code, text).map(drop)
}

/// Every stored field of the account, as the server's JSON text.
pub fn export(cfg: &Config, store: &Store) -> Result<String, Error> {
    let rt = require_token(store)?;
    let (code, text) = call(&format!("{}/account/export", cfg.url), Verb::Get, Some(&rt))?;
    ok_body(code, text)
}

/// Deletes the account on the server, then clears local state.
pub fn delete_account(cfg: &Config, store: &Store) -> Result<(), Error> {
    let rt = require_token(store)?;
    let (code, text) = call(
        &format!("{}/account/delete", cfg.url),
        Verb::Post(None),
        Some(&rt),
    )?;
    ok_body(code, text)?;
    logout(store)
}

/// Clears the local refresh token and licence only. The device stays registered server-side.
pub fn logout(store: &Store) -> Result<(), Error> {
    let a = store.clear_refresh_token();
    let b = store.clear_licence();
    let c = store.clear_email();
    a.and(b).and(c)
}
