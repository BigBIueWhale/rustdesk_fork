//! When the server child of a desktop does without this desktop, and when the service does.
//!
//! The screen, the driver of the graphics card or a program that the child asks can end it each time.
//! Then nobody gets in, although the terminal and the files need none of that. So after some failures in
//! a row, the next child of the same user runs without the desktop. It ends when nobody has needed it for
//! a while, and the next one tries the desktop again. Nobody gets in while a try fails, so each pause is
//! twice as long as the one before.

use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

const ENOUGH: u32 = 3;
/// A child that ran for this long did not fail at its start.
const SETTLED: Duration = Duration::from_secs(60);
/// The same for one that hung after it had answered. Until that is certain, up to four minutes pass (`Silence`).
/// A child that has run for so long with the desktop also ends the row of longer and longer pauses.
const WORKED: Duration = Duration::from_secs(5 * 60);
const FIRST_PAUSE: Duration = Duration::from_secs(10 * 60);
const LONGEST_PAUSE: Duration = Duration::from_secs(24 * 60 * 60);

/// The pause after so many others.
fn pause_after(tries: u32) -> Duration {
    (FIRST_PAUSE * (1 << tries.min(10))).min(LONGEST_PAUSE)
}

/// How a server child has ended.
#[derive(Clone, Copy)]
pub(super) enum End {
    ByItself,
    Hung { has_answered: bool },
}

#[derive(Default)]
pub(super) struct Crashes {
    count: u32,
    /// How many children in a row have done without the desktop, with only failures between them.
    tries: u32,
    started: Option<Instant>,
}

impl Crashes {
    /// If the next child does without the desktop: for how long it has to be idle before it ends.
    pub(super) fn pause(&self) -> Option<Duration> {
        (self.count >= ENOUGH).then(|| pause_after(self.tries.saturating_sub(1)))
    }

    pub(super) fn started(&mut self, now: Instant) {
        self.started = Some(now);
    }

    pub(super) fn ended(&mut self, now: Instant, end: End) {
        let Some(started) = self.started.take() else {
            return;
        };
        if self.pause().is_some() {
            // The next one tries the desktop. If it fails, one failure is enough.
            self.count = ENOUGH - 1;
            return;
        }
        let age = now.duration_since(started);
        // Two that hang take as long as many that crash.
        let (has_failed, weight) = match end {
            End::ByItself => (age < SETTLED, 1),
            End::Hung { has_answered } => (age < WORKED || !has_answered, 2),
        };
        if !has_failed {
            self.count = 0;
            if age >= WORKED {
                self.tries = 0;
            }
            return;
        }
        self.count += weight;
        if self.count >= ENOUGH {
            self.tries = self.tries.saturating_add(1);
        }
        if let Some(pause) = self.pause() {
            hbb_common::log::error!(
                "The server child has failed at this desktop again and again, so the next one runs without it, until \
                 nobody has needed it for {}. To try the desktop at once: sudo systemctl restart rustdesk",
                in_words(pause)
            );
        }
    }
}

/// The same for the service itself, which finds the desktop with the help of the programs that run there.
/// If that ends it three times, it only asks whose session is on the screen, and starts the server child
/// of this account without the desktop.
pub(super) struct ServiceCrashes {
    /// The two numbers, for the next start.
    file: PathBuf,
    count: u32,
    tries: u32,
    pause: Option<Duration>,
    /// Since when it has used the desktop.
    started: Instant,
}

impl ServiceCrashes {
    pub(super) fn begin() -> Self {
        // Only root can write there, and it is gone after a restart of the computer.
        Self::begin_with("/run/rustdesk/crashes".into(), Instant::now())
    }

    fn begin_with(file: PathBuf, now: Instant) -> Self {
        let stored = fs::read_to_string(&file).unwrap_or_default();
        let mut numbers = stored.split(' ').map(|number| number.parse().unwrap_or(0));
        let mut next = || numbers.next().unwrap_or(0);
        let (count, tries): (u32, u32) = (next(), next());
        let crashes = if count >= ENOUGH {
            Self { file, count: 0, tries: tries.saturating_add(1), pause: Some(pause_after(tries)), started: now }
        } else {
            Self { file, count: count + 1, tries, pause: None, started: now }
        };
        if let Some(pause) = crashes.pause {
            hbb_common::log::error!(
                "The service has crashed again and again, so it does without the desktop until nobody has needed the \
                 server for {}. To try it at once: sudo systemctl restart rustdesk",
                in_words(pause)
            );
        }
        crashes.store();
        crashes
    }

    fn store(&self) {
        if (self.count, self.tries) == (0, 0) {
            fs::remove_file(&self.file).ok();
        } else if let Err(err) = fs::write(&self.file, format!("{} {}", self.count, self.tries)) {
            hbb_common::log::warn!("The crashes of the service cannot be counted: {err}");
        }
    }

    /// If the service does without the desktop: how long the server child has to be idle before it ends.
    pub(super) fn pause(&self) -> Option<Duration> {
        self.pause
    }

    /// The child without the desktop has ended. If the service crashes now, it does without at once.
    pub(super) fn try_desktop_again(&mut self, now: Instant) {
        self.pause = None;
        self.count = ENOUGH;
        self.started = now;
        self.store();
    }

    /// Another desktop is on the screen. What the last one did says nothing about it.
    pub(super) fn session_changed(&mut self) {
        self.pause = self.pause.map(|_| FIRST_PAUSE);
        let tries = u32::from(self.pause.is_some());
        if self.tries != tries {
            self.tries = tries;
            self.store();
        }
    }

    pub(super) fn look_after(&mut self, now: Instant) {
        if self.pause.is_some() {
            return;
        }
        let age = now.duration_since(self.started);
        let count = if age >= SETTLED { 0 } else { self.count };
        let tries = if age >= WORKED { 0 } else { self.tries };
        if (count, tries) != (self.count, self.tries) {
            (self.count, self.tries) = (count, tries);
            self.store();
        }
    }

    /// It was stopped, so it has not crashed.
    pub(super) fn end(&mut self) {
        (self.count, self.tries) = (0, 0);
        self.store();
    }
}

const WITHOUT_DESKTOP: &str = "RUSTDESK_WITHOUT_DESKTOP";

/// Tells the server child that it does without a desktop, until nobody has needed it for this long.
pub(super) fn tell_child(command: &mut std::process::Command, pause: Duration) {
    command.env(WITHOUT_DESKTOP, pause.as_secs().to_string());
}

/// In a server child that does without the desktop because that has failed before: how long nobody has to need it
/// before it ends. Its terminals inherit the variable, and a server that somebody starts there is no such child.
pub(crate) fn pause_without_desktop() -> Option<Duration> {
    let pause = std::env::var(WITHOUT_DESKTOP).ok()?;
    crate::common::is_service_owned_server_process()
        .then(|| pause.parse().map_or(FIRST_PAUSE, Duration::from_secs))
}

/// What such a child tells a viewer that wants the picture.
pub(crate) fn why_no_desktop() -> Option<String> {
    pause_without_desktop().map(|pause| {
        format!(
            "The desktop of the remote computer has ended RustDesk again and again, so it goes on without the picture. \
             The terminal and the files work. It tries the desktop again when nobody has been connected for {} and no \
             terminal is open there, or at once with: sudo systemctl restart rustdesk",
            in_words(pause)
        )
    })
}

fn in_words(pause: Duration) -> String {
    let minutes = pause.as_secs() / 60;
    if minutes < 120 { format!("{minutes} minutes") } else { format!("{} hours", (minutes + 30) / 60) }
}

/// In such a child: ends it when nobody has needed it for that long, so that the next one tries the desktop. A
/// terminal goes on without its viewer if he wants that, and what runs there must not be cut off.
pub(crate) async fn end_when_idle(pause: Duration) {
    const LOOK_EVERY: Duration = Duration::from_secs(15);
    let mut idle = Duration::ZERO;
    while idle < pause {
        hbb_common::tokio::time::sleep(LOOK_EVERY).await;
        let is_idle = crate::server::authenticated_connection_reservation_count() == 0
            && !crate::server::terminal_service::has_open_terminal();
        idle = if is_idle { idle + LOOK_EVERY } else { Duration::ZERO };
    }
    hbb_common::log::info!("Nobody needs this server, so the next one tries the desktop again");
    crate::server::request_graceful_shutdown();
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: u64 = 60;
    const HUNG: End = End::Hung { has_answered: true };
    const NEVER_ANSWERED: End = End::Hung { has_answered: false };

    /// Each child runs for so many seconds and ends so. Returns the pause of the next one in minutes, if it does
    /// without the desktop.
    fn run(crashes: &mut Crashes, seconds: u64, end: End) -> Option<u64> {
        let begin = Instant::now();
        crashes.started(begin);
        crashes.ended(begin + Duration::from_secs(seconds), end);
        crashes.pause().map(|pause| pause.as_secs() / MINUTE)
    }

    #[test]
    fn only_failures_in_a_row_cost_the_desktop() {
        let mut crashes = Crashes::default();
        assert_eq!(run(&mut crashes, 1, End::ByItself), None);
        assert_eq!(run(&mut crashes, 1, End::ByItself), None);
        // This one worked.
        assert_eq!(run(&mut crashes, 60 * MINUTE, End::ByItself), None);
        assert_eq!(run(&mut crashes, 1, End::ByItself), None);
        assert_eq!(run(&mut crashes, 1, End::ByItself), None);
        assert_eq!(run(&mut crashes, 1, End::ByItself), Some(10));
        // One that hangs once a week does not cost the picture.
        let mut crashes = Crashes::default();
        for _ in 0..2 * ENOUGH {
            assert_eq!(run(&mut crashes, 7 * 24 * 60 * MINUTE, HUNG), None);
        }
    }

    #[test]
    fn two_that_hang_are_enough() {
        let mut crashes = Crashes::default();
        assert_eq!(run(&mut crashes, 70, HUNG), None);
        assert_eq!(run(&mut crashes, 130, HUNG), Some(10));
        // It can take longer than five minutes until it is certain that one has never answered.
        let mut crashes = Crashes::default();
        assert_eq!(run(&mut crashes, 6 * MINUTE, NEVER_ANSWERED), None);
        assert_eq!(run(&mut crashes, 6 * MINUTE, NEVER_ANSWERED), Some(10));
        let mut crashes = Crashes::default();
        assert_eq!(run(&mut crashes, 1, End::ByItself), None);
        assert_eq!(run(&mut crashes, 70, HUNG), Some(10));
    }

    #[test]
    fn each_pause_is_twice_as_long_until_the_desktop_works() {
        let mut crashes = Crashes::default();
        let fail = |crashes: &mut Crashes| run(crashes, 1, End::ByItself);
        fail(&mut crashes);
        fail(&mut crashes);
        for minutes in [10, 20, 40, 80, 160, 320, 640, 1280, 1440, 1440] {
            assert_eq!(fail(&mut crashes), Some(minutes));
            // Without the desktop: however it ends, the next one tries the desktop, and one failure is enough.
            assert_eq!(run(&mut crashes, minutes * MINUTE, End::ByItself), None);
        }
        // A short success is none.
        assert_eq!(run(&mut crashes, 2 * MINUTE, End::ByItself), None);
        for _ in 0..2 {
            assert_eq!(fail(&mut crashes), None);
        }
        assert_eq!(fail(&mut crashes), Some(1440));
        assert_eq!(run(&mut crashes, 1440 * MINUTE, End::ByItself), None);
        assert_eq!(run(&mut crashes, 5 * MINUTE, End::ByItself), None);
        for _ in 0..2 {
            assert_eq!(fail(&mut crashes), None);
        }
        assert_eq!(fail(&mut crashes), Some(10));
    }

    #[test]
    fn a_service_that_crashes_does_without_the_desktop_for_longer_and_longer() {
        let file = std::env::temp_dir().join(format!("rustdesk-crashes-{}", std::process::id()));
        fs::remove_file(&file).ok();
        let begin = Instant::now();
        let after = |seconds| begin + Duration::from_secs(seconds);
        let start = || ServiceCrashes::begin_with(file.clone(), begin);
        let minutes = |service: &ServiceCrashes| service.pause().map(|pause| pause.as_secs() / MINUTE);
        for _ in 0..ENOUGH {
            assert_eq!(minutes(&start()), None);
        }
        for pause in [10, 20, 40] {
            let mut service = start();
            assert_eq!(minutes(&service), Some(pause));
            service.look_after(after(pause * MINUTE));
            assert_eq!(minutes(&service), Some(pause));
            service.try_desktop_again(begin);
            assert_eq!(minutes(&service), None);
            // One more crash is enough.
        }
        // For two minutes the desktop works, which is not enough to forget the pauses.
        let mut service = start();
        assert_eq!(minutes(&service), Some(80));
        service.try_desktop_again(begin);
        service.look_after(after(2 * MINUTE));
        for _ in 0..ENOUGH {
            assert_eq!(minutes(&start()), None);
        }
        let mut service = start();
        assert_eq!(minutes(&service), Some(160));
        // Another desktop begins at ten again, now and the next time.
        service.session_changed();
        assert_eq!(minutes(&service), Some(10));
        service.try_desktop_again(begin);
        let mut service = start();
        assert_eq!(minutes(&service), Some(20));
        service.try_desktop_again(begin);
        service.look_after(after(5 * MINUTE));
        assert!(!file.exists(), "everything is forgotten");
        for _ in 0..ENOUGH {
            assert_eq!(minutes(&start()), None);
        }
        assert_eq!(minutes(&start()), Some(10));
        // One that was stopped has not crashed.
        for _ in 0..2 * ENOUGH {
            let mut service = start();
            assert_eq!(minutes(&service), None);
            service.end();
            assert!(!file.exists());
        }
    }

    #[test]
    fn a_pause_is_named_as_people_do() {
        let named: Vec<_> = (0..9).map(|tries| in_words(pause_after(tries))).collect();
        let hours = ["3 hours", "5 hours", "11 hours", "21 hours", "24 hours"];
        assert_eq!(named[..4], ["10 minutes", "20 minutes", "40 minutes", "80 minutes"]);
        assert_eq!(named[4..], hours);
    }
}
