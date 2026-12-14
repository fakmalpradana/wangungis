use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::VerifyingKey;

use crate::error::Error;

/// Account service address and the licence public keys (`kid`, key).
#[derive(Debug, Clone)]
pub struct Config {
    /// Base URL without trailing slash.
    pub url: String,
    pub keys: Vec<(String, VerifyingKey)>,
}

/// `http(s)://` URL with no whitespace, quote or control char (it is handed to the OS opener).
pub(crate) fn safe_url(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && !url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '`'))
}

/// Base URL rule: https, or http only for a loopback host. No trailing slash, userinfo, query.
fn check_base_url(url: &str) -> Result<(), Error> {
    let bad = |m: &str| Err(Error::Config(m.into()));
    if !safe_url(url) {
        return bad(
            "url must start with http:// or https:// and contain no whitespace, quotes or control characters",
        );
    }
    if url.ends_with('/') {
        return bad("url must not end with a slash");
    }
    let (https, rest) = match url.strip_prefix("https://") {
        Some(r) => (true, r),
        None => (false, &url["http://".len()..]),
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || rest.contains(['?', '#']) || authority.contains('@') {
        return bad("url has no host, or has userinfo, query or fragment");
    }
    let host = if authority.starts_with('[') {
        authority.split_inclusive(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    if !https && !matches!(host, "127.0.0.1" | "[::1]" | "localhost") {
        return bad("http:// is allowed only for 127.0.0.1, [::1] and localhost");
    }
    Ok(())
}

impl Config {
    /// `keys_str` is `kid:b64url(32-byte key)`, comma-separated.
    pub fn parse(url: &str, keys_str: &str) -> Result<Config, Error> {
        check_base_url(url)?;
        let mut keys = Vec::new();
        for item in keys_str.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let (kid, b64) = item
                .split_once(':')
                .ok_or_else(|| Error::Config("key must be kid:base64url".into()))?;
            let bytes: [u8; 32] = URL_SAFE_NO_PAD
                .decode(b64)
                .ok()
                .and_then(|v| v.try_into().ok())
                .ok_or_else(|| Error::Config(format!("key {kid} is not 32 bytes of base64url")))?;
            let key = VerifyingKey::from_bytes(&bytes)
                .map_err(|_| Error::Config(format!("key {kid} is not a valid public key")))?;
            keys.push((kid.to_string(), key));
        }
        if keys.is_empty() {
            return Err(Error::Config("no licence key".into()));
        }
        Ok(Config {
            url: url.to_string(),
            keys,
        })
    }

    /// Build-time configuration; `None` when either variable is missing, empty or invalid.
    pub fn from_build() -> Option<Config> {
        let url = option_env!("WANGUNGIS_ACCOUNT_URL")?;
        let keys = option_env!("WANGUNGIS_LICENCE_PUBKEY")?;
        Config::parse(url, keys).ok()
    }
}
