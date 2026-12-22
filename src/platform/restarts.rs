//! When a service starts another server child, and when it gives up on one that runs.
//!
//! Nobody sits in front of the computer, so the service tries without an end. The pauses only keep
//! a child that fails at once from using up the computer.

use std::time::{Duration, Instant};

#[cfg(any(windows, test))]
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// A child that ran for this long did not fail at its start.
#[cfg(any(windows, test))]
const SETTLED: Duration = Duration::from_secs(60);
/// A child counts as hung after so many signs in a row that did not come, and after some time.
/// Both are needed: the clock goes on while the computer sleeps.
const MISSED_SIGNS: u32 = 6;

#[cfg(any(windows, test))]
#[derive(Default)]
pub(crate) struct Restarts {
    failures: u32,
    started: Option<Instant>,
    not_before: Option<Instant>,
    /// Whether the network runtime of the child turns. If it does not, nobody can connect.
    pub(crate) network: Silence,
    /// Whether the local IPC of the child answers. If it does not, sessions may still work, and a
    /// computer that is short of memory can take long to answer.
    pub(crate) ipc: Silence,
}

/// How long a sign of life has been missing.
#[derive(Default)]
pub(crate) struct Silence {
    since: Option<(Instant, u32)>,
    hung: u32,
}

impl Silence {
    pub(crate) const NETWORK: Duration = Duration::from_secs(60);
    #[cfg(any(windows, test))]
    pub(crate) const IPC: Duration = Duration::from_secs(10 * 60);
    /// In the wrong session, a child is of little use, and only its IPC lets it be replaced.
    #[cfg(windows)]
    pub(crate) const IPC_IN_ANOTHER_SESSION: Duration = Duration::from_secs(60);

    pub(crate) fn heard(&mut self) {
        *self = Self::default();
    }

    /// The next signs come from another child.
    pub(crate) fn begin_anew(&mut self) {
        self.since = None;
    }

    /// Notes a sign that did not come. Returns whether the child counts as hung.
    ///
    /// If one child after the other counts as hung, it may be the sign that cannot get through, so
    /// each gets more time than the last one.
    pub(crate) fn missed(&mut self, now: Instant, patience: Duration) -> bool {
        let (since, signs) = self.since.get_or_insert((now, 0));
        *signs = signs.saturating_add(1);
        let is_hung = *signs >= MISSED_SIGNS
            && now.duration_since(*since) >= patience * (1 << self.hung.min(2));
        if is_hung {
            self.since = None;
            self.hung = self.hung.saturating_add(1);
        }
        is_hung
    }
}

#[cfg(any(windows, test))]
impl Restarts {
    pub(crate) fn may_start(&self, now: Instant) -> bool {
        self.not_before.map_or(true, |not_before| now >= not_before)
    }

    pub(crate) fn started(&mut self, now: Instant) {
        self.started = Some(now);
        self.network.begin_anew();
        self.ipc.begin_anew();
    }

    /// Notes that a child ended or could not be started. Returns the pause before the next one.
    pub(crate) fn failed(&mut self, now: Instant) -> Duration {
        let started = self.started.take();
        if started.is_some_and(|started| now.duration_since(started) >= SETTLED) {
            self.failures = 0;
        }
        let pause = Duration::from_secs(1 << self.failures.min(5)).min(LONGEST_PAUSE);
        self.failures = self.failures.saturating_add(1);
        self.not_before = Some(now + pause);
        pause
    }

    /// The desktop is in another session now. What failed in the last one says nothing about it.
    pub(crate) fn session_changed(&mut self) {
        self.failures = 0;
        self.not_before = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn the_service_never_gives_up_on_a_child_that_fails_at_once() {
        let mut restarts = Restarts::default();
        let mut now = Instant::now();
        let mut pauses = Vec::new();
        for _ in 0..100 {
            assert!(restarts.may_start(now));
            restarts.started(now);
            let pause = restarts.failed(now);
            assert!(!restarts.may_start(now + pause - SECOND / 2));
            now += pause;
            pauses.push(pause.as_secs());
        }
        assert_eq!(pauses[..7], [1, 2, 4, 8, 16, 30, 30]);
        assert!(pauses[7..].iter().all(|pause| *pause == 30));

        // One that ran well first is replaced at once, however often others failed before it.
        restarts.started(now);
        assert_eq!(restarts.failed(now + SETTLED), SECOND);
        restarts.session_changed();
        assert!(restarts.may_start(now));
    }

    #[test]
    fn only_a_long_silence_counts_as_hung() {
        let minute = Silence::NETWORK;
        let mut silence = Silence::default();
        let start = Instant::now();
        // Many missed signs in a short time, or a computer that slept in between.
        assert!((0..50).all(|_| !silence.missed(start, minute)));
        silence.heard();
        assert!(!silence.missed(start, minute));
        assert!(!silence.missed(start + minute * 60, minute));
        silence.heard();

        let mut end = |patience| {
            (0..).find(|second| silence.missed(start + SECOND * *second, patience)).unwrap()
        };
        assert_eq!([end(minute), end(minute), end(minute), end(minute)], [60, 120, 240, 240]);
        silence.heard();
        assert!((0..60).all(|second| !silence.missed(start + SECOND * second, minute)));
        assert!(silence.missed(start + minute, minute));
    }

    #[test]
    fn a_computer_that_is_short_of_memory_keeps_a_session_that_works() {
        let mut restarts = Restarts::default();
        let start = Instant::now();
        restarts.started(start);
        for second in (0..Silence::IPC.as_secs()).step_by(10) {
            let now = start + SECOND * second as u32;
            restarts.network.heard();
            assert!(!restarts.ipc.missed(now, Silence::IPC));
        }
        assert!(restarts.ipc.missed(start + Silence::IPC, Silence::IPC));
        // The next child starts with a clean slate, but gets more time.
        restarts.started(start);
        assert!(!restarts.ipc.missed(start, Silence::IPC));
    }
}
