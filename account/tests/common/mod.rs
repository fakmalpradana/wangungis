#![allow(dead_code)]
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};
use wangungis_account::Config;

pub const DEV: &str = "6f1c1e0a-1111-4222-8333-444455556666";

pub fn signing_key() -> SigningKey {
    SigningKey::from_bytes(&[7u8; 32])
}

pub fn keys() -> Vec<(String, VerifyingKey)> {
    vec![("k1".into(), signing_key().verifying_key())]
}

pub fn token_with(sk: &SigningKey, kid: &str, v: u64, dev: &str, iat: u64, exp: u64) -> String {
    let payload = format!(
        r#"{{"v":{v},"kid":"{kid}","sub":"acc1","dev":"{dev}","plan":"free","iat":{iat},"exp":{exp}}}"#
    );
    let sig = sk.sign(payload.as_bytes()).to_bytes();
    format!("{}.{}", B64.encode(payload), B64.encode(sig))
}

pub fn token(dev: &str, iat: u64, exp: u64) -> String {
    token_with(&signing_key(), "k1", 1, dev, iat, exp)
}

pub fn tmp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("wangungis-account-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub fn now() -> u64 {
    wangungis_account::unix_now()
}

/// State of the mock server.
#[derive(Default)]
pub struct Mock {
    pub challenge: Mutex<String>,
    pub revoked: Mutex<bool>,
    pub device: Mutex<String>,
    pub token_bodies: Mutex<Vec<String>>,
    /// When set, `/licence/refresh` answers this `(status, body)`.
    pub refresh_reply: Mutex<Option<(u16, String)>>,
    /// Runs once while a `/licence/refresh` request waits for its answer.
    pub during_refresh: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

/// Plain-HTTP stand-in for the Worker. Serves `/auth/token`, `/licence/refresh`, `/devices`.
pub fn spawn_mock() -> (Config, Arc<Mock>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let pubkey = B64.encode(signing_key().verifying_key().to_bytes());
    let cfg = Config::parse(&url, &format!("k1:{pubkey}")).unwrap();
    let mock = Arc::new(Mock::default());
    let m = mock.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut r = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if r.read_line(&mut line).unwrap_or(0) == 0 {
                continue;
            }
            let (mut len, mut auth) = (0usize, String::new());
            loop {
                let mut h = String::new();
                r.read_line(&mut h).unwrap();
                let h = h.trim_end().to_string();
                if h.is_empty() {
                    break;
                }
                let l = h.to_ascii_lowercase();
                if let Some(v) = l.strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                if l.starts_with("authorization:") {
                    auth = h.split_once(':').unwrap().1.trim().to_string();
                }
            }
            let mut body = vec![0u8; len];
            r.read_exact(&mut body).unwrap();
            let body = String::from_utf8(body).unwrap();
            let route = line.split(' ').take(2).collect::<Vec<_>>().join(" ");
            let revoked = *m.revoked.lock().unwrap();
            let (code, out) = match route.as_str() {
                "POST /auth/token" => {
                    m.token_bodies.lock().unwrap().push(body.clone());
                    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
                    let verifier = v["code_verifier"].as_str().unwrap();
                    let ch = B64.encode(Sha256::digest(verifier.as_bytes()));
                    *m.device.lock().unwrap() = v["device_id"].as_str().unwrap().to_string();
                    if v["code"] != "one-time" || ch != *m.challenge.lock().unwrap() {
                        (400, r#"{"error":"invalid_grant"}"#.to_string())
                    } else {
                        let t = token(v["device_id"].as_str().unwrap(), now(), now() + 604800);
                        (
                            200,
                            format!(
                                r#"{{"refresh_token":"rt-1","licence":"{t}","email":"a@b.c"}}"#
                            ),
                        )
                    }
                }
                "POST /licence/refresh" => {
                    if let Some(f) = m.during_refresh.lock().unwrap().take() {
                        f();
                    }
                    let forced = m.refresh_reply.lock().unwrap().clone();
                    if let Some(f) = forced {
                        f
                    } else if revoked || !body.contains("rt-1") {
                        (401, r#"{"error":"revoked"}"#.to_string())
                    } else {
                        let dev = m.device.lock().unwrap().clone();
                        let t = token(&dev, now(), now() + 604800);
                        (200, format!(r#"{{"licence":"{t}"}}"#))
                    }
                }
                "GET /devices" => {
                    if auth != "Bearer rt-1" || revoked {
                        (401, r#"{"error":"revoked"}"#.to_string())
                    } else {
                        (
                            200,
                            r#"{"devices":[{"device_id":"d1","name":"Mac","last_seen":5,"current":true}]}"#
                                .to_string(),
                        )
                    }
                }
                _ => (404, r#"{"error":"not_found"}"#.to_string()),
            };
            let resp = format!(
                "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                out.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (cfg, mock)
}
