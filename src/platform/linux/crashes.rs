//! When the server child of a desktop does without this desktop, and when the service does.
//!
//! The screen, the driver of the graphics card or a program that the child asks can end it each time.
//! Then nobody gets in, although the terminal and the files need none of that. So after some failures in
//! a row, the next child of the same user runs without the desktop. It ends when nobody has been logged in
//! for a while, and the next one tries the desktop again.

use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

const ENOUGH: u32 = 3;
/// A child that ran for this long did not fail at its start.
const SETTLED: Duration = Duration::from_secs(60);
/// The same for one that hung. Until that is certain, up to four minutes pass (`Silence`).
const SETTLED_BEFORE_IT_HUNG: Duration = Duration::from_secs(5 * 60);
/// Nobody has been logged in for so long when a child without the desktop ends.
const IDLE: Duration = Duration::from_secs(10 * 60);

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
        let settled = if has_hung { SETTLED_BEFORE_IT_HUNG } else { SETTLED };
        let has_failed = now.duration_since(started) < settled;
        self.count = if self.leave_no_desktop() {
            // The next one tries the desktop. If it fails, one failure is enough.
            ENOUGH - 1
        } else if has_failed {
            self.count + 1
        } else {
            0
        };
        if self.leave_no_desktop() {
            hbb_common::log::error!(
                "The server child has failed at this desktop again and again, so the next one runs without it, until \
                 nobody has been logged in for ten minutes. To try the desktop at once: sudo systemctl restart rustdesk"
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
                "The service has crashed again and again, so it does without the desktop until nobody has been logged in \
                 for ten minutes. To try it at once: sudo systemctl restart rustdesk"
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

    /// The child without the desktop has ended. If the service crashes now, it does without at once.
    pub(super) fn try_desktop_again(&mut self) {
        self.leave_no_desktop = false;
        self.started = Some(Instant::now());
        if let Err(err) = fs::write(&self.file, ENOUGH.to_string()) {
            hbb_common::log::warn!("The crashes of the service cannot be counted: {err}");
        }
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

const WITHOUT_DESKTOP: &str = "RUSTDESK_WITHOUT_DESKTOP";

/// Tells the server child that it does without a desktop.
pub(super) fn tell_child(command: &mut std::process::Command) {
    command.env(WITHOUT_DESKTOP, "1");
}

/// In the server child: whether it does without the desktop because that has failed before. Its terminals
/// inherit the variable, and a server that somebody starts there is no such child.
pub(crate) fn is_without_desktop() -> bool {
    std::env::var_os(WITHOUT_DESKTOP).is_some() && crate::common::is_service_owned_server_process()
}

/// What such a child tells a viewer that wants the picture.
pub(crate) fn why_no_desktop() -> Option<&'static str> {
    is_without_desktop().then_some(
        "The desktop of the remote computer has ended RustDesk again and again, so it goes on without the picture. \
         The terminal and the files work. Ten minutes after the last connection it tries the desktop again, or at once \
         with: sudo systemctl restart rustdesk",
    )
}

/// In such a child: ends it when nobody has been logged in for a while, so that the next one tries the desktop.
pub(crate) async fn end_when_idle() {
    const LOOK_EVERY: Duration = Duration::from_secs(15);
    let mut idle = Duration::ZERO;
    while idle < IDLE {
        hbb_common::tokio::time::sleep(LOOK_EVERY).await;
        let is_idle = crate::server::authenticated_connection_reservation_count() == 0;
        idle = if is_idle { idle + LOOK_EVERY } else { Duration::ZERO };
    }
    hbb_common::log::info!("Nobody is logged in, so the next server child tries the desktop again");
    crate::server::request_graceful_shutdown();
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
        assert!(!run(250, true));
        assert!(run(1, false));
        // Without the desktop: however it ends, the next one tries the desktop again. One failure is enough then.
        assert!(!run(1, false));
        assert!(run(1, false));
        assert!(!run(700, false));
        assert!(!run(3600, false));
        // It works again. One that hangs once a week does not cost the picture.
        for _ in 0..2 * ENOUGH {
            assert!(!run(7 * 24 * 3600, true));
        }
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
        for _ in 0..ENOUGH {
            start();
        }
        let mut without = start();
        assert!(without.leave_no_desktop());
        without.try_desktop_again();
        assert!(!without.leave_no_desktop());
        assert!(start().leave_no_desktop(), "one more crash is enough");
        start().end();
        // One that was stopped has not crashed.
        for _ in 0..2 * ENOUGH {
            let mut service = start();
            assert!(!service.leave_no_desktop());
            service.end();
        }
    }
}
