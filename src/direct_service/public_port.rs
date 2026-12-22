//! The public port, for IPv6 and IPv4.
//!
//! One socket serves both, so nobody can take the port for only one of them, and whoever hands the
//! port on has one socket to pass. IPv4 hosts arrive on it as `::ffff:a.b.c.d`.

use hbb_common::{
    log,
    tcp::{bind_listener, PUBLIC_BACKLOG},
    tokio::net::TcpSocket,
};
use socket2::SockRef;
use std::{
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener},
};

/// Binds `port`. `prepare` sees the socket before. A system without IPv6 gets a socket for IPv4.
pub(crate) fn bind(
    port: u16,
    prepare: impl Fn(&TcpSocket) -> io::Result<()>,
) -> io::Result<TcpListener> {
    // The native Windows full-peer presentation transaction runs the REAL Flutter viewer/server
    // stack in a disposable zero-interface VM. Its non-default probe build is compile-confined to
    // loopback, so the runtime evidence can never create a wildcard bind. Release-artifact
    // compilation never enables this feature.
    if cfg!(all(windows, feature = "windows-full-peer-presentation-probe")) {
        return bind_listener((Ipv4Addr::LOCALHOST, port).into(), prepare);
    }
    let both = bind_listener((Ipv6Addr::UNSPECIFIED, port).into(), |socket| {
        // Windows, and Linux with `net.ipv6.bindv6only`, would leave IPv4 out.
        SockRef::from(socket).set_only_v6(false)?;
        prepare(socket)
    });
    match both {
        Err(without_ipv6) if without_ipv6.kind() != io::ErrorKind::AddrInUse => {
            let bound = bind_listener((Ipv4Addr::UNSPECIFIED, port).into(), prepare)?;
            log::warn!("The public port is open for IPv4 only: {without_ipv6}");
            Ok(bound)
        }
        both => both,
    }
}

pub(crate) fn listen(bound: TcpListener) -> io::Result<TcpListener> {
    SockRef::from(&bound).listen(PUBLIC_BACKLOG as i32)?;
    Ok(bound)
}

pub(crate) fn open(port: u16) -> io::Result<TcpListener> {
    listen(bind(port, |_| Ok(()))?)
}

/// Where a connection comes from, with an IPv4 host as such. The limits, the log and the window
/// all get this form.
pub(crate) fn origin(address: SocketAddr) -> SocketAddr {
    (address.ip().to_canonical(), address.port()).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, TcpStream};

    fn has_ipv6() -> bool {
        TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).is_ok()
    }

    #[test]
    fn one_socket_serves_both_families() {
        let host = open(0).unwrap();
        host.set_nonblocking(false).unwrap();
        let port = host.local_addr().unwrap().port();
        let ipv6 = has_ipv6().then_some(IpAddr::from(Ipv6Addr::LOCALHOST));
        for address in [IpAddr::from(Ipv4Addr::LOCALHOST)].into_iter().chain(ipv6) {
            let viewer = TcpStream::connect((address, port)).unwrap();
            let (_, came_from) = host.accept().unwrap();
            assert_eq!(origin(came_from), viewer.local_addr().unwrap());
            assert_eq!(origin(came_from).ip(), address);
        }
    }

    #[test]
    fn nobody_else_gets_the_port_for_one_family() {
        let host = open(0).unwrap();
        let port = host.local_addr().unwrap().port();
        let mut addresses = vec![
            IpAddr::from(Ipv4Addr::UNSPECIFIED),
            Ipv4Addr::LOCALHOST.into(),
        ];
        if has_ipv6() {
            addresses.extend([
                IpAddr::from(Ipv6Addr::UNSPECIFIED),
                Ipv6Addr::LOCALHOST.into(),
            ]);
        }
        for address in addresses {
            let taken = bind_listener((address, port).into(), |_| Ok(())).and_then(listen);
            assert!(taken.is_err(), "{address}");
        }
        assert_eq!(open(port).unwrap_err().kind(), io::ErrorKind::AddrInUse);
    }

    #[test]
    fn a_port_that_is_taken_for_one_family_is_taken() {
        // This socket goes first, as that of a program which wants to keep the owner out.
        let other = bind_listener((Ipv4Addr::LOCALHOST, 0).into(), |_| Ok(())).unwrap();
        let other = listen(other).unwrap();
        let port = other.local_addr().unwrap().port();
        assert_eq!(open(port).unwrap_err().kind(), io::ErrorKind::AddrInUse);
        drop(other);
        open(port).unwrap();
    }

    #[test]
    fn a_system_without_ipv6_gets_ipv4() {
        let refuses_ipv6 = |socket: &TcpSocket| match SockRef::from(socket).only_v6() {
            Ok(_) => Err(io::ErrorKind::AddrNotAvailable.into()),
            Err(_) => Ok(()),
        };
        let host = bind(0, refuses_ipv6).unwrap();
        assert!(host.local_addr().unwrap().is_ipv4());
    }
}
