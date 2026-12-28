use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::error::Error;

const CLOCK_SLACK: u64 = 300;
#[cfg(any(target_os = "macos", target_os = "windows"))]
const SERVICE: &str = "wangungis";

#[derive(Debug, Clone, Copy)]
enum Secrets {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    Keychain,
    File,
}

/// Local state under `~/.wangungis/` (the caller passes the directory).
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
    secrets: Secrets,
}

fn read_opt(path: &Path) -> Result<Option<String>, Error> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s.trim().to_string()).filter(|s| !s.is_empty())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn remove_opt(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

impl Store {
    /// Refresh token goes to the OS keychain on macOS and Windows, else to file `session`.
    pub fn open(dir: PathBuf) -> Result<Store, Error> {
        fs::create_dir_all(&dir)?;
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        let secrets = Secrets::Keychain;
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let secrets = Secrets::File;
        Ok(Store { dir, secrets })
    }

    /// Same as `open` but the refresh token always lives in a file. For tests.
    pub fn open_with_file_secrets(dir: PathBuf) -> Result<Store, Error> {
        fs::create_dir_all(&dir)?;
        Ok(Store {
            dir,
            secrets: Secrets::File,
        })
    }

    /// A store that only reads: nothing is created, the keychain is never used.
    pub(crate) fn existing(dir: &Path) -> Store {
        Store {
            dir: dir.to_path_buf(),
            secrets: Secrets::File,
        }
    }

    /// The stored device id, or `None` when it is missing or damaged. Never creates one.
    pub(crate) fn existing_device_id(&self) -> Option<String> {
        let text = read_opt(&self.dir.join("device_id")).ok()??;
        Some(uuid::Uuid::parse_str(&text).ok()?.hyphenated().to_string())
    }

    /// Random v4 UUID (lowercase, hyphenated), created once. A file that exists but does
    /// not hold a UUID is never replaced: that would orphan the licence and keychain entry.
    pub fn device_id(&self) -> Result<String, Error> {
        let path = self.dir.join("device_id");
        let id = uuid::Uuid::new_v4().to_string();
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        match opts.open(&path) {
            Ok(mut f) => {
                f.write_all(id.as_bytes())?;
                f.sync_all()?;
                return Ok(id);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        // Another process may have created the file and not written it yet.
        for _ in 0..10 {
            let text = fs::read_to_string(&path)?;
            if let Ok(u) = uuid::Uuid::parse_str(text.trim()) {
                return Ok(u.hyphenated().to_string());
            }
            if !text.trim().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Err(Error::Io(format!(
            "device_id file is damaged: {}",
            path.display()
        )))
    }

    pub fn licence(&self) -> Result<Option<String>, Error> {
        read_opt(&self.dir.join("licence"))
    }

    pub fn set_licence(&self, token: &str) -> Result<(), Error> {
        write_atomic(&self.dir.join("licence"), token)
    }

    pub fn clear_licence(&self) -> Result<(), Error> {
        remove_opt(&self.dir.join("licence"))
    }

    /// The account email the server returned at login; shown in the UI only.
    pub fn email(&self) -> Result<Option<String>, Error> {
        read_opt(&self.dir.join("email"))
    }

    pub fn set_email(&self, email: &str) -> Result<(), Error> {
        write_atomic(&self.dir.join("email"), email)
    }

    pub(crate) fn clear_email(&self) -> Result<(), Error> {
        remove_opt(&self.dir.join("email"))
    }

    fn max_seen(&self) -> u64 {
        read_opt(&self.dir.join("clock"))
            .ok()
            .flatten()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0)
    }

    /// Returns `sys_now`, or `u64::MAX` (every token expired) when the system clock is
    /// more than 300 s behind the largest time seen. Records `sys_now` as seen (best effort).
    pub fn guarded_now(&self, sys_now: u64) -> u64 {
        let now = self.checked_now(sys_now);
        if now != u64::MAX && now > self.max_seen() {
            let _ = write_atomic(&self.dir.join("clock"), &now.to_string());
        }
        now
    }

    /// `guarded_now` without recording anything.
    pub(crate) fn checked_now(&self, sys_now: u64) -> u64 {
        if sys_now.saturating_add(CLOCK_SLACK) < self.max_seen() {
            u64::MAX
        } else {
            sys_now
        }
    }

    /// Sets the largest time seen to the local time of a successful online check.
    /// Lets the guard recover after the clock was once set too far ahead.
    pub(crate) fn reset_clock(&self, sys_now: u64) -> Result<(), Error> {
        write_atomic(&self.dir.join("clock"), &sys_now.to_string())
    }

    pub fn refresh_token(&self) -> Result<Option<String>, Error> {
        match self.secrets {
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            Secrets::Keychain => match self.entry()?.get_password() {
                Ok(s) => Ok(Some(s)),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(e) => Err(Error::Io(e.to_string())),
            },
            Secrets::File => read_opt(&self.dir.join("session")),
        }
    }

    pub fn set_refresh_token(&self, token: &str) -> Result<(), Error> {
        match self.secrets {
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            Secrets::Keychain => {
                // An entry made by another build cannot be updated in place.
                #[cfg(target_os = "macos")]
                self.clear_refresh_token()?;
                self.entry()?
                    .set_password(token)
                    .map_err(|e| Error::Io(e.to_string()))
            }
            Secrets::File => write_atomic(&self.dir.join("session"), token),
        }
    }

    pub fn clear_refresh_token(&self) -> Result<(), Error> {
        match self.secrets {
            // macOS ties an entry to the binary that made it, so after an app update
            // `delete_credential`, which reads the secret first, is refused, and it hides
            // a failed delete. The system tool deletes without reading. No secret is passed.
            #[cfg(target_os = "macos")]
            Secrets::Keychain => {
                const NOT_FOUND: i32 = 44;
                let out = std::process::Command::new("/usr/bin/security")
                    .args(["delete-generic-password", "-s", SERVICE, "-a"])
                    .arg(self.device_id()?)
                    .output()?;
                if out.status.success() || out.status.code() == Some(NOT_FOUND) {
                    return Ok(());
                }
                // Not stdout: it describes the entry.
                let why = String::from_utf8_lossy(&out.stderr);
                Err(Error::Io(why.trim().to_string()))
            }
            #[cfg(target_os = "windows")]
            Secrets::Keychain => match self.entry()?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(e) => Err(Error::Io(e.to_string())),
            },
            Secrets::File => remove_opt(&self.dir.join("session")),
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn entry(&self) -> Result<keyring::Entry, Error> {
        keyring::Entry::new(SERVICE, &self.device_id()?).map_err(|e| Error::Io(e.to_string()))
    }
}

/// Temp file in the same directory (mode 0600 on unix), `sync_all`, then rename over `path`.
fn write_atomic(path: &Path, data: &str) -> Result<(), Error> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("f");
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", uuid::Uuid::new_v4()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let res = (|| -> io::Result<()> {
        let mut f = opts.open(&tmp)?;
        f.write_all(data.as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    Ok(res?)
}
