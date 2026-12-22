//! An install through the hold's lease channel ends the circuit's installation receipt.

use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::{AsyncWriteExt, duplex};

use super::super::build::{Build, Platform, sha256_hex, transfer};
use super::super::*;

#[derive(Default)]
struct Mac {
    lease_installs: AtomicU64,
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
    async fn call(&self, _request: Request, _cancel: CancellationToken) -> Reply {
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
