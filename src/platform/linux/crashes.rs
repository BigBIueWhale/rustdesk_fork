//! When the server child of a desktop does without this desktop, and when the service does.
//!
//! The screen, the driver of the graphics card or a program that the child asks can end it each time.
//! Then nobody gets in, although the terminal and the files need none of that. So after some failures in
//! a row, the next child of the same user runs without the desktop, until it ends or another session
//! comes to the screen.

use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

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

/// The same for the service itself, which finds the desktop with the help of the programs that run there.
/// If that ends it three times, it only asks whose session is on the screen, and starts the server child
/// of this account without the desktop.
pub(super) struct ServiceCrashes {
    file: PathBuf,
    leave_no_desktop: bool,
    /// Until it has run for some time.
    started: Option<Instant>,
}

impl ServiceCrashes {
    pub(super) fn begin() -> Self {
        // Only root can write there, and it is gone after a restart of the computer.
        Self::begin_with("/run/rustdesk/crashes".into())
    }

    fn begin_with(file: PathBuf) -> Self {
        let count = fs::read_to_string(&file).ok().and_then(|count| count.parse().ok()).unwrap_or(0);
        let leave_no_desktop = count >= ENOUGH;
        if leave_no_desktop {
            hbb_common::log::error!(
                "The service has crashed {ENOUGH} times, so it does without the desktop until it is started again: \
                 sudo systemctl restart rustdesk"
            );
        }
        let count = if leave_no_desktop { 0 } else { count + 1 };
        if let Err(err) = fs::write(&file, count.to_string()) {
            hbb_common::log::warn!("The crashes of the service cannot be counted: {err}");
        }
        Self { file, leave_no_desktop, started: Some(Instant::now()) }
    }

    pub(super) fn leave_no_desktop(&self) -> bool {
        self.leave_no_desktop
    }

    pub(super) fn look_after(&mut self) {
        if self.started.is_some_and(|started| started.elapsed() >= SETTLED) {
            self.end();
        }
    }

    /// It has run for long enough, or was stopped.
    pub(super) fn end(&mut self) {
        if self.started.take().is_some() {
            fs::remove_file(&self.file).ok();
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

    #[test]
    fn a_service_that_crashes_three_times_does_without_the_desktop_once() {
        let file = std::env::temp_dir().join(format!("rustdesk-crashes-{}", std::process::id()));
        let start = || ServiceCrashes::begin_with(file.clone());
        for _ in 0..2 {
            for _ in 0..ENOUGH {
                assert!(!start().leave_no_desktop());
            }
            assert!(start().leave_no_desktop());
        }
        // One that was stopped has not crashed.
        for _ in 0..2 * ENOUGH {
            let mut service = start();
            assert!(!service.leave_no_desktop());
            service.end();
        }
    }
}
