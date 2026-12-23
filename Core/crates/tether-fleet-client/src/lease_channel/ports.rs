//! Port rules on a lease channel, from the client's side.
//!
//! `reverse` lets the apps of the held device reach a server on this machine at the device's own
//! `localhost`; `forward` lets programs on this machine reach a server on the device. Both only
//! use this machine's loopback interface. A listener there is open to every program and every
//! user of this machine: Tether cannot tell them apart.
//!
//! A rule ends with [`LeaseChannel::end_rule`], with the channel, or when the device ends it. One
//! that ended by itself stays listed with the reason until it is asked for again or removed; none
//! is ever opened again by itself.

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::Serialize;
use tether_hub_link::lease::ports::CONNECTIONS_BUSY;
use tether_hub_link::lease::ports::broker::{Family, listen};
use tether_hub_link::lease::{
    Answer, Arrival, Code, Feature, Head, MAX_CONNECTIONS, MIN_DEVICE_PORT, NO_PORTS, data, mux,
};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::{ChannelError, LeaseChannel};

/// How long a server on this machine may take to accept a connection.
const CONNECT_LIMIT: Duration = Duration::from_secs(5);
/// How often a free port is looked for on both loopback addresses.
const FREE_PORT_TRIES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// The device's `localhost` port leads to this machine.
    Reverse,
    /// This machine's `localhost` port leads to the device.
    Forward,
}

/// One port rule of the hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub direction: Direction,
    /// The port on the device.
    pub device_port: u16,
    /// The port on this machine.
    pub local_port: u16,
    pub open: bool,
    /// Why the rule ended, or why its last connection went nowhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

type Key = (Direction, u16);

struct Entry {
    rule: Rule,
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
    fn add(&self, rule: Rule) -> Result<CancellationToken, ChannelError> {
        let key = (rule.direction, rule.device_port);
        let mut entries = self.entries();
        if entries.get(&key).is_some_and(|entry| entry.rule.open) {
            return Err(ChannelError::answered(Code::RuleExists.into()));
        }
        let end = CancellationToken::new();
        let entry = Entry {
            rule,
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
            let key = (Direction::Reverse, port);
            let Some((local, end)) = rules
                .entries()
                .get(&key)
                .map(|entry| (entry.rule.local_port, entry.end.clone()))
            else {
                return;
            };
            let carry = async {
                let Some(mut server) = connect(local).await else {
                    rules.note(
                        key,
                        format!("Nothing on this computer listens on localhost:{local}."),
                    );
                    return;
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

/// Listen on `port` of this machine's loopback addresses, or on a free one for 0.
async fn listeners(port: u16) -> Result<(u16, Vec<TcpListener>), ChannelError> {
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
    fn needs_ports(&self, device_port: u16) -> Result<(), ChannelError> {
        if !self.allow().contains(&Feature::Ports) {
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

    /// Lead `localhost:device_port` on the device to `localhost:local_port` on this machine.
    pub async fn reverse(&self, device_port: u16, local_port: u16) -> Result<Rule, ChannelError> {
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
            open: true,
            note: None,
        };
        self.open_rule(rule, Vec::new()).await
    }

    /// Lead `localhost:local_port` on this machine, or a free port for 0, to
    /// `localhost:device_port` on the device.
    pub async fn forward(&self, local_port: u16, device_port: u16) -> Result<Rule, ChannelError> {
        self.needs_ports(device_port)?;
        let (local_port, listeners) = listeners(local_port).await?;
        let rule = Rule {
            direction: Direction::Forward,
            device_port,
            local_port,
            open: true,
            note: None,
        };
        self.open_rule(rule, listeners).await
    }

    /// The rules asked for on this channel, and those that ended by themselves.
    pub fn rules(&self) -> Vec<Rule> {
        self.ports
            .entries()
            .values()
            .map(|entry| entry.rule.clone())
            .collect()
    }

    /// End a rule and wait until the Mac says that nothing of it is left. One that ended by
    /// itself is only forgotten.
    pub async fn end_rule(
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
        listeners: Vec<TcpListener>,
    ) -> Result<Rule, ChannelError> {
        let port = rule.device_port;
        let (key, head) = match rule.direction {
            Direction::Reverse => ((Direction::Reverse, port), Head::Reverse { port }),
            Direction::Forward => ((Direction::Forward, port), Head::Forward { port }),
        };
        let end = self.ports.add(rule.clone())?;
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
        let keep = keep(self.ports.clone(), key, end.clone(), stream, self.stall);
        for listener in listeners {
            tokio::spawn(serve(
                self.ports.clone(),
                self.opener.clone(),
                listener,
                key,
                end.clone(),
                self.stall,
            ));
        }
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
