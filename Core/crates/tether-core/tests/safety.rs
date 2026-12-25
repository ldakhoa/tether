//! What agents may do without asking again, and what the person's screen may show of a call:
//! the choice to allow for the session or always, the actions that erase data, the notes the
//! activity list adds when no question was asked, and typed text kept out of the list.

mod common;

use common::*;
use serde_json::json;
use tether_core::host::{ActivityOutcome, ApprovalDecision};
use tether_core::model::*;
use tether_core::tools::catalog::Tool;
use tether_core::tools::{ToolFailure, user_defaults};

fn app_folder() -> String {
    let folder = tether_scratch::folder("safety-apps");
    let app = folder.join("Notes.app");
    std::fs::create_dir_all(&app).unwrap();
    app.to_string_lossy().into_owned()
}

fn last_summary(h: &Harness) -> String {
    h.feed.finished().last().unwrap().summary.clone()
}

// MARK: Allow always, allow for the session

#[tokio::test]
async fn allow_always_still_allows_the_rest_of_the_session() {
    let app = app_folder();
    let h = Harness::new(vec![Some(ApprovalDecision::AllowAlways)]);
    h.text("install_app", json!({"path": app})).await;
    h.text("install_app", json!({"path": app})).await;
    h.text("install_app", json!({"path": app})).await;
    assert_eq!(h.approvals.asked.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_answer_for_the_session_or_always_never_covers_an_action_that_erases_data() {
    for decision in [
        ApprovalDecision::AllowForSession,
        ApprovalDecision::AllowAlways,
    ] {
        let h = Harness::new(vec![
            Some(decision),
            Some(ApprovalDecision::AllowOnce),
            Some(ApprovalDecision::AllowOnce),
        ]);
        h.text("uninstall_app", json!({"bundle_id": "com.example.Notes"}))
            .await;
        h.text("uninstall_app", json!({"bundle_id": "com.example.Notes"}))
            .await;
        h.text("reset_keychain", json!({})).await;
        let asked = h.approvals.asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 3, "{decision:?}: every call asked");
        assert!(asked.iter().all(|request| request.erases_data));
    }
}

#[test]
fn the_actions_that_erase_data_are_these_and_all_of_them_ask() {
    let erasing: Vec<Tool> = Tool::ALL
        .into_iter()
        .filter(|tool| tool.erases_data())
        .collect();
    assert_eq!(
        erasing,
        [
            Tool::EraseDevice,
            Tool::UninstallApp,
            Tool::ClearAppData,
            Tool::ResetKeychain,
            Tool::ClearContacts,
            Tool::ClearPhotos,
            Tool::ClearNotifications,
            Tool::EraseSimulator,
            Tool::DeleteSimulator,
            Tool::WipeEmulatorData,
            Tool::LoadEmulatorSnapshot,
            Tool::DeleteEmulatorSnapshot,
            Tool::UnpairDevice
        ]
    );
    for tool in erasing {
        assert!(tool.needs_approval(), "{tool:?} must ask");
    }
}

#[tokio::test]
async fn clear_requires_an_exact_running_virtual_device_and_cannot_hide_in_a_batch() {
    let harness = Harness::new(vec![]);
    let app = "com.example.Notes";
    let tool = "clear_app_data";
    for device in [
        "",
        "Fake iPhone",
        "FAKE-IPAD",
        "FAKE-PHONE",
        "fake-iphone",
        "FAKE-IPHONE ",
    ] {
        assert!(
            harness
                .call(tool, json!({"device":device,"bundle_id":app}))
                .await
                .is_err()
        );
    }
    for args in [
        json!({"bundle_id":app}),
        json!({"device":"FAKE-IPHONE", "name":"Notes"}),
        json!({"device":"FAKE-IPHONE","bundle_id":app,"all":true}),
    ] {
        assert!(harness.call(tool, args).await.is_err());
    }
    assert!(harness.call("batch", json!({"device":"FAKE-IPHONE","steps":[{"tool":tool,"arguments":{"bundle_id":app}}]})).await.is_err());
    assert!(harness.approvals.asked_titles().is_empty());
    assert!(harness.phone().events().is_empty());
}

#[tokio::test]
async fn clear_keeps_the_binary_shared_data_and_other_apps_and_never_remembers_consent() {
    use tether_core::app_files::AppContainer;
    use tether_core::device::DeviceSession;
    let harness = Harness::new(vec![
        Some(ApprovalDecision::AllowAlways),
        Some(ApprovalDecision::Deny),
    ]);
    let app = "com.example.Notes";
    let other = "com.example.Other";
    let group = AppContainer::Group("group.example".into());
    let session = harness.phone();
    let apps = session.installed_apps().await.unwrap();
    for (owner, container) in [
        (app, &AppContainer::Data),
        (app, &group),
        (other, &AppContainer::Data),
    ] {
        session.add_app_file(owner, container, "note", b"test");
    }
    let args = json!({"device":"FAKE-IPHONE","bundle_id":app});
    harness.text("clear_app_data", args.clone()).await;
    assert_eq!(session.installed_apps().await.unwrap(), apps);
    assert!(
        session
            .app_file_now(app, &AppContainer::Data, "note")
            .is_none()
    );
    assert!(session.app_file_now(app, &group, "note").is_some());
    assert!(
        session
            .app_file_now(other, &AppContainer::Data, "note")
            .is_some()
    );
    session.add_app_file(app, &AppContainer::Data, "second", b"kept");
    assert!(matches!(
        harness.call("clear_app_data", args).await,
        Err(ToolFailure::Denied(_))
    ));
    assert!(
        session
            .app_file_now(app, &AppContainer::Data, "second")
            .is_some()
    );
    let asked = harness.approvals.asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    assert!(asked.iter().all(|request| request.erases_data
        && request.asked_every_time
        && !request.can_stop_asking
        && request.title.contains(app)));
}

#[tokio::test]
async fn a_request_says_whether_its_action_erases_data() {
    let app = app_folder();
    let h = Harness::new(vec![
        Some(ApprovalDecision::AllowOnce),
        Some(ApprovalDecision::AllowOnce),
    ]);
    h.text("install_app", json!({"path": app})).await;
    h.text("uninstall_app", json!({"bundle_id": "com.example.Notes"}))
        .await;
    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(
        asked
            .iter()
            .map(|r| (r.tool.as_str(), r.erases_data))
            .collect::<Vec<_>>(),
        [("install_app", false), ("uninstall_app", true)]
    );
}

#[tokio::test]
async fn a_request_says_whether_it_is_asked_every_time_and_its_key() {
    let app = app_folder();
    let h = Harness::new(vec![
        Some(ApprovalDecision::AllowOnce),
        Some(ApprovalDecision::AllowOnce),
    ]);
    h.text("install_app", json!({"path": app})).await;
    h.text("uninstall_app", json!({"bundle_id": "com.example.Notes"}))
        .await;
    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(
        asked
            .iter()
            .map(|r| (r.tool.as_str(), r.asked_every_time, r.action_key.as_str()))
            .collect::<Vec<_>>(),
        [
            ("install_app", false, "install_app"),
            ("uninstall_app", true, "uninstall_app")
        ]
    );
}

// MARK: Answered without asking

#[tokio::test]
async fn a_call_allowed_by_an_earlier_choice_runs_and_the_list_says_so() {
    let app = app_folder();
    let h = Harness::new(vec![Some(ApprovalDecision::AllowedEarlier)]);
    h.text("install_app", json!({"path": app})).await;
    let entry = h.feed.finished().last().unwrap().clone();
    assert_eq!(entry.outcome, ActivityOutcome::Succeeded);
    assert_eq!(
        entry.summary,
        "Install Notes.app · allowed by an earlier choice"
    );
    // The note is on the line while the call runs, too.
    let lines: Vec<String> = h
        .feed
        .activities
        .lock()
        .unwrap()
        .iter()
        .map(|a| a.summary.clone())
        .collect();
    assert!(
        lines
            .iter()
            .any(|line| line == "Install Notes.app · allowed by an earlier choice"),
        "{lines:?}"
    );
}

#[tokio::test]
async fn allowed_without_asking_runs_every_time_and_is_not_kept_for_the_session() {
    let app = app_folder();
    let h = Harness::new(vec![
        Some(ApprovalDecision::AllowedWithoutAsking),
        Some(ApprovalDecision::AllowedWithoutAsking),
    ]);
    h.text("install_app", json!({"path": app})).await;
    h.text("install_app", json!({"path": app})).await;
    assert_eq!(h.approvals.asked.lock().unwrap().len(), 2);
    assert!(last_summary(&h).ends_with("· allowed because Ask Before Risky Actions is off"));
}

// MARK: Typed text stays out of the list

#[tokio::test]
async fn the_list_says_how_much_was_typed_and_never_what() {
    let h = Harness::new(vec![]);
    h.text("type_text", json!({"text": "hunter2"})).await;
    assert_eq!(last_summary(&h), "Type 7 characters");
    h.text("type_text", json!({"text": "x", "submit": true}))
        .await;
    assert_eq!(last_summary(&h), "Type 1 character and submit");
    h.text("type_text", json!({"text": "hello world!"})).await;
    assert_eq!(last_summary(&h), "Type 12 characters");
    for entry in h.feed.activities.lock().unwrap().iter() {
        assert!(!entry.summary.contains("hunter2"), "{}", entry.summary);
    }
}

#[tokio::test]
async fn typing_a_character_key_by_key_is_not_shown_either() {
    let h = Harness::new(vec![]);
    h.text("press_key", json!({"key": "p"})).await;
    assert_eq!(last_summary(&h), "Press a character key");
    h.text("press_key", json!({"key": "return"})).await;
    assert_eq!(last_summary(&h), "Press return");
    h.text("press_key", json!({"key": "a", "modifiers": ["command"]}))
        .await;
    assert_eq!(last_summary(&h), "Press command+a");
}

#[tokio::test]
async fn a_batch_step_that_types_is_masked_like_the_call() {
    let h = Harness::new(vec![]);
    h.text(
        "batch",
        json!({"steps": [{"tool": "type_text", "arguments": {"text": "s3cret!"}}]}),
    )
    .await;
    let summaries: Vec<String> = h
        .feed
        .finished()
        .iter()
        .map(|a| a.summary.clone())
        .collect();
    assert_eq!(summaries, ["Batch of 1 step", "Type 7 characters"]);
}

#[tokio::test]
async fn a_failed_fill_keeps_the_typed_text_out_of_the_list_but_tells_the_agent() {
    let h = Harness::new(vec![]);
    let size = Size::new(402.0, 874.0);
    h.phone().set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, size.width, size.height)).children(vec![
            UiElement::new("SecureTextField", Rect::new(20.0, 160.0, 300.0, 40.0))
                .label("Password")
                .value(""),
        ]),
    );
    let failure = h
        .call(
            "fill",
            json!({"fields": [
                {"label": "Password", "text": "hunter2"},
                {"label": "Nowhere", "text": "other"},
            ]}),
        )
        .await
        .unwrap_err();
    // The agent gets the whole failure, including what was filled before it.
    assert!(
        matches!(&failure, ToolFailure::Failed(m) if m.contains("hunter2")),
        "{failure:?}"
    );
    let entry = h.feed.finished().last().unwrap().clone();
    assert_eq!(entry.summary, "Fill 2 fields");
    match entry.outcome {
        ActivityOutcome::Failed(message) => {
            assert!(!message.contains("hunter2"), "{message}");
            assert!(message.contains("hidden"), "{message}");
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn an_ordinary_failure_still_shows_its_details() {
    let h = Harness::new(vec![]);
    let _ = h.call("tap", json!({"label": "Nope"})).await;
    match h.feed.finished().last().unwrap().outcome.clone() {
        ActivityOutcome::Failed(message) => assert!(message.contains("Nope"), "{message}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn keys_that_look_secret() {
    for key in [
        "password",
        "authToken",
        "api_key",
        "API-KEY",
        "user.passcode",
        "client_secret",
        "sessionCookie",
    ] {
        assert!(user_defaults::looks_secret(key), "{key}");
    }
    for key in ["theme", "launchCount", "hasSeenOnboarding", "fontSize"] {
        assert!(!user_defaults::looks_secret(key), "{key}");
    }
}
