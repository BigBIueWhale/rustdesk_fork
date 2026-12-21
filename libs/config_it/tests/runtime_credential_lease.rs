//! R-S9 / R-S11i: a leased runtime credential stops authenticating at the end of its lease, wherever
//! it is read and wherever an authorization is committed, without anything having to withdraw it.

use hbb_common::{
    config::{Config, PermanentPasswordPrsRead},
    sodiumoxide::base64,
};
use std::time::{Duration, Instant};

#[test]
fn an_ended_lease_leaves_no_credential_and_authorizes_nobody() {
    let prs = |byte| base64::encode([byte; 32], base64::Variant::Original);
    let status = Config::read_permanent_password_prs;
    let authorizes = |generation| {
        Config::with_current_permanent_password_generation(generation, || ()).is_some()
    };
    let live = || Instant::now() + Duration::from_secs(60);

    // Before the first replica there is no credential, whatever this user has stored.
    Config::set_runtime_permanent_password_lease_end(Instant::now());
    assert_eq!(status(), PermanentPasswordPrsRead::Empty);
    Config::set_permanent_password_prs_for_runtime(&prs(1)).unwrap();
    assert_eq!(status(), PermanentPasswordPrsRead::Empty);

    Config::set_runtime_permanent_password_lease_end(live());
    let generation = Config::read_permanent_password_credential_snapshot().generation();
    assert_eq!(status(), PermanentPasswordPrsRead::Available(prs(1)));
    assert!(authorizes(generation));

    // A session keyed during the lease cannot commit its authorization after it.
    Config::set_runtime_permanent_password_lease_end(Instant::now());
    assert_eq!(status(), PermanentPasswordPrsRead::Empty);
    assert!(!Config::has_permanent_password());
    assert!(!authorizes(generation));

    // A renewal with the same credential continues; a replacement retires the generation.
    Config::set_runtime_permanent_password_lease_end(live());
    assert!(authorizes(generation));
    Config::set_permanent_password_prs_for_runtime(&prs(2)).unwrap();
    assert!(!authorizes(generation));
    assert_eq!(status(), PermanentPasswordPrsRead::Available(prs(2)));
}
