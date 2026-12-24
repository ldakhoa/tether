//! The adb endpoint, asked the way adb asks its server, with real loopback sockets on this machine
//! and a device made for the test.

use tether_hub_link::lease::adb::AdbDevice;
use tether_hub_link::lease::scope::Io;
use tether_hub_link::lease::{AdbAbout, MAX_ADB_SERVICE, MAX_ADB_SERVICES, NO_ADB, NO_PORTS};
use tokio::net::TcpStream;

use super::super::adb::Endpoint;
use super::ports::{Ported, closed, echoes, eventually, mac};
use super::*;

/// Every service sends back what it hears, and `done` once its client ended its side.
#[async_trait::async_trait]
impl AdbDevice for Ported {
    async fn about(&self) -> Result<AdbAbout, Code> {
        Ok(AdbAbout {
            product: "sdk_phone".into(),
            model: "Test\nphone".into(),
            features: vec!["shell_v2".into(), "cmd".into(), "track_app".into()],
            ..AdbAbout::default()
        })
    }

    async fn open(&self, service: &str) -> Result<Box<dyn Io>, Code> {
        self.services.lock().unwrap().push(service.into());
        let (ours, theirs) = tokio::io::duplex(1024);
        tokio::spawn(async move {
            let (mut read, mut write) = tokio::io::split(theirs);
            let _ = tokio::io::copy(&mut read, &mut write).await;
            let _ = write.write_all(b"done").await;
        });
        Ok(Box::new(ours))
    }

    async fn close(&self) {}
}

async fn send(endpoint: &Endpoint, requests: &[&str]) -> TcpStream {
    let mut tool = TcpStream::connect(("127.0.0.1", endpoint.port))
        .await
        .unwrap();
    for request in requests {
        let request = format!("{:04x}{request}", request.len());
        tool.write_all(request.as_bytes()).await.unwrap();
    }
    tool
}

/// What a tool reads until the endpoint closes the connection.
async fn all(mut tool: TcpStream) -> String {
    let mut answer = String::new();
    tokio::time::timeout(Duration::from_secs(5), tool.read_to_string(&mut answer))
        .await
        .expect("the endpoint closes the connection")
        .unwrap();
    answer
}

async fn asked(endpoint: &Endpoint, request: &str) -> String {
    all(send(endpoint, &[request]).await).await
}

async fn okay(tool: &mut TcpStream) {
    let mut word = [0; 4];
    tool.read_exact(&mut word).await.unwrap();
    assert_eq!(&word, b"OKAY");
}

fn text(answer: &str) -> String {
    format!("OKAY{:04x}{answer}", answer.len())
}

fn both() -> Vec<Feature> {
    vec![Feature::Ports, Feature::Adb]
}

#[tokio::test]
async fn tools_find_one_device_under_a_serial_of_its_own() {
    let mac = mac(vec![Feature::Adb]);
    let endpoint = mac.channel.adb().await.unwrap();
    // Asking again names the same endpoint.
    assert_eq!(mac.channel.adb().await.unwrap(), endpoint);
    let Endpoint { port, serial } = endpoint.clone();
    assert_eq!(
        endpoint.environment(),
        [
            ("ADB_SERVER_SOCKET", format!("tcp:127.0.0.1:{port}")),
            ("ANDROID_ADB_SERVER_PORT", port.to_string()),
            ("ANDROID_SERIAL", serial.clone()),
        ]
    );
    assert!(!serial.starts_with("emulator-"));
    assert_eq!(asked(&endpoint, "host:version").await, text("0029"));
    assert_eq!(
        asked(&endpoint, "host:devices").await,
        text(&format!("{serial}\tdevice\n"))
    );
    // Names of the device cannot add a line to the list, nor a feature that is not passed on.
    let long = asked(&endpoint, "host:devices-l").await;
    assert!(
        long.ends_with(" device product:sdk_phone model:Test_phone transport_id:1\n"),
        "{long}"
    );
    for features in [
        "host:features".to_owned(),
        format!("host-serial:{serial}:features"),
        "host-transport-id:1:features".into(),
    ] {
        assert_eq!(asked(&endpoint, &features).await, text("shell_v2,cmd"));
    }
    assert_eq!(asked(&endpoint, "host:get-state").await, text("device"));
    assert_eq!(asked(&endpoint, "host:get-serialno").await, text(&serial));
    let ready = asked(&endpoint, "host:wait-for-any-device").await;
    assert_eq!(ready, "OKAYOKAY");
    // A list that is followed stays open with its first answer.
    let mut follows = send(&endpoint, &["host:track-devices"]).await;
    okay(&mut follows).await;
    let mut list = vec![0; 4 + serial.len() + "\tdevice\n".len()];
    follows.read_exact(&mut list).await.unwrap();
    let more = tokio::time::timeout(Duration::from_millis(200), follows.read(&mut [0])).await;
    assert!(more.is_err(), "the connection ended or said more");
}

#[tokio::test]
async fn a_program_with_only_the_address_can_tell_whether_the_endpoint_is_still_there() {
    let mac = mac(vec![Feature::Adb]);
    let endpoint = mac.channel.adb().await.unwrap();
    let answers = async |endpoint: &Endpoint| {
        let endpoint = endpoint.clone();
        let asked = tokio::task::spawn_blocking(move || endpoint.answers());
        asked.await.unwrap()
    };
    assert!(answers(&endpoint).await);
    // The same port under another name is another program's.
    let other = Endpoint {
        serial: "tether-1".into(),
        ..endpoint.clone()
    };
    assert!(!answers(&other).await);
    mac.cancel.cancel();
    let until = tokio::time::Instant::now() + Duration::from_secs(20);
    while answers(&endpoint).await {
        assert!(tokio::time::Instant::now() < until, "it still answers");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_command_reaches_the_device_and_its_last_answer_the_tool() {
    let mac = mac(vec![Feature::Adb]);
    let endpoint = mac.channel.adb().await.unwrap();
    let transport = format!("host:transport:{}", endpoint.serial);
    let mut tool = send(&endpoint, &[&transport, "shell,v2,raw:cat"]).await;
    okay(&mut tool).await;
    okay(&mut tool).await;
    echoes(&mut tool).await;
    // The tool ends its side and still reads what the command says last.
    tool.shutdown().await.unwrap();
    assert_eq!(all(tool).await, "done");
    // The newer way to choose the device also names its number.
    let mut tool = send(&endpoint, &["host:tport:any", "sync:"]).await;
    okay(&mut tool).await;
    let mut number = [0; 8];
    tool.read_exact(&mut number).await.unwrap();
    assert_eq!(u64::from_le_bytes(number), 1);
    okay(&mut tool).await;
    echoes(&mut tool).await;
    assert_eq!(
        *mac.device.services.lock().unwrap(),
        ["shell,v2,raw:cat", "sync:"]
    );
}

#[tokio::test]
async fn other_devices_and_the_server_itself_are_out_of_reach() {
    let mac = mac(both());
    let endpoint = mac.channel.adb().await.unwrap();
    for request in [
        "host:kill",
        "host:connect:192.0.2.4:5555",
        "host:disconnect:",
        "host:disconnect:192.0.2.4:5555",
        "host:pair:123456:192.0.2.4:37000",
        "host:reconnect",
        "host:reconnect-offline",
        "host:emulator:5555",
        "host:mdns:services",
        "host:wait-for-any-disconnect",
        "host:wait-for-usb-device",
        "host:transport:emulator-5554",
        "host:transport:192.0.2.4:5555",
        "host:transport-usb",
        "host:transport-id:2",
        "host:tport:serial:emulator-5554",
        "host:tport:usb",
        "host-usb:features",
        "host-serial:emulator-5554:features",
        "host-serial:192.0.2.4:5555:features",
        "host-transport-id:2:features",
        // A command before a device is chosen, and a request of no kind.
        "shell:ls",
        "nonsense",
    ] {
        let answer = asked(&endpoint, request).await;
        assert!(answer.starts_with("FAIL"), "{request}: {answer}");
    }
    // The endpoint is still there, and refuses the device's own daemon the same.
    for service in [
        "reboot:",
        "root:",
        "usb:",
        "tcpip:5555",
        "tcp:80:example.com",
        "reverse:forward:localabstract:a;tcp:3000",
        "reverse:forward:tcp:8081;localfilesystem:/tmp/a",
        "reverse:nonsense",
        "host:kill",
    ] {
        let mut tool = send(&endpoint, &["host:transport-any", service]).await;
        okay(&mut tool).await;
        let answer = all(tool).await;
        assert!(answer.contains("FAIL"), "{service}: {answer}");
    }
    assert!(mac.device.services.lock().unwrap().is_empty());
    assert!(mac.channel.rules().is_empty());
    // A browser's request is no request here.
    let mut page = TcpStream::connect(("127.0.0.1", endpoint.port))
        .await
        .unwrap();
    page.write_all(b"POST").await.unwrap();
    assert!(closed(&mut page).await);
}

#[tokio::test]
async fn forward_and_reverse_are_port_rules_of_the_hold() {
    let mac = mac(both());
    let endpoint = mac.channel.adb().await.unwrap();
    let on_host = |request: &str| format!("host-serial:{}:{request}", endpoint.serial);
    let opened = asked(&endpoint, &on_host("forward:tcp:0;tcp:9000")).await;
    let local: u16 = opened
        .strip_prefix("OKAYOKAY")
        .map(|port| port[4..].parse().unwrap())
        .unwrap_or_else(|| panic!("{opened}"));
    let mut program = TcpStream::connect(("127.0.0.1", local)).await.unwrap();
    echoes(&mut program).await;
    // The hold's own list and adb's are one, and a tool that asks again gets the same port.
    let rule = mac.channel.rules().remove(0);
    assert_eq!((rule.device_port, rule.local_port), (9000, local));
    let again = asked(&endpoint, &on_host("forward:tcp:0;tcp:9000")).await;
    assert_eq!(again, opened);
    let listed = asked(&endpoint, "host:list-forward").await;
    let line = format!("{} tcp:{local} tcp:9000\n", endpoint.serial);
    assert_eq!(listed, text(&line));
    // A rule on a port that has one takes its place, unless the tool forbids that.
    let kept = on_host(&format!("forward:norebind:tcp:{local};tcp:9001"));
    assert!(asked(&endpoint, &kept).await.starts_with("FAIL"));
    let moved = on_host(&format!("forward:tcp:{local};tcp:9001"));
    assert_eq!(asked(&endpoint, &moved).await, "OKAYOKAY");
    assert!(closed(&mut program).await);
    assert_eq!(mac.channel.rules()[0].device_port, 9001);
    let ended = on_host(&format!("killforward:tcp:{local}"));
    assert_eq!(asked(&endpoint, &ended).await, "OKAYOKAY");
    assert!(asked(&endpoint, &ended).await.starts_with("FAIL"));

    let reverse = async |request: &str| {
        let mut tool = send(&endpoint, &["host:transport-any", request]).await;
        okay(&mut tool).await;
        all(tool).await
    };
    for _ in 0..2 {
        assert_eq!(
            reverse("reverse:forward:tcp:8081;tcp:3000").await,
            "OKAYOKAY"
        );
    }
    let rule = mac.channel.rules().remove(0);
    assert_eq!((rule.device_port, rule.local_port), (8081, 3000));
    assert_eq!(
        reverse("reverse:list-forward").await,
        text("(reverse) tcp:8081 tcp:3000\n")
    );
    // The device never hears of it: its own rule would open the Mac's ports instead.
    assert!(mac.device.services.lock().unwrap().is_empty());
    assert_eq!(reverse("reverse:killforward-all").await, "OKAYOKAY");
    assert!(mac.channel.rules().is_empty());
}

#[tokio::test]
async fn adb_and_ports_are_allowed_one_by_one() {
    let ports_only = mac(vec![Feature::Ports]);
    match ports_only.channel.adb().await {
        Err(ChannelError::Answered { code, message }) => {
            assert_eq!((code, &*message), (Code::NotAllowed, NO_ADB));
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    let adb_only = mac(vec![Feature::Adb]);
    let endpoint = adb_only.channel.adb().await.unwrap();
    let refused = asked(&endpoint, "host:forward:tcp:0;tcp:9000").await;
    assert!(refused.starts_with("FAIL") && refused.ends_with(NO_PORTS));
    let mut tool = send(&endpoint, &["host:transport-any", "tcp:9000"]).await;
    okay(&mut tool).await;
    let refused = all(tool).await;
    assert!(refused.starts_with("FAIL") && refused.ends_with(NO_PORTS));
}

#[tokio::test]
async fn a_command_longer_than_a_request_may_be_is_refused_here() {
    let mac = mac(vec![Feature::Adb]);
    let endpoint = mac.channel.adb().await.unwrap();
    // The second one is short enough, but not once it is written as JSON.
    for service in [
        format!("shell:{}", "a".repeat(MAX_ADB_SERVICE)),
        format!("abb_exec:{}", "\0".repeat(MAX_ADB_SERVICE - 100)),
    ] {
        let mut tool = send(&endpoint, &["host:transport-any", &service]).await;
        okay(&mut tool).await;
        let answer = all(tool).await;
        assert!(answer.contains("too long"), "{answer}");
    }
    assert!(!mac.channel.is_closed());
}

#[tokio::test]
async fn the_endpoint_ends_with_the_hold_and_takes_so_many_connections() {
    let mac = mac(vec![Feature::Adb]);
    let endpoint = mac.channel.adb().await.unwrap();
    let mut tools = Vec::new();
    for _ in 0..2 * MAX_ADB_SERVICES {
        let mut tool = send(&endpoint, &["host:track-devices"]).await;
        okay(&mut tool).await;
        tools.push(tool);
    }
    let mut late = TcpStream::connect(("127.0.0.1", endpoint.port))
        .await
        .unwrap();
    assert!(closed(&mut late).await);
    // One that ends makes room.
    tools.pop();
    let mut version = String::new();
    for _ in 0..500 {
        let mut tool = send(&endpoint, &["host:version"]).await;
        version.clear();
        let _ = tool.read_to_string(&mut version).await;
        if !version.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(version, text("0029"));

    mac.cancel.cancel();
    eventually("the channel ended", || mac.channel.is_closed()).await;
    let mut tool = tools.pop().unwrap();
    let mut rest = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), tool.read_to_end(&mut rest))
        .await
        .expect("the connection ends with the hold");
    let mut open = true;
    for _ in 0..500 {
        open = TcpStream::connect(("127.0.0.1", endpoint.port))
            .await
            .is_ok();
        if !open {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!open, "the endpoint still listens");
}
