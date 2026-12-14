mod common;
use common::*;
use wangungis_account::{Status, Store, status};

#[test]
fn clock_guard() {
    let s = Store::open_with_file_secrets(tmp_dir("clock")).unwrap();
    assert_eq!(s.guarded_now(1000), 1000);
    assert_eq!(s.guarded_now(2000), 2000);
    // Within 300 s behind: tolerated, returned as is.
    assert_eq!(s.guarded_now(1701), 1701);
    assert_eq!(s.guarded_now(1700), 1700);
    // More than 300 s behind: everything counts as expired.
    assert_eq!(s.guarded_now(1699), u64::MAX);
    assert_eq!(s.guarded_now(0), u64::MAX);
    // Max is not lowered by a bad reading.
    assert_eq!(s.guarded_now(2000), 2000);
}

#[test]
fn clock_guard_survives_reopen() {
    let d = tmp_dir("clock2");
    Store::open_with_file_secrets(d.clone())
        .unwrap()
        .guarded_now(5000);
    let s = Store::open_with_file_secrets(d).unwrap();
    assert_eq!(s.guarded_now(100), u64::MAX);
}

#[test]
fn device_id_is_stable() {
    let d = tmp_dir("dev");
    let a = Store::open_with_file_secrets(d.clone())
        .unwrap()
        .device_id()
        .unwrap();
    let b = Store::open_with_file_secrets(d.clone())
        .unwrap()
        .device_id()
        .unwrap();
    assert_eq!(a, b);
    assert!(uuid::Uuid::parse_str(&a).is_ok());
    let c = Store::open_with_file_secrets(tmp_dir("dev2"))
        .unwrap()
        .device_id()
        .unwrap();
    assert_ne!(a, c);
}

#[cfg(unix)]
#[test]
fn session_file_is_0600() {
    use std::os::unix::fs::PermissionsExt;
    let d = tmp_dir("perm");
    let s = Store::open_with_file_secrets(d.clone()).unwrap();
    s.set_refresh_token("secret").unwrap();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&d.join("session")), 0o600);
    assert_eq!(s.refresh_token().unwrap().as_deref(), Some("secret"));
    // A pre-existing loose file is tightened.
    std::fs::set_permissions(d.join("session"), std::fs::Permissions::from_mode(0o644)).unwrap();
    s.set_refresh_token("again").unwrap();
    assert_eq!(mode(&d.join("session")), 0o600);
    s.clear_refresh_token().unwrap();
    assert_eq!(s.refresh_token().unwrap(), None);
}

#[test]
fn status_offline() {
    let (cfg, _) = spawn_mock();
    let s = Store::open_with_file_secrets(tmp_dir("status")).unwrap();
    assert_eq!(status(&cfg, &s, 150), Status::SignedOut);
    let dev = s.device_id().unwrap();
    s.set_licence(&token(&dev, 100, 200)).unwrap();
    assert!(matches!(status(&cfg, &s, 150), Status::Valid(l) if l.exp == 200));
    assert_eq!(status(&cfg, &s, 1000), Status::Expired);
    // Clock rolled back more than 300 s after seeing 1000: expired though 100 < exp.
    assert_eq!(status(&cfg, &s, 100), Status::Expired);
    // A licence for another device reads as signed out.
    s.set_licence(&token("other", 100, u64::MAX / 2)).unwrap();
    assert_eq!(status(&cfg, &s, 2000), Status::SignedOut);
}

#[test]
fn device_id_is_normalised_and_damaged_file_is_not_replaced() {
    let d = tmp_dir("devnorm");
    let s = Store::open_with_file_secrets(d.clone()).unwrap();
    std::fs::write(
        d.join("device_id"),
        "URN:UUID:6F1C1E0A-1111-4222-8333-444455556666\n",
    )
    .unwrap();
    assert_eq!(s.device_id().unwrap(), DEV);
    std::fs::write(d.join("device_id"), "6F1C1E0A111142228333444455556666").unwrap();
    assert_eq!(s.device_id().unwrap(), DEV);

    std::fs::write(d.join("device_id"), "garbage").unwrap();
    assert!(matches!(s.device_id(), Err(wangungis_account::Error::Io(m)) if m.contains("damaged")));
    assert_eq!(
        std::fs::read_to_string(d.join("device_id")).unwrap(),
        "garbage"
    );
    std::fs::write(d.join("device_id"), "").unwrap();
    assert!(s.device_id().is_err());
}

#[test]
fn concurrent_device_id_agree() {
    let d = tmp_dir("devrace");
    let ids: Vec<String> = (0..8)
        .map(|_| {
            let d = d.clone();
            std::thread::spawn(move || {
                Store::open_with_file_secrets(d)
                    .unwrap()
                    .device_id()
                    .unwrap()
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|h| h.join().unwrap())
        .collect();
    assert!(ids.iter().all(|i| *i == ids[0]));
}

#[test]
fn writes_are_atomic_and_leave_no_temp_files() {
    let d = tmp_dir("atomic");
    let s = Store::open_with_file_secrets(d.clone()).unwrap();
    s.set_licence("one").unwrap();
    s.set_licence("two").unwrap();
    s.set_refresh_token("rt").unwrap();
    s.guarded_now(1000);
    assert_eq!(s.licence().unwrap().as_deref(), Some("two"));
    let names: Vec<String> = std::fs::read_dir(&d)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
    // A failed write (target is a non-empty dir) removes its temp file.
    let d2 = tmp_dir("atomic2");
    let s2 = Store::open_with_file_secrets(d2.clone()).unwrap();
    std::fs::create_dir_all(d2.join("licence")).unwrap();
    std::fs::write(d2.join("licence").join("x"), "x").unwrap();
    assert!(s2.set_licence("t").is_err());
    let n = std::fs::read_dir(&d2).unwrap().count();
    assert_eq!(n, 1);
}

#[cfg(unix)]
#[test]
fn licence_and_clock_files_are_0600() {
    use std::os::unix::fs::PermissionsExt;
    let d = tmp_dir("perm2");
    let s = Store::open_with_file_secrets(d.clone()).unwrap();
    s.set_licence("t").unwrap();
    s.guarded_now(10);
    for f in ["licence", "clock"] {
        let m = std::fs::metadata(d.join(f)).unwrap().permissions().mode() & 0o777;
        assert_eq!(m, 0o600, "{f}");
    }
}
