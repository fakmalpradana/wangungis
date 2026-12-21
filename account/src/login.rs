use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::client::{check, clear_session, persist, session_lock, unix_now};
use crate::config::Config;
use crate::error::Error;
use crate::http::{Verb, call, json, ok_body};
use crate::store::Store;
use crate::token::Licence;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Google,
    GitHub,
}

impl Provider {
    fn name(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::GitHub => "github",
        }
    }
}

const PAGE: &str = "<!doctype html><meta charset=utf-8><title>WangunGIS</title>\
<p>Selesai. Kamu bisa menutup tab ini dan kembali ke WangunGIS.</p>\
<p>Done. You can close this tab and return to WangunGIS.</p>";

const ERROR_PAGE: &str = "<!doctype html><meta charset=utf-8><title>WangunGIS</title>\
<p>Masuk dibatalkan atau gagal. Kembali ke WangunGIS.</p>\
<p>Sign-in was cancelled or failed. Return to WangunGIS.</p>";

fn random_b64(uuids: usize) -> String {
    let mut bytes = Vec::with_capacity(16 * uuids);
    for _ in 0..uuids {
        bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    }
    URL_SAFE_NO_PAD.encode(bytes)
}

fn pct_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (b[i], hex) {
            (b'%', Some(v)) => {
                out.push(v);
                i += 3;
            }
            (b'+', _) => {
                out.push(b' ');
                i += 1;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Longest a single connection may take to send its request head.
const CONN_READ: Duration = Duration::from_secs(5);

/// Reads the request head and returns `(path, query)` of a GET, or `None`.
/// The whole read is bounded by `deadline`, not each `read`.
fn read_request(stream: &mut TcpStream, deadline: Instant) -> Option<(String, String)> {
    stream.set_nonblocking(false).ok()?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    // Read the whole head so closing the socket does not reset the browser's connection.
    while buf.len() < 8192 && !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        stream.set_read_timeout(Some(left)).ok()?;
        match stream.read(&mut chunk) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    let head = String::from_utf8_lossy(&buf);
    let line = head.lines().next()?;
    let mut parts = line.split(' ');
    let (method, target) = (parts.next()?, parts.next()?);
    if method != "GET" {
        return None;
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    Some((path.to_string(), query.to_string()))
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let msg = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
    let _ = stream.write_all(msg.as_bytes());
}

fn param(query: &str, name: &str) -> Option<String> {
    query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| pct_decode(v))
}

/// Waits for `GET /callback` carrying our `state`. Other paths get 404 and a wrong or
/// missing `state` gets 400; both keep waiting. Returns the raw query.
fn wait_callback(listener: &TcpListener, deadline: Instant, state: &str) -> Result<String, Error> {
    listener.set_nonblocking(true)?;
    loop {
        if Instant::now() >= deadline {
            return Err(Error::Timeout);
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let conn_deadline = deadline.min(Instant::now() + CONN_READ);
                match read_request(&mut stream, conn_deadline) {
                    Some((path, query)) if path == "/callback" => {
                        if param(&query, "state").as_deref() != Some(state) {
                            respond(&mut stream, "400 Bad Request", "");
                            continue;
                        }
                        let page = if param(&query, "error").is_some() {
                            ERROR_PAGE
                        } else {
                            PAGE
                        };
                        respond(&mut stream, "200 OK", page);
                        return Ok(query);
                    }
                    _ => respond(&mut stream, "404 Not Found", ""),
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// Browser login with PKCE over a loopback redirect (RFC 8252).
/// The caller shows the privacy notice and gets consent before calling this;
/// `consent_transfer: true` is sent to the server.
pub fn login(
    cfg: &Config,
    store: &Store,
    provider: Provider,
    device_name: &str,
    open: impl FnOnce(&str) -> io::Result<()>,
    timeout: Duration,
) -> Result<Licence, Error> {
    let deadline = Instant::now() + timeout;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let redirect = format!(
        "http://127.0.0.1:{}/callback",
        listener.local_addr()?.port()
    );
    let verifier = random_b64(2);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = random_b64(1);
    let url = format!(
        "{}/auth/start?provider={}&redirect_uri={}&code_challenge={challenge}&code_challenge_method=S256&state={state}",
        cfg.url,
        provider.name(),
        pct_encode(&redirect),
    );
    open(&url)?;

    let query = wait_callback(&listener, deadline, &state)?;
    if let Some(e) = param(&query, "error") {
        return Err(if e == "access_denied" {
            Error::Denied
        } else {
            Error::Server(e)
        });
    }
    let code = param(&query, "code").ok_or_else(|| Error::Server("missing_code".into()))?;

    let body = serde_json::json!({
        "code": code,
        "code_verifier": verifier,
        "device_id": store.device_id()?,
        "device_name": device_name,
        "consent_transfer": true,
    })
    .to_string();
    let (status, text) = call(
        &format!("{}/auth/token", cfg.url),
        Verb::Post(Some(body)),
        None,
    )?;
    #[derive(Deserialize)]
    struct R {
        refresh_token: String,
        licence: String,
        #[serde(default)]
        email: Option<String>,
    }
    let r: R = json(&ok_body(status, text)?)?;
    let now = unix_now();
    let licence = check(cfg, store, &r.licence, now)?;
    // Refresh token first: a licence without one would read as signed in but never refresh.
    let _lock = session_lock();
    let saved = store
        .set_refresh_token(&r.refresh_token)
        .and_then(|()| persist(store, &r.licence, now));
    if let Err(e) = saved {
        let _ = clear_session(store);
        return Err(e);
    }
    if let Some(email) = &r.email {
        // Display only: a failure here must not undo a good sign-in.
        let _ = store.set_email(email);
    }
    Ok(licence)
}
