//! Wake on LAN: the hardware addresses of this computer, and the packet that wakes another one.
//!
//! A sleeping computer has no IP address that anybody could ask for. Its network card waits for a
//! frame that names its hardware address sixteen times, and the broadcast of its network reaches it.
//! So whoever sends the packet has to be in the same network, or a router has to let it in.
//!
//! The packet proves nothing and opens nothing. Whoever is in the network can send it anyway, and
//! nobody answers it. This only sends and never listens.

use crate::{
    protos::message::{option_message::BoolOption, NetworkCard, NetworkCards},
    ResultType,
};
use anyhow::bail;
use serde_derive::{Deserialize, Serialize};
use std::{
    convert::TryInto,
    fmt,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    str::FromStr,
    time::Duration,
};

/// A dock, a cable and Wi-Fi make a few. No honest computer names more.
pub const MOST_ADDRESSES: usize = 8;
/// "Discard". The card does not look at it, but routers that let the packet in often expect it.
const PORT: u16 = 9;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct HardwareAddress([u8; 6]);

impl HardwareAddress {
    /// Refuses what no single card has: nothing, and the address of a group.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let address: [u8; 6] = bytes.try_into().ok()?;
        (address != [0; 6] && address[0] & 1 == 0).then_some(Self(address))
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    fn packet(&self) -> Vec<u8> {
        let mut packet = vec![0xff; 6];
        for _ in 0..16 {
            packet.extend_from_slice(&self.0);
        }
        packet
    }
}

impl fmt::Display for HardwareAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, f] = self.0;
        write!(formatter, "{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{f:02x}")
    }
}

impl FromStr for HardwareAddress {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> ResultType<Self> {
        let bytes: Result<Vec<_>, _> = text
            .trim()
            .split(':')
            .map(|part| u8::from_str_radix(part, 16))
            .collect();
        match bytes.ok().and_then(|bytes| Self::from_bytes(&bytes)) {
            Some(address) => Ok(address),
            None => bail!("this is no hardware address"),
        }
    }
}

/// A network card of this computer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Card {
    pub address: HardwareAddress,
    /// Whether it may wake the computer, if the system tells that to everybody.
    pub is_ready: Option<bool>,
}

/// The same for the viewer's file of a computer.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct SavedCard {
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_ready: Option<bool>,
}

/// What the host says about itself.
pub fn to_message(cards: &[Card]) -> NetworkCards {
    let named = |card: &Card| NetworkCard {
        address: card.address.bytes().to_vec().into(),
        is_ready: match card.is_ready {
            Some(true) => BoolOption::Yes,
            Some(false) => BoolOption::No,
            None => BoolOption::NotSet,
        }
        .into(),
        ..Default::default()
    };
    NetworkCards {
        cards: cards.iter().map(named).collect(),
        ..Default::default()
    }
}

/// What the viewer keeps when a host has named its cards. Those that it named before stay behind them:
/// at another place, a laptop has another dock. The host can name what it likes, so only real addresses
/// count, and only a few.
pub fn remember(known: &[SavedCard], named: &NetworkCards) -> Vec<SavedCard> {
    let named = named.cards.iter().filter_map(|card| {
        Some(SavedCard {
            address: HardwareAddress::from_bytes(&card.address)?.to_string(),
            is_ready: match card.is_ready.enum_value_or_default() {
                BoolOption::Yes => Some(true),
                BoolOption::No => Some(false),
                BoolOption::NotSet => None,
            },
        })
    });
    let mut cards: Vec<SavedCard> = Vec::new();
    for card in named.chain(known.iter().cloned()) {
        let is_new = cards.iter().all(|other| other.address != card.address);
        if is_new && cards.len() < MOST_ADDRESSES {
            cards.push(card);
        }
    }
    cards
}

/// The addresses to wake. Somebody may have edited the file.
pub fn addresses(saved: &[SavedCard]) -> Vec<HardwareAddress> {
    saved
        .iter()
        .filter_map(|card| card.address.parse().ok())
        .collect()
}

/// The cards by which this computer could be woken, those with a cable first.
pub fn cards() -> Vec<Card> {
    let mut cards = system::cards();
    cards.truncate(MOST_ADDRESSES);
    cards
}

/// Sends the packet into all networks of this computer.
pub fn wake_nearby(addresses: &[HardwareAddress]) -> ResultType<()> {
    send(addresses, &nearby())
}

/// The same, and to `saved`, where the computer was reached when it was awake. A router can know the
/// way there, if somebody has set it up.
pub fn wake(addresses: &[HardwareAddress], saved: &[IpAddr]) -> ResultType<()> {
    let mut ways = nearby();
    let anywhere = |address: &IpAddr| match address {
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => std::net::Ipv6Addr::UNSPECIFIED.into(),
    };
    for address in saved {
        ways.push((anywhere(address), *address));
        ways.extend(broadcast_around(*address).map(|to| (anywhere(address), to)));
    }
    send(addresses, &ways)
}

/// From which address of this computer, and to which other one.
type Way = (IpAddr, IpAddr);

fn nearby() -> Vec<Way> {
    let mut ways = Vec::new();
    for (own, broadcast) in system::networks() {
        for to in [broadcast, Ipv4Addr::BROADCAST] {
            ways.push((own.into(), to.into()));
        }
    }
    if ways.is_empty() {
        ways.push((Ipv4Addr::UNSPECIFIED.into(), Ipv4Addr::BROADCAST.into()));
    }
    ways
}

/// The broadcast of a private network that `address` is in. Most of them have 24 bits. The computers
/// in a public network belong to others.
fn broadcast_around(address: IpAddr) -> Option<IpAddr> {
    match address {
        IpAddr::V4(address) if address.is_private() => {
            let [a, b, c, _] = address.octets();
            Some(Ipv4Addr::new(a, b, c, 255).into())
        }
        _ => None,
    }
}

/// Sends every packet three times, because nobody confirms it.
fn send(addresses: &[HardwareAddress], ways: &[Way]) -> ResultType<()> {
    if addresses.is_empty() {
        bail!("the hardware address is not known");
    }
    let mut sockets = Vec::new();
    for (from, to) in ways {
        let socket = UdpSocket::bind((*from, 0)).and_then(|socket| {
            socket.set_broadcast(true)?;
            socket.set_nonblocking(true)?;
            Ok(socket)
        });
        match socket {
            Ok(socket) => sockets.push((socket, SocketAddr::from((*to, PORT)))),
            Err(err) => log::debug!("No packet can be sent from {from}: {err}"),
        }
    }
    let mut sent = 0;
    for round in 0..3 {
        if round > 0 {
            std::thread::sleep(Duration::from_millis(100));
        }
        for address in addresses.iter().take(MOST_ADDRESSES) {
            let packet = address.packet();
            for (socket, to) in &sockets {
                match socket.send_to(&packet, to) {
                    Ok(_) => sent += 1,
                    Err(err) => log::debug!("No packet went to {to}: {err}"),
                }
            }
        }
    }
    if sent == 0 {
        bail!("this computer has no network that takes the packet");
    }
    Ok(())
}

#[cfg(unix)]
mod system {
    use super::*;

    /// This computer's IPv4 addresses, each with the broadcast of its network.
    pub fn networks() -> Vec<(Ipv4Addr, Ipv4Addr)> {
        let wanted = (libc::IFF_UP | libc::IFF_BROADCAST) as libc::c_uint;
        each_interface(|interface| {
            let flags = interface.ifa_flags as libc::c_uint;
            if flags & (wanted | libc::IFF_LOOPBACK as libc::c_uint) != wanted {
                return None;
            }
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let broadcast = interface.ifa_ifu;
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            let broadcast = interface.ifa_dstaddr;
            Some((ipv4(interface.ifa_addr)?, ipv4(broadcast)?))
        })
    }

    fn ipv4(address: *const libc::sockaddr) -> Option<Ipv4Addr> {
        let family = unsafe { address.as_ref() }?.sa_family;
        (i32::from(family) == libc::AF_INET).then(|| {
            let address = unsafe { &*address.cast::<libc::sockaddr_in>() };
            Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr))
        })
    }

    fn each_interface<T>(look: impl Fn(&libc::ifaddrs) -> Option<T>) -> Vec<T> {
        let mut first = std::ptr::null_mut();
        if unsafe { libc::getifaddrs(&mut first) } != 0 {
            log::warn!(
                "The networks are not known: {}",
                std::io::Error::last_os_error()
            );
            return Vec::new();
        }
        let mut found = Vec::new();
        let mut next: *const libc::ifaddrs = first;
        while let Some(interface) = unsafe { next.as_ref() } {
            found.extend(look(interface));
            next = interface.ifa_next;
        }
        unsafe { libc::freeifaddrs(first) };
        found
    }

    #[cfg(target_os = "linux")]
    pub fn cards() -> Vec<Card> {
        super::linux_cards(std::path::Path::new("/sys/class/net"))
    }

    #[cfg(target_os = "macos")]
    pub fn cards() -> Vec<Card> {
        each_interface(|interface| {
            let family = unsafe { interface.ifa_addr.as_ref() }?.sa_family;
            let name = unsafe { std::ffi::CStr::from_ptr(interface.ifa_name) };
            if i32::from(family) != libc::AF_LINK || !name.to_bytes().starts_with(b"en") {
                return None;
            }
            let link = unsafe { &*interface.ifa_addr.cast::<libc::sockaddr_dl>() };
            let start = link.sdl_nlen as usize;
            let bytes: Vec<u8> = link.sdl_data.iter().map(|byte| *byte as u8).collect();
            Some(Card {
                address: HardwareAddress::from_bytes(bytes.get(start..start + 6)?)?,
                is_ready: None,
            })
        })
    }

    /// A phone does not sleep like that.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    pub fn cards() -> Vec<Card> {
        Vec::new()
    }
}

/// The physical cards in `/sys/class/net`, which everybody can read.
#[cfg(any(target_os = "linux", test))]
fn linux_cards(folder: &std::path::Path) -> Vec<Card> {
    let read = |path: std::path::PathBuf| std::fs::read_to_string(path).ok();
    let mut cards: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let card = entry.path();
            let is_ethernet = read(card.join("type"))?.trim() == "1";
            // Bridges, tunnels and the like have no device.
            if !is_ethernet || !card.join("device").exists() {
                return None;
            }
            let ready = read(card.join("device/power/wakeup"));
            Some((
                card.join("wireless").exists() || card.join("phy80211").exists(),
                entry.file_name(),
                Card {
                    address: read(card.join("address"))?.parse().ok()?,
                    is_ready: match ready.as_deref().map(str::trim) {
                        Some("enabled") => Some(true),
                        Some("disabled") => Some(false),
                        _ => None,
                    },
                },
            ))
        })
        .collect();
    cards.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    cards.into_iter().map(|(_, _, card)| card).collect()
}

#[cfg(windows)]
mod system {
    use super::*;
    use std::collections::HashSet;
    use winapi::{
        shared::{
            ifdef::IfOperStatusUp,
            ipifcons::{IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211},
            winerror::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS},
            ws2def::{AF_INET, SOCKADDR_IN},
        },
        um::{
            iphlpapi::GetAdaptersAddresses,
            iptypes::{
                GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
                IP_ADAPTER_ADDRESSES,
            },
        },
    };

    fn each_adapter<T>(mut look: impl FnMut(&IP_ADAPTER_ADDRESSES) -> Vec<T>) -> Vec<T> {
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size = 16 * 1024;
        for _ in 0..4 {
            // Aligned like the structures that Windows writes there.
            let mut memory = vec![0u64; size as usize / 8 + 1];
            let first = memory.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES>();
            let status = unsafe {
                GetAdaptersAddresses(AF_INET as _, flags, std::ptr::null_mut(), first, &mut size)
            };
            if status == ERROR_BUFFER_OVERFLOW {
                continue;
            }
            if status != ERROR_SUCCESS {
                log::warn!("Windows does not name its networks: {status}");
                break;
            }
            let mut found = Vec::new();
            let mut next: *const IP_ADAPTER_ADDRESSES = first;
            while let Some(adapter) = unsafe { next.as_ref() } {
                found.extend(look(adapter));
                next = adapter.Next;
            }
            return found;
        }
        Vec::new()
    }

    pub fn networks() -> Vec<(Ipv4Addr, Ipv4Addr)> {
        each_adapter(|adapter| {
            let mut found = Vec::new();
            let mut next = adapter.FirstUnicastAddress;
            while let Some(unicast) = unsafe { next.as_ref() } {
                next = unicast.Next;
                let address = unicast.Address.lpSockaddr.cast::<SOCKADDR_IN>();
                let Some(address) = (unsafe { address.as_ref() }) else {
                    continue;
                };
                if i32::from(address.sin_family) != AF_INET {
                    continue;
                }
                let own = u32::from_be(unsafe { *address.sin_addr.S_un.S_addr() });
                let hosts = u32::MAX
                    .checked_shr(unicast.OnLinkPrefixLength.into())
                    .unwrap_or(0);
                if adapter.OperStatus == IfOperStatusUp && !Ipv4Addr::from(own).is_loopback() {
                    found.push((own.into(), (own | hosts).into()));
                }
            }
            found
        })
    }

    #[link(name = "powrprof")]
    extern "system" {
        fn DevicePowerEnumDevices(
            index: u32,
            interpretation: u32,
            capabilities: u32,
            name: *mut u16,
            bytes: *mut u32,
        ) -> u8;
    }

    const PRESENT: u32 = 0x2000_0000;
    const MAY_WAKE: u32 = 0x0800_0000;

    /// The names of the devices, as in the device manager.
    fn devices(filter: u32) -> HashSet<Vec<u16>> {
        let mut found = HashSet::new();
        // The list is short. This number only stops one that does not end.
        for index in 0..4096 {
            let mut name = [0u16; 512];
            let mut bytes = std::mem::size_of_val(&name) as u32;
            let filter = PRESENT | filter;
            if unsafe {
                DevicePowerEnumDevices(index, filter, 0, name.as_mut_ptr(), &mut bytes)
            } == 0
            {
                break;
            }
            found.insert(name.iter().copied().take_while(|unit| *unit != 0).collect());
        }
        found
    }

    unsafe fn text(start: *const u16) -> Vec<u16> {
        let mut text = Vec::new();
        while !start.is_null() && text.len() < 512 {
            match *start.add(text.len()) {
                0 => break,
                unit => text.push(unit),
            }
        }
        text
    }

    /// Virtual cards cannot always be told from others here. They do no harm.
    pub fn cards() -> Vec<Card> {
        let known = devices(0);
        let may_wake = devices(MAY_WAKE);
        let mut cards = each_adapter(|adapter| {
            let is_card = [IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211].contains(&adapter.IfType);
            let length = adapter.PhysicalAddressLength as usize;
            let bytes = adapter.PhysicalAddress.get(..length).unwrap_or_default();
            let address = HardwareAddress::from_bytes(bytes).filter(|_| is_card);
            let name = unsafe { text(adapter.Description) };
            let card = address.map(|address| Card {
                address,
                // A card that the list does not know by this name may be there under another one.
                is_ready: known.contains(&name).then(|| may_wake.contains(&name)),
            });
            card.map(|card| (adapter.IfType, adapter.OperStatus != IfOperStatusUp, card))
                .into_iter()
                .collect()
        });
        cards.sort_by_key(|(kind, is_down, _)| (*is_down, *kind));
        cards.into_iter().map(|(_, _, card)| card).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADDRESS: &str = "02:1a:2b:3c:4d:5e";

    #[test]
    fn an_address_belongs_to_one_card() {
        let address: HardwareAddress = ADDRESS.parse().unwrap();
        assert_eq!(address.to_string(), ADDRESS);
        assert_eq!(HardwareAddress::from_bytes(address.bytes()), Some(address));
        for wrong in [
            "",
            "00:00:00:00:00:00",
            "ff:ff:ff:ff:ff:ff",
            "01:1a:2b:3c:4d:5e",
            "02:1a:2b:3c:4d",
            "02:1a:2b:3c:4d:5e:6f",
            "02:1a:2b:3c:4d:zz",
        ] {
            assert!(wrong.parse::<HardwareAddress>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_host_names_its_cards_and_the_viewer_keeps_a_few() {
        let card = |last, is_ready| Card {
            address: HardwareAddress([2, 0, 0, 0, 0, last]),
            is_ready,
        };
        let saved = |last: u8, is_ready| SavedCard {
            address: format!("02:00:00:00:00:{last:02x}"),
            is_ready,
        };
        let named = to_message(&[card(1, Some(true)), card(2, None)]);
        let known = remember(&[], &named);
        assert_eq!(known, [saved(1, Some(true)), saved(2, None)]);
        // At another dock, and Wi-Fi has been set up meanwhile.
        let known = remember(&known, &to_message(&[card(3, None), card(2, Some(false))]));
        assert_eq!(
            known,
            [saved(3, None), saved(2, Some(false)), saved(1, Some(true))]
        );
        // Nobody can make it forget the cards by naming none, nor fill the file.
        let mut hostile = NetworkCards::default();
        assert_eq!(remember(&known, &hostile), known);
        for bytes in [&[][..], &[0xff; 6], &[0; 6], &[2; 5], &[2; 4096]] {
            hostile.cards.push(NetworkCard {
                address: bytes.to_vec().into(),
                ..Default::default()
            });
        }
        assert_eq!(remember(&known, &hostile), known);
        let many: Vec<_> = (0..200).map(|last| card(last, None)).collect();
        assert_eq!(remember(&known, &to_message(&many)).len(), MOST_ADDRESSES);
        assert_eq!(
            addresses(&known),
            [3, 2, 1].map(|last| card(last, None).address)
        );
        assert!(addresses(&[SavedCard::default()]).is_empty());
    }

    #[test]
    fn the_packet_names_the_card_sixteen_times() {
        let address: HardwareAddress = ADDRESS.parse().unwrap();
        let packet = address.packet();
        assert_eq!((packet.len(), &packet[..6]), (102, &[0xff; 6][..]));
        assert!(packet[6..].chunks(6).all(|part| part == address.bytes()));
    }

    #[test]
    fn a_broadcast_goes_to_private_networks_only() {
        let around = |address: &str| broadcast_around(address.parse().unwrap());
        assert_eq!(around("192.168.7.20"), Some([192, 168, 7, 255].into()));
        assert_eq!(around("10.1.2.3"), Some([10, 1, 2, 255].into()));
        for other in ["198.51.100.7", "127.0.0.1", "2001:db8::1", "fd00::1"] {
            assert_eq!(around(other), None, "{other}");
        }
    }

    #[test]
    fn it_is_sent_three_times_for_each_card_and_nothing_listens() {
        let card = |last| HardwareAddress([2, 0, 0, 0, 0, last]);
        assert!(send(&[], &nearby()).is_err());
        // Nobody can bind port 9 without rights, so this only shows that sending works.
        let own = IpAddr::from(Ipv4Addr::LOCALHOST);
        send(&[card(1), card(2)], &[(own, own)]).unwrap();
        // One way that does not work spoils nothing.
        let nowhere = IpAddr::from([192, 0, 2, 1]);
        send(&[card(1)], &[(nowhere, own), (own, own)]).unwrap();
        assert!(send(&[card(1)], &[(nowhere, own)]).is_err());
    }

    #[test]
    fn the_cards_with_a_cable_come_first_and_virtual_ones_do_not_count() {
        let folder = std::env::temp_dir().join(format!("rustdesk-cards-{}", uuid::Uuid::new_v4()));
        let add = |name: &str, files: &[(&str, &str)]| {
            for (file, text) in files {
                let file = folder.join(name).join(file);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, text).unwrap();
            }
        };
        let address = |last: u8| format!("02:00:00:00:00:{last:02x}\n");
        add(
            "wlan0",
            &[
                ("type", "1\n"),
                ("address", &address(1)),
                ("device/power/wakeup", "disabled\n"),
                ("phy80211/name", ""),
            ],
        );
        add(
            "enp3s0",
            &[
                ("type", "1\n"),
                ("address", &address(2)),
                ("device/power/wakeup", "enabled\n"),
            ],
        );
        add(
            "enx00",
            &[
                ("type", "1\n"),
                ("address", &address(3)),
                ("device/modalias", ""),
            ],
        );
        add("docker0", &[("type", "1\n"), ("address", &address(4))]);
        add(
            "lo",
            &[
                ("type", "772\n"),
                ("address", "00:00:00:00:00:00\n"),
                ("device/x", ""),
            ],
        );
        let found = linux_cards(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        let expected = [(2, Some(true)), (3, None), (1, Some(false))];
        let expected = expected.map(|(last, is_ready)| Card {
            address: HardwareAddress([2, 0, 0, 0, 0, last]),
            is_ready,
        });
        assert_eq!(found, expected);
    }
}
