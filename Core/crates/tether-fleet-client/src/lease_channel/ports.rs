//! Port rules on a lease channel, from the client's side.
//!
//! `reverse` lets the apps of the held device reach a server on this machine at the device's own
//! `localhost`; `forward` lets programs on this machine reach a server on the device. Both only
//! use this machine's loopback interface. A listener there is open to every program and every
//! user of this machine: Tether cannot tell them apart.
//!
//! [`LeaseChannel::reverse_host`] leads the device's port to another host instead, which only
//! this side knows: neither the Mac nor the hub is told more than the port on the device.
//!
//! [`LeaseChannel::egress`] leads all web traffic of an emulator through this machine: a reversed
//! port that the emulator's system proxy names, with the proxy ([`super::egress`]) at this end.
//!
//! A rule ends with [`LeaseChannel::end_rule`], with the channel, or when the device ends it. One
//! that ended by itself stays listed with the reason until it is asked for again or removed; none
//! is ever opened again by itself.

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::Serialize;
use tether_hub_link::lease::ports::broker::{Family, listen};
use tether_hub_link::lease::ports::{CONNECTIONS_BUSY, ONE_PROXY};
use tether_hub_link::lease::{
    Answer, Arrival, Code, Feature, Head, MAX_CONNECTIONS, MIN_DEVICE_PORT, NO_EGRESS, NO_PORTS,
    data, mux,
};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::egress::{self, Refused, Way};
use super::hosts::{Host, Reach, Unreached};
use super::{ChannelError, LeaseChannel, Line};

/// How long a server on this machine may take to accept a connection.
const CONNECT_LIMIT: Duration = Duration::from_secs(5);
/// How often a free port is looked for on both loopback addresses.
const FREE_PORT_TRIES: usize = 16;
/// The device's ports one of which leads to the proxy. Below those that systems give out by
/// themselves, and away from the usual ones of servers.
const PROXY_PORTS: std::ops::Range<u16> = 20_000..30_000;
/// How many of them are tried.
const PROXY_PORT_TRIES: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// The device's `localhost` port leads to this machine.
    Reverse,
    /// This machine's `localhost` port leads to the device.
    Forward,
    /// The emulator's web traffic leads through this machine, by way of the device's port.
    Egress,
}

/// One port rule of the hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub direction: Direction,
    /// The port on the device.
    pub device_port: u16,
    /// The port on this machine. 0, and not shown, where the rule leads to another host.
    #[serde(skip_serializing_if = "is_zero")]
    pub local_port: u16,
    /// The host beyond this machine the rule leads to, as `HOST:PORT`. Only this side knows it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub open: bool,
    /// Why the rule ended, or why its last connection went nowhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn is_zero(port: &u16) -> bool {
    *port == 0
}

/// Where the connections that arrive for a rule go.
#[derive(Clone)]
enum Target {
    /// A server on this machine, by its port.
    Local(u16),
    Host {
        reach: Reach,
        host: Host,
        port: u16,
    },
    /// The proxy of this machine, and the hosts it reaches.
    Proxy(Reach),
}

impl Target {
    /// Connect to it, or say why that did not work.
    async fn connect(&self) -> Result<TcpStream, String> {
        match self {
            // It is no one place, and nothing asks it for one.
            Self::Proxy(_) => Err("This rule leads to the proxy.".into()),
            Self::Local(port) => connect(*port)
                .await
                .ok_or_else(|| format!("Nothing on this computer listens on localhost:{port}.")),
            Self::Host { reach, host, port } => reach
                .connect(host, *port)
                .await
                .map_err(|why| why.sentence(host, *port)),
        }
    }
}

type Key = (Direction, u16);

struct Entry {
    rule: Rule,
    target: Target,
    /// Ends the rule and its connections.
    end: CancellationToken,
    /// Resolves with the Mac's answer once the rule is gone.
    task: Option<tokio::task::JoinHandle<Result<(), ChannelError>>>,
}

/// The rules of one channel.
pub(super) struct Rules {
    entries: Mutex<BTreeMap<Key, Entry>>,
    /// Bounds the connections of all rules, as the Mac does.
    connections: Arc<Semaphore>,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            entries: Mutex::default(),
            connections: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
        }
    }
}

impl Rules {
    fn entries(&self) -> MutexGuard<'_, BTreeMap<Key, Entry>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn end_all(&self) {
        for entry in self.entries().values() {
            entry.end.cancel();
        }
    }

    /// Set aside the place of a rule. One that ended makes room for the new one.
    fn add(&self, rule: Rule, target: Target) -> Result<CancellationToken, ChannelError> {
        let key = (rule.direction, rule.device_port);
        let mut entries = self.entries();
        // What arrives names its port on the device alone, so one port has one reversed rule.
        let taken = |entry: &Entry| {
            let other = (entry.rule.direction, entry.rule.device_port);
            let reversed = |(direction, port)| (direction != Direction::Forward).then_some(port);
            entry.rule.open
                && (other == key || reversed(key).is_some_and(|port| reversed(other) == Some(port)))
        };
        if entries.values().any(taken) {
            return Err(ChannelError::answered(Code::RuleExists.into()));
        }
        let end = CancellationToken::new();
        let entry = Entry {
            rule,
            target,
            end: end.clone(),
            task: None,
        };
        entries.insert(key, entry);
        Ok(end)
    }

    fn note(&self, key: Key, note: impl Into<String>) {
        if let Some(entry) = self.entries().get_mut(&key) {
            entry.rule.note = Some(note.into());
        }
    }

    /// Where an open rule leads, and what ends it.
    fn open(&self, key: Key) -> Option<(Key, Target, CancellationToken)> {
        let entries = self.entries();
        let entry = entries.get(&key).filter(|entry| entry.rule.open)?;
        Some((key, entry.target.clone(), entry.end.clone()))
    }

    /// The rule ended without being asked to.
    fn ended(&self, key: Key, end: &CancellationToken, note: String) {
        end.cancel();
        if let Some(entry) = self.entries().get_mut(&key) {
            entry.rule.open = false;
            entry.rule.note = Some(note);
        }
    }

    /// Take a stream the Mac opened: a connection to one of the reversed ports.
    pub(super) fn arrived(self: &Arc<Self>, mut stream: mux::Stream) {
        // The Mac has the same bound and closes one more before it gets here.
        let Ok(permit) = self.connections.clone().try_acquire_owned() else {
            return;
        };
        let rules = self.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let head = data::receive_head::<Arrival>(&mut stream, CONNECT_LIMIT).await;
            let Ok(Arrival { port }) = head else {
                return;
            };
            let found = [Direction::Reverse, Direction::Egress]
                .map(|direction| (direction, port))
                .into_iter()
                .find_map(|key| rules.open(key));
            let Some((key, target, end)) = found else {
                return;
            };
            let carry = async {
                if let Target::Proxy(reach) = &target {
                    let way = Through {
                        rules: &rules,
                        reach,
                    };
                    if let Err(why) = egress::serve(&mut stream, &way).await {
                        rules.note(key, why);
                    }
                    let _ = stream.shutdown().await;
                    return;
                }
                let mut server = match target.connect().await {
                    Ok(server) => server,
                    Err(why) => return rules.note(key, why),
                };
                let _ = tokio::io::copy_bidirectional(&mut stream, &mut server).await;
            };
            tokio::select! {
                () = end.cancelled() => {}
                () = carry => {}
            }
        });
    }
}

/// The way of the proxy's connections: the hosts `reach` allows, and for the device's own
/// `localhost` what its reversed ports lead to. An app that follows the system's proxy asks it
/// for `localhost` too, where it would have found the server of a `reverse` rule by itself.
struct Through<'a> {
    rules: &'a Rules,
    reach: &'a Reach,
}

#[async_trait::async_trait]
impl Way for Through<'_> {
    async fn connect(&self, host: &Host, port: u16) -> Result<TcpStream, Refused> {
        if host.is_loopback() {
            let Some((_, target, _)) = self.rules.open((Direction::Reverse, port)) else {
                return Err(Refused {
                    status: egress::FORBIDDEN,
                    note: format!(
                        "An app asked the proxy for the device's own localhost:{port}, which it does not reach. Reverse the port when the server is on this computer."
                    ),
                });
            };
            return target.connect().await.map_err(|note| Refused {
                status: egress::BAD_GATEWAY,
                note,
            });
        }
        self.reach.connect(host, port).await.map_err(|why| Refused {
            status: match why {
                Unreached::NotListed | Unreached::Never => egress::FORBIDDEN,
                Unreached::Unknown | Unreached::NoAnswer => egress::BAD_GATEWAY,
            },
            note: why.sentence(host, port),
        })
    }
}

/// Connect to `port` of this machine, never to another host.
async fn connect(port: u16) -> Option<TcpStream> {
    for family in Family::BOTH {
        let connect = TcpStream::connect((family.loopback(), port));
        if let Ok(Ok(server)) = tokio::time::timeout(CONNECT_LIMIT, connect).await {
            let _ = server.set_nodelay(true);
            return Some(server);
        }
    }
    None
}

/// Ask the same loopback server that a reversed connection would reach. No proxy, redirects,
/// credentials or host overrides. Drop both halves of the request on cancellation.
async fn metro_running(port: u16) -> Option<()> {
    use bytes::Bytes;
    use http_body_util::{BodyExt, Empty, Limited};
    use hyper_util::rt::TokioIo;

    let socket = connect(port).await?;
    let (mut send, connection) = hyper::client::conn::http1::handshake(TokioIo::new(socket))
        .await
        .ok()?;
    let request = http::Request::get("/status")
        .header(http::header::HOST, format!("localhost:{port}"))
        .body(Empty::<Bytes>::new())
        .ok()?;
    let check = async {
        let reply = send.send_request(request).await.ok()?;
        if reply.status() != http::StatusCode::OK {
            return None;
        }
        let bytes = Limited::new(reply.into_body(), 128)
            .collect()
            .await
            .ok()?
            .to_bytes();
        (bytes.trim_ascii() == b"packager-status:running").then_some(())
    };
    tokio::pin!(check);
    tokio::select! {
        result = &mut check => result,
        // A server may send its complete answer and immediately close.
        _ = connection => check.await,
    }
}

/// Listen on `port` of this machine's loopback addresses, or on a free one for 0.
pub(super) async fn listeners(port: u16) -> Result<(u16, Vec<TcpListener>), ChannelError> {
    let none_free = || ChannelError::Local("This computer has no free port.".into());
    let failed = |error: io::Error| match port {
        0 => none_free(),
        port if error.kind() == io::ErrorKind::AddrInUse => ChannelError::LocalPortInUse(port),
        port => ChannelError::Local(format!(
            "Port {port} of this computer could not be opened. Choose another, or 0 for a free one."
        )),
    };
    for _ in 0..FREE_PORT_TRIES {
        let first = listen(Family::V4, port).await.map_err(failed)?;
        let chosen = first.local_addr().map_err(failed)?.port();
        match listen(Family::V6, chosen).await {
            Ok(second) => return Ok((chosen, vec![first, second])),
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                if port != 0 {
                    return Err(failed(error));
                }
            }
            // This machine has no IPv6 loopback address.
            Err(_) => return Ok((chosen, vec![first])),
        }
    }
    Err(none_free())
}

impl LeaseChannel {
    /// Check local Metro and confirm its private reverse rule on this exact hold. An existing
    /// rule to another destination is never replaced, and a previous check is never reused.
    pub(crate) async fn metro(&self, local_port: u16) -> Result<Rule, ChannelError> {
        use tether_hub_link::protocol::METRO_PORT as DEVICE;
        self.line.needs_ports(DEVICE)?;
        if !self.metro_allowed {
            return Err(ChannelError::Local(format!(
                "This hold did not confirm private reverse port {DEVICE}. Choose a hold that offers Metro."
            )));
        }
        if self.is_closed() {
            return Err(ChannelError::Unknown);
        }
        if tokio::time::timeout(Duration::from_secs(2), metro_running(local_port))
            .await
            .ok()
            .flatten()
            .is_none()
        {
            return Err(ChannelError::Local(format!(
                "Metro did not confirm it is running on localhost:{local_port}. Start Metro there and check again."
            )));
        }
        if self.is_closed() {
            return Err(ChannelError::Unknown);
        }
        if let Some(rule) = self.rules().into_iter().find(|one| {
            one.open
                && one.direction == Direction::Reverse
                && one.device_port == DEVICE
                && one.local_port == local_port
                && one.target.is_none()
        }) {
            return Ok(rule);
        }
        self.reverse(DEVICE, local_port).await
    }

    /// Lead `localhost:device_port` on the device to `localhost:local_port` on this machine.
    pub async fn reverse(&self, device_port: u16, local_port: u16) -> Result<Rule, ChannelError> {
        self.line.reverse(device_port, local_port).await
    }

    /// Lead `localhost:local_port` on this machine, or a free port for 0, to
    /// `localhost:device_port` on the device.
    pub async fn forward(&self, local_port: u16, device_port: u16) -> Result<Rule, ChannelError> {
        self.line.forward(local_port, device_port).await
    }

    /// Lead `localhost:device_port` on the device to `port` of `host`, as far as `reach` allows.
    /// The Mac and the hub hear of the device's port only.
    pub async fn reverse_host(
        &self,
        device_port: u16,
        reach: Reach,
        host: Host,
        port: u16,
    ) -> Result<Rule, ChannelError> {
        self.line.reverse_host(device_port, reach, host, port).await
    }

    /// Lead the emulator's web traffic through this machine, to the hosts `reach` allows. Its
    /// system proxy is set for as long as the rule is open. Apps that ask no proxy, and traffic
    /// that is not HTTP or HTTPS, keep the emulator's own way out.
    pub async fn egress(&self, reach: Reach) -> Result<Rule, ChannelError> {
        self.line.egress(reach).await
    }

    /// End [`Self::egress`], and wait until the Mac says that the proxy setting is gone.
    pub async fn end_egress(&self) -> Result<(), ChannelError> {
        self.line.end_egress().await
    }

    /// The rules asked for on this channel, and those that ended by themselves.
    pub fn rules(&self) -> Vec<Rule> {
        self.line.rules()
    }

    /// End a rule and wait until the Mac says that nothing of it is left. One that ended by
    /// itself is only forgotten.
    pub async fn end_rule(
        &self,
        direction: Direction,
        device_port: u16,
    ) -> Result<(), ChannelError> {
        self.line.end_rule(direction, device_port).await
    }
}

impl Line {
    fn needs_ports(&self, device_port: u16) -> Result<(), ChannelError> {
        if !self.allow.contains(&Feature::Ports) {
            return Err(ChannelError::Answered {
                code: Code::NotAllowed,
                message: NO_PORTS.into(),
            });
        }
        if device_port < MIN_DEVICE_PORT {
            return Err(ChannelError::Local(format!(
                "Use a device port from {MIN_DEVICE_PORT} to 65535."
            )));
        }
        Ok(())
    }

    pub(super) async fn reverse(
        &self,
        device_port: u16,
        local_port: u16,
    ) -> Result<Rule, ChannelError> {
        self.needs_ports(device_port)?;
        if local_port == 0 {
            return Err(ChannelError::Local(
                "Name the port on this computer that the device should reach.".into(),
            ));
        }
        let rule = Rule {
            direction: Direction::Reverse,
            device_port,
            local_port,
            target: None,
            open: true,
            note: None,
        };
        let target = Target::Local(local_port);
        self.open_rule(rule, target, Vec::new()).await
    }

    async fn reverse_host(
        &self,
        device_port: u16,
        reach: Reach,
        host: Host,
        port: u16,
    ) -> Result<Rule, ChannelError> {
        self.needs_ports(device_port)?;
        reach
            .check(&host, port)
            .map_err(|why| ChannelError::Local(why.sentence(&host, port)))?;
        let rule = Rule {
            direction: Direction::Reverse,
            device_port,
            local_port: 0,
            target: Some(format!("{host}:{port}")),
            open: true,
            note: None,
        };
        let target = Target::Host { reach, host, port };
        self.open_rule(rule, target, Vec::new()).await
    }

    pub(super) async fn forward(
        &self,
        local_port: u16,
        device_port: u16,
    ) -> Result<Rule, ChannelError> {
        self.needs_ports(device_port)?;
        let (local_port, listeners) = listeners(local_port).await?;
        let rule = Rule {
            direction: Direction::Forward,
            device_port,
            local_port,
            target: None,
            open: true,
            note: None,
        };
        let target = Target::Local(local_port);
        self.open_rule(rule, target, listeners).await
    }

    async fn egress(&self, reach: Reach) -> Result<Rule, ChannelError> {
        if !self.allow.contains(&Feature::Egress) {
            return Err(ChannelError::Answered {
                code: Code::NotAllowed,
                message: NO_EGRESS.into(),
            });
        }
        if self.proxied().is_some_and(|(_, open)| open) {
            return Err(ChannelError::Answered {
                code: Code::RuleExists,
                message: ONE_PROXY.into(),
            });
        }
        let mut taken = None;
        for _ in 0..PROXY_PORT_TRIES {
            let random = uuid::Uuid::new_v4().as_u128() % PROXY_PORTS.len() as u128;
            let port = PROXY_PORTS.start + random as u16;
            match self.open_egress(port, reach.clone()).await {
                Err(ChannelError::Answered {
                    code: code @ (Code::PortInUse | Code::AdbPort),
                    message,
                }) => taken = Some(ChannelError::Answered { code, message }),
                opened => {
                    if opened.is_ok() {
                        self.forget_ended_egress();
                    }
                    return opened;
                }
            }
        }
        Err(taken.unwrap_or(ChannelError::Unknown))
    }

    async fn end_egress(&self) -> Result<(), ChannelError> {
        let Some((port, open)) = self.proxied() else {
            return Err(ChannelError::answered(Code::NoRule.into()));
        };
        if !open {
            // The emulator ended the rule, as when it restarts, and may have kept the setting.
            // The Mac takes it back at the end of the next rule, so there is one more, which
            // carries nothing.
            let reach = Reach::nothing();
            let before = self.ports.entries().remove(&(Direction::Egress, port));
            if let Err(error) = self.open_egress(port, reach).await {
                if let Some(before) = before {
                    let key = (Direction::Egress, port);
                    self.ports.entries().entry(key).or_insert(before);
                }
                return Err(error);
            }
        }
        self.end_rule(Direction::Egress, port).await
    }

    /// The device's port of the last egress, and whether it is open.
    fn proxied(&self) -> Option<(u16, bool)> {
        let entries = self.ports.entries();
        let mut found = entries
            .values()
            .filter(|entry| entry.rule.direction == Direction::Egress)
            .map(|entry| (entry.rule.device_port, entry.rule.open));
        let first = found.next()?;
        Some(found.find(|(_, open)| *open).unwrap_or(first))
    }

    /// A new egress stands for the ones that ended before it.
    fn forget_ended_egress(&self) {
        (self.ports.entries())
            .retain(|(direction, _), entry| *direction != Direction::Egress || entry.rule.open);
    }

    async fn open_egress(&self, device_port: u16, reach: Reach) -> Result<Rule, ChannelError> {
        let rule = Rule {
            direction: Direction::Egress,
            device_port,
            local_port: 0,
            target: None,
            open: true,
            note: None,
        };
        self.open_rule(rule, Target::Proxy(reach), Vec::new()).await
    }

    pub(super) fn rules(&self) -> Vec<Rule> {
        self.ports
            .entries()
            .values()
            .map(|entry| entry.rule.clone())
            .collect()
    }

    pub(super) async fn end_rule(
        &self,
        direction: Direction,
        device_port: u16,
    ) -> Result<(), ChannelError> {
        let key = (direction, device_port);
        let task = {
            let mut entries = self.ports.entries();
            let Some(entry) = entries.get_mut(&key) else {
                return Err(ChannelError::answered(Code::NoRule.into()));
            };
            entry.end.cancel();
            if !entry.rule.open {
                entries.remove(&key);
                return Ok(());
            }
            // Stays so when this call is given up before the Mac answered.
            entry.rule.open = false;
            entry.rule.note = Some("Closed.".into());
            entry.task.take()
        };
        let result = match task {
            Some(task) => task.await.unwrap_or(Err(ChannelError::Unknown)),
            None => Err(ChannelError::Unknown),
        };
        self.ports.entries().remove(&key);
        result
    }

    async fn open_rule(
        &self,
        rule: Rule,
        target: Target,
        listeners: Vec<TcpListener>,
    ) -> Result<Rule, ChannelError> {
        let port = rule.device_port;
        let key = (rule.direction, port);
        let head = match rule.direction {
            Direction::Reverse => Head::Reverse { port },
            Direction::Forward => Head::Forward { port },
            Direction::Egress => Head::Egress { port },
        };
        let end = self.ports.add(rule.clone(), target)?;
        // Removes the entry unless the rule opened, also when this call is given up.
        let mut asked = Asked {
            rules: &self.ports,
            key: Some(key),
        };
        // Without an answer the rule's stream closes, and the Mac ends the rule with it.
        let (stream, answer) = self.ask(&head).await.map_err(ChannelError::read)?;
        if answer.code != Code::Ok {
            return Err(ChannelError::answered(answer));
        }
        asked.key = None;
        let listening = listeners.into_iter().map(|listener| {
            tokio::spawn(serve(
                self.ports.clone(),
                self.opener.clone(),
                listener,
                key,
                end.clone(),
                self.stall,
            ))
        });
        let listening = listening.collect();
        let keep = keep(self.ports.clone(), key, end, stream, listening, self.stall);
        if let Some(entry) = self.ports.entries().get_mut(&key) {
            entry.task = Some(tokio::spawn(keep));
        }
        Ok(rule)
    }
}

struct Asked<'a> {
    rules: &'a Rules,
    key: Option<Key>,
}

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        if let Some(key) = self.key {
            self.rules.entries().remove(&key);
        }
    }
}

/// Hold a rule's stream until the rule is to end, or the Mac or the channel ends it.
async fn keep(
    rules: Arc<Rules>,
    key: Key,
    end: CancellationToken,
    mut stream: mux::Stream,
    listening: Vec<tokio::task::JoinHandle<()>>,
    stall: Duration,
) -> Result<(), ChannelError> {
    let ended = tokio::select! {
        () = end.cancelled() => None,
        answer = tether_hub_link::agent::receive::<Answer>(
            &mut stream,
            tether_hub_link::lease::MAX_HEAD,
        ) => Some(answer),
    };
    if let Some(answer) = ended {
        let note = match answer {
            Ok(answer) => answer.message,
            Err(_) => {
                "The channel to the Mac ended, and the rule with it. Ask for it again.".into()
            }
        };
        rules.ended(key, &end, note);
        return Ok(());
    }
    // The next rule may want the same port of this machine.
    for listener in listening {
        let _ = listener.await;
    }
    let _ = stream.shutdown().await;
    let answer = data::receive_head::<Answer>(&mut stream, stall)
        .await
        .map_err(|_| ChannelError::Unknown)?;
    match answer.code {
        Code::Ok => Ok(()),
        _ => Err(ChannelError::answered(answer)),
    }
}

/// Take the connections programs on this machine make to a forwarded port.
async fn serve(
    rules: Arc<Rules>,
    opener: mux::Opener,
    listener: TcpListener,
    key: Key,
    end: CancellationToken,
    stall: Duration,
) {
    let mut connections = JoinSet::new();
    let accept = async {
        loop {
            while connections.try_join_next().is_some() {}
            let Ok((connection, _)) = listener.accept().await else {
                // This process has no descriptor left, or the program left already.
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            // A listener that waits takes no connection's place.
            let Ok(permit) = rules.connections.clone().try_acquire_owned() else {
                rules.note(key, CONNECTIONS_BUSY);
                continue;
            };
            let (rules, opener) = (rules.clone(), opener.clone());
            connections.spawn(async move {
                let _permit = permit;
                carry(&rules, &opener, connection, key, stall).await;
            });
        }
    };
    tokio::select! {
        () = end.cancelled() => {}
        () = accept => {}
    }
}

async fn carry(
    rules: &Rules,
    opener: &mux::Opener,
    mut connection: TcpStream,
    key: Key,
    stall: Duration,
) {
    let open = async {
        let mut stream = opener.open().await.ok()?;
        data::send_head(&mut stream, &Head::Connect { port: key.1 })
            .await
            .ok()?;
        let answer = data::receive_head::<Answer>(&mut stream, stall)
            .await
            .ok()?;
        Some((stream, answer))
    };
    let Ok(Some((mut stream, answer))) = tokio::time::timeout(stall, open).await else {
        return;
    };
    if answer.code != Code::Ok {
        // Closing the connection is all a program hears; the reason is with the rule.
        rules.note(key, answer.message);
        return;
    }
    let _ = connection.set_nodelay(true);
    let _ = tokio::io::copy_bidirectional(&mut connection, &mut stream).await;
}
