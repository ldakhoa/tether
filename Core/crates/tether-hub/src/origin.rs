//! Which `Host` and `Origin` headers the hub accepts, and what its cookies look like.
//!
//! - `Host` must be the public origin's host and port, or one of the loopback names
//!   `localhost`, `127.0.0.1` and `[::1]` with any port (the hub opened on its own machine, or a
//!   reverse proxy there that rewrites `Host`). Any other name is refused, which keeps out web
//!   pages that point their own name at the hub (DNS rebinding).
//! - `Origin`, required on WebSocket upgrades and on every request that changes something, must
//!   be the public origin exactly, or `http://` and the request's own loopback `Host`.

/// An origin the hub is reached under: scheme, lowercase host and port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub secure: bool,
    /// Lowercase; an IPv6 address keeps its brackets.
    pub host: String,
    pub port: u16,
}

impl Origin {
    /// Reads `https://name[:port]` (or `http://`), with nothing after it but an optional `/`.
    pub fn parse(text: &str) -> Option<Self> {
        let lowered = text.trim().to_ascii_lowercase();
        let (secure, rest) = if let Some(rest) = lowered.strip_prefix("https://") {
            (true, rest)
        } else {
            let rest = lowered.strip_prefix("http://")?;
            (false, rest)
        };
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        if rest.contains(['/', '?', '#', '@', '\\']) {
            return None;
        }
        let (host, port) = authority(rest)?;
        Some(Self {
            secure,
            host,
            port: port.unwrap_or(if secure { 443 } else { 80 }),
        })
    }

    /// `https://name[:port]`, the port left out when it is the scheme's own.
    pub fn serialized(&self) -> String {
        let scheme = if self.secure { "https" } else { "http" };
        let default = if self.secure { 443 } else { 80 };
        if self.port == default {
            format!("{scheme}://{}", self.host)
        } else {
            format!("{scheme}://{}:{}", self.host, self.port)
        }
    }

    /// `host[:port]` as it appears in `Host` and in CSP sources.
    pub fn authority(&self) -> String {
        let default = if self.secure { 443 } else { 80 };
        if self.port == default {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// Splits and checks `host[:port]`: a DNS name, an IPv4 address or a bracketed IPv6 address.
pub fn authority(text: &str) -> Option<(String, Option<u16>)> {
    let text = text.to_ascii_lowercase();
    let (host, port) = if text.starts_with('[') {
        let close = text.find(']')?;
        let host = &text[..=close];
        host[1..close].parse::<std::net::Ipv6Addr>().ok()?;
        let rest = &text[close + 1..];
        let port = if rest.is_empty() {
            None
        } else {
            Some(rest.strip_prefix(':')?)
        };
        (host.to_owned(), port)
    } else {
        match text.split_once(':') {
            Some((host, port)) => (host.to_owned(), Some(port)),
            None => (text.clone(), None),
        }
    };
    let valid = host.starts_with('[')
        || (!host.is_empty()
            && host.len() <= 253
            && host.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                    && !label.starts_with('-')
                    && !label.ends_with('-')
            }));
    if !valid {
        return None;
    }
    let port = match port {
        None => None,
        Some(port) => {
            if port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some(port.parse::<u16>().ok().filter(|port| *port != 0)?)
        }
    };
    Some((host, port))
}

/// The loopback names the hub always answers to.
pub fn is_loopback_name(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// The rules for one running hub.
#[derive(Debug, Clone)]
pub struct OriginPolicy {
    public: Option<Origin>,
}

impl OriginPolicy {
    pub fn new(public: Option<Origin>) -> Self {
        Self { public }
    }

    pub fn public(&self) -> Option<&Origin> {
        self.public.as_ref()
    }

    /// Whether a request's `Host` header is one the hub answers to.
    pub fn host_allowed(&self, header: &str) -> bool {
        let Some((host, port)) = authority(header.trim()) else {
            return false;
        };
        if is_loopback_name(&host) {
            return true;
        }
        self.public.as_ref().is_some_and(|public| {
            public.host == host
                && port.map_or(public.port == 443 || public.port == 80, |port| {
                    port == public.port
                })
        })
    }

    /// Whether `origin` may open a WebSocket or change something, for a request whose allowed
    /// `Host` is `host`.
    pub fn origin_allowed(&self, origin: &str, host: &str) -> bool {
        let Some(origin) = Origin::parse(origin) else {
            return false;
        };
        if self.public.as_ref() == Some(&origin) {
            return true;
        }
        let Some((host_name, host_port)) = authority(host.trim()) else {
            return false;
        };
        !origin.secure
            && is_loopback_name(&origin.host)
            && origin.host == host_name
            && host_port.unwrap_or(80) == origin.port
    }

    /// Whether cookies carry `Secure`: when members reach the hub over HTTPS.
    pub fn secure_cookies(&self) -> bool {
        self.public.as_ref().is_some_and(|public| public.secure)
    }

    /// The session cookie's name; `__Host-` when it is `Secure`, which also pins it to this
    /// host and path `/`.
    pub fn cookie_name(&self) -> &'static str {
        if self.secure_cookies() {
            "__Host-tether-hub"
        } else {
            "tether-hub"
        }
    }

    /// The WebSocket source a page served for a request with `Host` `host` connects to, for its
    /// `connect-src`.
    pub fn socket_source(&self, host: &str) -> Option<String> {
        match &self.public {
            Some(public) if self.host_is_public(host) => Some(format!(
                "{}://{}",
                if public.secure { "wss" } else { "ws" },
                public.authority()
            )),
            _ => {
                let (name, port) = authority(host.trim())?;
                // CSP cannot name an IPv6 address; `'self'` covers it.
                if name.starts_with('[') {
                    return None;
                }
                Some(match port {
                    Some(port) => format!("ws://{name}:{port}"),
                    None => format!("ws://{name}"),
                })
            }
        }
    }

    /// The origins [`Self::origin_allowed`] takes for a request whose allowed `Host` is `host`,
    /// to name in a refusal: the public origin, and `http://` with `host` when it is a loopback
    /// name.
    pub fn expected_origins(&self, host: &str) -> Vec<String> {
        let mut expected: Vec<String> = self.public.iter().map(Origin::serialized).collect();
        if let Some((name, port)) = authority(host.trim())
            && is_loopback_name(&name)
        {
            expected.push(match port {
                Some(port) => format!("http://{name}:{port}"),
                None => format!("http://{name}"),
            });
        }
        expected
    }

    /// The host names the hub answers to, in a sentence: what its log says when it starts and
    /// what a request for another name is told.
    pub fn answers_to(&self) -> String {
        match &self.public {
            Some(public) => format!(
                "{} and to localhost, 127.0.0.1 and [::1]",
                public.authority()
            ),
            None => "localhost, 127.0.0.1 and [::1] only".to_owned(),
        }
    }

    fn host_is_public(&self, host: &str) -> bool {
        authority(host.trim()).is_some_and(|(name, _)| !is_loopback_name(&name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn public() -> OriginPolicy {
        OriginPolicy::new(Origin::parse("https://fleet.example.com"))
    }

    #[test]
    fn reads_origins() {
        let origin = Origin::parse("HTTPS://Fleet.Example.com/").unwrap();
        assert_eq!(origin.serialized(), "https://fleet.example.com");
        assert_eq!(origin.port, 443);
        assert_eq!(
            Origin::parse("https://fleet.example.com:8443")
                .unwrap()
                .serialized(),
            "https://fleet.example.com:8443"
        );
        assert!(Origin::parse("https://fleet.example.com/path").is_none());
        assert!(Origin::parse("null").is_none());
        assert!(Origin::parse("https://a@b").is_none());
    }

    #[test]
    fn host_rule() {
        let policy = public();
        assert!(policy.host_allowed("fleet.example.com"));
        assert!(policy.host_allowed("fleet.example.com:443"));
        assert!(!policy.host_allowed("fleet.example.com:8443"));
        assert!(policy.host_allowed("localhost:48640"));
        assert!(policy.host_allowed("127.0.0.1"));
        assert!(policy.host_allowed("[::1]:48640"));
        assert!(!policy.host_allowed("attacker.example.com"));
        assert!(!policy.host_allowed("192.0.2.4:48640"));
        assert!(!policy.host_allowed(""));
        let local = OriginPolicy::new(None);
        assert!(local.host_allowed("localhost:48640"));
        assert!(!local.host_allowed("fleet.example.com"));
    }

    #[test]
    fn origin_rule() {
        let policy = public();
        assert!(policy.origin_allowed("https://fleet.example.com", "fleet.example.com"));
        // A proxy on the hub's machine may rewrite Host; the browser still names the hub.
        assert!(policy.origin_allowed("https://fleet.example.com", "localhost:48640"));
        assert!(!policy.origin_allowed("http://fleet.example.com", "fleet.example.com"));
        assert!(!policy.origin_allowed("https://other.example.com", "fleet.example.com"));
        assert!(policy.origin_allowed("http://localhost:48640", "localhost:48640"));
        assert!(!policy.origin_allowed("http://localhost:3000", "localhost:48640"));
        assert!(!policy.origin_allowed("http://127.0.0.1:48640", "localhost:48640"));
        assert!(!policy.origin_allowed("null", "localhost:48640"));
    }

    #[test]
    fn names_what_it_expects() {
        let policy = public();
        assert_eq!(
            policy.expected_origins("fleet.example.com"),
            ["https://fleet.example.com"]
        );
        assert_eq!(
            policy.expected_origins("localhost:48640"),
            ["https://fleet.example.com", "http://localhost:48640"]
        );
        assert_eq!(
            OriginPolicy::new(None).expected_origins("[::1]:48640"),
            ["http://[::1]:48640"]
        );
        // Every origin it names is one it takes.
        for host in ["fleet.example.com", "localhost:48640", "127.0.0.1"] {
            for origin in policy.expected_origins(host) {
                assert!(policy.origin_allowed(&origin, host), "{origin} for {host}");
            }
        }
        assert_eq!(
            policy.answers_to(),
            "fleet.example.com and to localhost, 127.0.0.1 and [::1]"
        );
        assert_eq!(
            OriginPolicy::new(None).answers_to(),
            "localhost, 127.0.0.1 and [::1] only"
        );
    }

    #[test]
    fn cookies_and_sockets() {
        let policy = public();
        assert!(policy.secure_cookies());
        assert_eq!(policy.cookie_name(), "__Host-tether-hub");
        assert_eq!(
            policy.socket_source("fleet.example.com").as_deref(),
            Some("wss://fleet.example.com")
        );
        assert_eq!(
            policy.socket_source("localhost:48640").as_deref(),
            Some("ws://localhost:48640")
        );
        let local = OriginPolicy::new(None);
        assert!(!local.secure_cookies());
        assert_eq!(local.socket_source("[::1]:48640"), None);
    }
}
