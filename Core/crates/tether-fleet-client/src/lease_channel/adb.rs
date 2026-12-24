//! adb of a held emulator, from the client's side: an adb server for the tools on this machine
//! that knows one device.
//!
//! `adb`, Gradle, Maestro and Appium speak to an adb server on localhost. The endpoint here
//! answers what they ask a server itself, always with the one held device, and hands what they ask
//! of the device to the Mac ([`Head::Adb`]), which decides what passes. `adb forward` and
//! `adb reverse` become port rules of the hold ([`super::ports`]) and need its ports.
//!
//! What would reach beyond the hold does not exist here: other devices, connecting or pairing
//! one, and stopping the server. The endpoint listens on this machine's loopback interface, where
//! every program and user of this machine can use it, as with any adb server, and ends with the
//! channel.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tether_hub_link::lease::adb::relay;
use tether_hub_link::lease::{
    AdbAbout, Code, Feature, Head, MAX_ADB_SERVICE, MAX_ADB_SERVICES, MAX_HEAD, NO_ADB, NO_PORTS,
    mux,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use super::ports::{Direction, Rule, listeners};
use super::{ChannelError, LeaseChannel, Line};

/// The version of the adb server protocol. A client of another version asks the server to end.
const SERVER_VERSION: &str = "0029";
/// The number adb gives a connected device; there is one.
const TRANSPORT: u64 = 1;
/// The most connections of tools at once: every service a hold may run, and as many that only
/// ask the endpoint or watch its list.
const MAX_CLIENTS: usize = 2 * MAX_ADB_SERVICES;
/// How long a connection may take to say what it wants.
const REQUEST_LIMIT: Duration = Duration::from_secs(30);

const ONE_DEVICE: &str = "This adb endpoint has only the device held through Tether. Use the serial it was given, or none.";
const NOT_HERE: &str = "This adb endpoint serves one device held through Tether, until the hold ends. It cannot be stopped, connected to another device or paired.";
const TCP_ONLY: &str = "Tether forwards and reverses TCP ports only, written tcp:PORT.";
const TOO_LONG: &str = "This adb command is too long: Tether passes on at most 16 KiB.";
const CHANNEL_ENDED: &str = "The channel to the held device ended. Ask for adb again.";

/// How long a program that only has the endpoint's address waits for it, for each step.
const ANSWER_LIMIT: Duration = Duration::from_secs(2);

/// Where the tools of this machine find the held device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Endpoint {
    /// The port of the adb server on this machine's `127.0.0.1`.
    pub port: u16,
    /// The device's serial there. It names the port, so that it never matches another device of
    /// this machine, and so that no tool takes the device for an emulator of this machine, whose
    /// console it would look for on localhost.
    pub serial: String,
}

impl Endpoint {
    /// The variables that lead `adb` and the tools built on it here. With an address in
    /// `ADB_SERVER_SOCKET`, `adb` starts no server of its own once the endpoint is gone.
    pub fn environment(&self) -> [(&'static str, String); 3] {
        [
            ("ADB_SERVER_SOCKET", format!("tcp:127.0.0.1:{}", self.port)),
            ("ANDROID_ADB_SERVER_PORT", self.port.to_string()),
            ("ANDROID_SERIAL", self.serial.clone()),
        ]
    }

    /// Whether the endpoint still answers here, asked by a program that only has its address.
    /// Another program may have the port by now, so the list of devices has to name the serial.
    pub fn answers(&self) -> bool {
        use std::io::{Read, Write};
        let ask = || -> io::Result<String> {
            let address = (std::net::Ipv4Addr::LOCALHOST, self.port).into();
            let mut socket = std::net::TcpStream::connect_timeout(&address, ANSWER_LIMIT)?;
            socket.set_read_timeout(Some(ANSWER_LIMIT))?;
            socket.set_write_timeout(Some(ANSWER_LIMIT))?;
            socket.write_all(b"000chost:devices")?;
            let mut answer = String::new();
            socket.take(256).read_to_string(&mut answer)?;
            Ok(answer)
        };
        let list = format!("{}\tdevice\n", self.serial);
        ask().is_ok_and(|answer| answer == format!("OKAY{:04x}{list}", list.len()))
    }
}

/// The endpoint of a channel, once asked for.
pub(super) type Slot = tokio::sync::Mutex<Option<Endpoint>>;

impl LeaseChannel {
    /// Open an adb server for the held emulator on this machine, or name the one this channel
    /// has. It ends with the channel.
    pub async fn adb(&self) -> Result<Endpoint, ChannelError> {
        if !self.allow().contains(&Feature::Adb) {
            return Err(ChannelError::Answered {
                code: Code::NotAllowed,
                message: NO_ADB.into(),
            });
        }
        let mut slot = self.adb.lock().await;
        if let Some(endpoint) = &*slot {
            return Ok(endpoint.clone());
        }
        let answer = self
            .line
            .simple(Head::AdbDevice {})
            .await
            .map_err(ChannelError::read)?;
        let (port, listeners) = listeners(0).await?;
        let endpoint = Endpoint {
            port,
            serial: format!("tether-{port}"),
        };
        let server = Arc::new(Server {
            line: self.line.clone(),
            // The words are the device's; the Mac's filter is not relied on.
            about: answer.adb.unwrap_or_default().clean(),
            serial: endpoint.serial.clone(),
            clients: Arc::new(Semaphore::new(MAX_CLIENTS)),
        });
        for listener in listeners {
            tokio::spawn(server.clone().listen(listener));
        }
        *slot = Some(endpoint.clone());
        Ok(endpoint)
    }
}

impl Line {
    /// Open a service of the device's adb daemon. Raw bytes follow.
    async fn service(&self, name: &str) -> Result<mux::Stream, ChannelError> {
        let head = Head::Adb {
            service: name.into(),
        };
        // JSON writes some characters longer, the NUL between the arguments of `abb` six times.
        let written = serde_json::to_vec(&head).map_or(usize::MAX, |head| head.len());
        if name.len() > MAX_ADB_SERVICE || written > MAX_HEAD {
            return Err(ChannelError::Local(TOO_LONG.into()));
        }
        let (stream, answer) = self
            .ask(&head)
            .await
            .map_err(|_| ChannelError::Local(CHANNEL_ENDED.into()))?;
        match answer.code {
            Code::Ok => Ok(stream),
            _ => Err(ChannelError::answered(answer)),
        }
    }
}

/// What a tool hears before its connection closes or goes on.
enum Reply {
    /// The answer to a question, after which the connection closes.
    Text(String),
    /// Done, after which the connection closes: a second `OKAY`, and the port that was chosen.
    Done(Option<u16>),
    /// The device is chosen; its request follows on this connection. `tport` also hears its
    /// number.
    Chosen { number: bool },
    /// The list of devices, which stays the same until the connection ends.
    Follow(String),
}

/// A string as the protocol writes it: its length in four hexadecimal digits, then its bytes.
fn counted(text: &str) -> String {
    format!("{:04x}{text}", text.len())
}

/// The adb server of one channel.
struct Server {
    line: Line,
    about: AdbAbout,
    serial: String,
    clients: Arc<Semaphore>,
}

impl Server {
    async fn listen(self: Arc<Self>, listener: TcpListener) {
        let mut clients = JoinSet::new();
        let accept = async {
            loop {
                while clients.try_join_next().is_some() {}
                let Ok((client, _)) = listener.accept().await else {
                    // This process has no descriptor left, or the tool left already.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let Ok(permit) = self.clients.clone().try_acquire_owned() else {
                    continue;
                };
                let server = self.clone();
                clients.spawn(async move {
                    let _permit = permit;
                    let _ = client.set_nodelay(true);
                    let _ = server.serve(client).await;
                });
            }
        };
        tokio::select! {
            () = self.line.closed.cancelled() => {}
            () = accept => {}
        }
    }

    /// Serve one connection. A tool that does not speak the protocol, such as a browser, is cut
    /// off without an answer.
    async fn serve(&self, mut client: TcpStream) -> io::Result<()> {
        let mut chosen = false;
        loop {
            let request = tokio::time::timeout(REQUEST_LIMIT, read_request(&mut client)).await??;
            let Ok(request) = String::from_utf8(request) else {
                return fail(&mut client, "Tether passes on adb commands in UTF-8 only.").await;
            };
            if request.starts_with("host:") || request.starts_with("host-") {
                match self.host(&request).await {
                    Ok(Reply::Chosen { number }) => {
                        client.write_all(b"OKAY").await?;
                        if number {
                            client.write_all(&TRANSPORT.to_le_bytes()).await?;
                        }
                        chosen = true;
                    }
                    Ok(Reply::Text(text)) => {
                        let answer = format!("OKAY{}", counted(&text));
                        return client.write_all(answer.as_bytes()).await;
                    }
                    Ok(Reply::Done(port)) => {
                        client.write_all(b"OKAY").await?;
                        return done(&mut client, port).await;
                    }
                    Ok(Reply::Follow(list)) => {
                        let answer = format!("OKAY{}", counted(&list));
                        client.write_all(answer.as_bytes()).await?;
                        // Nothing comes from the tool but its end.
                        let _ = client.read(&mut [0]).await;
                        return Ok(());
                    }
                    Err(why) => return fail(&mut client, &why).await,
                }
                continue;
            }
            if !chosen {
                return fail(&mut client, "Choose the device before a command for it.").await;
            }
            return self.device(client, &request).await;
        }
    }

    /// What a request to the device does, on the connection that chose it.
    async fn device(&self, mut client: TcpStream, request: &str) -> io::Result<()> {
        if let Some(rule) = request.strip_prefix("reverse:") {
            let result = self.rules(Direction::Reverse, rule).await;
            // The device's daemon answers these: the first word says that it was asked.
            client.write_all(b"OKAY").await?;
            return match result {
                Ok(Reply::Text(list)) => client.write_all(counted(&list).as_bytes()).await,
                Ok(Reply::Done(port)) => done(&mut client, port).await,
                Ok(_) => Ok(()),
                Err(why) => fail(&mut client, &why).await,
            };
        }
        let service = if request.starts_with("tcp:") && !self.line.allow.contains(&Feature::Ports) {
            Err(ChannelError::Answered {
                code: Code::NotAllowed,
                message: NO_PORTS.into(),
            })
        } else {
            self.line.service(request).await
        };
        match service {
            Ok(mut device) => {
                client.write_all(b"OKAY").await?;
                relay(&mut client, &mut device, self.line.stall).await;
                Ok(())
            }
            Err(why) => fail(&mut client, &why.to_string()).await,
        }
    }

    /// Answer a request to the server.
    async fn host(&self, request: &str) -> Result<Reply, String> {
        let request = self.addressed(request).ok_or(ONE_DEVICE)?;
        if let Some(device) = request.strip_prefix("tport:") {
            let ours = match device.split_once(':') {
                None => matches!(device, "any" | "local"),
                Some(("serial", serial)) => serial == self.serial,
                Some(_) => false,
            };
            return self.choose(ours, true);
        }
        if let Some(serial) = request.strip_prefix("transport:") {
            return self.choose(serial == self.serial, false);
        }
        if let Some(number) = request.strip_prefix("transport-id:") {
            return self.choose(number == TRANSPORT.to_string(), false);
        }
        if let Some(wanted) = request.strip_prefix("wait-for-") {
            return match wanted.split_once('-') {
                Some(("any" | "local", "device" | "any")) => Ok(Reply::Done(None)),
                Some(("usb", _)) => Err(ONE_DEVICE.into()),
                _ => {
                    Err("Tether's adb endpoint waits only for the held device to be ready.".into())
                }
            };
        }
        Ok(match request {
            "transport-any" | "transport-local" => return self.choose(true, false),
            "transport-usb" => return self.choose(false, false),
            "version" => Reply::Text(SERVER_VERSION.into()),
            "features" | "host-features" => Reply::Text(self.about.features.join(",")),
            "devices" => Reply::Text(self.list(false)),
            "devices-l" => Reply::Text(self.list(true)),
            "track-devices" => Reply::Follow(self.list(false)),
            "track-devices-l" => Reply::Follow(self.list(true)),
            "get-state" => Reply::Text("device".into()),
            "get-serialno" => Reply::Text(self.serial.clone()),
            "get-devpath" => Reply::Text("unknown".into()),
            _ if request.starts_with("forward:")
                || request.starts_with("killforward")
                || request == "list-forward" =>
            {
                return self.rules(Direction::Forward, request).await;
            }
            _ => return Err(NOT_HERE.into()),
        })
    }

    /// The request without the device it names, or None when that is not the held one.
    fn addressed<'a>(&self, request: &'a str) -> Option<&'a str> {
        if let Some(rest) = request.strip_prefix("host-serial:") {
            return rest.strip_prefix(&*self.serial)?.strip_prefix(':');
        }
        if let Some(rest) = request.strip_prefix("host-transport-id:") {
            return rest
                .strip_prefix(&*TRANSPORT.to_string())?
                .strip_prefix(':');
        }
        // `adb -e`, for an emulator; `adb -d`, for a device on USB, is not one of these.
        request
            .strip_prefix("host:")
            .or_else(|| request.strip_prefix("host-local:"))
    }

    fn choose(&self, ours: bool, number: bool) -> Result<Reply, String> {
        if ours {
            Ok(Reply::Chosen { number })
        } else {
            Err(ONE_DEVICE.into())
        }
    }

    fn list(&self, long: bool) -> String {
        let serial = &self.serial;
        if !long {
            return format!("{serial}\tdevice\n");
        }
        let mut line = format!("{serial:<22} device");
        let AdbAbout {
            product,
            model,
            device,
            ..
        } = &self.about;
        for (key, value) in [("product", product), ("model", model), ("device", device)] {
            if !value.is_empty() {
                line += &format!(" {key}:{value}");
            }
        }
        format!("{line} transport_id:{TRANSPORT}\n")
    }

    /// `forward:`, `killforward:`, `killforward-all` and `list-forward`, which adb writes the same
    /// way for both directions. The side that listens comes first. A rule that leads the device's
    /// traffic to the internet ([`Direction::Egress`]) is not adb's, and is not listed or ended.
    async fn rules(&self, direction: Direction, request: &str) -> Result<Reply, String> {
        let forward = direction == Direction::Forward;
        let open = || {
            let mut rules = self.line.rules();
            rules.retain(|rule| rule.open && rule.direction == direction);
            rules
        };
        // One side of an open rule, the one that listens.
        let listens = |rule: &Rule| {
            if forward {
                rule.local_port
            } else {
                rule.device_port
            }
        };
        if request == "list-forward" {
            let line = |rule: &Rule| {
                let (device, local) = (rule.device_port, rule.local_port);
                // A rule to another host was not made here, and holds its port all the same.
                let to = rule.target.clone().unwrap_or_else(|| local.to_string());
                if forward {
                    format!("{} tcp:{local} tcp:{device}\n", self.serial)
                } else {
                    format!("(reverse) tcp:{device} tcp:{to}\n")
                }
            };
            return Ok(Reply::Text(open().iter().map(line).collect()));
        }
        if request == "killforward-all" {
            for rule in open() {
                self.end(&rule).await?;
            }
            return Ok(Reply::Done(None));
        }
        if let Some(from) = request.strip_prefix("killforward:") {
            let port = tcp(from)?;
            let rule = open().into_iter().find(|rule| listens(rule) == port);
            let rule = rule.ok_or_else(|| format!("listener '{from}' not found"))?;
            self.end(&rule).await?;
            return Ok(Reply::Done(None));
        }
        let rule = request.strip_prefix("forward:").ok_or(TCP_ONLY)?;
        let (rebind, rule) = match rule.strip_prefix("norebind:") {
            Some(rule) => (false, rule),
            None => (true, rule),
        };
        let (from, to) = rule.split_once(';').ok_or(TCP_ONLY)?;
        let (from, to) = (tcp(from)?, tcp(to)?);
        let (device, local) = if forward { (to, from) } else { (from, to) };
        // As adb does: a new rule takes the place of the one that listens on the same port.
        if from != 0
            && let Some(rule) = open().iter().find(|rule| listens(rule) == from)
        {
            if !rebind {
                return Err("cannot rebind existing socket".into());
            }
            if rule.target.is_none() && (rule.device_port, rule.local_port) == (device, local) {
                return Ok(Reply::Done(None));
            }
            self.end(rule).await?;
        }
        let opened = if forward {
            // A port of the device has one rule. A tool that asks for any local port, as many do
            // on every run, gets the one that leads there.
            let there = open().into_iter().find(|rule| rule.device_port == device);
            match there {
                Some(rule) if from == 0 => Ok(rule),
                _ => self.line.forward(local, device).await,
            }
        } else {
            self.line.reverse(device, local).await
        };
        let rule = opened.map_err(|error| error.to_string())?;
        Ok(Reply::Done((from == 0).then_some(rule.local_port)))
    }

    async fn end(&self, rule: &Rule) -> Result<(), String> {
        let ended = self.line.end_rule(rule.direction, rule.device_port).await;
        ended.map_err(|error| error.to_string())
    }
}

/// The port of `tcp:<port>`, in digits alone.
fn tcp(side: &str) -> Result<u16, String> {
    side.strip_prefix("tcp:")
        .filter(|port| port.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|port| port.parse().ok())
        .ok_or_else(|| TCP_ONLY.into())
}

/// Read one request: its length in four hexadecimal digits, then its bytes.
async fn read_request(client: &mut (impl AsyncRead + Unpin)) -> io::Result<Vec<u8>> {
    let mut length = [0; 4];
    client.read_exact(&mut length).await?;
    let length = std::str::from_utf8(&length)
        .ok()
        .filter(|digits| digits.bytes().all(|digit| digit.is_ascii_hexdigit()))
        .and_then(|digits| usize::from_str_radix(digits, 16).ok())
        .filter(|length| *length > 0)
        .ok_or(io::ErrorKind::InvalidData)?;
    let mut request = vec![0; length];
    client.read_exact(&mut request).await?;
    Ok(request)
}

async fn done(client: &mut TcpStream, port: Option<u16>) -> io::Result<()> {
    let port = port.map(|port| counted(&port.to_string()));
    let answer = format!("OKAY{}", port.unwrap_or_default());
    client.write_all(answer.as_bytes()).await
}

async fn fail(client: &mut TcpStream, why: &str) -> io::Result<()> {
    let answer = format!("FAIL{}", counted(why));
    client.write_all(answer.as_bytes()).await
}
