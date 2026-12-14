mod common;
use std::time::Duration;

use common::*;
use wangungis_account::{
    Config, Error, Provider, Status, Store, delete_account, devices, login, logout, refresh, status,
};

fn query(url: &str, key: &str) -> String {
    url.split_once('?')
        .unwrap()
        .1
        .split('&')
        .find_map(|kv| kv.strip_prefix(&format!("{key}=")))
        .unwrap()
        .to_string()
}

fn http_get(url: &str) -> String {
    let rest = url.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').unwrap();
    let mut s = std::net::TcpStream::connect(host).unwrap();
    use std::io::{Read, Write};
    write!(
        s,
        "GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out
}

fn decode(s: &str) -> String {
    s.replace("%3A", ":").replace("%2F", "/")
}

/// Plays the browser: records the challenge and hits the loopback redirect.
fn browser(
    mock: std::sync::Arc<Mock>,
    code: &'static str,
    state_override: Option<&'static str>,
) -> impl FnOnce(&str) -> std::io::Result<()> {
    move |url: &str| {
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("provider=github"));
        *mock.challenge.lock().unwrap() = query(url, "code_challenge");
        let redirect = decode(&query(url, "redirect_uri"));
        let state = state_override
            .map(String::from)
            .unwrap_or_else(|| query(url, "state"));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let page = http_get(&format!("{redirect}{code}state={state}"));
            assert!(page.contains("200 OK"), "{page}");
        });
        Ok(())
    }
}

fn login_ok(cfg: &Config, store: &Store, mock: &std::sync::Arc<Mock>) {
    let l = login(
        cfg,
        store,
        Provider::GitHub,
        "Test Mac",
        browser(mock.clone(), "?code=one-time&", None),
        Duration::from_secs(10),
    )
    .unwrap();
    assert_eq!(l.dev, store.device_id().unwrap());
    assert_eq!(l.plan, "free");
}

#[test]
fn login_end_to_end() {
    let (cfg, mock) = spawn_mock();
    let store = Store::open_with_file_secrets(tmp_dir("login")).unwrap();
    login_ok(&cfg, &store, &mock);

    let body: serde_json::Value =
        serde_json::from_str(&mock.token_bodies.lock().unwrap()[0]).unwrap();
    assert_eq!(body["consent_transfer"], true);
    assert_eq!(body["device_name"], "Test Mac");
    assert_eq!(body["device_id"], store.device_id().unwrap());

    assert_eq!(store.refresh_token().unwrap().as_deref(), Some("rt-1"));
    assert!(matches!(status(&cfg, &store, now()), Status::Valid(_)));
    assert_eq!(devices(&cfg, &store).unwrap().len(), 1);
    assert_eq!(store.email().unwrap().as_deref(), Some("a@b.c"));

    logout(&store).unwrap();
    assert_eq!(status(&cfg, &store, now()), Status::SignedOut);
    assert_eq!(store.refresh_token().unwrap(), None);
    assert_eq!(store.email().unwrap(), None);
}

#[test]
fn login_rejects_state_mismatch() {
    let (cfg, mock) = spawn_mock();
    let store = Store::open_with_file_secrets(tmp_dir("state")).unwrap();
    let r = login(
        &cfg,
        &store,
        Provider::GitHub,
        "x",
        browser(mock, "?code=one-time&", Some("wrong")),
        Duration::from_secs(10),
    );
    assert!(matches!(r, Err(Error::StateMismatch)), "{r:?}");
    assert_eq!(store.refresh_token().unwrap(), None);
}

#[test]
fn login_denied_and_timeout() {
    let (cfg, mock) = spawn_mock();
    let store = Store::open_with_file_secrets(tmp_dir("denied")).unwrap();
    let r = login(
        &cfg,
        &store,
        Provider::GitHub,
        "x",
        browser(mock, "?error=access_denied&", None),
        Duration::from_secs(10),
    );
    assert!(matches!(r, Err(Error::Denied)), "{r:?}");

    let r = login(
        &cfg,
        &store,
        Provider::Google,
        "x",
        |_| Ok(()),
        Duration::from_millis(200),
    );
    assert!(matches!(r, Err(Error::Timeout)), "{r:?}");
}

#[test]
fn login_server_error() {
    let (cfg, mock) = spawn_mock();
    let store = Store::open_with_file_secrets(tmp_dir("grant")).unwrap();
    let r = login(
        &cfg,
        &store,
        Provider::GitHub,
        "x",
        browser(mock, "?code=bad&", None),
        Duration::from_secs(10),
    );
    assert!(
        matches!(&r, Err(Error::Server(c)) if c == "invalid_grant"),
        "{r:?}"
    );
}

#[test]
fn refresh_ok_then_revoked() {
    let (cfg, mock) = spawn_mock();
    let store = Store::open_with_file_secrets(tmp_dir("refresh")).unwrap();
    login_ok(&cfg, &store, &mock);
    assert!(matches!(
        refresh(&cfg, &store, now()).unwrap(),
        Status::Valid(_)
    ));
    assert_eq!(store.refresh_token().unwrap().as_deref(), Some("rt-1"));

    *mock.revoked.lock().unwrap() = true;
    assert_eq!(refresh(&cfg, &store, now()).unwrap(), Status::Revoked);
    assert_eq!(store.refresh_token().unwrap(), None);
    assert_eq!(store.licence().unwrap(), None);
    assert_eq!(refresh(&cfg, &store, now()).unwrap(), Status::SignedOut);
}

#[test]
fn network_failure() {
    // A port nobody listens on.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let cfg = Config::parse(&format!("http://127.0.0.1:{port}"), &{
        use base64::Engine;
        format!(
            "k1:{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(signing_key().verifying_key().to_bytes())
        )
    })
    .unwrap();
    let store = Store::open_with_file_secrets(tmp_dir("net")).unwrap();
    store.set_refresh_token("rt-1").unwrap();
    assert!(matches!(refresh(&cfg, &store, now()), Err(Error::Network)));
    // Offline state and the token survive.
    assert_eq!(store.refresh_token().unwrap().as_deref(), Some("rt-1"));
    assert!(matches!(devices(&cfg, &store), Err(Error::Network)));
    assert!(matches!(delete_account(&cfg, &store), Err(Error::Network)));
    assert_eq!(store.refresh_token().unwrap().as_deref(), Some("rt-1"));
}

#[test]
fn config_parse() {
    use base64::Engine;
    let k = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(signing_key().verifying_key().to_bytes());
    let c = Config::parse("https://x.example/", &format!("k1:{k}, k2:{k}")).unwrap();
    assert_eq!(c.url, "https://x.example");
    assert_eq!(c.keys.len(), 2);
    assert!(Config::parse("", &format!("k1:{k}")).is_err());
    assert!(Config::parse("ftp://x", &format!("k1:{k}")).is_err());
    assert!(Config::parse("https://x.example", "").is_err());
    assert!(Config::parse("https://x.example", "k1").is_err());
    assert!(Config::parse("https://x.example", "k1:AAAA").is_err());
}

/// Real TLS handshake with the ring provider. Needs internet: `cargo test -- --ignored`.
#[test]
#[ignore]
fn tls_smoke_example_com() {
    let (code, body) =
        wangungis_account::http_smoke("https://example.com").expect("TLS request failed");
    assert_eq!(code, 200);
    assert!(body.contains("Example Domain"));
}
