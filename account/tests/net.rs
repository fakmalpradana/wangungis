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
            let want = if state_override.is_some() {
                "400"
            } else {
                "200 OK"
            };
            assert!(page.contains(want), "{page}");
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
fn login_wrong_state_is_rejected_and_ignored() {
    let (cfg, mock) = spawn_mock();
    let store = Store::open_with_file_secrets(tmp_dir("state")).unwrap();
    let r = login(
        &cfg,
        &store,
        Provider::GitHub,
        "x",
        browser(mock, "?code=one-time&", Some("wrong")),
        Duration::from_millis(600),
    );
    assert!(matches!(r, Err(Error::Timeout)), "{r:?}");
    assert_eq!(store.refresh_token().unwrap(), None);
}

#[test]
fn stray_request_with_wrong_state_does_not_abort_login() {
    let (cfg, mock) = spawn_mock();
    let store = Store::open_with_file_secrets(tmp_dir("stray")).unwrap();
    let m = mock.clone();
    let open = move |url: &str| {
        *m.challenge.lock().unwrap() = query(url, "code_challenge");
        let redirect = decode(&query(url, "redirect_uri"));
        let state = query(url, "state");
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let stray = http_get(&format!("{redirect}?code=evil&state=bogus"));
            assert!(stray.contains("400"), "{stray}");
            let none = http_get(&format!("{redirect}?code=evil"));
            assert!(none.contains("400"), "{none}");
            let ok = http_get(&format!("{redirect}?code=one-time&state={state}"));
            assert!(ok.contains("200 OK"), "{ok}");
        });
        Ok(())
    };
    login(
        &cfg,
        &store,
        Provider::GitHub,
        "x",
        open,
        Duration::from_secs(10),
    )
    .unwrap();
    assert_eq!(store.refresh_token().unwrap().as_deref(), Some("rt-1"));
}

#[test]
fn error_callback_serves_error_page() {
    let (cfg, _mock) = spawn_mock();
    let store = Store::open_with_file_secrets(tmp_dir("errpage")).unwrap();
    let page = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let p = page.clone();
    let open = move |url: &str| {
        let redirect = decode(&query(url, "redirect_uri"));
        let state = query(url, "state");
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            *p.lock().unwrap() = http_get(&format!("{redirect}?error=access_denied&state={state}"));
        });
        Ok(())
    };
    let r = login(
        &cfg,
        &store,
        Provider::GitHub,
        "x",
        open,
        Duration::from_secs(10),
    );
    assert!(matches!(r, Err(Error::Denied)), "{r:?}");
    std::thread::sleep(Duration::from_millis(100));
    let page = page.lock().unwrap().clone();
    assert!(page.contains("200 OK") && !page.contains("Done"), "{page}");
}

#[test]
fn slow_loris_does_not_stall_past_deadline() {
    let (cfg, _mock) = spawn_mock();
    let store = Store::open_with_file_secrets(tmp_dir("loris")).unwrap();
    let open = |url: &str| {
        let host = decode(&query(url, "redirect_uri"));
        let addr = host
            .strip_prefix("http://")
            .unwrap()
            .split('/')
            .next()
            .unwrap()
            .to_string();
        std::thread::spawn(move || {
            use std::io::Write;
            let mut s = std::net::TcpStream::connect(addr).unwrap();
            for b in b"GET /callback?x=1 HTTP/1.1\r\nHost: x\r\n"
                .iter()
                .cycle()
                .take(40)
            {
                if s.write_all(&[*b]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        Ok(())
    };
    let t = std::time::Instant::now();
    let r = login(
        &cfg,
        &store,
        Provider::GitHub,
        "x",
        open,
        Duration::from_secs(1),
    );
    assert!(matches!(r, Err(Error::Timeout)), "{r:?}");
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
}

#[test]
fn login_fails_cleanly_when_licence_cannot_be_saved() {
    let (cfg, mock) = spawn_mock();
    let d = tmp_dir("nosave");
    let store = Store::open_with_file_secrets(d.clone()).unwrap();
    // A non-empty directory where the licence file goes: the rename fails.
    std::fs::create_dir_all(d.join("licence")).unwrap();
    std::fs::write(d.join("licence").join("x"), "x").unwrap();
    let r = login(
        &cfg,
        &store,
        Provider::GitHub,
        "x",
        browser(mock, "?code=one-time&", None),
        Duration::from_secs(10),
    );
    assert!(matches!(r, Err(Error::Io(_))), "{r:?}");
    assert_eq!(store.refresh_token().unwrap(), None);
}

#[test]
fn login_persists_refresh_token_before_licence() {
    // The order is observable through the failure above; here check the happy path leaves both.
    let (cfg, mock) = spawn_mock();
    let store = Store::open_with_file_secrets(tmp_dir("order")).unwrap();
    login_ok(&cfg, &store, &mock);
    assert!(store.refresh_token().unwrap().is_some());
    assert!(store.licence().unwrap().is_some());
}

#[test]
fn clock_one_hour_behind_server_is_valid() {
    let (cfg, mock) = spawn_mock();
    let store = Store::open_with_file_secrets(tmp_dir("behind")).unwrap();
    *mock.device.lock().unwrap() = store.device_id().unwrap();
    store.set_refresh_token("rt-1").unwrap();
    store.set_licence("x").unwrap();
    let local = now() - 3600; // token iat is `now()`: 1 h in the local future
    assert!(matches!(
        refresh(&cfg, &store, local).unwrap(),
        Status::Valid(_)
    ));
    assert!(matches!(status(&cfg, &store, local), Status::Valid(_)));
    assert!(matches!(status(&cfg, &store, local + 60), Status::Valid(_)));
}

#[test]
fn clock_ahead_then_corrected_recovers_after_refresh() {
    let (cfg, mock) = spawn_mock();
    let store = Store::open_with_file_secrets(tmp_dir("ahead")).unwrap();
    login_ok(&cfg, &store, &mock);
    let real = now();
    assert!(matches!(
        status(&cfg, &store, real + 3600),
        Status::Valid(_)
    ));
    assert_eq!(status(&cfg, &store, real), Status::Expired);
    assert!(matches!(
        refresh(&cfg, &store, real).unwrap(),
        Status::Valid(_)
    ));
    assert!(matches!(status(&cfg, &store, real), Status::Valid(_)));
}

#[test]
fn refresh_non_revoked_401_keeps_state() {
    let (cfg, mock) = spawn_mock();
    let store = Store::open_with_file_secrets(tmp_dir("html401")).unwrap();
    login_ok(&cfg, &store, &mock);
    for (code, body) in [
        (401, "<html>Please sign in to the Wi-Fi</html>"),
        (401, r#"{"error":"other"}"#),
        (502, "bad gateway"),
    ] {
        *mock.refresh_reply.lock().unwrap() = Some((code, body.to_string()));
        let r = refresh(&cfg, &store, now());
        assert!(matches!(r, Err(Error::Server(_))), "{code}: {r:?}");
        assert_eq!(store.refresh_token().unwrap().as_deref(), Some("rt-1"));
        assert!(store.licence().unwrap().is_some());
    }
}

#[test]
fn redirect_is_an_error_and_body_is_not_resent() {
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let hits = std::sync::Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            h.fetch_add(1, SeqCst);
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let loc = format!("http://127.0.0.1:{port}/elsewhere");
            let _ = write!(
                s,
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: {loc}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
        }
    });
    let (mut cfg, _) = spawn_mock();
    cfg.url = format!("http://127.0.0.1:{port}");
    let store = Store::open_with_file_secrets(tmp_dir("redir")).unwrap();
    store.set_refresh_token("rt-1").unwrap();
    store.set_licence("x").unwrap();
    assert!(refresh(&cfg, &store, now()).is_err());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(hits.load(SeqCst), 1);
    assert_eq!(store.refresh_token().unwrap().as_deref(), Some("rt-1"));
}

#[test]
fn logout_clears_licence_even_if_token_clear_fails() {
    let d = tmp_dir("logout");
    let store = Store::open_with_file_secrets(d.clone()).unwrap();
    store.set_licence("x").unwrap();
    // `session` is a non-empty directory: remove_file fails.
    std::fs::create_dir_all(d.join("session")).unwrap();
    std::fs::write(d.join("session").join("x"), "x").unwrap();
    assert!(logout(&store).is_err());
    assert_eq!(store.licence().unwrap(), None);
}

#[test]
fn open_browser_rejects_unsafe_urls() {
    for u in [
        "file:///etc/passwd",
        "-a Calculator",
        "--help",
        "https://x.example/a b",
        "https://x.example/\"",
        "https://x.example/\n",
        "ftp://x",
        "",
    ] {
        let e = wangungis_account::open_browser(u).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput, "{u}");
    }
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
fn a_late_refresh_answer_does_not_touch_a_newer_session() {
    let (cfg, mock) = spawn_mock();
    let store = Store::open_with_file_secrets(tmp_dir("late")).unwrap();
    // Signed in again while the old token was being refused: the new session stays.
    login_ok(&cfg, &store, &mock);
    let new = token(&store.device_id().unwrap(), now(), now() + 1000);
    let (s, n) = (store.clone(), new.clone());
    *mock.revoked.lock().unwrap() = true;
    *mock.during_refresh.lock().unwrap() = Some(Box::new(move || {
        s.set_refresh_token("rt-2").unwrap();
        s.set_licence(&n).unwrap();
    }));
    assert!(matches!(
        refresh(&cfg, &store, now()).unwrap(),
        Status::Valid(_)
    ));
    assert_eq!(store.refresh_token().unwrap().as_deref(), Some("rt-2"));
    assert_eq!(store.licence().unwrap(), Some(new));

    // Signed out while a good answer was on its way: it does not sign in again.
    *mock.revoked.lock().unwrap() = false;
    store.set_refresh_token("rt-1").unwrap();
    let s = store.clone();
    *mock.during_refresh.lock().unwrap() = Some(Box::new(move || logout(&s).unwrap()));
    assert_eq!(refresh(&cfg, &store, now()).unwrap(), Status::SignedOut);
    assert_eq!(store.licence().unwrap(), None);
}

#[test]
fn a_token_left_behind_by_a_sign_out_does_not_sign_in_again() {
    let (cfg, mock) = spawn_mock();
    let store = Store::open_with_file_secrets(tmp_dir("left")).unwrap();
    login_ok(&cfg, &store, &mock);
    logout(&store).unwrap();
    // As if the keychain had refused the delete. The server would still take it.
    store.set_refresh_token("rt-1").unwrap();
    assert_eq!(refresh(&cfg, &store, now()).unwrap(), Status::SignedOut);
    assert_eq!(store.licence().unwrap(), None);
    // An expired licence is still a session: coming back online renews it.
    login_ok(&cfg, &store, &mock);
    let old = token(&store.device_id().unwrap(), 1, 2);
    store.set_licence(&old).unwrap();
    assert!(matches!(
        refresh(&cfg, &store, now()).unwrap(),
        Status::Valid(_)
    ));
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
    store.set_licence("x").unwrap();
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
    let keys = format!("k1:{k}, k2:{k}");
    let c = Config::parse("https://x.example", &keys).unwrap();
    assert_eq!(c.url, "https://x.example");
    assert_eq!(c.keys.len(), 2);
    assert!(Config::parse("", &keys).is_err());
    assert!(Config::parse("ftp://x", &keys).is_err());
    assert!(Config::parse("https://x.example", "").is_err());
    assert!(Config::parse("https://x.example", "k1").is_err());
    assert!(Config::parse("https://x.example", "k1:AAAA").is_err());
}

#[test]
fn config_url_rules() {
    use base64::Engine;
    let k = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(signing_key().verifying_key().to_bytes());
    let keys = format!("k1:{k}");
    let ok = |u: &str| Config::parse(u, &keys).is_ok();
    assert!(ok("https://x.example"));
    assert!(ok("https://x.example:8443/base"));
    assert!(ok("http://127.0.0.1:8787"));
    assert!(ok("http://localhost:8787"));
    assert!(ok("http://[::1]:8787"));
    assert!(!ok("http://x.example"));
    assert!(!ok("http://127.0.0.1.evil.example"));
    assert!(!ok("http://localhost@evil.example"));
    assert!(!ok("http://"));
    assert!(!ok("https://"));
    assert!(!ok("https://x.example/"));
    assert!(!ok(" https://x.example"));
    assert!(!ok("https://x .example"));
    assert!(!ok("https://x.example/\"a"));
    assert!(!ok("https://x.example/'a"));
    assert!(!ok("https://x.example/\n"));
    assert!(!ok("https://x.example/\u{7}"));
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
