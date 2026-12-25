//! The tools a paired remote client (the browser page) may call, run against the scripted host.

mod common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use common::*;
use serde_json::Value;
use tether_core::app_files::AppContainer;
use tether_core::host::{ActivityOutcome, AgentClient, ApprovalDecision};
use tether_core::locale::{DeviceLocale, LocaleChange};
use tether_core::model::SystemAction;
use tether_core::testing::FakeEvent;
use tether_core::tools::app_files::MAX_REMOTE_FILE_BYTES;
use tether_core::tools::remote::{RemoteTools, asks_the_person};
use tether_core::tools::{Content, ToolFailure};
use tether_core::user_defaults::DomainKind;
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
async fn browser_keyboard_checks_return_no_ui_tree_or_keys() {
    let host = Harness::new(vec![]);
    let result = call(
        &host,
        "describe_ui",
        r#"{"keyboard_only":true,"format":"json"}"#,
    )
    .await
    .unwrap();
    let report: Value = serde_json::from_str(&result.joined_text()).unwrap();
    assert_eq!(report.as_object().unwrap().len(), 4);
    assert_eq!(report.get("keyboard"), Some(&Value::Null));
    assert!(report.get("root").is_none());
    assert!(
        call(&host, "describe_ui", r#"{"keyboard_only":true}"#)
            .await
            .is_err()
    );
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

/// The page's App Actions starts on this app; the page reads it out of the sentence.
#[tokio::test]
async fn a_browser_asks_which_app_is_in_front() {
    let h = Harness::new(vec![]);
    call(&h, "launch_app", r#"{"bundle_id":"com.example.Notes"}"#)
        .await
        .unwrap();
    let answer = call(&h, "get_foreground_app", "").await.unwrap();
    assert_eq!(
        answer.joined_text(),
        "Foreground app: Notes Demo (com.example.Notes)."
    );
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn a_browser_reads_an_apps_preferences_and_cannot_change_them() {
    let h = Harness::new(vec![]);
    h.phone().add_user_defaults(
        "com.example.Notes",
        "com.example.Notes",
        DomainKind::App,
        serde_json::json!({"theme": "dark", "launches": 12}),
    );
    let answer = call(
        &h,
        "get_user_defaults",
        r#"{"bundle_id":"com.example.Notes","format":"json"}"#,
    )
    .await
    .unwrap()
    .joined_text();
    let answer: Value = serde_json::from_str(&answer).unwrap();
    assert_eq!(
        answer["domains"][0]["entries"],
        serde_json::json!([
            {"key": "launches", "type": "integer", "value": 12},
            {"key": "theme", "type": "string", "value": "dark"},
        ])
    );

    for (tool, arguments) in [
        (
            "set_user_default",
            r#"{"bundle_id":"com.example.Notes","key":"theme","value":"light"}"#,
        ),
        (
            "delete_user_default",
            r#"{"bundle_id":"com.example.Notes","key":"theme"}"#,
        ),
    ] {
        let error = call(&h, tool, arguments).await.unwrap_err();
        assert!(
            matches!(&error, ToolFailure::Invalid(m) if m.contains("not one of the tools")),
            "{tool}: {error:?}"
        );
    }
    assert!(!h.phone().events().iter().any(|e| matches!(
        e,
        FakeEvent::UserDefaultSet(..) | FakeEvent::UserDefaultRemoved(..)
    )));
    assert!(h.approvals.asked_titles().is_empty());
}

/// The files under `folder`, however deep.
fn files_below(folder: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .flatten()
        .flat_map(|entry| {
            let path = entry.path();
            if path.is_dir() {
                files_below(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}

/// A harness whose Notes app keeps a text, a picture, a database and an empty file.
fn harness_with_files() -> Harness {
    let h = Harness::new(vec![]);
    let add = |path: &str, data: &[u8]| {
        h.phone()
            .add_app_file("com.example.Notes", &AppContainer::Data, path, data);
    };
    add("Documents/note.txt", b"Buy milk\n");
    add("Documents/photo.png", b"\x89PNG\r\n\x1a\nrest");
    add("Library/store.db", b"SQLite format 3\0\x01\x02");
    add("tmp/empty", b"");
    h
}

async fn read_file(h: &Harness, path: &str) -> Result<tether_core::tools::ToolOutput, ToolFailure> {
    let arguments = serde_json::json!({"bundle_id": "com.example.Notes", "path": path}).to_string();
    call(h, "read_app_file", &arguments).await
}

#[tokio::test]
async fn a_browser_lists_an_apps_files_as_json() {
    let h = harness_with_files();
    let answer = call(
        &h,
        "list_app_files",
        r#"{"bundle_id":"com.example.Notes","path":"Documents","format":"json"}"#,
    )
    .await
    .unwrap()
    .joined_text();
    let answer: Value = serde_json::from_str(&answer).unwrap();
    assert_eq!(answer["path"], "Documents");
    assert_eq!(answer["total"], 2);
    assert_eq!(
        answer["entries"][0],
        serde_json::json!({"name": "note.txt", "kind": "file", "size": 9, "modified": 1_796_292_000})
    );
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn a_browser_gets_a_files_bytes_and_nothing_stays_on_the_mac() {
    let h = harness_with_files();
    for (path, kind, mime, data) in [
        (
            "Documents/note.txt",
            "text",
            "application/octet-stream",
            &b"Buy milk\n"[..],
        ),
        (
            "Documents/photo.png",
            "image",
            "image/png",
            &b"\x89PNG\r\n\x1a\nrest"[..],
        ),
        (
            "Library/store.db",
            "binary",
            "application/octet-stream",
            &b"SQLite format 3\0\x01\x02"[..],
        ),
    ] {
        let out = read_file(&h, path).await.unwrap();
        let said: Value = serde_json::from_str(&out.joined_text()).unwrap();
        assert_eq!(
            said,
            serde_json::json!({"path": path, "size": data.len(), "kind": kind})
        );
        assert!(
            matches!(&out.content[1], Content::Image { data: sent, mime_type } if sent == data && *mime_type == mime),
            "{path}"
        );
    }
    let empty = read_file(&h, "tmp/empty").await.unwrap();
    assert_eq!(empty.content.len(), 1);
    assert!(empty.joined_text().contains("\"kind\":\"empty\""));
    assert_eq!(
        files_below(&h.host.paths.caches),
        Vec::<std::path::PathBuf>::new()
    );
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn a_browser_is_not_sent_a_file_over_the_limit_or_one_outside_the_container() {
    let h = harness_with_files();
    let largest = vec![b'x'; MAX_REMOTE_FILE_BYTES as usize];
    h.phone().add_app_file(
        "com.example.Notes",
        &AppContainer::Data,
        "tmp/largest",
        &largest,
    );
    assert!(read_file(&h, "tmp/largest").await.is_ok());
    h.phone().add_app_file(
        "com.example.Notes",
        &AppContainer::Data,
        "tmp/larger",
        &vec![b'x'; MAX_REMOTE_FILE_BYTES as usize + 1],
    );
    let refused = read_file(&h, "tmp/larger").await.unwrap_err();
    assert!(
        matches!(&refused, ToolFailure::Failed(m) if m.contains("more than the 4.0 MB")),
        "{refused:?}"
    );

    h.phone()
        .add_app_link("com.example.Notes", &AppContainer::Data, "tmp/out");
    for path in ["tmp/out", "../outside", "/etc/hosts", "Documents"] {
        let refused = read_file(&h, path).await;
        assert!(refused.is_err(), "{path}: {refused:?}");
    }
    h.phone().set_pull_failure(Some("The copy did not work."));
    assert!(read_file(&h, "Documents/note.txt").await.is_err());
    assert_eq!(
        files_below(&h.host.paths.caches),
        Vec::<std::path::PathBuf>::new()
    );
}

#[tokio::test]
async fn a_browser_cannot_write_or_take_a_whole_container() {
    let h = harness_with_files();
    for (tool, arguments) in [
        (
            "write_app_file",
            r#"{"bundle_id":"com.example.Notes","path":"Documents/note.txt","content":"x"}"#,
        ),
        ("download_app_data", r#"{"bundle_id":"com.example.Notes"}"#),
    ] {
        let error = call(&h, tool, arguments).await.unwrap_err();
        assert!(
            matches!(&error, ToolFailure::Invalid(m) if m.contains("not one of the tools")),
            "{tool}: {error:?}"
        );
    }
    assert_eq!(
        h.phone().app_file_now(
            "com.example.Notes",
            &AppContainer::Data,
            "Documents/note.txt"
        ),
        Some(b"Buy milk\n".to_vec())
    );
    assert!(h.approvals.asked_titles().is_empty());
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
async fn a_browser_sets_an_emulator_s_battery_and_network_link() {
    let h = Harness::new(vec![]);
    h.phone()
        .set_settings(tether_core::settings::DeviceSettingsState {
            battery_level: Some(100),
            charger: Some(tether_core::settings::Charger::Ac),
            network_speed: Some(tether_core::settings::NetworkSpeed::new(0.0, 0.0)),
            network_latency: Some(tether_core::settings::NetworkLatency::new(0, 0)),
            ..h.phone().settings_now()
        });
    for arguments in [
        r#"{"setting":"battery_level","value":20}"#,
        r#"{"setting":"charger","value":"none"}"#,
        r#"{"setting":"network_speed","value":"1000:500"}"#,
        r#"{"setting":"network_latency","value":"gsm"}"#,
    ] {
        call(&h, "set_device_setting", arguments).await.unwrap();
    }
    let now = h.phone().settings_now();
    assert_eq!(now.battery_level, Some(20));
    assert_eq!(now.charger, Some(tether_core::settings::Charger::None));
    assert_eq!(
        now.network_speed,
        Some(tether_core::settings::NetworkSpeed::new(1000.0, 500.0))
    );
    // A value out of range is refused before the device is asked, as for any client.
    let refused = call(
        &h,
        "set_device_setting",
        r#"{"setting":"battery_level","value":250}"#,
    )
    .await;
    assert!(
        matches!(refused, Err(ToolFailure::Invalid(_))),
        "{refused:?}"
    );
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
async fn browser_recording_uses_the_same_device_key_as_its_receipt() {
    let h = Harness::new(vec![]);
    for target in ["fake-iphone", " FAKE-IPHONE "] {
        for tool in ["start_recording", "stop_recording"] {
            let result = RemoteTools::new(h.host.clone())
                .call(
                    browser(),
                    target,
                    tool,
                    "{}",
                    Duration::from_secs(10),
                    CancellationToken::new(),
                )
                .await;
            assert!(
                matches!(result, Err(ToolFailure::Invalid(_))),
                "{tool} accepted {target}"
            );
        }
    }
}

#[tokio::test]
async fn a_browser_recording_names_no_path_and_hands_the_host_the_movie() {
    let h = Harness::new(vec![]);
    let work = std::sync::Arc::new(tether_core::tools::remote::RemoteWork::default());
    let started = RemoteTools::new(h.host.clone())
        .call_tracking(
            browser(),
            "FAKE-IPHONE",
            "start_recording",
            "{}",
            Duration::from_secs(10),
            CancellationToken::new(),
            work.clone(),
        )
        .await
        .unwrap()
        .joined_text();
    assert_eq!(work.recording().as_deref(), Some("/tmp/Fake Recording.mov"));
    assert_eq!(work.capture_id(), None);
    assert!(!started.contains('/'), "{started}");
    assert!(started.starts_with("Recording "), "{started}");

    let stopped: Value = serde_json::from_str(
        &call(&h, "stop_recording", "{}")
            .await
            .unwrap()
            .joined_text(),
    )
    .unwrap();
    let message = stopped["message"].as_str().unwrap();
    assert!(message.starts_with("Saved the recording of "), "{message}");
    assert!(!message.contains('/'), "{message}");
    // The path is for the host, which keeps it from the browser.
    assert_eq!(stopped["file"], "/tmp/Fake Recording.mov");

    // A failure passes through as it is.
    assert!(call(&h, "stop_recording", "{}").await.is_err());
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
async fn a_browser_opens_a_link_without_asking_and_an_agent_still_asks() {
    let h = Harness::new(vec![Some(ApprovalDecision::Deny)]);
    let opened = call(&h, "open_url", r#"{"url":"example://item/7"}"#)
        .await
        .unwrap();
    assert!(!opened.is_error, "{opened:?}");
    assert!(h.approvals.asked_titles().is_empty());
    let link = FakeEvent::OpenUrl("example://item/7".into());
    assert!(h.phone().events().contains(&link));
    let activity = h.feed.finished();
    let last = activity.last().unwrap();
    assert_eq!(last.tool, "open_url");
    assert_eq!(last.client.name, "Test Browser");
    assert_eq!(last.device_id.as_deref(), Some("FAKE-IPHONE"));
    assert_eq!(last.outcome, ActivityOutcome::Succeeded);

    let refused = call(&h, "open_url", r#"{"url":"file:///Users/someone/a.txt"}"#).await;
    assert!(
        matches!(refused, Err(ToolFailure::Invalid(_))),
        "{refused:?}"
    );
    assert_eq!(h.phone().events(), [link]);

    let declined = h
        .call(
            "open_url",
            serde_json::json!({"device": "FAKE-IPHONE", "url": "example://other"}),
        )
        .await;
    assert!(
        matches!(declined, Err(ToolFailure::Denied(_))),
        "{declined:?}"
    );
    assert_eq!(
        h.approvals.asked_titles(),
        ["Open example://other on Fake iPhone?"]
    );
}

#[tokio::test]
async fn a_browser_uninstalls_an_app_only_after_the_person_at_the_host_allows_it() {
    let h = Harness::new(vec![
        Some(ApprovalDecision::Deny),
        Some(ApprovalDecision::AllowForSession),
        Some(ApprovalDecision::Deny),
    ]);
    let arguments = r#"{"bundle_id":"com.example.Notes"}"#;
    assert_eq!(
        call(&h, "uninstall_app", arguments).await,
        Err(ToolFailure::Denied(
            "The uninstall was declined on the host Mac.".into()
        ))
    );
    assert!(h.phone().events().is_empty());

    call(&h, "uninstall_app", arguments).await.unwrap();
    assert_eq!(
        h.phone().events(),
        vec![FakeEvent::Uninstall("com.example.Notes".into())]
    );
    // An answer for the session does not cover the next removal.
    let again = call(&h, "uninstall_app", arguments).await;
    assert!(matches!(again, Err(ToolFailure::Denied(_))), "{again:?}");

    let asked = h.approvals.asked.lock().unwrap();
    assert_eq!(asked.len(), 3);
    for request in asked.iter() {
        assert_eq!(
            request.title,
            "Uninstall com.example.Notes from Fake iPhone?"
        );
        assert_eq!(
            request.detail.as_deref(),
            Some("Test Browser wants to remove the app and its data.")
        );
        assert!(request.erases_data && request.asked_every_time);
    }
    assert!(asks_the_person("uninstall_app"));
}

#[tokio::test]
async fn a_browser_that_goes_away_withdraws_its_uninstall_question() {
    let h = Harness::new(vec![None]);
    let cancel = CancellationToken::new();
    let remote = RemoteTools::new(h.host.clone());
    let (answer, ()) = tokio::join!(
        remote.call(
            browser(),
            "FAKE-IPHONE",
            "uninstall_app",
            r#"{"bundle_id":"com.example.Notes"}"#,
            Duration::from_secs(10),
            cancel.clone(),
        ),
        async {
            eventually(|| !h.approvals.asked_titles().is_empty()).await;
            cancel.cancel();
        }
    );
    assert_eq!(answer, Err(ToolFailure::Cancelled));
    assert_eq!(h.approvals.withdrawn.load(Ordering::SeqCst), 1);
    assert!(h.phone().events().is_empty());
}

#[tokio::test]
async fn tools_outside_the_list_never_reach_the_device() {
    let h = Harness::new(vec![]);
    for (tool, arguments) in [
        (
            "batch",
            r#"{"steps":[{"tool":"uninstall_app","arguments":{"bundle_id":"com.example.Notes"}}]}"#,
        ),
        ("reset_keychain", "{}"),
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
async fn a_browser_opens_system_ui_and_does_no_other_system_action() {
    let h = Harness::new(vec![]);
    for arguments in [
        r#"{"action":"toggle_mute"}"#,
        r#"{"action":"siri"}"#,
        r#"{"action":"erase_all_content"}"#,
        r#"{"action":"touch_fingerprint","finger":3}"#,
    ] {
        let refused = call(&h, "system_action", arguments).await;
        assert!(
            matches!(refused, Err(ToolFailure::Invalid(_))),
            "{arguments}: {refused:?}"
        );
    }
    assert!(h.phone().events().is_empty(), "{:?}", h.phone().events());

    for action in [
        "control_center",
        "notification_center",
        "spotlight",
        "shake",
    ] {
        call(&h, "system_action", &format!(r#"{{"action":"{action}"}}"#))
            .await
            .unwrap_or_else(|failure| panic!("{action}: {failure:?}"));
    }
    assert_eq!(
        h.phone().events(),
        [
            FakeEvent::SystemAction(SystemAction::ControlCenter),
            FakeEvent::SystemAction(SystemAction::NotificationCenter),
            FakeEvent::SystemAction(SystemAction::Spotlight),
            FakeEvent::SystemAction(SystemAction::Shake),
        ]
    );
    assert!(h.approvals.asked_titles().is_empty());
}

/// A harness whose backend lists a shut-down Android emulator, "EMU", and the usual devices.
fn with_an_emulator() -> Harness {
    use std::sync::Arc;
    use tether_core::model::{DeviceDescriptor, DeviceKind, DevicePlatform, DeviceState};
    use tether_core::testing::{FakeBackend, sample_devices};
    let mut devices = sample_devices("fake");
    devices.push(DeviceDescriptor {
        id: "EMU".into(),
        name: "Test EMU".into(),
        kind: DeviceKind::Emulator,
        platform: DevicePlatform::Android,
        os_version: "15".into(),
        model_name: "Pixel 9".into(),
        model_identifier: None,
        state: DeviceState::Shutdown,
        backend_id: "fake".into(),
        unavailability_reason: None,
        simulator: Default::default(),
    });
    let backend = Arc::new(FakeBackend::with_devices("fake", devices));
    let approvals = ScriptedApprovals::new(vec![]);
    let feed = Arc::new(Feed::default());
    let (host, home) = host(approvals.clone(), feed.clone(), backend.clone());
    let host = Arc::new(host);
    let session = tether_core::tools::ToolSession::new(host.clone(), browser());
    Harness {
        backend,
        approvals,
        feed,
        host,
        session,
        home,
    }
}

async fn call_on(
    h: &Harness,
    device: &str,
    tool: &str,
    arguments: &str,
) -> Result<tether_core::tools::ToolOutput, ToolFailure> {
    RemoteTools::new(h.host.clone())
        .call(
            browser(),
            device,
            tool,
            arguments,
            Duration::from_secs(10),
            CancellationToken::new(),
        )
        .await
}

#[tokio::test]
async fn a_browser_cold_boots_a_stopped_emulator_without_asking() {
    let h = with_an_emulator();
    let output = call_on(&h, "EMU", "boot_device", r#"{"cold_boot":true}"#)
        .await
        .unwrap();
    assert_eq!(
        output.joined_text(),
        "Booted Test EMU cold, without its saved state."
    );
    assert_eq!(h.backend.cold_booted(), ["EMU"]);
    assert!(h.approvals.asked_titles().is_empty());

    // A running one, or a simulator, is refused by the tool itself, as for an agent.
    let running = call_on(&h, "EMU", "boot_device", r#"{"cold_boot":true}"#).await;
    assert!(
        matches!(&running, Err(failure) if failure.to_string().contains("already running")),
        "{running:?}"
    );
    let simulator = call_on(&h, "FAKE-IPAD", "boot_device", r#"{"cold_boot":true}"#).await;
    assert!(
        matches!(&simulator, Err(failure) if failure.to_string().contains("Android emulators")),
        "{simulator:?}"
    );
    // Booting plainly needs no option at all.
    call_on(&h, "FAKE-IPAD", "boot_device", "{}").await.unwrap();
    assert_eq!(h.backend.cold_booted(), ["EMU"]);

    // Nothing but the option passes.
    for arguments in [r#"{"device":"FAKE-IPAD"}"#, r#"{"slim":true}"#] {
        let refused = call_on(&h, "EMU", "boot_device", arguments).await;
        assert!(
            matches!(&refused, Err(ToolFailure::Invalid(m)) if m.contains("cannot pass")),
            "{arguments}: {refused:?}"
        );
    }
}

#[tokio::test]
async fn a_browser_renames_a_stopped_emulator_with_edit_emulator_only() {
    let h = with_an_emulator();
    let renamed = call_on(&h, "EMU", "edit_emulator", r#"{"name":"Test Renamed"}"#).await;
    assert!(renamed.is_ok(), "{renamed:?}");
    // A name a browser may not give is refused before the Mac is asked.
    let refused = call_on(&h, "EMU", "edit_emulator", r#"{"name":"bad/name"}"#).await;
    assert!(
        matches!(&refused, Err(ToolFailure::Invalid(m)) if m.starts_with("edit_emulator: ")),
        "{refused:?}"
    );
    assert!(h.approvals.asked_titles().is_empty());
}

// MARK: Rename, delete and wipe from the device's menu

#[tokio::test]
async fn a_browser_renames_a_simulator_and_an_emulator_without_asking() {
    let h = with_an_emulator();
    for (device, name) in [("FAKE-IPAD", "Checkout flow"), ("EMU", "Pixel (tests)")] {
        let arguments = serde_json::json!({ "name": name }).to_string();
        let renamed = call_on(&h, device, "rename_simulator", &arguments).await;
        assert!(renamed.is_ok(), "{renamed:?}");
    }
    let names: Vec<String> = h
        .host
        .registry
        .devices(false)
        .await
        .into_iter()
        .map(|d| d.name)
        .collect();
    assert!(names.contains(&"Checkout flow".to_owned()), "{names:?}");
    assert!(names.contains(&"Pixel (tests)".to_owned()), "{names:?}");
    // A name a browser may not give, or another argument, is refused before anything runs.
    for arguments in [r#"{"name":"bad/name"}"#, r#"{"name":"  Padded"}"#] {
        let refused = call_on(&h, "FAKE-IPAD", "rename_simulator", arguments).await;
        assert!(
            matches!(&refused, Err(ToolFailure::Invalid(m)) if m.starts_with("rename_simulator: ")),
            "{arguments}: {refused:?}"
        );
    }
    let refused = call_on(
        &h,
        "FAKE-IPAD",
        "rename_simulator",
        r#"{"name":"Other","device":"EMU"}"#,
    )
    .await;
    assert!(
        matches!(&refused, Err(ToolFailure::Invalid(m)) if m.contains("cannot pass")),
        "{refused:?}"
    );
    // A real device's name is set on the device.
    let phone = call_on(&h, "FAKE-PHONE", "rename_simulator", r#"{"name":"Mine"}"#).await;
    assert!(
        matches!(&phone, Err(ToolFailure::Failed(m)) if m.contains("is a real device")),
        "{phone:?}"
    );
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn a_browser_deletes_a_simulator_and_an_emulator_without_asking_the_mac() {
    let h = with_an_emulator();
    let deleted = call_on(&h, "FAKE-IPAD", "delete_simulator", "")
        .await
        .unwrap();
    assert!(
        deleted
            .joined_text()
            .starts_with("Deleted the simulator \"Fake iPad\""),
        "{}",
        deleted.joined_text()
    );
    call_on(&h, "EMU", "delete_simulator", "{}").await.unwrap();
    assert_eq!(h.backend.deleted(), ["FAKE-IPAD", "EMU"]);
    assert!(h.approvals.asked_titles().is_empty());
    // The activity list says nobody was asked on the Mac.
    let summary = h.feed.finished().last().unwrap().summary.clone();
    assert!(
        summary.contains("confirmed in the paired browser"),
        "{summary}"
    );
    // A real device is refused by the tool, and nothing else may be passed.
    let phone = call_on(&h, "FAKE-PHONE", "delete_simulator", "{}").await;
    assert!(
        matches!(&phone, Err(ToolFailure::Failed(m)) if m.contains("is a real device")),
        "{phone:?}"
    );
    for arguments in [r#"{"device":"FAKE-IPHONE"}"#, r#"{"temporary":true}"#] {
        let refused = call_on(&h, "FAKE-IPHONE", "delete_simulator", arguments).await;
        assert!(
            matches!(&refused, Err(ToolFailure::Invalid(m)) if m.contains("cannot pass")),
            "{arguments}: {refused:?}"
        );
    }
    assert_eq!(h.backend.deleted(), ["FAKE-IPAD", "EMU"]);
}

#[tokio::test]
async fn a_browser_wipes_only_a_shut_down_emulator() {
    let h = with_an_emulator();
    let simulator = call_on(&h, "FAKE-IPAD", "wipe_emulator_data", "{}").await;
    assert!(
        matches!(&simulator, Err(ToolFailure::Failed(m)) if m.contains("is a simulator")),
        "{simulator:?}"
    );
    let phone = call_on(&h, "FAKE-PHONE", "wipe_emulator_data", "{}").await;
    assert!(
        matches!(&phone, Err(ToolFailure::Failed(m)) if m.contains("is a real device")),
        "{phone:?}"
    );
    let wiped = call_on(&h, "EMU", "wipe_emulator_data", "{}")
        .await
        .unwrap();
    assert!(
        wiped
            .joined_text()
            .starts_with("Wiped the Android emulator \"Test EMU\""),
        "{}",
        wiped.joined_text()
    );
    assert_eq!(h.backend.wiped(), ["EMU"]);
    // Running, it is refused before anything is erased.
    call_on(&h, "EMU", "boot_device", "{}").await.unwrap();
    let running = call_on(&h, "EMU", "wipe_emulator_data", "{}").await;
    assert!(
        matches!(&running, Err(ToolFailure::Failed(m)) if m.contains("shutdown_device")),
        "{running:?}"
    );
    let stretched = call_on(&h, "EMU", "wipe_emulator_data", r#"{"keep":"apps"}"#).await;
    assert!(
        matches!(&stretched, Err(ToolFailure::Invalid(m)) if m.contains("cannot pass")),
        "{stretched:?}"
    );
    assert_eq!(h.backend.wiped(), ["EMU"]);
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn an_agent_still_asks_before_deleting_after_a_browser_deleted() {
    let h = Harness::new(vec![Some(tether_core::host::ApprovalDecision::Deny)]);
    call_on(&h, "FAKE-IPAD", "delete_simulator", "{}")
        .await
        .unwrap();
    assert!(h.approvals.asked_titles().is_empty());
    let declined = h
        .call(
            "delete_simulator",
            serde_json::json!({"device": "FAKE-IPHONE"}),
        )
        .await;
    assert!(
        matches!(declined, Err(ToolFailure::Denied(_))),
        "{declined:?}"
    );
    assert_eq!(
        h.approvals.asked_titles(),
        ["Delete the simulator Fake iPhone?"]
    );
    assert_eq!(h.backend.deleted(), ["FAKE-IPAD"]);
}

#[tokio::test]
async fn a_simulator_a_browser_made_and_deleted_stops_counting_at_once() {
    let h = Harness::new(vec![]);
    let me = browser();
    let created = call_on_the_mac(
        &h,
        me.clone(),
        "create_simulator",
        r#"{"name":"Made Here","model":"iPhone 17"}"#,
    )
    .await
    .unwrap();
    let id = tether_core::tools::simulators::created_simulator_id(&created.joined_text())
        .unwrap()
        .to_owned();
    assert_eq!(h.host.remote_simulators.count(&me.id), 1);
    call_on(&h, &id, "delete_simulator", "{}").await.unwrap();
    assert_eq!(h.host.remote_simulators.count(&me.id), 0);
}

#[tokio::test]
async fn browser_log_json_keeps_the_exact_process_and_tag_without_broadening_access() {
    use tether_core::model::{LogEntry, LogLevel};
    let host = Harness::new(vec![]);
    let line = LogEntry {
        date_is_estimated: false,
        date: std::time::SystemTime::now(),
        level: LogLevel::Info,
        process: "Notes Demo".into(),
        process_id: Some(123),
        subsystem: None,
        category: Some("ProfileInstaller".into()),
        message: "installing\nprofile".into(),
    };
    host.phone().set_logs(vec![
        line.clone(),
        LogEntry {
            process: "Notes Demo Helper".into(),
            ..line
        },
    ]);
    let result = call(
        &host,
        "read_logs",
        r#"{"level":"info","format":"json","process":"Notes Demo"}"#,
    )
    .await
    .unwrap();
    let json: Value = serde_json::from_str(&result.joined_text()).unwrap();
    let entries = json["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["category"], "ProfileInstaller");
    assert_eq!(entries[0]["message"], "installing\nprofile");
    for args in [
        r#"{"format":"xml"}"#,
        r#"{"format":"json","device":"other"}"#,
    ] {
        assert!(call(&host, "read_logs", args).await.is_err());
    }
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
            "assert_ui",
            "set_slider",
            "scroll",
            "drag",
            "press_key",
            "type_text",
            "shutdown_device",
            "boot_device",
            "restart_device",
            "describe_simulator",
            "build_shared_cache",
            "erase_device",
            "edit_emulator",
            "clone_simulator",
            "erase_simulator",
            "simulate_biometric",
            "set_radio",
            "set_time_zone",
            "split_view",
            "clear_app_data",
            "list_notifications",
            "clear_notifications",
            "gesture",
            "fold_timeline",
            "duplicate_emulator",
            "rename_simulator",
            "delete_simulator",
            "wipe_emulator_data",
            "go_back",
            "hide_keyboard",
            "toggle_keyboard",
            "copy_selection",
            "press_button",
            "system_action",
            "rotate_crown",
            "list_apps",
            "launch_app",
            "terminate_app",
            "open_url",
            "uninstall_app",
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
            "incoming_call",
            "incoming_sms",
            "get_camera_feed",
            "set_camera_feed",
            "get_foreground_app",
            "get_user_defaults",
            "list_app_files",
            "read_app_file",
            "list_emulator_snapshots",
            "save_emulator_snapshot",
            "paste_text",
            "get_pasteboard",
            "list_reviews",
            "get_review",
            "save_review",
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

#[tokio::test]
async fn a_browser_creates_an_android_emulator_within_the_same_limit() {
    use tether_core::testing::FakeAndroid;
    use tether_core::tools::remote::MAX_REMOTE_SIMULATORS;
    let h = Harness::new(vec![]);
    h.backend.set_android(FakeAndroid::SystemImages);
    let me = browser();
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
    assert!(
        catalog["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|model| model["platform"] == "android"),
        "{catalog}"
    );

    let created = call_on_the_mac(
        &h,
        me.clone(),
        "create_simulator",
        r#"{"name":"TetherTest Browser Pixel","model":"pixel-9","os_version":"system-images/android-36/google_apis/arm64-v8a/"}"#,
    )
    .await
    .unwrap();
    assert!(
        created
            .joined_text()
            .contains("Android emulator \"TetherTest Browser Pixel\""),
        "{}",
        created.joined_text()
    );
    assert_eq!(h.host.remote_simulators.count(&me.id), 1);

    // A name no AVD ID can be made from is refused before the Mac is asked.
    let refused = call_on_the_mac(
        &h,
        me.clone(),
        "create_simulator",
        r#"{"name":"Ωμέγα","model":"pixel-9"}"#,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&refused, ToolFailure::Invalid(m) if m.contains("letter from A to Z")),
        "{refused:?}"
    );
    // One whose AVD ID is taken is refused by the host, and counts nothing.
    let taken = call_on_the_mac(
        &h,
        me.clone(),
        "create_simulator",
        r#"{"name":"TetherTest Browser, Pixel","model":"pixel-9"}"#,
    )
    .await;
    let taken = match taken {
        Ok(output) => output.joined_text(),
        Err(error) => error.to_string(),
    };
    assert!(taken.contains("already exists"), "{taken}");
    assert_eq!(h.host.remote_simulators.count(&me.id), 1);

    // Simulators and emulators count against one limit.
    for index in 1..MAX_REMOTE_SIMULATORS {
        let arguments = format!(r#"{{"name":"TetherTest-{index}","model":"iPhone 17"}}"#);
        call_on_the_mac(&h, me.clone(), "create_simulator", &arguments)
            .await
            .unwrap();
    }
    let error = call_on_the_mac(
        &h,
        me.clone(),
        "create_simulator",
        r#"{"name":"One More Pixel","model":"pixel-9"}"#,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&error, ToolFailure::Failed(m) if m.contains("simulators and emulators")),
        "{error:?}"
    );
}

// MARK: Network capture

mod network {
    use std::sync::Arc;
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;
    use tether_core::network::fake::FakeNetworkHost;
    use tether_core::network::*;
    use tether_core::tools::ToolOutput;
    use tether_core::tools::remote::NETWORK_CAPTURE_OFF;

    const NETWORK: [&str; 7] = [
        "network_status",
        "network_requests",
        "network_request",
        "network_start",
        "network_stop",
        "network_clear",
        "network_set_conditions",
    ];

    fn setup() -> (Harness, Arc<FakeNetworkHost>) {
        let network = Arc::new(FakeNetworkHost::default());
        let mut status = NetworkCaptureStatus::new("FAKE-IPHONE");
        status.routing = NetworkRouting::Automatic;
        network.set_status(status);
        let host = network.clone();
        let h = Harness::with(vec![], move |tool_host| tool_host.network = Some(host));
        (h, network)
    }

    async fn call_on(
        h: &Harness,
        capture: bool,
        device: &str,
        tool: &str,
        arguments: &str,
    ) -> Result<ToolOutput, ToolFailure> {
        RemoteTools::new(h.host.clone())
            .with_network_capture(capture)
            .call(
                browser(),
                device,
                tool,
                arguments,
                Duration::from_secs(10),
                CancellationToken::new(),
            )
            .await
    }

    fn names(h: &Harness, capture: bool) -> Vec<&'static str> {
        RemoteTools::new(h.host.clone())
            .with_network_capture(capture)
            .tools()
            .iter()
            .map(|tool| tool.name())
            .filter(|name| name.starts_with("network_"))
            .collect()
    }

    fn at(millis: u64) -> std::time::SystemTime {
        UNIX_EPOCH + Duration::from_millis(1_700_000_000_000 + millis)
    }

    fn request(id: u64, url: &str, status: u16, started: u64, finished: u64) -> NetworkRequest {
        let host = url.split('/').nth(2).unwrap_or_default();
        let mut request = NetworkRequest::new(id, "FAKE-IPHONE", "GET", url, host, at(started));
        request.status = Some(status);
        request.state = NetworkState::Completed;
        request.responded_at = Some(at(started + 10));
        request.finished_at = Some(at(finished));
        request.response_headers = vec![NetworkHeader::new("Content-Type", "application/json")];
        request.response_body_size = 13;
        request
    }

    #[test]
    fn network_tools_are_offered_only_with_the_second_consent() {
        let (h, _) = setup();
        assert!(names(&h, false).is_empty());
        assert_eq!(names(&h, true), NETWORK);
        // A host without network capture offers none, allowed or not.
        let plain = Harness::new(vec![]);
        assert!(names(&plain, true).is_empty());
    }

    #[tokio::test]
    async fn without_the_second_consent_network_calls_are_refused_before_they_run() {
        let (h, network) = setup();
        for tool in NETWORK {
            match call_on(&h, false, "FAKE-IPHONE", tool, "{}").await {
                Err(ToolFailure::Invalid(message)) => assert_eq!(message, NETWORK_CAPTURE_OFF),
                other => panic!("{tool}: {other:?}"),
            }
        }
        assert!(network.calls().is_empty());
    }

    #[tokio::test]
    async fn browser_network_calls_require_the_same_id_as_cleanup() {
        let (h, network) = setup();
        for target in ["fake-iphone", " FAKE-IPHONE ", "Fake iPhone"] {
            for name in ["network_start", "network_stop", "network_status"] {
                let result = call_on(&h, true, target, name, "{}").await;
                assert!(result.is_err(), "{name} unexpectedly accepted {target}");
            }
        }
        assert!(network.calls().is_empty());
        call_on(&h, true, "FAKE-IPHONE", "network_start", "{}")
            .await
            .unwrap();
        assert!(!network.calls().is_empty());
    }

    #[tokio::test]
    async fn browser_cleanup_distinguishes_refusals_from_dispatched_changes() {
        let (h, _) = setup();
        let tools = RemoteTools::new(h.host.clone()).with_network_capture(true);
        for target in ["missing", "fake-iphone", "Fake iPhone", "FAKE-IPHONE"] {
            for name in ["network_start", "network_stop"] {
                let work = std::sync::Arc::new(tether_core::tools::remote::RemoteWork::default());
                let result = tools
                    .call_tracking(
                        browser(),
                        target,
                        name,
                        "{}",
                        Duration::from_secs(10),
                        CancellationToken::new(),
                        work.clone(),
                    )
                    .await;
                assert_eq!(
                    work.dispatched(),
                    target == "FAKE-IPHONE",
                    "{name} {target}"
                );
                assert_eq!(result.is_ok(), target == "FAKE-IPHONE", "{result:?}");
            }
        }
    }

    #[tokio::test]
    async fn only_the_host_gets_the_identity_of_the_capture_this_call_saw() {
        let (h, _) = setup();
        let tools = RemoteTools::new(h.host.clone()).with_network_capture(true);
        let run = async |name: &str, arguments: &str| {
            tools
                .call_with_capture_id(
                    browser(),
                    "FAKE-IPHONE",
                    name,
                    arguments,
                    Duration::from_secs(10),
                    CancellationToken::new(),
                )
                .await
                .unwrap()
        };
        let json = r#"{"format":"json"}"#;
        assert_eq!(run("network_status", json).await.1, None);
        let (started, first) = run("network_start", "{}").await;
        let first = first.expect("capture just started");
        assert!(!started.joined_text().contains("capture_id"));
        // The browser saw capture off. The person at the Mac got to the proxy first.
        // The idempotent browser start must not give the browser a cleanup claim.
        assert_eq!(
            run("network_start", "{}").await.1,
            None,
            "the browser took ownership of an existing Mac capture"
        );
        assert_eq!(run("network_status", json).await.1, Some(first));
        let (status, current) = run("network_status", json).await;
        assert_eq!(current, Some(first));
        let status: Value = serde_json::from_str(&status.joined_text()).unwrap();
        assert_eq!(status["capturing"], true);
        assert!(status.get("capture_id").is_none());
        assert!(status.get("captureID").is_none());
        assert!(status.get("captureId").is_none());
        assert_eq!(run("network_requests", json).await.1, None);
        assert_eq!(run("network_stop", "{}").await.1, None);
        assert_eq!(run("network_status", json).await.1, None);
        let second = run("network_start", "{}").await.1.unwrap();
        assert_ne!(first, second);
        assert_eq!(run("network_status", "{}").await.1, Some(second));
    }

    #[tokio::test]
    async fn a_browser_starts_and_stops_capture_on_a_simulator_without_asking() {
        let (h, network) = setup();
        let started = call_on(&h, true, "FAKE-IPHONE", "network_start", "{}")
            .await
            .unwrap();
        assert!(started.joined_text().starts_with("Started network capture"));
        let status: Value = serde_json::from_str(
            &call_on(
                &h,
                true,
                "FAKE-IPHONE",
                "network_status",
                r#"{"format":"json"}"#,
            )
            .await
            .unwrap()
            .joined_text(),
        )
        .unwrap();
        assert_eq!(status["capturing"], true);
        assert_eq!(status["routing"], "automatic");
        assert_eq!(status["presets"][2]["id"], "3g");
        call_on(&h, true, "FAKE-IPHONE", "network_stop", "{}")
            .await
            .unwrap();
        assert!(h.approvals.asked_titles().is_empty());
        let calls = network.calls();
        assert!(calls.contains(&"start FAKE-IPHONE".to_owned()), "{calls:?}");
        assert!(calls.contains(&"stop FAKE-IPHONE".to_owned()), "{calls:?}");
        let activity = h.feed.finished();
        let start = activity.iter().find(|a| a.tool == "network_start").unwrap();
        assert_eq!(start.client.name, "Test Browser");
        assert_eq!(start.outcome, ActivityOutcome::Succeeded);
    }

    #[tokio::test]
    async fn a_browser_cannot_start_capture_on_a_real_device() {
        let (h, network) = setup();
        match call_on(&h, true, "FAKE-PHONE", "network_start", "{}").await {
            Err(ToolFailure::Invalid(message)) => {
                assert!(
                    message.contains("only on a simulator or an emulator"),
                    "{message}"
                )
            }
            other => panic!("{other:?}"),
        }
        assert!(!network.calls().iter().any(|c| c.starts_with("start")));
        assert!(h.approvals.asked_titles().is_empty());
        // Reading a capture the person started on the Mac is allowed.
        call_on(&h, true, "FAKE-PHONE", "network_status", "{}")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn exporting_a_har_file_stays_refused() {
        let (h, network) = setup();
        match call_on(&h, true, "FAKE-IPHONE", "network_export_har", "{}").await {
            Err(ToolFailure::Invalid(message)) => {
                assert!(message.contains("not one of the tools"), "{message}")
            }
            other => panic!("{other:?}"),
        }
        assert!(network.exports().is_empty());
    }

    #[tokio::test]
    async fn the_list_follows_changes_by_time_and_pages_back_by_id() {
        let (h, network) = setup();
        network.add_request(request(1, "https://api.example.com/a", 200, 0, 50));
        network.add_request(request(2, "https://api.example.com/b", 404, 1_000, 1_050));
        let mut slow = request(3, "https://api.example.com/slow", 200, 2_000, 9_000);
        slow.finished_at = None;
        slow.state = NetworkState::Receiving;
        network.add_request(slow);

        let list = |arguments: &'static str| {
            let h = &h;
            async move {
                serde_json::from_str::<Value>(
                    &call_on(h, true, "FAKE-IPHONE", "network_requests", arguments)
                        .await
                        .unwrap()
                        .joined_text(),
                )
                .unwrap()
            }
        };
        let all = list(r#"{"format":"json"}"#).await;
        assert_eq!(all["recorded"], 3);
        assert_eq!(all["matching"], 3);
        assert_eq!(all["oldestId"], 1);
        assert!(all["now"].as_str().unwrap().ends_with('Z'));
        let first = &all["requests"][0];
        assert_eq!(first["id"], 1);
        assert_eq!(first["path"], "/a");
        assert_eq!(first["mediaType"], "application/json");
        assert_eq!(first["durationMs"], 50);
        assert_eq!(first["timeToResponseMs"], 10);
        assert_eq!(all["requests"][2]["state"], "receiving");
        assert_eq!(all["requests"][2]["durationMs"], Value::Null);

        // Changed after 1.5 s: only the request that started after it.
        let changed = list(r#"{"format":"json","changed_after":"2023-11-14T22:13:21.500Z"}"#).await;
        let ids: Vec<u64> = changed["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_u64().unwrap())
            .collect();
        assert_eq!(ids, [3]);
        assert_eq!(changed["matching"], 1);

        let older = list(r#"{"format":"json","before_id":3,"limit":1}"#).await;
        assert_eq!(older["matching"], 2);
        assert_eq!(older["requests"][0]["id"], 2);

        assert!(matches!(
            call_on(&h, true, "FAKE-IPHONE", "network_requests", r#"{"changed_after":"yesterday"}"#).await,
            Err(ToolFailure::Invalid(message)) if message.contains("RFC 3339")
        ));
    }

    async fn call_since(
        h: &Harness,
        since: u64,
        tool: &str,
        arguments: &str,
    ) -> Result<ToolOutput, ToolFailure> {
        RemoteTools::new(h.host.clone())
            .with_network_capture(true)
            .with_session_since(Some(at(since)))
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
    async fn a_caller_with_a_session_reads_only_what_was_recorded_since_it_began() {
        let (h, network) = setup();
        network.add_request(request(1, "https://api.example.com/before", 200, 0, 50));
        network.add_request(request(
            2,
            "https://api.example.com/after",
            200,
            2_000,
            2_050,
        ));

        let text = |output: Result<ToolOutput, ToolFailure>| output.unwrap().joined_text();
        let list: Value = serde_json::from_str(&text(
            call_since(&h, 1_500, "network_requests", r#"{"format":"json"}"#).await,
        ))
        .unwrap();
        assert_eq!(list["recorded"], 1);
        assert_eq!(list["requests"].as_array().unwrap().len(), 1);
        assert_eq!(list["requests"][0]["id"], 2);
        let plain = text(call_since(&h, 1_500, "network_requests", "{}").await);
        assert!(plain.contains("/after"), "{plain}");
        assert!(!plain.contains("/before"), "{plain}");

        let status: Value = serde_json::from_str(&text(
            call_since(&h, 1_500, "network_status", r#"{"format":"json"}"#).await,
        ))
        .unwrap();
        assert_eq!(status["recorded"], 1, "{status}");

        match call_since(
            &h,
            1_500,
            "network_request",
            r#"{"id":1,"body":"response"}"#,
        )
        .await
        {
            Err(ToolFailure::Failed(message)) => {
                assert!(message.contains("no request #1"), "{message}")
            }
            other => panic!("{other:?}"),
        }
        let detail = text(call_since(&h, 1_500, "network_request", r#"{"id":2}"#).await);
        assert!(detail.contains("/after"), "{detail}");

        // Without a session, as for an agent or the person at the Mac, everything shows.
        let all: Value = serde_json::from_str(&text(
            call_on(
                &h,
                true,
                "FAKE-IPHONE",
                "network_requests",
                r#"{"format":"json"}"#,
            )
            .await,
        ))
        .unwrap();
        assert_eq!(all["recorded"], 2);
    }

    #[tokio::test]
    async fn clearing_does_not_say_how_much_a_caller_with_a_session_could_not_see() {
        let (h, network) = setup();
        network.add_request(request(1, "https://api.example.com/before", 200, 0, 50));
        let cleared = call_since(&h, 1_500, "network_clear", "{}")
            .await
            .unwrap()
            .joined_text();
        assert!(
            cleared.starts_with("Cleared everything recorded on"),
            "{cleared}"
        );
        assert!(network.calls().contains(&"clear FAKE-IPHONE".to_owned()));
    }

    #[tokio::test]
    async fn a_request_comes_with_headers_bodies_curl_and_an_image() {
        let (h, network) = setup();
        let mut json = request(1, "https://api.example.com/items?page=2", 200, 0, 40);
        json.method = "POST".into();
        json.request_headers = vec![NetworkHeader::new("Authorization", "Bearer abc")];
        network.add_request(json);
        network.set_body(
            1,
            NetworkBodyPart::Request,
            NetworkBody::new(r#"{"q":1}"#, Some("application/json")),
        );
        network.set_body(
            1,
            NetworkBodyPart::Response,
            NetworkBody::new(r#"{"items":[1,2,3]}"#.repeat(10), Some("application/json")),
        );
        let mut image = request(2, "https://cdn.example.com/logo.png", 200, 0, 40);
        image.response_headers = vec![NetworkHeader::new("Content-Type", "image/png")];
        network.add_request(image);
        let png = vec![0x89, b'P', b'N', b'G', 0, 1, 2, 3];
        network.set_body(
            2,
            NetworkBodyPart::Response,
            NetworkBody::new(png.clone(), Some("image/png")),
        );

        let output = call_on(
            &h,
            true,
            "FAKE-IPHONE",
            "network_request",
            r#"{"id":1,"format":"json","curl":true,"max_body_bytes":20}"#,
        )
        .await
        .unwrap();
        let detail: Value = serde_json::from_str(&output.joined_text()).unwrap();
        assert_eq!(detail["url"], "https://api.example.com/items?page=2");
        assert_eq!(detail["requestHeaders"][0]["name"], "Authorization");
        assert_eq!(detail["responseHeaders"][0]["value"], "application/json");
        assert_eq!(detail["requestBody"]["kind"], "text");
        assert_eq!(detail["requestBody"]["text"], r#"{"q":1}"#);
        assert_eq!(detail["responseBody"]["size"], 170);
        assert_eq!(detail["responseBody"]["shownBytes"], 20);
        assert_eq!(detail["responseBody"]["cut"], true);
        assert!(detail["curl"].as_str().unwrap().starts_with("curl"));

        let output = call_on(
            &h,
            true,
            "FAKE-IPHONE",
            "network_request",
            r##"{"id":"#2","format":"json","body":"response"}"##,
        )
        .await
        .unwrap();
        let detail: Value = serde_json::from_str(&output.joined_text()).unwrap();
        assert_eq!(detail["responseBody"]["kind"], "image");
        assert_eq!(detail["responseBodyImage"], 0);
        assert_eq!(detail["requestBody"], Value::Null);
        assert!(output.content.iter().any(|c| matches!(
            c,
            tether_core::tools::Content::Image { data, mime_type: "image/png" } if *data == png
        )));
    }

    #[tokio::test]
    async fn conditions_take_a_preset_or_custom_values() {
        let (h, network) = setup();
        call_on(&h, true, "FAKE-IPHONE", "network_start", "{}")
            .await
            .unwrap();
        call_on(
            &h,
            true,
            "FAKE-IPHONE",
            "network_set_conditions",
            r#"{"preset":"3g"}"#,
        )
        .await
        .unwrap();
        call_on(
            &h,
            true,
            "FAKE-IPHONE",
            "network_set_conditions",
            r#"{"latency_ms":300,"failure_percent":5,"hosts":["api.example.com"]}"#,
        )
        .await
        .unwrap();
        call_on(
            &h,
            true,
            "FAKE-IPHONE",
            "network_set_conditions",
            r#"{"preset":"off"}"#,
        )
        .await
        .unwrap();
        let conditions: Vec<String> = network
            .calls()
            .into_iter()
            .filter(|c| c.starts_with("conditions"))
            .collect();
        assert_eq!(conditions.len(), 3, "{conditions:?}");
        assert!(conditions[0].ends_with("3G"), "{conditions:?}");
        assert!(conditions[2].ends_with("off"), "{conditions:?}");
    }
}

/// The sample devices and a running Android emulator, "EMU", with no snapshots yet.
fn with_running_emulator(h: &Harness) {
    use tether_core::model::*;
    let mut devices = tether_core::testing::sample_devices("fake");
    devices.push(DeviceDescriptor {
        id: "EMU".into(),
        name: "Test Pixel".into(),
        kind: DeviceKind::Emulator,
        platform: DevicePlatform::Android,
        os_version: "15".into(),
        model_name: "Pixel 9".into(),
        model_identifier: None,
        state: DeviceState::Booted,
        backend_id: "fake".into(),
        unavailability_reason: None,
        simulator: Default::default(),
    });
    h.backend.set_devices(devices);
    h.backend
        .fake_session("EMU")
        .unwrap()
        .set_snapshots(Some(Vec::new()));
}

async fn call_on_emulator(
    h: &Harness,
    client: AgentClient,
    tool: &str,
    arguments: &str,
) -> Result<tether_core::tools::ToolOutput, ToolFailure> {
    RemoteTools::new(h.host.clone())
        .call(
            client,
            "EMU",
            tool,
            arguments,
            Duration::from_secs(10),
            CancellationToken::new(),
        )
        .await
}

#[tokio::test]
async fn a_browser_lists_and_saves_snapshots_within_a_limit_and_never_loads_or_deletes() {
    use tether_core::tools::remote::MAX_REMOTE_SNAPSHOTS;
    let h = Harness::new(vec![]);
    with_running_emulator(&h);
    let me = browser();
    for index in 0..MAX_REMOTE_SNAPSHOTS {
        let saved = call_on_emulator(
            &h,
            me.clone(),
            "save_emulator_snapshot",
            &format!(r#"{{"name":"Step {index}"}}"#),
        )
        .await
        .unwrap();
        assert!(
            saved.joined_text().contains(&format!("(id Step_{index}")),
            "{}",
            saved.joined_text()
        );
    }
    assert_eq!(h.host.remote_snapshots.count(&me.id), MAX_REMOTE_SNAPSHOTS);
    let listed: Value = serde_json::from_str(
        &call_on_emulator(
            &h,
            me.clone(),
            "list_emulator_snapshots",
            r#"{"format":"json"}"#,
        )
        .await
        .unwrap()
        .joined_text(),
    )
    .unwrap();
    assert_eq!(
        listed["snapshots"].as_array().unwrap().len(),
        MAX_REMOTE_SNAPSHOTS
    );

    let error = call_on_emulator(
        &h,
        me.clone(),
        "save_emulator_snapshot",
        r#"{"name":"More"}"#,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&error, ToolFailure::Failed(m) if m.contains("the most it may")),
        "{error:?}"
    );
    // One deleted on the Mac makes room.
    let session = h.backend.fake_session("EMU").unwrap();
    let mut kept = session.snapshots().unwrap();
    kept.retain(|s| s.name != "Step 0");
    session.set_snapshots(Some(kept));
    call_on_emulator(
        &h,
        me.clone(),
        "save_emulator_snapshot",
        r#"{"name":"More"}"#,
    )
    .await
    .unwrap();
    // A taken name is refused, not replaced, and counts nothing.
    let other = AgentClient::new("Other Browser");
    let taken = call_on_emulator(
        &h,
        other.clone(),
        "save_emulator_snapshot",
        r#"{"name":"more"}"#,
    )
    .await;
    assert!(
        matches!(&taken, Err(ToolFailure::Failed(m)) if m.contains("already has a snapshot")),
        "{taken:?}"
    );
    assert_eq!(h.host.remote_snapshots.count(&other.id), 0);

    // Loading and deleting are not the browser's, whatever it sends.
    for tool in ["load_emulator_snapshot", "delete_emulator_snapshot"] {
        let refused = call_on_emulator(&h, me.clone(), tool, r#"{"name":"More"}"#)
            .await
            .unwrap_err();
        assert!(
            matches!(&refused, ToolFailure::Invalid(m) if m.contains("not one of the tools a browser may call")),
            "{refused:?}"
        );
    }
    let batch = call_on_emulator(
        &h,
        me.clone(),
        "batch",
        r#"{"steps":[{"tool":"load_emulator_snapshot","arguments":{"name":"More"}}]}"#,
    )
    .await
    .unwrap_err();
    assert!(matches!(&batch, ToolFailure::Invalid(_)), "{batch:?}");
    assert!(!session.events().iter().any(|e| matches!(
        e,
        FakeEvent::SnapshotLoaded(_) | FakeEvent::SnapshotDeleted(_)
    )));
    assert!(h.approvals.asked.lock().unwrap().is_empty());
}

// MARK: Tether's own settings

/// A host with an app host offering every setting, and an approval script.
fn with_settings(
    script: Vec<Option<tether_core::host::ApprovalDecision>>,
) -> (
    Harness,
    std::sync::Arc<tether_core::app_host::fake::FakeAppHost>,
) {
    let app = std::sync::Arc::new(tether_core::app_host::fake::FakeAppHost::default());
    let host = app.clone();
    let h = Harness::with(script, move |t| t.app = Some(host));
    (h, app)
}

#[tokio::test]
async fn a_browser_reads_tether_settings_with_no_device() {
    let (h, _) = with_settings(vec![]);
    let offered: Vec<&str> = RemoteTools::new(h.host.clone())
        .tools()
        .iter()
        .map(|spec| spec.name())
        .collect();
    assert!(offered.contains(&"get_tether_settings"), "{offered:?}");
    assert!(offered.contains(&"set_tether_setting"), "{offered:?}");
    assert!(!offered.contains(&"export_diagnostics"), "{offered:?}");

    let output = call_on_the_mac(&h, browser(), "get_tether_settings", "")
        .await
        .unwrap();
    let json: Value = serde_json::from_str(&output.joined_text()).unwrap();
    let format = json["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "recording_format")
        .unwrap();
    assert_eq!(format["pane"], "Capture");
    assert_eq!(format["choices"], serde_json::json!(["mp4", "mov"]));
    // Named with a device, it is refused like any tool that acts on the Mac.
    assert!(matches!(
        call(&h, "get_tether_settings", "{}").await,
        Err(ToolFailure::Invalid(m)) if m.contains("must name no device")
    ));
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn a_browser_changes_a_setting_without_being_asked_and_it_shows_under_its_name() {
    // Every question would be denied: a browser's change must not ask at all.
    let (h, app) = with_settings(vec![Some(tether_core::host::ApprovalDecision::Deny)]);
    let output = call_on_the_mac(
        &h,
        browser(),
        "set_tether_setting",
        r#"{"key":"recording_format","value":"mov"}"#,
    )
    .await
    .unwrap();
    assert!(
        output
            .joined_text()
            .starts_with("Changed Recording Format from mp4 to mov."),
        "{}",
        output.joined_text()
    );
    assert!(h.approvals.asked_titles().is_empty());
    assert_eq!(
        app.changes(),
        [("recording_format".to_owned(), "mov".to_owned())]
    );
    let last = h.feed.finished().last().cloned().unwrap();
    assert_eq!(last.tool, "set_tether_setting");
    assert_eq!(last.client.name, "Test Browser");
    assert_eq!(last.device_id, None);
    assert_eq!(last.outcome, ActivityOutcome::Succeeded);
}

#[tokio::test]
async fn a_browser_cannot_set_a_protected_or_unknown_setting_or_pass_more() {
    let (h, app) = with_settings(vec![Some(tether_core::host::ApprovalDecision::AllowOnce)]);
    for key in [
        "ask_before_risky_actions",
        "always_allowed_actions",
        "automation_mode",
        "remote_control",
        "paired_devices",
        "mcp_server",
        "Allow Remote Control",
    ] {
        let arguments = serde_json::json!({"key": key, "value": false}).to_string();
        let result = call_on_the_mac(&h, browser(), "set_tether_setting", &arguments).await;
        assert!(
            matches!(&result, Err(ToolFailure::Failed(m)) if m.contains("not a setting an agent may change")),
            "{key}: {result:?}"
        );
    }
    let unknown = call_on_the_mac(
        &h,
        browser(),
        "set_tether_setting",
        r#"{"key":"volume","value":1}"#,
    )
    .await;
    assert!(
        matches!(&unknown, Err(ToolFailure::Failed(m)) if m.contains("no setting called")),
        "{unknown:?}"
    );
    for arguments in [
        r#"{"key":"appearance","value":"dark","device":"FAKE-IPHONE"}"#,
        r#"{"key":"appearance","value":"dark","force":true}"#,
    ] {
        let extra = call_on_the_mac(&h, browser(), "set_tether_setting", arguments).await;
        assert!(
            matches!(&extra, Err(ToolFailure::Invalid(m)) if m.contains("a browser cannot pass")),
            "{arguments}: {extra:?}"
        );
    }
    let extra = call_on_the_mac(&h, browser(), "get_tether_settings", r#"{"key":"x"}"#).await;
    assert!(matches!(extra, Err(ToolFailure::Invalid(_))), "{extra:?}");
    // A bad value is the tool's own refusal.
    assert!(matches!(
        call_on_the_mac(
            &h,
            browser(),
            "set_tether_setting",
            r#"{"key":"appearance","value":"sepia"}"#
        )
        .await,
        Err(ToolFailure::Invalid(_))
    ));
    assert!(app.changes().is_empty());
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn a_browser_cannot_set_what_the_host_does_not_offer() {
    let app = std::sync::Arc::new(tether_core::app_host::fake::FakeAppHost::offering(&[
        "slim_simulators",
        "recording_format",
    ]));
    let host = app.clone();
    let h = Harness::with(vec![], move |t| t.app = Some(host));
    let refused = call_on_the_mac(
        &h,
        browser(),
        "set_tether_setting",
        r#"{"key":"show_touches","value":false}"#,
    )
    .await;
    assert!(
        matches!(&refused, Err(ToolFailure::Failed(m)) if m.starts_with("This Tether does not have the Show Touches setting")),
        "{refused:?}"
    );
    assert!(app.changes().is_empty());
}

#[tokio::test]
async fn an_agent_still_asks_after_a_browser_changed_a_setting() {
    let (h, app) = with_settings(vec![Some(tether_core::host::ApprovalDecision::Deny)]);
    call_on_the_mac(
        &h,
        browser(),
        "set_tether_setting",
        r#"{"key":"show_touches","value":false}"#,
    )
    .await
    .unwrap();
    assert!(h.approvals.asked_titles().is_empty());
    // The agent's own session is asked, and its answer (no) holds.
    let declined = h
        .call(
            "set_tether_setting",
            serde_json::json!({"key": "appearance", "value": "dark"}),
        )
        .await;
    assert!(
        matches!(declined, Err(ToolFailure::Denied(_))),
        "{declined:?}"
    );
    assert_eq!(
        h.approvals.asked_titles(),
        ["Change Tether's Appearance setting?"]
    );
    assert_eq!(
        app.changes(),
        [("show_touches".to_owned(), "false".to_owned())]
    );
}

#[tokio::test]
async fn without_an_app_host_a_browser_is_told_the_settings_are_not_here() {
    let h = Harness::new(vec![]);
    let offered: Vec<&str> = RemoteTools::new(h.host.clone())
        .tools()
        .iter()
        .map(|spec| spec.name())
        .collect();
    assert!(!offered.contains(&"get_tether_settings"), "{offered:?}");
    let result = call_on_the_mac(&h, browser(), "get_tether_settings", "").await;
    assert!(
        matches!(&result, Err(ToolFailure::Invalid(m)) if m.contains("not available")),
        "{result:?}"
    );
}

/// A file a browser uploaded, kept under its own name as the host keeps it.
fn uploaded(name: &str) -> String {
    let path = tether_scratch::folder("upload").join(name);
    std::fs::write(&path, b"PK\x03\x04").unwrap();
    path.to_string_lossy().into_owned()
}

async fn install(
    h: &Harness,
    path: &str,
    cancel: CancellationToken,
) -> Result<tether_core::tools::ToolOutput, ToolFailure> {
    RemoteTools::new(h.host.clone())
        .install_uploaded_app(
            browser(),
            "FAKE-IPHONE",
            path,
            Duration::from_secs(10),
            cancel,
        )
        .await
}

#[tokio::test]
async fn fleet_builds_require_a_virtual_device_lease_and_install_approval() {
    let host = Harness::new(vec![
        Some(ApprovalDecision::Deny),
        Some(ApprovalDecision::AllowOnce),
    ]);
    let lease = std::sync::Arc::new(tether_core::device_holds::fake::FakeDeviceHolds::default());
    let tools = RemoteTools::new(host.host.clone());
    let install = async |device: &str, path: &str| {
        tools
            .install_fleet_build(
                AgentClient::new("Fleet agent"),
                device,
                lease.clone(),
                None,
                path,
                CancellationToken::new(),
            )
            .await
            .0
    };
    let path = uploaded("build-21.ipa");
    let device = "FAKE-IPHONE";
    assert!(install("Fake iPhone", &path).await.is_err());
    assert!(install(device, &uploaded("build-22.apk")).await.is_err());
    assert!(host.approvals.asked_titles().is_empty());
    assert!(matches!(
        install(device, &path).await,
        Err(ToolFailure::Denied(_))
    ));
    assert!(host.phone().events().is_empty());
    install(device, &path).await.unwrap();
    lease.hold_for_person(device);
    assert!(install(device, &path).await.is_err());
    assert_eq!(
        host.approvals.asked_titles(),
        vec!["Install build-21.ipa on Fake iPhone?"; 2]
    );
    assert_eq!(
        host.approvals.asked.lock().unwrap()[0].detail.as_deref(),
        Some("Fleet agent wants to install build-21.ipa from the fleet build library.")
    );
    assert_eq!(host.phone().events(), vec![FakeEvent::Install(path.into())]);
}

use tether_core::tools::lease_operation::DeviceEnd;

/// A person who allows everything, but takes this long to answer.
struct AnswersAfter(Duration);

#[async_trait::async_trait]
impl tether_core::host::ApprovalProvider for AnswersAfter {
    async fn decide(&self, _: tether_core::host::ApprovalRequest) -> ApprovalDecision {
        tokio::time::sleep(self.0).await;
        ApprovalDecision::AllowOnce
    }
}

#[tokio::test(start_paused = true)]
async fn a_fleet_install_has_its_own_time_after_the_question() {
    use tether_core::tools::remote::FLEET_INSTALL_LIMIT;
    let seconds = Duration::from_secs;
    let day = seconds(24 * 60 * 60);
    // The answer comes after, the device takes, how it ends, and the most it may take.
    let cases = [
        // The time the person thinks is not taken from the device.
        (
            seconds(100),
            seconds(60),
            Ok(DeviceEnd::Known),
            seconds(160),
        ),
        // An install that meets its limit is stopped, and may still go on.
        (seconds(0), day, Err(DeviceEnd::Stopped), seconds(125)),
        (
            seconds(100),
            day,
            Err(DeviceEnd::Stopped),
            FLEET_INSTALL_LIMIT,
        ),
        // Nobody answered, so nothing reached the device.
        (day, seconds(1), Err(DeviceEnd::Known), seconds(110)),
    ];
    for (answers, takes, expected, most) in cases {
        let host = Harness::with(vec![], move |tools| {
            tools.approvals = std::sync::Arc::new(AnswersAfter(answers));
        });
        host.phone().set_install_time(takes);
        let lease =
            std::sync::Arc::new(tether_core::device_holds::fake::FakeDeviceHolds::default());
        let started = tokio::time::Instant::now();
        let (result, end) = RemoteTools::new(host.host.clone())
            .install_fleet_build(
                AgentClient::new("Fleet agent"),
                "FAKE-IPHONE",
                lease,
                None,
                &uploaded("build-24.ipa"),
                CancellationToken::new(),
            )
            .await;
        let what = format!("answered after {answers:?}, installs in {takes:?}: {result:?}");
        assert_eq!(result.map(|_| end).map_err(|_| end), expected, "{what}");
        assert!(started.elapsed() <= most + seconds(1), "{what}");
        assert_eq!(
            host.phone().events().len(),
            usize::from(expected.is_ok()),
            "{what}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn an_install_for_a_hold_is_waited_for_until_the_device_is_done() {
    // Often enough to meet the cancel in either order wherever the call still looks for it.
    const CANCELLED: usize = 16;
    let host = Harness::new(vec![Some(ApprovalDecision::AllowOnce); 1 + CANCELLED]);
    let lease = std::sync::Arc::new(tether_core::device_holds::fake::FakeDeviceHolds::default());
    let tools = RemoteTools::new(host.host.clone());
    let path = uploaded("build-23.ipa");
    let install = |cancel: CancellationToken| {
        tools.install_lease_build(
            AgentClient::new("Fleet agent"),
            "FAKE-IPHONE",
            lease.clone(),
            &path,
            cancel,
        )
    };
    // Longer than an install from the build library may take.
    host.phone().set_install_time(Duration::from_secs(150));
    let (result, end) = install(CancellationToken::new()).await;
    result.unwrap();
    assert_eq!(end, DeviceEnd::Known);
    assert_eq!(host.phone().events().len(), 1);
    // A cancel does not report the install as over while the device still works on it.
    for _ in 0..CANCELLED {
        let cancel = CancellationToken::new();
        let cancelling = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(10)).await;
            cancelling.cancel();
        });
        let started = tokio::time::Instant::now();
        let (result, end) = install(cancel.clone()).await;
        assert_eq!(end, DeviceEnd::Known, "{result:?}");
        assert!(started.elapsed() >= Duration::from_secs(150));
        assert!(cancel.is_cancelled());
    }
    assert_eq!(host.phone().events().len(), 1 + CANCELLED);
}

#[tokio::test]
async fn an_uploaded_app_is_installed_only_after_the_person_at_the_host_allows_it() {
    let h = Harness::new(vec![
        Some(ApprovalDecision::Deny),
        Some(ApprovalDecision::AllowOnce),
    ]);
    let path = uploaded("Sample.ipa");
    assert_eq!(
        install(&h, &path, CancellationToken::new()).await,
        Err(ToolFailure::Denied(
            "The install was declined on the host Mac.".into()
        ))
    );
    assert!(h.phone().events().is_empty());

    let answer = install(&h, &path, CancellationToken::new()).await.unwrap();
    assert_eq!(answer.joined_text(), "Installed Sample.ipa on Fake iPhone.");
    assert_eq!(h.phone().events(), vec![FakeEvent::Install(path.into())]);
    assert_eq!(
        h.approvals.asked_titles(),
        vec!["Install Sample.ipa on Fake iPhone?"; 2]
    );
    // The question names the file and says it came from the browser, not where the host keeps it.
    let details: Vec<Option<String>> = h
        .approvals
        .asked
        .lock()
        .unwrap()
        .iter()
        .map(|request| request.detail.clone())
        .collect();
    assert_eq!(
        details,
        vec![
            Some(
                "Test Browser wants to install Sample.ipa, a file it sent from the browser.".into()
            );
            2
        ]
    );
    let listed: Vec<(String, ActivityOutcome)> = h
        .feed
        .finished()
        .into_iter()
        .map(|activity| (activity.summary, activity.outcome))
        .collect();
    assert_eq!(
        listed,
        [
            ("Install Sample.ipa".into(), ActivityOutcome::Denied),
            ("Install Sample.ipa".into(), ActivityOutcome::Succeeded),
        ]
    );
}

#[tokio::test]
async fn a_failed_upload_is_reported_without_the_folder_the_host_kept_it_in() {
    let h = Harness::new(vec![]);
    let path = uploaded("Sample.ipa");
    std::fs::remove_file(&path).unwrap();
    let message = "There is no file or folder at Sample.ipa.";
    assert_eq!(
        install(&h, &path, CancellationToken::new()).await,
        Err(ToolFailure::Failed(message.into()))
    );
    assert_eq!(
        h.feed.finished().last().unwrap().outcome,
        ActivityOutcome::Failed(message.into())
    );
}

#[tokio::test]
async fn cancelling_an_upload_withdraws_the_question() {
    let h = Harness::new(vec![None]);
    let path = uploaded("Sample.ipa");
    let cancel = CancellationToken::new();
    let (answer, ()) = tokio::join!(install(&h, &path, cancel.clone()), async {
        eventually(|| !h.approvals.asked_titles().is_empty()).await;
        cancel.cancel();
    });
    assert_eq!(answer, Err(ToolFailure::Cancelled));
    assert_eq!(h.approvals.withdrawn.load(Ordering::SeqCst), 1);
    assert!(h.phone().events().is_empty());
}

#[tokio::test]
async fn an_upload_nobody_can_be_asked_about_is_not_installed() {
    let h = Harness::new(vec![Some(ApprovalDecision::NobodyToAsk)]);
    let message = install(&h, &uploaded("Sample.ipa"), CancellationToken::new())
        .await
        .unwrap_err()
        .to_string();
    assert!(message.contains("--allow install_app"), "{message}");
    assert!(h.phone().events().is_empty());
}

#[tokio::test]
async fn an_uploaded_file_of_the_wrong_kind_is_refused_before_asking() {
    let h = Harness::new(vec![]);
    let message = install(&h, &uploaded("Sample.apk"), CancellationToken::new())
        .await
        .unwrap_err()
        .to_string();
    assert!(message.contains("Sample.apk is an .apk"), "{message}");
    assert!(!message.contains('/'), "{message}");
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn a_browser_sends_and_gets_the_pasteboard_without_a_question_on_the_mac() {
    // Every question would be denied: the person at the browser pressed the button.
    let h = Harness::new(vec![Some(tether_core::host::ApprovalDecision::Deny); 4]);
    let sent = call(&h, "paste_text", r#"{"text":"Xin chào 👋","insert":false}"#)
        .await
        .unwrap();
    assert_eq!(
        sent.joined_text(),
        "Copied the text to the device's pasteboard."
    );
    let read: Value = serde_json::from_str(
        &call(&h, "get_pasteboard", "{}")
            .await
            .unwrap()
            .joined_text(),
    )
    .unwrap();
    assert_eq!(read, serde_json::json!({"text": "Xin chào 👋"}));
    assert!(h.approvals.asked_titles().is_empty());
    assert_eq!(
        h.phone().events(),
        vec![FakeEvent::Paste {
            text: "Xin chào 👋".into(),
            insert: false
        }]
    );
    let last = h.feed.finished().last().cloned().unwrap();
    assert_eq!(last.tool, "get_pasteboard");
    assert_eq!(last.client.name, "Test Browser");
    // Nothing but the text and whether to paste it.
    assert!(matches!(
        call(&h, "get_pasteboard", r#"{"insert":true}"#).await,
        Err(ToolFailure::Invalid(_))
    ));
}

#[tokio::test]
async fn browser_controls_reject_physical_devices_and_host_paths() {
    let h = with_an_emulator();
    for (tool, arguments) in [
        ("set_radio", r#"{"radio":"wifi","enabled":false}"#),
        ("set_time_zone", r#"{"zone":"UTC"}"#),
        ("clear_app_data", r#"{"bundle_id":"com.example.app"}"#),
    ] {
        let result = call_on(&h, "FAKE-PHONE", tool, arguments).await;
        if tool == "clear_app_data" {
            assert_eq!(
                result.unwrap_err(),
                ToolFailure::Denied(
                    "Clearing app data requires an exact simulator or emulator ID.".into(),
                )
            );
        } else {
            assert!(
                matches!(result,Err(ToolFailure::Invalid(ref reason)) if reason.contains("simulator or emulator")),
                "{tool} {result:?}"
            );
        }
    }
    for (tool, arguments) in [
        (
            "clear_app_data",
            r#"{"bundle_id":"com.example.app","path":"/tmp"}"#,
        ),
        ("list_notifications", r#"{"bundle_id":"../foo"}"#),
        ("clone_simulator", r#"{"name":"../bad"}"#),
        ("simulate_media", r#"{"audio":"/tmp/file.wav"}"#),
        ("import_contacts", r#"{"path":"/tmp/file.vcf"}"#),
        ("clear_photos", "{}"),
        ("clear_contacts", "{}"),
    ] {
        assert!(call(&h, tool, arguments).await.is_err(), "{tool}");
    }
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn browser_actions_are_scoped_to_the_selected_virtual_device() {
    use tether_core::model::DeviceUtility;
    let h = Harness::new(vec![
        Some(ApprovalDecision::Deny),
        Some(ApprovalDecision::AllowOnce),
    ]);
    call(
        &h,
        "simulate_biometric",
        r#"{"sensor":"face_id","action":"match"}"#,
    )
    .await
    .unwrap();
    let reset = r#"{"bundle_id":"com.example.Notes"}"#;
    assert!(asks_the_person("clear_app_data"));
    assert!(matches!(
        call(&h, "clear_app_data", reset).await,
        Err(ToolFailure::Denied(_))
    ));
    assert!(
        !h.phone()
            .events()
            .iter()
            .any(|event| matches!(event, FakeEvent::ClearAppData(_)))
    );
    call(&h, "clear_app_data", reset).await.unwrap();
    let utilities: Vec<_> = h
        .phone()
        .events()
        .into_iter()
        .filter_map(|event| match event {
            FakeEvent::Utility(request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        utilities,
        vec![DeviceUtility::Setting {
            action: "face_id".into(),
            value: Some("match".into()),
            bundle_id: None
        },]
    );
    for (tool, args) in [
        ("drag", r#"{"from":"@e1","to":"second"}"#),
        ("scroll", r#"{"until":{"ref":"@e1"},"direction":"down"}"#),
        ("set_slider", r#"{"ref":"@e1","value":75}"#),
    ] {
        assert!(matches!(
            call(&h, tool, args).await,
            Err(ToolFailure::Invalid(_))
        ));
    }
    assert_eq!(h.approvals.asked_titles().len(), 2);
    assert!(
        h.phone()
            .events()
            .contains(&FakeEvent::ClearAppData("com.example.Notes".into()))
    );
}

#[tokio::test(start_paused = true)]
async fn keyboard_controls_validate_before_input_and_do_not_echo_text() {
    let h = Harness::new(vec![]);
    for args in [
        r#"{"layout":null,"text":"Café"}"#,
        r#"{"layout":"fr","text":"Café","clear":true}"#,
        r#"{"layout":"bad","text":"Café"}"#,
    ] {
        assert!(call(&h, "type_text", args).await.is_err());
    }
    assert!(call(&h, "press_key", r#"{"key":"return"}"#).await.is_err());
    assert!(h.phone().events().is_empty());
    let result = call(&h, "type_text", r#"{"layout":"fr","text":"Café"}"#)
        .await
        .unwrap();
    assert!(!result.joined_text().contains("Café"));
    call(&h, "press_key", r#"{"sequence":["cmd+a","delete","tab"]}"#)
        .await
        .unwrap();
    assert!(!h.phone().events().is_empty());
}

#[tokio::test]
async fn browser_session_history_excludes_previous_lines_even_if_the_backend_ignores_the_window() {
    use tether_core::testing::sample_logs;
    let h = Harness::new(vec![]);
    let since = std::time::SystemTime::now() - Duration::from_secs(5);
    let mut old = sample_logs()[0].clone();
    old.message = "earlier line".into();
    old.date = since - Duration::from_secs(1);
    let mut current = old.clone();
    current.message = "new line".into();
    current.date = since + Duration::from_secs(1);
    let mut future = current.clone();
    future.date = since + Duration::from_secs(3600);
    let mut estimated = current.clone();
    estimated.date_is_estimated = true;
    h.phone().set_logs(vec![old, current, future, estimated]);
    let remote = RemoteTools::new(h.host.clone()).with_session_since(Some(since));
    let read = async |args: &str| {
        remote
            .call(
                browser(),
                "FAKE-IPHONE",
                "read_logs",
                args,
                Duration::from_secs(5),
                CancellationToken::new(),
            )
            .await
            .unwrap()
            .joined_text()
    };
    let args = r#"{"level":"debug","last_seconds":86400,"format":"json"}"#;
    let text = read(args).await;
    assert!(!text.contains("earlier line"));
    let json: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["entries"].as_array().unwrap().len(), 1);
    assert_eq!(json["entries"][0]["message"], "new line");
    let empty = read(r#"{"level":"debug","text":"earlier","last_seconds":86400}"#).await;
    assert!(empty.contains("session"));
    let short = read(r#"{"level":"debug","last_seconds":1}"#).await;
    assert!(!short.contains("new line"));
    assert!(
        h.text(
            "read_logs",
            serde_json::json!({"level":"debug","last_seconds":86400})
        )
        .await
        .contains("earlier line")
    );
}

#[tokio::test]
async fn browser_session_history_constrains_reports_including_direct_reads_and_latest() {
    let h = Harness::new(vec![]);
    let since = std::time::SystemTime::now() - Duration::from_secs(5);
    let mut old = tether_core::testing::sample_reports()[0].clone();
    old.id = "previous.ips".into();
    old.date = since - Duration::from_secs(1);
    let mut new = old.clone();
    new.id = "current.ips".into();
    new.name = new.id.clone();
    new.date = since + Duration::from_secs(1);
    let mut future = new.clone();
    future.id = "future.ips".into();
    future.date = since + Duration::from_secs(3600);
    let mut estimated = new.clone();
    estimated.id = "undated.ips".into();
    estimated.date_is_estimated = true;
    h.phone()
        .set_reports(vec![old.clone(), new, future, estimated]);
    let remote = RemoteTools::new(h.host.clone()).with_session_since(Some(since));
    let read = async |tool: &str, args: &str| {
        remote
            .call(
                browser(),
                "FAKE-IPHONE",
                tool,
                args,
                Duration::from_secs(5),
                CancellationToken::new(),
            )
            .await
    };
    let list = read("list_crash_reports", r#"{"format":"json"}"#)
        .await
        .unwrap()
        .joined_text();
    let parsed: Value = serde_json::from_str(&list).unwrap();
    assert_eq!(parsed["reports"].as_array().unwrap().len(), 1);
    assert_eq!(parsed["reports"][0]["id"], "current.ips");
    let direct = r#"{"id":"previous.ips","raw":true}"#;
    let old_error = read("read_crash_report", direct)
        .await
        .err()
        .unwrap()
        .to_string();
    let missing = read("read_crash_report", r#"{"id":"missing.ips","raw":true}"#)
        .await
        .err()
        .unwrap()
        .to_string();
    assert_eq!(old_error, missing);
    assert!(
        read("read_crash_report", r#"{"id":"current.ips","raw":true}"#)
            .await
            .is_ok()
    );
    assert!(
        h.call(
            "read_crash_report",
            serde_json::json!({"id":"previous.ips"})
        )
        .await
        .is_ok()
    );
    h.session.show_session_since(since);
    let latest = serde_json::json!({"latest":true});
    assert!(
        h.text("read_crash_report", latest.clone())
            .await
            .contains("current.ips")
    );
    h.phone().set_reports(vec![old]);
    assert!(
        read("list_crash_reports", "{}")
            .await
            .unwrap()
            .joined_text()
            .contains("session")
    );
    assert!(
        h.call("read_crash_report", latest)
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("session")
    );
}
