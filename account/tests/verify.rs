mod common;
use common::*;
use proptest::prelude::*;
use wangungis_account::{VerifyError, verify};

#[test]
fn valid() {
    let l = verify(&token(DEV, 100, 200), &keys(), DEV, 150).unwrap();
    assert_eq!(
        (l.sub.as_str(), l.plan.as_str(), l.iat, l.exp),
        ("acc1", "free", 100, 200)
    );
    assert_eq!(l.dev, DEV);
}

#[test]
fn expired_at_boundary_and_after() {
    let t = token(DEV, 100, 200);
    assert_eq!(verify(&t, &keys(), DEV, 199).map(|_| ()), Ok(()));
    assert_eq!(verify(&t, &keys(), DEV, 200), Err(VerifyError::Expired));
    assert_eq!(
        verify(&t, &keys(), DEV, u64::MAX),
        Err(VerifyError::Expired)
    );
}

#[test]
fn wrong_device() {
    assert_eq!(
        verify(&token("other", 100, 200), &keys(), DEV, 150),
        Err(VerifyError::WrongDevice)
    );
}

#[test]
fn bad_signature() {
    let other = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
    let t = token_with(&other, "k1", 1, DEV, 100, 200);
    assert_eq!(
        verify(&t, &keys(), DEV, 150),
        Err(VerifyError::BadSignature)
    );
    // Tampered payload with the original signature.
    let good = token(DEV, 100, 200);
    let (_, sig) = good.split_once('.').unwrap();
    let forged = token(DEV, 100, 999);
    let (p, _) = forged.split_once('.').unwrap();
    assert_eq!(
        verify(&format!("{p}.{sig}"), &keys(), DEV, 150),
        Err(VerifyError::BadSignature)
    );
}

#[test]
fn unknown_kid() {
    let t = token_with(&signing_key(), "k9", 1, DEV, 100, 200);
    assert_eq!(verify(&t, &keys(), DEV, 150), Err(VerifyError::UnknownKey));
}

#[test]
fn version() {
    let t = token_with(&signing_key(), "k1", 2, DEV, 100, 200);
    assert_eq!(verify(&t, &keys(), DEV, 150), Err(VerifyError::Version));
}

#[test]
fn malformed() {
    let good = token(DEV, 100, 200);
    for bad in [
        "",
        ".",
        "abc",
        "a.b.c",
        &format!("{good}.x"),
        "!!!.???",
        "e30.e30", // `{}` and a too-short signature
        &format!("{}.", good.split_once('.').unwrap().0),
    ] {
        assert_eq!(
            verify(bad, &keys(), DEV, 150),
            Err(VerifyError::Malformed),
            "{bad:?}"
        );
    }
}

proptest! {
    #[test]
    fn never_panics(s in "\\PC*") {
        let _ = verify(&s, &keys(), DEV, 150);
    }

    #[test]
    fn never_panics_shaped(a in "[A-Za-z0-9_-]{0,200}", b in "[A-Za-z0-9_-]{0,200}") {
        let _ = verify(&format!("{a}.{b}"), &keys(), DEV, 150);
    }

    #[test]
    fn never_panics_on_valid_prefix(cut in 0usize..400) {
        let t = token(DEV, 100, 200);
        let cut = cut.min(t.len());
        let _ = verify(&t[..cut], &keys(), DEV, 150);
    }
}
