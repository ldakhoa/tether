//! What becomes of an emulator's proxy setting, and which devices have one.

use std::sync::Mutex as Lock;

use tether_core::host::ApprovalDecision;
use tether_hub_link::lease::ports::broker::Socket;

use super::*;
use crate::guest::tests::{EMULATOR, Mac, SIMULATOR};

/// The setting of an emulator made for the test.
#[derive(Default)]
struct Setting {
    value: Option<String>,
    /// How many commands it still answers. None: all.
    answers: Option<usize>,
    /// It says yes to a change and keeps what it had.
    keeps: bool,
    said: Vec<String>,
}

#[derive(Clone, Default)]
struct Fake(Arc<Lock<Setting>>);

#[async_trait]
impl Settings for Fake {
    async fn run(&self, words: &[&str]) -> Result<String, Code> {
        let mut setting = self.0.lock().unwrap();
        setting.said.push(words.join(" "));
        if let Some(left) = &mut setting.answers {
            *left = left.checked_sub(1).ok_or(Code::DeviceFailed)?;
        }
        assert_eq!(words[1..3], ["global", "http_proxy"]);
        match words[0] {
            "get" => return Ok(setting.value.clone().unwrap_or_else(|| "null".into())),
            _ if setting.keeps => {}
            "put" => setting.value = Some(words[3].into()),
            "delete" => setting.value = None,
            other => panic!("settings {other}"),
        }
        Ok(String::new())
    }
}

impl Fake {
    fn proxy(&self) -> Proxy {
        Proxy::new(Box::new(self.clone()))
    }

    fn value(&self) -> Option<String> {
        self.0.lock().unwrap().value.clone()
    }

    fn change(&self, change: impl FnOnce(&mut Setting)) {
        change(&mut self.0.lock().unwrap());
    }
}

#[tokio::test]
async fn a_proxy_is_set_for_as_long_as_the_rule_lasts() {
    let guest = Fake::default();
    let proxy = guest.proxy();
    proxy.set(40_001).await.unwrap();
    assert_eq!(guest.value().as_deref(), Some("127.0.0.1:40001"));
    proxy.clear().await.unwrap();
    assert_eq!(guest.value(), None);
    // Android hears `:0` before the value goes, because it acts on nothing else at once.
    let said = guest.0.lock().unwrap().said.clone();
    let put = said.iter().position(|one| one.ends_with(":0")).unwrap();
    assert_eq!(said[put + 1], "delete global http_proxy");
    // Nothing is asked of the guest when there is nothing to take back.
    let asked = said.len();
    proxy.clear().await.unwrap();
    assert_eq!(guest.0.lock().unwrap().said.len(), asked);
}

#[tokio::test]
async fn a_proxy_of_someone_else_is_neither_replaced_nor_taken_away() {
    let guest = Fake::default();
    let proxy = guest.proxy();
    guest.change(|setting| setting.value = Some("10.0.2.2:8899".into()));
    assert_eq!(proxy.set(40_001).await, Err(Code::ProxyInUse));
    assert_eq!(guest.value().as_deref(), Some("10.0.2.2:8899"));

    guest.change(|setting| setting.value = Some(":0".into()));
    proxy.set(40_001).await.unwrap();
    guest.change(|setting| setting.value = Some("10.0.2.2:8899".into()));
    proxy.clear().await.unwrap();
    assert_eq!(guest.value().as_deref(), Some("10.0.2.2:8899"));
}

/// A restart of the emulator keeps the setting and answers nothing meanwhile.
#[tokio::test]
async fn a_setting_that_could_not_be_taken_back_is_said_and_taken_back_later() {
    let guest = Fake::default();
    let proxy = guest.proxy();
    proxy.set(40_001).await.unwrap();
    guest.change(|setting| setting.answers = Some(0));
    assert_eq!(proxy.clear().await, Err(Code::ProxyLeft));
    guest.change(|setting| setting.answers = None);
    // The next rule may take its place, since it was this hold's own.
    proxy.set(40_002).await.unwrap();
    assert_eq!(guest.value().as_deref(), Some("127.0.0.1:40002"));
    proxy.clear().await.unwrap();
    assert_eq!(guest.value(), None);

    // One that was set although its answer was lost is taken back as well.
    guest.change(|setting| setting.answers = Some(2));
    assert_eq!(proxy.set(40_003).await, Err(Code::ProxyLeft));
    assert_eq!(guest.value().as_deref(), Some("127.0.0.1:40003"));
    guest.change(|setting| setting.answers = None);
    proxy.clear().await.unwrap();
    assert_eq!(guest.value(), None);

    guest.change(|setting| setting.keeps = true);
    assert_eq!(proxy.set(40_004).await, Err(Code::DeviceFailed));
}

struct NoDaemon;

#[async_trait]
impl DevicePorts for NoDaemon {
    async fn simulator_owns(&self, _: String, _: Socket) -> bool {
        false
    }
    fn reserves_port(&self, _: u16) -> bool {
        false
    }
    async fn adb_port(&self, _: String) -> Option<u16> {
        None
    }
    async fn adb_sign(&self, _: String, _: Vec<u8>) -> Option<Vec<u8>> {
        None
    }
}

#[tokio::test]
async fn only_an_emulator_that_goes_with_its_hold_has_one() {
    for (device, single_use, answer) in [
        (EMULATOR, true, Err(Code::DeviceFailed)),
        (EMULATOR, false, Err(Code::OnlyDisposable)),
        (SIMULATOR, true, Err(Code::Unsupported)),
    ] {
        let mac = Mac::with(device, Some(ApprovalDecision::Deny), single_use);
        let agent = mac.open_with_ports(Some(Arc::new(NoDaemon)));
        agent.claim().await.unwrap();
        let ports = agent.lease_device().unwrap().ports().unwrap();
        // The disposable one gets as far as its adb daemon, which does not answer here.
        assert_eq!(ports.set_proxy(40_001).await, answer);
        assert_eq!(ports.clear_proxy().await, Ok(()));
    }
}
