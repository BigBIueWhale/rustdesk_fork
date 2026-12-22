//! The address of a computer as people write it: IPv4, IPv6 or a host name, each with or without a
//! port. `isDirectAddress` in Dart accepts the same, and both are tested with the same examples.

use crate::config::DIRECT_PORT;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// A name of 253 bytes with its final dot and the longest port.
const MAX_BYTES: usize = 260;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectAddress {
    /// Without brackets. The zone of an IPv6 address belongs to it, `fe80::1%eth0` for example.
    pub host: String,
    pub port: Option<u16>,
}

impl DirectAddress {
    pub fn parse(address: &str) -> Option<Self> {
        if address.len() > MAX_BYTES {
            return None;
        }
        let (host, port, is_ipv6) = if let Some(rest) = address.strip_prefix('[') {
            let (host, rest) = rest.split_once(']')?;
            let port = match rest {
                "" => None,
                rest => Some(rest.strip_prefix(':')?),
            };
            (host, port, true)
        } else if address.matches(':').count() > 1 {
            (address, None, true)
        } else {
            match address.split_once(':') {
                Some((host, port)) => (host, Some(port), false),
                None => (address, None, false),
            }
        };
        let is_valid = if is_ipv6 {
            is_ipv6_with_or_without_zone(host)
        } else {
            host.parse::<Ipv4Addr>().is_ok() || is_host_name(host)
        };
        if !is_valid {
            return None;
        }
        Some(Self {
            host: host.to_owned(),
            port: match port {
                Some(port) => Some(parse_port(port)?),
                None => None,
            },
        })
    }
}

pub fn is_direct_address(address: &str) -> bool {
    DirectAddress::parse(address).is_some()
}

/// The one way to write `address`, under which its computer is saved: without the usual port, IPv6 in
/// its shortest form, and names in small letters.
pub fn canonical(address: &str) -> Option<String> {
    let DirectAddress { host, port } = DirectAddress::parse(address)?;
    let (numbers, zone) = match host.split_once('%') {
        Some((numbers, zone)) => (numbers, Some(zone)),
        None => (host.as_str(), None),
    };
    let host = match (numbers.parse::<IpAddr>(), zone) {
        (Ok(numbers), None) => numbers.to_canonical().to_string(),
        (Ok(numbers), Some(zone)) => format!("{numbers}%{zone}"),
        (Err(_), _) => host.to_ascii_lowercase(),
    };
    Some(match port.filter(|port| i32::from(*port) != DIRECT_PORT) {
        Some(port) if host.contains(':') => format!("[{host}]:{port}"),
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}

pub fn parse_port(port: &str) -> Option<u16> {
    let is_number = (1..=5).contains(&port.len()) && port.bytes().all(|byte| byte.is_ascii_digit());
    port.parse().ok().filter(|port| is_number && *port != 0)
}

fn is_ipv6_with_or_without_zone(host: &str) -> bool {
    let (address, zone) = match host.split_once('%') {
        Some((address, zone)) => (address, Some(zone)),
        None => (host, None),
    };
    // A zone is a number, or the name of a network interface.
    let is_zone = |zone: &str| {
        (1..=15).contains(&zone.len())
            && zone
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-._".contains(&byte))
    };
    address.parse::<Ipv6Addr>().is_ok() && zone.map_or(true, is_zone)
}

fn is_host_name(host: &str) -> bool {
    let name = host.strip_suffix('.').unwrap_or(host);
    let is_label = |label: &str| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    };
    let last = name.rsplit('.').next().unwrap_or_default();
    // The system would read a name like `127.1` or `0x7f000001` as an IPv4 address.
    let is_number = |label: &str| {
        let digits = label.strip_prefix("0x").or(label.strip_prefix("0X"));
        digits.map_or(!label.bytes().any(|byte| byte.is_ascii_alphabetic()), |digits| {
            digits.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    };
    name.len() <= 253 && name.split('.').all(is_label) && !is_number(last)
}

/// In a link, a `%` begins the code of another character, so the one before a zone is `%25`.
pub fn to_link(address: &str) -> String {
    address.replace('%', "%25")
}

/// A file name for the address. Windows allows no colon there.
pub fn to_file_name(address: &str) -> String {
    to_link(address).replace(':', "%3A")
}

/// The address in a link or in a file name. Browsers write some of its characters as codes.
pub fn from_link(address: &str) -> Option<String> {
    let mut parts = address.split('%');
    let mut decoded = parts.next()?.to_owned();
    for part in parts {
        decoded.push(match part.get(..2)?.to_ascii_uppercase().as_str() {
            "25" => '%',
            "3A" => ':',
            "5B" => '[',
            "5D" => ']',
            _ => return None,
        });
        decoded.push_str(&part[2..]);
    }
    is_direct_address(&decoded).then_some(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_what_the_window_accepts() {
        let examples: serde_json::Value = serde_json::from_str(include_str!(
            "../../../flutter/test/fixtures/direct_address.json"
        ))
        .unwrap();
        for (group, accepted) in [("accepted", true), ("rejected", false)] {
            for address in examples[group].as_array().unwrap() {
                let address = address.as_str().unwrap();
                assert_eq!(is_direct_address(address), accepted, "{address:?}");
            }
        }
    }

    #[test]
    fn a_name_has_a_longest_form() {
        let label = "a".repeat(63);
        let name = format!("{label}.{label}.{label}.{}", "a".repeat(61));
        assert_eq!(name.len(), 253);
        assert!(is_direct_address(&format!("{name}:65535")));
        assert!(is_direct_address(&format!("{name}.:65535")));
        assert!(!is_direct_address(&format!("{name}a:65535")));
        assert!(!is_direct_address(&format!("{}.example:1", "a".repeat(64))));
    }

    #[test]
    fn takes_the_port_from_the_host() {
        for (address, host, port) in [
            ("192.0.2.1", "192.0.2.1", None),
            ("192.0.2.1:5", "192.0.2.1", Some(5)),
            ("office", "office", None),
            ("office.example.:5", "office.example.", Some(5)),
            // Without brackets, the last group is a part of the address.
            ("2001:db8::1:5", "2001:db8::1:5", None),
            ("[2001:db8::1]:5", "2001:db8::1", Some(5)),
            ("[2001:db8::1]", "2001:db8::1", None),
            ("fe80::1%eth0", "fe80::1%eth0", None),
            ("[fe80::1%12]:5", "fe80::1%12", Some(5)),
        ] {
            let host = host.to_owned();
            assert_eq!(DirectAddress::parse(address), Some(DirectAddress { host, port }));
        }
    }

    #[test]
    fn a_computer_has_one_name() {
        for (written, name) in [
            ("2001:DB8:0:0::1", "2001:db8::1"),
            ("[2001:db8::1]:21118", "2001:db8::1"),
            ("[2001:db8::1]:0443", "[2001:db8::1]:443"),
            ("192.0.2.1:21118", "192.0.2.1"),
            ("::ffff:192.0.2.1", "192.0.2.1"),
            ("[::ffff:192.0.2.1]:443", "192.0.2.1:443"),
            ("FE80::0:1%Eth0", "fe80::1%Eth0"),
            ("[fe80::1%eth0]:443", "[fe80::1%eth0]:443"),
            ("Office.Example:21118", "office.example"),
            ("office:443", "office:443"),
        ] {
            assert_eq!(canonical(written).as_deref(), Some(name));
            assert_eq!(canonical(name).as_deref(), Some(name));
        }
        assert_eq!(canonical("127.1"), None);
    }

    #[test]
    fn a_link_carries_every_address() {
        for address in ["192.0.2.1:5", "office", "[2001:db8::1]:5", "[fe80::1%eth0]:5", "fe80::1%eth0"] {
            assert_eq!(from_link(&to_link(address)).as_deref(), Some(address));
            let file_name = to_file_name(address);
            assert!(!file_name.contains(':'));
            assert_eq!(from_link(&file_name).as_deref(), Some(address));
        }
        assert_eq!(from_link("%5Bfe80%3a%3A1%25eth0%5d:5").as_deref(), Some("[fe80::1%eth0]:5"));
        for link in ["fe80::1%eth0", "127.0.0.1%2Fr", "office%", "office%2", "%é", "", "[::1"] {
            assert_eq!(from_link(link), None, "{link:?}");
        }
    }
}
