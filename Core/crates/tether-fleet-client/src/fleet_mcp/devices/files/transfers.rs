//! A real MCP client and lease stream with one disposable app container.

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tether_hub_link::lease::server::{LeaseDevice, Outcome};
use tether_hub_link::lease::{Code, DeviceOperation, MAX_CHUNK};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use super::super::Devices;
use super::super::fetched::tests as mac;
use crate::spec::FleetDeviceAccess;

const APP: &str = "com.example.fixture";
const PATH: &str = "Documents/run.bin";

#[derive(Default)]
struct Container {
    approved: AtomicBool,
    contents: Mutex<Vec<u8>>,
}

#[async_trait::async_trait]
impl LeaseDevice for Container {
    async fn run(&self, operation: DeviceOperation, _cancel: CancellationToken) -> Outcome {
        match operation {
            DeviceOperation::PushAppFile { app, path, source } if app == APP && path == PATH => {
                if !self.approved.load(Ordering::SeqCst) {
                    return Code::NeedsApproval.into();
                }
                *self.contents.lock().unwrap() = fs::read(source).unwrap();
            }
            DeviceOperation::PullAppFile {
                app,
                path,
                destination,
                limit,
                ..
            } if app == APP && path == PATH => {
                let bytes = self.contents.lock().unwrap();
                assert!(bytes.len() as u64 <= limit);
                fs::write(destination, &*bytes).unwrap();
            }
            _ => return Code::Unsupported.into(),
        }
        Code::Ok.into()
    }
}

#[tokio::test]
async fn a_folder_and_an_approved_app_file_round_trip_on_one_hold() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let host = tempfile::tempdir().unwrap();
    let container = Arc::new(Container::default());
    let mut channel = mac::channel(host.path(), Arc::default());
    Arc::get_mut(&mut channel).unwrap().device = Some(container.clone());
    let local = tempfile::tempdir().unwrap();
    let access = FleetDeviceAccess {
        files: Some(local.path().to_owned()),
        ..FleetDeviceAccess::default()
    };
    let devices = Devices::new(&origin, "token", false, access).unwrap();
    let client = async move {
        let (id, revision) = mac::held();
        let held = json!({"sessionId":id,"revision":revision});
        let connected = mac::call(&devices, "connect_device", held).await.unwrap();
        assert_ne!(connected["isError"], true, "{connected}");
        let files = async |mut args: Value| {
            args["sessionId"] = json!(id);
            mac::call(&devices, "device_files", args).await.unwrap()
        };
        let success = async |args: Value| -> Value {
            let reply = files(args).await;
            assert_ne!(reply["isError"], true, "{reply}");
            serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let root = local.path();
        let bytes: Vec<_> = (0..=255u8).cycle().take(2 * MAX_CHUNK + 13).collect();
        fs::create_dir_all(root.join("source/data")).unwrap();
        fs::write(root.join("source/data/run.bin"), &bytes).unwrap();
        fs::write(root.join("source/index.txt"), b"data/run.bin").unwrap();
        let sent = success(json!({"action":"put","name":"suite","path":"source"})).await;
        assert_eq!(sent["entry"]["kind"], "folder");
        success(json!({"action":"get","name":"suite","path":"copy"})).await;
        assert_eq!(
            fs::read(root.join("copy/index.txt")).unwrap(),
            b"data/run.bin"
        );
        assert_eq!(fs::read(root.join("copy/data/run.bin")).unwrap(), bytes);

        success(json!({"action":"put","name":"input","path":"copy/data/run.bin"})).await;
        let push = json!({"action":"push_app","app":APP,"path":PATH,"name":"input"});
        let denied = files(push.clone()).await;
        assert_eq!(denied["isError"], true);
        assert_eq!(denied["structuredContent"]["code"], "needs_approval");
        assert!(container.contents.lock().unwrap().is_empty());
        container.approved.store(true, Ordering::SeqCst);
        success(push).await;
        assert_eq!(*container.contents.lock().unwrap(), bytes);
        success(json!({"action":"pull_app","app":APP,"path":PATH,"name":"result"})).await;
        success(json!({"action":"get","name":"result","path":"saved.bin"})).await;
        success(json!({"action":"get","name":"result","path":"slice.bin",
            "offset":MAX_CHUNK - 1,"length":3}))
        .await;
        assert_eq!(
            fs::read(root.join("slice.bin")).unwrap(),
            &bytes[MAX_CHUNK - 1..MAX_CHUNK + 2]
        );
        for entry in ["suite", "input", "result"] {
            success(json!({"action":"delete","name":entry})).await;
        }
        let listed = success(json!({"action":"list"})).await;
        assert_eq!(listed, json!({"entries":[],"usedBytes":0}));
        assert_eq!(fs::read(root.join("saved.bin")).unwrap(), bytes);
        assert_eq!(fs::read_dir(root).unwrap().count(), 4);
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(mac::hub(&listener, channel), client)
    })
    .await
    .unwrap();
}
