//! Which peers count as "on the local network". The host only talks to these.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// True for loopback, private (RFC 1918), link-local, and IPv6 unique-local addresses.
/// Accepts `fe80::1%en0`, `[::1]` and IPv4-mapped IPv6 addresses.
pub fn is_local_network_address(address: &str) -> bool {
    let trimmed = address.trim().trim_start_matches('[').trim_end_matches(']');
    let without_scope = trimmed.split('%').next().unwrap_or(trimmed);
    match without_scope.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => is_local_v4(v4),
        Ok(IpAddr::V6(v6)) => is_local_v6(v6),
        Err(_) => false,
    }
}

fn is_local_v4(address: Ipv4Addr) -> bool {
    address.is_loopback() || address.is_private() || address.is_link_local()
}

fn is_local_v6(address: Ipv6Addr) -> bool {
    if let Some(v4) = address.to_ipv4_mapped() {
        return is_local_v4(v4);
    }
    let first = address.segments()[0];
    address.is_loopback()
        || (first & 0xffc0) == 0xfe80 // link-local fe80::/10
        || (first & 0xfe00) == 0xfc00 // unique local fc00::/7
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_addresses() {
        for address in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.9",
            "192.168.1.20",
            "169.254.3.4",
            "::1",
            "[::1]",
            "fe80::1%en0",
            "fd12:3456::1",
            "::ffff:192.168.1.2",
        ] {
            assert!(is_local_network_address(address), "{address}");
        }
    }

    #[test]
    fn public_addresses() {
        for address in [
            "8.8.8.8",
            "172.32.0.1",
            "100.64.0.1",
            "2001:4860::8888",
            "::ffff:8.8.8.8",
            "example.com",
            "",
        ] {
            assert!(!is_local_network_address(address), "{address}");
        }
    }
}
