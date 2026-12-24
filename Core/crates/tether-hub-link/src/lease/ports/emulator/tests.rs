//! The ports of an emulator, against an adb daemon made for the test.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::*;

/// What every connection to the daemon shares.
#[derive(Default)]
struct Daemon {
    /// Reversed ports: where each leads, and the connection that asked for it.
    rules: Mutex<HashMap<u16, (String, usize)>>,
    connections: Mutex<HashMap<usize, mpsc::UnboundedSender<Packet>>>,
    dialled: AtomicUsize,
    /// Rules outlive their connection.
    leaks: AtomicBool,
    /// Requests get no answer.
    silent: AtomicBool,
    /// Every service it was asked for.
    services: Mutex<Vec<String>>,
    /// What it prints for its properties, when not that all are empty.
    properties: Mutex<Option<String>>,
    /// What the test's app heard, by the daemon's number of its stream.
    heard: Mutex<HashMap<u32, Vec<u8>>>,
    /// Writes of the daemon the client took.
    taken: AtomicUsize,
}

/// What the daemon says about its device.
const BANNER: &[u8] = b"device::ro.product.name=sdk phone;ro.product.model=Test;\
    ro.product.device=emu64a;features=shell_v2,cmd,delayed_ack,track_app,abb_exec\0";

struct Dial(Arc<Daemon>);

#[async_trait::async_trait]
impl AdbDial for Dial {
    async fn dial(&self) -> Option<AdbSocket> {
        let daemon = self.0.clone();
        let id = daemon.dialled.fetch_add(1, Ordering::SeqCst);
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (out, packets) = mpsc::unbounded_channel();
        daemon.connections.lock().unwrap().insert(id, out);
        tokio::spawn(daemon.serve(id, theirs, packets));
        Some(AdbSocket {
            socket: Box::new(ours),
            max_payload: 4096,
            banner: BANNER.to_vec(),
        })
    }
}

impl Daemon {
    async fn serve(
        self: Arc<Self>,
        id: usize,
        socket: DuplexStream,
        mut packets: mpsc::UnboundedReceiver<Packet>,
    ) {
        let (mut read, mut write) = tokio::io::split(socket);
        let writer = async {
            while let Some(packet) = packets.recv().await {
                packet.write(&mut write).await.unwrap();
            }
        };
        let reader = async {
            while let Ok(packet) = Packet::read(&mut read).await {
                self.take(id, packet);
            }
        };
        tokio::select! {
            () = writer => {}
            () = reader => {}
        }
        self.connections.lock().unwrap().remove(&id);
        if !self.leaks.load(Ordering::SeqCst) {
            self.rules.lock().unwrap().retain(|_, rule| rule.1 != id);
        }
    }

    fn take(&self, id: usize, packet: Packet) {
        let stream = packet.from;
        // The daemon's number of a stream it is asked for, apart from those the test opens.
        let own = stream + 1000;
        match packet.command {
            OPEN => {
                let service = String::from_utf8(packet.payload).unwrap();
                let service = service.trim_end_matches('\0');
                self.services.lock().unwrap().push(service.into());
                if service == "tcp:9000" {
                    self.send(id, Packet::new(OKAY, own, stream));
                    return;
                }
                if self.silent.load(Ordering::SeqCst) {
                    return;
                }
                match self.request(id, service) {
                    Some(reply) => {
                        self.send(id, Packet::new(OKAY, own, stream));
                        let payload = reply.into_bytes();
                        self.send(
                            id,
                            Packet {
                                payload,
                                ..Packet::new(WRITE, own, stream)
                            },
                        );
                        self.send(id, Packet::new(CLOSE, own, stream));
                    }
                    None => self.send(id, Packet::new(CLOSE, 0, stream)),
                }
            }
            // A server on the device that echoes, and the apps the test plays.
            WRITE => {
                self.send(id, Packet::new(OKAY, packet.to, stream));
                if packet.to > 1000 {
                    self.send(
                        id,
                        Packet {
                            payload: packet.payload,
                            ..Packet::new(WRITE, packet.to, stream)
                        },
                    );
                } else {
                    let mut heard = self.heard.lock().unwrap();
                    heard.entry(packet.to).or_default().extend(packet.payload);
                }
            }
            OKAY => {
                self.taken.fetch_add(1, Ordering::SeqCst);
            }
            _ => {}
        }
    }

    /// The reply to `service`, or None for a stream it refuses.
    fn request(&self, id: usize, service: &str) -> Option<String> {
        if service == adb_properties() {
            let printed = self.properties.lock().unwrap().clone();
            return Some(printed.unwrap_or_else(|| properties(["", "", "", ""])));
        }
        let mut rules = self.rules.lock().unwrap();
        if let Some(rule) = service.strip_prefix("reverse:forward:norebind:tcp:") {
            let (port, to) = rule.split_once(';').unwrap();
            let port = port.parse().unwrap();
            if rules.contains_key(&port) {
                let message = "cannot rebind existing socket";
                return Some(format!("FAIL{:04x}{message}", message.len()));
            }
            rules.insert(port, (to.into(), id));
            return Some("OKAY".into());
        }
        if let Some(port) = service.strip_prefix("reverse:killforward:tcp:") {
            rules.remove(&port.parse().unwrap());
            return Some("OKAY".into());
        }
        if service == "reverse:list-forward" {
            let list: String = rules
                .iter()
                .map(|(port, (to, _))| format!("host-1 tcp:{port} {to}\n"))
                .collect();
            return Some(format!("{:04x}{list}", list.len()));
        }
        None
    }

    fn send(&self, id: usize, packet: Packet) {
        if let Some(out) = self.connections.lock().unwrap().get(&id) {
            let _ = out.send(packet);
        }
    }

    /// An app connects to a reversed port, on the daemon's stream `number`.
    fn arrive(&self, port: u16, number: u32) {
        let (to, id) = self.rules.lock().unwrap()[&port].clone();
        self.send(
            id,
            Packet {
                payload: [to.as_bytes(), b"\0"].concat(),
                ..Packet::new(OPEN, number, 0)
            },
        );
    }

    /// The app on stream `number` of connection 0 sends `payload` to the client's `stream`.
    fn say(&self, number: u32, stream: u32, payload: &[u8]) {
        self.send(
            0,
            Packet {
                payload: payload.to_vec(),
                ..Packet::new(WRITE, number, stream)
            },
        );
    }

    fn ports(&self) -> Vec<u16> {
        self.rules.lock().unwrap().keys().copied().collect()
    }

    /// Whether it was asked for a connection to `port` of the device.
    fn was_asked_for(&self, port: u16) -> bool {
        let services = self.services.lock().unwrap();
        services.contains(&format!("tcp:{port}"))
    }
}

/// What a daemon prints for [`ADB_PROPERTIES`] with these values.
fn properties(values: [&str; 4]) -> String {
    format!("{}\nend\n", values.join("\n"))
}

fn emulator() -> (Emulator, Arc<Daemon>) {
    let daemon = Arc::new(Daemon::default());
    (Emulator::with_dial(Arc::new(Dial(daemon.clone()))), daemon)
}

/// Let the tasks of the connection do what they can. The clock of these tests is paused, so it
/// takes no time.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(1)).await;
}

#[tokio::test(start_paused = true)]
async fn a_reversed_port_carries_the_apps_connections_and_goes_when_it_ends() {
    let (emulator, daemon) = emulator();
    let (arrivals, mut arriving) = mpsc::channel(8);
    emulator.reverse(8081, arrivals).await.unwrap();
    assert_eq!(daemon.ports(), [8081]);
    daemon.arrive(8081, 7);
    let mut connection = arriving.recv().await.unwrap();
    // The request was stream 1 of the client, so the connection is its second.
    daemon.say(7, 2, b"ping");
    let mut read = [0; 4];
    connection.read_exact(&mut read).await.unwrap();
    assert_eq!(&read, b"ping");
    connection.write_all(&[b'x'; 10_000]).await.unwrap();
    settle().await;
    assert_eq!(daemon.heard.lock().unwrap()[&7].len(), 10_000);
    emulator.end_reverse(8081).await.unwrap();
    assert!(daemon.ports().is_empty());
    assert!(emulator.close().await);
}

#[tokio::test(start_paused = true)]
async fn a_port_with_somebody_elses_rule_is_refused_and_left_alone() {
    let (emulator, daemon) = emulator();
    let other = ("tcp:3000".to_owned(), 99);
    daemon.rules.lock().unwrap().insert(8081, other.clone());
    let (arrivals, mut arriving) = mpsc::channel(8);
    assert_eq!(emulator.reverse(8081, arrivals).await, Err(Code::PortInUse));
    assert!(arriving.recv().await.is_none());
    emulator.end_reverse(8081).await.unwrap();
    assert!(emulator.close().await);
    assert_eq!(daemon.rules.lock().unwrap()[&8081], other);
}

#[tokio::test(start_paused = true)]
async fn closing_makes_sure_that_no_rule_is_left() {
    let (emulator, daemon) = emulator();
    for port in [8081, 8082] {
        emulator.reverse(port, mpsc::channel(8).0).await.unwrap();
    }
    daemon.leaks.store(true, Ordering::SeqCst);
    assert!(!emulator.close().await, "the daemon still lists them");
    // Asked again once they are gone.
    daemon.rules.lock().unwrap().clear();
    assert!(emulator.close().await);
    let dialled = daemon.dialled.load(Ordering::SeqCst);
    assert!(emulator.close().await);
    assert_eq!(daemon.dialled.load(Ordering::SeqCst), dialled);
}

#[tokio::test(start_paused = true)]
async fn a_request_without_an_answer_takes_the_connection_with_it() {
    let (emulator, daemon) = emulator();
    let (arrivals, _arriving) = mpsc::channel(8);
    daemon.silent.store(true, Ordering::SeqCst);
    assert_eq!(
        emulator.reverse(8081, arrivals).await,
        Err(Code::DeviceFailed)
    );
    assert!(!daemon.connections.lock().unwrap().contains_key(&0));
    assert!(!emulator.close().await, "nobody said that the rule is gone");
    daemon.silent.store(false, Ordering::SeqCst);
    assert!(emulator.close().await);
}

#[tokio::test(start_paused = true)]
async fn a_forwarded_connection_reaches_the_devices_server() {
    let (emulator, _daemon) = emulator();
    let mut connection = emulator.connect(9000).await.ok().unwrap();
    connection.write_all(b"hello").await.unwrap();
    let mut read = [0; 5];
    connection.read_exact(&mut read).await.unwrap();
    assert_eq!(&read, b"hello");
    assert_eq!(
        emulator.connect(9001).await.err(),
        Some(Code::NothingListening)
    );
}

#[tokio::test(start_paused = true)]
async fn a_slow_reader_holds_back_only_its_own_stream() {
    let (emulator, daemon) = emulator();
    let (arrivals, mut arriving) = mpsc::channel(8);
    emulator.reverse(8081, arrivals).await.unwrap();
    settle().await;
    daemon.arrive(8081, 7);
    let mut slow = arriving.recv().await.unwrap();
    daemon.arrive(8081, 8);
    let mut fast = arriving.recv().await.unwrap();
    settle().await;
    let before = daemon.taken.load(Ordering::SeqCst);
    // More than the stream holds: the daemon hears of it only when the reader took it.
    daemon.say(7, 2, &vec![1; STREAM_BUFFER + 1]);
    settle().await;
    assert_eq!(daemon.taken.load(Ordering::SeqCst), before);
    daemon.say(8, 3, b"ping");
    let mut read = [0; 4];
    fast.read_exact(&mut read).await.unwrap();
    settle().await;
    assert_eq!(daemon.taken.load(Ordering::SeqCst), before + 1);
    let mut rest = vec![0; STREAM_BUFFER + 1];
    slow.read_exact(&mut rest).await.unwrap();
    settle().await;
    assert_eq!(daemon.taken.load(Ordering::SeqCst), before + 2);
}

#[tokio::test(start_paused = true)]
async fn rules_end_when_the_daemon_ends_the_connection() {
    let (emulator, daemon) = emulator();
    let (arrivals, mut arriving) = mpsc::channel(8);
    emulator.reverse(8081, arrivals).await.unwrap();
    daemon.connections.lock().unwrap().clear();
    assert!(arriving.recv().await.is_none(), "the hold hears of it");
    // The next rule has a connection of its own.
    emulator.reverse(8081, mpsc::channel(8).0).await.unwrap();
    assert_eq!(daemon.ports(), [8081]);
    assert!(emulator.close().await);
    assert!(daemon.ports().is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_daemons_own_ports_are_not_forwarded() {
    let (emulator, daemon) = emulator();
    let refused = async |port: u16, code: Code| {
        assert_eq!(emulator.check_forward(port).await, Err(code), "{port}");
        assert_eq!(emulator.connect(port).await.err(), Some(code), "{port}");
        assert!(!daemon.was_asked_for(port), "{port}");
    };
    refused(5555, Code::AdbPort).await;
    assert_eq!(emulator.check_forward(9000).await, Ok(()));
    for values in [
        ["", "9000", "", ""],
        ["", "0", "9000", ""],
        ["", "-1", "", "9000"],
        ["tcp:5555,vsock:9000", "", "", ""],
    ] {
        *daemon.properties.lock().unwrap() = Some(properties(values));
        refused(9000, Code::AdbPort).await;
        refused(5555, Code::AdbPort).await;
    }
    // One that does not tell its ports, or not all of them, gets no connection.
    for printed in [
        "",
        "\n\n\n\n",
        "\n\nend\n",
        "getprop: not found\n\n\n\nend\n",
    ] {
        *daemon.properties.lock().unwrap() = Some(printed.into());
        refused(9000, Code::DeviceFailed).await;
    }
    *daemon.properties.lock().unwrap() = None;
    daemon.silent.store(true, Ordering::SeqCst);
    refused(9000, Code::DeviceFailed).await;
    daemon.silent.store(false, Ordering::SeqCst);
    assert!(emulator.connect(9000).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_later_request_does_not_hide_a_rule_that_may_be_left() {
    let (emulator, daemon) = emulator();
    emulator.reverse(8081, mpsc::channel(8).0).await.unwrap();
    daemon.silent.store(true, Ordering::SeqCst);
    assert_eq!(emulator.end_reverse(8081).await, Err(Code::DeviceFailed));
    // The daemon would open this one, but does not say whether the rule is gone.
    let refused = emulator.connect(9000).await.err();
    assert_eq!(refused, Some(Code::DeviceFailed));
    assert!(!daemon.was_asked_for(9000));
    assert!(!emulator.close().await);
    daemon.silent.store(false, Ordering::SeqCst);
    assert!(emulator.close().await);
}

#[tokio::test(start_paused = true)]
async fn requests_go_on_once_the_daemon_says_that_an_old_rule_is_gone() {
    let (emulator, daemon) = emulator();
    emulator.reverse(8081, mpsc::channel(8).0).await.unwrap();
    daemon.silent.store(true, Ordering::SeqCst);
    assert_eq!(emulator.end_reverse(8081).await, Err(Code::DeviceFailed));
    daemon.silent.store(false, Ordering::SeqCst);
    emulator.reverse(8081, mpsc::channel(8).0).await.unwrap();
    assert_eq!(daemon.ports(), [8081]);
}

#[tokio::test(start_paused = true)]
async fn no_rule_opens_after_the_hold_ended() {
    let (emulator, daemon) = emulator();
    emulator.reverse(8081, mpsc::channel(8).0).await.unwrap();
    assert!(emulator.close().await);
    let dialled = daemon.dialled.load(Ordering::SeqCst);
    let late = emulator.reverse(8082, mpsc::channel(8).0).await;
    assert_eq!(late, Err(Code::Ended));
    assert_eq!(emulator.connect(9000).await.err(), Some(Code::Ended));
    assert_eq!(daemon.dialled.load(Ordering::SeqCst), dialled);
    assert!(daemon.ports().is_empty());
}

#[tokio::test]
async fn a_daemon_that_floods_and_does_not_read_loses_the_connection() {
    let (ours, mut theirs) = tokio::io::duplex(256);
    let link = Link::start(AdbSocket {
        socket: Box::new(ours),
        max_payload: 4096,
        banner: Vec::new(),
    });
    assert_eq!(link.shared.out.max_capacity(), MAX_QUEUED);
    let flood = async {
        // Connections to a port without a rule: each is answered with a refusal.
        for number in 1.. {
            let open = Packet {
                payload: b"tether:9\0".to_vec(),
                ..Packet::new(OPEN, number, 0)
            };
            if open.write(&mut theirs).await.is_err() {
                return number as usize;
            }
        }
        unreachable!()
    };
    let sent = tokio::time::timeout(Duration::from_secs(10), flood)
        .await
        .expect("the connection ends");
    assert!((MAX_QUEUED..2 * MAX_QUEUED).contains(&sent), "{sent}");
    assert!(link.is_closed());
    assert!(!link.ended_by_daemon(), "its rules may still be there");
}

// MARK: Signing in

/// An emulator on `ports`, one for each time it is asked, whose key turns a token around.
struct Login(Mutex<Vec<u16>>);

#[async_trait::async_trait]
impl AdbLogin for Login {
    async fn port(&self) -> Option<u16> {
        self.0.lock().unwrap().pop()
    }

    async fn sign(&self, mut token: Vec<u8>) -> Option<Vec<u8>> {
        token.reverse();
        Some(token)
    }
}

/// A daemon that asks for a signature `asks` times, then greets.
async fn greet(mut socket: impl AsyncRead + AsyncWrite + Unpin, asks: usize) -> io::Result<()> {
    let hello = Packet::read(&mut socket).await?;
    assert_eq!((hello.command, hello.from), (CONNECT, VERSION));
    for _ in 0..asks {
        let ask = Packet {
            payload: b"token".to_vec(),
            ..Packet::new(AUTH, TOKEN, 0)
        };
        ask.write(&mut socket).await?;
        let answer = Packet::read(&mut socket).await?;
        assert_eq!((answer.command, answer.from), (AUTH, SIGNATURE));
        assert_eq!(answer.payload, b"nekot");
    }
    let welcome = Packet {
        payload: b"device::".to_vec(),
        ..Packet::new(CONNECT, VERSION, 4096)
    };
    welcome.write(&mut socket).await?;
    // Stay until the client leaves.
    let _ = Packet::read(&mut socket).await;
    Ok(())
}

#[tokio::test]
async fn signs_in_with_the_macs_key_once() {
    let login = Login(Mutex::default());
    for (asks, welcome) in [(0, true), (1, true), (2, false)] {
        let (ours, theirs) = tokio::io::duplex(4096);
        let daemon = tokio::spawn(greet(theirs, asks));
        let adb = sign_in(Box::new(ours), &login).await;
        assert_eq!(
            adb.map(|adb| (adb.max_payload, adb.banner)),
            welcome.then(|| (4096, b"device::".to_vec()))
        );
        let _ = daemon.await.unwrap();
    }
}

#[tokio::test]
async fn a_port_that_went_to_another_emulator_is_not_used() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(greet(socket, 1));
        }
    });
    let dial = |ports: Vec<u16>| async move {
        let login = Arc::new(Login(Mutex::new(ports)));
        Loopback(login).dial().await.is_some()
    };
    assert!(dial(vec![port, port]).await);
    assert!(!dial(vec![port + 1, port]).await, "it moved");
    assert!(!dial(vec![port]).await, "it stopped");
    assert!(!dial(vec![]).await);
}

// MARK: The services of adb

#[tokio::test(start_paused = true)]
async fn services_share_a_connection_that_has_no_rules() {
    let daemon = Arc::new(Daemon::default());
    let adb = EmulatorAdb::with_dial(Arc::new(Dial(daemon.clone())));
    let about = adb.about().await.unwrap();
    assert_eq!(about.product, "sdk_phone");
    assert_eq!(about.features, ["shell_v2", "cmd", "abb_exec"]);
    let mut echo = adb.open("tcp:9000").await.ok().unwrap();
    echo.write_all(b"hello").await.unwrap();
    let mut read = [0; 5];
    echo.read_exact(&mut read).await.unwrap();
    assert_eq!(&read, b"hello");
    // The daemon refuses one, and the others go on.
    let refused = adb.open("shell:unknown").await.err();
    assert_eq!(refused, Some(Code::DeviceFailed));
    echo.write_all(b"still").await.unwrap();
    echo.read_exact(&mut read).await.unwrap();
    assert_eq!(&read, b"still");
    assert_eq!(daemon.dialled.load(Ordering::SeqCst), 1);
    // A connection the daemon wants to open here leads nowhere.
    let rule = ("tether:8081".to_owned(), 0);
    daemon.rules.lock().unwrap().insert(8081, rule);
    daemon.arrive(8081, 7);
    settle().await;
    assert!(daemon.heard.lock().unwrap().is_empty());
    let long = "a".repeat(4096);
    assert_eq!(adb.open(&long).await.err(), Some(Code::DeviceFailed));
    assert!(!daemon.services.lock().unwrap().contains(&long));
}

#[tokio::test(start_paused = true)]
async fn services_open_again_after_the_device_restarted_and_not_after_the_hold() {
    let daemon = Arc::new(Daemon::default());
    let adb = EmulatorAdb::with_dial(Arc::new(Dial(daemon.clone())));
    let mut echo = adb.open("tcp:9000").await.ok().unwrap();
    daemon.connections.lock().unwrap().clear();
    assert_eq!(echo.read(&mut [0]).await.unwrap(), 0);
    let mut echo = adb.open("tcp:9000").await.ok().unwrap();
    assert_eq!(daemon.dialled.load(Ordering::SeqCst), 2);
    adb.close().await;
    assert_eq!(echo.read(&mut [0]).await.unwrap(), 0);
    assert_eq!(adb.open("tcp:9000").await.err(), Some(Code::Ended));
    assert_eq!(adb.about().await.err(), Some(Code::Ended));
    assert_eq!(daemon.dialled.load(Ordering::SeqCst), 2);
}
