//! The tools a paired remote client (the browser page) may call, run against the scripted host.

mod common;

use std::time::Duration;

use common::*;
use serde_json::Value;
use tether_core::host::{ActivityOutcome, AgentClient};
use tether_core::locale::{DeviceLocale, LocaleChange};
use tether_core::model::SystemAction;
use tether_core::testing::FakeEvent;
use tether_core::tools::ToolFailure;
use tether_core::tools::remote::RemoteTools;
use tokio_util::sync::CancellationToken;

fn browser() -> AgentClient {
    AgentClient::new("Test Browser")
}

async fn call(
    h: &Harness,
    tool: &str,
    arguments: &str,
) -> Result<tether_core::tools::ToolOutput, ToolFailure> {
    RemoteTools::new(h.host.clone())
        .call(
            browser(),
            "FAKE-IPHONE",
            tool,
            arguments,
            Duration::from_secs(10),
            CancellationToken::new(),
        )
        .await
}

#[tokio::test]
async fn the_screen_and_the_apps_come_back_as_json() {
    let h = Harness::new(vec![]);
    let tree: Value = serde_json::from_str(
        &call(&h, "describe_ui", r#"{"format":"json"}"#)
            .await
            .unwrap()
            .joined_text(),
    )
    .unwrap();
    assert_eq!(tree["root"]["role"], "Application");
    assert!(tree["screen"]["width"].as_f64().unwrap() > 0.0);

    let apps: Value = serde_json::from_str(
        &call(
            &h,
            "list_apps",
            r#"{"format":"json","include_system":true}"#,
        )
        .await
        .unwrap()
        .joined_text(),
    )
    .unwrap();
    let ids: Vec<&str> = apps["apps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|app| app["bundleId"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"com.example.Notes"), "{ids:?}");
}

#[tokio::test]
async fn a_browser_reads_reports_that_belong_to_the_selected_device() {
    let h = Harness::new(vec![]);
    let list = call(
        &h,
        "list_crash_reports",
        r#"{"kind":"crash","limit":10,"format":"json"}"#,
    )
    .await
    .unwrap();
    let list: Value = serde_json::from_str(&list.joined_text()).unwrap();
    let reports = list["reports"].as_array().unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0]["kind"], "crash");
    assert_eq!(reports[0]["process"], "NotesDemo");
    let id = reports[0]["id"].as_str().unwrap();

    let arguments = serde_json::json!({ "id": id, "format": "json" }).to_string();
    let summary = call(&h, "read_crash_report", &arguments).await.unwrap();
    let summary: Value = serde_json::from_str(&summary.joined_text()).unwrap();
    assert!(summary["summary"].as_str().unwrap().contains("NotesDemo"));
    assert!(summary["original"].is_null());

    let arguments = serde_json::json!({ "id": id, "format": "json", "raw": true }).to_string();
    let report = call(&h, "read_crash_report", &arguments).await.unwrap();
    let report: Value = serde_json::from_str(&report.joined_text()).unwrap();
    assert!(report["original"].as_str().unwrap().contains("NotesDemo"));
    assert_eq!(report["originalTruncated"], false);

    let missing = call(&h, "read_crash_report", r#"{"id":"missing.ips"}"#).await;
    assert!(matches!(missing, Err(ToolFailure::Failed(message)) if message.contains("no longer")));
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn a_browser_updates_supported_settings_and_can_clear_location() {
    let h = Harness::new(vec![]);
    call(
        &h,
        "set_device_setting",
        r#"{"setting":"appearance","value":"dark"}"#,
    )
    .await
    .unwrap();
    call(&h, "set_location", r#"{"latitude":1.5,"longitude":-2.5}"#)
        .await
        .unwrap();
    let settings = call(&h, "get_device_settings", r#"{"format":"json"}"#)
        .await
        .unwrap();
    let snapshot: Value = serde_json::from_str(&settings.joined_text()).unwrap();
    assert_eq!(snapshot["settings"]["appearance"]["value"], "dark");
    assert_eq!(
        snapshot["settings"]["appearance"]["choices"],
        serde_json::json!(["light", "dark"])
    );
    assert_eq!(snapshot["settings"]["location"]["value"]["latitude"], 1.5);
    assert_eq!(snapshot["settings"]["increase_contrast"]["value"], false);

    call(
        &h,
        "play_route",
        r#"{"points":[{"latitude":1,"longitude":2},{"latitude":3,"longitude":4}],"speed":3}"#,
    )
    .await
    .unwrap();
    call(&h, "clear_location", "{}").await.unwrap();
    assert!(h.phone().settings_now().simulated_location.is_none());
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn a_browser_runs_app_actions_status_bar_and_language_changes() {
    let h = Harness::new(vec![]);
    h.phone().set_locale_support(
        DeviceLocale::new("en", Some("US".into())),
        LocaleChange {
            restarted: vec!["the home screen".into()],
            running_apps_follow: false,
        },
    );
    call(
        &h,
        "set_device_language",
        r#"{"language":"ja","region":"JP"}"#,
    )
    .await
    .unwrap();
    let settings = call(&h, "get_device_settings", r#"{"format":"json"}"#)
        .await
        .unwrap();
    let snapshot: Value = serde_json::from_str(&settings.joined_text()).unwrap();
    assert_eq!(snapshot["locale"]["language"], "ja");
    assert_eq!(snapshot["locale"]["region"], "JP");
    assert_eq!(snapshot["locale"]["supported"], true);

    call(
        &h,
        "send_push_notification",
        r#"{"bundle_id":"com.example.Notes","payload":{"aps":{"alert":{"title":"Hi"}}}}"#,
    )
    .await
    .unwrap();
    call(
        &h,
        "set_app_permission",
        r#"{"action":"grant","service":"photos","bundle_id":"com.example.Notes"}"#,
    )
    .await
    .unwrap();
    call(&h, "set_status_bar", r#"{"clean":true}"#)
        .await
        .unwrap();
    call(&h, "clear_status_bar", "{}").await.unwrap();

    // Browser recording never accepts an arbitrary Mac file path.
    let bad = call(&h, "start_recording", r#"{"path":"/tmp/x.mp4"}"#).await;
    assert!(matches!(bad, Err(ToolFailure::Invalid(_))));
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn launching_runs_without_asking_and_shows_in_the_activity_list() {
    let h = Harness::new(vec![]);
    call(&h, "launch_app", r#"{"bundle_id":"com.example.Notes"}"#)
        .await
        .unwrap();
    assert!(h.approvals.asked_titles().is_empty());
    assert!(
        h.phone()
            .events()
            .contains(&FakeEvent::Launch("com.example.Notes".into()))
    );
    let activity = h.feed.finished();
    let last = activity.last().unwrap();
    assert_eq!(last.tool, "launch_app");
    assert_eq!(last.client.name, "Test Browser");
    assert_eq!(last.device_id.as_deref(), Some("FAKE-IPHONE"));
    assert_eq!(last.outcome, ActivityOutcome::Succeeded);
}

#[tokio::test]
async fn tools_outside_the_list_never_reach_the_device() {
    let h = Harness::new(vec![]);
    for (tool, arguments) in [
        (
            "batch",
            r#"{"steps":[{"tool":"uninstall_app","arguments":{"bundle_id":"com.example.Notes"}}]}"#,
        ),
        ("uninstall_app", r#"{"bundle_id":"com.example.Notes"}"#),
        ("erase_device", "{}"),
        ("tap", r#"{"x":1,"y":1}"#),
    ] {
        let result = call(&h, tool, arguments).await;
        assert!(
            matches!(result, Err(ToolFailure::Invalid(_))),
            "{tool}: {result:?}"
        );
    }
    assert!(h.approvals.asked_titles().is_empty());
    assert!(h.phone().events().is_empty(), "{:?}", h.phone().events());
}

#[tokio::test]
async fn a_browser_shakes_the_device_and_does_no_other_system_action() {
    let h = Harness::new(vec![]);
    let refused = call(&h, "system_action", r#"{"action":"toggle_mute"}"#).await;
    assert!(
        matches!(refused, Err(ToolFailure::Invalid(_))),
        "{refused:?}"
    );
    assert!(h.phone().events().is_empty(), "{:?}", h.phone().events());

    let output = call(&h, "system_action", r#"{"action":"shake"}"#)
        .await
        .unwrap();
    assert_eq!(output.joined_text(), "Shook the device.");
    assert_eq!(
        h.phone().events(),
        [FakeEvent::SystemAction(SystemAction::Shake)]
    );
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn a_slow_call_stops_at_its_timeout() {
    let h = Harness::new(vec![]);
    let result = RemoteTools::new(h.host.clone())
        .call(
            browser(),
            "FAKE-IPHONE",
            "read_logs",
            "{}",
            Duration::ZERO,
            CancellationToken::new(),
        )
        .await;
    // Either the logs were quicker than no time at all, or the call says it was stopped.
    if let Err(failure) = result {
        assert!(failure.to_string().contains("was stopped"), "{failure}");
    }
}

#[test]
fn the_host_offers_listed_tools_supported_by_its_backends() {
    let h = Harness::new(vec![]);
    // The tools that act on the Mac are checked in their own test below.
    let names: Vec<&str> = RemoteTools::new(h.host.clone())
        .tools()
        .iter()
        .filter(|tool| tool.takes_device())
        .map(|tool| tool.name())
        .collect();
    assert_eq!(
        names,
        [
            "describe_ui",
            "accessibility_audit",
            "shutdown_device",
            "go_back",
            "hide_keyboard",
            "system_action",
            "list_apps",
            "launch_app",
            "terminate_app",
            "read_logs",
            "list_crash_reports",
            "read_crash_report",
            "get_device_settings",
            "set_device_setting",
            "set_location",
            "clear_location",
            "play_route",
            "set_device_language",
            "send_push_notification",
            "set_app_permission",
            "set_status_bar",
            "clear_status_bar",
            "start_recording",
            "stop_recording",
            "list_app_permissions",
            "set_ca_debug",
            "simulate_memory_warning",
            "get_camera_feed",
            "set_camera_feed",
        ]
    );
}

#[tokio::test]
async fn a_browser_runs_accessibility_audit_as_json() {
    let h = Harness::new(vec![]);
    let out = call(
        &h,
        "accessibility_audit",
        r#"{"format":"json","contrast":false}"#,
    )
    .await
    .expect("audit runs");
    let json: Value = serde_json::from_str(&out.joined_text()).expect("valid JSON");
    assert!(json["elementsChecked"].as_u64().is_some());
    assert!(json["issues"].is_array());
    assert!(json["notes"].is_array());
    assert!(json["text"].is_string());
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn safe_camera_changes_do_not_ask_for_approval() {
    let h = Harness::new(vec![]);
    for arguments in [r#"{"source":"placeholder"}"#, r#"{"source":"off"}"#] {
        call(&h, "set_camera_feed", arguments).await.unwrap();
    }
    for arguments in [
        r#"{"source":"image"}"#,
        r#"{"source":"video"}"#,
        r#"{"source":"mac_camera"}"#,
        r#"{"source":"off","path":"/tmp/file.png"}"#,
    ] {
        assert!(matches!(
            call(&h, "set_camera_feed", arguments).await,
            Err(ToolFailure::Invalid(_))
        ));
    }
    assert!(h.approvals.asked_titles().is_empty());
}

async fn call_on_the_mac(
    h: &Harness,
    client: AgentClient,
    tool: &str,
    arguments: &str,
) -> Result<tether_core::tools::ToolOutput, ToolFailure> {
    RemoteTools::new(h.host.clone())
        .call(
            client,
            "",
            tool,
            arguments,
            Duration::from_secs(10),
            CancellationToken::new(),
        )
        .await
}

#[tokio::test]
async fn a_browser_lists_simulator_models_and_creates_one_without_a_device() {
    let h = Harness::new(vec![]);
    let me = browser();
    let offered: Vec<&str> = RemoteTools::new(h.host.clone())
        .tools()
        .iter()
        .map(|spec| spec.name())
        .collect();
    assert!(offered.contains(&"list_simulator_models"), "{offered:?}");
    assert!(offered.contains(&"create_simulator"), "{offered:?}");
    assert!(!offered.contains(&"delete_simulator"), "{offered:?}");

    let catalog: Value = serde_json::from_str(
        &call_on_the_mac(
            &h,
            me.clone(),
            "list_simulator_models",
            r#"{"format":"json"}"#,
        )
        .await
        .unwrap()
        .joined_text(),
    )
    .unwrap();
    let model = &catalog["models"][1];
    assert_eq!(model["name"], "iPhone 17");
    assert_eq!(model["platform"], "iOS");
    assert_eq!(
        model["runtimes"],
        serde_json::json!([
            "com.apple.CoreSimulator.SimRuntime.iOS-27-0",
            "com.apple.CoreSimulator.SimRuntime.iOS-26-3"
        ])
    );
    assert_eq!(catalog["runtimes"][0]["version"], "27.0");

    let created = call_on_the_mac(
        &h,
        me.clone(),
        "create_simulator",
        r#"{"name":"TetherTest-Browser","model":"iPhone 17","os_version":"26.3"}"#,
    )
    .await
    .unwrap();
    assert!(
        created.joined_text().contains("id FAKE-CREATED-1."),
        "{}",
        created.joined_text()
    );
    assert!(!created.joined_text().contains("temporary"));
    assert_eq!(
        h.backend.created(),
        [(
            "TetherTest-Browser".into(),
            "iPhone 17".into(),
            Some("26.3".into())
        )]
    );
    assert!(h.backend.created_temporary().is_empty());
    assert_eq!(h.host.remote_simulators.count(&me.id), 1);

    // The same call naming a device is refused before anything is made.
    let refused = RemoteTools::new(h.host.clone())
        .call(
            me.clone(),
            "FAKE-IPHONE",
            "create_simulator",
            r#"{"name":"Other","model":"iPhone 17"}"#,
            Duration::from_secs(10),
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&refused, ToolFailure::Invalid(m) if m.contains("must name no device")),
        "{refused:?}"
    );
    assert_eq!(h.backend.created().len(), 1);
}

#[tokio::test]
async fn a_browser_may_keep_only_so_many_simulators() {
    use tether_core::tools::remote::MAX_REMOTE_SIMULATORS;
    let h = Harness::new(vec![]);
    let me = browser();
    for index in 0..MAX_REMOTE_SIMULATORS {
        let arguments = format!(r#"{{"name":"TetherTest-{index}","model":"iPhone 17"}}"#);
        call_on_the_mac(&h, me.clone(), "create_simulator", &arguments)
            .await
            .unwrap();
    }
    let error = call_on_the_mac(
        &h,
        me.clone(),
        "create_simulator",
        r#"{"name":"One Too Many","model":"iPhone 17"}"#,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&error, ToolFailure::Failed(m) if m.contains("the most it may")),
        "{error:?}"
    );
    assert_eq!(h.backend.created().len(), MAX_REMOTE_SIMULATORS);
    // A simulator deleted on the Mac makes room.
    h.host
        .registry
        .delete_device("FAKE-CREATED-1")
        .await
        .unwrap();
    call_on_the_mac(
        &h,
        me.clone(),
        "create_simulator",
        r#"{"name":"Room Again","model":"iPhone 17"}"#,
    )
    .await
    .unwrap();
    // A failed create counts nothing.
    let other = AgentClient::new("Other Browser");
    let failed = call_on_the_mac(
        &h,
        other.clone(),
        "create_simulator",
        r#"{"name":"Nope","model":"Pixel 9"}"#,
    )
    .await;
    assert!(failed.is_err() || failed.unwrap().is_error);
    assert_eq!(h.host.remote_simulators.count(&other.id), 0);
}
