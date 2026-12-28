use std::collections::HashSet;
use std::fmt;
use std::net::IpAddr;

use http::header::{self, HeaderMap, HeaderName};

use super::header_text;
use crate::accounts::Client;
use crate::origin::{Origin, OriginPolicy, authority, is_loopback_name};

const FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");
const FORWARDED_HOST: HeaderName = HeaderName::from_static("x-forwarded-host");
/// The most `X-Forwarded-For` entries the hub reads, from the right: the client's and those of the
/// trusted proxies after it.
const MAX_CHAIN_ADDRESSES: usize = 16;

/// Who sent a request, as log lines name them: the client, also behind a trusted proxy, and not
/// the hub's own machine for what came through its tunnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Sender {
    /// None when a proxy in front of the hub did not say whose the request is.
    client: Option<IpAddr>,
    /// The trusted proxy that passed the request on, or the tunnel's end.
    address: IpAddr,
    tunnel: bool,
}

impl fmt::Display for Sender {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.client, self.tunnel) {
            (Some(client), false) => write!(formatter, "{client}"),
            (Some(client), true) => write!(formatter, "{client} through the tunnel"),
            (None, true) => write!(formatter, "an unknown client through the tunnel"),
            (None, false) => write!(
                formatter,
                "an unknown client behind the trusted proxy {}",
                self.address
            ),
        }
    }
}

pub(super) struct Peer<'a> {
    address: IpAddr,
    proxies: Option<&'a HashSet<IpAddr>>,
    /// The hub's SSH tunnel: a proxy on another machine whose clients are never on this network.
    tunnel: bool,
    /// The request came to the HTTP listener from an address `--trusted-proxies` does not name.
    unlisted: bool,
}

impl<'a> Peer<'a> {
    pub(super) fn direct(address: IpAddr) -> Self {
        Self {
            address,
            proxies: None,
            tunnel: false,
            unlisted: false,
        }
    }

    /// A request through the hub's SSH tunnel. The HTTPS proxy on the tunnel's server is trusted
    /// like one on loopback: it names the client in `X-Forwarded-For` (after the proxies in
    /// `trusted`, if a chain has more), and the client is unknown when it does not.
    pub(super) fn tunnel(trusted: &'a HashSet<IpAddr>) -> Self {
        Self {
            address: IpAddr::from([127, 0, 0, 1]),
            proxies: Some(trusted),
            tunnel: true,
            unlisted: false,
        }
    }

    pub(super) fn new(address: IpAddr, trusted: &'a HashSet<IpAddr>) -> Self {
        let listed = trusted.contains(&address);
        Self {
            address,
            proxies: listed.then_some(trusted),
            tunnel: false,
            unlisted: !listed,
        }
    }

    /// Whether `--trusted-proxies` could name this peer and does not. When such a peer sends the
    /// headers a proxy adds, it is probably a reverse proxy nobody listed: the hub then takes
    /// the proxy's address for the client's, for everyone behind it together. A peer of the
    /// hub's own HTTPS listener is never a listed proxy, so this is false for it.
    pub(super) fn unlisted(&self) -> bool {
        self.unlisted
    }

    pub(super) fn direct_loopback(&self) -> bool {
        self.proxies.is_none() && self.address.is_loopback()
    }

    pub(super) fn address(&self) -> IpAddr {
        self.address
    }

    pub(super) fn through_tunnel(&self) -> bool {
        self.tunnel
    }

    /// Who sent the request with `headers`, for log lines.
    pub(super) fn sender(&self, headers: &HeaderMap) -> Sender {
        Sender {
            client: match self.proxies {
                Some(_) => self.forwarded_client(headers),
                None => Some(self.address),
            },
            address: self.address,
            tunnel: self.tunnel,
        }
    }

    pub(super) fn client_ip(&self, headers: &HeaderMap) -> IpAddr {
        self.forwarded_client(headers).unwrap_or(self.address)
    }

    /// Who sent a request, for the limits the hub keeps per address. A trusted proxy that sends
    /// no `X-Forwarded-For` at all leaves the client unknown, rather than putting everyone behind
    /// it under one address's limits. A chain whose trusted part cannot be read counts as the
    /// proxy's own address; what a client sends itself is never read (see `forwarded_client`).
    pub(super) fn client(&self, headers: &HeaderMap) -> Client {
        if self.proxies.is_some() && !headers.contains_key(&FORWARDED_FOR) {
            return Client::Unknown;
        }
        Client::from(self.client_ip(headers))
    }

    pub(super) fn video_link(&self, headers: &HeaderMap, https: bool) -> &'static str {
        if self.tunnel {
            return "external";
        }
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

    /// The client a trusted proxy reports: the first address in `X-Forwarded-For`, from the
    /// right, that is not a trusted proxy. Each proxy adds the address it was connected from at
    /// the right end, so that address and those to its right were written by proxies the hub
    /// trusts. Whatever is further left came from the client, and is never read: a client cannot
    /// change the address it counts as by sending a field of its own, however malformed or long.
    /// Several fields are one list, in order. An entry the trusted proxies wrote that is not a
    /// bare IP, or more than [`MAX_CHAIN_ADDRESSES`] entries before the client, or a chain of
    /// trusted proxies only, reports no client.
    fn forwarded_client(&self, headers: &HeaderMap) -> Option<IpAddr> {
        let proxies = self.proxies?;
        let entries = headers
            .get_all(&FORWARDED_FOR)
            .iter()
            .rev()
            .flat_map(|field| field.as_bytes().rsplit(|byte| *byte == b','));
        for entry in entries.take(MAX_CHAIN_ADDRESSES) {
            let entry = std::str::from_utf8(entry).ok()?;
            let address = entry.trim_matches([' ', '\t']).parse::<IpAddr>().ok()?;
            if !proxies.contains(&address) {
                return Some(address);
            }
        }
        None
    }

    /// The public origin whose host is the only one this peer may ask for: a trusted proxy in
    /// front of a hub that people open over HTTPS. Any other peer may also ask for a loopback
    /// name.
    pub(super) fn only_host<'p>(&self, policy: &'p OriginPolicy) -> Option<&'p Origin> {
        policy.public().filter(|public| {
            self.proxies.is_some() && public.secure && !is_loopback_name(&public.host)
        })
    }

    /// Checks the request's host (see `crate::origin`), and with a trusted proxy in front of a
    /// public hub takes `X-Forwarded-Host` as the host. On refusal, the header whose value did not
    /// match: `X-Forwarded-Host` when a trusted proxy sent one, `Host` otherwise.
    pub(super) fn validate_host(
        &self,
        policy: &OriginPolicy,
        headers: &mut HeaderMap,
    ) -> Result<(), HeaderName> {
        let Some(host) = header_text(headers, &header::HOST) else {
            return Err(header::HOST);
        };
        let Some(public) = self.only_host(policy) else {
            return if policy.host_allowed(host) {
                Ok(())
            } else {
                Err(header::HOST)
            };
        };
        let (effective, compared) = if headers.contains_key(&FORWARDED_HOST) {
            if authority(host).is_none() {
                return Err(header::HOST);
            }
            (header_text(headers, &FORWARDED_HOST), FORWARDED_HOST)
        } else {
            (Some(host), header::HOST)
        };
        let Some((name, port)) = effective.and_then(authority) else {
            return Err(compared);
        };
        if name != public.host || port.unwrap_or(443) != public.port {
            return Err(compared);
        }
        if let Some(forwarded) = headers.get(&FORWARDED_HOST).cloned() {
            headers.insert(header::HOST, forwarded);
        }
        Ok(())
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

    /// Only a peer of the HTTP listener that `--trusted-proxies` leaves out can be a proxy the
    /// operator forgot to list.
    #[test]
    fn only_an_http_peer_that_is_not_listed_counts_as_unlisted() {
        let proxies = HashSet::from([ip("127.0.0.1")]);
        assert!(Peer::new(ip("172.18.0.3"), &proxies).unlisted());
        assert!(Peer::new(ip("::1"), &proxies).unlisted());
        assert!(!Peer::new(ip("127.0.0.1"), &proxies).unlisted());
        assert!(!Peer::direct(ip("172.18.0.3")).unlisted());
        assert!(!Peer::tunnel(&proxies).unlisted());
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
    fn malformed_or_overlong_proxy_chains_use_the_peer() {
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
            "192.0.2.10, 192.0.2.4:443",
            "2001:db8::1, 192.0.2.4",
            &format!("192.0.2.10{}", ", 192.0.2.4".repeat(MAX_CHAIN_ADDRESSES)),
        ] {
            headers.insert(FORWARDED_FOR, invalid.parse().unwrap());
            assert_eq!(peer.client_ip(&headers), address, "{invalid}");
        }
        headers.insert(FORWARDED_FOR, "192.0.2.10".parse().unwrap());
        headers.append(FORWARDED_FOR, "unknown".parse().unwrap());
        assert_eq!(peer.client_ip(&headers), address);
    }

    /// Whatever a client sends in its own `X-Forwarded-For`, a proxy that adds the client's
    /// address to it makes the hub count that address: what the client sent is never read.
    #[test]
    fn a_client_cannot_change_its_address_with_a_field_of_its_own() {
        let address = ip("192.0.2.4");
        let proxies = HashSet::from([address, ip("2001:db8::1")]);
        let peer = Peer::new(address, &proxies);
        let client = ip("198.51.100.7");
        let mut headers = HeaderMap::new();
        for sent in [
            "unknown, 198.51.100.7",
            ", 198.51.100.7",
            "203.0.113.9:80, 198.51.100.7",
            "garbage, 198.51.100.7, 2001:db8::1",
            &format!(
                "{}198.51.100.7",
                "192.0.2.4, ".repeat(4 * MAX_CHAIN_ADDRESSES)
            ),
            &format!("{}, 198.51.100.7", "x".repeat(4096)),
        ] {
            headers.insert(FORWARDED_FOR, sent.parse().unwrap());
            assert_eq!(peer.client_ip(&headers), client, "{sent}");
            assert_eq!(peer.client(&headers), Client::from(client), "{sent}");
        }
        headers.insert(
            FORWARDED_FOR,
            http::HeaderValue::from_bytes(b"\xff\xfe, 198.51.100.7").unwrap(),
        );
        assert_eq!(peer.client_ip(&headers), client);
        // A proxy that adds a field of its own rather than adding to the client's.
        headers.insert(FORWARDED_FOR, "unknown, 203.0.113.9".parse().unwrap());
        headers.append(FORWARDED_FOR, "198.51.100.7".parse().unwrap());
        assert_eq!(peer.client_ip(&headers), client);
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
        assert_eq!(peer.validate_host(&policy, &mut headers), Err(header::HOST));
        headers.insert(header::HOST, "bad/host".parse().unwrap());
        assert_eq!(peer.validate_host(&policy, &mut headers), Err(header::HOST));
        headers.insert(header::HOST, "hub:48640".parse().unwrap());
        assert_eq!(
            Peer::new(ip("192.0.2.5"), &proxies).validate_host(&policy, &mut headers),
            Err(header::HOST)
        );
        assert_eq!(
            peer.validate_host(&OriginPolicy::new(None), &mut headers),
            Err(header::HOST)
        );
        headers.append(header::HOST, "hub:48640".parse().unwrap());
        assert_eq!(peer.validate_host(&policy, &mut headers), Err(header::HOST));
        headers.insert(header::HOST, "hub:48640".parse().unwrap());
        // A forwarded host that does not match is named as the one refused.
        headers.insert(FORWARDED_HOST, "other.example.com".parse().unwrap());
        assert_eq!(
            peer.validate_host(&policy, &mut headers),
            Err(FORWARDED_HOST)
        );
        headers.insert(FORWARDED_HOST, "fleet.example.com:443".parse().unwrap());
        assert_eq!(peer.validate_host(&policy, &mut headers), Ok(()));
        assert_eq!(headers[header::HOST], "fleet.example.com:443");
    }

    #[test]
    fn log_lines_name_the_client_and_never_the_hub_for_the_tunnel() {
        let trusted = HashSet::from([ip("192.0.2.4")]);
        let said = |peer: Peer, sent: Option<&str>| {
            let mut headers = HeaderMap::new();
            if let Some(sent) = sent {
                headers.insert(FORWARDED_FOR, sent.parse().unwrap());
            }
            peer.sender(&headers).to_string()
        };
        let client = Some("127.0.0.1, 198.51.100.7");
        assert_eq!(
            said(Peer::tunnel(&trusted), client),
            "198.51.100.7 through the tunnel"
        );
        assert_eq!(
            said(Peer::tunnel(&trusted), None),
            "an unknown client through the tunnel"
        );
        let proxy = || Peer::new(ip("192.0.2.4"), &trusted);
        assert_eq!(said(proxy(), client), "198.51.100.7");
        for unknown in [None, Some("not an address")] {
            assert_eq!(
                said(proxy(), unknown),
                "an unknown client behind the trusted proxy 192.0.2.4"
            );
        }
        // Nobody else can name another client.
        let stranger = Peer::new(ip("192.0.2.5"), &trusted);
        assert_eq!(said(stranger, client), "192.0.2.5");
        assert_eq!(said(Peer::direct(ip("192.0.2.4")), client), "192.0.2.4");
    }

    #[test]
    fn the_tunnel_is_a_trusted_proxy_that_is_never_local() {
        let trusted = HashSet::new();
        let peer = Peer::tunnel(&trusted);
        let mut headers = HeaderMap::new();
        assert!(!peer.direct_loopback());
        assert_eq!(peer.client(&headers), Client::Unknown);
        assert_eq!(peer.video_link(&headers, true), "external");
        headers.insert(FORWARDED_FOR, "127.0.0.1, 198.51.100.7".parse().unwrap());
        assert_eq!(peer.client(&headers), Client::from(ip("198.51.100.7")));
        // Even a client on the server's own network or loopback gets the external video link.
        for client in ["127.0.0.1", "192.168.1.4", "10.0.0.2"] {
            headers.insert(FORWARDED_FOR, client.parse().unwrap());
            assert_eq!(peer.video_link(&headers, true), "external", "{client}");
            assert!(!peer.direct_loopback());
        }
        // Only the public host, even for a loopback name.
        let policy = OriginPolicy::new(Origin::parse("https://fleet.example.com"));
        for host in ["localhost", "127.0.0.1:48640", "other.example.com"] {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, host.parse().unwrap());
            assert_eq!(
                peer.validate_host(&policy, &mut headers),
                Err(header::HOST),
                "{host}"
            );
        }
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "fleet.example.com".parse().unwrap());
        assert_eq!(peer.validate_host(&policy, &mut headers), Ok(()));
    }
}
