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

impl Config {
    /// `keys_str` is `kid:b64url(32-byte key)`, comma-separated.
    pub fn parse(url: &str, keys_str: &str) -> Result<Config, Error> {
        let url = url.trim().trim_end_matches('/');
        if !(url.starts_with("https://") || url.starts_with("http://")) || url.len() < 9 {
            return Err(Error::Config(
                "url must start with http:// or https://".into(),
            ));
        }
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
