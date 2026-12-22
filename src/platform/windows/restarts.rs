//! When the Windows service starts another server child, and when it gives up on one that runs.
//!
//! Nobody sits in front of the computer, so the service tries without an end. The pauses only keep
//! a child that fails at once from using up the computer.

use std::time::{Duration, Instant};

const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// A child that ran for this long did not fail at its start.
const SETTLED: Duration = Duration::from_secs(60);
/// A child counts as hung when it left this many questions in a row unanswered, over this time.
/// Both are needed: the clock goes on while the computer sleeps.
const SILENT_QUESTIONS: u32 = 6;
const SILENT_FOR: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(crate) struct Restarts {
    failures: u32,
    started: Option<Instant>,
    not_before: Option<Instant>,
    silence: Option<(Instant, u32)>,
    hung: u32,
}

impl Restarts {
    pub(crate) fn may_start(&self, now: Instant) -> bool {
        self.not_before.map_or(true, |not_before| now >= not_before)
    }

    pub(crate) fn started(&mut self, now: Instant) {
        self.started = Some(now);
        self.silence = None;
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

    pub(crate) fn answered(&mut self) {
        self.silence = None;
        self.hung = 0;
    }

    /// Notes a question that nothing answered. Returns whether the child counts as hung.
    ///
    /// If one child after the other counts as hung, it may be the question that cannot get
    /// through, so each gets more time than the last one.
    pub(crate) fn unanswered(&mut self, now: Instant) -> bool {
        let (since, questions) = self.silence.get_or_insert((now, 0));
        *questions = questions.saturating_add(1);
        let is_hung = *questions >= SILENT_QUESTIONS
            && now.duration_since(*since) >= SILENT_FOR * (1 << self.hung.min(2));
        if is_hung {
            self.silence = None;
            self.hung = self.hung.saturating_add(1);
        }
        is_hung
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
        let mut restarts = Restarts::default();
        let start = Instant::now();
        restarts.started(start);
        // Many questions in a short time, or a computer that slept in between.
        assert!((0..50).all(|_| !restarts.unanswered(start)));
        restarts.answered();
        assert!(!restarts.unanswered(start));
        assert!(!restarts.unanswered(start + SILENT_FOR * 60));
        restarts.answered();

        let mut ask = |from: Instant| {
            (0..).find(|second| restarts.unanswered(from + SECOND * *second)).unwrap()
        };
        assert_eq!(ask(start), 60);
        assert_eq!(ask(start), 120);
        assert_eq!(ask(start), 240);
        assert_eq!(ask(start), 240);
        restarts.answered();
        assert!((0..60).all(|second| !restarts.unanswered(start + SECOND * second)));
        assert!(restarts.unanswered(start + SILENT_FOR));
    }
}
