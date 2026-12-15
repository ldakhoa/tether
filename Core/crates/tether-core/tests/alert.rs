//! `get_alert` and `handle_alert` against a scripted prompt host.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::json;
use tether_core::host::{ActivityOutcome, ApprovalDecision};
use tether_core::model::{DeviceKind, DevicePlatform};
use tether_core::prompts::fake::FakePromptHost;
use tether_core::prompts::*;
use tether_core::testing::sample_devices;
use tether_core::tools::{Tool, ToolFailure};

const DEVICE: &str = "FAKE-IPHONE";

fn button(label: &str, role: &str) -> PromptButton {
    PromptButton {
        label: label.into(),
        role: role.into(),
        enabled: true,
    }
}

fn location() -> Prompt {
    Prompt {
        kind: "permission".into(),
        permission: Some("location".into()),
        app: Some("Fixture".into()),
        title: Some("Allow “Fixture” to use your location?".into()),
        message: Some("Your location shows nearby places.".into()),
        buttons: vec![
            button("Allow Once", "allowOnce"),
            button("Allow While Using App", "allowWhileUsing"),
            button("Don't Allow", "dontAllow"),
        ],
        needs_person: false,
    }
}

fn for_the_person(kind: &str) -> Prompt {
    Prompt {
        kind: kind.into(),
        permission: None,
        app: None,
        title: None,
        message: None,
        buttons: vec![button("Cancel", "cancel")],
        needs_person: true,
    }
}

fn failure(result: Result<tether_core::tools::ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

struct Setup {
    h: Harness,
    prompts: Arc<FakePromptHost>,
}

fn setup() -> Setup {
    let prompts = Arc::new(FakePromptHost::default());
    let host = prompts.clone();
    let h = Harness::with(vec![Some(ApprovalDecision::Deny)], move |t| {
        t.prompts = Some(host)
    });
    Setup { h, prompts }
}

#[tokio::test]
async fn the_tools_are_listed_only_with_a_prompt_host_and_a_known_device() {
    let s = setup();
    for tool in [Tool::GetAlert, Tool::HandleAlert] {
        assert!(s.h.host.offers(tool));
        assert!(s.h.session.offered_tools().await.contains(&tool));
    }
    let plain = Harness::new(vec![]);
    assert!(!plain.host.offers(Tool::GetAlert) && !plain.host.offers(Tool::HandleAlert));
    assert!(
        !plain
            .session
            .offered_tools()
            .await
            .contains(&Tool::GetAlert)
    );
    assert_eq!(
        failure(plain.call("get_alert", json!({})).await),
        "Reading and answering alerts is not available in this build of Tether."
    );

    s.h.backend.set_devices(vec![]);
    let listed = s.h.session.offered_tools().await;
    assert!(!listed.contains(&Tool::GetAlert) && !listed.contains(&Tool::HandleAlert));
    assert!(listed.contains(&Tool::Tap));
}

#[tokio::test]
async fn android_emulators_and_physical_devices_can_read_and_answer_permission_prompts() {
    for kind in [DeviceKind::Emulator, DeviceKind::Physical] {
        let s = setup();
        let mut pixel = sample_devices("fake").remove(0);
        pixel.id = "FAKE-PIXEL".into();
        pixel.name = "Fake Pixel".into();
        pixel.platform = DevicePlatform::Android;
        pixel.kind = kind;
        s.h.backend.set_devices(vec![pixel]);
        let listed = s.h.session.offered_tools().await;
        assert!(listed.contains(&Tool::GetAlert) && listed.contains(&Tool::HandleAlert));

        let mut prompt = location();
        prompt.title = Some("Allow Fixture to access this device’s location?".into());
        prompt.buttons = vec![
            button("While using the app", "allowWhileUsing"),
            button("Only this time", "allowOnce"),
            button("Don’t allow", "dontAllow"),
        ];
        for (action, label) in [
            ("accept", "While using the app"),
            ("dismiss", "Don’t allow"),
        ] {
            s.prompts.show("FAKE-PIXEL", prompt.clone());
            let text = s.h.text("get_alert", json!({})).await;
            assert!(text.contains("Fake Pixel") && text.contains("Only this time"));
            let text = s.h.text("handle_alert", json!({"action": action})).await;
            assert!(text.contains(label) && text.contains("The prompt is gone."));
        }
        let none = s.h.text("get_alert", json!({})).await;
        assert!(none.contains("No system permission prompt") && none.contains("describe_ui"));
        assert_eq!(
            failure(s.h.call("handle_alert", json!({"action":"accept"})).await),
            none
        );
        assert!(s.h.approvals.asked_titles().is_empty());
    }
}

#[tokio::test]
async fn get_alert_describes_the_prompt() {
    let s = setup();
    s.prompts.show(DEVICE, location());
    let text = s.h.text("get_alert", json!({})).await;
    assert_eq!(
        text,
        "The location permission prompt for \"Fixture\" on Fake iPhone.\n\
         kind: permission\n\
         permission: location\n\
         app: Fixture\n\
         title: Allow “Fixture” to use your location?\n\
         message: Your location shows nearby places.\n\
         buttons:\n\
         - \"Allow Once\" (role allowOnce)\n\
         - \"Allow While Using App\" (role allowWhileUsing)\n\
         - \"Don't Allow\" (role dontAllow)\n\
         needs_person: false\n\
         Answer it with handle_alert: action accept, dismiss, a button role or a button label."
    );
    // Reading changes nothing and asks nobody.
    assert!(s.prompts.answers().is_empty());
    assert!(s.h.approvals.asked_titles().is_empty());
    let activity = s.h.feed.finished();
    assert_eq!(activity[0].summary, "Read the alert: Location");
}

#[tokio::test]
async fn get_alert_says_plainly_when_nothing_is_on_screen() {
    let s = setup();
    let output = s.h.call("get_alert", json!({})).await.unwrap();
    assert!(!output.is_error);
    assert_eq!(
        output.joined_text(),
        "No prompt or alert is on screen on Fake iPhone."
    );
}

#[tokio::test]
async fn get_alert_flags_a_prompt_for_the_person() {
    let s = setup();
    s.prompts.show(DEVICE, for_the_person("passcode"));
    let text = s.h.text("get_alert", json!({})).await;
    assert!(text.contains("needs_person: true"), "{text}");
    assert!(
        text.contains("handle_alert will refuse it") && text.contains("request_user"),
        "{text}"
    );
}

#[tokio::test]
async fn handle_alert_taps_the_button_and_the_activity_says_which() {
    let s = setup();
    s.prompts.show(DEVICE, location());
    let text =
        s.h.text("handle_alert", json!({"action": "allowOnce"}))
            .await;
    assert_eq!(
        text,
        "Answered the location permission prompt for \"Fixture\" on Fake iPhone by tapping \"Allow Once\" (role allowOnce). The prompt is gone."
    );
    assert_eq!(s.prompts.answers(), [(DEVICE.into(), "allowOnce".into())]);
    // A tap needs no approval.
    assert!(s.h.approvals.asked_titles().is_empty());
    let activity = s.h.feed.finished();
    let line = activity.last().unwrap();
    assert_eq!(line.summary, "Answered “Allow Once” on Location");
    assert_eq!(line.outcome, ActivityOutcome::Succeeded);
    assert_eq!(line.tool, "handle_alert");
    assert_eq!(line.device_id.as_deref(), Some(DEVICE));
    // The screen is clear now.
    assert_eq!(
        s.h.text("get_alert", json!({})).await,
        "No prompt or alert is on screen on Fake iPhone."
    );
}

#[tokio::test]
async fn accept_dismiss_a_role_and_a_label_reach_the_host_as_written() {
    let s = setup();
    for (action, tapped) in [
        ("accept", "Allow Once"),
        ("dismiss", "Don't Allow"),
        ("allowWhileUsing", "Allow While Using App"),
        (" allow while using app ", "Allow While Using App"),
    ] {
        s.prompts.show(DEVICE, location());
        let text = s.h.text("handle_alert", json!({"action": action})).await;
        assert!(text.contains(&format!("tapping \"{tapped}\"")), "{text}");
    }
    let sent: Vec<String> = s.prompts.answers().into_iter().map(|(_, c)| c).collect();
    assert_eq!(
        sent,
        [
            "accept",
            "dismiss",
            "allowWhileUsing",
            "allow while using app"
        ]
    );
}

#[tokio::test]
async fn a_second_prompt_is_reported_with_the_answer() {
    let s = setup();
    s.prompts.show(DEVICE, location());
    let mut next = location();
    next.permission = Some("contacts".into());
    next.title = Some("Share contacts?".into());
    s.prompts.then_show(DEVICE, next);
    let text = s.h.text("handle_alert", json!({"action": "accept"})).await;
    assert!(text.contains("Another prompt showed next:"), "{text}");
    assert!(text.contains("permission: contacts"), "{text}");
    assert!(!text.contains("The prompt is gone."), "{text}");
}

#[tokio::test]
async fn a_prompt_for_the_person_is_never_answered_even_by_a_careless_host() {
    let s = setup();
    s.prompts.be_careless();
    for kind in ["biometric", "passcode", "appleAccount", "purchase"] {
        s.prompts.show(DEVICE, for_the_person(kind));
        let message = failure(s.h.call("handle_alert", json!({"action": "cancel"})).await);
        assert!(
            message.contains("needs the person holding the device")
                && message.contains("request_user")
                && message.contains("does not answer it for them"),
            "{kind}: {message}"
        );
    }
    // Nothing reached the host's answer, so its own refusal never had to hold.
    assert!(s.prompts.answers().is_empty());
    let activity = s.h.feed.finished();
    assert!(
        activity
            .iter()
            .all(|a| matches!(a.outcome, ActivityOutcome::Failed(_)))
    );
}

#[tokio::test]
async fn a_prompt_that_turns_into_one_for_the_person_is_refused_by_the_host() {
    // The screen changes between the tool's read and the host's: the host refuses, and the
    // refusal is worded the same way.
    let h = Harness::with(vec![], |t| {
        t.prompts = Some(Arc::new(Failing(PromptError::NeedsPerson(for_the_person(
            "biometric",
        )))))
    });
    let message = failure(h.call("handle_alert", json!({"action": "accept"})).await);
    assert!(
        message.contains("Face ID or Touch ID scan") && message.contains("request_user"),
        "{message}"
    );
}

#[tokio::test]
async fn each_error_says_what_to_do_next() {
    let s = setup();
    // No prompt.
    let message = failure(s.h.call("handle_alert", json!({"action": "accept"})).await);
    assert_eq!(
        message,
        "No prompt or alert is on screen on Fake iPhone. get_alert reads the current one and describe_ui shows the whole screen."
    );
    assert!(s.prompts.answers().is_empty());

    // No button fits: the buttons are listed.
    s.prompts.show(DEVICE, location());
    let message = failure(s.h.call("handle_alert", json!({"action": "Save"})).await);
    assert!(
        message.contains("No button of the location permission prompt for \"Fixture\" fits \"Save\"")
            && message.contains(
                "Buttons: \"Allow Once\" (role allowOnce), \"Allow While Using App\" (role allowWhileUsing), \"Don't Allow\" (role dontAllow)."
            ),
        "{message}"
    );

    // Ambiguous, as the host reports it.
    s.prompts.fail(None);
    let ambiguous = PromptError::Ambiguous {
        choice: "accept".into(),
        prompt: location(),
    };
    let still = PromptError::StillShowing(location());
    // `current` must succeed and `answer` fail: use a host that does exactly that.
    for (error, expected) in [
        (
            ambiguous,
            "More than one button of the location permission prompt for \"Fixture\" could be \"accept\". Buttons: ",
        ),
        (
            still,
            "The location permission prompt for \"Fixture\" on Fake iPhone is still on screen after the tap. Call get_alert",
        ),
    ] {
        let h = Harness::with(vec![], {
            let error = error.clone();
            move |t| t.prompts = Some(Arc::new(Failing(error)))
        });
        let message = failure(h.call("handle_alert", json!({"action": "accept"})).await);
        assert!(message.starts_with(expected), "{message}");
    }

    // The host failing is passed on as it words it.
    s.prompts
        .fail(Some(PromptError::Failed("The device is locked.".into())));
    assert_eq!(
        failure(s.h.call("get_alert", json!({})).await),
        "The device is locked."
    );
    s.prompts.fail(Some(PromptError::Cancelled));
    assert!(matches!(
        s.h.call("get_alert", json!({})).await,
        Err(ToolFailure::Cancelled)
    ));
}

/// Shows a prompt, then fails the answer with `error`.
struct Failing(PromptError);

#[async_trait::async_trait]
impl PromptHost for Failing {
    async fn current(&self, _: &str) -> PromptResult<Option<Prompt>> {
        Ok(Some(location()))
    }
    async fn answer(&self, _: &str, _: &str) -> PromptResult<PromptAnswer> {
        Err(self.0.clone())
    }
}

#[tokio::test]
async fn arguments_are_checked_before_the_host_is_asked() {
    let s = setup();
    for args in [
        json!({}),
        json!({"action": ""}),
        json!({"action": "  "}),
        json!({"action": 1}),
    ] {
        match s.h.call("handle_alert", args).await {
            Err(ToolFailure::Invalid(message)) => {
                assert!(message.starts_with("handle_alert: \"action\""), "{message}")
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(s.prompts.reads(), 0);
}

#[tokio::test]
async fn handle_alert_works_as_a_batch_step() {
    let s = setup();
    s.prompts.show(DEVICE, location());
    let text =
        s.h.text(
            "batch",
            json!({"steps": [
                {"tool": "handle_alert", "arguments": {"action": "dismiss"}},
                {"tool": "get_alert"},
            ]}),
        )
        .await;
    assert!(text.contains("Step 1 (handle_alert): Answered"), "{text}");
    assert!(
        text.contains("Step 2 (get_alert): No prompt or alert is on screen"),
        "{text}"
    );
}

#[test]
fn the_catalog_describes_the_tools() {
    assert_eq!(Tool::GetAlert.name(), "get_alert");
    assert_eq!(Tool::HandleAlert.name(), "handle_alert");
    assert!(Tool::GetAlert.annotations().read_only);
    assert!(!Tool::HandleAlert.annotations().read_only);
    // Answering is a tap: it takes the device's turn and needs no approval.
    assert!(Tool::HandleAlert.is_serialized() && !Tool::GetAlert.is_serialized());
    assert!(!Tool::HandleAlert.needs_approval() && !Tool::GetAlert.needs_approval());
    let schema = serde_json::Value::Object(Tool::HandleAlert.input_schema());
    assert_eq!(schema["required"], json!(["action"]));
    assert_eq!(schema["properties"]["device"]["type"], "string");
    for tool in [Tool::GetAlert, Tool::HandleAlert] {
        let description = tool.description();
        for word in [
            "needs_person",
            "request_user",
            "permission prompt",
            "Android",
        ] {
            assert!(description.contains(word), "{}: {word}", tool.name());
        }
    }
    assert!(Tool::GetAlert.description().contains("coordinates"));
    assert!(Tool::HandleAlert.description().contains("coordinates"));
}
