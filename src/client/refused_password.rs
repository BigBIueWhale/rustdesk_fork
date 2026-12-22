//! A viewer does not send a password again and again that was refused.
//!
//! The controlled computer counts wrong passwords (R-S10), also for the whole address if the viewer
//! has no valid ticket. A forgotten tunnel with the former password would use up what the owner needs
//! to log in with the new one.

use hbb_common::{
    lazy_static,
    sha2::{Digest, Sha256},
};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

/// A lost connection can look like a refusal, so one alone means nothing.
const REFUSALS: u32 = 3;
const PAUSE: Duration = Duration::from_secs(600);

struct Refused {
    password: [u8; 32],
    times: u32,
    last: Instant,
}

lazy_static::lazy_static! {
    static ref REFUSED: Mutex<HashMap<String, Refused>> = Default::default();
}

fn digest(prs: &str) -> [u8; 32] {
    Sha256::digest(prs).into()
}

/// Whether the computer has refused this stored password several times in a row, the last time not
/// long ago. A password that somebody has just entered is always sent.
pub(super) fn rests(id: &str, prs: &str) -> bool {
    REFUSED.lock().unwrap().get(id).map_or(false, |refused| {
        refused.times >= REFUSALS
            && refused.last.elapsed() < PAUSE
            && refused.password == digest(prs)
    })
}

pub(super) fn note(id: &str, prs: &str, was_refused: bool) {
    let mut refused = REFUSED.lock().unwrap();
    if !was_refused {
        refused.remove(id);
        return;
    }
    let password = digest(prs);
    let times = match refused.get(id) {
        Some(before) if before.password == password => before.times.saturating_add(1),
        _ => 1,
    };
    let last = Instant::now();
    refused.insert(
        id.to_owned(),
        Refused {
            password,
            times,
            last,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_password_that_was_refused_several_times_rests() {
        let id = "refused-password-test";
        for _ in 0..REFUSALS {
            assert!(!rests(id, "former"));
            note(id, "former", true);
        }
        assert!(rests(id, "former"));
        assert!(!rests(id, "new") && !rests("another", "former"));
        note(id, "new", true);
        assert!(!rests(id, "former") && !rests(id, "new"));
        for _ in 0..REFUSALS {
            note(id, "new", true);
        }
        note(id, "new", false);
        assert!(!rests(id, "new"));
    }
}
