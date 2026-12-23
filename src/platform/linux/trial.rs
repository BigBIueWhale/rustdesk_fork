//! The first start of a version after an update. Nobody sits in front of this computer, so a version that
//! does not serve gives its place back to the former one, which `res/way-back` has kept.

use super::{connections::Channel, service_child::ServiceChild, stop_server};
use crate::{
    ipc::SensitivePassword,
    trial::{self, connect_to_itself, holds_password, prove, ANSWER_LIMIT},
};
use hbb_common::{
    bail,
    config::{Config, PermanentPasswordPrsRead},
    log,
    sodiumoxide::base64,
    ResultType,
};
use std::{
    path::Path,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

pub(super) use crate::trial::LIMIT;

const STATE: &str = "/var/lib/rustdesk-former";
pub(super) fn is_due() -> bool {
    Path::new("/usr/share/rustdesk-former").exists() && Path::new(STATE).exists()
}

/// The password of the service. If there is none, or each account still has one of an older version, any
/// other will do: nobody else can reach the server child that gets it.
fn password() -> SensitivePassword {
    let prs = match Config::read_permanent_password_prs() {
        PermanentPasswordPrsRead::Available(prs) if !Config::has_former_passwords() => prs,
        _ => base64::encode(hbb_common::rand::random::<[u8; 32]>(), base64::Variant::Original),
    };
    SensitivePassword::new(prs)
}

/// Whether the former version had a password and this one finds none. Then it opens no port.
pub(super) fn has_lost_password() -> bool {
    let is_there = |file| {
        let settings = std::fs::read_to_string(Path::new(STATE).join("settings").join(file));
        settings.is_ok_and(|settings| holds_password(&settings))
    };
    !Config::has_permanent_password()
        && !Config::has_former_passwords()
        && ["RustDesk.toml", "RustDesk_password.toml"].into_iter().any(is_there)
}

/// See `crate::trial`.
pub(super) fn serves(
    limit: Duration,
    running: &AtomicBool,
    is_ready: impl FnMut() -> ResultType<()>,
    start: impl Fn(&SensitivePassword) -> ResultType<Arc<ServiceChild>>,
    lets_in: impl Fn(&Channel, &SensitivePassword) -> ResultType<()>,
) -> ResultType<()> {
    let is_running = || running.load(Ordering::SeqCst);
    trial::serves(limit, is_running, is_ready, password, start, |child, password| lets_in(&child.connections, password))
}

impl trial::Child for Arc<ServiceChild> {
    fn has_ended(&self) -> ResultType<Option<String>> {
        Ok(self.try_wait()?.map(|status| status.to_string()))
    }

    fn end(self) {
        if let Err(err) = stop_server(&mut Some(self)) {
            log::error!("The server child of the trial does not end: {err}");
        }
    }
}

/// Logs in like a viewer, up to the proof of the password.
pub(super) fn lets_owner_in(connections: &Channel, password: &SensitivePassword) -> ResultType<()> {
    let (viewer, visitor) = match connect_to_itself() {
        Ok(both) => both,
        // A packet filter may forbid it, which says nothing about this version.
        Err(err) => {
            log::warn!("The password cannot be tried: {err}");
            if !connections.ask()?.is_answered_within(ANSWER_LIMIT) {
                bail!("its server takes no connections");
            }
            return Ok(());
        }
    };
    connections.pass(&visitor)?;
    drop(visitor);
    prove(viewer, password.as_str())
}

pub(super) fn go_back(why: &hbb_common::anyhow::Error) {
    call(&["back", &why.to_string()]);
}

/// From here on nothing leads back: whoever can crash the service must not bring an older version back, with
/// the holes that this one closes.
pub(super) fn passed() {
    call(&["passed"]);
}

fn call(step: &[&str]) {
    match Command::new("/usr/lib/rustdesk-fork/way-back").args(step).status() {
        Ok(status) if status.success() => {}
        result => log::error!("The step {step:?} after the update has failed: {result:?}"),
    }
}

/// The version whose update did not serve, if that is why this one runs.
pub fn failed_update() -> Option<String> {
    let program = std::env::current_exe().ok()?;
    let version = std::fs::read_to_string(program.with_file_name("failed-update")).ok()?;
    Some(version.trim().to_owned()).filter(|version| !version.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        direct_service::door::DoorState, platform::linux::service_child::ServiceChildState,
    };

    #[test]
    fn only_a_version_that_lets_its_owner_in_passes() {
        type LetsIn = fn(&Channel, &SensitivePassword) -> ResultType<()>;
        let tried = |script: &'static str, is_ready: bool, lets_in: LetsIn| {
            let start = |password: &SensitivePassword| {
                ServiceChild::launch(
                    Command::new("/bin/sh").args(["-c", script]),
                    4002,
                    false,
                    &[7; 32],
                    DoorState::Open,
                    |_| Ok(ServiceChildState::with(password)),
                )
            };
            let limit = Duration::from_secs(3);
            let is_ready = || if is_ready { Ok(()) } else { bail!("not ready") };
            serves(limit, &AtomicBool::new(true), is_ready, start, lets_in).is_ok()
        };
        let takes_connections: LetsIn = |connections, _| {
            if connections.ask()?.is_answered_within(Duration::from_secs(1)) { Ok(()) } else { bail!("silent") }
        };
        assert!(!tried("exit 1", true, takes_connections), "it ends");
        assert!(!tried("exec sleep 60", true, takes_connections), "it hangs");
        assert!(!tried("exec sleep 60", true, |_, _| bail!("refused")), "it refuses the password");
        assert!(!tried("exec sleep 60", false, |_, _| Ok(())), "the service opens no port");
        assert!(tried("exec sleep 60", true, |_, _| Ok(())));
    }
}
