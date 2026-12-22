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
    has_password: bool,
    next_attempt: Option<Instant>,
    next_report: Option<Instant>,
}

impl Door {
    /// Begins with a port that is open already.
    #[cfg(target_os = "linux")]
    pub(crate) fn with(listener: Option<TcpListener>) -> Self {
        Self {
            listener: listener.map(Arc::new),
            ..Self::default()
        }
    }

    /// Opens the port when there is a password, and closes it when there is none. Returns whether
    /// that changed anything. The child that runs has no use then: it has no socket, or one that
    /// must not stay open.
    pub(crate) fn follow(
        &mut self,
        has_password: bool,
        now: Instant,
        open: impl FnOnce() -> io::Result<TcpListener>,
    ) -> bool {
        self.has_password = has_password;
        if !has_password {
            self.next_attempt = None;
            return self.listener.take().is_some();
        }
        if self.listener.is_some() || self.next_attempt.is_some_and(|attempt| now < attempt) {
            return false;
        }
        match open() {
            Ok(listener) => {
                log::info!("The service holds the public port open");
                self.listener = Some(Arc::new(listener));
                self.next_attempt = None;
                self.next_report = None;
                true
            }
            Err(err) => {
                self.next_attempt = Some(now + RETRY);
                if self.next_report.map_or(true, |report| now >= report) {
                    self.next_report = Some(now + REPORT);
                    log::error!(
                        "Nobody can connect, because the public port cannot be opened: {err}. \
                         Trying again every {RETRY:?}"
                    );
                }
                false
            }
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

/// Opens the public port for a process that hands the socket on.
pub(crate) fn open_public_port() -> io::Result<TcpListener> {
    listen(hbb_common::tcp::bind_listener(super::public_address(), |_| Ok(()))?)
}

pub(crate) fn listen(bound: TcpListener) -> io::Result<TcpListener> {
    socket2::SockRef::from(&bound).listen(hbb_common::tcp::PUBLIC_BACKLOG as i32)?;
    Ok(bound)
}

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
        assert!(door.follow(true, Instant::now(), || open(0)));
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
        assert!(!door.follow(false, now, || panic!("opened without a password")));
        assert_eq!(door.state(), DoorState::NoPassword);

        // Another program has the port. The service waits for it.
        let other = open(0).unwrap();
        let address = other.local_addr().unwrap();
        assert!(!door.follow(true, now, || open(address.port())));
        assert_eq!(door.state(), DoorState::Unavailable);
        drop(other);
        assert!(!door.follow(true, now, || panic!("tried again without a pause")));
        now += RETRY;
        assert!(door.follow(true, now, || open(address.port())));
        assert_eq!(door.state(), DoorState::Open);
        assert!(!door.follow(true, now, || panic!("opened twice")));

        assert!(door.follow(false, now, || panic!("opened without a password")));
        assert_eq!(door.state(), DoorState::NoPassword);
        assert!(TcpStream::connect(address).await.is_err());
    }
}
