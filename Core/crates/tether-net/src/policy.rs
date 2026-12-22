//! Who may use a proxy and where it may connect.
//!
//! A listener bound to every interface is an open proxy while it runs, so it only serves
//! clients on this Mac or the local network, and those on the network may not use it to reach
//! services that listen only on this Mac's loopback interface. Neither may an emulator that is
//! itself kept from that interface.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::model::Bind;

/// True for a client address the proxy serves: loopback, private (RFC 1918), link-local and
/// unique-local addresses.
pub fn is_allowed_client(addr: IpAddr) -> bool {
    match addr.to_canonical() {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_loopback() || is_unique_local(v6) || is_unicast_link_local(v6),
    }
}

/// True when the proxy may connect to this Mac's loopback for `client`: a program on this Mac,
/// unless the listener is there for a guest.
pub fn reaches_loopback(bind: Bind, client: IpAddr) -> bool {
    bind != Bind::Guest && client.to_canonical().is_loopback()
}

/// True for an address that leads to this Mac's loopback (unspecified means this Mac as well).
pub fn is_loopback(target: IpAddr) -> bool {
    let target = target.to_canonical();
    target.is_loopback() || target.is_unspecified() || is_this_host_v4(target)
}

/// 0.0.0.0/8 reaches this host on macOS as well.
fn is_this_host_v4(addr: IpAddr) -> bool {
    matches!(addr, IpAddr::V4(v4) if v4.octets()[0] == 0 && v4 != Ipv4Addr::BROADCAST)
}

fn is_unique_local(addr: Ipv6Addr) -> bool {
    (addr.segments()[0] & 0xfe00) == 0xfc00
}

fn is_unicast_link_local(addr: Ipv6Addr) -> bool {
    (addr.segments()[0] & 0xffc0) == 0xfe80
}

/// True when `host` is one of `suffixes` or a subdomain of one.
pub(crate) fn matches_suffix(host: &str, suffixes: &[String]) -> bool {
    let host = host.trim_end_matches('.').as_bytes();
    suffixes.iter().any(|suffix| {
        let suffix = suffix
            .trim_start_matches('.')
            .trim_end_matches('.')
            .as_bytes();
        !suffix.is_empty()
            && (host.eq_ignore_ascii_case(suffix)
                || (host.len() > suffix.len()
                    && host[host.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
                    && host[host.len() - suffix.len() - 1] == b'.'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn clients_on_this_mac_and_the_local_network_are_served() {
        for allowed in [
            "127.0.0.1",
            "127.4.5.6",
            "10.1.2.3",
            "172.16.0.9",
            "172.31.255.1",
            "192.168.1.20",
            "169.254.10.10",
            "::1",
            "fe80::1",
            "fd12:3456::1",
            "fc00::5",
            "::ffff:192.168.1.20",
            "::ffff:127.0.0.1",
        ] {
            assert!(is_allowed_client(ip(allowed)), "{allowed}");
        }
        for refused in [
            "8.8.8.8",
            "172.32.0.1",
            "100.64.0.1",
            "1.1.1.1",
            "2001:4860::8888",
            "::ffff:8.8.8.8",
            "0.0.0.0",
            "::",
        ] {
            assert!(!is_allowed_client(ip(refused)), "{refused}");
        }
    }

    #[test]
    fn only_programs_on_this_mac_reach_its_loopback() {
        for client in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            assert!(reaches_loopback(Bind::Loopback, ip(client)), "{client}");
            assert!(reaches_loopback(Bind::Lan, ip(client)), "{client}");
            assert!(!reaches_loopback(Bind::Guest, ip(client)), "{client}");
        }
        assert!(!reaches_loopback(Bind::Lan, ip("192.168.1.20")));
        for loopback in [
            "127.0.0.1",
            "127.0.0.2",
            "::1",
            "0.0.0.0",
            "0.1.2.3",
            "::",
            "::ffff:127.0.0.1",
        ] {
            assert!(is_loopback(ip(loopback)), "{loopback}");
        }
        for other in ["93.184.216.34", "192.168.1.1", "10.0.0.5", "2606:2800::1"] {
            assert!(!is_loopback(ip(other)), "{other}");
        }
    }

    #[test]
    fn suffixes_match_whole_labels() {
        let suffixes = vec!["apple.com".to_owned(), ".icloud.com".to_owned()];
        assert!(matches_suffix("apple.com", &suffixes));
        assert!(matches_suffix("gs.apple.com", &suffixes));
        assert!(matches_suffix("GS.Apple.COM.", &suffixes));
        assert!(matches_suffix("p1-contacts.icloud.com", &suffixes));
        assert!(!matches_suffix("notapple.com", &suffixes));
        assert!(!matches_suffix("apple.com.evil.net", &suffixes));
        assert!(!matches_suffix("com", &suffixes));
    }
}
