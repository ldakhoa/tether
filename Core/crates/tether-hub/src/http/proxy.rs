use std::collections::HashSet;
use std::net::IpAddr;

use http::header::{self, HeaderMap, HeaderName};

use super::header_text;
use crate::accounts::Client;
use crate::origin::{OriginPolicy, authority, is_loopback_name};

const FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");
const FORWARDED_HOST: HeaderName = HeaderName::from_static("x-forwarded-host");
const MAX_CHAIN_BYTES: usize = 1024;
const MAX_CHAIN_ADDRESSES: usize = 16;

pub(super) struct Peer<'a> {
    address: IpAddr,
    proxies: Option<&'a HashSet<IpAddr>>,
}

impl<'a> Peer<'a> {
    pub(super) fn new(address: IpAddr, trusted: &'a HashSet<IpAddr>) -> Self {
        Self {
            address,
            proxies: trusted.contains(&address).then_some(trusted),
        }
    }

    pub(super) fn direct_loopback(&self) -> bool {
        self.proxies.is_none() && self.address.is_loopback()
    }

    pub(super) fn address(&self) -> IpAddr {
        self.address
    }

    pub(super) fn client_ip(&self, headers: &HeaderMap) -> IpAddr {
        self.forwarded_client(headers).unwrap_or(self.address)
    }

    /// Who sent a request, for the limits the hub keeps per address. A trusted proxy that sends
    /// no `X-Forwarded-For` at all leaves the client unknown, rather than putting everyone behind
    /// it under one address's limits. A chain that is there but cannot be read still counts as
    /// the proxy's own address, so a client cannot escape its limits by sending a bad one.
    pub(super) fn client(&self, headers: &HeaderMap) -> Client {
        if self.proxies.is_some() && !headers.contains_key(&FORWARDED_FOR) {
            return Client::Unknown;
        }
        Client::from(self.client_ip(headers))
    }

    pub(super) fn video_link(&self, headers: &HeaderMap, https: bool) -> &'static str {
        let client = if self.proxies.is_some() {
            let Some(client) = self.forwarded_client(headers) else {
                return "external";
            };
            client
        } else {
            self.address
        };
        let client = client.to_canonical();
        if client.is_loopback() {
            return "local";
        }
        let lan = match client {
            IpAddr::V4(ip) => ip.is_private() || ip.is_link_local(),
            IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local(),
        };
        match (lan, https) {
            (false, _) => "external",
            (true, false) => "lan",
            (true, true) => "local",
        }
    }

    fn forwarded_client(&self, headers: &HeaderMap) -> Option<IpAddr> {
        let proxies = self.proxies?;
        let chain = header_text(headers, &FORWARDED_FOR)?;
        if chain.len() > MAX_CHAIN_BYTES {
            return None;
        }
        let mut client = None;
        for (index, entry) in chain.rsplit(',').enumerate() {
            if index >= MAX_CHAIN_ADDRESSES {
                return None;
            }
            let address = entry.trim_matches([' ', '\t']).parse::<IpAddr>().ok()?;
            if client.is_none() && !proxies.contains(&address) {
                client = Some(address);
            }
        }
        client
    }

    pub(super) fn validate_host(&self, policy: &OriginPolicy, headers: &mut HeaderMap) -> bool {
        let Some(host) = header_text(headers, &header::HOST) else {
            return false;
        };
        let Some(public) = policy.public().filter(|public| {
            self.proxies.is_some() && public.secure && !is_loopback_name(&public.host)
        }) else {
            return policy.host_allowed(host);
        };
        let effective = if headers.contains_key(&FORWARDED_HOST) {
            if authority(host).is_none() {
                return false;
            }
            header_text(headers, &FORWARDED_HOST)
        } else {
            Some(host)
        };
        let Some((name, port)) = effective.and_then(authority) else {
            return false;
        };
        if name != public.host || port.unwrap_or(443) != public.port {
            return false;
        }
        if let Some(forwarded) = headers.get(&FORWARDED_HOST).cloned() {
            headers.insert(header::HOST, forwarded);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::origin::Origin;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn video_distinguishes_cleartext_lan_from_secure_or_external_connections() {
        let proxies = HashSet::new();
        let mut headers = HeaderMap::new();
        headers.insert(FORWARDED_FOR, "127.0.0.1".parse().unwrap());
        for address in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            assert_eq!(
                Peer::new(ip(address), &proxies).video_link(&headers, false),
                "local"
            );
        }
        for address in [
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.2.1",
            "169.254.5.1",
            "fc01::1",
            "fdff::1",
            "fe80::1",
            "::ffff:10.1.2.3",
        ] {
            let peer = Peer::new(ip(address), &proxies);
            assert_eq!(peer.video_link(&headers, false), "lan", "{address}");
            assert_eq!(peer.video_link(&headers, true), "local", "{address}");
        }
        for address in [
            "172.15.1.1",
            "172.32.1.1",
            "100.64.1.2",
            "192.0.2.3",
            "2001:db8::1",
            "::ffff:192.0.2.3",
        ] {
            let peer = Peer::new(ip(address), &proxies);
            assert_eq!(peer.video_link(&headers, false), "external", "{address}");
            assert_eq!(peer.video_link(&headers, true), "external", "{address}");
        }
    }

    #[test]
    fn video_behind_trusted_proxies_falls_back_to_external() {
        let proxies = HashSet::from([ip("127.0.0.1"), ip("10.0.0.1")]);
        let peer = Peer::new(ip("127.0.0.1"), &proxies);
        let mut headers = HeaderMap::new();
        assert_eq!(peer.video_link(&headers, true), "external");
        for value in ["bad", "10.0.0.1", "192.168.1.1, 192.0.2.2, 10.0.0.1"] {
            headers.insert(FORWARDED_FOR, value.parse().unwrap());
            assert_eq!(peer.video_link(&headers, true), "external");
        }
        headers.insert(FORWARDED_FOR, "192.168.1.1, 10.0.0.1".parse().unwrap());
        assert_eq!(peer.video_link(&headers, false), "lan");
        assert_eq!(peer.video_link(&headers, true), "local");
    }

    #[test]
    fn only_the_exact_peer_can_report_a_client() {
        let proxies = HashSet::from([ip("192.0.2.4"), ip("2001:db8::1")]);
        let mut headers = HeaderMap::new();
        headers.insert(
            FORWARDED_FOR,
            "127.0.0.1, 2001:db8::2, 192.0.2.4, 2001:db8::1"
                .parse()
                .unwrap(),
        );
        for peer in [ip("192.0.2.5"), ip("::ffff:192.0.2.4"), ip("127.0.0.1")] {
            assert_eq!(Peer::new(peer, &proxies).client_ip(&headers), peer);
        }
        for peer in &proxies {
            assert_eq!(
                Peer::new(*peer, &proxies).client_ip(&headers),
                ip("2001:db8::2")
            );
        }
    }

    #[test]
    fn ambiguous_malformed_or_oversized_chains_use_the_peer() {
        let address = ip("192.0.2.4");
        let proxies = HashSet::from([address, ip("2001:db8::1")]);
        let peer = Peer::new(address, &proxies);
        let mut headers = HeaderMap::new();
        headers.insert("forwarded", "for=127.0.0.1".parse().unwrap());
        headers.insert("x-real-ip", "192.0.2.10".parse().unwrap());
        assert_eq!(peer.client_ip(&headers), address);
        for invalid in [
            "",
            "192.0.2.10,",
            "192.0.2.10:3456",
            "[2001:db8::2]",
            "192.0.2.10, unknown",
            "unknown, 192.0.2.10",
            "2001:db8::1, 192.0.2.4",
            &format!("{}192.0.2.10", "192.0.2.4,".repeat(MAX_CHAIN_ADDRESSES)),
            &format!("192.0.2.10,{}192.0.2.4", " ".repeat(MAX_CHAIN_BYTES)),
        ] {
            headers.insert(FORWARDED_FOR, invalid.parse().unwrap());
            assert_eq!(peer.client_ip(&headers), address, "{invalid}");
        }
        headers.insert(FORWARDED_FOR, "192.0.2.10".parse().unwrap());
        headers.append(FORWARDED_FOR, "192.0.2.11".parse().unwrap());
        assert_eq!(peer.client_ip(&headers), address);
    }

    #[test]
    fn a_trusted_proxy_without_a_chain_leaves_the_client_unknown() {
        let proxy = ip("192.0.2.4");
        let proxies = HashSet::from([proxy]);
        let mut headers = HeaderMap::new();
        assert_eq!(Peer::new(proxy, &proxies).client(&headers), Client::Unknown);
        let direct = ip("2001:db8::7");
        assert_eq!(
            Peer::new(direct, &proxies).client(&headers),
            Client::from(ip("2001:db8::1"))
        );
        // A chain that is there but cannot be read is the proxy's, as for every other use.
        headers.insert(FORWARDED_FOR, "unknown".parse().unwrap());
        assert_eq!(
            Peer::new(proxy, &proxies).client(&headers),
            Client::from(proxy)
        );
        headers.insert(FORWARDED_FOR, "2001:db8::2".parse().unwrap());
        assert_eq!(
            Peer::new(proxy, &proxies).client(&headers),
            Client::from(ip("2001:db8::ffff"))
        );
    }

    #[test]
    fn rewriting_requires_one_valid_host_and_a_trusted_peer() {
        let policy = OriginPolicy::new(Origin::parse("https://fleet.example.com"));
        let proxies = HashSet::from([ip("192.0.2.4")]);
        let peer = Peer::new(ip("192.0.2.4"), &proxies);
        let mut headers = HeaderMap::new();
        headers.insert(FORWARDED_HOST, "fleet.example.com:443".parse().unwrap());
        assert!(!peer.validate_host(&policy, &mut headers));
        headers.insert(header::HOST, "bad/host".parse().unwrap());
        assert!(!peer.validate_host(&policy, &mut headers));
        headers.insert(header::HOST, "hub:48640".parse().unwrap());
        assert!(!Peer::new(ip("192.0.2.5"), &proxies).validate_host(&policy, &mut headers));
        assert!(!peer.validate_host(&OriginPolicy::new(None), &mut headers));
        headers.append(header::HOST, "hub:48640".parse().unwrap());
        assert!(!peer.validate_host(&policy, &mut headers));
        headers.insert(header::HOST, "hub:48640".parse().unwrap());
        assert!(peer.validate_host(&policy, &mut headers));
        assert_eq!(headers[header::HOST], "fleet.example.com:443");
    }
}
