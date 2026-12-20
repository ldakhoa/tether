//! Simulator details and shared caches: what `list_devices` and `describe_simulator` say,
//! `list_simulator_runtimes`, `build_shared_cache` (asked first, by runtime or by device), and
//! `restart_device` with `slim`.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::{Value, json};
use tether_core::host::{AgentClient, ApprovalDecision};
use tether_core::model::*;
use tether_core::testing::FakeBackend;
use tether_core::tools::remote::{RemoteTools, remote_tool};
use tether_core::tools::simulators::resolve_runtime;
use tether_core::tools::{ToolFailure, ToolSession};
use tokio_util::sync::CancellationToken;

const IOS_26: &str = "com.apple.CoreSimulator.SimRuntime.iOS-26-3";
const IOS_27: &str = "com.apple.CoreSimulator.SimRuntime.iOS-27-0";

fn device(
    id: &str,
    kind: DeviceKind,
    platform: DevicePlatform,
    state: DeviceState,
) -> DeviceDescriptor {
    DeviceDescriptor {
        id: id.into(),
        name: format!("Test {id}"),
        kind,
        platform,
        os_version: "26.3".into(),
        model_name: "Model".into(),
        model_identifier: None,
        state,
        backend_id: "fake".into(),
        unavailability_reason: None,
        simulator: Default::default(),
    }
}

fn details(
    runtime: &str,
    cache: Option<SharedCacheStatus>,
    slim_offered: bool,
) -> SimulatorDetails {
    SimulatorDetails {
        is_slim: false,
        can_start_slim: slim_offered,
        service_tier: None,
        shared_cache: cache,
        runtime: Some(runtime.into()),
        ..Default::default()
    }
}

fn runtime(
    id: &str,
    name: &str,
    version: &str,
    status: Option<SharedCacheStatus>,
) -> SimulatorRuntimeCache {
    SimulatorRuntimeCache {
        id: id.into(),
        name: name.into(),
        platform: DevicePlatform::Ios,
        version: version.into(),
        build: "23A000".into(),
        status,
        building: false,
    }
}

/// OLD runs iOS 26.3 (no cache), OFF is stopped on it, NEW runs iOS 27.0 (cache shipped), and
/// EMU is an Android emulator.
fn setup(script: Vec<Option<ApprovalDecision>>) -> Harness {
    use DeviceKind::{Emulator, Simulator};
    use DevicePlatform::{Android, Ios};
    use DeviceState::{Booted, Shutdown};
    let backend = Arc::new(FakeBackend::with_devices(
        "fake",
        vec![
            device("OLD", Simulator, Ios, Booted),
            device("OFF", Simulator, Ios, Shutdown),
            device("NEW", Simulator, Ios, Booted),
            device("EMU", Emulator, Android, Booted),
        ],
    ));
    backend.set_simulator_details(
        "OLD",
        details(IOS_26, Some(SharedCacheStatus::Missing), true),
    );
    backend.set_simulator_details(
        "OFF",
        details(IOS_26, Some(SharedCacheStatus::Missing), true),
    );
    backend.set_simulator_details(
        "NEW",
        details(IOS_27, Some(SharedCacheStatus::Present), false),
    );
    backend.set_runtimes(vec![
        runtime(
            IOS_26,
            "iOS 26.3",
            "26.3.1",
            Some(SharedCacheStatus::Missing),
        ),
        runtime(IOS_27, "iOS 27.0", "27.0", Some(SharedCacheStatus::Present)),
    ]);
    let approvals = ScriptedApprovals::new(script);
    let feed = Arc::new(Feed::default());
    let (host, home) = host(approvals.clone(), feed.clone(), backend.clone());
    let host = Arc::new(host);
    let session = ToolSession::new(host.clone(), AgentClient::new("Test Agent"));
    Harness {
        backend,
        approvals,
        feed,
        host,
        session,
        home,
    }
}

fn failure(result: Result<tether_core::tools::ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message) | ToolFailure::Invalid(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

#[tokio::test]
async fn list_devices_notes_missing_caches_under_the_table() {
    let h = setup(vec![]);
    let text = h.text("list_devices", json!({})).await;
    let notes: Vec<&str> = text.lines().filter(|line| !line.contains(" | ")).collect();
    assert!(
        notes.iter().any(|line| line.starts_with("iOS 26.3 has no shared cache, so its 2 simulators use several times the memory and start more slowly: Test OLD, Test OFF.")),
        "{text}"
    );
    assert!(!text.contains("Restart to use"), "{text}");

    let h = setup(vec![]);
    h.backend.set_simulator_details(
        "NEW",
        details(IOS_27, Some(SharedCacheStatus::Present), false),
    );
    h.backend.set_simulator_details(
        "OLD",
        details(IOS_26, Some(SharedCacheStatus::Present), true),
    );
    h.backend
        .set_simulator_details("OFF", details(IOS_26, None, true));
    let text = h.text("list_devices", json!({})).await;
    assert!(!text.contains("shared cache"), "{text}");

    // One simulator: the verbs agree with it.
    let h = setup(vec![]);
    h.backend
        .set_simulator_details("OFF", details(IOS_26, None, true));
    let text = h.text("list_devices", json!({})).await;
    assert!(
        text.contains("iOS 26.3 has no shared cache, so its simulator uses several times the memory and starts more slowly: Test OLD."),
        "{text}"
    );
}

#[tokio::test]
async fn list_devices_as_json_carries_the_simulator_fields() {
    let h = setup(vec![]);
    let text = h.text("list_devices", json!({"format": "json"})).await;
    let value: Value = serde_json::from_str(&text).unwrap();
    let devices = value["devices"].as_array().unwrap();
    let old = devices.iter().find(|d| d["id"] == "OLD").unwrap();
    assert_eq!(old["shared_cache"], "missing");
    assert_eq!(old["runtime"], IOS_26);
    // Only what is true is written.
    assert!(old.get("slim").is_none(), "{old}");
    assert_eq!(old["slim_offered"], true);
    assert_eq!(old["state"], "booted");
    let new = devices.iter().find(|d| d["id"] == "NEW").unwrap();
    assert_eq!(new["shared_cache"], "present");
    // An emulator has no simulator fields.
    let emulator = devices.iter().find(|d| d["id"] == "EMU").unwrap();
    for key in [
        "shared_cache",
        "slim",
        "slim_offered",
        "runtime",
        "service_tier",
    ] {
        assert!(emulator.get(key).is_none(), "{key}: {emulator}");
    }
}

#[tokio::test]
async fn describe_simulator_says_how_it_runs_and_refuses_an_emulator() {
    let h = setup(vec![]);
    let text = h.text("describe_simulator", json!({"device": "OLD"})).await;
    assert!(text.contains("Shared cache: missing."), "{text}");
    assert!(text.contains("a slim start is offered"), "{text}");
    let json: Value = serde_json::from_str(
        &h.text(
            "describe_simulator",
            json!({"device": "OLD", "format": "json"}),
        )
        .await,
    )
    .unwrap();
    assert_eq!(
        json,
        json!({"id": "OLD", "name": "Test OLD", "slim": false, "slim_offered": true, "runtime": IOS_26, "shared_cache": "missing"})
    );
    let message = failure(h.call("describe_simulator", json!({"device": "EMU"})).await);
    assert!(message.contains("Apple simulators only"), "{message}");
}

#[tokio::test]
async fn list_simulator_runtimes_marks_the_missing_ones() {
    let h = setup(vec![]);
    let text = h.text("list_simulator_runtimes", json!({})).await;
    let line = text.lines().find(|line| line.contains("iOS 26.3")).unwrap();
    assert!(line.contains("MISSING"), "{text}");
    let line = text.lines().find(|line| line.contains("iOS 27.0")).unwrap();
    assert!(!line.contains("MISSING"), "{text}");
}

#[tokio::test]
async fn of_two_images_of_one_runtime_the_one_in_use_decides() {
    // The backend lists the image CoreSimulator uses first: here one with its cache, then an
    // older image of the same id without one.
    let h = setup(vec![]);
    h.backend.set_runtimes(vec![
        runtime(IOS_27, "iOS 27.0", "27.0", Some(SharedCacheStatus::Present)),
        runtime(IOS_27, "iOS 27.0", "27.0", Some(SharedCacheStatus::Missing)),
    ]);
    let text = h.text("list_simulator_runtimes", json!({})).await;
    assert_eq!(text.matches("iOS 27.0").count(), 1, "{text}");
    assert!(!text.contains("MISSING"), "{text}");
    let text = h
        .text("build_shared_cache", json!({"runtime": "iOS 27.0"}))
        .await;
    assert!(text.ends_with("Nothing was built."), "{text}");
    assert!(h.approvals.asked.lock().unwrap().is_empty());

    // The other way round, the image in use lacks the cache, so it is built.
    let h = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    h.backend.set_runtimes(vec![
        runtime(IOS_27, "iOS 27.0", "27.0", Some(SharedCacheStatus::Missing)),
        runtime(IOS_27, "iOS 27.0", "27.0", Some(SharedCacheStatus::Present)),
    ]);
    let text = h.text("list_simulator_runtimes", json!({})).await;
    assert!(text.contains("MISSING"), "{text}");
    h.text("build_shared_cache", json!({"runtime": IOS_27}))
        .await;
    assert_eq!(h.backend.built_caches(), [IOS_27]);
}

#[tokio::test]
async fn building_asks_first_and_running_simulators_then_need_a_restart() {
    let h = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    let text = h
        .text("build_shared_cache", json!({"runtime": "iOS 26.3"}))
        .await;
    assert!(
        text.starts_with("Built the shared cache of iOS 26.3"),
        "{text}"
    );
    assert!(text.contains("Running on it: Test OLD."), "{text}");
    assert_eq!(
        h.approvals.asked_titles(),
        ["Build the shared cache of iOS 26.3?"]
    );
    assert_eq!(h.backend.built_caches(), [IOS_26]);

    let text = h.text("list_devices", json!({})).await;
    assert!(
        text.contains("Restart to use the newly built shared cache: Test OLD"),
        "{text}"
    );
    let text = h.text("restart_device", json!({"device": "OLD"})).await;
    assert_eq!(text, "Restarted Test OLD. It is running again.");
    let json: Value = serde_json::from_str(
        &h.text(
            "describe_simulator",
            json!({"device": "OLD", "format": "json"}),
        )
        .await,
    )
    .unwrap();
    assert_eq!(json["shared_cache"], "present");
}

#[tokio::test]
async fn a_refused_build_builds_nothing() {
    let h = setup(vec![Some(ApprovalDecision::Deny)]);
    assert!(
        h.call("build_shared_cache", json!({"device": "OLD"}))
            .await
            .is_err()
    );
    assert!(h.backend.built_caches().is_empty());
}

#[tokio::test]
async fn a_device_names_its_runtime_and_a_present_cache_is_not_built_again() {
    let h = setup(vec![Some(ApprovalDecision::AllowForSession)]);
    h.text("build_shared_cache", json!({"device": "OFF"})).await;
    assert_eq!(h.backend.built_caches(), [IOS_26]);

    // A runtime whose cache is built is not asked about: nobody here could answer.
    let h = setup(vec![]);
    let text = h.text("build_shared_cache", json!({"device": "NEW"})).await;
    assert!(
        text.ends_with("already has a shared cache. Nothing was built."),
        "{text}"
    );
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(h.backend.built_caches().is_empty());
}

#[tokio::test]
async fn a_build_needs_one_runtime_or_device_of_the_right_kind() {
    let h = setup(vec![Some(ApprovalDecision::AllowForSession)]);
    let message = failure(
        h.call(
            "build_shared_cache",
            json!({"runtime": "iOS 26.3", "device": "OLD"}),
        )
        .await,
    );
    assert!(message.contains("not both"), "{message}");
    let message = failure(h.call("build_shared_cache", json!({"device": "EMU"})).await);
    assert!(message.contains("Apple simulators only"), "{message}");
    let message = failure(
        h.call("build_shared_cache", json!({"runtime": "iOS 12.0"}))
            .await,
    );
    assert!(
        message.contains("iOS 26.3") && message.contains("iOS 27.0"),
        "{message}"
    );
    // Each was refused before anybody was asked.
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(h.backend.built_caches().is_empty());
}

#[tokio::test]
async fn a_build_that_names_nothing_is_refused_even_with_one_simulator_running() {
    let h = setup(vec![Some(ApprovalDecision::AllowForSession)]);
    let message = failure(h.call("build_shared_cache", json!({})).await);
    assert!(message.contains("give runtime"), "{message}");
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(h.backend.built_caches().is_empty());
}

#[tokio::test]
async fn describe_simulator_says_a_build_runs_and_what_a_tier_kept() {
    let h = setup(vec![]);
    h.backend.set_simulator_details(
        "OLD",
        SimulatorDetails {
            service_tier: Some("lean".into()),
            kept_features: vec!["location".into(), "notifications".into()],
            building: true,
            ..details(IOS_26, Some(SharedCacheStatus::Missing), true)
        },
    );
    let value: serde_json::Value = serde_json::from_str(
        &h.text(
            "describe_simulator",
            json!({"device": "OLD", "format": "json"}),
        )
        .await,
    )
    .unwrap();
    assert_eq!(value["building"], true);
    assert_eq!(value["kept_features"], json!(["location", "notifications"]));
    let text = h.text("describe_simulator", json!({"device": "OLD"})).await;
    assert!(text.contains("keeping location, notifications"), "{text}");
    assert!(
        text.contains("A build of its runtime's shared cache is running"),
        "{text}"
    );
    // Not building: the key is left out.
    let value: serde_json::Value = serde_json::from_str(
        &h.text(
            "describe_simulator",
            json!({"device": "NEW", "format": "json"}),
        )
        .await,
    )
    .unwrap();
    assert!(value.get("building").is_none(), "{value}");
}

#[tokio::test]
async fn a_failed_build_says_why() {
    let h = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    h.backend
        .fail_power("build_shared_cache", "Not enough disk space.");
    let result = h
        .call("build_shared_cache", json!({"runtime": IOS_26}))
        .await;
    let message = match result {
        Err(failure) => failure.to_string(),
        Ok(output) => output.joined_text(),
    };
    assert!(message.contains("Not enough disk space."), "{message}");
}

#[test]
fn runtimes_are_named_by_id_name_or_version() {
    let runtimes = [
        runtime(IOS_26, "iOS 26.3", "26.3.1", None),
        runtime(IOS_27, "iOS 27.0", "27.0", None),
    ];
    assert_eq!(resolve_runtime(&runtimes, IOS_26).unwrap(), IOS_26);
    assert_eq!(resolve_runtime(&runtimes, "ios 26.3").unwrap(), IOS_26);
    assert_eq!(resolve_runtime(&runtimes, "26.3").unwrap(), IOS_26);
    assert_eq!(resolve_runtime(&runtimes, "27.0").unwrap(), IOS_27);
    assert!(resolve_runtime(&runtimes, "18.0").is_err());
}

#[tokio::test]
async fn restart_starts_slim_or_full_when_asked() {
    let h = setup(vec![]);
    let text = h
        .text("restart_device", json!({"device": "OLD", "slim": true}))
        .await;
    assert_eq!(
        text,
        "Restarted Test OLD as a slim simulator. It is running again."
    );
    let text = h
        .text("restart_device", json!({"device": "OLD", "slim": false}))
        .await;
    assert_eq!(
        text,
        "Restarted Test OLD as a full simulator. It is running again."
    );
    assert_eq!(
        h.backend.power(),
        [
            "shutdown OLD",
            "boot OLD slim",
            "shutdown OLD",
            "boot OLD full"
        ]
    );
}

#[tokio::test]
async fn restart_refuses_slim_where_it_is_not_offered_before_stopping_anything() {
    let h = setup(vec![]);
    let message = failure(
        h.call("restart_device", json!({"device": "NEW", "slim": true}))
            .await,
    );
    assert!(message.contains("slim"), "{message}");
    let message = failure(
        h.call("restart_device", json!({"device": "EMU", "slim": true}))
            .await,
    );
    assert!(message.contains("slim"), "{message}");
    assert!(h.backend.power().is_empty());
}

#[tokio::test]
async fn a_paired_browser_builds_without_the_macs_question() {
    let spec = remote_tool("build_shared_cache").unwrap();
    assert!(spec.arguments.is_empty() && spec.takes_device());
    assert!(remote_tool("describe_simulator").unwrap().takes_device());
    let h = setup(vec![]);
    let remote = RemoteTools::new(h.host.clone());
    remote
        .call(
            AgentClient::new("Test Browser"),
            "OLD",
            "build_shared_cache",
            "{}",
            std::time::Duration::from_secs(60),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert_eq!(h.backend.built_caches(), [IOS_26]);
}

#[tokio::test]
async fn the_browsers_restart_keeps_the_choice_and_its_status_reads_stay_out_of_the_list() {
    let h = setup(vec![]);
    let remote = RemoteTools::new(h.host.clone());
    let call = |tool: &'static str, arguments: &'static str| {
        remote.call(
            AgentClient::new("Test Browser"),
            "OLD",
            tool,
            arguments,
            std::time::Duration::from_secs(60),
            CancellationToken::new(),
        )
    };
    call("describe_simulator", r#"{"format":"json"}"#)
        .await
        .unwrap();
    assert!(h.feed.finished().is_empty(), "{:?}", h.feed.finished());
    call("restart_device", r#"{"slim":true}"#).await.unwrap();
    assert_eq!(
        h.backend.power(),
        ["shutdown OLD", "boot OLD slim remembered"]
    );
    assert_eq!(h.feed.finished().len(), 1);
}
