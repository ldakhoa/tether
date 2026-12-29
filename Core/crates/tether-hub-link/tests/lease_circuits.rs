//! Holds as the hub sees them through the connector: channel requests that nobody waits for any
//! more leave circuits for others, and a build that was cut off keeps its device out on every Mac.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tether_hub_link::agent::{
    ClaimError, DeviceAgent, MAX_REPLY, MAX_REQUEST, Reply, Request, build, receive,
    send as send_frame,
};
use tether_hub_link::byte_stream::WsByteStream;
use tether_hub_link::lab::{FEATURE_LAB_DEVICES, LAB_READY, LabSummary};
use tether_hub_link::lease::Feature;
use tether_hub_link::lease::markers::may_still_run;
use tether_hub_link::lease::scope::LeaseConfig;
use tether_hub_link::protocol::{CIRCUIT_PATH_PREFIX, CONTROL_PATH};
use tether_hub_link::{
    Connector, ConnectorConfig, DeviceSummary, HostActions, MemberRef, PROTOCOL_VERSION,
};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request as Upgrade, Response};
use tokio_util::sync::CancellationToken;

/// Less than a channel request waits for its hold's slot.
const AT_ONCE: Duration = Duration::from_secs(4);

type Socket = WebSocketStream<TcpStream>;

const DEVICE: &str = "00000000-0000-0000-0000-00000000A001";
const LAB_PHONE: &str = "lab-ios-0123abcd";

struct Mac {
    device: &'static str,
    folder: std::path::PathBuf,
    features: Vec<Feature>,
}

#[async_trait::async_trait]
impl HostActions for Mac {
    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        Err("no pairing in this test".into())
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        let lab = self.lab_devices().then(|| LabSummary {
            tags: Vec::new(),
            state: LAB_READY.into(),
            reason: None,
            form: None,
        });
        vec![DeviceSummary {
            id: self.device.into(),
            name: self.device.into(),
            kind: if lab.is_some() {
                "physical"
            } else {
                "simulator"
            }
            .into(),
            platform: "iOS".into(),
            os_version: lab.as_ref().map(|_| "17.0".into()),
            service_tier: None,
            worker_image: None,
            capabilities: Default::default(),
            state: "booted".into(),
            session: None,
            start: None,
            model: None,
            unavailable_reason: None,
            lab,
            tags: Vec::new(),
            traits: Default::default(),
        }]
    }

    fn allows_agents(&self) -> bool {
        true
    }

    fn agents_only(&self) -> bool {
        self.lab_devices()
    }

    fn lab_devices(&self) -> bool {
        self.device == LAB_PHONE
    }

    fn lease(&self) -> Option<LeaseConfig> {
        Some(LeaseConfig {
            folder: self.folder.clone(),
            features: self.features.clone(),
            ports: None,
            keep_free: tether_hub_link::lease::MIN_FREE_BYTES,
        })
    }

    fn agent(
        &self,
        _: String,
        _: tether_hub_link::watch::FrameSize,
    ) -> Option<Arc<dyn DeviceAgent>> {
        Some(Arc::new(Phone))
    }
}

struct Phone;

#[async_trait::async_trait]
impl DeviceAgent for Phone {
    async fn claim(&self) -> Result<(), ClaimError> {
        Ok(())
    }

    async fn renew(&self) -> bool {
        true
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        None
    }

    async fn call(&self, _: Request, _: CancellationToken) -> Reply {
        Reply::Done {
            text: "Done.".into(),
        }
    }

    /// The Mac's own tool goes on, whatever becomes of the hold.
    async fn install(&self, _: &build::Staged, _: CancellationToken) -> Reply {
        std::future::pending().await
    }

    async fn release(&self) {}
}

/// The next WebSocket the Mac dials, with its path.
async fn accept(hub: &TcpListener) -> (String, Socket) {
    let (stream, _) = timeout(AT_ONCE, hub.accept())
        .await
        .expect("the Mac dialled the hub at once")
        .unwrap();
    let (path, asked) = oneshot::channel();
    let socket =
        tokio_tungstenite::accept_hdr_async(stream, |request: &Upgrade, response: Response| {
            let _ = path.send(request.uri().path().to_owned());
            Ok(response)
        })
        .await
        .unwrap();
    (asked.await.unwrap(), socket)
}

async fn send(control: &mut Socket, message: serde_json::Value) {
    control
        .send(Message::text(message.to_string()))
        .await
        .unwrap();
}

/// A Mac that offers `device` and `features` and keeps its holds in `folder`, joined to a hub that
/// is this test. Returns the control channel and what the Mac said in its hello.
async fn join(
    folder: &tempfile::TempDir,
    device: &'static str,
    features: Vec<Feature>,
) -> (TcpListener, Connector, Socket, String) {
    let hub = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = ConnectorConfig::new(
        format!("http://{}", hub.local_addr().unwrap()),
        "token",
        "127.0.0.1:9".parse().unwrap(),
    );
    config.sessions = true;
    config.load_source = None;
    let mac = Mac {
        device,
        folder: folder.path().join("Lease Files"),
        features,
    };
    let connector = Connector::start(config, Arc::new(mac)).unwrap();
    let (path, mut control) = accept(&hub).await;
    assert_eq!(path, CONTROL_PATH);
    let hello = timeout(AT_ONCE, control.next()).await.unwrap();
    let Some(Ok(Message::Text(hello))) = hello else {
        panic!("expected a hello");
    };
    send(
        &mut control,
        json!({
            "type": "welcome", "protocol": PROTOCOL_VERSION,
            "host_id": "studio", "host_name": "Studio", "features": [FEATURE_LAB_DEVICES],
        }),
    )
    .await;
    (hub, connector, control, hello.to_string())
}

#[tokio::test]
async fn abandoned_channel_requests_leave_circuits_for_other_agents() {
    let folder = tempfile::tempdir().unwrap();
    let (hub, connector, mut control, _) = join(&folder, DEVICE, vec![Feature::Files]).await;
    let agent = |circuit: &str, device: &str| json!({"type":"open_agent_circuit","circuit":circuit,"device":device});
    let channel = |circuit: &str| json!({"type":"open_lease_channel","circuit":circuit,"agent_circuit":"first","allow":["files"]});
    send(&mut control, agent("first", DEVICE)).await;
    let (path, _first) = accept(&hub).await;
    assert_eq!(path, format!("{CIRCUIT_PATH_PREFIX}first"));
    // The hold takes its channel, so every further request waits.
    tokio::time::sleep(Duration::from_millis(300)).await;
    send(&mut control, channel("channel")).await;
    let (path, _channel) = accept(&hub).await;
    assert_eq!(path, format!("{CIRCUIT_PATH_PREFIX}channel"));
    for number in 0..200 {
        send(&mut control, channel(&format!("waiting-{number}"))).await;
    }
    send(
        &mut control,
        agent("second", "00000000-0000-0000-0000-00000000A002"),
    )
    .await;
    let (path, _second) = accept(&hub).await;
    assert_eq!(path, format!("{CIRCUIT_PATH_PREFIX}second"));
    connector.stop().await;
}

/// The request is ignored where the owner said no, and one with a rate the hub may not ask for.
#[tokio::test]
async fn a_screen_is_dialled_only_where_it_was_turned_on() {
    for (features, offered) in [(vec![Feature::Screen], true), (vec![Feature::Files], false)] {
        let folder = tempfile::tempdir().unwrap();
        let (hub, connector, mut control, hello) = join(&folder, DEVICE, features).await;
        assert_eq!(hello.contains(Feature::Screen.hello()), offered);
        let agent = json!({"type":"open_agent_circuit","circuit":"first","device":DEVICE});
        send(&mut control, agent).await;
        let (_, _hold) = accept(&hub).await;
        // This device has no screen of its own, so even a Mac that offers one dials nothing.
        for fps in [json!(null), json!(5), json!(16)] {
            let screen = json!({"type":"open_lease_screen","circuit":"screen","agent_circuit":"first","jpeg_fps":fps});
            send(&mut control, screen).await;
        }
        let dialled = timeout(Duration::from_millis(500), hub.accept()).await;
        assert!(dialled.is_err());
        connector.stop().await;
    }
}

#[tokio::test]
async fn a_mac_that_offers_no_files_keeps_a_device_out_after_a_build_was_cut_off() {
    let folder = tempfile::tempdir().unwrap();
    let (state, says) = cut_off_a_build(&folder, DEVICE).await;
    assert_eq!(state, json!("unavailable"));
    assert!(says.contains("still running on this device"), "{says}");
}

/// Nobody sees an install finish that the phone goes on with after its hold: without this the lab
/// would clean the phone too early and offer it.
#[tokio::test]
async fn a_lab_phone_is_not_offered_after_a_build_was_cut_off() {
    let folder = tempfile::tempdir().unwrap();
    let (state, says) = cut_off_a_build(&folder, LAB_PHONE).await;
    assert_eq!(state, json!("cleaning"));
    assert!(says.contains("still be running on this phone"), "{says}");
    let leases = folder.path().join("Lease Files");
    assert!(may_still_run(&leases, LAB_PHONE, 0));
}

/// Drops the hub's side of a hold on `device` while it installs a build. Returns the state the Mac
/// then reports for the device, a lab phone's own, and why it is not offered.
async fn cut_off_a_build(
    folder: &tempfile::TempDir,
    device: &'static str,
) -> (serde_json::Value, String) {
    let (hub, connector, mut control, hello) = join(folder, device, Vec::new()).await;
    for feature in Feature::ALL {
        assert!(!hello.contains(feature.hello()), "{hello}");
    }
    let open = json!({
        "type": "open_agent_circuit", "circuit": "first", "device": device,
        "library_transfers": true,
    });
    send(&mut control, open).await;
    let (_, socket) = accept(&hub).await;
    let mut hold = WsByteStream::new(socket);
    let ready: Reply = receive(&mut hold, MAX_REPLY).await.unwrap();
    assert!(matches!(ready, Reply::Ready));
    // It takes no channel for the hold.
    let channel = json!({
        "type": "open_lease_channel", "circuit": "channel", "agent_circuit": "first",
        "allow": ["files"],
    });
    send(&mut control, channel).await;

    let install = json!({"tool": "install_app", "arguments": {"buildId": 7}});
    send_frame(&mut hold, &install, MAX_REQUEST).await.unwrap();
    let wanted: Reply = receive(&mut hold, MAX_REPLY).await.unwrap();
    assert!(matches!(wanted, Reply::ReceiveBuild));
    let bytes = b"lakeside build";
    let head = build::Build {
        id: 7,
        platform: build::Platform::Ios,
        bytes: bytes.len() as u64,
        target: if device == LAB_PHONE {
            build::Target::Device
        } else {
            Default::default()
        },
    };
    send_frame(&mut hold, &head, 1024).await.unwrap();
    let digest = build::transfer(&mut bytes.as_slice(), &mut hold, bytes.len() as u64)
        .await
        .unwrap();
    tokio::io::AsyncWriteExt::write_all(&mut hold, &digest)
        .await
        .unwrap();
    assert!(
        timeout(Duration::from_millis(300), hub.accept())
            .await
            .is_err()
    );
    drop(hold);

    let reported = async {
        while let Some(Ok(message)) = control.next().await {
            let Message::Text(text) = message else {
                continue;
            };
            let message: serde_json::Value = serde_json::from_str(&text).unwrap();
            let row = &message["devices"][0];
            if let Some(reason) = row["unavailable_reason"].as_str() {
                let state = row["lab"].get("state").unwrap_or(&row["state"]);
                return Some((state.clone(), reason.to_owned()));
            }
        }
        None
    };
    let reported = timeout(Duration::from_secs(15), reported).await.unwrap();
    connector.stop().await;
    reported.expect("the Mac reports the device")
}
