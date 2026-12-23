//! The server child of the root service, and the one way between the two.
//!
//! The child inherits a socket as its standard input. Root writes there what the child needs: at
//! its start, and again after every change. The child answers once that is in use, by closing the
//! descriptor that came with it. Before the first state, root writes the secret of the login tickets,
//! which never changes, and passes the way for the connections (`connections`).
//! No path, no listener and no other process takes part, so nobody else can hold a change up.

use super::{
    connections::{self, Channel},
    descriptors::{self, Question},
};
use crate::{
    direct_service::{
        door::DoorState,
        guesses::{inherit_server_secret, SECRET_BYTES},
    },
    ipc::{zeroize_sensitive_bytes, SensitivePassword},
};
use hbb_common::{anyhow::anyhow, bail, libc, log, ResultType};
use std::{
    fs::File,
    io::{self, Read as _, Write as _},
    net::Shutdown,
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
const PRS_AT: usize = 2;
const END_AT: usize = PRS_AT + PRS_BYTES;
/// The two settings as bits, the length of the text, the text, and the end of the former passwords.
const STATE_BYTES: usize = END_AT + 8;

/// Everything that the child takes from root. It is always sent whole.
pub(crate) struct ServiceChildState {
    pub(crate) prs: SensitivePassword,
    pub(crate) record_incoming: bool,
    /// The passwords of an older version count. Without a `prs`, the child uses the settings of its
    /// account. See `former_passwords` in `hbb_common`.
    pub(crate) is_former: bool,
    /// Which end they have had, or 0. The child removes that of its account then.
    pub(crate) end_of_former: u64,
}

impl ServiceChildState {
    pub(super) fn with(password: &SensitivePassword) -> Self {
        Self {
            prs: SensitivePassword::new(password.as_str().to_owned()),
            record_incoming: false,
            is_former: false,
            // No account loses its former password before this version has worked.
            end_of_former: 0,
        }
    }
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
    bytes.0[0] = u8::from(state.record_incoming) | u8::from(state.is_former) << 1;
    bytes.0[1] = prs.len() as u8;
    bytes.0[PRS_AT..PRS_AT + prs.len()].copy_from_slice(prs);
    bytes.0[END_AT..].copy_from_slice(&state.end_of_former.to_le_bytes());
    socket.write_all(&bytes.0)
}

fn read_state(socket: &mut UnixStream) -> io::Result<ServiceChildState> {
    let mut bytes = StateBytes([0; STATE_BYTES]);
    socket.read_exact(&mut bytes.0)?;
    let prs = bytes.0[PRS_AT..END_AT]
        .get(..usize::from(bytes.0[1]))
        .and_then(|prs| std::str::from_utf8(prs).ok())
        .ok_or(io::ErrorKind::InvalidData)?;
    Ok(ServiceChildState {
        prs: SensitivePassword::new(prs.to_owned()),
        record_incoming: bytes.0[0] & 1 != 0,
        is_former: bytes.0[0] & 2 != 0,
        end_of_former: u64::from_le_bytes(bytes.0[END_AT..].try_into().map_err(|_| io::ErrorKind::InvalidData)?),
    })
}

struct Link {
    socket: UnixStream,
    /// Whether the child uses the state that was sent last.
    is_used: Option<Question>,
}

/// Instead of the state of the public port: it is as before.
const UNCHANGED: u8 = 0;

impl Link {
    /// Without a `door`, nothing changed about the public port.
    fn send(&mut self, state: &ServiceChildState, door: Option<DoorState>) -> io::Result<()> {
        let (question, of_the_child) = Question::new()?;
        let door = [door.map_or(UNCHANGED, |door| door as u8)];
        descriptors::send(self.socket.as_fd(), &door, Some(of_the_child.as_fd()))?;
        write_state(&mut self.socket, state)?;
        self.is_used = Some(question);
        Ok(())
    }

    fn wait_until_used(&self) -> io::Result<()> {
        match &self.is_used {
            Some(question) if !question.is_answered_within(ANSWER_LIMIT) => {
                Err(io::ErrorKind::TimedOut.into())
            }
            _ => Ok(()),
        }
    }
}

/// The child that root started. Its exit is observed and its signals are sent under one lock, so a
/// signal never reaches another process that got the same PID.
pub(super) struct ServiceChild {
    account: libc::uid_t,
    /// Up to hardened.6, root itself served this desktop.
    was_of_root: bool,
    process: Mutex<Child>,
    link: Mutex<Link>,
    stopped_since: Mutex<Option<Instant>>,
    pub(super) connections: Arc<Channel>,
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
        account: libc::uid_t,
        was_of_root: bool,
        ticket_secret: &[u8; SECRET_BYTES],
        door: DoorState,
        stored_state: impl FnOnce(bool) -> ResultType<ServiceChildState>,
    ) -> ResultType<Arc<Self>> {
        let (socket, inherited) = UnixStream::pair()?;
        // See `descriptors`.
        socket.shutdown(Shutdown::Read)?;
        let mut current = locked(&CURRENT);
        let state = stored_state(was_of_root)?;
        command.stdin(Stdio::from(OwnedFd::from(inherited)));
        let mut process = command.spawn()?;
        // Nobody but the child holds the other end now, so its exit closes the link.
        command.stdin(Stdio::null());
        let mut link = Link {
            socket,
            is_used: None,
        };
        let written = link
            .socket
            .write_all(ticket_secret)
            .and_then(|()| Channel::to_child(link.socket.as_fd()))
            .and_then(|connections| link.send(&state, Some(door)).map(|()| connections));
        let connections = match written {
            Ok(connections) => Arc::new(connections),
            Err(err) => {
                process.kill()?;
                process.wait()?;
                bail!("The new server child took no state: {err}");
            }
        };
        let child = Arc::new(Self {
            account,
            was_of_root,
            process: Mutex::new(process),
            link: Mutex::new(link),
            stopped_since: Mutex::new(None),
            connections,
        });
        *current = Some(Arc::clone(&child));
        Ok(child)
    }

    pub(super) fn id(&self) -> u32 {
        locked(&self.process).id()
    }

    /// Another process can have a copy of what a child had that was taken over. So whatever ends the
    /// child, nothing goes that way any more.
    pub(super) fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        let status = locked(&self.process).try_wait()?;
        if status.is_some() {
            self.connections.close();
        }
        Ok(status)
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
        door: Option<DoorState>,
        stored_state: impl FnOnce(bool) -> ResultType<ServiceChildState>,
    ) -> ResultType<()> {
        let mut link = locked(&self.link);
        link.send(&stored_state(self.was_of_root)?, door)?;
        Ok(link.wait_until_used()?)
    }

    /// Bring the child in line with what root has stored, and with the public port if that changed.
    /// A child that does not answer is killed, and the service starts another one.
    pub(super) fn bring_in_line(
        &self,
        door: Option<DoorState>,
        stored_state: impl FnOnce(bool) -> ResultType<ServiceChildState>,
    ) -> ResultType<()> {
        let Err(err) = self.update(door, stored_state) else {
            return Ok(());
        };
        self.connections.close();
        // After this signal, the child never runs its own code again.
        self.signal(libc::SIGKILL)
            .map_err(|kill| anyhow!("The server child may still use the former state: {kill}"))?;
        log::warn!("Killed service child pid {}, which did not take a change: {err}", self.id());
        Ok(())
    }
}

/// Whether this process is the child that serves now. No other process gets its PID before the service has
/// seen its end.
pub(crate) fn is_current_child(pid: u32) -> bool {
    let current = locked(&CURRENT).clone();
    current.is_some_and(|child| child.id() == pid && matches!(child.try_wait(), Ok(None)))
}

/// Bring the child that is in use in line with what root has stored.
pub(crate) fn update_service_child(
    stored_state: impl FnOnce(bool) -> ResultType<ServiceChildState>,
) -> ResultType<()> {
    match locked(&CURRENT).clone() {
        Some(child) => child.bring_in_line(None, stored_state),
        None => Ok(()),
    }
}

/// Children that not even SIGKILL has ended yet. They keep their memory, so there is an end to them.
static STUCK: Mutex<Vec<Arc<ServiceChild>>> = Mutex::new(Vec::new());
/// For each account: a program of the user can let a child get stuck on purpose, in a file system of
/// his own.
const MOST_STUCK: usize = 20;

pub(super) fn leave_stuck(child: &Arc<ServiceChild>) {
    let mut stuck = locked(&STUCK);
    stuck.push(Arc::clone(child));
    log::error!(
        "Service child pid {} of account {} is stuck in the kernel after SIGKILL",
        child.id(),
        child.account
    );
}

/// Forgets those that have ended meanwhile. Returns how many of the account are left.
pub(super) fn stuck_children(account: libc::uid_t) -> usize {
    let mut stuck = locked(&STUCK);
    stuck.retain(|child| matches!(child.try_wait(), Ok(None)));
    stuck.iter().filter(|child| child.account == account).count()
}

/// Whether another child of the account may start beside those that are stuck.
pub(super) fn may_start(account: libc::uid_t) -> bool {
    static NEXT_REPORT: Mutex<Option<Instant>> = Mutex::new(None);
    let stuck = stuck_children(account);
    if stuck < MOST_STUCK {
        return true;
    }
    let now = Instant::now();
    let mut next_report = locked(&NEXT_REPORT);
    if next_report.map_or(true, |report| now >= report) {
        *next_report = Some(now + Duration::from_secs(60));
        log::error!(
            "Nobody is served: {stuck} server children of account {account} are stuck in the kernel"
        );
    }
    false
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
    connections::take_channel(link.as_fd())?;
    let mut next = move |limit| -> ResultType<()> {
        link.set_read_timeout(limit)?;
        let (door, answer) = descriptors::receive(link.as_fd())?
            .ok_or_else(|| anyhow!("the service has closed the link"))?;
        install(read_state(&mut link)?)?;
        if let Some(door) = DoorState::from_byte(door) {
            connections::note_port_state(door);
        }
        drop(answer);
        Ok(())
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
    /// Takes the secret and the way for the connections and then, again and again, a state of 55
    /// bytes. What came with it is closed at once, and that is the answer.
    const ANSWERS: &str = "[ $(head -c 32 | tr -d '\\007' | wc -c) = 0 ] || exit
        [ $(head -c 1 | wc -c) = 1 ] || exit
        while [ $(head -c 55 | wc -c) = 55 ]; do :; done";
    /// `CURRENT` belongs to the whole process.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    fn state(prs: &str, record_incoming: bool) -> ServiceChildState {
        ServiceChildState {
            prs: SensitivePassword::new(prs.to_owned()),
            record_incoming,
            is_former: false,
            end_of_former: 0,
        }
    }

    /// A child that answers each state, like the real one, or that only holds the link.
    fn launch(script: &str) -> Arc<ServiceChild> {
        ServiceChild::launch(
            Command::new("/bin/sh").args(["-c", script]),
            4001,
            false,
            &[7; SECRET_BYTES],
            DoorState::Open,
            |_| Ok(state(PRS, true)),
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
            let sent = ServiceChildState {
                is_former: prs.is_empty(),
                end_of_former: u64::MAX - prs.len() as u64,
                ..state(prs, record_incoming)
            };
            write_state(&mut root, &sent).unwrap();
            let received = read_state(&mut child).unwrap();
            assert_eq!(received.prs.as_str(), prs);
            assert_eq!(received.is_former, sent.is_former);
            assert_eq!(received.end_of_former, sent.end_of_former);
            assert_eq!(received.record_incoming, record_incoming);
        }
        assert!(write_state(&mut root, &state("short", true)).is_err());
        drop(root);
        assert!(read_state(&mut child).is_err());
    }

    #[test]
    fn the_child_takes_the_secret_first_and_then_every_state_and_the_port() {
        let _one = locked(&ONE_AT_A_TIME);
        let (mut socket, child) = UnixStream::pair().unwrap();
        *locked(&SUPERVISOR) = Some(child);
        socket.write_all(&[7; SECRET_BYTES]).unwrap();
        let _connections = Channel::to_child(socket.as_fd()).unwrap();
        let mut root = Link {
            socket,
            is_used: None,
        };
        root.send(&state("", true), Some(DoorState::NoPassword)).unwrap();
        let (seen, states) = std::sync::mpsc::channel();
        follow_supervisor(move |state| {
            Ok(seen.send((state.prs.as_str().to_owned(), state.record_incoming))?)
        })
        .unwrap();
        // The first state is in use before the child goes on.
        assert_eq!(states.try_recv().unwrap(), (String::new(), true));
        root.wait_until_used().unwrap();
        // The first password, and then the port that the service opens for it.
        for door in [None, Some(DoorState::Open), None] {
            root.send(&state(PRS, false), door).unwrap();
            root.wait_until_used().unwrap();
            assert_eq!(states.try_recv().unwrap(), (PRS.to_owned(), false));
        }
        let runtime = hbb_common::tokio::runtime::Runtime::new().unwrap();
        assert!(runtime.block_on(async { connections::Passed::open() }).is_ok());
        let news = async {
            hbb_common::timeout(1000, crate::direct_service::door::NEWS.notified()).await
        };
        runtime.block_on(news).expect("the accept loop hears of the port");
        // Without the other end, the child would end this process.
        std::mem::forget(root);
    }

    #[test]
    fn a_child_that_answers_stays_and_a_silent_one_is_killed() {
        let _one = locked(&ONE_AT_A_TIME);
        let child = launch(ANSWERS);
        for _ in 0..3 {
            update_service_child(|_| Ok(state("", false))).unwrap();
            assert!(child.try_wait().unwrap().is_none());
        }
        child.signal(libc::SIGKILL).unwrap();
        assert!(exits(&child));

        // The owner of the desktop can stop the child, and then it answers nothing.
        let child = launch("exec sleep 60");
        child.signal(libc::SIGSTOP).unwrap();
        let began = Instant::now();
        update_service_child(|_| Ok(state("", false))).unwrap();
        assert!(began.elapsed() < ANSWER_LIMIT + Duration::from_secs(1));
        assert!(exits(&child));
    }

    #[test]
    fn stuck_children_of_one_account_keep_no_other_from_being_served() {
        let _one = locked(&ONE_AT_A_TIME);
        let child = launch("exec sleep 20");
        for _ in 0..MOST_STUCK {
            assert!(may_start(4001));
            leave_stuck(&child);
        }
        assert!(!may_start(4001));
        assert!(may_start(4002) && may_start(0));
        child.signal(libc::SIGKILL).unwrap();
        assert!(exits(&child));
        assert!(may_start(4001));
    }

    #[test]
    fn a_copy_of_what_the_child_had_gets_no_connection_after_its_end() {
        let _one = locked(&ONE_AT_A_TIME);
        const LEAVES_A_COPY: &str = "exec 3<&0; sleep 20 & exec sleep 20";
        // After a change of the password that it does not take.
        let child = launch(LEAVES_A_COPY);
        assert!(child.connections.ask().is_ok());
        update_service_child(|_| Ok(state("", false))).unwrap();
        assert!(child.connections.ask().is_err());
        // After any other end, as soon as root has seen it.
        let child = launch(LEAVES_A_COPY);
        std::thread::sleep(Duration::from_millis(200));
        child.signal(libc::SIGKILL).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(child.connections.ask().is_ok(), "nobody has a copy");
        assert!(exits(&child));
        assert!(child.connections.ask().is_err());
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
            update_service_child(|_| {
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
        update_service_child(|_| bail!("damaged")).unwrap();
        assert!(exits(&child));
    }

    #[test]
    fn only_the_child_that_serves_now_is_the_own_server() {
        let _one = locked(&ONE_AT_A_TIME);
        let former = launch("exec sleep 60");
        let child = launch("exec sleep 60");
        assert!(is_current_child(child.id()));
        for other in [former.id(), std::process::id(), 0] {
            assert!(!is_current_child(other), "{other}");
        }
        for child in [former, child] {
            child.signal(libc::SIGKILL).unwrap();
            assert!(exits(&child));
            assert!(!is_current_child(child.id()));
        }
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
        let state = |_| Ok(state(PRS, true));
        let door = DoorState::Open;
        assert!(ServiceChild::launch(&mut missing, 0, false, &[7; SECRET_BYTES], door, state).is_err());
        assert!(ServiceChild::launch(
            &mut Command::new("/bin/true"),
            0,
            false,
            &[7; SECRET_BYTES],
            door,
            |_| bail!("damaged")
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
        update_service_child(|_| Ok(state("", false))).unwrap();
    }
}
