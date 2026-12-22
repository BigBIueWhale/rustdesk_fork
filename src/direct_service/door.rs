//! The public port, which the service holds open for as long as it runs.
//!
//! The server child is replaced when the desktop moves to another session and when something goes
//! wrong with it. If each child opened the port itself, any local program could take it in between
//! and keep the owner out, and whoever connected at that moment was refused. So the service opens
//! the port and gives every child the same socket. A connection that arrives while there is no
//! child waits in the queue of the kernel, and the next child serves it.
//!
//! The service never accepts a connection. It opens the port only while a password is stored. Who
//! may come in is decided by the child, with the password that the service gave it.

use hbb_common::{
    config::{self, Config},
    log, tokio,
};
use std::{
    io,
    net::TcpListener,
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

impl DoorState {
    pub(crate) fn from_number(number: u32) -> Option<Self> {
        [Self::Open, Self::NoPassword, Self::Unavailable]
            .into_iter()
            .find(|state| *state as u32 == number)
    }
}

/// Whether anybody may connect at all: there is a password, and the program does not only connect to
/// others.
pub(crate) fn is_wanted() -> bool {
    Config::has_permanent_password() && !config::is_outgoing_only()
}

/// In a child: whether a turn of its network shows that all is well, if it `serves` the public port
/// or not. The service replaces a child that shows nothing for a minute, because nobody can connect
/// to it. That includes one that has the port and does not take it, for example because it could
/// not read the password. Where there is no port to serve, turning is enough.
pub(crate) fn is_sign_of_life(serves: bool, state: DoorState) -> bool {
    serves || state != DoorState::Open
}

/// In a child: serve the port that the service `held` open and passed.
///
/// The socket stays with the caller, because it is passed only once. While a new password is on its
/// way, the child may drop what it gets here. It takes no connections then, but they can wait.
pub(crate) fn serve(
    state: DoorState,
    held: Option<&TcpListener>,
) -> io::Result<tokio::net::TcpListener> {
    let error = |kind, text: &str| Err(io::Error::new(kind, text));
    let Some(held) = held else {
        return match state {
            DoorState::Unavailable => {
                error(io::ErrorKind::AddrInUse, "the service cannot open the port")
            }
            _ => error(io::ErrorKind::NotFound, "the service has not opened the port"),
        };
    };
    let listener = held.try_clone()?;
    listener.set_nonblocking(true)?;
    tokio::net::TcpListener::from_std(listener)
}

#[derive(Default)]
pub(crate) struct Door {
    listener: Option<TcpListener>,
    is_wanted: bool,
    next_attempt: Option<Instant>,
    next_report: Option<Instant>,
}

impl Door {
    /// Opens the port when it `is_wanted`, and closes it otherwise. Returns whether that changed the
    /// state, or the socket.
    ///
    /// A child that has the port must be replaced then, because it must not keep one that is closed.
    /// If the password was cleared, that ends the sessions, as every change of it does.
    pub(crate) fn follow(
        &mut self,
        is_wanted: bool,
        now: Instant,
        open: impl FnOnce() -> io::Result<TcpListener>,
    ) -> bool {
        let before = self.state();
        self.is_wanted = is_wanted;
        let is_lost = self.is_lost();
        if is_lost {
            self.listener = None;
        }
        if !is_wanted {
            self.next_attempt = None;
            self.listener = None;
        } else if self.listener.is_none()
            && self.next_attempt.map_or(true, |attempt| now >= attempt)
        {
            self.attempt(now, open);
        }
        is_lost || self.state() != before
    }

    /// On Linux, a child can shut the socket down that it shares with the service. It never works
    /// again then, and every later child would get it like that.
    fn is_lost(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self
            .listener
            .as_ref()
            .is_some_and(|listener| matches!(is_listening(listener), Ok(false)));
        #[cfg(not(target_os = "linux"))]
        false
    }

    fn attempt(&mut self, now: Instant, open: impl FnOnce() -> io::Result<TcpListener>) {
        match open() {
            Ok(listener) => {
                log::info!("The service holds the public port open");
                self.listener = Some(listener);
                self.next_attempt = None;
                self.next_report = None;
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
            }
        }
    }

    pub(crate) fn listener(&self) -> Option<&TcpListener> {
        self.listener.as_ref()
    }

    pub(crate) fn state(&self) -> DoorState {
        match (&self.listener, self.is_wanted) {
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
    let bound = hbb_common::tcp::bind_listener(super::public_address(), |_| Ok(()))?;
    listen(&bound)?;
    Ok(bound)
}

pub(crate) fn listen(bound: &TcpListener) -> io::Result<()> {
    socket2::SockRef::from(bound).listen(hbb_common::tcp::PUBLIC_BACKLOG as i32)
}

#[cfg(target_os = "linux")]
fn is_listening(socket: &TcpListener) -> io::Result<bool> {
    use hbb_common::libc;
    use std::os::fd::AsRawFd as _;

    let mut listens: libc::c_int = 0;
    let mut size = std::mem::size_of_val(&listens) as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_ACCEPTCONN,
            (&mut listens as *mut libc::c_int).cast(),
            &mut size,
        )
    };
    match result {
        0 => Ok(listens != 0),
        _ => Err(io::Error::last_os_error()),
    }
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
        let bound = hbb_common::tcp::bind_listener(address, |_| Ok(()))?;
        listen(&bound)?;
        Ok(bound)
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

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_child_cannot_close_the_port_for_good() {
        let mut door = Door::default();
        door.follow(true, Instant::now(), || open(0));
        let address = door.listener().unwrap().local_addr().unwrap();
        let first = child(&door);
        socket2::SockRef::from(&first)
            .shutdown(std::net::Shutdown::Both)
            .unwrap();
        assert!(first.accept().await.is_err());
        assert!(TcpStream::connect(address).await.is_err());

        // The former child still has the dead socket.
        assert!(door.follow(true, Instant::now(), || open(address.port())));
        assert!(!door.follow(true, Instant::now(), || panic!("opened twice")));
        let next = child(&door);
        let (owner, served) = tokio::join!(TcpStream::connect(address), next.accept());
        assert!(owner.is_ok() && served.is_ok());
        drop(first);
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
        assert!(door.follow(true, now, || open(address.port())));
        assert_eq!(door.state(), DoorState::Unavailable);
        now += RETRY;
        assert!(!door.follow(true, now, || open(address.port())));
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
