//! `set_up_device_control` and `remove_device_control` against a fake app host: they are offered
//! only by a host that sets up control, set-up asks every time naming the device, a device that
//! is not a paired real iPhone or iPad is refused before anyone is asked, and the call reaches the
//! host with the device, team and bundle prefix it named.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::json;
use tether_core::app_host::fake::FakeAppHost;
use tether_core::device::DeviceRegistry;
use tether_core::host::{AgentClient, ApprovalDecision};
use tether_core::model::*;
use tether_core::testing::FakeBackend;
use tether_core::tools::catalog::{Asking, Tool, parse_allow};
use tether_core::tools::remote::RemoteTools;
use tether_core::tools::{HostPaths, ToolFailure, ToolHost, ToolSession};
use tokio_util::sync::CancellationToken;

fn device(
    id: &str,
    name: &str,
    kind: DeviceKind,
    platform: DevicePlatform,
    reason: Option<&str>,
) -> DeviceDescriptor {
    DeviceDescriptor {
        id: id.into(),
        name: name.into(),
        kind,
        platform,
        os_version: "27.1".into(),
        model_name: "Model".into(),
        model_identifier: None,
        state: if reason.is_some() {
            DeviceState::Unavailable
        } else {
            DeviceState::Booted
        },
        backend_id: "fake".into(),
        unavailability_reason: reason.map(Into::into),
        simulator: Default::default(),
    }
}

/// A paired iPhone, an unpaired one, a paired watch and a simulator.
fn devices() -> Vec<DeviceDescriptor> {
    use DeviceKind::{Physical, Simulator};
    use DevicePlatform::{Ios, WatchOs};
    vec![
        device("PHONE", "Test iPhone", Physical, Ios, None),
        device(
            "STRANGER",
            "Test Stranger",
            Physical,
            Ios,
            Some(DeviceDescriptor::NOT_PAIRED_REASON),
        ),
        device("WATCH", "Test Watch", Physical, WatchOs, None),
        device("SIM", "Test Simulator", Simulator, Ios, None),
    ]
}

fn setup(app: FakeAppHost, script: Vec<Option<ApprovalDecision>>) -> (Harness, Arc<FakeAppHost>) {
    let app = Arc::new(app);
    let backend = Arc::new(FakeBackend::with_devices("fake", devices()));
    let approvals = ScriptedApprovals::new(script);
    let feed = Arc::new(Feed::default());
    let registry = DeviceRegistry::new(vec![backend.clone()]);
    let mut host = ToolHost::new(registry, approvals.clone(), feed.clone());
    let home = tether_scratch::folder("control-home");
    host.paths = HostPaths::for_home(home.clone());
    host.app = Some(app.clone());
    let host = Arc::new(host);
    let session = ToolSession::new(host.clone(), AgentClient::new("Test Agent"));
    (
        Harness {
            backend,
            approvals,
            feed,
            host,
            session,
            home,
        },
        app,
    )
}

fn controlling(script: Vec<Option<ApprovalDecision>>) -> (Harness, Arc<FakeAppHost>) {
    setup(FakeAppHost::default().controlling(), script)
}

fn failure(result: Result<tether_core::tools::ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

#[test]
fn the_catalog_entries_say_what_they_install_and_that_set_up_always_asks() {
    let set_up = Tool::SetUpDeviceControl;
    let remove = Tool::RemoveDeviceControl;
    assert_eq!(Tool::from_name("set_up_device_control"), Some(set_up));
    assert_eq!(Tool::from_name("remove_device_control"), Some(remove));
    for tool in [set_up, remove] {
        assert!(tool.is_device_control());
        assert!(tool.needs_approval());
        assert!(!tool.erases_data());
        assert!(tool.is_serialized());
        assert!(!tool.annotations().read_only);
        assert_eq!(tool.input_schema()["required"], json!(["device"]));
    }
    // Installing signed code on a phone is asked every time; `--allow` never covers it.
    assert_eq!(set_up.asking(false), Asking::EveryTime);
    assert_eq!(remove.asking(false), Asking::Remembered);
    assert!(!parse_allow("all").unwrap().tools.contains(&set_up));
    assert_eq!(
        parse_allow("set_up_device_control").unwrap().still_ask,
        [set_up]
    );
    let schema = set_up.input_schema();
    assert_eq!(schema["properties"]["team"]["type"], "string");
    assert_eq!(schema["properties"]["bundle_prefix"]["type"], "string");
    assert!(remove.input_schema()["properties"].get("team").is_none());
    assert!(
        set_up
            .description()
            .contains("installs it on this one device")
    );
}

#[tokio::test]
async fn the_tools_are_offered_only_by_a_host_that_sets_up_control() {
    let (app, _) = setup(FakeAppHost::default(), vec![]);
    let (daemon, _) = controlling(vec![]);
    let none = Harness::new(vec![]);
    for tool in [Tool::SetUpDeviceControl, Tool::RemoveDeviceControl] {
        assert!(!app.host.offers(tool), "{tool:?}");
        assert!(!none.host.offers(tool), "{tool:?}");
        assert!(daemon.host.offers(tool), "{tool:?}");
        assert!(daemon.session.offered_tools().await.contains(&tool));
    }
}

#[tokio::test]
async fn set_up_asks_naming_the_device_and_team_then_reaches_the_host() {
    let (h, app) = controlling(vec![Some(ApprovalDecision::AllowOnce)]);
    let text = h
        .text(
            "set_up_device_control",
            json!({"device": "Test iPhone", "team": "ABCDE12345", "bundle_prefix": "com.example"}),
        )
        .await;
    assert_eq!(text, "Tether can now control the device.");
    assert_eq!(
        app.control_calls(),
        [(
            "PHONE".to_owned(),
            Some("ABCDE12345".to_owned()),
            Some("com.example".to_owned()),
            true
        )]
    );
    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].tool, "set_up_device_control");
    assert_eq!(asked[0].title, "Let Tether control Test iPhone?");
    let detail = asked[0].detail.clone().unwrap();
    assert!(
        detail.contains("signed with the developer team ABCDE12345"),
        "{detail}"
    );
    assert!(detail.contains("bundle ID prefix com.example"), "{detail}");
    assert!(detail.contains("future setups"), "{detail}");
    assert!(detail.contains("Only this device is changed"), "{detail}");
    assert_eq!(asked[0].device_id.as_deref(), Some("PHONE"));
    assert!(asked[0].asked_every_time);
    assert!(!asked[0].can_stop_asking);
}

#[tokio::test]
async fn set_up_asks_every_time_even_after_allow_for_the_session() {
    let (h, app) = controlling(vec![
        Some(ApprovalDecision::AllowForSession),
        Some(ApprovalDecision::AllowOnce),
    ]);
    for _ in 0..2 {
        h.text("set_up_device_control", json!({"device": "PHONE"}))
            .await;
    }
    assert_eq!(h.approvals.asked.lock().unwrap().len(), 2);
    assert_eq!(app.control_calls().len(), 2);
}

#[tokio::test]
async fn a_declined_set_up_installs_nothing() {
    let (h, app) = controlling(vec![Some(ApprovalDecision::Deny)]);
    match h
        .call("set_up_device_control", json!({"device": "PHONE"}))
        .await
    {
        Err(ToolFailure::Denied(message)) => assert_eq!(
            message,
            "The user declined to let Tether control Test iPhone."
        ),
        other => panic!("expected a denial, got {other:?}"),
    }
    assert!(app.control_calls().is_empty());
}

#[tokio::test]
async fn the_device_must_be_named_and_the_team_must_look_like_one() {
    let (h, app) = controlling(vec![]);
    match h.call("set_up_device_control", json!({})).await {
        Err(ToolFailure::Invalid(message)) => {
            assert!(message.contains("\"device\" is required"), "{message}")
        }
        other => panic!("expected invalid params, got {other:?}"),
    }
    for (key, value) in [("team", "AB CD; rm"), ("bundle_prefix", "com example")] {
        match h
            .call(
                "set_up_device_control",
                json!({"device": "PHONE", key: value}),
            )
            .await
        {
            Err(ToolFailure::Invalid(message)) => assert!(message.contains(key), "{message}"),
            other => panic!("expected invalid params, got {other:?}"),
        }
    }
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(app.control_calls().is_empty());
}

#[tokio::test]
async fn what_is_not_a_paired_real_iphone_or_ipad_is_refused_before_anyone_is_asked() {
    let (h, app) = controlling(vec![]);
    for (device, says) in [
        (
            "SIM",
            "only a real iPhone or iPad needs set_up_device_control",
        ),
        ("WATCH", "not an iPhone or iPad"),
        ("STRANGER", "not paired with this Mac"),
    ] {
        for tool in ["set_up_device_control", "remove_device_control"] {
            let message = failure(h.call(tool, json!({"device": device})).await);
            assert!(message.contains(says), "{tool} {device}: {message}");
        }
    }
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(app.control_calls().is_empty());
}

#[tokio::test]
async fn remove_asks_once_for_the_session_and_reaches_the_host() {
    let (h, app) = controlling(vec![Some(ApprovalDecision::AllowForSession)]);
    for _ in 0..2 {
        let text = h
            .text("remove_device_control", json!({"device": "PHONE"}))
            .await;
        assert_eq!(
            text,
            "Tether no longer controls Test iPhone, and its test runner is off the device; the mirror keeps working."
        );
    }
    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].title, "Stop Tether controlling Test iPhone?");
    assert_eq!(
        app.control_calls(),
        [
            ("PHONE".to_owned(), None, None, false),
            ("PHONE".to_owned(), None, None, false)
        ]
    );
}

#[tokio::test]
async fn removal_warns_both_callers_but_only_the_agent_gets_the_hosts_diagnostic() {
    let mut app = FakeAppHost::default().controlling();
    let diagnostic = "Could not read /Users/someone/Build";
    app.uninstall_warning = Some(diagnostic.into());
    let (h, _) = setup(app, vec![Some(ApprovalDecision::AllowOnce); 2]);
    let tool = "remove_device_control";
    let local = h.text(tool, json!({"device":"PHONE"})).await;
    assert!(local.contains(diagnostic) && local.contains("TetherDriverUITests-Runner"));
    let remote = RemoteTools::new(h.host.clone());
    let reply = remote
        .call(
            AgentClient::new("Browser"),
            "PHONE",
            tool,
            "{}",
            std::time::Duration::from_secs(5),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let browser = reply.joined_text();
    assert!(browser.contains("could not remove") && browser.contains("TetherDriverUITests-Runner"));
    assert!(!browser.contains("someone"));
}

#[tokio::test]
async fn the_hosts_failure_is_the_agents_failure() {
    let (h, app) = controlling(vec![Some(ApprovalDecision::AllowOnce)]);
    app.refuse("Signing needs a development team: pass --team.");
    let message = failure(
        h.call("set_up_device_control", json!({"device": "PHONE"}))
            .await,
    );
    assert_eq!(message, "Signing needs a development team: pass --team.");
}

#[tokio::test]
async fn a_browser_does_not_receive_the_hosts_build_log() {
    let (h, app) = controlling(vec![Some(ApprovalDecision::AllowOnce)]);
    app.refuse("Build stopped at /Users/someone/project under team ABCDE12345");
    let remote = RemoteTools::new(h.host.clone());
    let result = remote
        .call(
            AgentClient::new("Browser"),
            "PHONE",
            "set_up_device_control",
            "{}",
            std::time::Duration::from_secs(5),
            CancellationToken::new(),
        )
        .await;
    let message = failure(result);
    assert!(message.contains("signing"));
    assert!(!message.contains("someone") && !message.contains("ABCDE12345"));
}

#[tokio::test]
async fn cancelling_browser_setup_withdraws_the_question_or_stops_the_requested_build() {
    for granted in [false, true] {
        let mut app = FakeAppHost::default().controlling();
        app.wait_during_setup = true;
        let (h, app) = setup(app, vec![granted.then_some(ApprovalDecision::AllowOnce)]);
        let remote = RemoteTools::new(h.host.clone());
        let cancel = CancellationToken::new();
        let (result, ()) = tokio::join!(
            remote.call(
                AgentClient::new("Browser"),
                "PHONE",
                "set_up_device_control",
                "{}",
                std::time::Duration::from_secs(5),
                cancel.clone()
            ),
            async {
                if granted {
                    eventually(|| !app.control_calls().is_empty()).await;
                } else {
                    eventually(|| !h.approvals.asked_titles().is_empty()).await;
                }
                cancel.cancel();
            }
        );
        assert!(matches!(result, Err(ToolFailure::Cancelled)));
        assert_eq!(app.control_calls().len(), usize::from(granted));
        assert_eq!(
            h.approvals
                .withdrawn
                .load(std::sync::atomic::Ordering::SeqCst),
            usize::from(!granted)
        );
    }
}

#[tokio::test]
async fn the_tools_cannot_run_inside_a_batch() {
    let (h, app) = controlling(vec![]);
    let result = h
        .call(
            "batch",
            json!({"device": "PHONE", "steps": [{"tool": "set_up_device_control"}]}),
        )
        .await;
    assert!(
        matches!(&result, Err(ToolFailure::Invalid(m)) if m.contains("cannot run inside a batch")),
        "{result:?}"
    );
    assert!(app.control_calls().is_empty());
}

#[tokio::test]
async fn browser_control_requires_the_standalone_host_and_fresh_approval() {
    let (mac, _) = setup(FakeAppHost::default(), vec![]);
    assert!(
        !RemoteTools::new(mac.host.clone())
            .tools()
            .iter()
            .any(|t| t.tool.is_device_control())
    );
    let (h, app) = controlling(vec![
        Some(ApprovalDecision::Deny),
        Some(ApprovalDecision::AllowForSession),
        Some(ApprovalDecision::AllowedWithoutAsking),
        Some(ApprovalDecision::AllowOnce),
        Some(ApprovalDecision::AllowOnce),
    ]);
    let remote = RemoteTools::new(h.host.clone());
    let call = |device, tool, args| {
        remote.call(
            AgentClient::new("Browser"),
            device,
            tool,
            args,
            std::time::Duration::from_secs(5),
            CancellationToken::new(),
        )
    };
    let setup = "set_up_device_control";
    assert!(tether_core::tools::remote::asks_the_person(setup));
    assert!(tether_core::tools::remote::asks_the_person(
        "remove_device_control"
    ));
    assert!(call("Test iPhone", setup, "{}").await.is_err());
    assert!(call(" PHONE ", setup, "{}").await.is_err());
    assert!(call("SIM", setup, "{}").await.is_err());
    assert!(call("PHONE", setup, r#"{"device":"SIM"}"#).await.is_err());
    // A denial, a session grant and a blanket allowance all lack this call's consent.
    for _ in 0..3 {
        assert!(matches!(
            call("PHONE", setup, "{}").await,
            Err(ToolFailure::Denied(_))
        ));
    }
    assert!(app.control_calls().is_empty());
    call(
        "PHONE",
        setup,
        r#"{"team":"ABCDE12345","bundle_prefix":"com.example"}"#,
    )
    .await
    .unwrap();
    call("PHONE", "remove_device_control", "{}").await.unwrap();
    assert_eq!(
        app.control_calls(),
        [
            (
                "PHONE".into(),
                Some("ABCDE12345".into()),
                Some("com.example".into()),
                true
            ),
            ("PHONE".into(), None, None, false)
        ]
    );
    let asked = h.approvals.asked.lock().unwrap();
    assert_eq!(asked.len(), 5);
    assert!(asked.iter().all(|a| a.asked_every_time
        && !a.can_stop_asking
        && a.device_id.as_deref() == Some("PHONE")));
}

#[tokio::test(start_paused = true)]
async fn approval_for_a_control_or_web_request_does_not_follow_an_alias_into_a_new_hold() {
    use tether_core::device_holds::{DeviceHolds, fake::FakeDeviceHolds};
    use tether_core::host::{ApprovalProvider, ApprovalRequest};
    use tether_core::webinspector::fake::FakeWebInspectorHost;
    struct Reclaim(Arc<FakeDeviceHolds>, &'static str);
    #[async_trait::async_trait]
    impl ApprovalProvider for Reclaim {
        async fn decide(&self, _: ApprovalRequest) -> ApprovalDecision {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            assert!(self.0.release(self.1).await);
            self.0.agent_call(self.1).await.unwrap();
            ApprovalDecision::AllowOnce
        }
    }
    for (id, tool, args) in [
        (
            "PHONE",
            "set_up_device_control",
            json!({"device":"Test iPhone","team":"ABCDE12345"}),
        ),
        (
            "SIM",
            "evaluate_webview_js",
            json!({"device":"Test Simulator","expression":"document.title"}),
        ),
    ] {
        let holds = Arc::new(FakeDeviceHolds::default());
        let app = Arc::new(FakeAppHost::default().controlling());
        let web = Arc::new(FakeWebInspectorHost::default());
        let h = Harness::with(vec![], |host| {
            host.registry =
                DeviceRegistry::new(vec![Arc::new(FakeBackend::with_devices("fake", devices()))]);
            host.holds = Some(holds.clone());
            host.approvals = Arc::new(Reclaim(holds.clone(), id));
            host.app = Some(app.clone());
            host.webinspector = Some(web.clone());
        });
        h.session.keep_to_device_holds();
        let result = h.call(tool, args).await;
        assert!(app.control_calls().is_empty() && web.calls().is_empty());
        assert!(failure(result).contains("ended"));
        assert!(holds.held_by_agents.lock().unwrap().contains(id));
    }
}
