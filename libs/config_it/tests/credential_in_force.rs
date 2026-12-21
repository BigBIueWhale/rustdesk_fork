//! R-S9: how an authorized session learns that the password it authenticated with was replaced, and
//! what must not look like a replacement.

use hbb_common::{
    config::{Config, PermanentPasswordInForce},
    sodiumoxide::base64,
};
use std::time::{Duration, Instant};

fn generation() -> u64 {
    Config::read_permanent_password_credential_snapshot().generation()
}

fn in_force() -> Option<PermanentPasswordInForce> {
    Config::permanent_password_in_force_at(generation())
}

/// One test, because the credential belongs to the process and a runtime replica cannot be removed.
#[test]
fn only_another_password_looks_like_a_change() {
    let mut watch = Config::watch_permanent_password_in_force();

    // A credential that this process owns.
    assert!(Config::set_permanent_password("first password"));
    let first = in_force().unwrap();
    assert!(matches!(first, PermanentPasswordInForce::Set(_)));
    assert!(*watch.borrow_and_update() == first);
    let keyed_with_first = generation();

    assert!(Config::set_permanent_password("first password"));
    assert!(!watch.has_changed().unwrap(), "the same password again");

    assert!(Config::set_permanent_password("second password"));
    assert!(watch.has_changed().unwrap());
    assert!(*watch.borrow_and_update() != first);
    assert!(Config::permanent_password_in_force_at(keyed_with_first).is_none());

    assert!(Config::set_permanent_password(""));
    assert!(*watch.borrow_and_update() == PermanentPasswordInForce::Empty);

    // The leased replica of a credential that the service owns.
    let prs = |byte| base64::encode([byte; 32], base64::Variant::Original);
    let renew = |byte| {
        Config::set_permanent_password_prs_for_runtime(&prs(byte)).unwrap();
        Config::set_runtime_permanent_password_lease_end(Instant::now() + Duration::from_secs(60));
    };
    let withdraw = || {
        Config::set_runtime_permanent_password_lease_end(Instant::now());
        Config::set_permanent_password_prs_for_runtime("").unwrap();
    };
    renew(1);
    let first = in_force().unwrap();
    assert!(*watch.borrow_and_update() == first);
    renew(1);
    assert!(!watch.has_changed().unwrap(), "a renewal");

    // The service stops answering, and returns with the same password.
    let before = generation();
    withdraw();
    assert!(*watch.borrow_and_update() == PermanentPasswordInForce::LeaseEnded);
    assert!(in_force().is_none());
    renew(1);
    assert!(generation() > before);
    assert!(*watch.borrow_and_update() == first);

    // It returns with another password, or with none.
    withdraw();
    renew(2);
    let second = *watch.borrow_and_update();
    assert!(second != first && matches!(second, PermanentPasswordInForce::Set(_)));
    withdraw();
    Config::set_permanent_password_prs_for_runtime("").unwrap();
    assert!(*watch.borrow_and_update() == PermanentPasswordInForce::LeaseEnded);
    Config::set_runtime_permanent_password_lease_end(Instant::now() + Duration::from_secs(60));
    assert!(*watch.borrow_and_update() == PermanentPasswordInForce::Empty);
}
