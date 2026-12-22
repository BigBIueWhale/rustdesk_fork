//! The server child of the root service, and the one way between the two.
//!
//! The child inherits a socket as its standard input. Root writes there what the child needs: at
//! its start, and again after every change. The child answers with one byte once that is in use.
//! Before the first state, root writes the secret of the login tickets, which never changes. The
//! public port comes along with a state (`door_handover`).
//! No path, no listener and no other process takes part, so nobody else can hold a change up.

use super::door_handover::{self, Heartbeat};
use crate::{
    direct_service::{
        door::Door,
        guesses::{inherit_server_secret, SECRET_BYTES},
    },
    ipc::{zeroize_sensitive_bytes, SensitivePassword},
};
use hbb_common::{anyhow::anyhow, bail, libc, log, ResultType};
use std::{
    fs::File,
    io::{self, Read as _, Write as _},
    os::{
        fd::{AsFd as _, AsRawFd as _, OwnedFd},
        unix::net::UnixStream,
    },
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// A password that was changed can be used for this long at most.
const ANSWER_LIMIT: Duration = Duration::from_secs(4);
const FIRST_STATE_LIMIT: Duration = Duration::from_secs(10);
/// A child that a signal has stopped goes on after this time.
pub(super) const STOPPED_LIMIT: Duration = Duration::from_secs(10);
/// Base64 of the 32 bytes that are derived from the password. No password is an empty text.
const PRS_BYTES: usize = 44;
/// The recording setting, the length of the text, and the text.
const STATE_BYTES: usize = 2 + PRS_BYTES;

/// Everything that the child takes from root. It is always sent whole.
pub(crate) struct ServiceChildState {
    pub(crate) prs: SensitivePassword,
    pub(crate) record_incoming: bool,
}

struct StateBytes([u8; STATE_BYTES]);

impl Drop for StateBytes {
    fn drop(&mut self) {
        zeroize_sensitive_bytes(&mut self.0);
    }
}

fn write_state(socket: &mut UnixStream, state: &ServiceChildState) -> io::Result<()> {
    let prs = state.prs.as_bytes();
    if !matches!(prs.len(), 0 | PRS_BYTES) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = StateBytes([0; STATE_BYTES]);
    bytes.0[0] = u8::from(state.record_incoming);
    bytes.0[1] = prs.len() as u8;
    bytes.0[2..2 + prs.len()].copy_from_slice(prs);
    socket.write_all(&bytes.0)
}

fn read_state(socket: &mut UnixStream) -> io::Result<ServiceChildState> {
    let mut bytes = StateBytes([0; STATE_BYTES]);
    socket.read_exact(&mut bytes.0)?;
    let prs = bytes.0[2..]
        .get(..usize::from(bytes.0[1]))
        .and_then(|prs| std::str::from_utf8(prs).ok())
        .ok_or(io::ErrorKind::InvalidData)?;
    Ok(ServiceChildState {
        prs: SensitivePassword::new(prs.to_owned()),
        record_incoming: bytes.0[0] != 0,
    })
}

struct Link {
    socket: UnixStream,
    /// States that the child has not answered yet.
    unanswered: usize,
}

impl Link {
    /// Without a `door`, nothing changed about the public port.
    fn send(&mut self, state: &ServiceChildState, door: Option<&Door>) -> io::Result<()> {
        door_handover::tell(&self.socket, door)?;
        write_state(&mut self.socket, state)?;
        self.unanswered += 1;
        Ok(())
    }

    fn wait_answered(&mut self, deadline: Instant) -> io::Result<()> {
        while self.unanswered > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.socket.set_read_timeout(Some(left))?;
            self.socket.read_exact(&mut [0])?;
            self.unanswered -= 1;
        }
        Ok(())
    }
}

/// The child that root started. Its exit is observed and its signals are sent under one lock, so a
/// signal never reaches another process that got the same PID.
pub(super) struct ServiceChild {
    process: Mutex<Child>,
    link: Mutex<Link>,
    stopped_since: Mutex<Option<Instant>>,
    heartbeat: Heartbeat,
}

/// The child that is in use. A launch holds this lock while it reads root's state for the child, so
/// a change is either read by the launch, or it finds the child here.
static CURRENT: Mutex<Option<Arc<ServiceChild>>> = Mutex::new(None);

pub(super) fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl ServiceChild {
    pub(super) fn launch(
        command: &mut Command,
        ticket_secret: &[u8; SECRET_BYTES],
        door: &Door,
        stored_state: impl FnOnce() -> ResultType<ServiceChildState>,
    ) -> ResultType<Arc<Self>> {
        let (socket, inherited) = UnixStream::pair()?;
        let mut current = locked(&CURRENT);
        let state = stored_state()?;
        command.stdin(Stdio::from(OwnedFd::from(inherited)));
        let mut process = command.spawn()?;
        // Nobody but the child holds the other end now, so its exit closes the link.
        command.stdin(Stdio::null());
        let mut link = Link {
            socket,
            unanswered: 0,
        };
        let written = link
            .socket
            .write_all(ticket_secret)
            .and_then(|()| Heartbeat::with(&link.socket))
            .and_then(|heartbeat| link.send(&state, Some(door)).map(|()| heartbeat));
        let heartbeat = match written {
            Ok(heartbeat) => heartbeat,
            Err(err) => {
                process.kill()?;
                process.wait()?;
                bail!("The new server child took no state: {err}");
            }
        };
        let child = Arc::new(Self {
            process: Mutex::new(process),
            link: Mutex::new(link),
            stopped_since: Mutex::new(None),
            heartbeat,
        });
        *current = Some(Arc::clone(&child));
        Ok(child)
    }

    /// Whether the child has shown since the last call that it serves the public port.
    pub(super) fn has_shown_life(&self) -> bool {
        self.heartbeat.has_turned()
    }

    pub(super) fn id(&self) -> u32 {
        locked(&self.process).id()
    }

    pub(super) fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        locked(&self.process).try_wait()
    }

    pub(super) fn signal(&self, signal: libc::c_int) -> io::Result<()> {
        let mut process = locked(&self.process);
        if process.try_wait()?.is_none() && unsafe { libc::kill(process.id() as _, signal) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// One signal of any program of the user stops the child, and nobody could connect from then on.
    /// A child that is killed is replaced, so one that is stopped has to go on.
    pub(super) fn continue_if_stopped(&self, limit: Duration) -> io::Result<()> {
        // The state follows the name of the program, which can contain anything.
        let status = std::fs::read_to_string(format!("/proc/{}/stat", self.id()))?;
        let is_stopped = status
            .rsplit_once(") ")
            .is_some_and(|(_, rest)| rest.starts_with('T'));
        let mut stopped_since = locked(&self.stopped_since);
        if !is_stopped {
            *stopped_since = None;
        } else if stopped_since.get_or_insert_with(Instant::now).elapsed() >= limit {
            log::warn!("Service child pid {} was stopped and goes on now", self.id());
            self.signal(libc::SIGCONT)?;
            *stopped_since = None;
        }
        Ok(())
    }

    /// The state is read while the link is held. Of two changes at the same time, the one that sends
    /// last has then seen both, and no former password follows a new one.
    fn update(
        &self,
        door: Option<&Door>,
        stored_state: impl FnOnce() -> ResultType<ServiceChildState>,
    ) -> ResultType<()> {
        let mut link = locked(&self.link);
        link.send(&stored_state()?, door)?;
        Ok(link.wait_answered(Instant::now() + ANSWER_LIMIT)?)
    }

    /// Bring the child in line with what root has stored, and with the public port if that changed.
    /// A child that does not answer is killed, and the service starts another one.
    pub(super) fn bring_in_line(
        &self,
        door: Option<&Door>,
        stored_state: impl FnOnce() -> ResultType<ServiceChildState>,
    ) -> ResultType<()> {
        let Err(err) = self.update(door, stored_state) else {
            return Ok(());
        };
        // After this signal, the child never runs its own code again.
        self.signal(libc::SIGKILL)
            .map_err(|kill| anyhow!("The server child may still use the former state: {kill}"))?;
        log::warn!("Killed service child pid {}, which did not take a change: {err}", self.id());
        Ok(())
    }
}

/// Bring the child that is in use in line with what root has stored.
pub(crate) fn update_service_child(
    stored_state: impl FnOnce() -> ResultType<ServiceChildState>,
) -> ResultType<()> {
    match locked(&CURRENT).clone() {
        Some(child) => child.bring_in_line(None, stored_state),
        None => Ok(()),
    }
}

static SUPERVISOR: Mutex<Option<UnixStream>> = Mutex::new(None);

/// In the child, before it starts anything: keep the link away from its own children.
pub fn take_supervisor_link() -> io::Result<()> {
    let input = io::stdin();
    let link = input.as_fd().try_clone_to_owned()?;
    let null = File::open("/dev/null")?;
    if unsafe { libc::dup2(null.as_raw_fd(), libc::STDIN_FILENO) } < 0 {
        return Err(io::Error::last_os_error());
    }
    *locked(&SUPERVISOR) = Some(UnixStream::from(link));
    Ok(())
}

/// In the child: use what root has stored, now and after every change.
pub(crate) fn follow_supervisor(
    install: impl Fn(ServiceChildState) -> ResultType<()> + Send + 'static,
) -> ResultType<()> {
    let mut link = locked(&SUPERVISOR)
        .take()
        .ok_or_else(|| anyhow!("The server child has no link to its service"))?;
    link.set_read_timeout(Some(FIRST_STATE_LIMIT))?;
    let mut ticket_secret = [0; SECRET_BYTES];
    link.read_exact(&mut ticket_secret)?;
    inherit_server_secret(ticket_secret);
    door_handover::take_heartbeat(&link)?;
    let mut next = move |limit| -> ResultType<()> {
        link.set_read_timeout(limit)?;
        door_handover::hear(&link)?;
        install(read_state(&mut link)?)?;
        Ok(link.write_all(&[1])?)
    };
    next(Some(FIRST_STATE_LIMIT))?;
    std::thread::Builder::new()
        .name("rustdesk-service-link".to_owned())
        .spawn(move || loop {
            if let Err(err) = next(None) {
                // Which password counts is unknown from here on.
                log::error!("The server child lost its service: {err}");
                unsafe { libc::_exit(1) };
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRS: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
    /// Takes the secret and the heartbeat and then, again and again, the port with a state of 46
    /// bytes, and answers it.
    const ANSWERS: &str = "[ $(head -c 32 | tr -d '\\007' | wc -c) = 0 ] || exit
        [ $(head -c 1 | wc -c) = 1 ] || exit
        while [ $(head -c 47 | wc -c) = 47 ]; do printf 1 >&0; done";
    /// `CURRENT` belongs to the whole process.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    fn state(prs: &str, record_incoming: bool) -> ServiceChildState {
        ServiceChildState {
            prs: SensitivePassword::new(prs.to_owned()),
            record_incoming,
        }
    }

    /// A child that answers each state, like the real one, or that only holds the link.
    fn launch(script: &str) -> Arc<ServiceChild> {
        ServiceChild::launch(
            Command::new("/bin/sh").args(["-c", script]),
            &[7; SECRET_BYTES],
            &Door::default(),
            || Ok(state(PRS, true)),
        )
        .unwrap()
    }

    fn exits(child: &ServiceChild) -> bool {
        for _ in 0..200 {
            if child.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn a_state_arrives_whole() {
        let (mut root, mut child) = UnixStream::pair().unwrap();
        for (prs, record_incoming) in [(PRS, true), (PRS, false), ("", true), ("", false)] {
            write_state(&mut root, &state(prs, record_incoming)).unwrap();
            let received = read_state(&mut child).unwrap();
            assert_eq!(received.prs.as_str(), prs);
            assert_eq!(received.record_incoming, record_incoming);
        }
        assert!(write_state(&mut root, &state("short", true)).is_err());
        drop(root);
        assert!(read_state(&mut child).is_err());
    }

    #[test]
    fn the_child_takes_the_secret_first_and_then_every_state_and_the_port() {
        let _one = locked(&ONE_AT_A_TIME);
        let (mut root, child) = UnixStream::pair().unwrap();
        root.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        *locked(&SUPERVISOR) = Some(child);
        root.write_all(&[7; SECRET_BYTES]).unwrap();
        let _heartbeat = Heartbeat::with(&root).unwrap();
        let mut door = Door::default();
        door_handover::tell(&root, Some(&door)).unwrap();
        write_state(&mut root, &state("", true)).unwrap();
        let (seen, states) = std::sync::mpsc::channel();
        follow_supervisor(move |state| {
            Ok(seen.send((state.prs.as_str().to_owned(), state.record_incoming))?)
        })
        .unwrap();
        // The first state is in use before the child goes on.
        assert_eq!(states.try_recv().unwrap(), (String::new(), true));
        root.read_exact(&mut [0]).unwrap();
        // The first password, and then the port that the service opens for it.
        door.follow(true, Instant::now(), || std::net::TcpListener::bind("127.0.0.1:0"));
        for news in [None, Some(&door), None] {
            door_handover::tell(&root, news).unwrap();
            write_state(&mut root, &state(PRS, false)).unwrap();
            root.read_exact(&mut [0]).unwrap();
            assert_eq!(states.try_recv().unwrap(), (PRS.to_owned(), false));
        }
        let taken = hbb_common::tokio::runtime::Runtime::new().unwrap().block_on(async {
            door_handover::take_public_port().await.unwrap().local_addr()
        });
        assert_eq!(taken.unwrap(), door.listener().unwrap().local_addr().unwrap());
        // Without the other end, the child would end this process.
        std::mem::forget(root);
    }

    #[test]
    fn a_child_that_answers_stays_and_a_silent_one_is_killed() {
        let _one = locked(&ONE_AT_A_TIME);
        let child = launch(ANSWERS);
        for _ in 0..3 {
            update_service_child(|| Ok(state("", false))).unwrap();
            assert!(child.try_wait().unwrap().is_none());
        }
        child.signal(libc::SIGKILL).unwrap();
        assert!(exits(&child));

        // The owner of the desktop can stop the child, and then it answers nothing.
        let child = launch("exec sleep 60");
        child.signal(libc::SIGSTOP).unwrap();
        let began = Instant::now();
        update_service_child(|| Ok(state("", false))).unwrap();
        assert!(began.elapsed() < ANSWER_LIMIT + Duration::from_secs(1));
        assert!(exits(&child));
    }

    #[test]
    fn a_stopped_child_goes_on() {
        let _one = locked(&ONE_AT_A_TIME);
        let child = launch("exec sleep 60");
        let state = || {
            let status = std::fs::read_to_string(format!("/proc/{}/stat", child.id())).unwrap();
            status.rsplit_once(") ").unwrap().1.chars().next().unwrap()
        };
        child.signal(libc::SIGSTOP).unwrap();
        while state() != 'T' {
            std::thread::sleep(Duration::from_millis(5));
        }
        child.continue_if_stopped(Duration::from_secs(60)).unwrap();
        assert_eq!(state(), 'T');
        child.continue_if_stopped(Duration::ZERO).unwrap();
        assert_ne!(state(), 'T');
        child.signal(libc::SIGKILL).unwrap();
        assert!(exits(&child));
    }

    #[test]
    fn a_change_reads_the_state_only_when_it_is_its_turn_to_send() {
        let _one = locked(&ONE_AT_A_TIME);
        let child = launch(ANSWERS);
        let (reads, read) = std::sync::mpsc::channel();
        let turn = locked(&child.link);
        let change = std::thread::spawn(move || {
            update_service_child(|| {
                reads.send(()).unwrap();
                Ok(state("", false))
            })
        });
        // What it had read by now could be older than what the change before it sends.
        assert!(read.recv_timeout(Duration::from_millis(300)).is_err());
        drop(turn);
        change.join().unwrap().unwrap();
        assert!(read.try_recv().is_ok());
        assert!(child.try_wait().unwrap().is_none());
        child.signal(libc::SIGKILL).unwrap();
        assert!(exits(&child));
    }

    #[test]
    fn a_state_that_root_cannot_read_ends_the_child_with_the_former_one() {
        let _one = locked(&ONE_AT_A_TIME);
        let child = launch("exec sleep 60");
        update_service_child(|| bail!("damaged")).unwrap();
        assert!(exits(&child));
    }

    #[test]
    fn a_stop_ends_a_child_that_ignores_it() {
        let _one = locked(&ONE_AT_A_TIME);
        for script in ["exec sleep 60", "trap '' TERM; sleep 60; sleep 60"] {
            let child = launch(script);
            let mut server = Some(Arc::clone(&child));
            std::thread::sleep(Duration::from_millis(200));
            super::super::stop_server_within(&mut server, Duration::from_millis(500)).unwrap();
            assert!(server.is_none());
            assert!(child.try_wait().unwrap().is_some());
        }
    }

    #[test]
    fn a_child_that_cannot_start_is_an_error_and_leaves_nothing() {
        let _one = locked(&ONE_AT_A_TIME);
        let mut missing = Command::new("/no-such-server-child");
        let state = || Ok(state(PRS, true));
        let door = Door::default();
        assert!(ServiceChild::launch(&mut missing, &[7; SECRET_BYTES], &door, state).is_err());
        assert!(ServiceChild::launch(
            &mut Command::new("/bin/true"),
            &[7; SECRET_BYTES],
            &door,
            || bail!("damaged")
        )
        .is_err());
    }

    #[test]
    fn a_signal_after_the_exit_reaches_nobody() {
        let _one = locked(&ONE_AT_A_TIME);
        // It ends only after root has written the secret and the first state.
        let child = launch("head -c 80 > /dev/null");
        assert!(exits(&child));
        child.signal(libc::SIGKILL).unwrap();
        update_service_child(|| Ok(state("", false))).unwrap();
    }
}
