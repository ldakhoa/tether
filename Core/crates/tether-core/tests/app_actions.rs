//! The app-action tools (`send_push_notification`, `set_app_permission`, `set_status_bar`,
//! `clear_status_bar`, `reset_keychain`) and the language, region and time zone of `launch_app`,
//! against the scripted host, and once over the real socket.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use serde_json::{Value, json};
use tether_core::app_actions::*;
use tether_core::host::ApprovalDecision;
use tether_core::server::AgentServer;
use tether_core::server::socket::scratch_socket_path;
use tether_core::testing::{FakeBackend, FakeEvent};
use tether_core::tools::{ToolFailure, ToolOutput};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const NOTES: &str = "com.example.Notes";

fn failure(result: Result<ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn invalid(result: Result<ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Invalid(message)) => message,
        other => panic!("expected invalid params, got {other:?}"),
    }
}

/// The app-action events among those a fake device recorded.
fn only_actions(events: Vec<FakeEvent>) -> Vec<FakeEvent> {
    events
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                FakeEvent::Push(..)
                    | FakeEvent::Permission(..)
                    | FakeEvent::StatusBar(_)
                    | FakeEvent::KeychainReset
            )
        })
        .collect()
}

fn actions(h: &Harness) -> Vec<FakeEvent> {
    only_actions(h.phone().events())
}

// MARK: send_push_notification

#[tokio::test]
async fn a_push_notification_reaches_the_app() {
    let h = Harness::new(vec![]);
    let text = h
        .text(
            "send_push_notification",
            json!({"payload": {"aps": {"alert": {"title": "Hi", "body": "There"}, "badge": 1}}, "bundle_id": NOTES}),
        )
        .await;
    assert!(
        text.starts_with("Sent a push notification (")
            && text.contains(&format!(" bytes) to {NOTES} on Fake iPhone.")),
        "{text}"
    );
    assert_eq!(
        actions(&h),
        vec![FakeEvent::Push(
            br#"{"aps":{"alert":{"body":"There","title":"Hi"},"badge":1}}"#.to_vec(),
            NOTES.into()
        )]
    );
    assert!(h.approvals.asked_titles().is_empty());
    let activity = h.feed.finished();
    assert!(
        activity
            .iter()
            .any(|a| a.summary == format!("Send a push notification to {NOTES}")),
        "{activity:?}"
    );
}

#[tokio::test]
async fn the_app_can_be_named_in_the_payload() {
    let h = Harness::new(vec![]);
    h.text(
        "send_push_notification",
        json!({"payload": {"aps": {"alert": "Hi"}, "Simulator Target Bundle": NOTES}}),
    )
    .await;
    match &actions(&h)[..] {
        [FakeEvent::Push(_, bundle)] => assert_eq!(bundle, NOTES),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_bad_push_is_refused_before_the_device_is_asked() {
    let h = Harness::new(vec![]);
    assert_eq!(
        invalid(
            h.call(
                "send_push_notification",
                json!({"payload": {"alert": "Hi"}, "bundle_id": NOTES})
            )
            .await
        ),
        "send_push_notification: \"payload\" needs an \"aps\" object at the top level."
    );
    assert_eq!(
        invalid(
            h.call(
                "send_push_notification",
                json!({"payload": {"aps": {}, "x": "a".repeat(5000)}, "bundle_id": NOTES})
            )
            .await
        ),
        "send_push_notification: \"payload\" is 5017 bytes; a push notification can carry at most 4096."
    );
    assert_eq!(
        invalid(
            h.call("send_push_notification", json!({"payload": {"aps": {}}}))
                .await
        ),
        "send_push_notification: name the app: give \"bundle_id\", or put its bundle id in the payload under \"Simulator Target Bundle\"."
    );
    assert!(actions(&h).is_empty(), "the device was never asked");
}

#[tokio::test]
async fn a_push_to_an_app_that_is_not_installed_says_so() {
    let h = Harness::new(vec![]);
    let message = failure(
        h.call(
            "send_push_notification",
            json!({"payload": {"aps": {}}, "bundle_id": "com.example.Missing"}),
        )
        .await,
    );
    assert_eq!(message, "com.example.Missing is not installed.");
}

// MARK: set_app_permission

#[tokio::test]
async fn permissions_are_granted_revoked_and_reset() {
    let h = Harness::new(vec![]);
    let granted = h
        .text(
            "set_app_permission",
            json!({"action": "grant", "service": "location-always", "bundle_id": NOTES}),
        )
        .await;
    assert!(
        granted.starts_with(&format!(
            "Granted the location-always permission to {NOTES} on Fake iPhone."
        )),
        "{granted}"
    );
    assert!(granted.contains("may have quit the app"), "{granted}");
    let revoked = h
        .text(
            "set_app_permission",
            json!({"action": "revoke", "service": "photos", "bundle_id": NOTES}),
        )
        .await;
    assert!(
        revoked.starts_with(&format!(
            "Revoked the photos permission from {NOTES} on Fake iPhone."
        )),
        "{revoked}"
    );
    let reset = h
        .text(
            "set_app_permission",
            json!({"action": "reset", "service": "all"}),
        )
        .await;
    assert!(
        reset.starts_with(
            "Reset every permission of every app on Fake iPhone; the app asks again when it next needs it."
        ),
        "{reset}"
    );
    assert_eq!(
        actions(&h),
        vec![
            FakeEvent::Permission(
                PermissionChange::Grant,
                PrivacyService::LocationAlways,
                Some(NOTES.into())
            ),
            FakeEvent::Permission(
                PermissionChange::Revoke,
                PrivacyService::Photos,
                Some(NOTES.into())
            ),
            FakeEvent::Permission(PermissionChange::Reset, PrivacyService::All, None),
        ]
    );
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn every_service_reaches_the_device() {
    let h = Harness::new(vec![]);
    for service in PrivacyService::ALL {
        h.text(
            "set_app_permission",
            json!({"action": "grant", "service": service.as_str(), "bundle_id": NOTES}),
        )
        .await;
    }
    let reached: Vec<PrivacyService> = actions(&h)
        .into_iter()
        .map(|e| match e {
            FakeEvent::Permission(_, service, _) => service,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(reached, PrivacyService::ALL);
}

#[tokio::test]
async fn granting_without_an_app_is_refused_before_the_device_is_asked() {
    let h = Harness::new(vec![]);
    assert_eq!(
        invalid(
            h.call(
                "set_app_permission",
                json!({"action": "grant", "service": "photos"})
            )
            .await
        ),
        "set_app_permission: \"bundle_id\" is required to grant; only reset may leave it out, to reset every app."
    );
    assert!(
        invalid(
            h.call(
                "set_app_permission",
                json!({"action": "grant", "service": "unknown", "bundle_id": NOTES})
            )
            .await
        )
        .contains("\"service\" must be one of \"all\"")
    );
    assert!(actions(&h).is_empty());
}

// MARK: set_status_bar and clear_status_bar

#[tokio::test]
async fn the_status_bar_shows_exactly_the_fields_given() {
    let h = Harness::new(vec![]);
    let text = h
        .text(
            "set_status_bar",
            json!({"time": "9:41", "battery_level": 80, "data_network": "lte"}),
        )
        .await;
    assert_eq!(
        text,
        "Set the status bar of Fake iPhone: time 9:41, data network lte, battery level 80%. Anything not listed shows the real value; clear_status_bar removes the override."
    );
    assert_eq!(
        h.phone().status_bar_now(),
        Some(StatusBarOverride {
            time: Some("9:41".into()),
            data_network: Some(DataNetwork::Lte),
            battery_level: Some(80),
            ..Default::default()
        })
    );
}

#[tokio::test]
async fn clean_gives_the_preset_and_fields_replace_its_own() {
    let h = Harness::new(vec![]);
    h.text("set_status_bar", json!({"clean": true})).await;
    assert_eq!(h.phone().status_bar_now(), Some(StatusBarOverride::clean()));
    h.text(
        "set_status_bar",
        json!({"clean": true, "time": "7:00", "cellular_bars": 2}),
    )
    .await;
    let now = h.phone().status_bar_now().unwrap();
    assert_eq!(now.time.as_deref(), Some("7:00"));
    assert_eq!(now.cellular_bars, Some(2));
    assert_eq!(now.battery_level, Some(100));
    assert_eq!(now.operator_name.as_deref(), Some(""));
    // The second call replaced the first: it set exactly the fields of the second.
    assert_eq!(actions(&h).len(), 2);
}

#[tokio::test]
async fn clearing_removes_every_override() {
    let h = Harness::new(vec![]);
    h.text("set_status_bar", json!({"clean": true})).await;
    let text = h.text("clear_status_bar", json!({})).await;
    assert_eq!(
        text,
        "Removed every status bar override of Fake iPhone; it shows the real time, signal and battery."
    );
    assert_eq!(h.phone().status_bar_now(), None);
    assert_eq!(
        actions(&h).last(),
        Some(&FakeEvent::StatusBar(None)),
        "the device was told to remove the override"
    );
}

#[tokio::test]
async fn a_bad_status_bar_is_refused_before_the_device_is_asked() {
    let h = Harness::new(vec![]);
    assert_eq!(
        invalid(h.call("set_status_bar", json!({})).await),
        "set_status_bar: give at least one field, or \"clean\": true for the 9:41 preset; clear_status_bar removes every override."
    );
    assert_eq!(
        invalid(h.call("set_status_bar", json!({"wifi_bars": 9})).await),
        "set_status_bar: \"wifi_bars\" must be a whole number from 0 to 3."
    );
    assert_eq!(
        invalid(h.call("set_status_bar", json!({"cellular_bars": -1})).await),
        "set_status_bar: \"cellular_bars\" must be a whole number from 0 to 4."
    );
    assert_eq!(
        invalid(
            h.call("set_status_bar", json!({"battery_level": 150}))
                .await
        ),
        "set_status_bar: \"battery_level\" must be a whole number from 0 to 100."
    );
    assert!(actions(&h).is_empty());
}

// MARK: reset_keychain

#[tokio::test]
async fn resetting_the_keychain_asks_first_and_runs_when_allowed() {
    let h = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let text = h.text("reset_keychain", json!({})).await;
    assert_eq!(
        text,
        "Reset the keychain of Fake iPhone. Every app on it has lost the passwords and tokens it saved; a certificate it trusted may need trusting again."
    );
    assert_eq!(actions(&h), vec![FakeEvent::KeychainReset]);
    assert_eq!(
        h.approvals.asked_titles(),
        vec!["Reset the keychain of Fake iPhone?".to_owned()]
    );
    let asked = h.approvals.asked.lock().unwrap();
    assert_eq!(asked[0].tool, "reset_keychain");
    assert_eq!(asked[0].client.name, "Test Agent");
}

#[tokio::test]
async fn a_declined_keychain_reset_does_not_run() {
    let h = Harness::new(vec![Some(ApprovalDecision::Deny)]);
    let result = h.call("reset_keychain", json!({})).await;
    assert_eq!(
        result,
        Err(ToolFailure::Denied(
            "The user declined to reset the keychain.".into()
        ))
    );
    assert!(actions(&h).is_empty());
}

#[tokio::test]
async fn the_other_app_actions_never_ask() {
    // An empty script denies anything it is asked, so a prompt would fail the call.
    let h = Harness::new(vec![]);
    h.text(
        "send_push_notification",
        json!({"payload": {"aps": {}}, "bundle_id": NOTES}),
    )
    .await;
    h.text(
        "set_app_permission",
        json!({"action": "reset", "service": "all"}),
    )
    .await;
    h.text("set_status_bar", json!({"clean": true})).await;
    h.text("clear_status_bar", json!({})).await;
    h.text(
        "launch_app",
        json!({"bundle_id": NOTES, "language": "fr", "locale": "fr_FR"}),
    )
    .await;
    assert!(h.approvals.asked_titles().is_empty());
}

// MARK: Devices that cannot

#[tokio::test]
async fn a_device_that_cannot_says_so_in_one_sentence() {
    let h = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    h.phone().set_app_actions_supported(false);
    let cases = [
        (
            "send_push_notification",
            json!({"payload": {"aps": {}}, "bundle_id": NOTES}),
            "Push notifications can be sent to simulators only, and Fake iPhone does not support them.",
        ),
        (
            "set_app_permission",
            json!({"action": "grant", "service": "photos", "bundle_id": NOTES}),
            "App permissions can be changed on simulators only, and Fake iPhone does not support it.",
        ),
        (
            "set_status_bar",
            json!({"clean": true}),
            "The status bar can be overridden on simulators only, and Fake iPhone does not support it.",
        ),
        (
            "clear_status_bar",
            json!({}),
            "The status bar can be overridden on simulators only, and Fake iPhone does not support it.",
        ),
        (
            "reset_keychain",
            json!({}),
            "The keychain can be reset on simulators only, and Fake iPhone does not support it.",
        ),
    ];
    for (tool, arguments, sentence) in cases {
        assert_eq!(failure(h.call(tool, arguments).await), sentence, "{tool}");
    }
    assert!(actions(&h).is_empty());
}

// MARK: launch_app

#[tokio::test]
async fn launch_app_adds_the_language_the_region_and_the_time_zone() {
    let h = Harness::new(vec![]);
    let text = h
        .text(
            "launch_app",
            json!({
                "bundle_id": NOTES, "arguments": ["-ui-testing"], "terminate_running": true,
                "language": "zh-Hans", "locale": "zh_CN", "time_zone": "Asia/Shanghai"
            }),
        )
        .await;
    assert!(text.starts_with(&format!("Launched {NOTES}")), "{text}");
    let launches = h.phone().launches();
    let (bundle, options) = launches.last().unwrap();
    assert_eq!(bundle, NOTES);
    assert_eq!(
        options.arguments,
        [
            "-ui-testing",
            "-AppleLanguages",
            "(zh-Hans)",
            "-AppleLocale",
            "zh_CN"
        ]
    );
    // TIME ZONE
    assert_eq!(
        options.environment,
        [("TZ".to_owned(), "Asia/Shanghai".to_owned())]
    );
    assert!(options.terminate_running);
}

#[tokio::test]
async fn a_plain_launch_carries_nothing_extra() {
    let h = Harness::new(vec![]);
    h.text("launch_app", json!({"bundle_id": NOTES})).await;
    h.text("launch_app", json!({"bundle_id": NOTES, "language": "  "}))
        .await;
    for (_, options) in h.phone().launches() {
        assert!(options.arguments.is_empty() && options.environment.is_empty());
        assert!(!options.terminate_running);
    }
}

#[tokio::test]
async fn a_bad_launch_override_is_refused_before_the_device_is_asked() {
    let h = Harness::new(vec![]);
    assert_eq!(
        invalid(
            h.call(
                "launch_app",
                json!({"bundle_id": NOTES, "language": "fr, de"})
            )
            .await
        ),
        "launch_app: \"language\" must be a language tag such as \"fr\" or \"zh-Hans\"."
    );
    assert!(h.phone().launches().is_empty());
}

#[tokio::test]
async fn app_actions_work_as_batch_steps() {
    let h = Harness::new(vec![]);
    let text = h
        .text(
            "batch",
            json!({"steps": [
                {"tool": "set_status_bar", "arguments": {"clean": true}},
                {"tool": "launch_app", "arguments": {"bundle_id": NOTES, "language": "fr"}},
                {"tool": "clear_status_bar"},
            ]}),
        )
        .await;
    assert!(text.contains("Set the status bar"), "{text}");
    assert_eq!(actions(&h).len(), 2);
    let launches = h.phone().launches();
    assert_eq!(launches[0].1.arguments, ["-AppleLanguages", "(fr)"]);
}

// MARK: Over the socket

struct Wire {
    lines: tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    write: tokio::net::unix::OwnedWriteHalf,
    next_id: i64,
}

impl Wire {
    async fn connect(path: &std::path::Path) -> Self {
        let (read, write) = UnixStream::connect(path).await.unwrap().into_split();
        let mut wire = Self {
            lines: BufReader::new(read).lines(),
            write,
            next_id: 1,
        };
        wire.request(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "wire", "version": "1"}}),
        )
        .await;
        wire.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        wire
    }

    async fn send(&mut self, message: Value) {
        self.write
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        loop {
            let line = tokio::time::timeout(Duration::from_secs(10), self.lines.next_line())
                .await
                .expect("a response in time")
                .unwrap()
                .expect("the connection stays open");
            let message: Value = serde_json::from_str(&line).unwrap();
            if message["id"] == json!(id) {
                return message;
            }
        }
    }

    async fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name": tool, "arguments": arguments}))
            .await
    }
}

fn text_of(response: &Value) -> String {
    response["result"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test(flavor = "multi_thread")]
async fn every_app_action_tool_works_over_the_wire() {
    let approvals = ScriptedApprovals::new(vec![
        Some(ApprovalDecision::Deny),
        Some(ApprovalDecision::AllowOnce),
    ]);
    let feed = Arc::new(Feed::default());
    let backend = Arc::new(FakeBackend::new());
    let (host, _home) = host(approvals.clone(), feed, backend.clone());
    let path = scratch_socket_path("app-actions");
    let server = AgentServer::new(host, path.clone(), "1.0.0");
    server.start().await.unwrap();
    let mut wire = Wire::connect(&path).await;

    // Listed, with schemas and annotations.
    let listed = wire.request("tools/list", json!({})).await;
    let tools = listed["result"]["tools"].as_array().unwrap();
    let find = |name: &str| {
        tools
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("{name} is not listed"))
    };
    for name in [
        "send_push_notification",
        "set_app_permission",
        "set_status_bar",
        "clear_status_bar",
        "reset_keychain",
    ] {
        assert_eq!(find(name)["inputSchema"]["type"], "object", "{name}");
        assert_eq!(find(name)["annotations"]["readOnlyHint"], false, "{name}");
    }
    assert_eq!(
        find("reset_keychain")["annotations"]["destructiveHint"],
        true
    );
    assert_eq!(
        find("set_app_permission")["annotations"]["idempotentHint"],
        true
    );
    assert_eq!(
        find("send_push_notification")["inputSchema"]["required"],
        json!(["payload"])
    );
    assert_eq!(
        find("send_push_notification")["inputSchema"]["properties"]["payload"]["type"],
        "object"
    );
    for key in ["language", "locale", "time_zone"] {
        assert_eq!(
            find("launch_app")["inputSchema"]["properties"][key]["type"],
            "string",
            "{key}"
        );
    }

    let phone = || backend.fake_session("FAKE-IPHONE").unwrap();
    let pushed = wire
        .call(
            "send_push_notification",
            json!({"payload": {"aps": {"alert": "Hi"}}, "bundle_id": NOTES}),
        )
        .await;
    assert!(text_of(&pushed).starts_with("Sent a push notification"));
    let permitted = wire
        .call(
            "set_app_permission",
            json!({"action": "revoke", "service": "microphone", "bundle_id": NOTES}),
        )
        .await;
    assert!(text_of(&permitted).starts_with("Revoked the microphone permission"));
    let bar = wire.call("set_status_bar", json!({"clean": true})).await;
    assert!(text_of(&bar).starts_with("Set the status bar of Fake iPhone: time 9:41"));
    let cleared = wire.call("clear_status_bar", json!({})).await;
    assert!(text_of(&cleared).starts_with("Removed every status bar override"));

    // The keychain asks: the first answer is no, the second yes.
    let declined = wire.call("reset_keychain", json!({})).await;
    assert_eq!(declined["result"]["isError"], true);
    assert_eq!(
        text_of(&declined),
        "The user declined to reset the keychain."
    );
    let reset = wire.call("reset_keychain", json!({})).await;
    assert_ne!(reset["result"]["isError"], true);
    assert!(text_of(&reset).starts_with("Reset the keychain of Fake iPhone."));

    let launched = wire
        .call(
            "launch_app",
            json!({"bundle_id": NOTES, "language": "de", "time_zone": "Europe/Berlin"}),
        )
        .await;
    assert_ne!(launched["result"]["isError"], true, "{launched}");
    let (_, options) = phone().launches().pop().unwrap();
    assert_eq!(options.arguments, ["-AppleLanguages", "(de)"]);

    // A refused call is invalid params, and the device is not asked.
    let refused = wire.call("set_status_bar", json!({})).await;
    assert_eq!(refused["error"]["code"], -32602);
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("clear_status_bar removes every override")
    );

    let kinds: Vec<&'static str> = only_actions(phone().events())
        .into_iter()
        .map(|e| match e {
            FakeEvent::Push(..) => "push",
            FakeEvent::Permission(..) => "permission",
            FakeEvent::StatusBar(Some(_)) => "status bar",
            FakeEvent::StatusBar(None) => "status bar cleared",
            FakeEvent::KeychainReset => "keychain",
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "push",
            "permission",
            "status bar",
            "status bar cleared",
            "keychain"
        ]
    );
    server.stop().await;
    if let Some(folder) = path.parent() {
        let _ = std::fs::remove_dir_all(folder);
    }
}
