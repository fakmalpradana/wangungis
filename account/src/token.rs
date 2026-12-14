use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;

use crate::error::VerifyError;

/// Verified licence claims (PROTOCOL.md, "Licence token").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Licence {
    pub sub: String,
    pub dev: String,
    pub plan: String,
    pub iat: u64,
    pub exp: u64,
}

#[derive(Deserialize)]
struct Head {
    v: u64,
    kid: String,
}

#[derive(Deserialize)]
struct Body {
    sub: String,
    dev: String,
    plan: String,
    iat: u64,
    exp: u64,
}

/// Checks a token offline. Order: shape, key id, signature, version, device, expiry.
/// `now` must already pass through the clock guard. Never panics.
pub fn verify(
    token: &str,
    keys: &[(String, VerifyingKey)],
    device_id: &str,
    now: u64,
) -> Result<Licence, VerifyError> {
    let (p, s) = token.split_once('.').ok_or(VerifyError::Malformed)?;
    if s.contains('.') {
        return Err(VerifyError::Malformed);
    }
    let payload = URL_SAFE_NO_PAD
        .decode(p)
        .map_err(|_| VerifyError::Malformed)?;
    let sig = URL_SAFE_NO_PAD
        .decode(s)
        .map_err(|_| VerifyError::Malformed)?;
    let sig = Signature::from_slice(&sig).map_err(|_| VerifyError::Malformed)?;
    let head: Head = serde_json::from_slice(&payload).map_err(|_| VerifyError::Malformed)?;
    let key = keys
        .iter()
        .find(|(kid, _)| *kid == head.kid)
        .map(|(_, k)| k)
        .ok_or(VerifyError::UnknownKey)?;
    key.verify_strict(&payload, &sig)
        .map_err(|_| VerifyError::BadSignature)?;
    if head.v != 1 {
        return Err(VerifyError::Version);
    }
    let b: Body = serde_json::from_slice(&payload).map_err(|_| VerifyError::Malformed)?;
    if b.dev != device_id {
        return Err(VerifyError::WrongDevice);
    }
    if now >= b.exp {
        return Err(VerifyError::Expired);
    }
    Ok(Licence {
        sub: b.sub,
        dev: b.dev,
        plan: b.plan,
        iat: b.iat,
        exp: b.exp,
    })
}
