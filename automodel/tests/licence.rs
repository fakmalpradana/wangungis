//! The sign-in check against licences signed with a test key.

use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ed25519_dalek::{Signer, SigningKey};
use wangungis_account::Config;
use wangungis_automodel::licence::check;

const DEV: &str = "6f1c1e0a-1111-4222-8333-444455556666";
const NOW: u64 = 1_800_000_000;

fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn config() -> Config {
    let public = B64.encode(key(7).verifying_key().to_bytes());
    Config::parse("https://account.test", &format!("k1:{public}")).unwrap()
}

fn token(seed: u8, dev: &str, exp: u64) -> String {
    let payload = format!(
        r#"{{"v":1,"kid":"k1","sub":"acc1","dev":"{dev}","plan":"free","iat":{},"exp":{exp}}}"#,
        NOW - 60
    );
    let sig = key(seed).sign(payload.as_bytes()).to_bytes();
    format!("{}.{}", B64.encode(payload), B64.encode(sig))
}

/// A user folder that goes away with the test; not created by `new`.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let path = std::env::temp_dir().join(format!("wg-licence-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        Dir(path)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::create_dir_all(&self.0).unwrap();
        std::fs::write(self.0.join(name), text).unwrap();
    }

    fn signed_in(name: &str, token: &str) -> Dir {
        let dir = Dir::new(name);
        dir.write("device_id", DEV);
        dir.write("licence", token);
        dir
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .into_iter()
            .flatten()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(dir: &Path, now: u64) -> Result<(), &'static str> {
    check(Some(&config()), Some(dir), now)
}

fn refused(result: Result<(), &'static str>, start: &str) {
    let message = result.unwrap_err();
    assert!(message.starts_with(start), "{message}");
    assert!(message.contains("open WangunGIS and sign in"), "{message}");
}

const NOT_SIGNED_IN: &str = "wangungis-automodel needs a signed-in WangunGIS";
const EXPIRED: &str = "Your WangunGIS sign-in has expired";

#[test]
fn a_valid_licence_runs_and_nothing_is_written() {
    let dir = Dir::signed_in("valid", &token(7, DEV, NOW + 60));
    assert_eq!(run(&dir.0, NOW), Ok(()));
    assert_eq!(dir.files(), ["device_id", "licence"]);
}

#[test]
fn not_signed_in_is_refused_and_no_folder_is_made() {
    let dir = Dir::new("none");
    refused(run(&dir.0, NOW), NOT_SIGNED_IN);
    assert!(!dir.0.exists());
    refused(check(Some(&config()), None, NOW), NOT_SIGNED_IN);
    // The app has run but nobody is signed in (also after a revoked sign-in).
    dir.write("device_id", DEV);
    refused(run(&dir.0, NOW), NOT_SIGNED_IN);
    assert_eq!(dir.files(), ["device_id"]);
}

#[test]
fn an_expired_licence_has_its_own_message() {
    let dir = Dir::signed_in("expired", &token(7, DEV, NOW));
    refused(run(&dir.0, NOW), EXPIRED);
    assert_eq!(dir.files(), ["device_id", "licence"]);
}

#[test]
fn a_clock_set_back_reads_as_expired() {
    let dir = Dir::signed_in("clock", &token(7, DEV, NOW + 3600));
    dir.write("clock", &(NOW + 1000).to_string());
    refused(run(&dir.0, NOW), EXPIRED);
}

#[test]
fn damaged_and_foreign_licences_are_refused() {
    let good = token(7, DEV, NOW + 60);
    let other_device = token(7, "00000000-0000-4000-8000-000000000000", NOW + 60);
    let other_key = token(8, DEV, NOW + 60);
    for (name, text) in [
        ("junk", "not a token"),
        ("cut", &good[..good.len() - 4]),
        ("device", &other_device),
        ("key", &other_key),
    ] {
        let dir = Dir::signed_in(name, text);
        refused(run(&dir.0, NOW), NOT_SIGNED_IN);
    }
    // A licence without a device id, and a damaged one: neither is replaced.
    let dir = Dir::new("noid");
    dir.write("licence", &good);
    refused(run(&dir.0, NOW), NOT_SIGNED_IN);
    assert_eq!(dir.files(), ["licence"]);
    dir.write("device_id", "junk");
    refused(run(&dir.0, NOW), NOT_SIGNED_IN);
    assert_eq!(
        std::fs::read_to_string(dir.0.join("device_id")).unwrap(),
        "junk"
    );
}

#[test]
fn a_build_without_account_settings_needs_no_sign_in() {
    let dir = Dir::new("source");
    assert_eq!(check(None, Some(&dir.0), NOW), Ok(()));
    assert_eq!(check(None, None, NOW), Ok(()));
    assert!(!dir.0.exists());
}
