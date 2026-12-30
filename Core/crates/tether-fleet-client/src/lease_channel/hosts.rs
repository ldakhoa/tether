//! Hosts beyond this machine that a held device may reach through it, and how they are reached.
//!
//! A device's network is not this machine's: a service on a company's own network answers this
//! machine and not a device in a lab. [`Reach`] leads one connection of the device to such a
//! host. The list of `--allow-hosts` names the hosts, and whoever holds the device writes it.
//!
//! What a name leads to is looked up for every connection, and the connection is made to an
//! address that was checked, never to the name again: a name that answers differently the second
//! time gains nothing. Some addresses are never reached, whatever the list says
//! ([`never_reached`]).

use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;

/// The most hosts one list names.
const MAX_HOSTS: usize = 64;
/// The longest name there is.
const MAX_NAME: usize = 253;
/// How long the lookup of a name may take.
const LOOKUP_LIMIT: Duration = Duration::from_secs(5);
/// How long one address may take to accept a connection.
const CONNECT_LIMIT: Duration = Duration::from_secs(5);
/// How many addresses of a name are tried.
const MAX_ADDRESSES: usize = 4;
/// A lookup that is given up goes on in its thread, so the threads are counted and not the
/// callers.
static LOOKUPS: Semaphore = Semaphore::const_new(16);

/// One host: a name, or an address written out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Host {
    /// Lower case, without the dot at the end.
    Name(String),
    Address(IpAddr),
}

impl Host {
    /// Whether this names the computer that looks it up, however it is written.
    pub(super) fn is_loopback(&self) -> bool {
        match self {
            // Every name below `localhost` stands for it as well.
            Self::Name(name) => name == "localhost" || name.ends_with(".localhost"),
            Self::Address(address) => match unwrapped(*address) {
                IpAddr::V4(four) => four.is_loopback() || four == Ipv4Addr::new(0, 0, 0, 1),
                IpAddr::V6(_) => false,
            },
        }
    }

    /// Whether this is the machine the program runs on, by the names `device reverse` knows.
    pub fn is_this_computer(&self) -> bool {
        match self {
            Self::Name(name) => name == "localhost",
            Self::Address(address) => {
                *address == IpAddr::V4(Ipv4Addr::LOCALHOST)
                    || *address == IpAddr::V6(Ipv6Addr::LOCALHOST)
            }
        }
    }
}

impl FromStr for Host {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        if let Some(inner) = text.strip_prefix('[') {
            let address = inner.strip_suffix(']').ok_or(())?;
            return address
                .parse::<Ipv6Addr>()
                .map(|address| Self::Address(address.into()))
                .map_err(|_| ());
        }
        if let Ok(address) = text.parse() {
            return Ok(Self::Address(address));
        }
        let name = text.strip_suffix('.').unwrap_or(text).to_ascii_lowercase();
        let label = |label: &str| {
            (1..=63).contains(&label.len())
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        };
        // `127.1`, `2130706433` and `0x7f.1` are addresses to some resolvers. An address is
        // written in full here.
        let last = name.rsplit('.').next().unwrap_or_default();
        let number = last.bytes().all(|byte| byte.is_ascii_digit())
            || (last.strip_prefix("0x"))
                .is_some_and(|hex| hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
        if name.len() > MAX_NAME || !name.split('.').all(label) || number {
            return Err(());
        }
        Ok(Self::Name(name))
    }
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(name) => f.write_str(name),
            Self::Address(IpAddr::V4(address)) => write!(f, "{address}"),
            Self::Address(IpAddr::V6(address)) => write!(f, "[{address}]"),
        }
    }
}

/// `HOST:PORT` or `HOST`. An IPv6 address with a port stands in brackets.
fn split_port(text: &str) -> Option<(&str, Option<u16>)> {
    if text.parse::<Ipv6Addr>().is_ok() || text.ends_with(']') {
        return Some((text, None));
    }
    match text.rsplit_once(':') {
        None => Some((text, None)),
        Some((host, port)) => {
            // `parse` would take a sign.
            let digits = !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit());
            let port = port
                .parse::<u16>()
                .ok()
                .filter(|port| *port > 0 && digits)?;
            Some((host, Some(port)))
        }
    }
}

/// Read `HOST:PORT`, one place a connection leads to.
pub fn destination(text: &str) -> Option<(Host, u16)> {
    destination_or(text, None)
}

/// The same with the port to use when `text` names none.
pub(super) fn destination_or(text: &str, port: Option<u16>) -> Option<(Host, u16)> {
    let (host, named) = split_port(text)?;
    Some((host.parse().ok()?, named.or(port)?))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pattern {
    Host(Host),
    /// `*.example.com`: every name below `example.com`, and not that name itself.
    Below(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Allowed {
    pattern: Pattern,
    /// None for every port.
    port: Option<u16>,
}

/// What `--allow-hosts` says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AllowHosts(Vec<Allowed>);

impl AllowHosts {
    /// Whether the list names `host` with `port`. An address needs an entry of its own: that a
    /// listed name leads to it is not enough.
    pub fn names(&self, host: &Host, port: u16) -> bool {
        self.0.iter().any(|allowed| {
            allowed.port.is_none_or(|listed| listed == port)
                && match (&allowed.pattern, host) {
                    (Pattern::Host(listed), host) => listed == host,
                    (Pattern::Below(parent), Host::Name(name)) => name
                        .strip_suffix(parent.as_str())
                        .and_then(|rest| rest.strip_suffix('.'))
                        .is_some_and(|rest| !rest.is_empty()),
                    (Pattern::Below(_), Host::Address(_)) => false,
                }
        })
    }
}

impl FromStr for AllowHosts {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let mut list = Vec::new();
        for item in text.split(',').map(str::trim) {
            let read = || {
                let (host, port) = split_port(item)?;
                let pattern = match host.strip_prefix("*.") {
                    None => Pattern::Host(host.parse().ok()?),
                    Some(parent) => match parent.parse::<Host>().ok()? {
                        Host::Name(parent) => Pattern::Below(parent),
                        Host::Address(_) => return None,
                    },
                };
                Some(Allowed { pattern, port })
            };
            list.push(read().ok_or(
                "--allow-hosts takes HOST[:PORT],… with names or addresses written in full. The only wildcard is a leading *., as in *.example.com",
            )?);
        }
        if list.len() > MAX_HOSTS {
            return Err(format!("--allow-hosts takes at most {MAX_HOSTS} hosts"));
        }
        Ok(Self(list))
    }
}

impl TryFrom<String> for AllowHosts {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

impl fmt::Display for AllowHosts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, allowed) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str(",")?;
            }
            match &allowed.pattern {
                Pattern::Host(host) => write!(f, "{host}")?,
                Pattern::Below(parent) => write!(f, "*.{parent}")?,
            }
            if let Some(port) = allowed.port {
                write!(f, ":{port}")?;
            }
        }
        Ok(())
    }
}

impl From<AllowHosts> for String {
    fn from(list: AllowHosts) -> Self {
        list.to_string()
    }
}

/// The IPv4 address an IPv6 address only wraps, which is where a connection to it ends.
fn unwrapped(address: IpAddr) -> IpAddr {
    let IpAddr::V6(six) = address else {
        return address;
    };
    let bytes = six.octets();
    let four = |at: usize| {
        IpAddr::V4(Ipv4Addr::new(
            bytes[at],
            bytes[at + 1],
            bytes[at + 2],
            bytes[at + 3],
        ))
    };
    let segments = six.segments();
    match segments {
        // ::ffff:192.0.2.4, and ::192.0.2.4, which includes ::1 and :: as 0.0.0.1 and 0.0.0.0.
        [0, 0, 0, 0, 0, 0xffff | 0, _, _] => four(12),
        // ::ffff:0:192.0.2.4, as some translators write it.
        [0, 0, 0, 0, 0xffff, 0, _, _] => four(12),
        // NAT64, with the well-known prefix and the one for a network's own use.
        [0x64, 0xff9b, 0 | 1, ..] => four(12),
        // 6to4.
        [0x2002, ..] => four(2),
        _ => address,
    }
}

/// Whether nothing is ever led to `address`, whatever a list says: this machine's own services
/// (`device reverse` names those by their port), the addresses where a cloud provider hands out a
/// machine's credentials, link-local, multicast, broadcast and reserved ones.
pub fn never_reached(address: IpAddr) -> bool {
    match unwrapped(address) {
        IpAddr::V4(four) => {
            four.is_loopback()
                || four.octets()[0] == 0
                || four.octets()[0] >= 224
                || four.is_link_local()
                || [
                    Ipv4Addr::new(100, 100, 100, 200),
                    Ipv4Addr::new(168, 63, 129, 16),
                    Ipv4Addr::new(192, 0, 0, 192),
                ]
                .contains(&four)
        }
        IpAddr::V6(six) => {
            let first = six.segments()[0];
            first & 0xffc0 == 0xfe80
                || first & 0xff00 == 0xff00
                || [
                    Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254),
                    Ipv6Addr::new(0xfd20, 0xce, 0, 0, 0, 0, 0, 0x254),
                ]
                .contains(&six)
        }
    }
}

/// How names are looked up and addresses connected to. Tests put a network of their own here.
#[async_trait::async_trait]
pub trait Network: Send + Sync {
    async fn lookup(&self, name: &str, port: u16) -> io::Result<Vec<SocketAddr>>;
    async fn connect(&self, address: SocketAddr) -> io::Result<TcpStream>;
    /// Whether `address` is one of this machine's own on a network it is in.
    fn is_own(&self, _address: IpAddr) -> bool {
        false
    }
}

/// This machine's own network.
struct ThisMachine;

#[async_trait::async_trait]
impl Network for ThisMachine {
    async fn lookup(&self, name: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        let permit = LOOKUPS.acquire().await.map_err(io::Error::other)?;
        let name = name.to_owned();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            std::net::ToSocketAddrs::to_socket_addrs(&(name.as_str(), port)).map(Iterator::collect)
        })
        .await
        .map_err(io::Error::other)?
    }

    async fn connect(&self, address: SocketAddr) -> io::Result<TcpStream> {
        TcpStream::connect(address).await
    }

    fn is_own(&self, address: IpAddr) -> bool {
        let any: IpAddr = match address {
            IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
            IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
        };
        // A machine whose addresses cannot be read leads nowhere.
        if interface_addresses().map_or(true, |own| own.contains(&address)) {
            return true;
        }
        // Linux can be told to answer for whole networks that no interface has. What goes to an
        // address of this machine then also comes from it. A datagram socket is given the same
        // way as a connection, and sends nothing before it is told to.
        let from = UdpSocket::bind((any, 0)).and_then(|socket| {
            socket.connect((address, 9))?;
            socket.local_addr()
        });
        from.is_ok_and(|from| from.ip() == address)
    }
}

/// The addresses of this machine's network interfaces, with the second and further ones of a
/// subnet, from which Linux sends nothing by itself.
fn interface_addresses() -> io::Result<Vec<IpAddr>> {
    let mut first = std::ptr::null_mut();
    // SAFETY: `first` is written on success only, and is then a list to be freed below.
    if unsafe { libc::getifaddrs(&mut first) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut found = Vec::new();
    let mut next = first;
    // SAFETY: `next` is null or an entry of the list, which is freed after the loop. An address
    // has the size its family says, and is copied out without asking how it is aligned.
    unsafe {
        while let Some(entry) = next.as_ref() {
            let address = entry.ifa_addr;
            match address.as_ref().map(|head| i32::from(head.sa_family)) {
                Some(libc::AF_INET) => {
                    let four = address.cast::<libc::sockaddr_in>().read_unaligned();
                    found.push(Ipv4Addr::from(u32::from_be(four.sin_addr.s_addr)).into());
                }
                Some(libc::AF_INET6) => {
                    let six = address.cast::<libc::sockaddr_in6>().read_unaligned();
                    found.push(Ipv6Addr::from(six.sin6_addr.s6_addr).into());
                }
                _ => {}
            }
            next = entry.ifa_next;
        }
        libc::freeifaddrs(first);
    }
    Ok(found)
}

/// Why a connection to a host was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreached {
    /// `--allow-hosts` does not name it.
    NotListed,
    /// It leads to an address that is never reached.
    Never,
    /// The name leads nowhere.
    Unknown,
    /// Nothing answered there.
    NoAnswer,
}

impl Unreached {
    /// What the holder reads. It names the host, so it stays on this machine.
    pub fn sentence(self, host: &Host, port: u16) -> String {
        match self {
            Self::NotListed => format!("--allow-hosts does not name {host}:{port}."),
            Self::Never => format!(
                "{host} leads to this computer itself, or to a link-local, multicast or cloud metadata address, which a device never reaches through it."
            ),
            Self::Unknown => format!("This computer cannot look up {host}."),
            Self::NoAnswer => format!("Nothing answered at {host}:{port}."),
        }
    }
}

/// The hosts a device reaches through this machine.
#[derive(Clone)]
pub struct Reach {
    allow: Option<AllowHosts>,
    network: Arc<dyn Network>,
}

impl Reach {
    /// This machine's network, as far as `allow` says. Without a list every host is allowed, as
    /// far as the caller offers that at all.
    pub fn new(allow: Option<AllowHosts>) -> Self {
        Self::on(allow, Arc::new(ThisMachine))
    }

    /// No host at all.
    pub(super) fn nothing() -> Self {
        Self::new(Some(AllowHosts(Vec::new())))
    }

    pub fn on(allow: Option<AllowHosts>, network: Arc<dyn Network>) -> Self {
        Self { allow, network }
    }

    fn never(&self, address: IpAddr) -> bool {
        never_reached(address) || self.network.is_own(unwrapped(address))
    }

    /// What can be said without a lookup.
    pub fn check(&self, host: &Host, port: u16) -> Result<(), Unreached> {
        if (self.allow.as_ref()).is_some_and(|allow| !allow.names(host, port)) {
            return Err(Unreached::NotListed);
        }
        match host {
            Host::Address(address) if self.never(*address) => Err(Unreached::Never),
            _ => Ok(()),
        }
    }

    /// Connect to `host`, at an address that was checked.
    pub async fn connect(&self, host: &Host, port: u16) -> Result<TcpStream, Unreached> {
        self.check(host, port)?;
        let addresses = match host {
            Host::Address(address) => vec![SocketAddr::new(*address, port)],
            Host::Name(name) => tokio::time::timeout(LOOKUP_LIMIT, self.network.lookup(name, port))
                .await
                .ok()
                .and_then(Result::ok)
                .filter(|addresses| !addresses.is_empty())
                .ok_or(Unreached::Unknown)?,
        };
        let mut checked = addresses
            .into_iter()
            .filter(|address| !self.never(address.ip()))
            // The port is the one that was allowed, whatever a lookup says.
            .map(|mut address| {
                address.set_port(port);
                address
            })
            .take(MAX_ADDRESSES)
            .peekable();
        if checked.peek().is_none() {
            return Err(Unreached::Never);
        }
        for address in checked {
            let connect = self.network.connect(address);
            if let Ok(Ok(server)) = tokio::time::timeout(CONNECT_LIMIT, connect).await {
                let _ = server.set_nodelay(true);
                return Ok(server);
            }
        }
        Err(Unreached::NoAnswer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(text: &str) -> AllowHosts {
        text.parse().unwrap()
    }

    fn names(allow: &AllowHosts, text: &str) -> bool {
        let (host, port) = destination(text).unwrap();
        allow.names(&host, port)
    }

    #[test]
    fn a_list_names_hosts_their_ports_and_what_is_below_a_name() {
        let allow = list("API.internal:443, *.example.com,192.0.2.4:8080,[2001:db8::1]:443");
        for yes in [
            "api.internal:443",
            "api.internal.:443",
            "a.example.com:1",
            "a.b.Example.com:65535",
            "192.0.2.4:8080",
            "[2001:db8:0::1]:443",
        ] {
            assert!(names(&allow, yes), "{yes}");
        }
        for no in [
            "api.internal:80",
            "x.api.internal:443",
            "example.com:443",
            "badexample.com:443",
            "example.com.invalid:443",
            "192.0.2.4:80",
            "192.0.2.5:8080",
            "[2001:db8::2]:443",
        ] {
            assert!(!names(&allow, no), "{no}");
        }
        // What is written is read again the same way: the holder's process gets it as text.
        let text = serde_json::to_string(&allow).unwrap();
        assert_eq!(serde_json::from_str::<AllowHosts>(&text).unwrap(), allow);
    }

    #[test]
    fn a_list_that_would_allow_more_than_it_seems_to_is_refused() {
        for wrong in [
            "",
            "*",
            "*:443",
            "*.",
            "*.*.example.com",
            "a.*.example.com",
            "*example.com",
            "*.192.0.2.4",
            "api.internal:0",
            "api.internal:+80",
            "api.internal:",
            "api.internal:65536",
            "https://api.internal",
            "api.internal/path",
            "user@api.internal",
            "api..internal",
            "127.1",
            "2130706433",
            "0x7f.0x1",
            "bücher.example",
            "api.internal,",
        ] {
            assert!(wrong.parse::<AllowHosts>().is_err(), "{wrong}");
        }
        let many = |count: usize| vec!["a.example.com"; count].join(",");
        assert!(many(MAX_HOSTS).parse::<AllowHosts>().is_ok());
        assert!(many(MAX_HOSTS + 1).parse::<AllowHosts>().is_err());
        let long = |labels: usize| format!("{}com", "a.".repeat(labels)).parse::<Host>();
        assert!(long(125).is_ok());
        assert!(long(126).is_err());
    }

    #[test]
    fn this_machine_knows_its_own_addresses() {
        assert!(ThisMachine.is_own(Ipv4Addr::LOCALHOST.into()));
        // A container can be without IPv6, and then has no such address.
        if UdpSocket::bind((Ipv6Addr::LOCALHOST, 0)).is_ok() {
            assert!(ThisMachine.is_own(Ipv6Addr::LOCALHOST.into()));
        }
        let listed = interface_addresses().unwrap();
        assert!(listed.contains(&Ipv4Addr::LOCALHOST.into()), "{listed:?}");
        for own in listed {
            assert!(ThisMachine.is_own(own), "{own}");
        }
        for other in ["192.0.2.4", "2001:db8::1"] {
            assert!(!ThisMachine.is_own(other.parse().unwrap()), "{other}");
        }
    }

    #[test]
    fn some_addresses_are_never_reached_however_they_are_written() {
        for never in [
            "127.0.0.1",
            "127.8.8.8",
            "0.0.0.0",
            "169.254.169.254",
            "169.254.1.1",
            "224.0.0.251",
            "239.1.1.1",
            "255.255.255.255",
            "100.100.100.200",
            "168.63.129.16",
            "192.0.0.192",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:0:169.254.169.254",
            "::169.254.169.254",
            "64:ff9b::a9fe:a9fe",
            "64:ff9b:1::a9fe:a9fe",
            "2002:a9fe:a9fe::1",
            "fe80::1",
            "ff02::fb",
            "fd00:ec2::254",
            "fd20:ce::254",
        ] {
            assert!(never_reached(never.parse().unwrap()), "{never}");
        }
        for reached in [
            "192.0.2.4",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "100.64.0.1",
            "2001:db8::1",
            "fd12::1",
            "::ffff:192.0.2.4",
            "64:ff9b::192.0.2.4",
        ] {
            assert!(!never_reached(reached.parse().unwrap()), "{reached}");
        }
    }
}
