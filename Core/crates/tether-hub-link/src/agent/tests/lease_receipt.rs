//! An install through the hold's lease channel ends the circuit's installation receipt.

use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::{AsyncWriteExt, duplex};

use super::super::build::{Build, Platform, sha256_hex, transfer};
use super::super::*;

#[derive(Default)]
struct Mac {
    lease_installs: AtomicU64,
    /// What `clear_app_data` answers, when it does not succeed.
    clear_fails: Option<&'static str>,
}

#[async_trait::async_trait]
impl DeviceAgent for Mac {
    async fn claim(&self) -> Result<(), ClaimError> {
        Ok(())
    }
    async fn renew(&self) -> bool {
        true
    }
    async fn frame(&self) -> Option<Vec<u8>> {
        None
    }
    async fn call(&self, request: Request, _cancel: CancellationToken) -> Reply {
        if request.tool == "clear_app_data"
            && let Some(message) = self.clear_fails
        {
            return Reply::Failed {
                message: message.into(),
            };
        }
        Reply::Done {
            text: "Done.".into(),
        }
    }
    async fn install(&self, _build: &build::Staged, _cancel: CancellationToken) -> Reply {
        Reply::Done {
            text: "Installed.".into(),
        }
    }
    async fn installed(&self, _app: &str, _cancel: CancellationToken) -> bool {
        true
    }
    async fn release(&self) {}
    fn lease_installs(&self) -> u64 {
        self.lease_installs.load(Ordering::SeqCst)
    }
}

async fn ask(client: &mut tokio::io::DuplexStream, tool: &str, arguments: Value) -> Reply {
    send(
        client,
        &json!({"tool": tool, "arguments": arguments}),
        MAX_REQUEST,
    )
    .await
    .unwrap();
    receive(client, MAX_REPLY).await.unwrap()
}

#[tokio::test]
async fn a_lease_install_ends_the_installation_receipt() {
    let mac = Arc::new(Mac::default());
    let (mut client, host) = duplex(1 << 20);
    tokio::spawn(serve(host, mac.clone(), true));
    assert!(matches!(
        receive::<Reply>(&mut client, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    // Install build 1 over the circuit, sending it as the hub would.
    send(
        &mut client,
        &json!({"tool": "install_app", "arguments": {"buildId": 1}}),
        MAX_REQUEST,
    )
    .await
    .unwrap();
    assert!(matches!(
        receive::<Reply>(&mut client, MAX_REPLY).await.unwrap(),
        Reply::ReceiveBuild
    ));
    let contents = vec![7_u8; 1000];
    send(
        &mut client,
        &Build {
            id: 1,
            platform: Platform::Ios,
            bytes: contents.len() as u64,
            target: Default::default(),
        },
        1024,
    )
    .await
    .unwrap();
    let digest = transfer(&mut contents.as_slice(), &mut client, contents.len() as u64)
        .await
        .unwrap();
    client.write_all(&digest).await.unwrap();
    assert!(matches!(
        receive::<Reply>(&mut client, MAX_REPLY).await.unwrap(),
        Reply::Done { .. }
    ));
    let check = json!({"installation": format!("1:{}", sha256_hex(&digest)), "bundle_id": "com.example.notes"});
    assert!(
        matches!(ask(&mut client, "check_flow", check.clone()).await, Reply::Done { text } if text == "build-ready")
    );
    // An install through the lease channel replaced what the receipt vouched for.
    mac.lease_installs.fetch_add(1, Ordering::SeqCst);
    assert!(matches!(
        ask(&mut client, "check_flow", check).await,
        Reply::Failed { .. }
    ));
}

/// Serves `mac` and installs Android build 1 over the circuit. Returns the circuit and the check of
/// that installation.
async fn installed(mac: Mac) -> (tokio::io::DuplexStream, Value) {
    let (mut client, host) = duplex(1 << 20);
    tokio::spawn(serve(host, Arc::new(mac), true));
    assert!(matches!(
        receive::<Reply>(&mut client, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    let install = json!({"tool": "install_app", "arguments": {"buildId": 1}});
    send(&mut client, &install, MAX_REQUEST).await.unwrap();
    assert!(matches!(
        receive::<Reply>(&mut client, MAX_REPLY).await.unwrap(),
        Reply::ReceiveBuild
    ));
    let build = Build {
        id: 1,
        platform: Platform::Android,
        bytes: 3,
        target: super::super::build::Target::Device,
    };
    send(&mut client, &build, 1024).await.unwrap();
    let digest = transfer(&mut b"apk".as_slice(), &mut client, 3)
        .await
        .unwrap();
    client.write_all(&digest).await.unwrap();
    assert!(matches!(
        receive::<Reply>(&mut client, MAX_REPLY).await.unwrap(),
        Reply::Done { .. }
    ));
    let check = json!({"installation": format!("1:{}", sha256_hex(&digest)), "bundle_id": "com.example.notes"});
    (client, check)
}

#[tokio::test]
async fn an_uninstall_ends_the_installation_receipt() {
    let (mut client, check) = installed(Mac::default()).await;
    let app = json!({"bundle_id": "com.example.notes"});
    assert!(matches!(
        ask(&mut client, UNINSTALL_APP, app).await,
        Reply::Done { .. }
    ));
    assert!(matches!(
        ask(&mut client, "check_flow", check).await,
        Reply::Failed { .. }
    ));
}

/// Clearing an app on a lab iPhone uninstalls it and installs it again. When only the first half
/// succeeded, the build is gone from the phone; when nothing was changed, it is still there.
#[tokio::test]
async fn a_clear_that_left_the_app_uninstalled_ends_the_installation_receipt() {
    for (message, still_installed) in [(REINSTALL_FAILED, false), (REINSTALL_NOT_POSSIBLE, true)] {
        let mac = Mac {
            clear_fails: Some(message),
            ..Default::default()
        };
        let (mut client, check) = installed(mac).await;
        let app = json!({"bundle_id": "com.example.notes"});
        assert!(
            matches!(ask(&mut client, "clear_app_data", app).await, Reply::Failed { message: said } if said == message)
        );
        let checked = ask(&mut client, "check_flow", check).await;
        assert_eq!(
            matches!(checked, Reply::Done { .. }),
            still_installed,
            "{message}"
        );
    }
}
