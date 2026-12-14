use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

use crate::error::Error;

pub(crate) const TIMEOUT: Duration = Duration::from_secs(15);

/// Agent with an explicit `ring` crypto provider; no process-global default is installed.
// rustls 0.23.48 deprecates the ring provider only for lacking post-quantum key exchange;
// classic X25519 is enough for our own server, and ring avoids the C toolchain of aws-lc.
#[allow(deprecated)]
pub(crate) fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        // A replayed POST body would leak the refresh token or PKCE verifier.
        .max_redirects(0)
        .tls_config(tls)
        .build()
        .into()
}

pub(crate) enum Verb {
    Get,
    /// POST with an optional JSON body.
    Post(Option<String>),
}

/// One request, 15 s total timeout. Returns `(status, body)`; HTTP error statuses are not errors here.
pub(crate) fn call(url: &str, verb: Verb, bearer: Option<&str>) -> Result<(u16, String), Error> {
    let agent = agent();
    let auth = bearer.map(|t| format!("Bearer {t}"));
    let sent = match verb {
        Verb::Get => {
            let mut r = agent.get(url);
            if let Some(a) = &auth {
                r = r.header("Authorization", a);
            }
            r.call()
        }
        Verb::Post(body) => {
            let mut r = agent.post(url);
            if let Some(a) = &auth {
                r = r.header("Authorization", a);
            }
            match body {
                Some(b) => r.header("Content-Type", "application/json").send(b),
                None => r.send_empty(),
            }
        }
    };
    let mut resp = sent.map_err(|_| Error::Network)?;
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .read_to_string()
        .map_err(|_| Error::Network)?;
    if (300..400).contains(&status) {
        return Err(Error::Server(format!("http_{status}")));
    }
    Ok((status, text))
}

/// True only for a 401 whose JSON body is `{"error":"revoked"}`.
pub(crate) fn is_revoked(status: u16, body: &str) -> bool {
    status == 401 && serde_json::from_str::<ErrBody>(body).is_ok_and(|b| b.error == "revoked")
}

#[derive(Deserialize)]
struct ErrBody {
    error: String,
}

/// Turns a non-2xx answer into `Error::Server(code)`.
pub(crate) fn server_error(status: u16, body: &str) -> Error {
    let code = serde_json::from_str::<ErrBody>(body)
        .map(|b| b.error)
        .unwrap_or_else(|_| format!("http_{status}"));
    Error::Server(code)
}

/// Success body, or the server error.
pub(crate) fn ok_body(status: u16, body: String) -> Result<String, Error> {
    if (200..300).contains(&status) {
        Ok(body)
    } else {
        Err(server_error(status, &body))
    }
}

pub(crate) fn json<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, Error> {
    serde_json::from_str(body).map_err(|_| Error::Server("bad_response".into()))
}
