//! What a version does after an update before it stays: it logs in to itself like a viewer. Nobody sits in front of
//! the computer, so one that does not let its owner in gives its place back to the former one.
//!
//! `platform::linux::trial` and `platform::windows::trial` know how the server process gets the connection, and what
//! follows.

#[cfg(any(windows, test))]
pub(crate) mod update_task;

use crate::ipc::SensitivePassword;
use hbb_common::{anyhow::anyhow, bail, cpace, log, tcp::FramedStream, timeout, tokio, ResultType};
use std::{
    io,
    net::{Ipv4Addr, TcpListener, TcpStream},
    time::{Duration, Instant},
};

/// A slow computer is busy with everything else when the service starts.
pub(crate) const LIMIT: Duration = Duration::from_secs(5 * 60);
/// After this time, a server child that nobody can log in to gives way to another one, which gets twice as
/// long. The computer may be slow.
const FIRST_PATIENCE: Duration = Duration::from_secs(60);
pub(crate) const ANSWER_LIMIT: Duration = Duration::from_secs(10);
/// The note beside the program. Its first line names the version that was tried. On Windows, the second says how that went.
pub(crate) const FAILED_UPDATE: &str = "failed-update";
pub(crate) const SETTINGS_WITH_PASSWORD: [&str; 2] = ["RustDesk.toml", "RustDesk_password.toml"];

/// A server process that only the trial can reach.
pub(crate) trait Child {
    /// How it has ended, or nothing while it runs.
    fn has_ended(&self) -> ResultType<Option<String>>;
    fn end(self);
}

/// Whether somebody could log in, within `limit`, or why not. `is_ready` says so of the service itself. `start` starts
/// a server process with this password. It belongs to the system and gets no connection from outside, so neither a
/// program of the desktop nor a stranger can fail this for it.
pub(crate) fn serves<C: Child>(
    limit: Duration,
    is_running: impl Fn() -> bool,
    mut is_ready: impl FnMut() -> ResultType<()>,
    password: impl Fn() -> SensitivePassword,
    start: impl Fn(&SensitivePassword) -> ResultType<C>,
    lets_in: impl Fn(&C, &SensitivePassword) -> ResultType<()>,
) -> ResultType<()> {
    const PAUSE: Duration = Duration::from_secs(1);
    /// Nobody can connect meanwhile. On Windows, a second step looks after the service itself.
    const AFTER_LOGIN: Duration = if cfg!(windows) { Duration::from_millis(200) } else { PAUSE };
    struct Tried<C> {
        child: C,
        password: SensitivePassword,
        /// How much of the time was over.
        started: Duration,
    }
    let mut clock = Clock::start(Instant::now());
    let mut patience = FIRST_PATIENCE;
    let mut tried: Option<Tried<C>> = None;
    let mut serves = Err(anyhow!("nothing was tried"));
    while serves.is_err() && is_running() && clock.spent < limit {
        let is_ready = is_ready();
        if tried.as_ref().is_some_and(|tried| clock.spent - tried.started >= patience) {
            if let Some(former) = tried.take() {
                former.child.end();
            }
            patience *= 2;
        }
        if tried.is_none() {
            let password = password();
            match start(&password) {
                Ok(child) => tried = Some(Tried { child, password, started: clock.spent }),
                Err(err) => serves = Err(anyhow!("its server does not start: {err}")),
            }
        }
        let is_let_in = tried.as_ref().map(|current| lets_in(&current.child, &current.password));
        // One that has ended has answered everything.
        let has_logged_in = is_ready.is_ok() && matches!(is_let_in, Some(Ok(())));
        std::thread::sleep(if has_logged_in { AFTER_LOGIN } else { PAUSE });
        if let (Some(current), Some(is_let_in)) = (&tried, is_let_in) {
            serves = match current.child.has_ended() {
                Ok(None) => is_ready.and(is_let_in),
                Ok(Some(how)) => {
                    tried = None;
                    Err(anyhow!("its server ends at once: {how}"))
                }
                Err(err) => Err(err),
            };
        }
        if let Err(err) = &serves {
            log::error!("Nobody can log in to this version: {err}");
        }
        clock.look(Instant::now());
    }
    if let Some(last) = tried {
        last.child.end();
    }
    // Whoever stops the service has not waited for an answer.
    if is_running() { serves } else { Ok(()) }
}

/// How long the trial has lasted. While the computer sleeps, the clock of Windows goes on, and a version that did not
/// answer just before would have no other chance.
struct Clock {
    spent: Duration,
    last: Instant,
}

impl Clock {
    /// No step of the trial takes longer.
    const LONGEST_STEP: Duration = Duration::from_secs(30);

    fn start(now: Instant) -> Self {
        Self { spent: Duration::ZERO, last: now }
    }

    fn look(&mut self, now: Instant) {
        self.spent += now.duration_since(self.last).min(Self::LONGEST_STEP);
        self.last = now;
    }
}

/// Both ends of a connection. Nobody else can use either. Another program that connects at the same moment is only in the
/// way for that moment.
pub(crate) fn connect_to_itself() -> io::Result<(TcpStream, TcpStream)> {
    let mut connected = try_to_connect_to_itself();
    for _ in 1..10 {
        if connected.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        connected = try_to_connect_to_itself();
    }
    connected
}

fn try_to_connect_to_itself() -> io::Result<(TcpStream, TcpStream)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let viewer = TcpStream::connect_timeout(&listener.local_addr()?, Duration::from_secs(2))?;
    listener.set_nonblocking(true)?;
    let (visitor, address) = listener.accept()?;
    if address != viewer.local_addr()? {
        return Err(io::Error::new(io::ErrorKind::Other, "another program was faster"));
    }
    Ok((viewer, visitor))
}

/// Logs in like a viewer, up to the proof of the password.
#[tokio::main(flavor = "current_thread")]
pub(crate) async fn prove(viewer: TcpStream, password: &str) -> ResultType<()> {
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

/// The version whose update did not serve, if that is why this one runs. On Linux `res/way-back` writes the note, and on
/// Windows the trial does.
pub(crate) fn failed_update() -> Option<String> {
    let program = std::env::current_exe().ok()?;
    let note = std::fs::read_to_string(program.with_file_name(FAILED_UPDATE)).ok()?;
    version_of(&note, env!("RUSTDESK_FORK_VERSION"))
}

fn version_of(note: &str, own: &str) -> Option<String> {
    let version = note.lines().next().unwrap_or_default().trim();
    (!version.is_empty() && version != own).then(|| version.to_owned())
}

/// Whether these settings hold a password. Not with the code for the settings: that may be what is wrong with this
/// version.
pub(crate) fn holds_password(settings: &str) -> bool {
    settings.lines().any(|line| line.strip_prefix("password_prs = ").is_some_and(|value| value.len() > 2))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_version_that_runs_has_not_failed() {
        assert_eq!(version_of("1.4.7-hardened.8\n", "1.4.7-hardened.7").as_deref(), Some("1.4.7-hardened.8"));
        assert_eq!(version_of("1.4.7-hardened.8\n", "1.4.7-hardened.8"), None);
        assert_eq!(version_of("1.4.7-hardened.8\nfailed: it hangs\n", "1.4.7-hardened.7").as_deref(), Some("1.4.7-hardened.8"));
        assert_eq!(version_of("1.4.7-hardened.8\npassed\n", "1.4.7-hardened.8"), None);
        assert_eq!(version_of("\n", "1.4.7-hardened.7"), None);
        assert_eq!(version_of("", "1.4.7-hardened.7"), None);
    }

    #[test]
    fn a_computer_that_sleeps_during_the_trial_does_not_end_it() {
        let begin = Instant::now();
        let mut clock = Clock::start(begin);
        clock.look(begin + Duration::from_secs(11));
        assert_eq!(clock.spent, Duration::from_secs(11));
        clock.look(begin + Duration::from_secs(8 * 60 * 60));
        assert_eq!(clock.spent, Duration::from_secs(41));
        clock.look(begin + Duration::from_secs(8 * 60 * 60 + 5));
        assert_eq!(clock.spent, Duration::from_secs(46));
    }

    #[test]
    fn a_password_in_the_former_settings_is_seen() {
        assert!(holds_password("enc_id = '00x'\npassword_prs = '01QUJD'\n"));
        assert!(!holds_password("enc_id = '00x'\npassword_prs = ''\nsalt = 'abc'\n"));
        assert!(!holds_password(""));
    }
}
