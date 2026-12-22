use super::descriptors;
use crate::direct_service::door;
use hbb_common::{libc, log};
use std::{
    io,
    net::TcpListener,
    os::{
        fd::{AsFd, FromRawFd},
        linux::net::SocketAddrExt,
        unix::{
            ffi::OsStrExt,
            net::{SocketAddr, UnixDatagram},
        },
    },
};

/// systemd keeps the public ports open while the service starts again, and passes them as the first
/// descriptors after the usual three. The unit allows two. If there are ever more, the service takes them
/// all: those that it leaves with systemd would be open for ever and answer nobody.
pub fn stored_ports() -> std::ops::Range<libc::c_int> {
    let variable = |name| std::env::var(name).unwrap_or_default();
    passed(&variable("LISTEN_PID"), &variable("LISTEN_FDS"), std::process::id())
}

fn passed(receiver: &str, count: &str, own_pid: u32) -> std::ops::Range<libc::c_int> {
    let count = match receiver.parse::<u32>() {
        Ok(pid) if own_pid == pid => count.parse::<u8>().unwrap_or(0),
        _ => 0,
    };
    let first = libc::STDERR_FILENO + 1;
    first..first + libc::c_int::from(count)
}

/// The ports that systemd has kept.
#[derive(Default)]
pub(super) struct StoredPorts {
    pub(super) usable: Vec<TcpListener>,
    /// It also has some that are of no use, and would keep them for ever.
    pub(super) has_others: bool,
}

/// Only for the start.
pub(super) fn take_stored_ports() -> StoredPorts {
    let stored = |port| unsafe { TcpListener::from_raw_fd(port) };
    take(stored_ports().map(stored).collect())
}

fn take(stored: Vec<TcpListener>) -> StoredPorts {
    let mut ports = StoredPorts::default();
    for port in &stored {
        // The programs that the service starts would inherit what systemd passes, but not a copy.
        match port.try_clone().and_then(door::listen) {
            Ok(port) => ports.usable.push(port),
            Err(err) => {
                log::warn!("A public port that systemd has kept is of no use: {err}");
                ports.has_others = true;
            }
        }
    }
    ports
}

pub(super) struct ServiceNotification {
    socket: Option<UnixDatagram>,
}

impl ServiceNotification {
    pub(super) fn from_environment() -> io::Result<Self> {
        let socket = std::env::var_os("NOTIFY_SOCKET")
            .map(|address| Self::connect(address.as_bytes()))
            .transpose()?;
        Ok(Self { socket })
    }

    fn connect(address: &[u8]) -> io::Result<UnixDatagram> {
        let address = match address.first() {
            Some(b'@') if address.len() > 1 => SocketAddr::from_abstract_name(&address[1..])?,
            Some(b'/') => SocketAddr::from_pathname(std::ffi::OsStr::from_bytes(address))?,
            _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "Invalid NOTIFY_SOCKET")),
        };
        let socket = UnixDatagram::unbound()?;
        socket.set_nonblocking(true)?;
        socket.connect_addr(&address)?;
        Ok(socket)
    }

    fn send(&mut self, message: &[u8]) -> io::Result<()> {
        self.send_with(message, None)
    }

    fn send_with(&mut self, message: &[u8], port: Option<&TcpListener>) -> io::Result<()> {
        match self.socket.as_ref() {
            Some(socket) => descriptors::send(socket.as_fd(), message, port.map(AsFd::as_fd)),
            None => Ok(()),
        }
    }

    pub(super) fn ready(&mut self) -> io::Result<()> {
        self.send(b"READY=1")
    }

    /// systemd starts the service again if this does not come for the time in the unit.
    pub(super) fn alive(&mut self) -> io::Result<()> {
        self.send(b"WATCHDOG=1")
    }

    /// Keep a public port open while the service starts again after a crash or an update.
    pub(super) fn keep_port(&mut self, port: &TcpListener) -> io::Result<()> {
        self.send_with(b"FDSTORE=1\nFDNAME=port", Some(port))
    }

    pub(super) fn drop_ports(&mut self) -> io::Result<()> {
        self.send(b"FDSTOREREMOVE=1\nFDNAME=port")
    }

    pub(super) fn stopping(&mut self) -> io::Result<()> {
        self.send(b"STOPPING=1\nEXTEND_TIMEOUT_USEC=30000000")
    }

    pub(super) fn extend_stop(&mut self) -> io::Result<()> {
        self.send(b"EXTEND_TIMEOUT_USEC=30000000")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::UdpSocket,
        os::{
            fd::OwnedFd,
            unix::{fs::DirBuilderExt, io::AsRawFd},
        },
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn name() -> String {
        format!("rustdesk-notify-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
    }

    fn abstract_peer() -> (UnixDatagram, ServiceNotification, SocketAddr) {
        let name = name();
        let address = SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
        let peer = UnixDatagram::bind_addr(&address).unwrap();
        peer.set_nonblocking(true).unwrap();
        let socket = ServiceNotification::connect(format!("@{name}").as_bytes()).unwrap();
        (peer, ServiceNotification { socket: Some(socket) }, address)
    }

    fn receive(peer: &UnixDatagram, expected: &[u8]) {
        let mut data = [0; 128];
        let count = peer.recv(&mut data).unwrap();
        assert_eq!(&data[..count], expected);
    }

    #[test]
    fn only_what_is_passed_to_this_process_is_taken() {
        for (receiver, count, expected) in [
            ("7", "1", 3..4),
            ("7", "2", 3..5),
            ("7", "3", 3..6),
            // The program that this one was started by has got them.
            ("8", "2", 3..3),
            ("7", "", 3..3),
            ("7", "-1", 3..3),
            ("7", "300", 3..3),
            ("", "", 3..3),
        ] {
            assert_eq!(passed(receiver, count, 7), expected, "{receiver} {count}");
        }
    }

    #[test]
    fn a_stored_socket_that_is_of_no_use_does_not_take_the_good_one_with_it() {
        let port = || TcpListener::bind("127.0.0.1:0").unwrap();
        let useless = || TcpListener::from(OwnedFd::from(UdpSocket::bind("127.0.0.1:0").unwrap()));
        let good = port();
        let address = good.local_addr().unwrap();
        for stored in [vec![useless(), good.try_clone().unwrap()], vec![good, useless()]] {
            let ports = take(stored);
            assert!(ports.has_others);
            assert_eq!(ports.usable.len(), 1);
            assert_eq!(ports.usable[0].local_addr().unwrap(), address);
        }
        assert!(!take(vec![port(), port()]).has_others);
    }

    #[test]
    fn absent_manager_is_optional() {
        assert!(std::env::var_os("NOTIFY_SOCKET").is_none());
        let mut notification = ServiceNotification::from_environment().unwrap();
        assert!(notification.socket.is_none());
        notification.ready().unwrap();
        notification.stopping().unwrap();
        notification.extend_stop().unwrap();
    }

    #[test]
    fn malformed_addresses_refuse() {
        for address in [b"".as_slice(), b"@", b"relative", b"/invalid\0address"] {
            assert_eq!(ServiceNotification::connect(address).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn pathname_notifications_preserve_exact_datagrams() {
        let directory = std::env::temp_dir().join(name());
        std::fs::DirBuilder::new().mode(0o700).create(&directory).unwrap();
        let path = directory.join("notify");
        let peer = UnixDatagram::bind(&path).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut notification = ServiceNotification {
            socket: Some(ServiceNotification::connect(path.as_os_str().as_bytes()).unwrap()),
        };
        notification.ready().unwrap();
        receive(&peer, b"READY=1");
        notification.alive().unwrap();
        receive(&peer, b"WATCHDOG=1");
        notification.stopping().unwrap();
        receive(&peer, b"STOPPING=1\nEXTEND_TIMEOUT_USEC=30000000");
        notification.extend_stop().unwrap();
        receive(&peer, b"EXTEND_TIMEOUT_USEC=30000000");
        drop(peer);
        drop(notification);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn systemd_gets_the_port_itself() {
        let (peer, mut notification, _) = abstract_peer();
        let port = TcpListener::bind("127.0.0.1:0").unwrap();
        notification.keep_port(&port).unwrap();
        let (_, kept) = descriptors::receive(peer.as_fd()).unwrap().unwrap();
        let kept = TcpListener::from(kept.unwrap());
        assert_eq!(kept.local_addr().unwrap(), port.local_addr().unwrap());
        notification.drop_ports().unwrap();
        receive(&peer, b"FDSTOREREMOVE=1\nFDNAME=port");
    }

    #[test]
    fn queue_pressure_retains_endpoint_and_recovers() {
        let (peer, mut notification, address) = abstract_peer();
        let descriptor = notification.socket.as_ref().unwrap().as_raw_fd();
        let filler = UnixDatagram::unbound().unwrap();
        filler.set_nonblocking(true).unwrap();
        filler.connect_addr(&address).unwrap();
        let mut queued = 0;
        loop {
            assert!(queued < 4096, "kernel queue never reached backpressure");
            match filler.send(b"occupied") {
                Ok(count) => { assert_eq!(count, 8); queued += 1; }
                Err(error) => { assert_eq!(error.kind(), io::ErrorKind::WouldBlock); break; }
            }
        }
        assert!(queued > 0);
        assert_eq!(notification.stopping().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(notification.extend_stop().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(notification.socket.as_ref().unwrap().as_raw_fd(), descriptor);
        for _ in 0..queued { receive(&peer, b"occupied"); }
        let mut data = [0; 128];
        assert_eq!(peer.recv(&mut data).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        notification.stopping().unwrap();
        receive(&peer, b"STOPPING=1\nEXTEND_TIMEOUT_USEC=30000000");
        notification.extend_stop().unwrap();
        receive(&peer, b"EXTEND_TIMEOUT_USEC=30000000");
        assert_eq!(notification.socket.as_ref().unwrap().as_raw_fd(), descriptor);
    }

    #[test]
    fn closed_peer_errors_persist_without_redirecting_to_replacement() {
        let (peer, mut notification, address) = abstract_peer();
        let descriptor = notification.socket.as_ref().unwrap().as_raw_fd();
        drop(peer);
        assert!(notification.stopping().is_err());
        let replacement = UnixDatagram::bind_addr(&address).unwrap();
        replacement.set_nonblocking(true).unwrap();
        for _ in 0..3 {
            assert!(notification.extend_stop().is_err());
            assert_eq!(notification.socket.as_ref().unwrap().as_raw_fd(), descriptor);
        }
        let mut data = [0; 128];
        assert_eq!(replacement.recv(&mut data).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        let mut fresh = ServiceNotification {
            socket: Some(ServiceNotification::connect(
                format!("@{}", std::str::from_utf8(address.as_abstract_name().unwrap()).unwrap()).as_bytes(),
            ).unwrap()),
        };
        fresh.ready().unwrap();
        receive(&replacement, b"READY=1");
    }
}
