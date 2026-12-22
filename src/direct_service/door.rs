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

use crate::{ipc::public_port::Report, public_port_change::PublicPortChange};
use hbb_common::{
    config::{self, Config},
    log,
};
use std::{
    io,
    net::TcpListener,
    sync::Arc,
    time::{Duration, Instant},
};

const RETRY: Duration = Duration::from_secs(5);
/// Others can have a copy of a socket that was closed here, and give it up a moment later.
#[cfg(target_os = "linux")]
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
pub(crate) fn is_wanted() -> bool {
    Config::has_permanent_password() && !config::is_outgoing_only()
}

#[derive(Default)]
pub(crate) struct Door {
    listener: Option<Arc<TcpListener>>,
    /// The number of `listener`, and the one that it should have.
    port: u16,
    wanted: u16,
    /// Why the wanted port did not open at the last attempt.
    refused: Option<io::ErrorKind>,
    has_password: bool,
    next_attempt: Option<Instant>,
    next_report: Option<Instant>,
    /// Until then, every call of `follow` tries again.
    #[cfg(target_os = "linux")]
    reopening_until: Option<Instant>,
}

impl Door {
    /// Begins with a port that is open already.
    #[cfg(target_os = "linux")]
    pub(crate) fn with(listener: Option<TcpListener>) -> Self {
        let address = listener.as_ref().and_then(|listener| listener.local_addr().ok());
        Self {
            listener: listener.map(Arc::new),
            port: address.map_or(0, |address| address.port()),
            ..Self::default()
        }
    }

    /// Gives up a socket that is not the right one any more. `follow` opens the next.
    #[cfg(target_os = "linux")]
    pub(crate) fn reopen(&mut self, now: Instant) {
        self.listener = None;
        self.next_attempt = None;
        self.reopening_until = Some(now + REOPENING);
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn is_reopening(&self, now: Instant) -> bool {
        self.listener.is_none() && self.reopening_until.is_some_and(|until| now < until)
    }

    /// Opens the port `wanted` when there is a password, and closes the port when there is none. While
    /// the wanted port does not open, the former one stays open, so that a wrong number locks nobody
    /// out. Returns whether anything changed.
    pub(crate) fn follow(
        &mut self,
        has_password: bool,
        wanted: u16,
        now: Instant,
        open: impl FnOnce(u16) -> io::Result<TcpListener>,
    ) -> bool {
        self.has_password = has_password;
        if self.wanted != wanted {
            self.wanted = wanted;
            self.refused = None;
            self.next_attempt = None;
            self.next_report = None;
        }
        if !has_password {
            self.next_attempt = None;
            #[cfg(target_os = "linux")]
            {
                self.reopening_until = None;
            }
            return self.listener.take().is_some();
        }
        if self.open_port() == Some(wanted) || self.next_attempt.is_some_and(|attempt| now < attempt) {
            return false;
        }
        match open(wanted) {
            Ok(listener) => {
                log::info!("The service holds the public port {wanted} open");
                self.listener = Some(Arc::new(listener));
                self.port = wanted;
                self.refused = None;
                self.next_attempt = None;
                self.next_report = None;
                true
            }
            #[cfg(target_os = "linux")]
            Err(_) if self.is_reopening(now) => false,
            Err(err) => {
                self.refused = Some(err.kind());
                self.next_attempt = Some(now + RETRY);
                if self.next_report.map_or(true, |report| now >= report) {
                    self.next_report = Some(now + REPORT);
                    let consequence = match self.open_port() {
                        Some(port) => format!("Port {port} stays open"),
                        None => "Nobody can connect".to_owned(),
                    };
                    log::error!(
                        "{consequence}, because the public port {wanted} cannot be opened: {err}. \
                         Trying again every {RETRY:?}"
                    );
                }
                false
            }
        }
    }

    pub(crate) fn open_port(&self) -> Option<u16> {
        self.listener.is_some().then_some(self.port)
    }

    /// What there is to say to whoever has changed the port.
    pub(crate) fn report(&self) -> Report {
        let open = self.open_port();
        let outcome = match self.refused {
            _ if !self.has_password => Some(PublicPortChange::NoPassword),
            _ if open == Some(self.wanted) => Some(PublicPortChange::Open),
            Some(io::ErrorKind::AddrInUse) => Some(PublicPortChange::Taken),
            Some(_) => Some(PublicPortChange::Refused),
            None => None,
        };
        Report {
            wanted: self.wanted,
            outcome,
            open,
        }
    }

    pub(crate) fn listener(&self) -> Option<&Arc<TcpListener>> {
        self.listener.as_ref()
    }

    pub(crate) fn state(&self) -> DoorState {
        match (&self.listener, self.has_password) {
            (Some(_), _) => DoorState::Open,
            (None, false) => DoorState::NoPassword,
            (None, true) => DoorState::Unavailable,
        }
    }
}

/// The ports that the service neither has nor wants any more, but did a moment ago. The system must not
/// keep them reserved.
#[cfg(any(windows, test))]
pub(crate) fn given_up(before: Report, now: Report) -> Vec<u16> {
    let mut ports: Vec<_> = before.open.into_iter().chain([before.wanted]).collect();
    ports.dedup();
    ports.retain(|port| *port != 0 && *port != now.wanted && Some(*port) != now.open);
    ports
}

/// A port that is reserved for us in the system.
#[cfg(any(windows, test))]
#[derive(Default)]
pub(crate) struct ReservedPort {
    failing_since: Option<Instant>,
}

#[cfg(any(windows, test))]
impl ReservedPort {
    const PATIENCE: Duration = Duration::from_secs(60);

    /// Opens the reserved port. If that fails for a minute, whatever the reason that the system
    /// gives, the reservation itself may be what keeps us out. Then `open_ordinary` gives it up and
    /// tries once without it, and the next attempt begins again with a reservation.
    pub(crate) fn open(
        &mut self,
        now: Instant,
        open_reserved: impl FnOnce() -> io::Result<TcpListener>,
        open_ordinary: impl FnOnce() -> io::Result<TcpListener>,
    ) -> io::Result<TcpListener> {
        let reserved = open_reserved();
        if reserved.is_ok() {
            self.failing_since = None;
            return reserved;
        }
        let since = *self.failing_since.get_or_insert(now);
        if now.duration_since(since) < Self::PATIENCE {
            return reserved;
        }
        self.failing_since = None;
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

    fn open(port: u16) -> io::Result<TcpListener> {
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        listen(hbb_common::tcp::bind_listener(address, |_| Ok(()))?)
    }

    /// What a child does with the socket that it gets.
    fn child(door: &Door) -> tokio::net::TcpListener {
        let socket = door.listener().unwrap().try_clone().unwrap();
        socket.set_nonblocking(true).unwrap();
        tokio::net::TcpListener::from_std(socket).unwrap()
    }

    #[tokio::test]
    async fn a_connection_that_comes_between_two_children_is_served_by_the_next() {
        let mut door = Door::default();
        assert!(door.follow(true, 0, Instant::now(), open));
        let address = door.listener().unwrap().local_addr().unwrap();

        let first = child(&door);
        let (_early, accepted) = tokio::join!(TcpStream::connect(address), first.accept());
        accepted.unwrap();
        drop(first);

        // No child, and still nobody else gets the port.
        assert_eq!(open(address.port()).unwrap_err().kind(), io::ErrorKind::AddrInUse);
        let mut owner = TcpStream::connect(address).await.unwrap();
        owner.write_all(b"hello").await.unwrap();

        let (mut served, _) = child(&door).accept().await.unwrap();
        let mut greeting = [0; 5];
        served.read_exact(&mut greeting).await.unwrap();
        assert_eq!(&greeting, b"hello");
    }

    #[test]
    fn a_reservation_goes_with_its_port() {
        let at = |wanted, open| Report {
            wanted,
            outcome: None,
            open,
        };
        for (before, now, expected) in [
            (at(0, None), at(21118, Some(21118)), &[][..]),
            (at(21118, Some(21118)), at(21118, Some(21118)), &[]),
            // The new port is taken: the former one is still open.
            (at(21118, Some(21118)), at(443, Some(21118)), &[]),
            (at(443, Some(21118)), at(443, Some(443)), &[21118]),
            // Back again, and the one that never opened is given up.
            (at(443, Some(21118)), at(21118, Some(21118)), &[443]),
            (at(443, Some(21118)), at(80, Some(80)), &[21118, 443]),
            // Without a password nothing is open, and the port stays reserved.
            (at(443, Some(443)), at(443, None), &[]),
        ] {
            assert_eq!(given_up(before, now), expected, "{before:?} {now:?}");
        }
    }

    #[test]
    fn the_former_port_stays_open_until_the_new_one_is() {
        let mut now = Instant::now();
        let mut door = Door::default();
        assert!(door.follow(true, 0, now, open));
        // The system has chosen this one, for the test.
        let former = door.listener().unwrap().local_addr().unwrap().port();
        (door.port, door.wanted) = (former, former);
        assert_eq!(door.report().outcome, Some(PublicPortChange::Open));

        let other = open(0).unwrap();
        let taken = other.local_addr().unwrap().port();
        assert!(!door.follow(true, taken, now, open));
        let report = Report {
            wanted: taken,
            outcome: Some(PublicPortChange::Taken),
            open: Some(former),
        };
        assert_eq!((door.report(), door.state()), (report, DoorState::Open));
        assert!(std::net::TcpStream::connect(("127.0.0.1", former)).is_ok());
        assert!(!door.follow(true, taken, now, |_| panic!("tried again without a pause")));

        // Once the other program has given it up, the service moves.
        drop(other);
        now += RETRY;
        assert!(door.follow(true, taken, now, open));
        assert_eq!(door.report().open, Some(taken));
        assert!(std::net::TcpStream::connect(("127.0.0.1", former)).is_err());

        // Whoever has mistyped goes back at once, without waiting for the next attempt.
        assert!(!door.follow(true, former, now, |_| Err(io::ErrorKind::PermissionDenied.into())));
        assert_eq!(door.report().outcome, Some(PublicPortChange::Refused));
        assert!(!door.follow(true, taken, now, |_| panic!("opened twice")));
        assert_eq!(door.report().outcome, Some(PublicPortChange::Open));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_port_that_does_not_fit_any_more_is_opened_anew() {
        let now = Instant::now();
        let mut door = Door::with(Some(open(0).unwrap()));
        let port = door.listener().unwrap().local_addr().unwrap().port();
        // systemd still has it for a moment.
        let copy = door.listener().unwrap().try_clone().unwrap();
        door.reopen(now);
        for _ in 0..3 {
            assert!(!door.follow(true, port, now, open));
            assert!(door.is_reopening(now));
        }
        drop(copy);
        assert!(door.follow(true, port, now, open));
        assert!(!door.is_reopening(now));

        // Without a password nothing is opened, and nobody waits for it.
        door.reopen(now);
        assert!(!door.follow(false, port, now, |_| panic!("opened without a password")));
        assert!(!door.is_reopening(now));

        // Somebody else has it. This does not go on for ever.
        door.reopen(now);
        let later = now + REOPENING;
        assert!(!door.follow(true, port, later, |_| Err(io::ErrorKind::AddrInUse.into())));
        assert!(!door.follow(true, port, later, |_| panic!("tried again without a pause")));
    }

    #[test]
    fn a_reservation_that_does_not_work_keeps_nobody_out() {
        let start = Instant::now();
        let mut port = ReservedPort::default();
        let in_use = || Err(io::Error::from(io::ErrorKind::AddrInUse));
        for cycle in 0..3 {
            let start = start + ReservedPort::PATIENCE * 2 * cycle;
            let mut ordinary = Vec::new();
            for second in (0..=60).step_by(5) {
                let now = start + Duration::from_secs(second);
                let opened = port.open(now, in_use, || {
                    ordinary.push(second);
                    in_use()
                });
                assert!(opened.is_err());
            }
            assert_eq!(ordinary, [60]);
        }
        let opened = port.open(start, || open(0), || panic!("gave the reservation up"));
        assert!(opened.is_ok());
    }

    #[tokio::test]
    async fn the_port_is_open_only_while_there_is_a_password() {
        let mut now = Instant::now();
        let mut door = Door::default();
        // Another program has the port. The service waits for it.
        let other = open(0).unwrap();
        let address = other.local_addr().unwrap();
        let port = address.port();
        assert!(!door.follow(false, port, now, |_| panic!("opened without a password")));
        assert_eq!(door.state(), DoorState::NoPassword);
        assert_eq!(door.report().outcome, Some(PublicPortChange::NoPassword));

        assert!(!door.follow(true, port, now, open));
        assert_eq!(door.state(), DoorState::Unavailable);
        drop(other);
        assert!(!door.follow(true, port, now, |_| panic!("tried again without a pause")));
        now += RETRY;
        assert!(door.follow(true, port, now, open));
        assert_eq!(door.state(), DoorState::Open);
        assert!(!door.follow(true, port, now, |_| panic!("opened twice")));

        assert!(door.follow(false, port, now, |_| panic!("opened without a password")));
        assert_eq!(door.state(), DoorState::NoPassword);
        assert!(TcpStream::connect(address).await.is_err());
    }
}
