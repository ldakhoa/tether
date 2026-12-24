//! Port rules from the client's side, with real loopback sockets on this machine and a device
//! made for the test.

use std::collections::HashMap;
use std::sync::Mutex;

use tether_hub_link::lease::MAX_CONNECTIONS;
use tether_hub_link::lease::ports::{Arrivals, CONNECTIONS_BUSY, PortDevice, Ports};
use tether_hub_link::lease::scope::Io;
use tokio::io::DuplexStream;
use tokio::net::{TcpListener, TcpStream};

use super::super::ports::{Direction, Rule};
use super::*;

/// A device whose one server echoes, and whose reversed ports the test connects to.
#[derive(Default)]
struct Ported {
    reversed: Mutex<HashMap<u16, Arrivals>>,
    listens: AtomicBool,
}

#[async_trait::async_trait]
impl PortDevice for Ported {
    async fn reverse(&self, port: u16, arrivals: Arrivals) -> Result<(), Code> {
        if port == 9999 {
            return Err(Code::PortInUse);
        }
        self.reversed.lock().unwrap().insert(port, arrivals);
        Ok(())
    }

    async fn end_reverse(&self, port: u16) -> Result<(), Code> {
        self.reversed.lock().unwrap().remove(&port);
        Ok(())
    }

    async fn check_forward(&self, _port: u16) -> Result<(), Code> {
        Ok(())
    }

    async fn connect(&self, _port: u16) -> Result<Box<dyn Io>, Code> {
        if !self.listens.load(Ordering::SeqCst) {
            return Err(Code::NothingListening);
        }
        let (ours, server) = tokio::io::duplex(1024);
        tokio::spawn(async move {
            let (mut read, mut write) = tokio::io::split(server);
            let _ = tokio::io::copy(&mut read, &mut write).await;
        });
        Ok(Box::new(ours))
    }

    async fn close(&self) -> bool {
        self.reversed.lock().unwrap().clear();
        true
    }
}

impl Ported {
    /// An app on the device connects to its `localhost:port`.
    async fn app(&self, port: u16) -> DuplexStream {
        let arrivals = self.reversed.lock().unwrap()[&port].clone();
        let (app, mac) = tokio::io::duplex(1024);
        arrivals.send(Box::new(mac)).await.unwrap();
        app
    }
}

struct Mac {
    channel: LeaseChannel,
    device: Arc<Ported>,
    /// Ends the hold.
    cancel: CancellationToken,
    _folder: tempfile::TempDir,
}

fn mac(allow: Vec<Feature>) -> Mac {
    let folder = tempfile::tempdir().unwrap();
    let lease = folder.path().join("lease");
    let device = Arc::new(Ported::default());
    device.listens.store(true, Ordering::SeqCst);
    let cancel = CancellationToken::new();
    let served = Arc::new(Channel {
        store: Store::new(lease.clone(), Arc::new(|_: &Path| Ok(u64::MAX / 4))),
        device: None,
        allow: allow.clone(),
        cancel: cancel.clone(),
        stall: Duration::from_secs(5),
        operations: Default::default(),
        working: Duration::from_millis(50),
        installs: Default::default(),
        on_device: Default::default(),
        markers: HoldMarkers::begin(&lease, "device").unwrap(),
        ports: Some(Ports::new(device.clone(), Default::default())),
        activity: Default::default(),
        transfers: Arc::new(tokio::sync::Semaphore::new(MAX_STREAMS)),
    });
    let (mac, client) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        let mut tasks = tokio::task::JoinSet::new();
        server::serve(mac, served, &mut tasks).await;
        while tasks.join_next().await.is_some() {}
    });
    Mac {
        channel: LeaseChannel::on(client, allow),
        device,
        cancel,
        _folder: folder,
    }
}

async fn eventually(what: &str, done: impl Fn() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never happened: {what}");
}

/// Send `ping` and expect it back.
async fn echoes(stream: &mut (impl AsyncRead + AsyncWrite + Unpin)) {
    stream.write_all(b"ping").await.unwrap();
    let mut read = [0; 4];
    tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut read))
        .await
        .expect("an answer")
        .unwrap();
    assert_eq!(&read, b"ping");
}

/// Whether the other side closed without sending anything.
async fn closed(stream: &mut (impl AsyncRead + Unpin)) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(5), stream.read(&mut [0])).await,
        Ok(Ok(0) | Err(_))
    )
}

fn code(error: ChannelError) -> Code {
    match error {
        ChannelError::Answered { code, .. } => code,
        other => panic!("expected a code, got {other:?}"),
    }
}

#[tokio::test]
async fn an_app_on_the_device_reaches_a_server_on_this_machine() {
    let mac = mac(vec![Feature::Ports]);
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local = server.local_addr().unwrap().port();
    let rule = mac.channel.reverse(8081, local).await.unwrap();
    assert_eq!((rule.device_port, rule.local_port), (8081, local));
    let mut app = mac.device.app(8081).await;
    let (mut connection, _) = server.accept().await.unwrap();
    app.write_all(b"GET").await.unwrap();
    let mut read = [0; 3];
    connection.read_exact(&mut read).await.unwrap();
    assert_eq!(&read, b"GET");
    // Ending the rule ends its connections, here and on the device.
    mac.channel
        .end_rule(Direction::Reverse, 8081)
        .await
        .unwrap();
    assert!(closed(&mut connection).await);
    assert!(closed(&mut app).await);
    assert!(mac.device.reversed.lock().unwrap().is_empty());
    assert!(mac.channel.rules().is_empty());
}

#[tokio::test]
async fn a_missing_local_server_is_noted_with_the_rule() {
    let mac = mac(vec![Feature::Ports]);
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local = free.local_addr().unwrap().port();
    drop(free);
    mac.channel.reverse(8081, local).await.unwrap();
    let mut app = mac.device.app(8081).await;
    assert!(closed(&mut app).await);
    let rule = mac.channel.rules().remove(0);
    assert!(rule.open);
    assert!(rule.note.unwrap().contains(&format!("localhost:{local}")));
}

#[tokio::test]
async fn programs_on_this_machine_reach_the_device_until_the_rule_ends() {
    let mac = mac(vec![Feature::Ports]);
    let Rule { local_port, .. } = mac.channel.forward(0, 9000).await.unwrap();
    assert_ne!(local_port, 0);
    let mut first = TcpStream::connect(("127.0.0.1", local_port)).await.unwrap();
    echoes(&mut first).await;
    let mut second = TcpStream::connect(("127.0.0.1", local_port)).await.unwrap();
    echoes(&mut second).await;
    mac.channel
        .end_rule(Direction::Forward, 9000)
        .await
        .unwrap();
    assert!(closed(&mut first).await);
    // The port is free again.
    let mut again = None;
    for _ in 0..500 {
        again = TcpListener::bind(("127.0.0.1", local_port)).await.ok();
        if again.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(again.is_some(), "the listener is gone");
}

#[tokio::test]
async fn a_device_server_that_is_not_there_is_noted_with_the_rule() {
    let mac = mac(vec![Feature::Ports]);
    mac.device.listens.store(false, Ordering::SeqCst);
    let rule = mac.channel.forward(0, 9000).await.unwrap();
    let mut program = TcpStream::connect(("127.0.0.1", rule.local_port))
        .await
        .unwrap();
    assert!(closed(&mut program).await);
    let rule = mac.channel.rules().remove(0);
    assert_eq!(
        rule.note.as_deref(),
        Some(Code::NothingListening.sentence())
    );
}

#[tokio::test]
async fn a_port_in_use_on_either_side_is_refused_and_leaves_no_rule() {
    let mac = mac(vec![Feature::Ports]);
    let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = taken.local_addr().unwrap().port();
    let refused = mac.channel.forward(port, 9000).await.unwrap_err();
    assert!(matches!(refused, ChannelError::LocalPortInUse(named) if named == port));
    assert!(
        refused
            .to_string()
            .contains(&format!("Port {port} is in use"))
    );
    let refused = mac.channel.reverse(9999, port).await.unwrap_err();
    assert_eq!(code(refused), Code::PortInUse);
    assert!(mac.channel.rules().is_empty());
    // The same rule twice is refused, and the first stays.
    mac.channel.reverse(8081, port).await.unwrap();
    let refused = mac.channel.reverse(8081, port).await.unwrap_err();
    assert_eq!(code(refused), Code::RuleExists);
    assert_eq!(mac.channel.rules().len(), 1);
}

#[tokio::test]
async fn what_the_grant_leaves_out_is_refused_here() {
    let mac = mac(vec![Feature::Files]);
    let refused = mac.channel.reverse(8081, 8081).await.unwrap_err();
    assert_eq!(code(refused), Code::NotAllowed);
    let refused = mac.channel.forward(0, 8081).await.unwrap_err();
    assert_eq!(code(refused), Code::NotAllowed);
    let missing = mac.channel.end_rule(Direction::Forward, 8081).await;
    assert_eq!(code(missing.unwrap_err()), Code::NoRule);
}

#[tokio::test]
async fn a_rule_the_device_ends_says_why_and_can_be_asked_for_again() {
    let mac = mac(vec![Feature::Ports]);
    mac.channel.reverse(8081, 3000).await.unwrap();
    // The device restarts: it forgets the port.
    mac.device.reversed.lock().unwrap().clear();
    eventually("the rule ends", || !mac.channel.rules()[0].open).await;
    let note = mac.channel.rules().remove(0).note;
    assert_eq!(note.as_deref(), Some(Code::RuleEnded.sentence()));
    mac.channel.reverse(8081, 3000).await.unwrap();
    assert!(mac.channel.rules()[0].open);
}

#[tokio::test]
async fn the_end_of_the_hold_closes_every_listener_here() {
    let mac = mac(vec![Feature::Ports]);
    let rule = mac.channel.forward(0, 9000).await.unwrap();
    let mut program = TcpStream::connect(("127.0.0.1", rule.local_port))
        .await
        .unwrap();
    echoes(&mut program).await;
    mac.cancel.cancel();
    assert!(closed(&mut program).await);
    eventually("the rule ends", || !mac.channel.rules()[0].open).await;
    let mut refused = false;
    for _ in 0..500 {
        refused = TcpStream::connect(("127.0.0.1", rule.local_port))
            .await
            .is_err();
        if refused {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(refused, "nothing listens for a hold that ended");
}

#[tokio::test]
async fn listeners_that_wait_leave_every_place_to_connections() {
    let mac = mac(vec![Feature::Ports]);
    let mut local = 0;
    for port in 9000..9008 {
        local = mac.channel.forward(0, port).await.unwrap().local_port;
    }
    let mut programs = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        let mut program = TcpStream::connect(("127.0.0.1", local)).await.unwrap();
        echoes(&mut program).await;
        programs.push(program);
    }
    let mut more = TcpStream::connect(("127.0.0.1", local)).await.unwrap();
    assert!(closed(&mut more).await);
    let rules = mac.channel.rules();
    assert_eq!(rules[7].note.as_deref(), Some(CONNECTIONS_BUSY));
    // The others go on, and one that ends makes room.
    echoes(&mut programs[0]).await;
    drop(programs.pop());
    let mut room = false;
    for _ in 0..500 {
        let mut again = TcpStream::connect(("127.0.0.1", local)).await.unwrap();
        let _ = again.write_all(b"ping").await;
        let mut read = [0; 4];
        room = again.read_exact(&mut read).await.is_ok();
        if room {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(room, "a connection that ended made room");
}
