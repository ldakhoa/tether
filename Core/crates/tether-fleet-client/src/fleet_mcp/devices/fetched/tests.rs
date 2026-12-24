use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use tether_hub_link::WsByteStream;
use tether_hub_link::agent::{MAX_REPLY, MAX_REQUEST, Reply, Request, receive, send};
use tether_hub_link::lease::markers::HoldMarkers;
use tether_hub_link::lease::server::{self, Channel, LeaseDevice, Outcome};
use tether_hub_link::lease::store::Store;
use tether_hub_link::lease::{DeviceOperation, Feature, MAX_STREAMS, TOOL};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::task::JoinSet;
use tokio::time::{Duration, timeout};
use tokio_util::sync::CancellationToken;

use super::super::Devices;
use crate::download::tests::{BODY, Site};
use crate::download::trusting;
use crate::spec::FleetDeviceAccess;

/// A Mac's device that keeps what it was given to install.
#[derive(Default)]
pub(crate) struct Installer {
    installed: std::sync::Mutex<Vec<Vec<u8>>>,
}

#[async_trait::async_trait]
impl LeaseDevice for Installer {
    async fn run(&self, operation: DeviceOperation, _cancel: CancellationToken) -> Outcome {
        if let DeviceOperation::Install { bundle } = operation {
            let package = std::fs::read(bundle).unwrap();
            self.installed.lock().unwrap().push(package);
        }
        tether_hub_link::lease::Code::Ok.into()
    }
}

pub(crate) fn channel(folder: &std::path::Path, device: Arc<Installer>) -> Arc<Channel> {
    Arc::new(Channel {
        store: Store::new(
            folder.join("lease"),
            Arc::new(|_: &std::path::Path| Ok(u64::MAX / 4)),
        ),
        device: Some(device),
        allow: vec![Feature::Files],
        pool_ports: None,
        cancel: CancellationToken::new(),
        stall: Duration::from_secs(5),
        operations: Default::default(),
        working: Duration::from_millis(50),
        installs: Default::default(),
        on_device: Default::default(),
        markers: HoldMarkers::begin(&folder.join("lease"), "device").unwrap(),
        ports: None,
        adb: None,
        activity: Default::default(),
        transfers: Arc::new(tokio::sync::Semaphore::new(MAX_STREAMS)),
    })
}

/// The hub and the Mac of one hold: its attach circuit, then each lease channel asked for.
pub(crate) async fn hub(listener: &TcpListener, channel: Arc<Channel>) {
    hub_that_loses(listener, channel, Arc::default()).await;
}

/// As [`hub`], where `lost` ends the lease channels open by then and the hold goes on.
pub(crate) async fn hub_that_loses(
    listener: &TcpListener,
    channel: Arc<Channel>,
    lost: Arc<Notify>,
) {
    let (socket, _) = listener.accept().await.unwrap();
    let socket = tokio_tungstenite::accept_async(socket).await.unwrap();
    let mut circuit = WsByteStream::new(socket);
    send(&mut circuit, &Reply::Ready, MAX_REPLY).await.unwrap();
    let mut channels = JoinSet::new();
    loop {
        tokio::select! {
            request = receive::<Request>(&mut circuit, MAX_REQUEST) => {
                let Ok(request) = request else {
                    break;
                };
                assert_eq!(request.tool, TOOL);
                let grant = json!({"key":"k".repeat(43),"allow":channel.allow}).to_string();
                let reply = Reply::Done { text: grant };
                send(&mut circuit, &reply, MAX_REPLY).await.unwrap();
            }
            accepted = listener.accept() => {
                let socket = tokio_tungstenite::accept_async(accepted.unwrap().0)
                    .await
                    .unwrap();
                let channel = channel.clone();
                let lost = lost.clone();
                channels.spawn(async move {
                    let mut streams = JoinSet::new();
                    tokio::select! {
                        () = lost.notified() => return,
                        () = server::serve(WsByteStream::new(socket), channel, &mut streams) => {}
                    }
                    while streams.join_next().await.is_some() {}
                });
            }
        }
    }
}

fn devices(origin: &str, site: &Site, files: Option<PathBuf>, private: bool) -> Devices {
    let access = FleetDeviceAccess {
        installs: true,
        private_downloads: private,
        files,
        ..FleetDeviceAccess::default()
    };
    let mut devices = Devices::new(origin, "token", false, access).unwrap();
    devices.download_tls = Some(trusting(site.certificate.clone()));
    devices
}

pub(crate) fn held() -> (String, String) {
    ("A".repeat(43), "b".repeat(43))
}

pub(crate) async fn call(devices: &Devices, tool: &str, arguments: Value) -> Result<Value, String> {
    let arguments = arguments.as_object().unwrap().clone();
    devices
        .call(tool, arguments, &CancellationToken::new())
        .await
        .map(|result| serde_json::to_value(result).unwrap())
        .map_err(|error| error.message.into_owned())
}

#[tokio::test]
async fn a_build_at_an_address_is_downloaded_then_installed_on_the_device_it_holds() {
    let site = Site::start().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let folder = tempfile::tempdir().unwrap();
    let mac = Arc::new(Installer::default());
    let channel = channel(folder.path(), mac.clone());
    let devices = devices(&origin, &site, Some(folder.path().to_owned()), true);
    let client = async move {
        let (id, revision) = held();
        let digest: String = ring::digest::digest(&ring::digest::SHA256, BODY)
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let connected = call(
            &devices,
            "connect_device",
            json!({"sessionId":id,"revision":revision,"installUrl":site.address("/moved"),"installSha256":digest}),
        )
        .await
        .unwrap();
        let text = connected["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(r#""installedFromUrl":true"#), "{connected}");
        assert_eq!(*mac.installed.lock().unwrap(), [BODY.to_vec()]);
        // Nothing is left among the hold's files, and a put takes an address too.
        let list = json!({"sessionId":id,"action":"list"});
        let empty = call(&devices, "device_files", list.clone()).await.unwrap();
        assert!(
            empty["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains(r#""entries":[]"#)
        );
        let put =
            json!({"sessionId":id,"action":"put","name":"seed","url":site.address("/app.apk")});
        let stored = call(&devices, "device_files", put).await.unwrap();
        assert_ne!(stored["isError"], true, "{stored}");
        let listed = call(&devices, "device_files", list.clone()).await.unwrap();
        assert!(
            listed["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains(r#""name":"seed""#)
        );
        // A download that fails changes nothing on the hold.
        let missing =
            json!({"sessionId":id,"action":"put","name":"other","url":site.address("/none")});
        let refused = call(&devices, "device_files", missing).await.unwrap();
        assert_eq!(refused["isError"], true, "{refused}");
        assert!(refused.to_string().contains("status 404"), "{refused}");
        for wrong in [
            json!({"sessionId":id,"action":"put","name":"a","url":site.address("/app.apk"),"path":"a"}),
            json!({"sessionId":id,"action":"put","name":"a","path":"a","sha256":"a".repeat(64)}),
            json!({"sessionId":id,"action":"list","url":site.address("/app.apk")}),
        ] {
            assert!(
                call(&devices, "device_files", wrong.clone()).await.is_err(),
                "{wrong}"
            );
        }
    };
    timeout(Duration::from_secs(30), async {
        tokio::join!(hub(&listener, channel), client)
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_download_that_fails_claims_no_device() {
    let site = Site::start().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (id, revision) = held();
    let connect = |url: String| json!({"sessionId":id,"revision":revision,"installUrl":url});
    for (private, path, sentence) in [
        (true, "/none", "status 404"),
        (false, "/app.apk", "--allow-private-downloads"),
    ] {
        let devices = devices(&origin, &site, None, private);
        let refused = call(&devices, "connect_device", connect(site.address(path)))
            .await
            .unwrap();
        assert_eq!(refused["isError"], true, "{refused}");
        let text = refused.to_string();
        assert!(text.contains(sentence), "{text}");
        assert!(text.contains("No device was claimed."), "{text}");
        assert!(!devices.connected().await);
    }
    // Nothing reached the hub.
    assert!(
        timeout(Duration::from_millis(100), listener.accept())
            .await
            .is_err()
    );
    // What could not be installed is not downloaded.
    let asked = site.asked.load(std::sync::atomic::Ordering::SeqCst);
    let allowed = devices(&origin, &site, None, true);
    let url = site.address("/app.apk");
    for wrong in [
        json!({"sessionId":id,"revision":revision,"installSha256":"a".repeat(64)}),
        json!({"sessionId":id,"revision":revision,"installUrl":url,"preloadBuildId":1}),
        json!({"revision":revision,"installUrl":url}),
    ] {
        assert!(
            call(&allowed, "connect_device", wrong.clone())
                .await
                .is_err(),
            "{wrong}"
        );
    }
    let without = FleetDeviceAccess::default();
    let without = Devices::new(&origin, "token", false, without).unwrap();
    assert!(
        call(&without, "connect_device", connect(url))
            .await
            .is_err()
    );
    assert_eq!(site.asked.load(std::sync::atomic::Ordering::SeqCst), asked);
}
