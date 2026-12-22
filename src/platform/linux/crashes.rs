//! When the server child of a desktop does without this desktop.
//!
//! The screen, the driver of the graphics card or a program that the child asks can end it each time.
//! Then nobody gets in, although the terminal and the files need none of that. So after some failures in
//! a row, the next child of the same user runs without the desktop, until it ends or another session
//! comes to the screen.

use std::time::{Duration, Instant};

const ENOUGH: u32 = 3;
/// A child that ran for this long did not fail at its start.
const SETTLED: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Crashes {
    count: u32,
    started: Option<Instant>,
}

impl Crashes {
    pub(super) fn leave_no_desktop(&self) -> bool {
        self.count >= ENOUGH
    }

    pub(super) fn started(&mut self, now: Instant) {
        self.started = Some(now);
    }

    /// The child has ended by itself, or it hung.
    pub(super) fn ended(&mut self, now: Instant, has_hung: bool) {
        let Some(started) = self.started.take() else {
            return;
        };
        let has_failed = has_hung || now.duration_since(started) < SETTLED;
        self.count = if has_failed && !self.leave_no_desktop() { self.count + 1 } else { 0 };
        if self.leave_no_desktop() {
            hbb_common::log::error!(
                "The server child has failed {ENOUGH} times at this desktop, so the next one runs without it. \
                 To try the desktop again: sudo systemctl restart rustdesk"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_failures_in_a_row_cost_the_desktop_and_only_for_one_child() {
        let begin = Instant::now();
        let after = |seconds| begin + Duration::from_secs(seconds);
        let mut crashes = Crashes::default();
        let mut run = |seconds, has_hung| {
            crashes.started(begin);
            crashes.ended(after(seconds), has_hung);
            crashes.leave_no_desktop()
        };
        assert!(!run(1, false));
        assert!(!run(1, false));
        // This one worked.
        assert!(!run(3600, false));
        assert!(!run(1, false));
        assert!(!run(70, true));
        assert!(run(1, false));
        // Without the desktop: however it ends, the next one tries the desktop again.
        assert!(!run(1, false));
        assert!(!run(1, false));
    }
}
