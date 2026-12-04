//! The preferences tools (`get_user_defaults`, `set_user_default`, `delete_user_default`) against
//! the scripted host and its fake device.

mod common;

use common::*;
use serde_json::{Value, json};
use tether_core::testing::FakeEvent;
use tether_core::tools::{ToolFailure, ToolOutput};
use tether_core::user_defaults::DomainKind;

const NOTES: &str = "com.example.Notes";
const GROUP: &str = "group.com.example.Notes";

/// A host whose Notes app has saved preferences in its own domain and in an app group.
fn harness() -> Harness {
    let h = Harness::new(vec![]);
    h.phone().add_user_defaults(
        NOTES,
        NOTES,
        DomainKind::App,
        json!({"theme": "dark", "launches": 12, "ratio": 2.0, "tour": false}),
    );
    h.phone().add_user_defaults(
        NOTES,
        GROUP,
        DomainKind::AppGroup,
        json!({"token": "abc", "since": {"$date": "2024-05-06T07:08:09Z"}}),
    );
    h
}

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

/// The JSON document after the sentence of a `get_user_defaults` answer.
fn document(text: &str) -> Value {
    let start = text.find('{').expect("a JSON document");
    serde_json::from_str(&text[start..]).unwrap()
}

fn changes(h: &Harness) -> Vec<FakeEvent> {
    h.phone()
        .events()
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                FakeEvent::UserDefaultSet(..) | FakeEvent::UserDefaultRemoved(..)
            )
        })
        .collect()
}

// MARK: get_user_defaults

#[tokio::test]
async fn reading_an_app_shows_its_own_domain_and_its_groups_with_their_values() {
    let h = harness();
    let text = h
        .text("get_user_defaults", json!({"bundle_id": NOTES}))
        .await;
    assert!(
        text.starts_with(&format!(
            "{NOTES} on Fake iPhone has 6 saved preferences in 2 domains."
        )),
        "{text}"
    );
    let domains = document(&text);
    let domains = domains["domains"].as_array().unwrap();
    assert_eq!(domains[0]["domain"], NOTES);
    assert_eq!(domains[0]["kind"], "app");
    assert_eq!(domains[0]["values"]["theme"], "dark");
    assert_eq!(domains[0]["values"]["launches"], 12);
    assert_eq!(domains[1]["domain"], GROUP);
    assert_eq!(domains[1]["kind"], "app-group");
    assert_eq!(
        domains[1]["values"]["since"],
        json!({"$date": "2024-05-06T07:08:09Z"})
    );
    // A real keeps its fraction in the text, so the agent can tell it from an integer.
    assert!(text.contains("\"ratio\": 2.0"), "{text}");
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn reading_can_name_one_domain_or_one_key() {
    let h = harness();
    let group = h
        .text(
            "get_user_defaults",
            json!({"bundle_id": NOTES, "domain": GROUP}),
        )
        .await;
    assert!(group.contains("in 1 domain."), "{group}");
    assert_eq!(document(&group)["domains"][0]["values"]["token"], "abc");

    let one = h
        .text(
            "get_user_defaults",
            json!({"bundle_id": NOTES, "key": "token"}),
        )
        .await;
    let domains = document(&one);
    // The key is in the group only; the app's own domain shows none.
    assert_eq!(domains["domains"][0]["values"], json!({}));
    assert_eq!(domains["domains"][1]["values"], json!({"token": "abc"}));

    let missing = h
        .text(
            "get_user_defaults",
            json!({"bundle_id": NOTES, "key": "nope"}),
        )
        .await;
    assert!(
        missing.contains("has no preference \"nope\"")
            && missing.contains(&format!("looked in {NOTES}, {GROUP}")),
        "{missing}"
    );
}

#[tokio::test]
async fn an_unknown_domain_or_app_is_a_sentence() {
    let h = harness();
    let domain = failure(
        h.call(
            "get_user_defaults",
            json!({"bundle_id": NOTES, "domain": "com.apple.springboard"}),
        )
        .await,
    );
    assert!(
        domain.contains("is not one of this app's preference domains"),
        "{domain}"
    );
    assert!(domain.contains(GROUP), "{domain}");
    let app = failure(
        h.call(
            "get_user_defaults",
            json!({"bundle_id": "com.example.Missing"}),
        )
        .await,
    );
    assert!(app.contains("is not installed"), "{app}");
}

#[tokio::test]
async fn an_app_that_saved_nothing_has_no_preferences_to_show() {
    let h = Harness::new(vec![]);
    let text = h
        .text("get_user_defaults", json!({"bundle_id": NOTES}))
        .await;
    assert!(
        text.contains("has 0 saved preferences in 0 domains."),
        "{text}"
    );
}

// MARK: set_user_default

#[tokio::test]
async fn a_write_saves_the_value_and_says_what_it_was_and_about_relaunching() {
    let h = harness();
    let text = h
        .text(
            "set_user_default",
            json!({"bundle_id": NOTES, "key": "theme", "value": "light"}),
        )
        .await;
    assert!(
        text.starts_with(&format!(
            "Saved theme = \"light\" (string) in the app's own preferences ({NOTES}) of {NOTES} on Fake iPhone. It was \"dark\" (string)."
        )),
        "{text}"
    );
    assert!(text.contains("launch_app with terminate_running"), "{text}");
    assert_eq!(
        h.phone().user_default_now(NOTES, NOTES, "theme"),
        Some(json!("light"))
    );
    assert_eq!(
        changes(&h),
        vec![FakeEvent::UserDefaultSet(
            NOTES.into(),
            NOTES.into(),
            "theme".into(),
            json!("light")
        )]
    );
    assert!(
        h.approvals.asked_titles().is_empty(),
        "no approval is asked"
    );
}

#[tokio::test]
async fn a_new_key_was_not_set_before_and_a_type_replaces_the_old_one() {
    let h = harness();
    let created = h
        .text(
            "set_user_default",
            json!({"bundle_id": NOTES, "key": "fresh", "value": true}),
        )
        .await;
    assert!(created.contains("It was not set."), "{created}");

    let changed = h
        .text(
            "set_user_default",
            json!({"bundle_id": NOTES, "key": "launches", "value": "twelve"}),
        )
        .await;
    assert!(changed.contains("It was 12 (integer)."), "{changed}");
    assert_eq!(
        h.phone().user_default_now(NOTES, NOTES, "launches"),
        Some(json!("twelve"))
    );
}

#[tokio::test]
async fn dates_data_and_reals_are_saved_as_the_type_asked_for() {
    let h = harness();
    h.text(
        "set_user_default",
        json!({"bundle_id": NOTES, "key": "when", "value": "2025-01-02T03:04:05Z", "type": "date"}),
    )
    .await;
    h.text(
        "set_user_default",
        json!({"bundle_id": NOTES, "key": "blob", "value": "SGVsbG8=", "type": "data"}),
    )
    .await;
    h.text(
        "set_user_default",
        json!({"bundle_id": NOTES, "key": "scale", "value": 3, "type": "real"}),
    )
    .await;
    h.text(
        "set_user_default",
        json!({"bundle_id": NOTES, "key": "tree", "value": {"a": [1, {"$data": "SGk="}]}}),
    )
    .await;
    let now = |key: &str| h.phone().user_default_now(NOTES, NOTES, key).unwrap();
    assert_eq!(now("when"), json!({"$date": "2025-01-02T03:04:05Z"}));
    assert_eq!(now("blob"), json!({"$data": "SGVsbG8="}));
    assert_eq!(now("scale").to_string(), "3.0");
    assert_eq!(now("tree"), json!({"a": [1, {"$data": "SGk="}]}));
}

#[tokio::test]
async fn a_write_can_go_to_an_app_group() {
    let h = harness();
    let text = h
        .text(
            "set_user_default",
            json!({"bundle_id": NOTES, "domain": GROUP, "key": "token", "value": "xyz"}),
        )
        .await;
    assert!(
        text.contains(&format!("in the app group {GROUP}")),
        "{text}"
    );
    assert!(text.contains("It was \"abc\""), "{text}");
    assert_eq!(
        h.phone().user_default_now(NOTES, GROUP, "token"),
        Some(json!("xyz"))
    );
    assert_eq!(h.phone().user_default_now(NOTES, NOTES, "token"), None);
}

#[tokio::test]
async fn a_bad_write_is_refused_before_the_device_is_asked() {
    let h = harness();
    let set = |args: Value| {
        let mut base = json!({"bundle_id": NOTES, "key": "k"});
        base.as_object_mut()
            .unwrap()
            .extend(args.as_object().unwrap().clone());
        base
    };
    assert!(
        invalid(h.call("set_user_default", set(json!({}))).await).contains("delete_user_default")
    );
    assert!(
        invalid(
            h.call("set_user_default", set(json!({"value": null})))
                .await
        )
        .contains("delete_user_default")
    );
    assert!(
        invalid(
            h.call("set_user_default", set(json!({"value": {"a": [null]}})))
                .await
        )
        .contains("\"a[0]\"")
    );
    assert!(
        invalid(
            h.call(
                "set_user_default",
                set(json!({"value": "soon", "type": "date"}))
            )
            .await
        )
        .contains("ISO 8601")
    );
    assert!(
        invalid(
            h.call(
                "set_user_default",
                set(json!({"value": 1, "type": "colour"}))
            )
            .await
        )
        .contains("one of")
    );
    assert!(
        invalid(
            h.call("set_user_default", json!({"bundle_id": NOTES, "value": 1}))
                .await
        )
        .contains("\"key\" is required")
    );
    assert!(changes(&h).is_empty());
}

// MARK: delete_user_default

#[tokio::test]
async fn a_delete_removes_the_key_and_says_what_it_was() {
    let h = harness();
    let text = h
        .text(
            "delete_user_default",
            json!({"bundle_id": NOTES, "key": "theme"}),
        )
        .await;
    assert!(
        text.starts_with(&format!(
            "Deleted theme from the app's own preferences ({NOTES}) of {NOTES} on Fake iPhone. It was \"dark\" (string); set_user_default puts it back."
        )),
        "{text}"
    );
    assert_eq!(h.phone().user_default_now(NOTES, NOTES, "theme"), None);
    assert_eq!(
        changes(&h),
        vec![FakeEvent::UserDefaultRemoved(
            NOTES.into(),
            NOTES.into(),
            "theme".into()
        )]
    );
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn deleting_a_key_that_is_not_set_changes_nothing_and_says_so() {
    let h = harness();
    let text = h
        .text(
            "delete_user_default",
            json!({"bundle_id": NOTES, "key": "nope"}),
        )
        .await;
    assert!(text.contains("nope was not set"), "{text}");
    assert!(text.contains("nothing to delete"), "{text}");
    assert!(changes(&h).is_empty());
}

#[tokio::test]
async fn a_delete_can_go_to_an_app_group() {
    let h = harness();
    h.text(
        "delete_user_default",
        json!({"bundle_id": NOTES, "domain": GROUP, "key": "token"}),
    )
    .await;
    assert_eq!(h.phone().user_default_now(NOTES, GROUP, "token"), None);
    assert_eq!(
        h.phone().user_default_now(NOTES, NOTES, "theme"),
        Some(json!("dark"))
    );
}

// MARK: Devices that cannot

#[tokio::test]
async fn a_device_that_cannot_says_so_for_all_three_tools() {
    let h = harness();
    h.phone().set_app_actions_supported(false);
    for (tool, args) in [
        ("get_user_defaults", json!({"bundle_id": NOTES})),
        (
            "set_user_default",
            json!({"bundle_id": NOTES, "key": "k", "value": 1}),
        ),
        (
            "delete_user_default",
            json!({"bundle_id": NOTES, "key": "k"}),
        ),
    ] {
        assert_eq!(
            failure(h.call(tool, args).await),
            "An app's preferences can be read and changed on simulators only, and Fake iPhone does not support it.",
            "{tool}"
        );
    }
}

// MARK: Activity

#[tokio::test]
async fn the_activity_feed_names_the_app_and_the_key() {
    let h = harness();
    h.text("get_user_defaults", json!({"bundle_id": NOTES}))
        .await;
    h.text(
        "set_user_default",
        json!({"bundle_id": NOTES, "key": "theme", "value": "light"}),
    )
    .await;
    h.text(
        "delete_user_default",
        json!({"bundle_id": NOTES, "key": "theme"}),
    )
    .await;
    let summaries: Vec<String> = h.feed.finished().into_iter().map(|a| a.summary).collect();
    for expected in [
        format!("Read the preferences of {NOTES}"),
        format!("Save theme in {NOTES}"),
        format!("Delete theme from {NOTES}"),
    ] {
        assert!(summaries.contains(&expected), "{expected} in {summaries:?}");
    }
}
