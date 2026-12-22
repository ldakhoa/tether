//! A system alert over an app. While one is up, a simulator reports SpringBoard as the frontmost
//! process: the tree is the alert, and nothing of the app is in it. Where the app stays in the tree
//! and something else answers the hit test, the target counts as covered.

mod common;

use common::Harness;
use serde_json::{Value, json};
use tether_core::flow::browser::replay;
use tether_core::host::AgentClient;
use tether_core::model::{Rect, UiElement};
use tether_core::tools::{ToolFailure, ToolOutput, reach};
use tokio_util::sync::CancellationToken;

const DEVICE: &str = "FAKE-IPHONE";
const SCREEN: Rect = Rect::new(0.0, 0.0, 402.0, 874.0);

fn app_button() -> UiElement {
    UiElement::new("Button", Rect::new(10.0, 100.0, 100.0, 50.0))
        .label("Continue")
        .identifier("continue")
}

fn app() -> UiElement {
    UiElement::new("Application", SCREEN)
        .label("Fixture")
        .children(vec![app_button()])
}

fn title() -> UiElement {
    UiElement::new("StaticText", Rect::new(70.0, 330.0, 262.0, 44.0))
        .label("Allow “Fixture” to use your location?")
}

fn message() -> UiElement {
    UiElement::new("StaticText", Rect::new(70.0, 380.0, 262.0, 30.0))
        .label("Your location shows nearby places.")
}

fn refuse() -> UiElement {
    UiElement::new("Button", Rect::new(70.0, 440.0, 126.0, 48.0)).label("Don’t Allow")
}

fn allow() -> UiElement {
    UiElement::new("Button", Rect::new(206.0, 440.0, 126.0, 48.0)).label("Allow")
}

/// What the tree holds while the prompt is up.
fn alert() -> UiElement {
    UiElement::new("Application", SCREEN).children(vec![title(), message(), refuse(), allow()])
}

fn alert_hit(point: tether_core::model::Point) -> UiElement {
    [refuse(), allow()]
        .into_iter()
        .find(|button| button.frame.contains(point))
        .unwrap_or_else(|| UiElement::new("Group", SCREEN))
}

/// The app is read first, then the alert comes up.
async fn alerted() -> (Harness, Value) {
    let host = Harness::new(vec![]);
    host.phone().set_ui_tree(app());
    host.phone().set_hit_test(|_| Ok(Some(app_button())));
    let before = host
        .text("describe_ui", json!({"refs":true,"format":"json"}))
        .await;
    let before: Value = serde_json::from_str(&before).unwrap();
    host.phone().set_ui_tree(alert());
    host.phone()
        .set_hit_test(|point| Ok(Some(alert_hit(point))));
    (host, before)
}

fn failed(result: Result<ToolOutput, ToolFailure>) -> String {
    match result {
        Err(failure) => failure.to_string(),
        Ok(output) => {
            assert!(output.is_error, "{}", output.joined_text());
            output.joined_text()
        }
    }
}

#[tokio::test]
async fn the_alert_is_the_screen_an_agent_reads_and_its_buttons_tap_by_label() {
    let (host, _) = alerted().await;
    // What a hub hold's query_ui_tree runs.
    let tree = host
        .text("describe_ui", json!({"refs":true,"format":"json"}))
        .await;
    for shown in [
        "Allow “Fixture” to use your location?",
        "Your location shows nearby places.",
        "Don’t Allow",
        "Allow",
    ] {
        assert!(tree.contains(shown), "{shown}: {tree}");
    }
    assert!(!tree.contains("Continue"), "{tree}");
    let result = host.text("tap", json!({"label":"Allow"})).await;
    let point = &reach::receipt(&result).unwrap()["point"];
    assert_eq!(*point, json!([269.0, 464.0]));
}

#[tokio::test]
async fn an_element_behind_the_alert_is_never_reported_reached() {
    let (host, before) = alerted().await;
    for target in [
        json!({"label":"Continue"}),
        json!({"identifier":"continue"}),
        json!({"ref":before["elements"][0]["ref"]}),
    ] {
        let message = failed(host.call("tap", target.clone()).await);
        assert!(
            !message.contains("\"reach\":\"verified\""),
            "{target}: {message}"
        );
    }
    let asked = json!([{"role":"AXButton", "label":"Continue", "identifier":"continue",
        "frame":{"x":10,"y":100,"width":100,"height":50}}]);
    let answer: Value =
        serde_json::from_str(&host.text("describe_ui", json!({"reach":asked})).await).unwrap();
    assert_eq!(answer["results"][0]["state"], "missing");
    assert!(host.phone().touches().is_empty());
}

#[tokio::test]
async fn an_app_element_that_stays_in_the_tree_under_an_alert_reads_as_covered() {
    let host = Harness::new(vec![]);
    host.phone().set_ui_tree(app());
    host.phone()
        .set_hit_test(|_| Ok(Some(UiElement::new("Group", SCREEN))));
    let message = failed(host.call("tap", json!({"label":"Continue"})).await);
    assert_eq!(message, reach::COVERED);
    assert!(host.phone().touches().is_empty());
}

async fn step(host: &Harness, step: Value) -> Result<ToolOutput, ToolFailure> {
    replay(
        host.host.clone(),
        AgentClient::new("Browser"),
        DEVICE.into(),
        json!({"mode":"match","step":step}).to_string(),
        CancellationToken::new(),
        || true,
    )
    .await
}

#[tokio::test]
async fn a_replayed_step_answers_only_the_button_it_names() {
    let (host, _) = alerted().await;
    // The step for the app finds no element and answers nothing on the prompt.
    let blocked = step(&host, json!({"tap":{"id":"continue"}})).await.unwrap();
    let blocked: Value = serde_json::from_str(&blocked.joined_text()).unwrap();
    assert_eq!(blocked["status"], "failed", "{blocked}");
    assert!(host.phone().touches().is_empty());
    let answered = step(&host, json!({"tap":{"label":"Allow"}})).await.unwrap();
    let answered: Value = serde_json::from_str(&answered.joined_text()).unwrap();
    assert_eq!(answered["status"], "passed", "{answered}");
    assert_eq!(host.phone().touches().len(), 2);
}
