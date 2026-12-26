//! Port rules on a channel and in a hold, on a device made for the test.

use std::collections::HashMap;

use tokio::io::{AsyncReadExt, DuplexStream};
use tokio::sync::mpsc;

use super::super::port_list::PortList;
use super::super::ports::{Arrivals, PortDevice};
use super::super::scope::Io;
use super::*;

/// A device whose reversed ports the test connects to, and whose servers echo.
#[derive(Default)]
struct Ported {
    reversed: Mutex<HashMap<u16, Arrivals>>,
    /// The other ends of the connections the client made.
    connected: Mutex<Vec<DuplexStream>>,
    /// The device cannot say that its rules are gone.
    stuck: AtomicBool,
    /// Ports it keeps to itself.
    kept: Mutex<Vec<u16>>,
    /// The port its system proxy names. None in a device that has no such setting to change.
    proxy: Mutex<Option<Option<u16>>>,
    /// The ports its apps reach, in a sandbox.
    sandbox: Mutex<Option<PortList>>,
}

#[async_trait::async_trait]
impl PortDevice for Ported {
    async fn reverse(&self, port: u16, arrivals: Arrivals) -> Result<(), Code> {
        self.reversed.lock().unwrap().insert(port, arrivals);
        Ok(())
    }

    async fn end_reverse(&self, port: u16) -> Result<(), Code> {
        if self.stuck.load(Ordering::SeqCst) {
            return Err(Code::DeviceFailed);
        }
        self.reversed.lock().unwrap().remove(&port);
        Ok(())
    }

    async fn set_proxy(&self, port: u16) -> Result<(), Code> {
        let mut proxy = self.proxy.lock().unwrap();
        *proxy.as_mut().ok_or(Code::ProxyInUse)? = Some(port);
        Ok(())
    }

    async fn clear_proxy(&self) -> Result<(), Code> {
        // While the port still answers, so that nothing the device sends is lost on the way.
        assert!(!self.reversed.lock().unwrap().is_empty());
        *self.proxy.lock().unwrap() = Some(None);
        Ok(())
    }

    async fn reachable(&self) -> Result<Option<PortList>, Code> {
        Ok(self.sandbox.lock().unwrap().clone())
    }

    async fn check_forward(&self, port: u16) -> Result<(), Code> {
        if self.kept.lock().unwrap().contains(&port) {
            return Err(Code::AdbPort);
        }
        Ok(())
    }

    async fn connect(&self, _port: u16) -> Result<Box<dyn Io>, Code> {
        let (ours, theirs) = tokio::io::duplex(1024);
        self.connected.lock().unwrap().push(theirs);
        Ok(Box::new(ours))
    }

    async fn close(&self) -> bool {
        if self.stuck.load(Ordering::SeqCst) {
            return false;
        }
        self.reversed.lock().unwrap().clear();
        true
    }
}

impl Ported {
    /// An app on the device connects to its `localhost:port`.
    async fn arrive(&self, port: u16) -> DuplexStream {
        let arrivals = self.reversed.lock().unwrap()[&port].clone();
        let (app, mac) = tokio::io::duplex(1024);
        arrivals.send(Box::new(mac)).await.unwrap();
        app
    }

    fn open_ports(&self) -> usize {
        self.reversed.lock().unwrap().len()
    }
}

struct WithPorts(Arc<Ported>);

#[async_trait::async_trait]
impl LeaseDevice for WithPorts {
    async fn run(&self, _operation: DeviceOperation, _cancel: CancellationToken) -> Outcome {
        Code::Ok.into()
    }

    fn ports(&self) -> Option<Arc<dyn PortDevice>> {
        Some(self.0.clone())
    }
}

/// A channel for `allow` whose stall is short, and what the Mac opens on it.
struct Rig {
    fixture: Fixture,
    device: Arc<Ported>,
    arriving: mpsc::UnboundedReceiver<mux::Stream>,
}

async fn rig(allow: Vec<Feature>) -> Rig {
    let device = Arc::new(Ported::default());
    let (arrived, arriving) = mpsc::unbounded_channel();
    let folder = tempfile::tempdir().unwrap();
    let store = Store::new(folder.path().join("lease"), plenty());
    let mut fixture = fixture_serving(
        store,
        Some(Arc::new(WithPorts(device.clone()))),
        allow,
        Duration::from_millis(200),
        move |stream| {
            let _ = arrived.send(stream);
        },
    )
    .await;
    fixture._folder = Some(folder);
    Rig {
        fixture,
        device,
        arriving,
    }
}

impl Rig {
    async fn ask(&self, head: Head) -> (mux::Stream, Answer) {
        ask(&self.fixture.opener, head).await
    }

    async fn open(&self, head: Head) -> mux::Stream {
        let (stream, answer) = self.ask(head).await;
        assert_eq!(answer.code, Code::Ok, "{}", answer.message);
        stream
    }

    /// The next connection the Mac hands over, and the port it was made to.
    async fn arrival(&mut self) -> (mux::Stream, u16) {
        let mut stream = tokio::time::timeout(Duration::from_secs(5), self.arriving.recv())
            .await
            .expect("a connection arrives")
            .unwrap();
        let Arrival { port } = data::receive_head(&mut stream, Duration::from_secs(5))
            .await
            .unwrap();
        (stream, port)
    }
}

/// End a rule as its client does, and hear the Mac's last word.
async fn end(mut rule: mux::Stream) -> Code {
    rule.shutdown().await.unwrap();
    data::receive_head::<Answer>(&mut rule, Duration::from_secs(5))
        .await
        .unwrap()
        .code
}

/// Whether `stream` ends without another byte.
async fn ends(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(5), stream.read(&mut [0])).await,
        Ok(Ok(0) | Err(_))
    )
}

fn ports() -> Vec<Feature> {
    vec![Feature::Ports]
}

#[tokio::test]
async fn a_ninth_rule_is_refused_until_one_ends() {
    let rig = rig(ports()).await;
    let mut rules = Vec::new();
    for port in 0..4 {
        rules.push(rig.open(Head::Reverse { port: 8081 + port }).await);
        rules.push(rig.open(Head::Forward { port: 8081 + port }).await);
    }
    for head in [Head::Reverse { port: 9000 }, Head::Forward { port: 9000 }] {
        assert_eq!(rig.ask(head).await.1.code, Code::TooManyRules);
    }
    assert_eq!(rig.device.open_ports(), 4);
    assert_eq!(end(rules.pop().unwrap()).await, Code::Ok);
    rig.open(Head::Reverse { port: 9000 }).await;
}

#[tokio::test]
async fn a_rule_is_refused_twice_and_on_a_system_port() {
    let rig = rig(ports()).await;
    let first = rig.open(Head::Reverse { port: 8081 }).await;
    let twice = rig.ask(Head::Reverse { port: 8081 }).await.1;
    assert_eq!(twice.code, Code::RuleExists);
    // The refusal leaves the first rule alone.
    assert_eq!(rig.device.open_ports(), 1);
    for port in [0, 80, 1023] {
        for head in [Head::Reverse { port }, Head::Forward { port }] {
            assert_eq!(rig.ask(head).await.1.code, Code::InvalidRequest, "{port}");
        }
    }
    let (_, answer) = rig.ask(Head::Connect { port: 8081 }).await;
    assert_eq!(answer.code, Code::NoRule, "a reverse rule forwards nothing");
    assert_eq!(end(first).await, Code::Ok);
    assert_eq!(rig.device.open_ports(), 0);
}

#[tokio::test]
async fn a_port_the_device_keeps_to_itself_gets_no_rule() {
    let rig = rig(ports()).await;
    rig.device.kept.lock().unwrap().push(5555);
    let (_, answer) = rig.ask(Head::Forward { port: 5555 }).await;
    assert_eq!(answer.code, Code::AdbPort);
    assert_eq!(answer.message, Code::AdbPort.sentence());
    // The refusal leaves no rule a connection could use.
    let (_, answer) = rig.ask(Head::Connect { port: 5555 }).await;
    assert_eq!(answer.code, Code::NoRule);
    assert!(rig.device.connected.lock().unwrap().is_empty());
}

#[tokio::test]
async fn each_request_needs_its_own_feature() {
    let only_files = rig(files()).await;
    for head in [
        Head::Reverse { port: 8081 },
        Head::Forward { port: 8081 },
        Head::Connect { port: 8081 },
    ] {
        let (_, answer) = only_files.ask(head).await;
        assert_eq!(answer.code, Code::NotAllowed);
        assert_eq!(answer.message, NO_PORTS);
    }
    assert_eq!(only_files.device.open_ports(), 0);
    let only_ports = rig(ports()).await;
    let (_, answer) = only_ports.ask(Head::List {}).await;
    assert_eq!(answer.code, Code::NotAllowed);
    assert_eq!(answer.message, NO_FILES);
}

#[tokio::test]
async fn egress_is_a_reversed_port_that_the_devices_proxy_names() {
    let mut rig = rig(vec![Feature::Egress]).await;
    *rig.device.proxy.lock().unwrap() = Some(None);
    let rule = rig.open(Head::Egress { port: 20_001 }).await;
    assert_eq!(*rig.device.proxy.lock().unwrap(), Some(Some(20_001)));
    let _app = rig.device.arrive(20_001).await;
    assert_eq!(rig.arrival().await.1, 20_001);
    let (_, second) = rig.ask(Head::Egress { port: 20_002 }).await;
    assert_eq!(second.code, Code::RuleExists);
    assert_eq!(second.message, crate::lease::ports::ONE_PROXY);
    assert_eq!(end(rule).await, Code::Ok);
    assert_eq!(*rig.device.proxy.lock().unwrap(), Some(None));
    assert_eq!(rig.device.open_ports(), 0);
    // The place is free again.
    rig.open(Head::Egress { port: 20_002 }).await;
}

#[tokio::test]
async fn egress_that_is_refused_leaves_no_port_behind() {
    // The device has a proxy of someone else.
    let taken = rig(vec![Feature::Ports, Feature::Egress]).await;
    let (_, answer) = taken.ask(Head::Egress { port: 20_001 }).await;
    assert_eq!(answer.code, Code::ProxyInUse);
    assert_eq!(taken.device.open_ports(), 0);
    // A yes to ports alone is none to all of the device's traffic.
    let only_ports = rig(ports()).await;
    *only_ports.device.proxy.lock().unwrap() = Some(None);
    let (_, answer) = only_ports.ask(Head::Egress { port: 20_001 }).await;
    assert_eq!(answer.code, Code::NotAllowed);
    assert_eq!(answer.message, crate::lease::NO_EGRESS);
    assert_eq!(*only_ports.device.proxy.lock().unwrap(), Some(None));
}

#[tokio::test]
async fn a_device_without_ports_says_so() {
    let fixture = fixture(None, ports(), STALL).await;
    let (_, answer) = ask(&fixture.opener, Head::Reverse { port: 8081 }).await;
    assert_eq!(answer.code, Code::Unsupported);
}

#[tokio::test(start_paused = true)]
async fn a_slow_reader_holds_back_only_its_own_connection() {
    let mut rig = rig(ports()).await;
    let _rule = rig.open(Head::Reverse { port: 8081 }).await;
    let mut slow_app = rig.device.arrive(8081).await;
    let (_slow, _) = rig.arrival().await;
    // The app sends until nothing more fits, since nobody reads the client's end.
    let block = vec![1_u8; 64 * 1024];
    let filled = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            slow_app.write_all(&block).await.unwrap();
        }
    })
    .await;
    assert!(filled.is_err());
    let mut app = rig.device.arrive(8081).await;
    let (mut client, port) = rig.arrival().await;
    assert_eq!(port, 8081);
    app.write_all(b"ping").await.unwrap();
    let mut read = [0; 4];
    let heard = client.read_exact(&mut read);
    tokio::time::timeout(Duration::from_secs(5), heard)
        .await
        .expect("the fast connection moves")
        .unwrap();
    client.write_all(b"pong").await.unwrap();
    client.flush().await.unwrap();
    app.read_exact(&mut read).await.unwrap();
    assert_eq!(&read, b"pong");
}

#[tokio::test(start_paused = true)]
async fn a_connection_may_be_quiet_and_ends_with_its_rule() {
    let mut rig = rig(ports()).await;
    let reverse = rig.open(Head::Reverse { port: 8081 }).await;
    let forward = rig.open(Head::Forward { port: 9000 }).await;
    let mut app = rig.device.arrive(8081).await;
    let (mut arrived, _) = rig.arrival().await;
    let mut made = rig.open(Head::Connect { port: 9000 }).await;
    let mut server = rig.device.connected.lock().unwrap().pop().unwrap();
    // Three times the stall of the channel.
    tokio::time::sleep(Duration::from_millis(600)).await;
    let mut byte = [0];
    app.write_all(b"a").await.unwrap();
    arrived.read_exact(&mut byte).await.unwrap();
    server.write_all(b"b").await.unwrap();
    made.read_exact(&mut byte).await.unwrap();
    assert_eq!(&byte, b"b");
    assert_eq!(end(reverse).await, Code::Ok);
    assert!(ends(&mut app).await && ends(&mut arrived).await);
    assert_eq!(end(forward).await, Code::Ok);
    assert!(ends(&mut server).await && ends(&mut made).await);
    let (_, answer) = rig.ask(Head::Connect { port: 9000 }).await;
    assert_eq!(answer.code, Code::NoRule);
}

#[tokio::test]
async fn a_rule_the_device_ends_tells_its_client() {
    let rig = rig(ports()).await;
    let mut rule = rig.open(Head::Reverse { port: 8081 }).await;
    rig.device.reversed.lock().unwrap().clear();
    let last: Answer = data::receive_head(&mut rule, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(last.code, Code::RuleEnded);
}

#[tokio::test]
async fn connections_have_a_bound_of_their_own() {
    let mut rig = rig(vec![Feature::Files, Feature::Ports]).await;
    let _forward = rig.open(Head::Forward { port: 9000 }).await;
    let _reverse = rig.open(Head::Reverse { port: 8081 }).await;
    let mut open = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        open.push(rig.open(Head::Connect { port: 9000 }).await);
    }
    let (_, answer) = rig.ask(Head::Connect { port: 9000 }).await;
    assert_eq!(answer.code, Code::Busy);
    // One the device makes counts too: the app sees a server that hangs up.
    assert!(ends(&mut rig.device.arrive(8081).await).await);
    // Files still have their own streams.
    for _ in 0..MAX_STREAMS {
        assert_eq!(rig.ask(Head::List {}).await.1.code, Code::Ok);
    }
    // Many short connections, one after another, are no trouble.
    drop(open.pop());
    rig.device.connected.lock().unwrap().pop();
    for _ in 0..500 {
        let mut stream = loop {
            let (stream, answer) = rig.ask(Head::Connect { port: 9000 }).await;
            if answer.code == Code::Ok {
                break stream;
            }
            assert_eq!(answer.code, Code::Busy);
            tokio::task::yield_now().await;
        };
        stream.shutdown().await.unwrap();
        rig.device.connected.lock().unwrap().pop();
    }
    assert!(rig.arriving.try_recv().is_err());
}

#[tokio::test]
async fn only_opening_and_closing_a_rule_counts_as_activity() {
    let mut rig = rig(ports()).await;
    let activity = rig.fixture.activity.clone();
    assert!(activity.last().is_none());
    let rule = rig.open(Head::Reverse { port: 8081 }).await;
    let opened = activity.last().expect("opening a rule counts");
    let mut app = rig.device.arrive(8081).await;
    let (mut client, _) = rig.arrival().await;
    for _ in 0..10 {
        app.write_all(b"poll").await.unwrap();
        client.read_exact(&mut [0; 4]).await.unwrap();
        client.write_all(b"none").await.unwrap();
        client.flush().await.unwrap();
        app.read_exact(&mut [0; 4]).await.unwrap();
    }
    assert_eq!(activity.last(), Some(opened), "traffic does not count");
    assert_eq!(end(rule).await, Code::Ok);
    assert!(activity.last().unwrap() > opened, "closing a rule counts");
}

// MARK: Holds

fn registry_with_ports(folder: &Path) -> Arc<Registry> {
    let config = LeaseConfig {
        folder: folder.to_owned(),
        features: vec![Feature::Files, Feature::Ports],
        ports: None,
        keep_free: crate::lease::MIN_FREE_BYTES,
    };
    Registry::open_with(&config, plenty(), STALL).unwrap()
}

/// An agent that remembers how many ports were open when its device was released.
struct Holder {
    device: Arc<Ported>,
    open_at_release: Mutex<Option<usize>>,
}

#[async_trait::async_trait]
impl DeviceAgent for Holder {
    async fn claim(&self) -> Result<(), ClaimError> {
        Ok(())
    }
    async fn renew(&self) -> bool {
        true
    }
    async fn frame(&self) -> Option<Vec<u8>> {
        None
    }
    async fn call(&self, _request: Request, _cancel: CancellationToken) -> Reply {
        Reply::Done {
            text: "Done.".into(),
        }
    }
    async fn install(&self, _build: &build::Staged, _cancel: CancellationToken) -> Reply {
        Reply::Done {
            text: "Done.".into(),
        }
    }
    async fn release(&self) {
        *self.open_at_release.lock().unwrap() = Some(self.device.open_ports());
    }
    fn lease_device(&self) -> Option<Arc<dyn LeaseDevice>> {
        Some(Arc::new(WithPorts(self.device.clone())))
    }
}

/// A claimed hold on `registry` with a channel, and its device.
async fn hold(
    registry: &Arc<Registry>,
) -> (
    Arc<dyn DeviceAgent>,
    Arc<Holder>,
    mux::Opener,
    tokio::task::JoinHandle<()>,
) {
    let holder = Arc::new(Holder {
        device: Arc::default(),
        open_at_release: Mutex::default(),
    });
    let agent = registry
        .wrap("circuit".into(), "device".into(), holder.clone())
        .unwrap();
    agent.claim().await.unwrap();
    let (mac, client) = tokio::io::duplex(1 << 20);
    next_slot(registry, "circuit")
        .await
        .send(Delivery {
            socket: Box::new(mac),
            allow: registry.narrow(&[Feature::Files, Feature::Ports]),
            pool_ports: None,
            permit: None,
        })
        .ok()
        .unwrap();
    let (opener, drive) = mux::client(client.compat(), drop);
    (agent, holder, opener, tokio::spawn(drive))
}

#[tokio::test]
async fn rules_end_before_the_device_is_released() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry_with_ports(folder.path());
    let (agent, holder, opener, _drive) = hold(&registry).await;
    let (_rule, answer) = ask(&opener, Head::Reverse { port: 8081 }).await;
    assert_eq!(answer.code, Code::Ok);
    assert_eq!(holder.device.open_ports(), 1);
    let mut app = holder.device.arrive(8081).await;
    agent.release().await;
    assert_eq!(*holder.open_at_release.lock().unwrap(), Some(0));
    assert!(ends(&mut app).await);
    assert!(!registry.is_quarantined("device"));
}

#[tokio::test]
async fn rules_end_with_their_channel_and_the_hold_goes_on() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry_with_ports(folder.path());
    let (agent, holder, opener, drive) = hold(&registry).await;
    let (rule, answer) = ask(&opener, Head::Reverse { port: 8081 }).await;
    assert_eq!(answer.code, Code::Ok);
    drive.abort();
    drop((rule, opener));
    assert!(until(Duration::from_secs(5), || holder.device.open_ports() == 0).await);
    next_slot(&registry, "circuit").await;
    agent.release().await;
}

#[tokio::test]
async fn a_rule_that_may_be_left_keeps_the_device_out() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry_with_ports(folder.path());
    let (agent, holder, opener, _drive) = hold(&registry).await;
    let (_rule, answer) = ask(&opener, Head::Reverse { port: 8081 }).await;
    assert_eq!(answer.code, Code::Ok);
    holder.device.stuck.store(true, Ordering::SeqCst);
    agent.release().await;
    assert_eq!(
        unavailable_reason(&registry, "device").as_deref(),
        Some(QUARANTINED_PORTS)
    );
    assert!(
        registry
            .wrap("next".into(), "device".into(), Arc::new(Agent::default()))
            .is_none()
    );
    // A later try finds them gone.
    holder.device.stuck.store(false, Ordering::SeqCst);
    assert!(
        until(Duration::from_secs(10), || !registry
            .is_quarantined("device"))
        .await
    );
    // Or the device was shut down, which leaves no rule.
    let (agent, holder, _opener, _drive) = hold(&registry).await;
    holder.device.stuck.store(true, Ordering::SeqCst);
    agent.release().await;
    assert!(registry.is_quarantined("device"));
    assert_eq!(reason_in_state(&registry, "device", "shutdown"), None);
}

#[tokio::test]
async fn a_mac_that_does_not_offer_ports_has_none() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    let (agent, holder, opener, _drive) = hold(&registry).await;
    let (_, answer) = ask(&opener, Head::Reverse { port: 8081 }).await;
    assert_eq!(answer.code, Code::NotAllowed);
    assert_eq!(answer.message, NO_PORTS);
    agent.release().await;
    assert_eq!(*holder.open_at_release.lock().unwrap(), Some(0));
}

#[tokio::test]
async fn a_sandboxed_simulator_hands_over_only_the_ports_named_for_it() {
    let rig = rig(vec![Feature::Ports, Feature::Egress]).await;
    *rig.device.sandbox.lock().unwrap() = Some(PortList::parse("8081").unwrap());
    *rig.device.proxy.lock().unwrap() = Some(None);
    let (_, answer) = rig.ask(Head::Egress { port: 8081 }).await;
    assert_eq!(answer.code, Code::NotAllowed);
    assert_eq!(answer.message, crate::lease::NO_EGRESS);
    assert_eq!(*rig.device.proxy.lock().unwrap(), Some(None));
    assert_eq!(rig.device.open_ports(), 0);
    let (_, answer) = rig.ask(Head::Reverse { port: 3000 }).await;
    assert_eq!(answer.code, Code::PortNotAllowed);
    assert_eq!(
        answer.message,
        "Port rules may not use port 3000 here. The sandbox of this simulator allows: 8081."
    );
    assert_eq!(rig.device.open_ports(), 0);
    // What listens on the device is reached from outside, which the sandbox leaves alone.
    let _forward = rig.open(Head::Forward { port: 3000 }).await;
    let _reverse = rig.open(Head::Reverse { port: 8081 }).await;
    // Without a port named for it, it hands over none.
    *rig.device.sandbox.lock().unwrap() = Some(PortList::default());
    let (_, answer) = rig.ask(Head::Reverse { port: 8082 }).await;
    assert!(
        answer.message.ends_with("allows: none."),
        "{}",
        answer.message
    );
}

#[tokio::test]
async fn a_rule_has_to_be_allowed_by_the_macs_list_and_the_pools() {
    let folder = tempfile::tempdir().unwrap();
    let config = LeaseConfig {
        folder: folder.path().to_owned(),
        features: vec![Feature::Ports, Feature::Egress],
        ports: Some(PortList::parse("8081,3000-3999").unwrap()),
        keep_free: crate::lease::MIN_FREE_BYTES,
    };
    let registry = Registry::open_with(&config, plenty(), STALL).unwrap();
    let holder = Arc::new(Holder {
        device: Arc::default(),
        open_at_release: Mutex::default(),
    });
    let agent = registry
        .wrap("circuit".into(), "device".into(), holder.clone())
        .unwrap();
    agent.claim().await.unwrap();
    let (mac, client) = tokio::io::duplex(1 << 20);
    next_slot(&registry, "circuit")
        .await
        .send(Delivery {
            socket: Box::new(mac),
            allow: vec![Feature::Ports, Feature::Egress],
            pool_ports: Some(PortList::parse("8081,9000").unwrap()),
            permit: None,
        })
        .ok()
        .unwrap();
    let (opener, drive) = mux::client(client.compat(), drop);
    let _drive = tokio::spawn(drive);

    // In the Mac's list only, in the pool's only, and in neither.
    for port in [3000, 9000, 5000] {
        for head in [Head::Reverse { port }, Head::Forward { port }] {
            let (_, answer) = ask(&opener, head).await;
            assert_eq!(answer.code, Code::PortNotAllowed, "{port}");
            assert_eq!(
                answer.message,
                format!(
                    "Port rules may not use port {port} here. This Mac allows: 8081, 3000-3999. Its pool allows: 8081, 9000."
                )
            );
        }
        let (_, answer) = ask(&opener, Head::Connect { port }).await;
        assert_eq!(answer.code, Code::NoRule, "a refusal leaves no rule");
    }
    // All of the device's traffic is no port of a list, also when the list has this one.
    *holder.device.proxy.lock().unwrap() = Some(None);
    let (_, answer) = ask(&opener, Head::Egress { port: 8081 }).await;
    assert_eq!(answer.code, Code::NotAllowed);
    assert_eq!(answer.message, crate::lease::NO_EGRESS);
    assert_eq!(*holder.device.proxy.lock().unwrap(), Some(None));
    assert_eq!(holder.device.open_ports(), 0);
    let (_reverse, answer) = ask(&opener, Head::Reverse { port: 8081 }).await;
    assert_eq!(answer.code, Code::Ok, "{}", answer.message);
    let (_forward, answer) = ask(&opener, Head::Forward { port: 8081 }).await;
    assert_eq!(answer.code, Code::Ok, "{}", answer.message);
    assert_eq!(holder.device.open_ports(), 1);
    // A port below the ones rules take is wrong whatever the lists say.
    let (_, answer) = ask(&opener, Head::Reverse { port: 80 }).await;
    assert_eq!(answer.code, Code::InvalidRequest);
    agent.release().await;
}
