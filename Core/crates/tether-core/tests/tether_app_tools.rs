//! `get_tether_settings`, `set_tether_setting` and `export_diagnostics` against a fake app.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::{Value, json};
use tether_core::app_host::fake::FakeAppHost;
use tether_core::app_host::{PROTECTED, SETTABLE};
use tether_core::host::{ActivityOutcome, ApprovalDecision};
use tether_core::tools::{Tool, ToolFailure, ToolOutput};

const APP_TOOLS: [Tool; 3] = [
    Tool::GetTetherSettings,
    Tool::SetTetherSetting,
    Tool::ExportDiagnostics,
];

fn setup(script: Vec<Option<ApprovalDecision>>) -> (Harness, Arc<FakeAppHost>) {
    let app = Arc::new(FakeAppHost::default());
    let host = app.clone();
    let h = Harness::with(script, move |t| t.app = Some(host));
    (h, app)
}

fn failure(result: Result<ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn settings_json(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
}

#[tokio::test]
async fn the_tools_are_listed_only_with_an_app_host() {
    let without = Harness::new(vec![]);
    let (with, _) = setup(vec![]);
    for tool in APP_TOOLS {
        assert!(!without.host.offers(tool), "{tool:?}");
        assert!(!without.session.offered_tools().await.contains(&tool));
        assert!(with.host.offers(tool), "{tool:?}");
        assert!(with.session.offered_tools().await.contains(&tool));
    }
}

#[tokio::test]
async fn the_tools_are_offered_headless_too() {
    let app = Arc::new(FakeAppHost::default());
    let h = Harness::with(vec![], move |t| {
        t.app = Some(app);
        t.headless = true;
    });
    for tool in APP_TOOLS {
        assert!(h.session.offered_tools().await.contains(&tool), "{tool:?}");
    }
}

#[test]
fn the_catalog_entries_say_what_they_do_and_only_the_change_asks() {
    let names: Vec<&str> = APP_TOOLS.iter().map(|t| t.name()).collect();
    assert_eq!(
        names,
        [
            "get_tether_settings",
            "set_tether_setting",
            "export_diagnostics"
        ]
    );
    for tool in APP_TOOLS {
        assert!(!tool.is_serialized(), "{tool:?}");
        assert!(!tool.erases_data(), "{tool:?}");
        assert!(!tool.annotations().open_world, "{tool:?}");
        assert!(
            tool.description().contains("Tether"),
            "{tool:?} names the app"
        );
        // None takes a device.
        assert!(
            tool.input_schema()["properties"].get("device").is_none(),
            "{tool:?}"
        );
    }
    assert!(!Tool::GetTetherSettings.needs_approval());
    assert!(Tool::SetTetherSetting.needs_approval());
    assert!(!Tool::ExportDiagnostics.needs_approval());
    assert!(Tool::GetTetherSettings.annotations().read_only);
    let set = Tool::SetTetherSetting.annotations();
    assert!(!set.read_only);
    assert_eq!(set.destructive, Some(false));
    assert_eq!(set.idempotent, Some(true));
    let export = Tool::ExportDiagnostics.annotations();
    assert!(!export.read_only);
    assert_eq!(export.destructive, Some(false));
    assert!(
        Tool::SetTetherSetting
            .description()
            .contains("after the user approves")
    );
    assert!(
        Tool::ExportDiagnostics
            .description()
            .contains("~/Downloads")
    );
    assert!(
        Tool::ExportDiagnostics
            .description()
            .contains("Nothing is sent anywhere")
    );
    assert_eq!(
        Tool::SetTetherSetting.input_schema()["required"],
        json!(["key", "value"])
    );
    assert!(
        tether_core::tools::catalog::instructions().contains("set_up_device_control"),
        "the instructions name the tool they tell agents to use only on request"
    );
}

#[tokio::test]
async fn get_lists_every_settable_setting_with_its_value_and_a_short_line() {
    let (h, app) = setup(vec![]);
    let _ = app;
    let text = h.text("get_tether_settings", json!({})).await;
    let json = settings_json(&text);
    let settings = json["settings"].as_array().unwrap();
    assert_eq!(settings.len(), SETTABLE.len());
    for (entry, spec) in settings.iter().zip(SETTABLE) {
        assert_eq!(entry["key"], spec.key);
        assert_eq!(entry["line"], spec.line);
        assert_eq!(entry["accepts"], spec.accepts());
        assert!(entry["line"].as_str().unwrap().len() < 130, "{}", spec.key);
    }
    // Values keep their JSON types: a boolean for a toggle, a word for a choice.
    let by_key = |key: &str| {
        settings
            .iter()
            .find(|s| s["key"] == key)
            .unwrap_or_else(|| panic!("{key}"))
    };
    assert_eq!(by_key("slim_simulators")["value"], json!(true));
    assert_eq!(by_key("show_in_menu_bar")["value"], json!(false));
    assert_eq!(by_key("appearance")["value"], json!("system"));
    // One line per setting.
    assert_eq!(text.lines().filter(|l| l.contains("\"key\"")).count(), 10);
    // The person-only settings are named, never listed with a value.
    let person_only = json["only_the_person_changes"].as_array().unwrap();
    assert_eq!(person_only.len(), PROTECTED.len());
    assert!(person_only.contains(&json!("ask_before_risky_actions")));
    assert!(
        !settings
            .iter()
            .any(|s| s["key"] == "ask_before_risky_actions")
    );
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn each_entry_carries_its_title_pane_and_choices_for_a_settings_window() {
    let (h, _) = setup(vec![]);
    let json = settings_json(&h.text("get_tether_settings", json!({})).await);
    let settings = json["settings"].as_array().unwrap();
    for (entry, spec) in settings.iter().zip(SETTABLE) {
        assert_eq!(entry["title"], spec.title);
        assert_eq!(entry["pane"], spec.pane);
        if spec.choices().is_empty() {
            assert!(entry.get("choices").is_none(), "{}", spec.key);
            assert!(entry["value"].is_boolean(), "{}", spec.key);
        } else {
            assert_eq!(entry["choices"], json!(spec.choices()));
            assert!(entry["value"].is_string(), "{}", spec.key);
        }
    }
    let format = settings
        .iter()
        .find(|s| s["key"] == "recording_format")
        .unwrap();
    assert_eq!(format["pane"], "Capture");
    assert_eq!(format["choices"], json!(["mp4", "mov"]));
    assert_eq!(format["value"], "mp4");
}

/// A host like the standalone one: two settings and no diagnostics.
fn subset(script: Vec<Option<ApprovalDecision>>) -> (Harness, Arc<FakeAppHost>) {
    let app = Arc::new(FakeAppHost::offering(&[
        "slim_simulators",
        "recording_format",
    ]));
    let host = app.clone();
    let h = Harness::with(script, move |t| t.app = Some(host));
    (h, app)
}

#[tokio::test]
async fn a_host_lists_only_the_settings_it_offers() {
    let (h, _) = subset(vec![]);
    let json = settings_json(&h.text("get_tether_settings", json!({})).await);
    let keys: Vec<&str> = json["settings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["slim_simulators", "recording_format"]);
    // The person-only names are the same on every host.
    assert_eq!(
        json["only_the_person_changes"].as_array().unwrap().len(),
        PROTECTED.len()
    );
}

#[tokio::test]
async fn a_host_with_no_settings_lists_an_empty_array() {
    let app = Arc::new(FakeAppHost::offering(&[]));
    let h = Harness::with(vec![], move |t| t.app = Some(app));
    let json = settings_json(&h.text("get_tether_settings", json!({})).await);
    assert_eq!(json["settings"], json!([]));
}

#[tokio::test]
async fn a_setting_the_host_does_not_offer_is_refused_before_anyone_is_asked() {
    let (h, app) = subset(vec![Some(ApprovalDecision::AllowOnce)]);
    let refused = failure(
        h.call(
            "set_tether_setting",
            json!({"key": "show_touches", "value": false}),
        )
        .await,
    );
    assert_eq!(
        refused,
        "This Tether does not have the Show Touches setting (show_touches); get_tether_settings lists the ones it has."
    );
    assert!(h.approvals.asked_titles().is_empty());
    assert!(app.changes().is_empty());
    // One it offers still asks and changes.
    let text = h
        .text(
            "set_tether_setting",
            json!({"key": "recording_format", "value": "mov"}),
        )
        .await;
    assert!(text.starts_with("Changed Recording Format"), "{text}");
    assert_eq!(h.approvals.asked_titles().len(), 1);
    assert_eq!(app.value("recording_format").as_deref(), Some("mov"));
}

#[tokio::test]
async fn a_host_that_writes_no_diagnostics_does_not_offer_the_export() {
    let (h, _) = subset(vec![]);
    assert!(h.host.offers(Tool::GetTetherSettings));
    assert!(h.host.offers(Tool::SetTetherSetting));
    assert!(!h.host.offers(Tool::ExportDiagnostics));
    assert!(
        !h.session
            .offered_tools()
            .await
            .contains(&Tool::ExportDiagnostics)
    );
}

#[tokio::test]
async fn get_reports_what_the_app_holds_now() {
    let (h, app) = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    h.text(
        "set_tether_setting",
        json!({"key": "appearance", "value": "dark"}),
    )
    .await;
    let json = settings_json(&h.text("get_tether_settings", json!({})).await);
    let appearance = json["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "appearance")
        .unwrap();
    assert_eq!(appearance["value"], "dark");
    assert_eq!(app.value("appearance").as_deref(), Some("dark"));
}

#[tokio::test]
async fn set_asks_with_the_setting_the_old_value_and_the_new_one() {
    let (h, app) = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    let text = h
        .text(
            "set_tether_setting",
            json!({"key": "show_touches", "value": false}),
        )
        .await;
    assert!(
        text.starts_with("Changed Show Touches from on to off."),
        "{text}"
    );
    assert_eq!(
        h.approvals.asked_titles(),
        ["Change Tether's Show Touches setting?"]
    );
    assert_eq!(
        app.changes(),
        [("show_touches".to_owned(), "false".to_owned())]
    );
    let finished = h.feed.finished();
    assert!(
        finished
            .iter()
            .any(|a| a.summary == "Set Show Touches to off"
                && a.outcome == ActivityOutcome::Succeeded),
        "{finished:?}"
    );
}

#[tokio::test]
async fn the_question_carries_the_old_and_new_values_in_its_detail() {
    let (h, _) = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    h.text(
        "set_tether_setting",
        json!({"key": "recording_format", "value": "MOV"}),
    )
    .await;
    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].tool, "set_tether_setting");
    assert_eq!(asked[0].title, "Change Tether's Recording Format setting?");
    assert_eq!(
        asked[0].detail.as_deref(),
        Some(
            "Test Agent wants to change Recording Format (settings key recording_format) from mp4 to mov."
        )
    );
    assert_eq!(asked[0].device_id, None);
    assert!(!asked[0].erases_data);
}

#[tokio::test]
async fn a_declined_change_changes_nothing() {
    let (h, app) = setup(vec![Some(ApprovalDecision::Deny)]);
    match h
        .call(
            "set_tether_setting",
            json!({"key": "appearance", "value": "dark"}),
        )
        .await
    {
        Err(ToolFailure::Denied(message)) => {
            assert_eq!(message, "The user declined to change Appearance to dark.")
        }
        other => panic!("expected a denial, got {other:?}"),
    }
    assert!(app.changes().is_empty());
    assert_eq!(app.value("appearance").as_deref(), Some("system"));
}

#[tokio::test]
async fn setting_what_it_already_is_asks_no_one() {
    let (h, app) = setup(vec![]);
    let text = h
        .text(
            "set_tether_setting",
            json!({"key": "slim_simulators", "value": "on"}),
        )
        .await;
    assert_eq!(text, "Slim Simulators is already on; nothing changed.");
    assert!(h.approvals.asked_titles().is_empty());
    assert!(app.changes().is_empty());
}

#[tokio::test]
async fn every_settable_setting_can_be_changed_after_approval() {
    let (h, app) = setup(vec![Some(ApprovalDecision::AllowOnce); SETTABLE.len()]);
    for spec in SETTABLE {
        let other = match spec.kind {
            tether_core::app_host::SettingKind::Toggle => json!(spec.default != "true"),
            tether_core::app_host::SettingKind::Choice(words) => {
                json!(words.iter().find(|w| **w != spec.default).unwrap())
            }
        };
        h.text(
            "set_tether_setting",
            json!({"key": spec.key, "value": other}),
        )
        .await;
    }
    assert_eq!(app.changes().len(), SETTABLE.len());
    assert_eq!(h.approvals.asked_titles().len(), SETTABLE.len());
}

#[tokio::test]
async fn the_settings_that_guard_the_person_are_refused_without_asking() {
    let (h, app) = setup(vec![]);
    let expected = [
        (
            "mcp_server",
            "Enable MCP Server is not a setting an agent may change; the person changes it in Settings ▸ Agents.",
        ),
        (
            "ask_before_risky_actions",
            "Ask Before Risky Actions is not a setting an agent may change; the person changes it in Settings ▸ Agents ▸ Safety.",
        ),
        (
            "always_allowed_actions",
            "Always Allowed is not a setting an agent may change; the person changes it in Settings ▸ Agents ▸ Safety.",
        ),
        (
            "automation_mode",
            "When a Device Is Locked is not a setting an agent may change; the person changes it in Settings ▸ Automation.",
        ),
        (
            "saved_passcodes",
            "Saved Passcodes is not a setting an agent may change; the person changes it in Settings ▸ Automation.",
        ),
        (
            "remote_control",
            "Allow Remote Control is not a setting an agent may change; the person changes it in Settings ▸ Remote.",
        ),
        (
            "open_at_login",
            "Open at Login is not a setting an agent may change; the person changes it in Settings ▸ General.",
        ),
        (
            "command_line_tool",
            "Command-Line Tool is not a setting an agent may change; the person changes it in Settings ▸ Agents ▸ Command-Line Tool.",
        ),
        (
            "check_for_updates_automatically",
            "Check for Updates Automatically is not a setting an agent may change; the person changes it in Settings ▸ General.",
        ),
        (
            "download_updates_automatically",
            "Download and Install Updates Automatically is not a setting an agent may change; the person changes it in Settings ▸ General.",
        ),
    ];
    for (key, sentence) in expected {
        let message = failure(
            h.call("set_tether_setting", json!({"key": key, "value": true}))
                .await,
        );
        assert_eq!(message, sentence, "{key}");
    }
    // The title Settings shows works as a name too, and is refused the same way.
    let message = failure(
        h.call(
            "set_tether_setting",
            json!({"key": "Ask Before Risky Actions", "value": false}),
        )
        .await,
    );
    assert!(
        message.starts_with("Ask Before Risky Actions is not"),
        "{message}"
    );
    // Every protected setting is refused, none is asked about or reaches the app.
    for protected in PROTECTED {
        let message = failure(
            h.call(
                "set_tether_setting",
                json!({"key": protected.key, "value": "on"}),
            )
            .await,
        );
        assert!(message.contains(protected.pane), "{message}");
    }
    assert!(h.approvals.asked_titles().is_empty());
    assert!(app.changes().is_empty());
    let finished = h.feed.finished();
    assert!(
        finished
            .iter()
            .all(|a| matches!(a.outcome, ActivityOutcome::Failed(_))),
        "{finished:?}"
    );
}

#[tokio::test]
async fn an_unknown_key_gets_the_settings_an_agent_can_change() {
    let (h, app) = setup(vec![]);
    let message = failure(
        h.call("set_tether_setting", json!({"key": "volume", "value": 1}))
            .await,
    );
    assert!(
        message.starts_with("Tether has no setting called \"volume\""),
        "{message}"
    );
    for spec in SETTABLE {
        assert!(message.contains(spec.key), "{message}");
    }
    assert!(!message.contains("mcp_server"), "{message}");
    assert!(app.changes().is_empty());
}

#[tokio::test]
async fn a_bad_value_is_an_invalid_call_and_asks_no_one() {
    let (h, app) = setup(vec![]);
    for (key, value) in [
        ("appearance", json!("sepia")),
        ("show_touches", json!("maybe")),
        ("recording_format", json!(true)),
    ] {
        match h
            .call("set_tether_setting", json!({"key": key, "value": value}))
            .await
        {
            Err(ToolFailure::Invalid(message)) => assert!(message.contains(key), "{message}"),
            other => panic!("{key}: expected invalid params, got {other:?}"),
        }
    }
    match h
        .call("set_tether_setting", json!({"key": "appearance"}))
        .await
    {
        Err(ToolFailure::Invalid(message)) => assert!(message.contains("\"value\""), "{message}"),
        other => panic!("expected invalid params, got {other:?}"),
    }
    assert!(h.approvals.asked_titles().is_empty());
    assert!(app.changes().is_empty());
}

#[tokio::test]
async fn the_apps_refusal_is_the_agents_failure() {
    let (h, app) = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    app.refuse("Tether is still starting; try again in a moment.");
    let message = failure(
        h.call(
            "set_tether_setting",
            json!({"key": "appearance", "value": "dark"}),
        )
        .await,
    );
    assert_eq!(message, "Tether is still starting; try again in a moment.");
}

#[tokio::test]
async fn the_tools_cannot_run_inside_a_batch() {
    let (h, _) = setup(vec![]);
    for tool in [
        "get_tether_settings",
        "set_tether_setting",
        "export_diagnostics",
    ] {
        match h
            .call("batch", json!({"steps": [{"tool": tool, "arguments": {}}]}))
            .await
        {
            Err(ToolFailure::Invalid(message)) => {
                assert!(message.contains("cannot run inside a batch"), "{message}")
            }
            other => panic!("{tool}: expected invalid params, got {other:?}"),
        }
    }
}

// MARK: export_diagnostics

#[tokio::test]
async fn export_writes_to_the_downloads_folder_by_default_and_names_the_sections() {
    let (h, app) = setup(vec![]);
    let text = h.text("export_diagnostics", json!({})).await;
    let downloads = h.host.paths.downloads.to_string_lossy().into_owned();
    assert_eq!(app.exports(), std::slice::from_ref(&downloads));
    assert!(
        text.contains(&format!("{downloads}/Tether Diagnostics 2026-12-04.zip")),
        "{text}"
    );
    assert!(text.contains("(2 KB)"), "{text}");
    assert!(text.contains("nothing was sent anywhere"), "{text}");
    assert!(text.contains("- System (collected, 2 files)"), "{text}");
    assert!(text.contains("- Logs (partly collected, 1 file)"), "{text}");
    // Nobody is asked, and the folder was made.
    assert!(h.approvals.asked_titles().is_empty());
    assert!(h.host.paths.downloads.is_dir());
}

#[tokio::test]
async fn export_takes_another_folder_and_makes_it() {
    let (h, app) = setup(vec![]);
    let folder = h.home.join("Reports/Bug 12");
    let text = h
        .text(
            "export_diagnostics",
            json!({"folder": folder.to_string_lossy()}),
        )
        .await;
    assert_eq!(app.exports(), [folder.to_string_lossy().into_owned()]);
    assert!(folder.is_dir());
    assert!(text.contains("Bug 12/Tether Diagnostics"), "{text}");
    // `~` is the home folder.
    h.text("export_diagnostics", json!({"folder": "~/Desktop"}))
        .await;
    assert_eq!(
        app.exports()[1],
        h.home.join("Desktop").to_string_lossy().into_owned()
    );
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn export_refuses_a_relative_folder_and_one_that_cannot_be_made() {
    let (h, app) = setup(vec![]);
    match h
        .call("export_diagnostics", json!({"folder": "reports"}))
        .await
    {
        Err(ToolFailure::Invalid(message)) => {
            assert!(message.contains("absolute path"), "{message}")
        }
        other => panic!("expected invalid params, got {other:?}"),
    }
    // A file is in the way.
    let file = h.home.join("in-the-way");
    std::fs::write(&file, "x").unwrap();
    let message = failure(
        h.call(
            "export_diagnostics",
            json!({"folder": file.join("inside").to_string_lossy()}),
        )
        .await,
    );
    assert!(
        message.starts_with("Could not make the folder"),
        "{message}"
    );
    assert!(app.exports().is_empty());
}

#[tokio::test]
async fn the_apps_export_failure_is_the_agents_failure() {
    let (h, app) = setup(vec![]);
    app.refuse("The file could not be saved: the disk is full.");
    let message = failure(h.call("export_diagnostics", json!({})).await);
    assert_eq!(message, "The file could not be saved: the disk is full.");
}

#[tokio::test]
async fn export_is_listed_in_the_feed_and_never_asks_even_when_every_ask_is_denied() {
    let (h, _) = setup(vec![Some(ApprovalDecision::Deny)]);
    h.text("export_diagnostics", json!({})).await;
    h.text("get_tether_settings", json!({})).await;
    assert!(h.approvals.asked_titles().is_empty());
    let finished = h.feed.finished();
    assert!(
        finished
            .iter()
            .any(|a| a.summary == "Exported diagnostics" && a.outcome == ActivityOutcome::Succeeded),
        "{finished:?}"
    );
}
