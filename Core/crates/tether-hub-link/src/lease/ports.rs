//! The ports of a held simulator or emulator.
//!
//! A rule belongs to a hold and lives as long as the stream that asked for it: `reverse` hands
//! what the device's apps send to their `localhost:port` to the client, and `forward` lets the
//! client connect to a port something on the device listens on. Nothing here listens on a network
//! address, and the client's own port stays with the client.
//!
//! How a rule reaches the device differs ([`PortDevice`]):
//!
//! - A simulator's apps share the Mac's loopback interface with everything else on the Mac. The
//!   Mac therefore asks for each connection which process has its other end, and carries it only
//!   for a process of the held simulator ([`simulator`]).
//! - An emulator has a loopback interface of its own. Its rules live in its adb daemon, on a
//!   connection Tether opens for the hold alone ([`emulator`]).
//!
//! Connections have their own bound ([`MAX_CONNECTIONS`]) and no time limit, since a debugger or
//! a development server may be quiet for hours. They end with the rule, with the hold, or when
//! either side closes. Their bytes do not keep the hold from going idle; opening and closing a
//! rule does.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::activity::Activity;
use super::scope::Io;
use super::{Answer, Arrival, Code, Head, MAX_CONNECTIONS, MAX_RULES, MIN_DEVICE_PORT, data, mux};

pub mod broker;
pub mod emulator;
pub mod simulator;

/// Where a reversed port hands its connections. Closing it tells the hold that the device ended
/// the rule by itself.
pub type Arrivals = mpsc::Sender<Box<dyn Io>>;

/// How many new connections of a rule wait for a stream; more are closed.
const WAITING: usize = 8;

/// The way to the ports of one held device, for one hold.
#[async_trait::async_trait]
pub trait PortDevice: Send + Sync + 'static {
    /// Hand every connection the device makes to its `localhost:port` to `arrivals`, until
    /// [`Self::end_reverse`]. A refusal leaves nothing behind that [`Self::close`] does not end.
    async fn reverse(&self, port: u16, arrivals: Arrivals) -> Result<(), Code>;

    /// End [`Self::reverse`] of `port`. Ok once nothing of it is left, also when nothing was.
    async fn end_reverse(&self, port: u16) -> Result<(), Code>;

    /// Whether the client may have a rule for `localhost:port` on the device.
    /// [`Self::connect`] checks again: what the port leads to can change while the rule is open.
    async fn check_forward(&self, port: u16) -> Result<(), Code>;

    /// Connect to what listens on `localhost:port` on the device.
    async fn connect(&self, port: u16) -> Result<Box<dyn Io>, Code>;

    /// End everything, and say whether nothing is left on the device or the Mac. Called again
    /// later when something was. No rule opens after the first call.
    async fn close(&self) -> bool;
}

/// What a connection hears while the hold carries [`MAX_CONNECTIONS`].
pub const CONNECTIONS_BUSY: &str =
    "This hold's port rules carry as many connections as they can. Close one first.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Direction {
    Reverse,
    Forward,
}

type Rules = BTreeMap<(Direction, u16), CancellationToken>;

/// The port rules of one hold.
pub struct Ports {
    device: Arc<dyn PortDevice>,
    activity: Activity,
    rules: Mutex<Rules>,
    connections: Arc<Semaphore>,
}

/// A rule's place among the hold's, while its stream is served. The token ends the rule's
/// connections.
struct Rule<'a> {
    ports: &'a Ports,
    key: (Direction, u16),
    ended: CancellationToken,
}

impl Drop for Rule<'_> {
    fn drop(&mut self) {
        self.ended.cancel();
        self.ports.rules().remove(&self.key);
    }
}

impl Ports {
    pub fn new(device: Arc<dyn PortDevice>, activity: Activity) -> Arc<Self> {
        Arc::new(Self {
            device,
            activity,
            rules: Mutex::default(),
            connections: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
        })
    }

    fn rules(&self) -> MutexGuard<'_, Rules> {
        self.rules
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// End what the hold's rules left on the device or the Mac. Called once their streams ended;
    /// says whether nothing is left.
    pub async fn close(&self) -> bool {
        self.device.close().await
    }

    /// Serve a stream that began with `head`, one of the port requests. Returns the last answer
    /// it is still to hear.
    pub(super) async fn serve(
        &self,
        stream: &mut mux::Stream,
        head: Head,
        opener: &mux::Opener,
        stall: Duration,
    ) -> Option<Answer> {
        match head {
            Head::Reverse { port } => self.reverse(stream, port, opener, stall).await,
            Head::Forward { port } => self.forward(stream, port).await,
            Head::Connect { port } => self.connect(stream, port).await,
            _ => Some(Code::InvalidRequest.into()),
        }
    }

    fn add(&self, direction: Direction, port: u16) -> Result<Rule<'_>, Code> {
        if port < MIN_DEVICE_PORT {
            return Err(Code::InvalidRequest);
        }
        let key = (direction, port);
        let mut rules = self.rules();
        if rules.contains_key(&key) {
            return Err(Code::RuleExists);
        }
        if rules.len() >= MAX_RULES {
            return Err(Code::TooManyRules);
        }
        let ended = CancellationToken::new();
        rules.insert(key, ended.clone());
        Ok(Rule {
            ports: self,
            key,
            ended,
        })
    }

    async fn reverse(
        &self,
        stream: &mut mux::Stream,
        port: u16,
        opener: &mux::Opener,
        stall: Duration,
    ) -> Option<Answer> {
        let _rule = match self.add(Direction::Reverse, port) {
            Ok(rule) => rule,
            Err(code) => return Some(code.into()),
        };
        self.activity.touch();
        let (arrivals, mut arriving) = mpsc::channel(WAITING);
        if let Err(code) = self.device.reverse(port, arrivals).await {
            return Some(code.into());
        }
        let mut connections = JoinSet::new();
        let asked = answered(stream).await && {
            let ended = client_ended(stream);
            tokio::pin!(ended);
            loop {
                tokio::select! {
                    () = &mut ended => break true,
                    arrival = arriving.recv() => {
                        let Some(connection) = arrival else {
                            break false;
                        };
                        // Dropping one closes it: an app sees a server that hangs up.
                        if let Ok(permit) = self.connections.clone().try_acquire_owned() {
                            connections.spawn(carry(
                                connection,
                                port,
                                opener.clone(),
                                permit,
                                stall,
                            ));
                        }
                    }
                    Some(_) = connections.join_next() => {}
                }
            }
        };
        connections.shutdown().await;
        drop(arriving);
        let ended = self.device.end_reverse(port).await;
        self.activity.touch();
        Some(match ended {
            Ok(()) if !asked => Code::RuleEnded.into(),
            Ok(()) => Code::Ok.into(),
            Err(code) => code.into(),
        })
    }

    async fn forward(&self, stream: &mut mux::Stream, port: u16) -> Option<Answer> {
        let rule = match self.add(Direction::Forward, port) {
            Ok(rule) => rule,
            Err(code) => return Some(code.into()),
        };
        self.activity.touch();
        if let Err(code) = self.device.check_forward(port).await {
            return Some(code.into());
        }
        if answered(stream).await {
            client_ended(stream).await;
        }
        drop(rule);
        self.activity.touch();
        Some(Code::Ok.into())
    }

    async fn connect(&self, stream: &mut mux::Stream, port: u16) -> Option<Answer> {
        let rule = self.rules().get(&(Direction::Forward, port)).cloned();
        let Some(rule) = rule else {
            return Some(Code::NoRule.into());
        };
        let Ok(_permit) = self.connections.clone().try_acquire_owned() else {
            return Some(Answer {
                message: CONNECTIONS_BUSY.into(),
                ..Code::Busy.into()
            });
        };
        let connected = tokio::select! {
            () = rule.cancelled() => return Some(Code::NoRule.into()),
            connected = self.device.connect(port) => connected,
        };
        let mut connection = match connected {
            Ok(connection) => connection,
            Err(code) => return Some(code.into()),
        };
        tokio::select! {
            () = rule.cancelled() => {}
            () = async {
                if answered(stream).await {
                    let _ = tokio::io::copy_bidirectional(stream, &mut connection).await;
                }
            } => {}
        }
        None
    }
}

/// Tell the client that its rule or connection stands. False when it is gone.
async fn answered(stream: &mut mux::Stream) -> bool {
    data::send_head(stream, &Answer::code(Code::Ok))
        .await
        .is_ok()
}

/// Resolves when the client ends its side of a rule's stream, or the channel ends. A client has
/// nothing to say on it, so anything it sends ends the rule too.
async fn client_ended(stream: &mut mux::Stream) {
    let _ = stream.read(&mut [0]).await;
}

/// Carry one connection of a reversed port to the client, on a stream of its own.
async fn carry(
    mut connection: Box<dyn Io>,
    port: u16,
    opener: mux::Opener,
    _permit: OwnedSemaphorePermit,
    stall: Duration,
) {
    let open = async {
        let mut stream = opener.open().await.ok()?;
        data::send_head(&mut stream, &Arrival { port }).await.ok()?;
        Some(stream)
    };
    if let Ok(Some(mut stream)) = tokio::time::timeout(stall, open).await {
        let _ = tokio::io::copy_bidirectional(&mut connection, &mut stream).await;
    }
}
