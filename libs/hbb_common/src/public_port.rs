//! The public port, for IPv6 and IPv4.
//!
//! One socket serves both, so nobody can take the port for only one of them, and whoever hands the
//! port on has one socket to pass. IPv4 hosts arrive on it as `::ffff:a.b.c.d`.

use crate::tcp::{bind_listener, PUBLIC_BACKLOG};
use serde_derive::{Deserialize, Serialize};
use socket2::SockRef;
use std::{
    io,
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, UdpSocket},
};
use tokio::net::TcpSocket;

/// Binds `port`. `prepare` sees the socket before. A system without IPv6 gets a socket for IPv4.
pub fn bind(
    port: u16,
    prepare: impl Fn(&TcpSocket) -> io::Result<()>,
) -> io::Result<TcpListener> {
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

pub fn listen(bound: TcpListener) -> io::Result<TcpListener> {
    SockRef::from(&bound).listen(PUBLIC_BACKLOG as i32)?;
    Ok(bound)
}

pub fn open(port: u16) -> io::Result<TcpListener> {
    listen(bind(port, |_| Ok(()))?)
}

/// Whether a socket at `address` is what the public port should be. One for IPv4 only is not, once the
/// system has IPv6, which can come later than this program, for example when the computer starts. It
/// stays if another program has the port in IPv6, because without it there would be none at all.
pub fn is_right(address: SocketAddr, port: u16) -> bool {
    address.port() == port
        && address.ip().is_unspecified()
        && (address.is_ipv6() || !is_free_in_ipv6(port))
}

fn is_free_in_ipv6(port: u16) -> bool {
    bind_listener((Ipv6Addr::UNSPECIFIED, port).into(), |socket| {
        SockRef::from(socket).set_only_v6(true)
    })
    .is_ok()
}

/// Where a connection comes from, with an IPv4 host as such. The limits, the log and the window
/// all get this form.
pub fn origin(address: SocketAddr) -> SocketAddr {
    (address.ip().to_canonical(), address.port()).into()
}

/// Whether a connection that came `from` there to `own` has passed the router, and any firewall in it.
/// One from the same network has not, nor one from a VPN or a container, and those have private
/// addresses. In IPv6 a neighbour has a public one as well, so the /48 of this computer counts as its
/// network. A household or a company hardly ever has more.
pub fn is_from_the_internet(from: IpAddr, own: IpAddr) -> bool {
    match (from, own) {
        (IpAddr::V4(from), IpAddr::V4(own)) => {
            is_public(from) && from.octets()[..3] != own.octets()[..3]
        }
        (IpAddr::V6(from), IpAddr::V6(own)) => {
            is_global(from) && from.segments()[..3] != own.segments()[..3]
        }
        _ => false,
    }
}

/// A router and its firewall treat the two apart. A login with one of them says nothing about the other.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Family {
    #[serde(rename = "IPv4")]
    Ipv4,
    #[serde(rename = "IPv6")]
    Ipv6,
}

impl Family {
    pub const BOTH: [Self; 2] = [Self::Ipv4, Self::Ipv6];

    pub fn of(address: IpAddr) -> Self {
        match address {
            IpAddr::V4(_) => Self::Ipv4,
            IpAddr::V6(_) => Self::Ipv6,
        }
    }

    /// Those with which this computer has a way to the internet. Nobody can come in with the other.
    pub fn of_this_computer() -> Vec<Self> {
        let has_a_way = |family: &Self| family.has_a_way();
        Self::BOTH.iter().copied().filter(has_a_way).collect()
    }

    /// Asks the system for the way to an address that nobody has. Nothing is sent for that.
    fn has_a_way(&self) -> bool {
        let (from, to): (IpAddr, IpAddr) = match self {
            Self::Ipv4 => (Ipv4Addr::UNSPECIFIED.into(), Ipv4Addr::new(192, 0, 2, 1).into()),
            Self::Ipv6 => {
                let nobody = Ipv6Addr::new(0x2000, 0, 0, 0, 0, 0, 0, 1);
                (Ipv6Addr::UNSPECIFIED.into(), nobody.into())
            }
        };
        let own = UdpSocket::bind((from, 0)).and_then(|socket| {
            socket.connect((to, 9))?;
            socket.local_addr()
        });
        match own.map(|own| own.ip()) {
            Ok(IpAddr::V4(own)) => !own.is_loopback(),
            Ok(IpAddr::V6(own)) => is_global(own),
            Err(_) => false,
        }
    }
}

impl fmt::Display for Family {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Ipv4 => "IPv4",
            Self::Ipv6 => "IPv6",
        })
    }
}

/// All IPv6 addresses that are given to networks begin like this.
fn is_global(address: Ipv6Addr) -> bool {
    address.segments()[0] & 0xe000 == 0x2000
}

fn is_public(address: Ipv4Addr) -> bool {
    let [first, second, ..] = address.octets();
    let is_shared_by_a_provider = first == 100 && second & 0xc0 == 64;
    let is_for_measurements = first == 198 && second & 0xfe == 18;
    let is_for_a_host = (1..224).contains(&first);
    is_for_a_host
        && !address.is_private()
        && !address.is_loopback()
        && !address.is_link_local()
        && !is_shared_by_a_provider
        && !is_for_measurements
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;

    #[test]
    fn a_computer_knows_with_what_it_can_be_reached() {
        // What this one has is for its network to say, but the loopback alone is no way out.
        for family in Family::of_this_computer() {
            assert!(family.has_a_way());
        }
        assert_eq!(Family::of(Ipv6Addr::LOCALHOST.into()), Family::Ipv6);
        assert_eq!(Family::of(Ipv4Addr::LOCALHOST.into()), Family::Ipv4);
        assert_eq!(serde_json::to_string(&Family::BOTH).unwrap(), r#"["IPv4","IPv6"]"#);
        assert_eq!(Family::Ipv6.to_string(), "IPv6");
    }

    #[test]
    fn only_who_has_passed_the_router_comes_from_the_internet() {
        let comes = |from: &str, own: &str| {
            is_from_the_internet(from.parse().unwrap(), own.parse().unwrap())
        };
        let at_home = "192.168.7.5";
        for from in ["203.0.113.9", "8.8.8.8", "100.63.255.255", "100.128.0.1", "172.32.0.1"] {
            assert!(comes(from, at_home), "{from}");
        }
        for from in [
            "192.168.7.9", "10.0.0.1", "172.17.0.1", "169.254.3.4", "127.0.0.1", "0.0.0.0",
            // A provider's own network, and Tailscale.
            "100.64.0.1", "100.127.255.254",
            "198.18.0.1", "224.0.0.1", "255.255.255.255",
        ] {
            assert!(!comes(from, at_home), "{from}");
        }
        assert!(!comes("203.0.113.9", "203.0.113.200"), "side by side without a router");
        assert!(comes("203.0.113.9", "203.0.114.200"));

        let own = "2001:db8:1:2::5";
        for from in ["2001:db8:2:2::5", "2a01:4f8::1"] {
            assert!(comes(from, own), "{from}");
        }
        for from in [
            // The laptop on the sofa, with an address that the whole world can use.
            "2001:db8:1:2::9", "2001:db8:1:ff::9",
            "fe80::1", "fd77::1", "::1", "::", "ff02::1",
        ] {
            assert!(!comes(from, own), "{from}");
        }
    }

    /// Some computers have no IPv6, and some containers only no address for it.
    fn has_ipv6_loopback() -> bool {
        TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).is_ok()
    }

    #[test]
    fn one_socket_serves_both_families() {
        let host = open(0).unwrap();
        host.set_nonblocking(false).unwrap();
        let port = host.local_addr().unwrap().port();
        let knows_ipv6 = TcpSocket::new_v6().is_ok();
        assert_eq!(host.local_addr().unwrap().is_ipv6(), knows_ipv6);
        let ipv6 = has_ipv6_loopback().then_some(IpAddr::from(Ipv6Addr::LOCALHOST));
        for address in std::iter::once(Ipv4Addr::LOCALHOST.into()).chain(ipv6) {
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
        if has_ipv6_loopback() {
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
        // The first socket is the one for IPv6. On Windows, one for IPv4 also has the options of IPv6.
        let is_ipv6 = std::cell::Cell::new(TcpSocket::new_v6().is_ok());
        let refuses_ipv6 = |_: &TcpSocket| match is_ipv6.take() {
            true => Err(io::ErrorKind::AddrNotAvailable.into()),
            false => Ok(()),
        };
        let host = bind(0, refuses_ipv6).unwrap();
        assert!(host.local_addr().unwrap().is_ipv4());
        // It stays only as long as the system really has none.
        let address = host.local_addr().unwrap();
        assert_eq!(is_right(address, address.port()), TcpSocket::new_v6().is_err());
        // Another program is faster in IPv6. Then this one is better than none.
        let _other = bind_listener((Ipv6Addr::UNSPECIFIED, address.port()).into(), |socket| {
            SockRef::from(socket).set_only_v6(true)
        })
        .and_then(listen);
        assert!(is_right(address, address.port()));
    }

    #[test]
    fn a_kept_socket_has_to_fit() {
        let host = open(0).unwrap().local_addr().unwrap();
        assert!(is_right(host, host.port()));
        assert!(!is_right(host, host.port() ^ 1));
        assert!(!is_right((Ipv4Addr::LOCALHOST, 5).into(), 5));
        assert!(!is_right((Ipv6Addr::LOCALHOST, 5).into(), 5));
    }
}
