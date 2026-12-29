//! Port rules from the client's side, with real loopback sockets on this machine and a device
//! made for the test.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;

use tether_hub_link::lease::MAX_CONNECTIONS;
use tether_hub_link::lease::adb::Services;
use tether_hub_link::lease::ports::{Arrivals, CONNECTIONS_BUSY, PortDevice, Ports};
use tether_hub_link::lease::scope::Io;
use tokio::io::DuplexStream;
use tokio::net::{TcpListener, TcpStream};

use super::super::hosts::{Network, Reach, destination};
use super::super::ports::{Direction, Rule};
use super::*;

/// A device whose one server echoes, and whose reversed ports the test connects to.
#[derive(Default)]
pub(super) struct Ported {
    reversed: Mutex<HashMap<u16, Arrivals>>,
    /// The adb services that were opened.
    pub(super) services: Mutex<Vec<String>>,
    listens: AtomicBool,
    /// The port its system proxy names.
    proxy: Mutex<Option<u16>>,
    /// It does not confirm that the proxy is gone.
    keeps_proxy: AtomicBool,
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

    async fn set_proxy(&self, port: u16) -> Result<(), Code> {
        assert!(self.reversed.lock().unwrap().contains_key(&port));
        *self.proxy.lock().unwrap() = Some(port);
        Ok(())
    }

    async fn clear_proxy(&self) -> Result<(), Code> {
        if self.keeps_proxy.load(Ordering::SeqCst) {
            return Err(Code::ProxyLeft);
        }
        *self.proxy.lock().unwrap() = None;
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

pub(super) struct Mac {
    pub(super) channel: LeaseChannel,
    pub(super) device: Arc<Ported>,
    /// Ends the hold.
    pub(super) cancel: CancellationToken,
    _folder: tempfile::TempDir,
}

pub(super) fn mac(allow: Vec<Feature>) -> Mac {
    mac_with_grant(Grant {
        key: "test".into(),
        allow,
        metro: false,
    })
}

fn mac_with_grant(grant: Grant) -> Mac {
    let folder = tempfile::tempdir().unwrap();
    let lease = folder.path().join("lease");
    let device = Arc::new(Ported::default());
    device.listens.store(true, Ordering::SeqCst);
    let cancel = CancellationToken::new();
    let served = Arc::new(Channel {
        store: Store::new(lease.clone(), Arc::new(|_: &Path| Ok(u64::MAX / 4))),
        device: None,
        allow: grant.allow.clone(),
        pool_ports: None,
        cancel: cancel.clone(),
        stall: Duration::from_secs(5),
        operations: Default::default(),
        working: Duration::from_millis(50),
        installs: Default::default(),
        on_device: Default::default(),
        markers: HoldMarkers::begin(&lease, "device").unwrap(),
        ports: Some(Ports::new(device.clone(), Default::default(), None)),
        adb: Some(Services::new(device.clone(), Default::default())),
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
        channel: LeaseChannel::from_grant(client, &grant),
        device,
        cancel,
        _folder: folder,
    }
}

pub(super) async fn eventually(what: &str, done: impl Fn() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never happened: {what}");
}

/// Send `ping` and expect it back.
pub(super) async fn echoes(stream: &mut (impl AsyncRead + AsyncWrite + Unpin)) {
    stream.write_all(b"ping").await.unwrap();
    let mut read = [0; 4];
    tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut read))
        .await
        .expect("an answer")
        .unwrap();
    assert_eq!(&read, b"ping");
}

/// Whether the other side closed without sending anything.
pub(super) async fn closed(stream: &mut (impl AsyncRead + Unpin)) -> bool {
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

/// A synthetic Metro. No other listener or request path is involved.
async fn metro_request(server: &TcpListener) -> TcpStream {
    let (mut connection, peer) = server.accept().await.unwrap();
    assert!(peer.ip().is_loopback());
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        request.push(connection.read_u8().await.unwrap());
        assert!(request.len() < 1024);
    }
    assert!(request.starts_with(b"GET /status HTTP/1.1\r\n"));
    connection
}

async fn metro_status(server: &TcpListener, status: &str, answer: &str) {
    let mut connection = metro_request(server).await;
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{answer}",
        answer.len()
    );
    connection.write_all(reply.as_bytes()).await.unwrap();
}

fn metro_mac() -> Mac {
    mac_with_grant(Grant {
        key: "test".into(),
        allow: vec![Feature::Ports],
        metro: true,
    })
}

#[tokio::test]
async fn generic_or_restricted_ports_never_contact_the_local_listener() {
    use std::sync::atomic::AtomicUsize;
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    let contacts = Arc::new(AtomicUsize::new(0));
    let count = contacts.clone();
    let listener = tokio::spawn(async move {
        loop {
            let mut connection = metro_request(&server).await;
            count.fetch_add(1, Ordering::SeqCst);
            let _ = connection
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 23\r\n\r\npackager-status:running")
                .await;
        }
    });
    for reply in [
        serde_json::json!({"key":"test","allow":["ports"]}),
        serde_json::json!({"key":"test","allow":["ports"],"metro":false}),
        serde_json::json!({"key":"test","allow":["files"],"metro":true}),
    ] {
        let denied = mac_with_grant(serde_json::from_value(reply).unwrap());
        assert!(denied.channel.metro(port).await.is_err());
        assert!(denied.channel.rules().is_empty());
        assert_eq!(contacts.load(Ordering::SeqCst), 0);
    }
    let allowed = metro_mac();
    let rule = allowed.channel.metro(port).await.unwrap();
    assert_eq!((rule.device_port, rule.local_port), (8081, port));
    assert_eq!(contacts.load(Ordering::SeqCst), 1);
    listener.abort();
}

#[tokio::test]
async fn metro_needs_a_private_grant_a_running_listener_and_the_exact_reverse_rule() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    let denied = mac(vec![Feature::Files]);
    let error = denied.channel.metro(port).await.unwrap_err();
    assert_eq!(code(error), Code::NotAllowed);
    assert!(denied.channel.rules().is_empty());

    let mac = metro_mac();
    const RUNNING: &str = "packager-status:running";
    let check = async |status: &str, body: &str| {
        tokio::time::timeout(Duration::from_secs(5), async {
            let (_, result) =
                tokio::join!(metro_status(&server, status, body), mac.channel.metro(port));
            result
        })
        .await
        .unwrap()
    };
    for (status, body) in [
        ("302 Found", RUNNING),
        ("200 OK", "wrong server"),
        ("200 OK", &"X".repeat(129)),
    ] {
        let error = check(status, body).await.unwrap_err();
        assert!(error.to_string().contains("Start Metro"));
        assert!(mac.channel.rules().is_empty());
        assert!(mac.device.reversed.lock().unwrap().is_empty());
    }
    let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let existing = mac
        .channel
        .reverse(8081, other.local_addr().unwrap().port())
        .await
        .unwrap();
    assert_eq!(
        code(check("200 OK", RUNNING).await.unwrap_err()),
        Code::RuleExists
    );
    assert_eq!(mac.channel.rules(), [existing]);
    mac.channel
        .end_rule(Direction::Reverse, 8081)
        .await
        .unwrap();

    let rule = check("200 OK", RUNNING).await.unwrap();
    assert_eq!(
        (rule.direction, rule.device_port, rule.local_port),
        (Direction::Reverse, 8081, port)
    );
    assert_eq!(check("200 OK", RUNNING).await.unwrap(), rule);
    assert!(check("503 Unavailable", RUNNING).await.is_err());
    assert_eq!(mac.channel.rules(), [rule]);
    let mut app = mac.device.app(8081).await;
    let (mut connection, _) = tokio::time::timeout(Duration::from_secs(5), server.accept())
        .await
        .unwrap()
        .unwrap();
    app.write_all(b"bundle").await.unwrap();
    let mut received = [0; 6];
    connection.read_exact(&mut received).await.unwrap();
    assert_eq!(&received, b"bundle");
    mac.cancel.cancel();
    assert!(closed(&mut connection).await);
    assert!(closed(&mut app).await);
}

#[tokio::test]
async fn cancelling_the_metro_check_before_the_answer_opens_no_rule() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mac = metro_mac();
    let mut connection = tokio::select! {
        result = mac.channel.metro(server.local_addr().unwrap().port()) => panic!("{result:?}"),
        connection = metro_request(&server) => connection,
    };
    assert!(closed(&mut connection).await);
    assert!(mac.channel.rules().is_empty());
    assert!(mac.device.reversed.lock().unwrap().is_empty());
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

/// A network of the test's own: what a name leads to, and the server on this machine that stands
/// for every address.
struct Elsewhere {
    leads_to: Mutex<Vec<&'static str>>,
    /// The address this machine has on that network.
    own: Option<IpAddr>,
    server: SocketAddr,
    connected: Mutex<Vec<SocketAddr>>,
}

#[async_trait::async_trait]
impl Network for Elsewhere {
    async fn lookup(&self, name: &str, _port: u16) -> std::io::Result<Vec<SocketAddr>> {
        assert_eq!(name, "api.internal");
        let addresses = self.leads_to.lock().unwrap().clone();
        Ok(addresses
            .iter()
            .map(|address| SocketAddr::new(address.parse().unwrap(), 1))
            .collect())
    }

    async fn connect(&self, address: SocketAddr) -> std::io::Result<TcpStream> {
        self.connected.lock().unwrap().push(address);
        TcpStream::connect(self.server).await
    }

    fn is_own(&self, address: IpAddr) -> bool {
        self.own == Some(address)
    }
}

fn elsewhere(server: &TcpListener) -> Arc<Elsewhere> {
    Arc::new(Elsewhere {
        leads_to: Mutex::new(vec!["192.0.2.4"]),
        own: Some("192.0.2.9".parse().unwrap()),
        server: server.local_addr().unwrap(),
        connected: Mutex::default(),
    })
}

#[tokio::test]
async fn an_app_on_the_device_reaches_a_listed_host_through_this_machine() {
    let mac = mac(vec![Feature::Ports]);
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let network = elsewhere(&server);
    let reach = Reach::on(Some("api.internal:443".parse().unwrap()), network.clone());
    let (host, port) = destination("api.internal:443").unwrap();
    let rule = mac.channel.reverse_host(8081, reach, host, port).await;
    let rule = rule.unwrap();
    assert_eq!(rule.target.as_deref(), Some("api.internal:443"));
    let shown = serde_json::to_value(&rule).unwrap();
    assert!(shown.get("localPort").is_none(), "{shown}");
    let mut app = mac.device.app(8081).await;
    let (mut connection, _) = server.accept().await.unwrap();
    app.write_all(b"GET").await.unwrap();
    let mut read = [0; 3];
    connection.read_exact(&mut read).await.unwrap();
    assert_eq!(&read, b"GET");
    // The port is the listed one, also when the lookup answers another.
    assert_eq!(
        *network.connected.lock().unwrap(),
        ["192.0.2.4:443".parse::<SocketAddr>().unwrap()]
    );
}

#[tokio::test]
async fn a_host_that_is_not_listed_or_leads_to_this_machine_is_not_reached() {
    let mac = mac(vec![Feature::Ports]);
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let network = elsewhere(&server);
    let list = "api.internal:443,169.254.169.254,192.0.2.9";
    let reach = Reach::on(Some(list.parse().unwrap()), network.clone());
    for (wrong, why) in [
        ("api.internal:80", "does not name"),
        ("other.internal:443", "does not name"),
        // The address of a listed name is not the name.
        ("192.0.2.4:443", "does not name"),
        ("169.254.169.254:80", "metadata"),
        // Where this machine itself is found on that network.
        ("192.0.2.9:22", "this computer itself"),
    ] {
        let (host, port) = destination(wrong).unwrap();
        let refused = mac.channel.reverse_host(8081, reach.clone(), host, port);
        let refused = refused.await.unwrap_err().to_string();
        assert!(refused.contains(why), "{wrong}: {refused}");
    }
    assert!(mac.channel.rules().is_empty());
    assert!(mac.device.reversed.lock().unwrap().is_empty());
    // The name answers differently once the rule is open: every connection is checked.
    let (host, port) = destination("api.internal:443").unwrap();
    let rule = mac.channel.reverse_host(8081, reach, host, port).await;
    rule.unwrap();
    for bad in [
        "127.0.0.1",
        "169.254.169.254",
        "::ffff:127.0.0.1",
        "192.0.2.9",
        "::ffff:192.0.2.9",
    ] {
        *network.leads_to.lock().unwrap() = vec![bad];
        assert!(closed(&mut mac.device.app(8081).await).await, "{bad}");
        let note = mac.channel.rules().remove(0).note.unwrap();
        assert!(note.contains("this computer itself"), "{note}");
    }
    assert!(network.connected.lock().unwrap().is_empty());
    // Of several addresses only the ones that may be reached are tried.
    *network.leads_to.lock().unwrap() = vec!["127.0.0.1", "192.0.2.4"];
    let _app = mac.device.app(8081).await;
    server.accept().await.unwrap();
    assert_eq!(
        *network.connected.lock().unwrap(),
        ["192.0.2.4:443".parse::<SocketAddr>().unwrap()]
    );
}

/// An app that follows the system's proxy asks it for `target`.
async fn asks_the_proxy(mac: &Mac, target: &str) -> DuplexStream {
    let port = mac.device.proxy.lock().unwrap().expect("a proxy is set");
    let mut app = mac.device.app(port).await;
    let request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n");
    app.write_all(request.as_bytes()).await.unwrap();
    app
}

async fn status(app: &mut DuplexStream) -> String {
    let mut line = [0; 12];
    tokio::time::timeout(Duration::from_secs(60), app.read_exact(&mut line))
        .await
        .expect("an answer")
        .unwrap();
    String::from_utf8(line[9..].to_vec()).unwrap()
}

#[tokio::test]
async fn an_emulators_web_traffic_goes_through_this_machine_until_it_is_turned_off() {
    let mac = mac(vec![Feature::Ports, Feature::Egress]);
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let network = elsewhere(&server);
    let rule = mac.channel.egress(Reach::on(None, network.clone())).await;
    let shown = serde_json::to_value(rule.unwrap()).unwrap();
    assert_eq!(shown["direction"], "egress");
    let mut app = asks_the_proxy(&mac, "api.internal:443").await;
    let (mut connection, _) = server.accept().await.unwrap();
    assert_eq!(status(&mut app).await, "200");
    connection.write_all(b"hello").await.unwrap();
    let mut read = Vec::new();
    while !read.ends_with(b"hello") {
        read.push(app.read_u8().await.unwrap());
    }
    // One at a time: the emulator has one proxy setting.
    let second = mac.channel.egress(Reach::on(None, network.clone())).await;
    assert_eq!(code(second.unwrap_err()), Code::RuleExists);

    // The device's own localhost is what its reversed ports lead to, and nothing else here.
    let local = server.local_addr().unwrap().port();
    let mut app = asks_the_proxy(&mac, &format!("localhost:{local}")).await;
    assert_eq!(status(&mut app).await, "403");
    mac.channel.reverse(8081, local).await.unwrap();
    let mut app = asks_the_proxy(&mac, "localhost:8081").await;
    let _metro = server.accept().await.unwrap();
    assert_eq!(status(&mut app).await, "200");

    mac.channel.end_egress().await.unwrap();
    assert_eq!(*mac.device.proxy.lock().unwrap(), None);
    assert!(closed(&mut connection).await);
    assert_eq!(mac.channel.rules().len(), 1, "the other rule stays");
    let again = mac.channel.end_egress().await.unwrap_err();
    assert_eq!(code(again), Code::NoRule);
}

#[tokio::test]
async fn the_proxy_reaches_only_listed_hosts_and_never_this_machine_or_a_metadata_service() {
    let mac = mac(vec![Feature::Ports, Feature::Egress]);
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let network = elsewhere(&server);
    let list = "api.internal:443,127.0.0.1,169.254.169.254";
    let reach = Reach::on(Some(list.parse().unwrap()), network.clone());
    mac.channel.egress(reach).await.unwrap();
    for (target, why) in [
        ("api.internal:80", "does not name"),
        ("other.internal:443", "does not name"),
        ("127.0.0.1:443", "the device's own localhost"),
        ("[::ffff:127.0.0.1]:443", "the device's own localhost"),
        ("app.localhost:443", "the device's own localhost"),
        ("169.254.169.254:80", "metadata"),
    ] {
        let mut app = asks_the_proxy(&mac, target).await;
        assert_eq!(status(&mut app).await, "403", "{target}");
        let noted = || {
            let note = mac.channel.rules().remove(0).note;
            note.is_some_and(|note| note.contains(why))
        };
        eventually(target, noted).await;
    }
    // A listed name that leads here is no way in either.
    *network.leads_to.lock().unwrap() = vec!["127.0.0.1", "169.254.169.254"];
    let mut app = asks_the_proxy(&mac, "api.internal:443").await;
    assert_eq!(status(&mut app).await, "403");
    assert!(network.connected.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_hold_without_egress_gets_no_proxy() {
    let mac = mac(vec![Feature::Ports]);
    let refused = mac.channel.egress(Reach::new(None)).await.unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("A simulator has no network of its own")
    );
    assert_eq!(code(refused), Code::NotAllowed);
    assert_eq!(*mac.device.proxy.lock().unwrap(), None);
}

/// An emulator that restarts forgets the port and keeps the setting, which then cuts it off.
#[tokio::test]
async fn a_proxy_left_by_a_restart_is_taken_back_when_egress_is_turned_off() {
    let mac = mac(vec![Feature::Ports, Feature::Egress]);
    mac.channel.egress(Reach::new(None)).await.unwrap();
    mac.device.keeps_proxy.store(true, Ordering::SeqCst);
    mac.device.reversed.lock().unwrap().clear();
    eventually("the rule ends", || !mac.channel.rules()[0].open).await;
    let note = mac.channel.rules().remove(0).note;
    assert_eq!(note.as_deref(), Some(Code::ProxyLeft.sentence()));
    assert!(mac.device.proxy.lock().unwrap().is_some());
    mac.device.keeps_proxy.store(false, Ordering::SeqCst);
    mac.channel.end_egress().await.unwrap();
    assert_eq!(*mac.device.proxy.lock().unwrap(), None);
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
async fn ending_one_hold_leaves_the_other_apps_private_reload_route_working() {
    // Two emulators both call localhost:8081, each to its own test Metro listener.
    let first = mac(vec![Feature::Ports]);
    let second = mac(vec![Feature::Ports]);
    let denied = mac(vec![Feature::Files]);
    let connect = async |held: &Mac| {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        let refused = denied.channel.reverse(8081, port).await.unwrap_err();
        assert_eq!(code(refused), Code::NotAllowed);
        assert!(denied.device.reversed.lock().unwrap().is_empty());
        held.channel.reverse(8081, port).await.unwrap();
        let app = held.device.app(8081).await;
        let (server, _) = server.accept().await.unwrap();
        (app, server)
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        let (mut gone, mut old_server) = connect(&first).await;
        let (mut app, mut server) = connect(&second).await;
        first.cancel.cancel();
        assert!(closed(&mut gone).await);
        assert!(closed(&mut old_server).await);
        eventually("first route closes", || !first.channel.rules()[0].open).await;

        let request = b"POST /reload HTTP/1.1\r\nHost: localhost:8081\r\nContent-Length: 0\r\n\r\n";
        app.write_all(request).await.unwrap();
        let mut body = vec![0; request.len()];
        server.read_exact(&mut body).await.unwrap();
        assert_eq!(body, request);
        let reply = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
        server.write_all(reply).await.unwrap();
        body.resize(reply.len(), 0);
        app.read_exact(&mut body).await.unwrap();
        assert_eq!(body, reply);
        second
            .channel
            .end_rule(Direction::Reverse, 8081)
            .await
            .unwrap();
        assert!(closed(&mut app).await);
        assert!(closed(&mut server).await);
        assert!(second.device.reversed.lock().unwrap().is_empty());
        assert!(second.channel.rules().is_empty());
    })
    .await
    .unwrap();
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
