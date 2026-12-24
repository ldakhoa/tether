use std::sync::Mutex;

use serde_json::json;
use tether_core::host::ApprovalDecision;
use tether_hub_link::agent::{DeviceAgent, Reply, Request, SAVE_BASELINE, SAVE_COMMANDS};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::guest::tests::{EMULATOR, Mac, SIMULATOR};

/// Gives a way that opens nothing, and keeps for which devices and services it was asked.
#[derive(Default, Clone)]
struct Machine(Arc<Mutex<Vec<String>>>);

impl Machine {
    fn asked(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

impl AdbHost for Machine {
    fn emulator(&self, id: String) -> Arc<dyn AdbDevice> {
        self.0.lock().unwrap().push(id);
        Arc::new(self.clone())
    }
}

#[async_trait]
impl AdbDevice for Machine {
    async fn about(&self) -> Result<AdbAbout, Code> {
        Ok(AdbAbout::default())
    }
    async fn open(&self, service: &str) -> Result<Box<dyn Io>, Code> {
        self.0.lock().unwrap().push(service.into());
        Err(Code::DeviceFailed)
    }
    async fn close(&self) {
        self.0.lock().unwrap().push("closed".into());
    }
}

/// A held device whose machine offers adb. Nobody there says yes to anything.
async fn held(mac: &Mac) -> (Arc<dyn DeviceAgent>, Arc<dyn AdbDevice>, Machine) {
    let machine = Machine::default();
    let agent = crate::open(crate::Opening {
        adb: Some(Arc::new(machine.clone())),
        ..mac.opening(None, None)
    })
    .unwrap();
    agent.claim().await.unwrap();
    let adb = agent.lease_device().unwrap().adb().unwrap();
    (agent, adb, machine)
}

fn mac(device: &'static str, single_use: bool) -> Mac {
    Mac::with(device, Some(ApprovalDecision::Deny), single_use)
}

#[tokio::test]
async fn only_an_emulator_that_goes_with_its_hold_has_adb() {
    for (device, single_use, code) in [
        (EMULATOR, false, Code::OnlyDisposable),
        (SIMULATOR, true, Code::Unsupported),
    ] {
        let mac = mac(device, single_use);
        let (_agent, adb, machine) = held(&mac).await;
        assert_eq!(adb.about().await, Err(code));
        assert_eq!(adb.admit("sync:").await, Err(code));
        assert_eq!(adb.open("sync:").await.err(), Some(code));
        adb.close().await;
        assert!(machine.asked().is_empty());
    }
    let mac = mac(EMULATOR, true);
    let (_agent, adb, machine) = held(&mac).await;
    assert!(adb.about().await.is_ok());
    assert_eq!(adb.admit("sync:").await, Ok(()));
    assert_eq!(adb.open("sync:").await.err(), Some(Code::DeviceFailed));
    adb.close().await;
    assert_eq!(machine.asked(), [EMULATOR, "sync:", "closed"]);
}

#[tokio::test]
async fn a_machine_that_offers_no_adb_has_none() {
    let mac = mac(EMULATOR, true);
    let agent = mac.open(None);
    agent.claim().await.unwrap();
    assert!(agent.lease_device().unwrap().adb().is_none());
}

#[tokio::test]
async fn a_hold_that_ended_gets_no_adb() {
    let mac = mac(EMULATOR, true);
    let (_agent, adb, machine) = held(&mac).await;
    adb.close().await;
    assert_eq!(adb.about().await, Err(Code::Ended));
    assert_eq!(adb.open("shell:").await.err(), Some(Code::Ended));
    assert!(machine.asked().is_empty());
}

#[tokio::test]
async fn a_short_disk_refuses_what_copies_files_into_the_device() {
    let mac = mac(EMULATOR, true);
    let (_agent, adb, _machine) = held(&mac).await;
    let short = Some("insufficient_disk: This Mac has 2 GB free.".to_owned());
    // It is asked again for each service.
    *mac.backend.disk_shortages.lock().unwrap() = vec![short.clone(), short.clone(), short, None];
    for service in ["sync:", "abb:package\0list", "abb_exec:package\0install"] {
        assert_eq!(adb.admit(service).await, Err(Code::InsufficientDisk));
        // Neither a shell nor what only reads or connects is asked about.
        assert_eq!(adb.admit("shell:ls").await, Ok(()));
        assert_eq!(adb.admit("jdwp:4711").await, Ok(()));
    }
    assert_eq!(adb.admit("sync:").await, Ok(()));
}

#[tokio::test]
async fn a_device_that_had_adb_cannot_be_saved() {
    let save = || Request {
        tool: SAVE_BASELINE.into(),
        arguments: json!({"name": "shop@1", "save": "5f2a"})
            .as_object()
            .unwrap()
            .clone(),
    };
    let mac = mac(EMULATOR, true);
    let (agent, adb, _machine) = held(&mac).await;
    // The service failed, and may have run all the same.
    assert!(adb.open("shell:ls").await.is_err());
    let reply = agent.call(save(), CancellationToken::new()).await;
    assert!(matches!(reply, Reply::Failed { message } if message == SAVE_COMMANDS));
    assert!(mac.sessions.saves.lock().unwrap().is_empty());
}
