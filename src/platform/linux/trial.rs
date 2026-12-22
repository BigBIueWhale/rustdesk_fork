//! The first minutes of a version after an update. Nobody sits in front of this computer, so a version
//! that does not serve gives its place back to the former one, which `res/way-back` has kept.

use super::{connections::Channel, service_child::ServiceChild, stop_server};
use crate::ipc::SensitivePassword;
use hbb_common::{
    anyhow::anyhow,
    bail,
    config::{Config, PermanentPasswordPrsRead},
    cpace, log,
    sodiumoxide::base64,
    tcp::FramedStream,
    timeout, tokio, ResultType,
};
use std::{
    io,
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::Path,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const STATE: &str = "/var/lib/rustdesk-former";
/// A slow computer is busy with everything else when the service starts.
pub(super) const LIMIT: Duration = Duration::from_secs(5 * 60);
/// After this time, a server child that nobody can log in to gives way to another one.
const PATIENCE: Duration = Duration::from_secs(60);
const ANSWER_LIMIT: Duration = Duration::from_secs(10);
/// As in `res/way-back`: after a crash within this time, the former version is still there.
const PROBATION: Duration = Duration::from_secs(10 * 60);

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

/// Not with the code for the settings: that may be what is wrong with this version.
fn holds_password(settings: &str) -> bool {
    settings.lines().any(|line| line.strip_prefix("password_prs = ").is_some_and(|value| value.len() > 2))
}

/// Whether somebody could log in, within `limit`, or why not. `is_ready` says so of the service itself.
/// `start` starts a server child with this password. It belongs to root and gets no connection from outside,
/// so neither a program of the desktop nor a stranger can fail this for it.
pub(super) fn serves(
    limit: Duration,
    running: &AtomicBool,
    mut is_ready: impl FnMut() -> ResultType<()>,
    start: impl Fn(&SensitivePassword) -> ResultType<Arc<ServiceChild>>,
    lets_in: impl Fn(&Channel, &SensitivePassword) -> ResultType<()>,
) -> ResultType<()> {
    const PAUSE: Duration = Duration::from_secs(1);
    let began = Instant::now();
    let mut child: Option<Arc<ServiceChild>> = None;
    let mut started = began;
    let mut its_password = password();
    let mut serves = Err(anyhow!("nothing was tried"));
    while serves.is_err() && running.load(Ordering::SeqCst) && began.elapsed() < limit {
        let is_ready = is_ready();
        if started.elapsed() >= PATIENCE {
            end(&mut child);
        }
        if child.is_none() {
            its_password = password();
        }
        let current = match &child {
            Some(current) => Arc::clone(current),
            None => match start(&its_password) {
                Ok(new) => {
                    started = Instant::now();
                    Arc::clone(child.insert(new))
                }
                Err(err) => {
                    log::error!("The server child does not start: {err}");
                    serves = Err(anyhow!("its server does not start: {err}"));
                    std::thread::sleep(PAUSE);
                    continue;
                }
            },
        };
        let is_let_in = lets_in(&current.connections, &its_password);
        // One that has ended has answered everything.
        std::thread::sleep(PAUSE);
        serves = match current.try_wait() {
            Ok(None) => is_ready.and(is_let_in),
            Ok(Some(status)) => {
                child = None;
                Err(anyhow!("its server ends at once: {status}"))
            }
            Err(err) => Err(err.into()),
        };
        if let Err(err) = &serves {
            log::error!("Nobody can log in to this version: {err}");
        }
    }
    end(&mut child);
    // Whoever stops the service has not waited for an answer.
    if running.load(Ordering::SeqCst) { serves } else { Ok(()) }
}

fn end(child: &mut Option<Arc<ServiceChild>>) {
    if let Err(err) = stop_server(child) {
        log::error!("The server child of the trial does not end: {err}");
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

/// Both ends of a connection.
fn connect_to_itself() -> io::Result<(TcpStream, TcpStream)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let viewer = TcpStream::connect_timeout(&listener.local_addr()?, Duration::from_secs(2))?;
    listener.set_nonblocking(true)?;
    let (visitor, address) = listener.accept()?;
    if address != viewer.local_addr()? {
        return Err(io::Error::new(io::ErrorKind::Other, "another program was faster"));
    }
    Ok((viewer, visitor))
}

#[tokio::main(flavor = "current_thread")]
async fn prove(viewer: TcpStream, password: &str) -> ResultType<()> {
    let address = viewer.peer_addr()?;
    viewer.set_nonblocking(true)?;
    let mut viewer = FramedStream::from(tokio::net::TcpStream::from_std(viewer)?, address);
    let proved = cpace::run_initiator(&mut viewer, password);
    match timeout(ANSWER_LIMIT.as_millis() as u64, proved).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(err)) => bail!("its server does not take the right password: {err:?}"),
        Err(_) => bail!("its server does not answer"),
    }
}

pub(super) fn go_back(why: &hbb_common::anyhow::Error) {
    call(&["back", &why.to_string()]);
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
            std::thread::spawn(|| call(&["passed"]));
        }
    }
}

fn call(step: &[&str]) {
    match Command::new("/usr/lib/rustdesk-fork/way-back").args(step).status() {
        Ok(status) if status.success() => {}
        result => log::error!("The step {step:?} after the update has failed: {result:?}"),
    }
}

/// The way back takes the settings of the former version along, but nothing that an administrator has
/// replaced since. This comes before the change.
pub(crate) fn forget_former_settings() -> io::Result<()> {
    if !crate::platform::is_root() {
        // These are the settings of an account that runs its own server.
        return Ok(());
    }
    let state = Path::new(STATE);
    let forgotten = state.join("replaced");
    match std::fs::rename(state.join("settings"), &forgotten) {
        Ok(()) => std::fs::remove_dir_all(&forgotten),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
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

    #[test]
    fn only_the_right_password_counts() {
        const RIGHT: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
        for (password, is_right) in [(RIGHT, true), ("AAAAAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=", false)] {
            let (viewer, visitor) = connect_to_itself().unwrap();
            let host = std::thread::spawn(move || {
                let runtime = tokio::runtime::Runtime::new().unwrap();
                runtime.block_on(async {
                    visitor.set_nonblocking(true).unwrap();
                    let mut visitor = tokio::net::TcpStream::from_std(visitor).unwrap();
                    cpace::run_responder(&mut visitor, RIGHT).await.is_ok()
                })
            });
            assert_eq!(prove(viewer, password).is_ok(), is_right);
            assert_eq!(host.join().unwrap(), is_right);
        }
        let (viewer, visitor) = connect_to_itself().unwrap();
        drop(visitor);
        assert!(prove(viewer, RIGHT).is_err(), "nobody is there");
    }

    #[test]
    fn a_password_in_the_former_settings_is_seen() {
        assert!(holds_password("enc_id = '00x'\npassword_prs = '01QUJD'\n"));
        assert!(!holds_password("enc_id = '00x'\npassword_prs = ''\nsalt = 'abc'\n"));
        assert!(!holds_password(""));
    }
}
