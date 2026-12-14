use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::error::Error;

const CLOCK_SLACK: u64 = 300;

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

    /// Random v4 UUID, created once.
    pub fn device_id(&self) -> Result<String, Error> {
        let path = self.dir.join("device_id");
        if let Some(s) = read_opt(&path)?
            && uuid::Uuid::parse_str(&s).is_ok()
        {
            return Ok(s);
        }
        let id = uuid::Uuid::new_v4().to_string();
        // Overwrites an empty or corrupt file.
        fs::write(&path, &id)?;
        Ok(id)
    }

    pub fn licence(&self) -> Result<Option<String>, Error> {
        read_opt(&self.dir.join("licence"))
    }

    pub fn set_licence(&self, token: &str) -> Result<(), Error> {
        fs::write(self.dir.join("licence"), token)?;
        Ok(())
    }

    pub fn clear_licence(&self) -> Result<(), Error> {
        remove_opt(&self.dir.join("licence"))
    }

    /// The account email the server returned at login; shown in the UI only.
    pub fn email(&self) -> Result<Option<String>, Error> {
        read_opt(&self.dir.join("email"))
    }

    pub fn set_email(&self, email: &str) -> Result<(), Error> {
        fs::write(self.dir.join("email"), email)?;
        Ok(())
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
        let max = self.max_seen();
        if sys_now.saturating_add(CLOCK_SLACK) < max {
            return u64::MAX;
        }
        if sys_now > max {
            let _ = fs::write(self.dir.join("clock"), sys_now.to_string());
        }
        sys_now
    }

    /// Sets the largest time seen to a server-signed time (`iat` of a fresh licence).
    /// Lets the guard recover after the clock was once set too far ahead.
    pub(crate) fn reset_clock(&self, server_now: u64) -> Result<(), Error> {
        fs::write(self.dir.join("clock"), server_now.to_string())?;
        Ok(())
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
            Secrets::Keychain => self
                .entry()?
                .set_password(token)
                .map_err(|e| Error::Io(e.to_string())),
            Secrets::File => write_secret_file(&self.dir.join("session"), token),
        }
    }

    pub fn clear_refresh_token(&self) -> Result<(), Error> {
        match self.secrets {
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            Secrets::Keychain => match self.entry()?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(e) => Err(Error::Io(e.to_string())),
            },
            Secrets::File => remove_opt(&self.dir.join("session")),
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn entry(&self) -> Result<keyring::Entry, Error> {
        keyring::Entry::new("wangungis", &self.device_id()?).map_err(|e| Error::Io(e.to_string()))
    }
}

fn write_secret_file(path: &Path, data: &str) -> Result<(), Error> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    // `mode` only applies on creation; fix a file that already existed.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(data.as_bytes())?;
    Ok(())
}
