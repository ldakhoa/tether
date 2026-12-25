//! The way out through a forward proxy, for a computer whose network lets programs reach the
//! internet only through one: the proxy that `HTTPS_PROXY` names opens a tunnel to the hub
//! (HTTP `CONNECT`), and TLS and everything after it runs inside the tunnel.
//!
//! The variables are read as curl reads them: `https_proxy` or `HTTPS_PROXY`, else `all_proxy` or
//! `ALL_PROXY`, except for what `no_proxy` or `NO_PROXY` lists. Only connections with TLS go
//! through a proxy, and none to this computer. The proxy resolves the hub's name; this computer
//! may be unable to.
//!
//! An address in these variables can hold a password, so no message repeats it.

use std::fmt;
use std::io;
use std::net::IpAddr;
use std::time::Duration;

use base64::Engine as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// How long the proxy may take, from looking up its name to its answer.
const LIMIT: Duration = Duration::from_secs(30);
/// The longest head of an answer that is read.
const MAX_ANSWER: usize = 16 * 1024;

/// A proxy that opens tunnels, from the environment.
#[derive(Clone, PartialEq, Eq)]
pub struct ForwardProxy {
    /// Without brackets.
    host: String,
    port: u16,
    /// The value of `Proxy-Authorization`.
    authorization: Option<String>,
    /// The variable it came from.
    setting: &'static str,
}

impl fmt::Debug for ForwardProxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ForwardProxy({} from {})", self.shown(), self.setting)
    }
}

/// The proxy to reach `host` (without brackets) through, or `None` to connect directly.
/// `secure` says that the connection uses TLS; no other goes through a proxy. The error says
/// which variable cannot be used.
pub fn for_host(host: &str, port: u16, secure: bool) -> io::Result<Option<ForwardProxy>> {
    choose(host, port, secure, |name| std::env::var(name).ok())
}

fn choose(
    host: &str,
    port: u16,
    secure: bool,
    read: impl Fn(&str) -> Option<String>,
) -> io::Result<Option<ForwardProxy>> {
    if !secure || is_this_computer(host) {
        return Ok(None);
    }
    let first = |names: [&'static str; 2]| {
        names.into_iter().find_map(|name| {
            let value = read(name)?.trim().to_owned();
            (!value.is_empty()).then_some((name, value))
        })
    };
    let https = first(["https_proxy", "HTTPS_PROXY"]);
    let Some((setting, value)) = https.clone().or_else(|| first(["all_proxy", "ALL_PROXY"])) else {
        return Ok(None);
    };
    if first(["no_proxy", "NO_PROXY"]).is_some_and(|(_, list)| excepted(&list, host, port)) {
        return Ok(None);
    }
    match ForwardProxy::parse(&value, setting) {
        Some(proxy) => Ok(Some(proxy)),
        // ALL_PROXY often names a SOCKS proxy that is there for other programs.
        None if https.is_none() => Ok(None),
        None => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{setting} is not the address of an HTTP proxy, like http://192.0.2.4:3128"),
        )),
    }
}

fn is_this_computer(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.to_canonical().is_loopback())
}

/// Whether the `NO_PROXY` list `list` names `host`: `*` for everything, a name for itself and
/// everything under it, an address, or a range of addresses (`192.0.2.0/24`). An entry with a
/// port is for that port only.
fn excepted(list: &str, host: &str, port: u16) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let address = host.parse::<IpAddr>().ok().map(|ip| ip.to_canonical());
    list.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|entry| !entry.is_empty())
        .any(|entry| {
            if entry == "*" {
                return true;
            }
            if let Some((network, bits)) = entry.split_once('/') {
                return match (address, network.parse(), bits.parse()) {
                    (Some(address), Ok(network), Ok(bits)) => in_range(address, network, bits),
                    _ => false,
                };
            }
            let (name, only) = split_port(entry).unwrap_or((entry, None));
            if only.is_some_and(|only| only != port) {
                return false;
            }
            if let Ok(listed) = name.parse::<IpAddr>() {
                return address == Some(listed.to_canonical());
            }
            let name = name.strip_prefix('*').unwrap_or(name);
            let name = name.trim_matches('.').to_ascii_lowercase();
            !name.is_empty()
                && address.is_none()
                && host
                    .strip_suffix(&name)
                    .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        })
}

fn in_range(address: IpAddr, network: IpAddr, bits: u32) -> bool {
    match (address, network) {
        (IpAddr::V4(address), IpAddr::V4(network)) => {
            bits <= 32
                && (u32::from(address) ^ u32::from(network))
                    .checked_shr(32 - bits)
                    .unwrap_or(0)
                    == 0
        }
        (IpAddr::V6(address), IpAddr::V6(network)) => {
            bits <= 128
                && (u128::from(address) ^ u128::from(network))
                    .checked_shr(128 - bits)
                    .unwrap_or(0)
                    == 0
        }
        _ => false,
    }
}

/// Splits `host[:port]`, `[v6][:port]` or a bare IPv6 address.
fn split_port(text: &str) -> Option<(&str, Option<u16>)> {
    if let Some(rest) = text.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        return match after {
            "" => Some((host, None)),
            _ => Some((host, Some(after.strip_prefix(':')?.parse().ok()?))),
        };
    }
    match text.split_once(':') {
        Some((_, rest)) if rest.contains(':') => Some((text, None)),
        Some((host, port)) => Some((host, Some(port.parse().ok()?))),
        None => Some((text, None)),
    }
}

/// `host:port`, with an IPv6 address in brackets.
fn authority(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

impl ForwardProxy {
    /// Reads `http://name:3128`, `http://user:password@name:3128` or `name:3128`.
    fn parse(value: &str, setting: &'static str) -> Option<Self> {
        let rest = match value.split_once("://") {
            Some((scheme, rest)) if scheme.eq_ignore_ascii_case("http") => rest,
            Some(_) => return None,
            None => value,
        };
        let (credentials, address) = match rest.rsplit_once('@') {
            Some((credentials, address)) => (Some(credentials), address),
            None => (None, rest),
        };
        let address = address.split(['/', '?', '#']).next()?;
        let (host, port) = split_port(address)?;
        if host.is_empty()
            || host.contains(|c: char| c.is_whitespace() || c.is_control())
            || port == Some(0)
        {
            return None;
        }
        let authorization = credentials.map(|credentials| {
            let (user, password) = credentials.split_once(':').unwrap_or((credentials, ""));
            let mut pair = decoded(user);
            pair.push(b':');
            pair.extend(decoded(password));
            let pair = base64::engine::general_purpose::STANDARD.encode(pair);
            format!("Basic {pair}")
        });
        Some(Self {
            host: host.to_owned(),
            port: port.unwrap_or(80),
            authorization,
            setting,
        })
    }

    /// The proxy's address, as messages name it.
    fn shown(&self) -> String {
        authority(&self.host, self.port)
    }

    /// Opens a tunnel to `host` (without brackets), ready for the TLS handshake with it. An error
    /// reads on from "Could not reach the hub: ", without a full stop.
    pub async fn connect(&self, host: &str, port: u16) -> io::Result<TcpStream> {
        self.connect_within(LIMIT, host, port).await
    }

    async fn connect_within(
        &self,
        limit: Duration,
        host: &str,
        port: u16,
    ) -> io::Result<TcpStream> {
        match tokio::time::timeout(limit, self.tunnel(host, port)).await {
            Ok(opened) => opened,
            Err(_) => Err(self.problem(
                io::ErrorKind::TimedOut,
                &format!("did not answer within {} seconds", limit.as_secs()),
            )),
        }
    }

    async fn tunnel(&self, host: &str, port: u16) -> io::Result<TcpStream> {
        let mut stream = TcpStream::connect((self.host.as_str(), self.port))
            .await
            .map_err(|error| {
                self.problem(error.kind(), &format!("could not be reached ({error})"))
            })?;
        stream.set_nodelay(true)?;
        let target = authority(host, port);
        let mut request = format!(
            "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\nUser-Agent: tether/{}\r\n",
            env!("CARGO_PKG_VERSION")
        );
        if let Some(authorization) = &self.authorization {
            request.push_str(&format!("Proxy-Authorization: {authorization}\r\n"));
        }
        request.push_str("\r\n");
        let lost = |error: io::Error| {
            self.problem(error.kind(), &format!("closed the connection ({error})"))
        };
        stream.write_all(request.as_bytes()).await.map_err(lost)?;
        let status = self.answer(&mut stream).await?;
        match status {
            200..=299 => Ok(stream),
            407 => Err(self.problem(
                io::ErrorKind::PermissionDenied,
                &format!(
                    "asks for a user name and password, or does not accept the ones in {} (HTTP 407)",
                    self.setting
                ),
            )),
            _ => Err(self.problem(
                io::ErrorKind::ConnectionRefused,
                &format!("refused to connect to {target} (HTTP {status})"),
            )),
        }
    }

    /// The status of the proxy's answer. Reads up to the end of its head and not one byte more:
    /// what follows belongs to the tunnel.
    async fn answer(&self, stream: &mut TcpStream) -> io::Result<u16> {
        let unusable = || {
            self.problem(
                io::ErrorKind::InvalidData,
                "gave an answer that is not HTTP",
            )
        };
        let mut head = Vec::new();
        let mut chunk = [0; 1024];
        loop {
            let seen = head.len();
            let ready = stream.peek(&mut chunk).await?;
            if ready == 0 {
                return Err(self.problem(
                    io::ErrorKind::UnexpectedEof,
                    "closed the connection without an answer",
                ));
            }
            head.extend_from_slice(&chunk[..ready]);
            // The end may have begun in an earlier chunk.
            let from = seen.saturating_sub(3);
            let end = head[from..]
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .map(|at| from + at + 4);
            let taken = end.unwrap_or(head.len()) - seen;
            stream.read_exact(&mut chunk[..taken]).await?;
            if let Some(end) = end {
                head.truncate(end);
                break;
            }
            if head.len() > MAX_ANSWER {
                return Err(unusable());
            }
        }
        let line = head.split(|byte| *byte == b'\r').next().unwrap_or_default();
        std::str::from_utf8(line)
            .ok()
            .and_then(|line| line.strip_prefix("HTTP/1."))
            .and_then(|rest| rest.split(' ').nth(1))
            .filter(|status| status.len() == 3)
            .and_then(|status| status.parse().ok())
            .ok_or_else(unusable)
    }

    fn problem(&self, kind: io::ErrorKind, what: &str) -> io::Error {
        io::Error::new(kind, format!("the proxy at {} {what}", self.shown()))
    }

    /// A proxy at `address`, for tests that do not go through the environment.
    #[cfg(test)]
    pub(crate) fn at(address: std::net::SocketAddr) -> Self {
        Self::parse(&address.to_string(), "HTTPS_PROXY").unwrap()
    }
}

/// The bytes of a percent-encoded user name or password.
fn decoded(text: &str) -> Vec<u8> {
    let digit = |byte: Option<&u8>| byte.and_then(|byte| (*byte as char).to_digit(16));
    let bytes = text.as_bytes();
    let mut result = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%'
            && let (Some(high), Some(low)) = (digit(bytes.get(at + 1)), digit(bytes.get(at + 2)))
        {
            result.push((high * 16 + low) as u8);
            at += 3;
        } else {
            result.push(bytes[at]);
            at += 1;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    const HUB: &str = "fleet.example.com";

    fn chosen(
        variables: &[(&str, &str)],
        host: &str,
        secure: bool,
    ) -> io::Result<Option<ForwardProxy>> {
        choose(host, 443, secure, |name| {
            variables
                .iter()
                .find(|(known, _)| *known == name)
                .map(|(_, value)| (*value).to_owned())
        })
    }

    #[test]
    fn the_environment_names_the_proxy() {
        let shown = |variables: &[(&str, &str)]| {
            chosen(variables, HUB, true)
                .unwrap()
                .map(|proxy| (proxy.shown(), proxy.setting))
        };
        assert_eq!(shown(&[]), None);
        assert_eq!(
            shown(&[("HTTPS_PROXY", "http://192.0.2.4:3128/")]),
            Some(("192.0.2.4:3128".into(), "HTTPS_PROXY"))
        );
        assert_eq!(
            shown(&[
                ("https_proxy", "proxy.example.com:8080"),
                ("HTTPS_PROXY", "http://192.0.2.4:3128"),
            ]),
            Some(("proxy.example.com:8080".into(), "https_proxy"))
        );
        // An empty variable is one that is not set.
        assert_eq!(
            shown(&[("https_proxy", ""), ("ALL_PROXY", "http://[2001:db8::1]")]),
            Some(("[2001:db8::1]:80".into(), "ALL_PROXY"))
        );
        assert_eq!(shown(&[("HTTP_PROXY", "http://192.0.2.4:3128")]), None);
        // A SOCKS proxy for other programs does not take the hub away.
        assert_eq!(shown(&[("ALL_PROXY", "socks5://127.0.0.1:1080")]), None);
    }

    #[test]
    fn this_computer_and_plain_connections_use_no_proxy() {
        let proxy = [("HTTPS_PROXY", "http://192.0.2.4:3128")];
        for host in ["localhost", "127.0.0.1", "127.8.8.8", "::1"] {
            assert_eq!(chosen(&proxy, host, true).unwrap(), None, "{host}");
        }
        assert_eq!(chosen(&proxy, HUB, false).unwrap(), None);
        assert!(chosen(&proxy, HUB, true).unwrap().is_some());
        // Nor does a setting that cannot be used get in their way.
        let unusable = [("HTTPS_PROXY", "socks5://192.0.2.4")];
        assert_eq!(chosen(&unusable, "localhost", true).unwrap(), None);
    }

    #[test]
    fn a_proxy_that_cannot_be_used_is_named_by_its_variable_only() {
        for value in [
            "socks5://user:hidden@192.0.2.4:1080",
            "https://user:hidden@192.0.2.4",
            "http://user:hidden@",
            "http://user:hidden@192.0.2.4:port",
            "http://user:hidden@192.0.2.4:0",
        ] {
            let error = chosen(&[("HTTPS_PROXY", value)], HUB, true)
                .unwrap_err()
                .to_string();
            assert!(error.starts_with("HTTPS_PROXY is not"), "{error}");
            assert!(!error.contains("hidden"), "{error}");
        }
    }

    #[test]
    fn no_proxy_lists_names_addresses_and_ranges() {
        for (list, host, expected) in [
            ("*", HUB, true),
            ("example.com", HUB, true),
            (".example.com", HUB, true),
            ("*.example.com", HUB, true),
            ("localhost, FLEET.example.com", HUB, true),
            ("fleet.example.com:443", HUB, true),
            ("fleet.example.com:8443", HUB, false),
            ("ample.com", HUB, false),
            ("other.example.com", HUB, false),
            (",.,", HUB, false),
            ("192.0.2.4", "192.0.2.4", true),
            ("192.0.2.4:443", "192.0.2.4", true),
            ("192.0.2.0/24", "192.0.2.4", true),
            ("192.0.2.0/30", "192.0.2.4", false),
            ("0.0.0.0/0", "192.0.2.4", true),
            ("192.0.2.0/33", "192.0.2.4", false),
            ("192.0.2.0/24", HUB, false),
            ("2001:db8::1", "2001:db8::1", true),
            ("[2001:db8::1]:443", "2001:db8::1", true),
            ("2001:db8::/32", "2001:db8::1", true),
            ("::/0", "192.0.2.4", false),
            ("2.4", "192.0.2.4", false),
        ] {
            assert_eq!(excepted(list, host, 443), expected, "{list} for {host}");
        }
    }

    /// A proxy on loopback that reads one request, sends `answer` and then keeps the connection.
    async fn proxy(answer: &'static [u8]) -> (ForwardProxy, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let seen = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            socket.write_all(answer).await.ok();
            // Until the other side is done.
            socket.read_u8().await.ok();
            String::from_utf8(request).unwrap()
        });
        let value = format!("http://us%65r:p%40ss@{address}");
        (ForwardProxy::parse(&value, "HTTPS_PROXY").unwrap(), seen)
    }

    #[tokio::test]
    async fn a_tunnel_starts_right_after_the_proxys_answer() {
        let (proxy, seen) =
            proxy(b"HTTP/1.1 200 Connection established\r\nVia: test\r\n\r\nfirst bytes").await;
        let mut stream = proxy.connect(HUB, 443).await.unwrap();
        let mut first = [0; 11];
        stream.read_exact(&mut first).await.unwrap();
        assert_eq!(&first, b"first bytes");
        drop(stream);
        let request = seen.await.unwrap();
        assert!(
            request.starts_with(
                "CONNECT fleet.example.com:443 HTTP/1.1\r\nHost: fleet.example.com:443\r\n"
            ),
            "{request}"
        );
        // user:p@ss
        assert!(
            request.contains("Proxy-Authorization: Basic dXNlcjpwQHNz\r\n"),
            "{request}"
        );
        assert!(!format!("{proxy:?}").contains("dXNl"));
    }

    #[tokio::test]
    async fn a_refusal_says_what_the_proxy_did_and_no_password() {
        for (answer, words) in [
            (
                &b"HTTP/1.1 403 Forbidden\r\n\r\n"[..],
                "refused to connect to fleet.example.com:443 (HTTP 403)",
            ),
            (
                b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n",
                "does not accept the ones in HTTPS_PROXY (HTTP 407)",
            ),
            (b"SSH-2.0-example\r\n\r\n", "is not HTTP"),
        ] {
            let (proxy, _seen) = proxy(answer).await;
            let error = proxy.connect(HUB, 443).await.unwrap_err().to_string();
            assert!(
                error.starts_with(&format!("the proxy at {} ", proxy.shown())),
                "{error}"
            );
            assert!(error.contains(words), "{error}");
            assert!(
                !error.contains("p@ss") && !error.contains("p%40ss"),
                "{error}"
            );
        }
    }

    #[tokio::test]
    async fn an_answer_without_an_end_is_not_waited_for_or_kept() {
        let endless: &'static [u8] = vec![b'a'; MAX_ANSWER + 2048].leak();
        let (forward, _seen) = proxy(endless).await;
        let error = forward.connect(HUB, 443).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{error}");

        let (forward, _seen) = proxy(b"HTTP/1.1 200 OK\r\n").await;
        let error = forward
            .connect_within(Duration::from_millis(100), HUB, 443)
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut, "{error}");
    }
}
