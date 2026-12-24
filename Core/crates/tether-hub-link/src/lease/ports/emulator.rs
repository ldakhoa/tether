//! The ports of a held Android emulator, through its adb daemon.
//!
//! Each hold with port rules has a connection of its own to the daemon, which only its rules
//! use. The daemon ties a reversed port to the connection that asked for it and drops it when
//! that connection closes, so a rule cannot outlive its hold, not even when Tether crashes. The
//! adb server of the Mac, its own rules and its other clients are not involved, and nothing
//! listens on the Mac.
//!
//! The daemon also gives a shell, so a rule never leads to a port the daemon
//! itself listens on. An app on the device could still pass a connection on to it. The commands a
//! hold may run ([`shell`]) have connections of their own.
//!
//! A hold with adb ([`super::super::adb`]) has a second connection, [`EmulatorAdb`], for its
//! services. It has no rules, so the daemon can open nothing through it.
//!
//! The wire format is adb's own: packets of a 24-byte header and a payload, and streams that each
//! have one unanswered write at most, which is what holds a fast sender back.

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::{CancellationToken, DropGuard};

use super::super::adb::AdbDevice;
use super::super::{AdbAbout, Code};
use super::{Arrivals, Io, PortDevice};

pub mod shell;

/// What signing in to the adb daemon of one held emulator takes.
#[async_trait::async_trait]
pub trait AdbLogin: Send + Sync + 'static {
    /// The port of this Mac's loopback interface the daemon answers on now, or None while the
    /// emulator does not run.
    async fn port(&self) -> Option<u16>;

    /// Sign `token` with the adb key this emulator trusts.
    async fn sign(&self, token: Vec<u8>) -> Option<Vec<u8>>;
}

/// A connection to an emulator's adb daemon that has signed in.
struct AdbSocket {
    socket: Box<dyn Io>,
    /// The largest payload the daemon takes, from its greeting.
    max_payload: usize,
    /// What the greeting says about the device.
    banner: Vec<u8>,
}

/// Opens connections to the adb daemon of one held emulator.
#[async_trait::async_trait]
trait AdbDial: Send + Sync + 'static {
    /// A new connection, or None when the daemon does not answer.
    async fn dial(&self) -> Option<AdbSocket>;
}

struct Loopback(Arc<dyn AdbLogin>);

#[async_trait::async_trait]
impl AdbDial for Loopback {
    async fn dial(&self) -> Option<AdbSocket> {
        let port = self.0.port().await?;
        let socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.ok()?;
        let _ = socket.set_nodelay(true);
        let adb = sign_in(Box::new(socket), &*self.0).await?;
        // Another emulator may have taken the port of one that stopped meanwhile.
        (self.0.port().await == Some(port)).then_some(adb)
    }
}

/// The version of the adb protocol that both sides speak: the first without checksums.
const VERSION: u32 = 0x0100_0001;
const TOKEN: u32 = 1;
const SIGNATURE: u32 = 2;

/// Greet the daemon on `socket`, and sign the token it asks for.
async fn sign_in(mut socket: Box<dyn Io>, login: &dyn AdbLogin) -> Option<AdbSocket> {
    let greeting = Packet {
        // No optional features: the daemon then speaks the plain protocol below.
        payload: b"host::\0".to_vec(),
        ..Packet::new(CONNECT, VERSION, MAX_PAYLOAD as u32)
    };
    greeting.write(&mut socket).await.ok()?;
    let mut signed = false;
    loop {
        let packet = Packet::read(&mut socket).await.ok()?;
        match (packet.command, packet.from) {
            (CONNECT, _) => {
                return Some(AdbSocket {
                    socket,
                    max_payload: packet.to as usize,
                    banner: packet.payload,
                });
            }
            // A second token means that the daemon does not know the key.
            (AUTH, TOKEN) if !signed => {
                signed = true;
                let answer = Packet {
                    payload: login.sign(packet.payload).await?,
                    ..Packet::new(AUTH, SIGNATURE, 0)
                };
                answer.write(&mut socket).await.ok()?;
            }
            _ => return None,
        }
    }
}

/// How long the daemon may take for one request.
const REPLY_LIMIT: Duration = Duration::from_secs(10);
/// How long ending a rule may take, which a hold's end waits for.
const END_LIMIT: Duration = Duration::from_secs(1);
/// The pauses before each look whether the rules of a closed connection are gone.
const GONE_PAUSES: [Duration; 4] = [
    Duration::from_millis(20),
    Duration::from_millis(100),
    Duration::from_millis(300),
    Duration::from_millis(600),
];
/// The most of a service's reply that is read.
const MAX_REPLY: u64 = 64 * 1024;
/// The largest payload Tether announces to the daemon when it signs in.
const MAX_PAYLOAD: usize = 256 * 1024;
/// What a stream holds between the daemon and its reader.
const STREAM_BUFFER: usize = 64 * 1024;

/// What waits to be sent to the daemon at most. Each stream has a few packets under way, and a
/// daemon that reads never lets them come near this.
const MAX_QUEUED: usize = 1024;

/// The port an adb daemon listens on when nothing names another.
const ADB_PORT: u16 = 5555;
/// What names the ports of an adb daemon: a number, or addresses such as `tcp:5555,vsock:5555`.
const ADB_PROPERTIES: [&str; 4] = [
    "service.adb.listen_addrs",
    "service.adb.tcp.port",
    "persist.adb.tcp.port",
    "service.adb.tls.port",
];
/// Follows the values, so that a reply that was cut off is not taken for a whole one.
const END_OF_PROPERTIES: &str = "end";

/// The service that prints the value of each of [`ADB_PROPERTIES`] on a line of its own.
fn adb_properties() -> String {
    let commands = ADB_PROPERTIES.map(|name| format!("getprop {name};"));
    format!("exec:{}echo {END_OF_PROPERTIES}", commands.concat())
}

/// The ports in the reply of [`adb_properties`]. None when it is not whole or cannot be read,
/// which says nothing about the ports.
fn adb_ports(reply: &[u8]) -> Option<Vec<u16>> {
    let lines: Vec<&str> = std::str::from_utf8(reply)
        .ok()?
        .lines()
        .map(str::trim)
        .collect();
    let (end, values) = lines.split_last()?;
    if *end != END_OF_PROPERTIES || values.len() != ADB_PROPERTIES.len() {
        return None;
    }
    let mut ports = Vec::new();
    for address in values.iter().flat_map(|value| value.split(',')) {
        if address.is_empty() {
            continue;
        }
        let port: i64 = address.rsplit(':').next()?.trim().parse().ok()?;
        // 0 and -1 turn a port off.
        if let Ok(port) = u16::try_from(port) {
            ports.push(port);
        }
    }
    Some(ports)
}

/// Refuse `port` when it is one of the daemon's own, or when the daemon's `reply` does not tell.
fn beside_adb(port: u16, reply: Option<Vec<u8>>) -> Result<(), Code> {
    let own = reply
        .as_deref()
        .and_then(adb_ports)
        .ok_or(Code::DeviceFailed)?;
    if port == ADB_PORT || own.contains(&port) {
        return Err(Code::AdbPort);
    }
    Ok(())
}

/// What a reversed port of a hold leads to, in the daemon's own list. The daemon hands it back
/// with each connection and gives it no meaning, so it also tells Tether's rules from others'.
fn destination(port: u16) -> String {
    format!("tether:{port}")
}

/// One hold's way to the ports of its emulator.
pub struct Emulator {
    dial: Arc<dyn AdbDial>,
    state: tokio::sync::Mutex<State>,
}

#[derive(Default)]
struct State {
    link: Option<Link>,
    /// The reversed ports the daemon has, or may have.
    reversed: BTreeSet<u16>,
    /// The hold ended.
    closed: bool,
}

impl Emulator {
    pub fn new(login: Arc<dyn AdbLogin>) -> Self {
        Self::with_dial(Arc::new(Loopback(login)))
    }

    fn with_dial(dial: Arc<dyn AdbDial>) -> Self {
        Self {
            dial,
            state: Default::default(),
        }
    }

    async fn new_link(&self, limit: Duration) -> Option<Link> {
        let socket = tokio::time::timeout(limit, self.dial.dial()).await.ok()??;
        Some(Link::start(socket))
    }

    /// The hold's connection to the daemon, opened again when the last one ended. Refused while
    /// the daemon may still have a rule of the last one: [`PortDevice::close`] has to know of it.
    async fn link<'a>(&self, state: &'a mut State) -> Result<&'a Link, Code> {
        if state.closed {
            return Err(Code::Ended);
        }
        if let Some(link) = &state.link
            && link.is_closed()
        {
            if link.ended_by_daemon() {
                state.reversed.clear();
            }
            state.link = None;
        }
        if state.link.is_none() {
            if !state.reversed.is_empty() {
                if self.listed(&state.reversed).await != Some(false) {
                    return Err(Code::DeviceFailed);
                }
                state.reversed.clear();
            }
            state.link = Some(self.new_link(REPLY_LIMIT).await.ok_or(Code::DeviceFailed)?);
        }
        state.link.as_ref().ok_or(Code::DeviceFailed)
    }

    /// Whether the daemon still has one of our rules for `ports`, asked on a new connection. None
    /// when it does not answer.
    async fn listed(&self, ports: &BTreeSet<u16>) -> Option<bool> {
        let link = self.new_link(END_LIMIT).await?;
        let list = link.ask("reverse:list-forward", END_LIMIT).await?;
        let list = String::from_utf8_lossy(&list).into_owned();
        Some(ports.iter().any(|port| {
            list.split_whitespace()
                .any(|word| word == destination(*port))
        }))
    }

    /// Close the hold's connection, which takes its rules with it, and make sure of that. A
    /// connection the daemon ended needs no look: its rules ended first.
    async fn drop_link(&self, state: &mut State) -> bool {
        if state.link.take().is_some_and(|link| link.ended_by_daemon()) {
            state.reversed.clear();
        }
        // The daemon hears of the close a moment later than the new connection may ask.
        for pause in GONE_PAUSES {
            if state.reversed.is_empty() {
                return true;
            }
            tokio::time::sleep(pause).await;
            if self.listed(&state.reversed).await == Some(false) {
                state.reversed.clear();
            }
        }
        state.reversed.is_empty()
    }
}

#[async_trait::async_trait]
impl PortDevice for Emulator {
    async fn reverse(&self, port: u16, arrivals: Arrivals) -> Result<(), Code> {
        let mut state = self.state.lock().await;
        self.link(&mut state).await?;
        let State { link, reversed, .. } = &mut *state;
        let link = link.as_ref().ok_or(Code::DeviceFailed)?;
        if !reversed.insert(port) {
            return Err(Code::RuleExists);
        }
        link.streams().reversed.insert(port, arrivals);
        let service = format!("reverse:forward:norebind:tcp:{port};{}", destination(port));
        let reply = link.ask(&service, REPLY_LIMIT).await;
        match reply.as_deref() {
            Some(reply) if reply.starts_with(b"OKAY") => return Ok(()),
            // Refused: the daemon has nothing of ours. Without an answer it may, and the port
            // stays in `reversed` for whoever ends the rule.
            Some(reply) if reply.starts_with(b"FAIL") => {
                reversed.remove(&port);
                link.streams().reversed.remove(&port);
                let taken = [&b"cannot rebind"[..], b"in use"]
                    .iter()
                    .any(|part| reply.windows(part.len()).any(|window| window == *part));
                if taken {
                    return Err(Code::PortInUse);
                }
            }
            _ => {
                self.drop_link(&mut state).await;
            }
        }
        Err(Code::DeviceFailed)
    }

    async fn end_reverse(&self, port: u16) -> Result<(), Code> {
        let mut state = self.state.lock().await;
        if !state.reversed.contains(&port) {
            return Ok(());
        }
        if let Some(link) = &state.link {
            link.streams().reversed.remove(&port);
            let service = format!("reverse:killforward:tcp:{port}");
            if let Some(reply) = link.ask(&service, END_LIMIT).await
                && reply.starts_with(b"OKAY")
            {
                state.reversed.remove(&port);
                return Ok(());
            }
        }
        // The daemon did not say so. Every rule of the connection goes with it.
        if self.drop_link(&mut state).await {
            Ok(())
        } else {
            Err(Code::DeviceFailed)
        }
    }

    async fn check_forward(&self, port: u16) -> Result<(), Code> {
        if port == ADB_PORT {
            return Err(Code::AdbPort);
        }
        let asking = {
            let mut state = self.state.lock().await;
            let link = self.link(&mut state).await?;
            link.ask(&adb_properties(), REPLY_LIMIT)
        };
        beside_adb(port, asking.await)
    }

    async fn connect(&self, port: u16) -> Result<Box<dyn Io>, Code> {
        if port == ADB_PORT {
            return Err(Code::AdbPort);
        }
        // Neither begins before it is awaited, and the check is first.
        let (asking, opening) = {
            let mut state = self.state.lock().await;
            let link = self.link(&mut state).await?;
            (
                link.ask(&adb_properties(), REPLY_LIMIT),
                link.open(&format!("tcp:{port}")),
            )
        };
        beside_adb(port, asking.await)?;
        match tokio::time::timeout(REPLY_LIMIT, opening).await {
            Ok(Some(stream)) => Ok(Box::new(stream)),
            // The daemon refuses a port nothing listens on, and closes the stream.
            Ok(None) => Err(Code::NothingListening),
            Err(_) => Err(Code::DeviceFailed),
        }
    }

    async fn close(&self) -> bool {
        let mut state = self.state.lock().await;
        state.closed = true;
        self.drop_link(&mut state).await
    }
}

/// One hold's way to the services of its emulator's adb daemon.
pub struct EmulatorAdb {
    dial: Arc<dyn AdbDial>,
    state: tokio::sync::Mutex<AdbState>,
}

#[derive(Default)]
struct AdbState {
    /// The connection the services share, and what the daemon said when it opened.
    link: Option<(Link, AdbAbout)>,
    /// The hold ended.
    closed: bool,
}

impl EmulatorAdb {
    pub fn new(login: Arc<dyn AdbLogin>) -> Self {
        Self::with_dial(Arc::new(Loopback(login)))
    }

    fn with_dial(dial: Arc<dyn AdbDial>) -> Self {
        Self {
            dial,
            state: Default::default(),
        }
    }

    /// The connection, opened again when the last one ended, as it does when the device restarts.
    async fn link<'a>(&self, state: &'a mut AdbState) -> Result<&'a (Link, AdbAbout), Code> {
        if state.closed {
            return Err(Code::Ended);
        }
        if state.link.as_ref().is_none_or(|(link, _)| link.is_closed()) {
            let dialled = tokio::time::timeout(REPLY_LIMIT, self.dial.dial()).await;
            let mut socket = dialled.ok().flatten().ok_or(Code::DeviceFailed)?;
            let about = AdbAbout::from_banner(&std::mem::take(&mut socket.banner));
            state.link = Some((Link::start(socket), about));
        }
        state.link.as_ref().ok_or(Code::DeviceFailed)
    }
}

#[async_trait::async_trait]
impl AdbDevice for EmulatorAdb {
    async fn about(&self) -> Result<AdbAbout, Code> {
        let mut state = self.state.lock().await;
        Ok(self.link(&mut state).await?.1.clone())
    }

    async fn open(&self, service: &str) -> Result<Box<dyn Io>, Code> {
        let opening = {
            let mut state = self.state.lock().await;
            let (link, _) = self.link(&mut state).await?;
            if service.len() >= link.shared.max_payload {
                return Err(Code::DeviceFailed);
            }
            link.open(service)
        };
        match tokio::time::timeout(REPLY_LIMIT, opening).await {
            Ok(Some(stream)) => Ok(Box::new(stream)),
            _ => Err(Code::DeviceFailed),
        }
    }

    async fn close(&self) {
        let mut state = self.state.lock().await;
        state.closed = true;
        state.link = None;
    }
}

const OPEN: u32 = u32::from_le_bytes(*b"OPEN");
const OKAY: u32 = u32::from_le_bytes(*b"OKAY");
const CLOSE: u32 = u32::from_le_bytes(*b"CLSE");
const WRITE: u32 = u32::from_le_bytes(*b"WRTE");
const CONNECT: u32 = u32::from_le_bytes(*b"CNXN");
const AUTH: u32 = u32::from_le_bytes(*b"AUTH");

struct Packet {
    command: u32,
    /// The sender's own number for the stream.
    from: u32,
    /// The receiver's number for it.
    to: u32,
    payload: Vec<u8>,
}

impl Packet {
    fn new(command: u32, from: u32, to: u32) -> Self {
        Self {
            command,
            from,
            to,
            payload: Vec::new(),
        }
    }

    async fn read(socket: &mut (impl AsyncRead + Unpin)) -> io::Result<Self> {
        let mut words = [0; 6];
        for word in &mut words {
            *word = socket.read_u32_le().await?;
        }
        let [command, from, to, length, _sum, magic] = words;
        let length = length as usize;
        if magic != !command || length > MAX_PAYLOAD {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut payload = vec![0; length];
        socket.read_exact(&mut payload).await?;
        Ok(Self {
            command,
            from,
            to,
            payload,
        })
    }

    async fn write(&self, socket: &mut (impl AsyncWrite + Unpin)) -> io::Result<()> {
        let sum = self
            .payload
            .iter()
            .fold(0u32, |sum, byte| sum.wrapping_add(u32::from(*byte)));
        let mut bytes = Vec::with_capacity(24 + self.payload.len());
        for word in [
            self.command,
            self.from,
            self.to,
            self.payload.len() as u32,
            sum,
            !self.command,
        ] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(&self.payload);
        socket.write_all(&bytes).await?;
        socket.flush().await
    }
}

/// The daemon's end of a stream, as the reader of the connection sees it.
struct End {
    /// Told the daemon's number for the stream when it opens.
    opened: Option<oneshot::Sender<u32>>,
    /// The daemon's number for the stream, once it is open.
    remote: Option<u32>,
    /// Told that the daemon took the last write.
    taken: mpsc::Sender<()>,
    data: mpsc::Sender<Vec<u8>>,
}

/// Our end of a stream: what [`End`] sends to.
struct Inbox {
    taken: mpsc::Receiver<()>,
    data: mpsc::Receiver<Vec<u8>>,
}

#[derive(Default)]
struct Streams {
    last: u32,
    open: HashMap<u32, End>,
    reversed: HashMap<u16, Arrivals>,
    closed: bool,
    /// Whether it was the daemon that ended the connection, and its rules with it.
    ended_by_daemon: bool,
}

impl Streams {
    fn add(&mut self, opened: Option<oneshot::Sender<u32>>, remote: Option<u32>) -> (u32, Inbox) {
        // Zero is no stream, and a number still in use is not given twice.
        loop {
            self.last = self.last.wrapping_add(1);
            if self.last != 0 && !self.open.contains_key(&self.last) {
                break;
            }
        }
        // The daemon has one write under way in each stream, and so have we.
        let (taken, taken_inbox) = mpsc::channel(1);
        let (data, data_inbox) = mpsc::channel(1);
        self.open.insert(
            self.last,
            End {
                opened,
                remote,
                taken,
                data,
            },
        );
        let inbox = Inbox {
            taken: taken_inbox,
            data: data_inbox,
        };
        (self.last, inbox)
    }
}

/// One connection to the daemon and the streams on it. Dropping it closes them all.
struct Link {
    shared: Arc<Shared>,
    _close: DropGuard,
}

struct Shared {
    streams: Mutex<Streams>,
    /// Holds [`MAX_QUEUED`] packets.
    out: mpsc::Sender<Packet>,
    max_payload: usize,
    /// Ends the connection.
    closed: CancellationToken,
}

impl Shared {
    fn streams(&self) -> MutexGuard<'_, Streams> {
        self.streams
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Queue `packet`. Never waits, so that the reader cannot wait for the writer while the daemon
    /// waits for the reader. A daemon that keeps sending and does not read fills the queue with
    /// refusals of what nobody asked for, and loses the connection.
    fn send(&self, packet: Packet) {
        if let Err(mpsc::error::TrySendError::Full(_)) = self.out.try_send(packet) {
            self.closed.cancel();
        }
    }
}

impl Link {
    fn start(adb: AdbSocket) -> Self {
        let (out, mut packets) = mpsc::channel::<Packet>(MAX_QUEUED);
        let closed = CancellationToken::new();
        let shared = Arc::new(Shared {
            streams: Mutex::default(),
            out,
            max_payload: adb.max_payload.clamp(1, STREAM_BUFFER),
            closed: closed.clone(),
        });
        let (mut reader, mut writer) = tokio::io::split(adb.socket);
        let reading = shared.clone();
        tokio::spawn(async move {
            let write = async {
                while let Some(packet) = packets.recv().await {
                    if packet.write(&mut writer).await.is_err() {
                        break;
                    }
                }
            };
            let read = async {
                loop {
                    match Packet::read(&mut reader).await {
                        Ok(packet) => received(&reading, packet),
                        // Tether leaves a daemon that does not speak adb.
                        Err(error) => break error.kind() != io::ErrorKind::InvalidData,
                    }
                }
            };
            let ended_by_daemon = tokio::select! {
                () = reading.closed.cancelled() => false,
                () = write => true,
                ended = read => ended,
            };
            // Dropping their ends closes the streams, and tells each rule that it is over.
            let mut streams = reading.streams();
            streams.closed = true;
            streams.ended_by_daemon = ended_by_daemon;
            streams.open.clear();
            streams.reversed.clear();
            drop(streams);
            reading.closed.cancel();
        });
        Self {
            shared,
            _close: closed.drop_guard(),
        }
    }

    fn is_closed(&self) -> bool {
        self.shared.closed.is_cancelled()
    }

    /// Whether the daemon ended the connection. When Tether did, only the daemon can say whether
    /// the rules are gone.
    fn ended_by_daemon(&self) -> bool {
        self.streams().ended_by_daemon
    }

    fn streams(&self) -> MutexGuard<'_, Streams> {
        self.shared.streams()
    }

    /// Open a stream to `service`. The future gives None when the daemon refuses it or the
    /// connection ends, and needs this connection no longer than that.
    fn open(&self, service: &str) -> impl Future<Output = Option<DuplexStream>> + Send + use<> {
        let shared = self.shared.clone();
        let payload = [service.as_bytes(), b"\0"].concat();
        async move {
            let (opened, remote) = oneshot::channel();
            let (local, inbox) = {
                let mut streams = shared.streams();
                if streams.closed {
                    return None;
                }
                streams.add(Some(opened), None)
            };
            let mut waiting = Waiting {
                shared: shared.clone(),
                local: Some(local),
            };
            shared.send(Packet {
                payload,
                ..Packet::new(OPEN, local, 0)
            });
            let remote = remote.await.ok()?;
            waiting.local = None;
            let (ours, theirs) = tokio::io::duplex(STREAM_BUFFER);
            tokio::spawn(pump(shared, theirs, local, remote, inbox));
            Some(ours)
        }
    }

    /// Ask `service` and read its whole reply. None when it did not come within `limit`. Like
    /// [`Self::open`], the future needs this connection no longer than its answer.
    fn ask(
        &self,
        service: &str,
        limit: Duration,
    ) -> impl Future<Output = Option<Vec<u8>>> + Send + use<> {
        let open = self.open(service);
        async move {
            tokio::time::timeout(limit, async {
                let mut reply = Vec::new();
                open.await?
                    .take(MAX_REPLY)
                    .read_to_end(&mut reply)
                    .await
                    .ok()?;
                Some(reply)
            })
            .await
            .ok()?
        }
    }
}

/// A stream that was asked for. Dropped before somebody takes it up, it is forgotten and, if the
/// daemon opened it already, closed.
struct Waiting {
    shared: Arc<Shared>,
    local: Option<u32>,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let Some(local) = self.local else {
            return;
        };
        let end = self.shared.streams().open.remove(&local);
        if let Some(remote) = end.and_then(|end| end.remote) {
            self.shared.send(Packet::new(CLOSE, local, remote));
        }
    }
}

/// Take in one packet of the daemon. Never waits.
fn received(shared: &Arc<Shared>, packet: Packet) {
    let Packet {
        command,
        from: remote,
        to: local,
        payload,
    } = packet;
    let mut streams = shared.streams();
    match command {
        OPEN => {
            let port = std::str::from_utf8(&payload)
                .ok()
                .and_then(|name| name.trim_end_matches('\0').strip_prefix("tether:"))
                .and_then(|port| port.parse::<u16>().ok());
            // A hold that has a rule for it and room takes the connection.
            let room = port
                .and_then(|port| streams.reversed.get(&port))
                .and_then(|arrivals| arrivals.clone().try_reserve_owned().ok());
            let Some(room) = room else {
                shared.send(Packet::new(CLOSE, 0, remote));
                return;
            };
            let (local, inbox) = streams.add(None, Some(remote));
            drop(streams);
            let (ours, theirs) = tokio::io::duplex(STREAM_BUFFER);
            shared.send(Packet::new(OKAY, local, remote));
            tokio::spawn(pump(shared.clone(), theirs, local, remote, inbox));
            room.send(Box::new(ours));
        }
        OKAY => {
            let Some(end) = streams.open.get_mut(&local) else {
                // The stream opened after nobody waited for it any more.
                shared.send(Packet::new(CLOSE, local, remote));
                return;
            };
            match end.opened.take() {
                // One that nobody waits for any more is closed by its [`Waiting`].
                Some(opened) => {
                    end.remote = Some(remote);
                    let _ = opened.send(remote);
                }
                None => {
                    let _ = end.taken.try_send(());
                }
            }
        }
        WRITE => {
            let refused = match streams.open.get(&local) {
                Some(end) => end.data.try_send(payload).is_err(),
                None => true,
            };
            if refused {
                // The stream is gone, or the daemon sent more than it was told to.
                streams.open.remove(&local);
                shared.send(Packet::new(CLOSE, local, remote));
            }
        }
        CLOSE => {
            streams.open.remove(&local);
        }
        _ => {}
    }
}

/// Move the bytes of one stream between `io` and the daemon until either side closes. A stream of
/// adb has no half close: when one side ends, both do, after what the daemon sent is delivered.
async fn pump(shared: Arc<Shared>, io: DuplexStream, local: u32, remote: u32, inbox: Inbox) {
    let Inbox {
        mut taken,
        mut data,
    } = inbox;
    let (mut read, mut write) = tokio::io::split(io);
    let to_device = async {
        let mut buffer = vec![0; shared.max_payload];
        while let Ok(count @ 1..) = read.read(&mut buffer).await {
            shared.send(Packet {
                payload: buffer[..count].to_vec(),
                ..Packet::new(WRITE, local, remote)
            });
            if taken.recv().await.is_none() {
                // The daemon closed the stream; what it sent before is still on its way.
                std::future::pending::<()>().await;
            }
        }
    };
    let from_device = async {
        while let Some(bytes) = data.recv().await {
            if write.write_all(&bytes).await.is_err() {
                break;
            }
            // Only now may the daemon send more, so a slow reader holds back its own stream.
            shared.send(Packet::new(OKAY, local, remote));
        }
        let _ = write.shutdown().await;
    };
    tokio::select! {
        () = to_device => {}
        () = from_device => {}
    }
    if shared.streams().open.remove(&local).is_some() {
        shared.send(Packet::new(CLOSE, local, remote));
    }
}

#[cfg(test)]
mod tests;
