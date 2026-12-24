//! adb services on a channel and in a hold, on a device made for the test.

use tokio::io::{AsyncReadExt, DuplexStream};

use super::super::adb::{AdbDevice, SERVICES_BUSY, Service};
use super::super::port_list::PortList;
use super::super::ports::{Arrivals, PortDevice};
use super::super::scope::Io;
use super::*;
use crate::agent::{SAVE_BASELINE, SAVE_COMMANDS};

/// A device whose services the test plays: each waits in `opened` for its other end.
#[derive(Default)]
struct Shell {
    opened: Mutex<Vec<(String, DuplexStream)>>,
    /// The ports a connection was made to, each with its other end.
    connected: Mutex<Vec<(u16, DuplexStream)>>,
    closed: AtomicBool,
    /// Whether the machine is short of disk space.
    short: AtomicBool,
}

#[async_trait::async_trait]
impl AdbDevice for Shell {
    async fn about(&self) -> Result<AdbAbout, Code> {
        Ok(AdbAbout {
            product: "sdk phone".into(),
            features: vec!["shell_v2".into(), "delayed_ack".into()],
            ..AdbAbout::default()
        })
    }

    async fn admit(&self, service: &str) -> Result<(), Code> {
        match service == "sync:" && self.short.load(Ordering::SeqCst) {
            true => Err(Code::InsufficientDisk),
            false => Ok(()),
        }
    }

    async fn open(&self, service: &str) -> Result<Box<dyn Io>, Code> {
        let (ours, theirs) = tokio::io::duplex(1024);
        self.opened.lock().unwrap().push((service.into(), theirs));
        Ok(Box::new(ours))
    }

    async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl PortDevice for Shell {
    async fn reverse(&self, _port: u16, _arrivals: Arrivals) -> Result<(), Code> {
        Ok(())
    }
    async fn end_reverse(&self, _port: u16) -> Result<(), Code> {
        Ok(())
    }
    async fn check_forward(&self, _port: u16) -> Result<(), Code> {
        Ok(())
    }
    async fn connect(&self, port: u16) -> Result<Box<dyn Io>, Code> {
        if port == 5555 {
            return Err(Code::AdbPort);
        }
        let (ours, theirs) = tokio::io::duplex(1024);
        self.connected.lock().unwrap().push((port, theirs));
        Ok(Box::new(ours))
    }
    async fn close(&self) -> bool {
        true
    }
}

struct WithAdb(Arc<Shell>);

#[async_trait::async_trait]
impl LeaseDevice for WithAdb {
    async fn run(&self, _operation: DeviceOperation, _cancel: CancellationToken) -> Outcome {
        Code::Ok.into()
    }
    fn ports(&self) -> Option<Arc<dyn PortDevice>> {
        Some(self.0.clone())
    }
    fn adb(&self) -> Option<Arc<dyn AdbDevice>> {
        Some(self.0.clone())
    }
}

async fn rig(allow: Vec<Feature>, stall: Duration) -> (Fixture, Arc<Shell>) {
    let shell = Arc::new(Shell::default());
    let fixture = fixture(Some(Arc::new(WithAdb(shell.clone()))), allow, stall).await;
    (fixture, shell)
}

fn adb() -> Vec<Feature> {
    vec![Feature::Adb]
}

fn service(name: &str) -> Head {
    Head::Adb {
        service: name.into(),
    }
}

impl Shell {
    /// The other end of the last service that opened.
    fn last(&self) -> (String, DuplexStream) {
        self.opened.lock().unwrap().pop().expect("a service opened")
    }
}

/// All that still arrives on `stream`, which ends within a few seconds.
async fn rest(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> Vec<u8> {
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut bytes))
        .await
        .expect("the stream ends")
        .unwrap();
    bytes
}

#[test]
fn only_known_services_pass() {
    for name in [
        "shell:",
        "shell:ls /sdcard",
        "shell,v2,raw:echo a:b",
        "shell,v2,TERM=xterm-256color,pty:",
        "exec:cmd package install -S 12",
        "sync:",
        "abb:package\0list",
        "abb_exec:package\0install\0-S\x0012",
    ] {
        assert_eq!(Service::parse(name), Some(Service::Runs), "{name:?}");
    }
    for name in [
        "jdwp",
        "track-jdwp",
        "jdwp:4711",
        "localabstract:chrome_devtools_remote",
        "localreserved:socket",
        "localfilesystem:/data/local/tmp/socket",
    ] {
        assert_eq!(Service::parse(name), Some(Service::Connects), "{name:?}");
    }
    assert_eq!(Service::parse("tcp:9000"), Some(Service::Port(9000)));
    let long = format!("shell:{}", "a".repeat(MAX_ADB_SERVICE));
    for name in [
        "",
        "shell",
        "shell,v2",
        "shell,v3:ls",
        "shell,v2,TERM=a b:ls",
        "shell:ls\0reboot:",
        "exec",
        "sync:/sdcard",
        "abb:",
        // What would restart the daemon, or have it listen elsewhere.
        "reboot:",
        "reboot:bootloader",
        "tcpip:5555",
        "usb:",
        "root:",
        "unroot:",
        "remount:",
        "disable-verity:",
        "enable-verity:",
        // What leads out of the device.
        "reverse:forward:tcp:8081;tcp:22",
        "reverse:list-forward",
        "tcp:80:192.0.2.4",
        "tcp:5037:10.0.2.2",
        "tcp:localhost:80",
        "tcp:",
        "tcp:+80",
        "tcp:65536",
        "vsock:2:5555",
        "host:version",
        "host:kill",
        "host-serial:emulator-5554:shell:ls",
        "host:connect:192.0.2.4:5555",
        "dev:/dev/tty",
        "local:/data/socket",
        "localabstract:",
        "localabstract:a\0b",
        "framebuffer:",
        "jdwp:",
        "jdwp:1:2",
        "track-app",
        "sideload:1",
        "backup:all",
        "later:thing",
        &long,
    ] {
        assert_eq!(Service::parse(name), None, "{name:?}");
    }
}

#[test]
fn a_banner_gives_plain_names_and_the_features_that_pass() {
    let banner = "device::ro.product.name=sdk phone\n1;ro.product.model=Pixel;x;\
        ro.product.device=emu64a;features=abb,shell_v2,delayed_ack,track_app,libusb\0";
    let about = AdbAbout::from_banner(banner.as_bytes());
    assert_eq!(about.product, "sdk_phone_1");
    assert_eq!(about.model, "Pixel");
    assert_eq!(about.device, "emu64a");
    assert_eq!(about.features, ["shell_v2", "abb"]);
    for odd in ["", "device", "device::", "device::features"] {
        assert_eq!(
            AdbAbout::from_banner(odd.as_bytes()),
            AdbAbout::default(),
            "{odd:?}"
        );
    }
    let long = AdbAbout {
        model: "a".repeat(1000),
        ..AdbAbout::default()
    };
    assert_eq!(long.clean().model.len(), 64);
}

#[test]
fn the_adb_requests_keep_their_shape() {
    for (head, wire) in [
        (service("sync:"), r#"{"op":"adb","service":"sync:"}"#),
        (Head::AdbDevice {}, r#"{"op":"adb_device"}"#),
    ] {
        assert_eq!(serde_json::to_string(&head).unwrap(), wire);
        assert_eq!(serde_json::from_str::<Head>(wire).unwrap(), head);
    }
    // An answer without a device looks as it always did.
    let answer = serde_json::to_string(&Answer::code(Code::Ok)).unwrap();
    assert!(!answer.contains("adb"), "{answer}");
}

#[tokio::test]
async fn a_service_carries_bytes_both_ways_and_delivers_the_last_ones() {
    let (fixture, shell) = rig(adb(), STALL).await;
    let (mut stream, answer) = ask(&fixture.opener, service("shell,v2,raw:cat")).await;
    assert_eq!(answer.code, Code::Ok);
    let (name, mut program) = shell.last();
    assert_eq!(name, "shell,v2,raw:cat");
    stream.write_all(b"in").await.unwrap();
    stream.flush().await.unwrap();
    let mut read = [0; 2];
    program.read_exact(&mut read).await.unwrap();
    assert_eq!(&read, b"in");
    program.write_all(b"the last words").await.unwrap();
    drop(program);
    assert_eq!(rest(&mut stream).await, b"the last words");
}

#[tokio::test]
async fn a_service_ends_with_its_client_after_the_clients_last_bytes() {
    // A program that does not end by itself is not waited for.
    let (fixture, shell) = rig(adb(), Duration::from_millis(200)).await;
    let (mut stream, _) = ask(&fixture.opener, service("exec:cat")).await;
    let (_, mut program) = shell.last();
    stream.write_all(b"last").await.unwrap();
    stream.shutdown().await.unwrap();
    assert_eq!(rest(&mut program).await, b"last");
    assert_eq!(rest(&mut stream).await, b"");
    assert!(program.write_all(&[0; 4096]).await.is_err());
}

#[tokio::test]
async fn a_service_that_does_not_pass_never_reaches_the_device() {
    let (fixture, shell) = rig(vec![Feature::Adb, Feature::Ports], STALL).await;
    for name in [
        "reboot:",
        "tcpip:5555",
        "reverse:forward:tcp:1;tcp:2",
        "tcp:22:192.0.2.4",
    ] {
        let (_, answer) = ask(&fixture.opener, service(name)).await;
        assert_eq!(answer.code, Code::AdbService, "{name}");
        assert_eq!(answer.message, Code::AdbService.sentence());
    }
    assert!(shell.opened.lock().unwrap().is_empty());
    assert!(shell.connected.lock().unwrap().is_empty());
}

#[tokio::test]
async fn adb_needs_its_own_feature_and_a_device_that_has_it() {
    let (fixture, shell) = rig(vec![Feature::Files, Feature::Ports], STALL).await;
    for head in [service("shell:ls"), Head::AdbDevice {}] {
        let (_, answer) = ask(&fixture.opener, head).await;
        assert_eq!(answer.code, Code::NotAllowed);
        assert_eq!(answer.message, NO_ADB);
    }
    assert!(shell.opened.lock().unwrap().is_empty());
    let without = self::fixture(None, adb(), STALL).await;
    let (_, answer) = ask(&without.opener, service("shell:ls")).await;
    assert_eq!(answer.code, Code::Unsupported);
}

#[tokio::test]
async fn a_tcp_service_goes_through_the_ports_of_the_hold() {
    // The Mac offers ports, and the pool allows only adb.
    let (narrowed, shell) = rig(adb(), STALL).await;
    let (_, answer) = ask(&narrowed.opener, service("tcp:9000")).await;
    assert_eq!(answer.code, Code::NotAllowed);
    assert_eq!(answer.message, NO_PORTS);
    assert!(shell.connected.lock().unwrap().is_empty());

    let (fixture, shell) = rig(vec![Feature::Adb, Feature::Ports], STALL).await;
    for (port, code) in [(80, Code::InvalidRequest), (5555, Code::AdbPort)] {
        let (_, answer) = ask(&fixture.opener, service(&format!("tcp:{port}"))).await;
        assert_eq!(answer.code, code, "{port}");
    }
    let mut open = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        let (stream, answer) = ask(&fixture.opener, service("tcp:9000")).await;
        assert_eq!(answer.code, Code::Ok);
        open.push(stream);
    }
    let (_, answer) = ask(&fixture.opener, service("tcp:9000")).await;
    assert_eq!(answer.code, Code::Busy, "the bound of the port rules");
    let (port, mut server) = shell.connected.lock().unwrap().remove(0);
    assert_eq!(port, 9000);
    server.write_all(b"hello").await.unwrap();
    drop(server);
    assert_eq!(rest(&mut open[0]).await, b"hello");
    // The device's adb never sees such a service.
    assert!(shell.opened.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_hold_runs_only_so_many_services_and_files_still_move() {
    let (fixture, shell) = rig(vec![Feature::Adb, Feature::Files], STALL).await;
    let mut open = Vec::new();
    for _ in 0..MAX_ADB_SERVICES {
        let (stream, answer) = ask(&fixture.opener, service("shell:sleep 60")).await;
        assert_eq!(answer.code, Code::Ok);
        open.push(stream);
    }
    let (_, answer) = ask(&fixture.opener, service("shell:ls")).await;
    assert_eq!(answer.code, Code::Busy);
    assert_eq!(answer.message, SERVICES_BUSY);
    assert_eq!(ask(&fixture.opener, Head::List {}).await.1.code, Code::Ok);
    // The place of one that ended is free again.
    drop(shell.last());
    let ends = async {
        while ask(&fixture.opener, service("shell:ls")).await.1.code != Code::Ok {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), ends)
        .await
        .expect("a place is free");
}

#[tokio::test]
async fn an_adb_client_hears_only_what_works_here() {
    let (fixture, _shell) = rig(adb(), STALL).await;
    let (_, answer) = ask(&fixture.opener, Head::AdbDevice {}).await;
    let about = answer.adb.expect("the device");
    assert_eq!(about.product, "sdk_phone");
    assert_eq!(about.features, ["shell_v2"]);
}

#[tokio::test]
async fn a_running_command_is_activity_and_an_open_socket_is_not() {
    let (fixture, _shell) = rig(adb(), STALL).await;
    let activity = fixture.activity.clone();
    let moved = async |since: Option<tokio::time::Instant>| {
        // The channel of the test counts running work every 50 milliseconds.
        until(Duration::from_secs(2), || activity.last() > since).await
    };
    let (socket, answer) = ask(&fixture.opener, service("localabstract:a")).await;
    assert_eq!(answer.code, Code::Ok);
    let opened = activity.last();
    assert!(opened.is_some());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(activity.last(), opened);
    let (_command, _) = ask(&fixture.opener, service("shell:sleep 60")).await;
    assert!(moved(activity.last()).await, "it counts while it runs");
    drop(socket);
}

// MARK: Holds

/// A claimed hold on a registry with `features`, its device and its channel.
async fn hold(
    folder: &Path,
    features: Vec<Feature>,
) -> (
    Arc<dyn DeviceAgent>,
    Arc<Shell>,
    mux::Opener,
    tokio::task::JoinHandle<()>,
) {
    hold_on(folder, features, Agent::default()).await
}

/// As [`hold`], with the agent of the device given.
async fn hold_on(
    folder: &Path,
    features: Vec<Feature>,
    inner: Agent,
) -> (
    Arc<dyn DeviceAgent>,
    Arc<Shell>,
    mux::Opener,
    tokio::task::JoinHandle<()>,
) {
    let config = LeaseConfig {
        folder: folder.to_owned(),
        features,
        ports: Some(PortList::parse("8081,3000-3999").unwrap()),
        keep_free: MIN_FREE_BYTES,
    };
    let registry = Registry::open_with(&config, plenty(), STALL).unwrap();
    let shell = Arc::new(Shell::default());
    let inner = Arc::new(Agent {
        device: Some(Arc::new(WithAdb(shell.clone()))),
        ..inner
    });
    let agent = registry
        .wrap("circuit".into(), "device".into(), inner)
        .unwrap();
    agent.claim().await.unwrap();
    let (mac, client) = tokio::io::duplex(1 << 20);
    next_slot(&registry, "circuit")
        .await
        .send(Delivery {
            socket: Box::new(mac),
            // A hub that hands out more than the Mac offers.
            allow: Feature::ALL.to_vec(),
            pool_ports: Some(PortList::parse("8081,9000").unwrap()),
            permit: None,
        })
        .ok()
        .unwrap();
    let (opener, drive) = mux::client(client.compat(), drop);
    (agent, shell, opener, tokio::spawn(drive))
}

#[tokio::test]
async fn services_end_with_the_hold() {
    let folder = tempfile::tempdir().unwrap();
    let (agent, shell, opener, _drive) =
        hold(folder.path(), vec![Feature::Files, Feature::Adb]).await;
    let (mut stream, answer) = ask(&opener, service("shell:sleep 60")).await;
    assert_eq!(answer.code, Code::Ok);
    let (_, mut program) = shell.last();
    agent.release().await;
    assert!(shell.closed.load(Ordering::SeqCst));
    assert_eq!(rest(&mut program).await, b"");
    assert!(!matches!(stream.read(&mut [0]).await, Ok(1..)));
}

#[tokio::test]
async fn a_mac_that_does_not_offer_adb_has_none() {
    let folder = tempfile::tempdir().unwrap();
    let (agent, shell, opener, _drive) = hold(folder.path(), vec![Feature::Files]).await;
    let (_, answer) = ask(&opener, service("shell:ls")).await;
    assert_ne!(answer.code, Code::Ok);
    assert!(shell.opened.lock().unwrap().is_empty());
    agent.release().await;
}

#[tokio::test]
async fn no_receipt_of_an_install_stays_certain_once_a_command_ran() {
    let folder = tempfile::tempdir().unwrap();
    let (agent, _shell, opener, _drive) = hold(folder.path(), adb()).await;
    let before = agent.lease_installs();
    assert_eq!(agent.lease_installs(), before);
    // Asking about the device runs nothing on it.
    ask(&opener, Head::AdbDevice {}).await;
    assert_eq!(agent.lease_installs(), before);
    let (stream, _) = ask(&opener, service("shell:ls")).await;
    drop(stream);
    // Also later: what a shell started may install after the shell ended.
    let (first, second) = (agent.lease_installs(), agent.lease_installs());
    assert!(before < first && first < second);
    agent.release().await;
}

#[tokio::test]
async fn a_port_an_adb_client_opens_has_to_be_on_the_lists_too() {
    let folder = tempfile::tempdir().unwrap();
    let (agent, shell, opener, _drive) =
        hold(folder.path(), vec![Feature::Adb, Feature::Ports]).await;
    // In the Mac's list only, in the pool's only, and in neither.
    for port in [3000, 9000, 5000] {
        let (_, answer) = ask(&opener, service(&format!("tcp:{port}"))).await;
        assert_eq!(answer.code, Code::PortNotAllowed, "{port}");
    }
    assert!(shell.connected.lock().unwrap().is_empty());
    let (_stream, answer) = ask(&opener, service("tcp:8081")).await;
    assert_eq!(answer.code, Code::Ok, "{}", answer.message);
    agent.release().await;
}

#[tokio::test]
async fn a_service_the_machine_does_not_admit_opens_nothing_and_leaves_no_mark() {
    let folder = tempfile::tempdir().unwrap();
    let (agent, shell, opener, _drive) = hold(folder.path(), adb()).await;
    shell.short.store(true, Ordering::SeqCst);
    let (_, answer) = ask(&opener, service("sync:")).await;
    assert_eq!(answer.code, Code::InsufficientDisk);
    assert_eq!(answer.message, Code::InsufficientDisk.sentence());
    assert!(shell.opened.lock().unwrap().is_empty());
    let installs = agent.lease_installs();
    assert_eq!(agent.lease_installs(), installs);
    let (_shell, answer) = ask(&opener, service("shell:ls")).await;
    assert_eq!(answer.code, Code::Ok);
    agent.release().await;
}

async fn save(agent: &Arc<dyn DeviceAgent>) -> Reply {
    let arguments = serde_json::json!({"name": "shop@1", "save": "5f2a"});
    let request = Request {
        tool: SAVE_BASELINE.into(),
        arguments: arguments.as_object().unwrap().clone(),
    };
    agent.call(request, CancellationToken::new()).await
}

#[tokio::test]
async fn a_device_that_ran_an_adb_service_is_not_saved() {
    let folder = tempfile::tempdir().unwrap();
    let (agent, _shell, opener, _drive) = hold(folder.path(), adb()).await;
    let (stream, _) = ask(&opener, service("shell:ls")).await;
    drop(stream);
    let reply = save(&agent).await;
    assert!(matches!(reply, Reply::Failed { message } if message == SAVE_COMMANDS));
    agent.release().await;
}

#[tokio::test]
async fn no_adb_service_starts_once_the_device_is_saved() {
    let folder = tempfile::tempdir().unwrap();
    let (agent, shell, opener, _drive) = hold(folder.path(), adb()).await;
    // Asking what the device is changes nothing on it.
    ask(&opener, Head::AdbDevice {}).await;
    assert!(matches!(save(&agent).await, Reply::Done { .. }));
    let (_, answer) = ask(&opener, service("shell:ls")).await;
    assert_eq!(answer.code, Code::Busy);
    assert!(shell.opened.lock().unwrap().is_empty());
    agent.release().await;
}

#[tokio::test]
async fn adb_goes_on_after_a_save_that_was_refused() {
    let folder = tempfile::tempdir().unwrap();
    let refusing = Agent {
        refuses: true,
        ..Agent::default()
    };
    let (agent, _shell, opener, _drive) = hold_on(folder.path(), adb(), refusing).await;
    assert!(matches!(save(&agent).await, Reply::Failed { .. }));
    let (_stream, answer) = ask(&opener, service("shell:ls")).await;
    assert_eq!(answer.code, Code::Ok);
    agent.release().await;
}
