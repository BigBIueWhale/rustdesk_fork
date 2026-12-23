//! The public port, which the service holds open for as long as it runs.
//!
//! The server child is replaced when the desktop moves to another session and when something goes
//! wrong with it. If each child opened the port itself, any local program could take it in between
//! and keep the owner out, and whoever connected at that moment was refused. So the service opens
//! the port. A connection that arrives while there is no child waits in the queue of the kernel, and
//! the next child serves it.
//!
//! On Windows every child gets the same socket. On Linux the child belongs to the user of the desktop,
//! who could keep that socket for good, so the service gives it the accepted connections instead.
//!
//! The service reads nothing from a connection. It opens the port only while a password is stored.
//! Who may come in is decided by the child, with the password that the service gave it.
//!
//! When an administrator chooses another port, the new one is opened first and stored then, so a port
//! that does not open changes nothing. The former one stays open too, by the same rules, until
//! somebody has proved the password on the new one from the internet: a firewall or a router may
//! block that, and the owner can be far away (`Config::public_ports`).
//!
//! A server without a service holds its port in the same way.

use crate::public_port_change::PublicPortChange;
use hbb_common::{
    config::{self, Config},
    log, public_port,
    tokio::{self, sync::oneshot},
    ResultType,
};
use std::{
    io,
    net::TcpListener,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// The pause after an attempt that failed. It doubles from the first to the last.
const FIRST_RETRY: Duration = Duration::from_millis(100);
const RETRY: Duration = Duration::from_secs(5);
/// Others can have a copy of a socket that was closed here, and give it up a moment later.
const REOPENING: Duration = Duration::from_secs(5);
const REPORT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DoorState {
    Open = 1,
    NoPassword = 2,
    /// Another program has the port, or the system refuses it.
    Unavailable = 3,
}

#[cfg(target_os = "linux")]
impl DoorState {
    pub(crate) fn from_byte(byte: u8) -> Option<Self> {
        [Self::Open, Self::NoPassword, Self::Unavailable]
            .into_iter()
            .find(|state| *state as u8 == byte)
    }
}

/// Whether anybody may connect at all: there is a password, and the program does not only connect to
/// others.
#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn is_wanted() -> bool {
    Config::has_permanent_password() && !config::is_outgoing_only()
}

/// A port that should be open.
struct Place {
    port: u16,
    listener: Option<Arc<TcpListener>>,
    /// Why it did not open at the last attempt.
    refused: Option<io::Error>,
    pause: Duration,
    next_attempt: Option<Instant>,
    next_report: Option<Instant>,
    /// Until then a failure is no news, and the next attempt comes at once.
    reopening_until: Option<Instant>,
}

impl Place {
    fn new(port: u16, listener: Option<Arc<TcpListener>>) -> Self {
        Self {
            port,
            listener,
            refused: None,
            pause: Duration::ZERO,
            next_attempt: None,
            next_report: None,
            reopening_until: None,
        }
    }

    fn is_reopening(&self, now: Instant) -> bool {
        self.listener.is_none() && self.reopening_until.is_some_and(|until| now < until)
    }

    fn try_to_open(&mut self, now: Instant, open: &mut impl FnMut(u16) -> io::Result<TcpListener>) {
        let has_to_wait = self.next_attempt.is_some_and(|attempt| now < attempt);
        if self.listener.is_some() || has_to_wait {
            return;
        }
        let port = self.port;
        match open(port) {
            Ok(listener) => {
                log::info!("The public port {port} is open");
                *self = Self::new(port, Some(Arc::new(listener)));
            }
            Err(_) if self.is_reopening(now) => {}
            Err(err) => {
                self.pause = (self.pause * 2).clamp(FIRST_RETRY, RETRY);
                self.next_attempt = Some(now + self.pause);
                if self.next_report.map_or(true, |report| now >= report) {
                    self.next_report = Some(now + REPORT);
                    log::error!("The public port {port} cannot be opened: {err}. Trying it again");
                }
                self.refused = Some(err);
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Door {
    has_password: bool,
    /// The chosen port and, for as long as it is needed, the former one.
    places: Vec<Place>,
}

impl Door {
    /// Begins with ports that are open already.
    #[cfg(target_os = "linux")]
    pub(crate) fn with(listeners: Vec<TcpListener>) -> Self {
        let place = |listener: TcpListener| {
            let port = listener.local_addr().ok()?.port();
            Some(Place::new(port, Some(Arc::new(listener))))
        };
        Self {
            places: listeners.into_iter().filter_map(place).collect(),
            ..Self::default()
        }
    }

    /// What whoever holds the door does again and again. Returns whether a port was opened or closed.
    pub(crate) fn keep(
        &mut self,
        has_password: bool,
        ports: &[u16],
        now: Instant,
        mut open: impl FnMut(u16) -> io::Result<TcpListener>,
    ) -> bool {
        let before = self.open_ports();
        self.follow(has_password, ports, now, &mut open);
        let asked = ASKED.lock().unwrap().take();
        if let Some((port, answer)) = asked {
            answer.send(self.change(port, &mut open, Config::set_public_ports)).ok();
        }
        let after = self.open_ports();
        let has_changed = before != after;
        *OPEN.lock().unwrap() = Some(after);
        has_changed
    }

    /// Opens `ports` while there is a password, and closes all others.
    fn follow(
        &mut self,
        has_password: bool,
        ports: &[u16],
        now: Instant,
        open: &mut impl FnMut(u16) -> io::Result<TcpListener>,
    ) {
        if !has_password && (self.has_password || self.places.is_empty()) {
            log::warn!("Nobody can connect, because no password is set. Set one: rustdesk --password");
        }
        self.has_password = has_password;
        let mut former = std::mem::take(&mut self.places);
        for port in ports {
            let known = former.iter().position(|place| place.port == *port);
            let place = known.map(|known| former.swap_remove(known));
            self.places.push(match place {
                Some(place) if has_password => place,
                _ => Place::new(*port, None),
            });
        }
        drop(former);
        if has_password {
            for place in &mut self.places {
                place.try_to_open(now, open);
            }
        }
    }

    /// Opens `port` and, only if that works, has it stored.
    fn change(
        &mut self,
        port: u16,
        open: &mut impl FnMut(u16) -> io::Result<TcpListener>,
        store: impl FnOnce(&[u16]) -> ResultType<()>,
    ) -> PublicPortChange {
        let known = self.places.iter().find(|place| place.port == port);
        let listener = match known.and_then(|place| place.listener.clone()) {
            None if self.has_password => open(port).map(|listener| Some(Arc::new(listener))),
            // Without a password nothing may listen. This only finds out whether another program does.
            None if known.is_none() => super::bind_public_port(port, |_| Ok(())).map(|_| None),
            listener => Ok(listener),
        };
        let listener = match listener {
            Ok(listener) => listener,
            Err(err) => {
                log::warn!("The public port stays as it is, because {port} does not open: {err}");
                return match err.kind() {
                    io::ErrorKind::AddrInUse => PublicPortChange::Taken,
                    _ => PublicPortChange::Refused,
                };
            }
        };
        let ports = after_change(&self.ports(), port, self.has_password);
        if let Err(err) = store(&ports) {
            log::error!("The public port {port} could not be stored: {err}");
            return PublicPortChange::Failed;
        }
        log::info!("An administrator has chosen the public port {port}");
        self.places.retain(|place| place.port != port && ports.contains(&place.port));
        self.places.insert(0, Place::new(port, listener));
        if self.has_password {
            PublicPortChange::Open
        } else {
            PublicPortChange::NoPassword
        }
    }

    /// Closes what serves only one family although the system has both. The next `keep` opens it again,
    /// and here nobody may have a copy of it any more.
    pub(crate) fn close_wrong(&mut self, now: Instant) -> bool {
        let is_right = |listener: &TcpListener| {
            let address = listener.local_addr();
            address.is_ok_and(|address| public_port::is_right(address, address.port()))
        };
        let mut has_closed = false;
        for place in &mut self.places {
            if place.listener.as_ref().is_some_and(|listener| !is_right(listener)) {
                log::info!("The public port {} is opened anew, for IPv4 and IPv6", place.port);
                *place = Place::new(place.port, None);
                place.reopening_until = Some(now + REOPENING);
                has_closed = true;
            }
        }
        has_closed
    }

    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn is_reopening(&self, now: Instant) -> bool {
        self.has_password && self.places.iter().any(|place| place.is_reopening(now))
    }

    /// The ports that should be open, also while there is no password.
    pub(crate) fn ports(&self) -> Vec<u16> {
        self.places.iter().map(|place| place.port).collect()
    }

    pub(crate) fn open_ports(&self) -> Vec<u16> {
        let is_open = |place: &&Place| place.listener.is_some();
        self.places.iter().filter(is_open).map(|place| place.port).collect()
    }

    pub(crate) fn listeners(&self) -> impl Iterator<Item = &Arc<TcpListener>> {
        self.places.iter().filter_map(|place| place.listener.as_ref())
    }

    pub(crate) fn state(&self) -> DoorState {
        if self.listeners().next().is_some() {
            DoorState::Open
        } else if self.has_password {
            DoorState::Unavailable
        } else {
            DoorState::NoPassword
        }
    }

    /// When to try again to open what is closed, if nothing changes meanwhile.
    pub(crate) fn next_attempt(&self, now: Instant) -> Option<Instant> {
        let closed = self.places.iter().filter(|place| self.has_password && place.listener.is_none());
        closed
            .map(|place| match place.next_attempt {
                Some(attempt) if !place.is_reopening(now) => attempt,
                _ => now + FIRST_RETRY,
            })
            .min()
    }

    /// Why the chosen port did not open at the last attempt.
    pub(crate) fn refused(&self) -> Option<&io::Error> {
        self.places.first()?.refused.as_ref()
    }

    /// Why no port opens, unless another program has it.
    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) fn failure(&self) -> Option<&io::Error> {
        self.refused().filter(|_| self.state() == DoorState::Unavailable).filter(|err| !is_taken(err))
    }
}

/// Whether another program or the system itself has the port. Windows gives another reason if that program wants it for
/// itself alone, and any account may do that.
#[cfg(any(windows, target_os = "linux"))]
fn is_taken(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::AddrInUse || cfg!(windows) && err.kind() == io::ErrorKind::PermissionDenied
}

/// The ports to store when `port` was chosen while it was `ports`. The last one of these is the one on
/// which the password was proved, or the one that the computer came with. So it stays, whatever number
/// is tried meanwhile. Whoever chooses the same port once more does not need it any longer, and
/// without a password nobody can have come in.
pub(crate) fn after_change(ports: &[u16], port: u16, has_password: bool) -> Vec<u16> {
    let former = ports
        .last()
        .filter(|former| has_password && ports[0] != port && **former != port);
    std::iter::once(port).chain(former.copied()).collect()
}

/// The ports that are open in this process, once somebody holds the door here.
static OPEN: Mutex<Option<Vec<u16>>> = Mutex::new(None);

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn open_here() -> Option<Vec<u16>> {
    OPEN.lock().unwrap().clone()
}

/// The port that an administrator has chosen, for whoever holds the door.
static ASKED: Mutex<Option<(u16, oneshot::Sender<PublicPortChange>)>> = Mutex::new(None);

/// Wakes the accept loop of this process, because something about the public port has changed. If it is
/// not asleep, its next sleep ends at once. The services hold their doors in a loop of their own, which
/// looks after them several times in a second.
pub(crate) static NEWS: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Changes the port and returns what became of it.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) async fn ask_for(port: u16) -> PublicPortChange {
    const LIMIT: Duration = Duration::from_secs(20);
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _turn = ONE_AT_A_TIME.lock().await;
    let (answer, mut answered) = oneshot::channel();
    *ASKED.lock().unwrap() = Some((port, answer));
    NEWS.notify_one();
    if let Ok(outcome) = tokio::time::timeout(LIMIT, &mut answered).await {
        return outcome.unwrap_or(PublicPortChange::Failed);
    }
    if ASKED.lock().unwrap().take().is_some() {
        log::error!("Nobody looks after the public port");
        return PublicPortChange::Failed;
    }
    // It is being changed right now.
    answered.await.unwrap_or(PublicPortChange::Failed)
}

/// Ports that are reserved for us in the system.
#[cfg(any(windows, test))]
#[derive(Default)]
pub(crate) struct ReservedPorts {
    failing_since: std::collections::HashMap<u16, Instant>,
}

#[cfg(any(windows, test))]
impl ReservedPorts {
    const PATIENCE: Duration = Duration::from_secs(60);

    /// Opens the reserved port. If that fails for a minute, whatever the reason that the system
    /// gives, the reservation itself may be what keeps us out. Then `open_ordinary` gives it up and
    /// tries once without it, and the next attempt begins again with a reservation.
    pub(crate) fn open(
        &mut self,
        port: u16,
        now: Instant,
        open_reserved: impl FnOnce() -> io::Result<TcpListener>,
        open_ordinary: impl FnOnce() -> io::Result<TcpListener>,
    ) -> io::Result<TcpListener> {
        let reserved = open_reserved();
        if reserved.is_ok() {
            self.failing_since.remove(&port);
            return reserved;
        }
        let since = *self.failing_since.entry(port).or_insert(now);
        if now.duration_since(since) < Self::PATIENCE {
            return reserved;
        }
        self.failing_since.remove(&port);
        open_ordinary()
    }
}

/// For a process that hands the socket on.
pub(crate) use super::open_public_port;
pub(crate) use hbb_common::public_port::listen;

#[cfg(test)]
mod tests {
    use super::*;
    use hbb_common::tokio::{
        self,
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
    };
    use std::sync::atomic::{AtomicU16, Ordering};

    fn open(port: u16) -> io::Result<TcpListener> {
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        listen(hbb_common::tcp::bind_listener(address, |_| Ok(()))?)
    }

    /// What a child does with the socket that it gets.
    fn child(door: &Door) -> tokio::net::TcpListener {
        let socket = door.listeners().next().unwrap().try_clone().unwrap();
        socket.set_nonblocking(true).unwrap();
        tokio::net::TcpListener::from_std(socket).unwrap()
    }

    /// A port that nobody else gets by chance. The system hands out only higher ones, here to `open(0)` and
    /// in the flood tests to thousands of strangers, each on an address of its own.
    fn free_port() -> u16 {
        static NEXT: AtomicU16 = AtomicU16::new(24_000);
        loop {
            let port = NEXT.fetch_add(1, Ordering::Relaxed);
            if hbb_common::public_port::open(port).is_ok() {
                return port;
            }
        }
    }

    fn answers(port: u16) -> bool {
        std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
    }

    #[tokio::test]
    async fn a_connection_that_comes_between_two_children_is_served_by_the_next() {
        let port = free_port();
        let mut door = Door::default();
        door.follow(true, &[port], Instant::now(), &mut open);

        let first = child(&door);
        let (_early, accepted) =
            tokio::join!(TcpStream::connect(("127.0.0.1", port)), first.accept());
        accepted.unwrap();
        drop(first);

        // No child, and still nobody else gets the port.
        assert_eq!(open(port).unwrap_err().kind(), io::ErrorKind::AddrInUse);
        let mut owner = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        owner.write_all(b"hello").await.unwrap();

        let (mut served, _) = child(&door).accept().await.unwrap();
        let mut greeting = [0; 5];
        served.read_exact(&mut greeting).await.unwrap();
        assert_eq!(&greeting, b"hello");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn what_systemd_has_kept_is_not_opened_again() {
        let kept = vec![open(0).unwrap(), open(0).unwrap()];
        let ports: Vec<_> = kept.iter().map(|port| port.local_addr().unwrap().port()).collect();
        let mut door = Door::with(kept);
        // In the other order, and one that nobody wants any more.
        let now = Instant::now();
        door.follow(true, &[ports[1], ports[0]], now, &mut |_| panic!("opened twice"));
        assert_eq!(door.open_ports(), [ports[1], ports[0]]);
        door.follow(true, &[ports[1]], now, &mut |_| panic!("opened twice"));
        assert!(answers(ports[1]) && !answers(ports[0]));
    }

    #[test]
    fn the_last_port_that_worked_stays() {
        for (before, chosen, after) in [
            (&[21118][..], 443, &[443, 21118][..]),
            // The new one was blocked, and so may be the next one.
            (&[443, 21118], 80, &[80, 21118]),
            (&[443, 21118], 21118, &[21118]),
            // Chosen once more.
            (&[443, 21118], 443, &[443]),
            (&[443], 443, &[443]),
        ] {
            assert_eq!(after_change(before, chosen, true), after, "{before:?} {chosen}");
        }
        assert_eq!(after_change(&[21118], 443, false), [443]);
        assert_eq!(after_change(&[443, 21118], 80, false), [80]);
    }

    #[test]
    fn a_port_is_opened_first_and_stored_then() {
        let now = Instant::now();
        let (former, new) = (free_port(), free_port());
        let mut door = Door::default();
        door.follow(true, &[former], now, &mut open);

        // Another program has it. Nothing changes, also not when that program ends.
        let other = open(0).unwrap();
        let taken = other.local_addr().unwrap().port();
        let never = |_: &[u16]| -> ResultType<()> { panic!("stored a port that is not open") };
        assert_eq!(door.change(taken, &mut open, never), PublicPortChange::Taken);
        let mut denied = |_| Err(io::ErrorKind::PermissionDenied.into());
        assert_eq!(door.change(new, &mut denied, never), PublicPortChange::Refused);
        drop(other);
        door.follow(true, &[former], now + RETRY, &mut open);
        assert_eq!((door.ports(), door.open_ports()), (vec![former], vec![former]));

        // It opens and cannot be stored.
        let full = |_: &[u16]| -> ResultType<()> { hbb_common::bail!("the disk is full") };
        assert_eq!(door.change(new, &mut open, full), PublicPortChange::Failed);
        assert_eq!(door.open_ports(), [former]);
        assert!(!answers(new) && answers(former));

        let mut stored = Vec::new();
        let outcome = door.change(new, &mut open, |ports| {
            stored = ports.to_vec();
            Ok(())
        });
        assert_eq!((outcome, &stored), (PublicPortChange::Open, &vec![new, former]));
        door.follow(true, &stored, now, &mut |_| panic!("opened twice"));
        assert_eq!(door.open_ports(), [new, former]);
        assert!(answers(new) && answers(former));

        // Somebody has proved the password on the new one.
        door.follow(true, &[new], now, &mut |_| panic!("opened twice"));
        assert!(answers(new) && !answers(former));
    }

    #[test]
    fn without_a_password_a_port_is_only_stored() {
        let mut door = Door::default();
        let ports = [free_port()];
        door.follow(false, &ports, Instant::now(), &mut |_| panic!("opened without a password"));
        let other = hbb_common::public_port::open(0).unwrap();
        let taken = other.local_addr().unwrap().port();
        let mut never = |_| panic!("opened without a password");
        assert_eq!(door.change(taken, &mut never, |_| panic!("stored")), PublicPortChange::Taken);
        let new = free_port();
        let outcome = door.change(new, &mut never, |ports| {
            assert_eq!(ports, [new]);
            Ok(())
        });
        assert_eq!(outcome, PublicPortChange::NoPassword);
        assert_eq!((door.ports(), door.open_ports()), (vec![new], vec![]));
        assert_eq!(door.state(), DoorState::NoPassword);
    }

    #[test]
    fn a_port_that_does_not_fit_any_more_is_opened_anew() {
        let now = Instant::now();
        let mut door = Door::default();
        let ports = [free_port()];
        // One for a single address is no public port.
        door.follow(true, &ports, now, &mut open);
        // systemd still has it for a moment.
        let copy = door.listeners().next().unwrap().try_clone().unwrap();
        assert!(door.close_wrong(now));
        assert!(!door.close_wrong(now), "closed twice");
        for _ in 0..3 {
            door.follow(true, &ports, now, &mut open);
            assert!(door.is_reopening(now));
        }
        drop(copy);
        door.follow(true, &ports, now, &mut open);
        assert_eq!(door.open_ports(), ports);
        assert!(!door.is_reopening(now));

        // Without a password nothing is opened, and nobody waits for it.
        door.close_wrong(now);
        door.follow(false, &ports, now, &mut |_| panic!("opened without a password"));
        assert!(!door.is_reopening(now));

        // Somebody else has it. This does not go on for ever.
        door.follow(true, &ports, now, &mut open);
        door.close_wrong(now);
        let later = now + REOPENING;
        door.follow(true, &ports, later, &mut |_| Err(io::ErrorKind::AddrInUse.into()));
        door.follow(true, &ports, later, &mut |_| panic!("tried again without a pause"));
    }

    #[test]
    fn a_reservation_that_does_not_work_keeps_nobody_out() {
        let start = Instant::now();
        let mut reserved = ReservedPorts::default();
        let in_use = || Err(io::Error::from(io::ErrorKind::AddrInUse));
        for cycle in 0..3 {
            let start = start + ReservedPorts::PATIENCE * 2 * cycle;
            let mut ordinary = Vec::new();
            for second in (0..=60).step_by(5) {
                let now = start + Duration::from_secs(second);
                let opened = reserved.open(1, now, in_use, || {
                    ordinary.push(second);
                    in_use()
                });
                assert!(opened.is_err());
                // Another port says nothing about this one.
                reserved.open(2, now, || open(0), || panic!("gave it up")).unwrap();
            }
            assert_eq!(ordinary, [60]);
        }
    }

    #[test]
    fn the_port_is_open_only_while_there_is_a_password() {
        let mut now = Instant::now();
        let mut door = Door::default();
        // Another program has the port. The service waits for it.
        let other = open(0).unwrap();
        let port = other.local_addr().unwrap().port();
        let ports = [port];
        door.follow(false, &ports, now, &mut |_| panic!("opened without a password"));
        assert_eq!(door.state(), DoorState::NoPassword);

        for pause in [100, 200, 400, 800, 1600, 3200, 5000, 5000] {
            door.follow(true, &ports, now, &mut open);
            assert_eq!(door.state(), DoorState::Unavailable);
            assert_eq!(door.refused().unwrap().kind(), io::ErrorKind::AddrInUse);
            now += Duration::from_millis(pause - 1);
            door.follow(true, &ports, now, &mut |_| panic!("tried again without a pause"));
            now += Duration::from_millis(1);
        }
        drop(other);
        door.follow(true, &ports, now, &mut open);
        assert_eq!(door.state(), DoorState::Open);
        assert!(door.refused().is_none());

        door.follow(false, &ports, now, &mut |_| panic!("opened without a password"));
        assert_eq!(door.state(), DoorState::NoPassword);
        assert!(!answers(port));
    }
}
