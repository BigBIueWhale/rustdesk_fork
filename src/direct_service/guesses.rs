//! Who may try a password, and how often (R-S10).
//!
//! Before the proof is checked, a wrong password looks like the right one. Whoever may be refused
//! for the wrong passwords of others can therefore be kept out by them. An address alone does not
//! tell the owner from his neighbour behind the same router, so there are two kinds of guessers:
//!
//! - A viewer that has proved the password before. It got a ticket then and shows it when it comes
//!   back (`cpace::Ticket`). Only its own wrong passwords count against it.
//! - An address, for everybody without a ticket.
//!
//! Five wrong passwords are free, because the owner may mistype. After them there is a pause after
//! each one, until there was none for a day. For whoever tries more than twenty in this time, the pause
//! grows with the number of guessers of his kind. One address can try some 2,900 passwords a day, 200
//! of them together some 29,000, and 5,000 of them 720,000, and each of them the first twenty faster.
//!
//! A ticket opens nothing, it only gives the right to try. It goes over the network in the clear.
//! Whoever steals one can use up its guesses, and the viewer counts for its address then. A change of
//! the password makes the tickets worthless, so nobody who knew the former one is ahead of others.

use hbb_common::{
    config::{Config, PermanentPasswordPrsRead},
    cpace::{HandshakeError, Ticket},
    log,
    sodiumoxide::{
        base64,
        crypto::auth::hmacsha256::{self, Key, Tag, KEYBYTES},
        randombytes::randombytes,
    },
};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const FREE_GUESSES: u32 = 5;
const SHORTEST_PAUSE: Duration = Duration::from_secs(30);
const LONGEST_PAUSE: Duration = Duration::from_secs(600);
/// Whoever has tried more than this counts as one who guesses. For him the pause is longer, by so
/// much for each guesser of the same kind that has used up its free guesses. Nobody can make it
/// longer for an owner who has only mistyped.
const MISTAKES: u32 = 20;
const PAUSE_FOR_EACH: Duration = Duration::from_secs(3);
const FORGOTTEN_AFTER: Duration = Duration::from_secs(24 * 3600);
const TIDY_EVERY: Duration = Duration::from_secs(600);
/// Only a proof with a wrong password makes an entry.
const MOST_ENTRIES: usize = 1 << 18;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Guesser {
    /// A viewer with a ticket, by the name in it.
    Viewer([u8; NAME_BYTES]),
    Address(IpAddr),
}

impl Guesser {
    fn kind(self) -> usize {
        usize::from(matches!(self, Self::Address(_)))
    }
}

struct Wrong {
    guesses: u32,
    last: Instant,
}

#[derive(Default)]
struct Guesses {
    wrong: HashMap<Guesser, Wrong>,
    /// How many viewers, and how many addresses, have used up their free guesses.
    paused: [u32; 2],
    tidied: Option<Instant>,
}

impl Guesses {
    /// How long the guesser still has to wait, or `None` if it may try.
    fn pause(&self, guesser: Guesser, now: Instant) -> Option<Duration> {
        let wrong = self.wrong.get(&guesser)?;
        if wrong.guesses < FREE_GUESSES {
            return None;
        }
        let pause = match wrong.guesses {
            ..=MISTAKES => SHORTEST_PAUSE,
            _ => {
                (PAUSE_FOR_EACH * self.paused[guesser.kind()]).clamp(SHORTEST_PAUSE, LONGEST_PAUSE)
            }
        };
        pause
            .checked_sub(now.duration_since(wrong.last))
            .filter(|rest| !rest.is_zero())
    }

    fn was_wrong(&mut self, guesser: Guesser, now: Instant) {
        let guesses = match self.wrong.get(&guesser) {
            Some(before) if now.duration_since(before.last) < FORGOTTEN_AFTER => before.guesses,
            _ => 0,
        };
        let wrong = Wrong {
            guesses: guesses.saturating_add(1),
            last: now,
        };
        self.set(guesser, Some(wrong));
        let tidied = *self.tidied.get_or_insert(now);
        if self.wrong.len() > MOST_ENTRIES || now.duration_since(tidied) >= TIDY_EVERY {
            self.tidy(now);
        }
    }

    fn was_right(&mut self, guesser: Guesser) {
        self.set(guesser, None);
    }

    fn set(&mut self, guesser: Guesser, wrong: Option<Wrong>) {
        let is_paused = |wrong: &Wrong| u32::from(wrong.guesses >= FREE_GUESSES);
        let paused = &mut self.paused[guesser.kind()];
        *paused += wrong.as_ref().map_or(0, is_paused);
        let before = match wrong {
            Some(wrong) => self.wrong.insert(guesser, wrong),
            None => self.wrong.remove(&guesser),
        };
        *paused -= before.as_ref().map_or(0, is_paused);
    }

    fn tidy(&mut self, now: Instant) {
        let mut forgotten = FORGOTTEN_AFTER;
        if self.wrong.len() > MOST_ENTRIES {
            let since = |wrong: &Wrong| now.duration_since(wrong.last);
            let mut ages: Vec<_> = self.wrong.values().map(since).collect();
            let middle = ages.len() / 2;
            forgotten = forgotten.min(*ages.select_nth_unstable(middle).1);
        }
        self.wrong
            .retain(|_, wrong| now.duration_since(wrong.last) < forgotten);
        self.paused = [0; 2];
        for (guesser, wrong) in &self.wrong {
            self.paused[guesser.kind()] += u32::from(wrong.guesses >= FREE_GUESSES);
        }
        self.tidied = Some(now);
    }
}

static GUESSES: OnceLock<Mutex<Guesses>> = OnceLock::new();

/// Who a connection from `address` counts for, or how long it has to wait.
pub fn guesser(address: Guesser, ticket: Option<&Ticket>) -> Result<Guesser, Duration> {
    let viewer = ticket.and_then(name_in).map(Guesser::Viewer);
    let guesses = GUESSES.get_or_init(Default::default).lock().unwrap();
    let mut shortest = LONGEST_PAUSE;
    for guesser in viewer.into_iter().chain([address]) {
        match guesses.pause(guesser, Instant::now()) {
            None => return Ok(guesser),
            Some(pause) => shortest = shortest.min(pause),
        }
    }
    Err(shortest)
}

/// Checks a proof, or returns how long `guesser` has to wait if it has used up its guesses since it
/// was answered.
///
/// Nobody else checks one at the same time. A guesser could otherwise open a thousand connections
/// first and learn a thousand results before the first one counts.
pub fn check<T>(
    guesser: Guesser,
    check: impl FnOnce() -> Result<T, HandshakeError>,
) -> Result<Result<T, HandshakeError>, Duration> {
    let mut guesses = GUESSES.get_or_init(Default::default).lock().unwrap();
    if let Some(pause) = guesses.pause(guesser, Instant::now()) {
        return Err(pause);
    }
    let result = check();
    match &result {
        Ok(_) => guesses.was_right(guesser),
        Err(error) if error.is_password_guess() => guesses.was_wrong(guesser, Instant::now()),
        Err(_) => {}
    }
    Ok(result)
}

const NAME_BYTES: usize = 16;

/// A ticket is a random name and a tag that only this server can make.
pub fn new_ticket() -> Option<Ticket> {
    let mut ticket = [0; 48];
    let (name, tag) = ticket.split_at_mut(NAME_BYTES);
    name.copy_from_slice(&randombytes(NAME_BYTES));
    tag.copy_from_slice(&hmacsha256::authenticate(name, &ticket_key()?).0);
    Some(ticket)
}

fn name_in(ticket: &Ticket) -> Option<[u8; NAME_BYTES]> {
    let (name, tag) = ticket.split_at(NAME_BYTES);
    hmacsha256::verify(&Tag::from_slice(tag)?, name, &ticket_key()?)
        .then(|| name.try_into().ok())
        .flatten()
}

/// The key of the tickets for the current password.
///
/// The password alone must not make it: anybody who sees a ticket could then try passwords on it
/// without this server.
fn ticket_key() -> Option<Key> {
    static CURRENT: Mutex<Option<(u64, Key)>> = Mutex::new(None);
    let mut current = CURRENT.lock().unwrap();
    if let Some((generation, key)) = &*current {
        // This is cheaper than reading the password again.
        if Config::with_current_permanent_password_generation(*generation, || ()).is_some() {
            return Some(key.clone());
        }
    }
    let (prs, generation) = Config::read_permanent_password_credential_snapshot().into_parts();
    let PermanentPasswordPrsRead::Available(prs) = prs else {
        return None;
    };
    let key = Key(hmacsha256::authenticate(prs.as_bytes(), &Key(*server_secret())).0);
    *current = Some((generation, key.clone()));
    Some(key)
}

const VARIANT: base64::Variant = base64::Variant::Original;

pub const SECRET_BYTES: usize = KEYBYTES;

static SECRET: OnceLock<[u8; SECRET_BYTES]> = OnceLock::new();

/// Takes over the secret of the Linux service, before anything else needs one. The servers at the
/// login screen and at the desktop then know the same tickets.
#[cfg(target_os = "linux")]
pub fn inherit_server_secret(secret: [u8; SECRET_BYTES]) {
    if SECRET.set(secret).is_err() {
        log::error!("The secret of the service came too late");
    }
}

/// A random secret that stays on this computer. It is stored, so that tickets outlive a restart.
pub fn server_secret() -> &'static [u8; SECRET_BYTES] {
    const OPTION: &str = "ticket-secret";
    SECRET.get_or_init(|| {
        let stored = base64::decode(Config::get_option(OPTION), VARIANT).ok();
        if let Some(stored) = stored.and_then(|stored| stored.try_into().ok()) {
            return stored;
        }
        let new = hmacsha256::gen_key().0;
        if let Err(error) = Config::set_option(OPTION.to_owned(), base64::encode(new, VARIANT)) {
            log::error!("Tickets will not outlive a restart: {error}");
        }
        new
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn address(index: u32) -> Guesser {
        Guesser::Address(Ipv4Addr::from(0x0a00_0000 + index).into())
    }

    fn paused(guesses: &Guesses, guesser: Guesser, now: Instant) -> bool {
        guesses.pause(guesser, now).is_some()
    }

    fn after(start: Instant, seconds: u64) -> Instant {
        start + Duration::from_secs(seconds)
    }

    #[test]
    fn a_few_wrong_passwords_are_free_and_then_each_needs_a_pause() {
        for guesser in [address(1), Guesser::Viewer([1; NAME_BYTES])] {
            let mut guesses = Guesses::default();
            let start = Instant::now();
            for _ in 0..FREE_GUESSES {
                assert!(!paused(&guesses, guesser, start));
                guesses.was_wrong(guesser, start);
            }
            for n in 0..100 {
                assert!(paused(&guesses, guesser, after(start, 30 * n + 29)));
                assert!(!paused(&guesses, guesser, after(start, 30 * n + 30)));
                guesses.was_wrong(guesser, after(start, 30 * n + 30));
            }
            assert!(
                !paused(&guesses, address(2), start),
                "nobody else is affected"
            );
            // The right password, or a day without a wrong one, makes them free again.
            guesses.was_right(guesser);
            assert!(!paused(&guesses, guesser, start));
            assert_eq!(guesses.paused, [0; 2]);
            for _ in 0..FREE_GUESSES {
                guesses.was_wrong(guesser, start);
            }
            let next_day = after(start, 24 * 3600);
            guesses.was_wrong(guesser, next_day);
            assert!(!paused(&guesses, guesser, next_day));
            assert_eq!(guesses.wrong[&guesser].guesses, 1);
        }
    }

    /// What a password has to withstand in a day.
    #[test]
    fn many_addresses_together_try_little_more_than_a_few() {
        for (addresses, most) in [(1, 2_900), (200, 34_000), (5_000, 850_000)] {
            let mut guesses = Guesses::default();
            let start = Instant::now();
            let mut tried = 0;
            // They come back every ten seconds and never miss the end of a pause by more.
            for now in (0..24 * 3600 / 6)
                .step_by(10)
                .map(|second| after(start, second))
            {
                for index in 0..addresses {
                    while !paused(&guesses, address(index), now) {
                        guesses.was_wrong(address(index), now);
                        tried += 1;
                    }
                }
            }
            let faster = addresses * MISTAKES;
            let in_a_day = (tried - faster) * 6 + faster;
            assert!(in_a_day <= most, "{addresses} addresses: {in_a_day}");
        }
    }

    /// Others must not be able to make the pause longer for an owner who has mistyped.
    #[test]
    fn guessers_elsewhere_do_not_lengthen_the_pause_of_a_few_mistakes() {
        let mut guesses = Guesses::default();
        let start = Instant::now();
        for index in 0..1_000 {
            for _ in 0..FREE_GUESSES {
                guesses.was_wrong(address(index), start);
            }
        }
        assert_eq!(guesses.pause(address(1), start), Some(SHORTEST_PAUSE));
        for _ in FREE_GUESSES..=MISTAKES {
            guesses.was_wrong(address(1), start);
        }
        assert_eq!(guesses.pause(address(1), start), Some(LONGEST_PAUSE));
        assert_eq!(guesses.pause(address(2), start), Some(SHORTEST_PAUSE));
    }

    #[test]
    fn the_memory_is_bounded_and_keeps_the_newest() {
        let mut guesses = Guesses::default();
        let start = Instant::now();
        let addresses = 3 * MOST_ENTRIES as u32;
        for index in 0..addresses {
            let now = start + Duration::from_millis(index.into());
            for _ in 0..FREE_GUESSES {
                guesses.was_wrong(address(index), now);
            }
            assert!(guesses.wrong.len() <= MOST_ENTRIES);
        }
        let now = start + Duration::from_millis(addresses.into());
        assert!(paused(&guesses, address(addresses - 1), now));
        assert_eq!(guesses.paused, [0, guesses.wrong.len() as u32]);
        guesses.tidy(after(now, 24 * 3600));
        assert!(guesses.wrong.is_empty() && guesses.paused == [0; 2]);
    }

    #[test]
    fn a_thousand_connections_at_once_have_no_more_guesses_than_one() {
        let guesser = address(77);
        let checked = std::sync::atomic::AtomicU32::new(0);
        std::thread::scope(|threads| {
            for _ in 0..16 {
                threads.spawn(|| {
                    for _ in 0..64 {
                        let _ = check::<()>(guesser, || {
                            checked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            Err(HandshakeError::Confirmation)
                        });
                    }
                });
            }
        });
        assert_eq!(checked.into_inner(), FREE_GUESSES);
        // What is no guess does not count.
        let other = address(78);
        for _ in 0..100 {
            let result = check::<()>(other, || Err(HandshakeError::Protocol));
            assert_eq!(result, Ok(Err(HandshakeError::Protocol)));
        }
        assert_eq!(check(other, || Ok(1)), Ok(Ok(1)));
    }

    #[test]
    fn a_viewer_with_a_ticket_does_not_pay_for_its_neighbours() {
        let _turn = password_turn();
        set_password(3);
        let neighbour = address(0x100_0009);
        let ticket = new_ticket().unwrap();
        assert_ne!(ticket, new_ticket().unwrap());
        let viewer = guesser(neighbour, Some(&ticket)).unwrap();
        assert!(matches!(viewer, Guesser::Viewer(name) if name == ticket[..NAME_BYTES]));

        let of_the_address = guesser(neighbour, None).unwrap();
        for _ in 0..FREE_GUESSES {
            let result = check::<()>(of_the_address, || Err(HandshakeError::Confirmation));
            assert_eq!(result, Ok(Err(HandshakeError::Confirmation)));
        }
        let pause = guesser(neighbour, None).unwrap_err();
        assert!(pause <= SHORTEST_PAUSE && pause > SHORTEST_PAUSE - Duration::from_secs(5));
        assert_eq!(guesser(neighbour, Some(&ticket)), Ok(viewer));
        // Its own wrong passwords only make it one of the address.
        for _ in 0..FREE_GUESSES {
            let result = check::<()>(viewer, || Err(HandshakeError::Confirmation));
            assert_eq!(result, Ok(Err(HandshakeError::Confirmation)));
        }
        assert!(guesser(neighbour, Some(&ticket)).is_err());
        let elsewhere = address(0x100_000a);
        assert_eq!(guesser(elsewhere, Some(&ticket)), Ok(elsewhere));
        clear_password();
    }

    #[test]
    fn a_ticket_is_worth_nothing_if_forged_or_for_a_former_password() {
        let _turn = password_turn();
        set_password(1);
        let ticket = new_ticket().unwrap();
        assert!(name_in(&ticket).is_some());
        for index in 0..ticket.len() {
            let mut forged = ticket;
            forged[index] ^= 1;
            assert_eq!(name_in(&forged), None);
        }
        set_password(2);
        assert_eq!(name_in(&ticket), None);
        assert!(name_in(&new_ticket().unwrap()).is_some());
        set_password(1);
        assert!(name_in(&ticket).is_some());
        clear_password();
        assert!(name_in(&ticket).is_none() && new_ticket().is_none());
    }

    /// The password belongs to the whole process, so the tests that set one take turns.
    pub(crate) fn password_turn() -> std::sync::MutexGuard<'static, ()> {
        static TURN: Mutex<()> = Mutex::new(());
        TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn set_password(byte: u8) {
        let prs = base64::encode([byte; 32], VARIANT);
        Config::set_permanent_password_prs_for_runtime(&prs).unwrap();
    }

    fn clear_password() {
        Config::set_permanent_password_prs_for_runtime("").unwrap();
    }
}
