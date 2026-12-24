//! The one gate for a fleet agent's pinned device (docs/fleet-lab-phones.md): a simulator or
//! emulator, or a real phone enrolled on this Mac and held by the session's own lease. Against
//! the fake backend: no real device is listed or touched.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use serde_json::json;
use tether_core::device_holds::fake::FakeDeviceHolds;
use tether_core::host::{AgentClient, ApprovalDecision};
use tether_core::lab::{AppRefusal, HeldPhones};
use tether_core::model::{DeviceError, DeviceState};
use tether_core::testing::FakeEvent;
use tether_core::tools::lease_operation::DeviceEnd;
use tether_core::tools::remote::RemoteTools;
use tether_core::tools::{ToolFailure, ToolSession};
use tokio_util::sync::CancellationToken;

const PHONE: &str = "FAKE-PHONE";
const APP: &str = "com.example.lakeside";
/// An app the phone keeps between holds.
const KEPT: &str = "com.example.kept";
const GONE: &str = "The device is no longer available.";

/// The lab's answer for one lease: held while `held` is set.
#[derive(Default)]
struct Lab {
    held: AtomicBool,
    /// Ends the hold when the app's uninstall was allowed this many times.
    ends_after: Mutex<Option<usize>>,
}

impl Lab {
    fn holding() -> Arc<Self> {
        let lab = Self::default();
        lab.held.store(true, Ordering::SeqCst);
        Arc::new(lab)
    }
}

#[async_trait::async_trait]
impl HeldPhones for Lab {
    async fn holds(&self, device_id: &str) -> bool {
        device_id == PHONE && self.held.load(Ordering::SeqCst)
    }

    async fn installing(&self, device_id: &str, app: &str) -> Result<(), AppRefusal> {
        self.uninstalling(device_id, app).await
    }

    async fn uninstalling(&self, device_id: &str, app: &str) -> Result<(), AppRefusal> {
        if !self.holds(device_id).await {
            return Err(AppRefusal::Ended);
        }
        if app == KEPT {
            return Err(AppRefusal::Kept);
        }
        if let Some(left) = self.ends_after.lock().unwrap().as_mut() {
            *left -= 1;
            if *left == 0 {
                self.held.store(false, Ordering::SeqCst);
            }
        }
        Ok(())
    }
}

/// A host whose real phone is connected, unlocked and ready.
fn host_with_ready_phone() -> Harness {
    host_answering(vec![])
}

fn host_answering(answers: Vec<Option<ApprovalDecision>>) -> Harness {
    let host = Harness::new(answers);
    let mut devices = tether_core::testing::sample_devices("fake");
    devices[2].state = DeviceState::Booted;
    devices[2].unavailability_reason = None;
    host.backend.set_devices(devices);
    host
}

fn session(host: &Harness, lab: Option<Arc<Lab>>) -> ToolSession {
    ToolSession::new(
        host.host.clone(),
        tether_core::host::AgentClient::new("Fleet agent"),
    )
    .pin_device(
        PHONE.into(),
        Arc::new(FakeDeviceHolds::default()),
        lab.map(|lab| lab as Arc<dyn HeldPhones>),
    )
}

fn gate_refused(result: &Result<tether_core::tools::ToolOutput, ToolFailure>) -> bool {
    matches!(result, Err(ToolFailure::Denied(message)) if message == GONE)
}

/// What the phone was asked to do with apps.
fn app_events(host: &Harness) -> Vec<&'static str> {
    let Some(phone) = host.backend.fake_session(PHONE) else {
        return Vec::new();
    };
    let named = |event: &FakeEvent| match event {
        FakeEvent::Install(_) => Some("install"),
        FakeEvent::Uninstall(app) if app == APP => Some("uninstall"),
        FakeEvent::Uninstall(_) => Some("uninstall of another app"),
        FakeEvent::ClearAppData(_) => Some("clear"),
        _ => None,
    };
    phone.events().iter().filter_map(named).collect()
}

/// A staged build the fake phone installs as [`APP`].
fn staged(host: &Harness) -> String {
    let path = host.home.join("lakeside.ipa");
    std::fs::write(&path, b"build").unwrap();
    path.to_string_lossy().into_owned()
}

/// Every operation a holder can send, with the pinned phone named.
fn operations() -> Vec<(&'static str, serde_json::Value)> {
    let device = PHONE;
    vec![
        ("screenshot", json!({"device":device})),
        ("describe_ui", json!({"device":device})),
        ("watch_frame", json!({"device":device})),
        ("tap", json!({"device":device,"x":10,"y":10})),
        ("double_tap", json!({"device":device,"x":10,"y":10})),
        ("long_press", json!({"device":device,"x":10,"y":10})),
        (
            "swipe",
            json!({"device":device,"from_x":1,"from_y":1,"to_x":5,"to_y":5}),
        ),
        ("scroll", json!({"device":device,"direction":"down"})),
        ("settle", json!({"device":device})),
        ("go_back", json!({"device":device})),
        ("type_text", json!({"device":device,"text":"a"})),
        ("press_key", json!({"device":device,"key":"return"})),
        ("press_button", json!({"device":device,"button":"home"})),
        ("hide_keyboard", json!({"device":device})),
        ("toggle_keyboard", json!({"device":device})),
        ("pinch", json!({"device":device,"x":10,"y":10,"scale":2.0})),
        (
            "rotate",
            json!({"device":device,"orientation":"landscape_left"}),
        ),
        (
            "set_device_setting",
            json!({"device":device,"setting":"posture","value":"closed"}),
        ),
        (
            "open_url",
            json!({"device":device,"url":"https://example.com/"}),
        ),
        (
            "terminate_app",
            json!({"device":device,"bundle_id":"com.example.lakeside"}),
        ),
        (
            "uninstall_app",
            json!({"device":device,"bundle_id":"com.example.lakeside"}),
        ),
        (
            "launch_app",
            json!({"device":device,"bundle_id":"com.example.lakeside"}),
        ),
        (
            "clear_app_data",
            json!({"device":device,"bundle_id":"com.example.lakeside"}),
        ),
        ("boot_device", json!({"device":device})),
        ("shutdown_device", json!({"device":device})),
    ]
}

#[tokio::test]
async fn a_real_phone_nobody_enrolled_is_refused_for_every_operation() {
    let host = host_with_ready_phone();
    // No lab at all (the Mac runs without --lab-devices), as with pin_virtual_device.
    let plain = ToolSession::new(
        host.host.clone(),
        tether_core::host::AgentClient::new("Fleet agent"),
    )
    .pin_virtual_device(PHONE.into(), Arc::new(FakeDeviceHolds::default()));
    let without_lab = session(&host, None);
    // A lab that does not hold the phone for this lease (not enrolled, or another lease's).
    let not_held = session(&host, Some(Arc::new(Lab::default())));
    for (tool, args) in operations() {
        for session in [&plain, &without_lab, &not_held] {
            let result = session.call(tool, args.as_object().unwrap()).await;
            // Without a lab a session has no such tool at all, whatever its device is.
            let absent = tool == "uninstall_app"
                && matches!(&result, Err(ToolFailure::Denied(text)) if text == "Not available on this connection.");
            assert!(gate_refused(&result) || absent, "{tool}: {result:?}");
        }
    }
    // Nor for an install of a staged build, and nobody is asked about it.
    let path = staged(&host);
    for lab in [None, Some(Arc::new(Lab::default()))] {
        let (result, end) = install(&host, lab.clone(), &path).await;
        assert!(matches!(result, Err(ToolFailure::Denied(_))), "{result:?}");
        assert_eq!(end, DeviceEnd::Known);
        if let Some(lab) = lab {
            let failure = reinstall(&host, lab, &path).await.unwrap_err();
            assert!(!failure.changed, "{failure:?}");
        }
    }
    assert!(host.approvals.asked_titles().is_empty());
    // Nothing reached the phone: no session was opened on it, or it saw no event.
    if let Some(phone) = host.backend.fake_session(PHONE) {
        assert!(phone.events().is_empty(), "{:?}", phone.events());
    }
}

async fn install(
    host: &Harness,
    lab: Option<Arc<Lab>>,
    path: &str,
) -> (
    Result<tether_core::tools::ToolOutput, ToolFailure>,
    DeviceEnd,
) {
    RemoteTools::new(host.host.clone())
        .install_fleet_build(
            AgentClient::new("Fleet agent"),
            PHONE,
            Arc::new(FakeDeviceHolds::default()),
            lab.map(|lab| lab as Arc<dyn HeldPhones>),
            path,
            CancellationToken::new(),
        )
        .await
}

async fn reinstall(
    host: &Harness,
    lab: Arc<Lab>,
    path: &str,
) -> Result<tether_core::tools::ToolOutput, tether_core::tools::session::ReinstallFailure> {
    RemoteTools::new(host.host.clone())
        .reinstall_fleet_build(
            AgentClient::new("Fleet agent"),
            PHONE,
            Arc::new(FakeDeviceHolds::default()),
            lab,
            path,
            APP,
            CancellationToken::new(),
        )
        .await
}

#[tokio::test]
async fn a_held_lab_phone_takes_a_staged_build_and_gives_it_back_after_approval() {
    let once = || Some(ApprovalDecision::AllowOnce);
    let host = host_answering(vec![once(), once(), Some(ApprovalDecision::Deny)]);
    let lab = Lab::holding();
    let path = staged(&host);
    let (result, end) = install(&host, Some(lab.clone()), &path).await;
    result.unwrap();
    assert_eq!(end, DeviceEnd::Known);
    // Like every session of a hold: what a lab phone takes does not depend on it.
    let session = session(&host, Some(lab)).with_guest_steps();
    let app = json!({"device":PHONE,"bundle_id":APP});
    session
        .call("uninstall_app", app.as_object().unwrap())
        .await
        .unwrap();
    assert_eq!(app_events(&host), ["install", "uninstall"]);
    // Each one was asked about, and a no is a no.
    assert!(
        session
            .call("uninstall_app", app.as_object().unwrap())
            .await
            .is_err()
    );
    assert_eq!(host.approvals.asked_titles().len(), 3);
    assert_eq!(app_events(&host), ["install", "uninstall"]);
    // A path the agent names itself is no staged build.
    let own = json!({"device":PHONE,"path":path});
    assert!(matches!(
        session.call("install_app", own.as_object().unwrap()).await,
        Err(ToolFailure::Denied(_))
    ));
    assert_eq!(host.approvals.asked_titles().len(), 3);
}

#[tokio::test]
async fn an_app_the_phone_keeps_is_not_uninstalled_and_nobody_is_asked() {
    let host = host_with_ready_phone();
    let session = session(&host, Some(Lab::holding())).with_guest_steps();
    let kept = json!({"device":PHONE,"bundle_id":KEPT});
    let result = session
        .call("uninstall_app", kept.as_object().unwrap())
        .await;
    assert!(
        matches!(&result, Err(ToolFailure::Denied(message)) if *message == AppRefusal::Kept.to_string()),
        "{result:?}"
    );
    assert!(host.approvals.asked_titles().is_empty());
    assert!(app_events(&host).is_empty());
}

#[tokio::test]
async fn a_lab_phone_takes_no_other_step_of_a_simulator_and_none_without_its_lab() {
    let host = host_with_ready_phone();
    let list = json!({"device":PHONE});
    let result = session(&host, Some(Lab::holding()))
        .with_guest_steps()
        .call("list_apps", list.as_object().unwrap())
        .await;
    assert!(
        matches!(&result, Err(ToolFailure::Denied(message)) if message.contains("lab phone")),
        "{result:?}"
    );
    let app = json!({"device":PHONE,"bundle_id":APP});
    let result = session(&host, None)
        .with_guest_steps()
        .call("uninstall_app", app.as_object().unwrap())
        .await;
    assert!(gate_refused(&result), "{result:?}");
    assert!(host.approvals.asked_titles().is_empty());
    assert!(app_events(&host).is_empty());
}

#[tokio::test]
async fn a_simulator_uninstalls_an_app_as_a_step_of_its_hold() {
    let host = host_answering(vec![Some(ApprovalDecision::AllowOnce)]);
    let session = ToolSession::new(host.host.clone(), AgentClient::new("Fleet agent"))
        .pin_virtual_device("FAKE-IPHONE".into(), Arc::new(FakeDeviceHolds::default()))
        .with_guest_steps();
    let app = json!({"device":"FAKE-IPHONE","bundle_id":"com.example.Notes"});
    session
        .call("uninstall_app", app.as_object().unwrap())
        .await
        .unwrap();
    assert_eq!(host.approvals.asked_titles().len(), 1);
    let uninstalled = |event: &FakeEvent| matches!(event, FakeEvent::Uninstall(app) if app == "com.example.Notes");
    assert!(host.phone().events().iter().any(uninstalled));
}

#[tokio::test]
async fn without_guest_steps_only_a_lab_phone_can_be_asked_to_uninstall_an_app() {
    let host = host_with_ready_phone();
    let lease = || Arc::new(FakeDeviceHolds::default());
    let agent = || ToolSession::new(host.host.clone(), AgentClient::new("Fleet agent"));
    let app = json!({"device":"FAKE-IPHONE","bundle_id":APP});
    for session in [
        agent().pin_virtual_device("FAKE-IPHONE".into(), lease()),
        agent().pin_device("FAKE-IPHONE".into(), lease(), Some(Lab::holding())),
    ] {
        let result = session
            .call("uninstall_app", app.as_object().unwrap())
            .await;
        assert!(matches!(&result, Err(ToolFailure::Denied(_))), "{result:?}");
    }
    assert!(host.phone().events().is_empty());
}

#[tokio::test]
async fn one_approval_clears_an_iphone_app_by_uninstalling_and_installing_it_again() {
    let host = host_answering(vec![Some(ApprovalDecision::AllowOnce)]);
    let path = staged(&host);
    let output = reinstall(&host, Lab::holding(), &path).await.unwrap();
    assert!(!output.is_error);
    assert_eq!(app_events(&host), ["uninstall", "install"]);
    let asked = host.approvals.asked_titles();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].starts_with("Clear data for "), "{asked:?}");
}

#[tokio::test]
async fn a_reinstall_says_whether_the_app_may_be_gone() {
    // Declined: nothing happened.
    let host = host_answering(vec![Some(ApprovalDecision::Deny)]);
    let path = staged(&host);
    let failure = reinstall(&host, Lab::holding(), &path).await.unwrap_err();
    assert!(!failure.changed, "{failure:?}");
    assert!(matches!(failure.failure, ToolFailure::Denied(_)));
    assert!(app_events(&host).is_empty());

    // The install fails: the app is gone.
    let host = host_answering(vec![Some(ApprovalDecision::AllowOnce)]);
    let path = staged(&host);
    host.backend
        .fake_session(PHONE)
        .unwrap()
        .set_install_failure(Some(DeviceError::OperationFailed("No.".into())));
    let failure = reinstall(&host, Lab::holding(), &path).await.unwrap_err();
    assert!(failure.changed, "{failure:?}");
    assert_eq!(app_events(&host), ["uninstall", "install"]);

    // The hold ends once the uninstall was let through: nothing is installed any more. The
    // checks before the question and before the uninstall are the two that count here.
    let host = host_answering(vec![Some(ApprovalDecision::AllowOnce)]);
    let path = staged(&host);
    let lab = Lab::holding();
    *lab.ends_after.lock().unwrap() = Some(2);
    let failure = reinstall(&host, lab, &path).await.unwrap_err();
    assert!(!app_events(&host).contains(&"install"), "{failure:?}");
}

/// An app that was uninstalled is always put back, however full the disk gets meanwhile.
#[tokio::test]
async fn a_full_disk_stops_a_reinstall_before_the_uninstall_or_not_at_all() {
    let short = || Some("insufficient_disk: This Mac has 2 GB free.".to_owned());
    // Full before the question, and full once it was answered.
    for (answers, asked) in [(vec![short()], 0), (vec![None, short()], 1)] {
        let host = host_answering(vec![Some(ApprovalDecision::AllowOnce)]);
        let path = staged(&host);
        *host.backend.disk_shortages.lock().unwrap() = answers;
        let failure = reinstall(&host, Lab::holding(), &path).await.unwrap_err();
        assert!(!failure.changed, "{failure:?}");
        assert_eq!(failure.failure, ToolFailure::Failed(short().unwrap()));
        assert_eq!(host.approvals.asked_titles().len(), asked);
        assert!(app_events(&host).is_empty());
    }
    let host = host_answering(vec![Some(ApprovalDecision::AllowOnce)]);
    let path = staged(&host);
    *host.backend.disk_shortages.lock().unwrap() = vec![None, None, short()];
    reinstall(&host, Lab::holding(), &path).await.unwrap();
    assert_eq!(app_events(&host), ["uninstall", "install"]);
}

#[tokio::test(start_paused = true)]
async fn a_reinstall_that_takes_too_long_is_stopped_and_answers_in_time() {
    let host = host_answering(vec![Some(ApprovalDecision::AllowOnce)]);
    let path = staged(&host);
    host.backend
        .fake_session(PHONE)
        .unwrap()
        .set_install_time(Duration::from_secs(3_600));
    let started = tokio::time::Instant::now();
    let failure = reinstall(&host, Lab::holding(), &path).await.unwrap_err();
    assert!(failure.changed);
    assert_eq!(failure.end, DeviceEnd::Stopped);
    assert!(started.elapsed() <= tether_core::tools::remote::FLEET_INSTALL_LIMIT);
    assert_eq!(app_events(&host), ["uninstall"]);
}

#[tokio::test]
async fn a_held_lab_phone_passes_the_gate_but_never_boots_shuts_down_or_clears_ios_data() {
    let host = host_with_ready_phone();
    let lab = Arc::new(Lab::default());
    lab.held.store(true, Ordering::SeqCst);
    let session = session(&host, Some(lab.clone()));
    let args = json!({"device":PHONE});
    let result = session.call("screenshot", args.as_object().unwrap()).await;
    assert!(!gate_refused(&result), "{result:?}");
    for (tool, args) in [
        ("boot_device", json!({"device":PHONE})),
        ("shutdown_device", json!({"device":PHONE})),
        (
            "clear_app_data",
            json!({"device":PHONE,"bundle_id":"com.example.lakeside"}),
        ),
    ] {
        let result = session.call(tool, args.as_object().unwrap()).await;
        assert!(
            matches!(&result, Err(ToolFailure::Denied(message)) if message != GONE),
            "{tool}: {result:?}"
        );
    }
    // The hold ends (released, or the phone was gone for a minute): the next call is refused.
    lab.held.store(false, Ordering::SeqCst);
    let result = session.call("screenshot", args.as_object().unwrap()).await;
    assert!(gate_refused(&result), "{result:?}");
}

#[tokio::test]
async fn a_simulator_still_passes_the_same_gate() {
    let host = host_with_ready_phone();
    let session = ToolSession::new(
        host.host.clone(),
        tether_core::host::AgentClient::new("Fleet agent"),
    )
    .pin_device(
        "FAKE-IPHONE".into(),
        Arc::new(FakeDeviceHolds::default()),
        Some(Arc::new(Lab::default())),
    );
    let args = json!({"device":"FAKE-IPHONE"});
    assert!(
        session
            .call("screenshot", args.as_object().unwrap())
            .await
            .is_ok()
    );
}
