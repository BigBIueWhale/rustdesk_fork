//! The first minutes of a version after an update. Nobody sits in front of this computer, so a version
//! that does not serve gives its place back to the former one, which `res/way-back` has kept.

use super::{service_child::ServiceChild, stop_server, systemd::ServiceNotification};
use hbb_common::{log, ResultType};
use std::{
    path::Path,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const STATE: &str = "/var/lib/rustdesk-former";
/// It counts from the start of the service, when a slow computer is busy with everything else.
pub(super) const LIMIT: Duration = Duration::from_secs(5 * 60);
/// As in `res/way-back`: after a crash within this time, the former version is still there.
const PROBATION: Duration = Duration::from_secs(10 * 60);

pub(super) fn is_due() -> bool {
    Path::new("/usr/share/rustdesk-former").exists() && Path::new(STATE).exists()
}

/// Whether a server child runs and takes connections. `start` starts one that belongs to root, so no
/// program of the desktop can fail this for it.
pub(super) fn serves(
    limit: Duration,
    running: &AtomicBool,
    notification: &mut ServiceNotification,
    start: impl Fn() -> ResultType<Arc<ServiceChild>>,
) -> bool {
    const PAUSE: Duration = Duration::from_secs(1);
    let began = Instant::now();
    let mut child = None;
    let mut serves = false;
    while !serves && running.load(Ordering::SeqCst) && began.elapsed() < limit {
        if let Err(err) = notification.alive() {
            log::debug!("systemd took no sign of life: {err}");
        }
        let current = match child.take() {
            Some(current) => current,
            None => match start() {
                Ok(started) => started,
                Err(err) => {
                    log::error!("The server child does not start: {err}");
                    std::thread::sleep(PAUSE);
                    continue;
                }
            },
        };
        let is_answered = (current.connections.ask()).is_ok_and(|ask| ask.is_answered_within(PAUSE * 10));
        // One that has ended has answered everything.
        std::thread::sleep(PAUSE);
        match current.try_wait() {
            Ok(None) => {
                serves = is_answered;
                child = Some(current);
            }
            ended => log::error!("The server child has ended: {ended:?}"),
        }
    }
    if let Err(err) = stop_server(&mut child) {
        log::error!("The server child of the trial does not end: {err}");
    }
    serves || !running.load(Ordering::SeqCst)
}

pub(super) fn go_back() {
    call("back");
}

/// What the loop of the service does in each round.
pub(super) struct Probation {
    next_look: Instant,
}

impl Probation {
    pub(super) fn new() -> Self {
        Self {
            next_look: Instant::now() + PROBATION,
        }
    }

    pub(super) fn look_after(&mut self) {
        if Instant::now() < self.next_look {
            return;
        }
        self.next_look = Instant::now() + Duration::from_secs(60);
        if is_due() {
            std::thread::spawn(|| call("passed"));
        }
    }
}

fn call(what: &str) {
    match Command::new("/usr/lib/rustdesk-fork/way-back").arg(what).status() {
        Ok(status) if status.success() => {}
        result => log::error!("The step '{what}' after the update has failed: {result:?}"),
    }
}

/// The way back takes the settings of the former version along, but no password and no port that an
/// administrator has replaced since. This comes before the change.
pub(crate) fn forget_former_settings() -> std::io::Result<()> {
    let state = Path::new(STATE);
    let forgotten = state.join("replaced");
    match std::fs::rename(state.join("settings"), &forgotten) {
        Ok(()) => std::fs::remove_dir_all(&forgotten),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// The version whose update did not serve, if that is why this one runs.
pub fn failed_update() -> Option<String> {
    let program = std::env::current_exe().ok()?;
    let version = std::fs::read_to_string(program.with_file_name("failed-update")).ok()?;
    // A power cut can end an update before the package counts as the new one.
    Some(version.trim().to_owned())
        .filter(|version| !version.is_empty() && version != env!("RUSTDESK_FORK_VERSION"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        direct_service::door::DoorState, platform::linux::service_child::ServiceChildState,
    };

    #[test]
    fn a_child_that_ends_or_hangs_does_not_pass() {
        for script in ["exit 1", "exec sleep 60"] {
            let start = || {
                ServiceChild::launch(
                    Command::new("/bin/sh").args(["-c", script]),
                    4002,
                    false,
                    &[7; 32],
                    DoorState::NoPassword,
                    |_| Ok(ServiceChildState::of_nobody()),
                )
            };
            let mut notification = ServiceNotification::from_environment().unwrap();
            let limit = Duration::from_secs(3);
            assert!(!serves(limit, &AtomicBool::new(true), &mut notification, start), "{script}");
        }
    }
}
