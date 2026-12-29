//! A person uses the device an agent works on, with no sessions keeping them apart. A tap at
//! coordinates the agent took from an older screen is refused: something else may be there now.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::Harness;
use serde_json::{Value, json};
use tether_core::host::AgentClient;
use tether_core::model::{Rect, TouchPhase, UiElement};
use tether_core::testing::FakeSession;
use tether_core::tools::remote::RemoteTools;
use tether_core::tools::{ToolFailure, ToolOutput, ToolSession};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

const DEVICE: &str = "FAKE-IPHONE";

/// A page whose one button is always in the same place.
fn page(button: &str) -> UiElement {
    UiElement::new("Application", Rect::new(0., 0., 393., 852.)).children(vec![
        UiElement::new("Button", Rect::new(0., 600., 393., 50.)).label(button),
    ])
}

fn phone() -> (Harness, Arc<FakeSession>) {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(page("Next"));
    (h, phone)
}

fn taps(phone: &FakeSession) -> usize {
    phone
        .touches()
        .iter()
        .filter(|(phase, _)| *phase == TouchPhase::Began)
        .count()
}

fn at_the_button(mut more: Value) -> Value {
    more["device"] = json!(DEVICE);
    more["x"] = json!(196);
    more["y"] = json!(625);
    more
}

fn assert_refused(result: Result<ToolOutput, ToolFailure>) {
    let Err(ToolFailure::Failed(message)) = result else {
        panic!("the tap was not refused: {result:?}");
    };
    assert!(message.starts_with("screen_changed: "), "{message}");
}

#[tokio::test(start_paused = true)]
async fn coordinates_from_before_a_persons_touch_are_refused_until_the_agent_looks_again() {
    let looks = [
        ("describe_ui", json!({"device": DEVICE})),
        ("screenshot", json!({"device": DEVICE})),
        (
            "run_steps",
            json!({"device": DEVICE, "commands": "wait \"Pay\""}),
        ),
    ];
    for tool in ["tap", "double_tap", "long_press"] {
        for (look, arguments) in &looks {
            let (h, phone) = phone();
            h.text("screenshot", json!({"device": DEVICE})).await;
            phone.person_opens(page("Pay"));
            assert_refused(h.call(tool, at_the_button(json!({}))).await);
            // Asking again changes nothing: the agent still has not seen the screen.
            assert_refused(h.call(tool, at_the_button(json!({}))).await);
            assert_eq!(taps(&phone), 0, "{tool}");

            h.text(look, arguments.clone()).await;
            h.call(tool, at_the_button(json!({}))).await.unwrap();
            assert!(taps(&phone) > 0, "{tool} after {look}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_tap_that_waited_its_turn_is_refused_when_a_person_touched_the_device_meanwhile() {
    let (h, phone) = phone();
    let second = ToolSession::new(h.host.clone(), AgentClient::new("Second Agent"));
    let screenshot = json!({"device": DEVICE});
    second
        .call("screenshot", screenshot.as_object().unwrap())
        .await
        .unwrap();
    let tap = at_the_button(json!({}));
    let (_, queued, ()) = tokio::join!(
        h.call(
            "batch",
            json!({"device": DEVICE, "steps": [
                {"tool": "tap", "label": "Later", "when": {"label": "Later", "timeout_ms": 2000}},
            ]}),
        ),
        async {
            sleep(Duration::from_millis(50)).await;
            second.call("tap", tap.as_object().unwrap()).await
        },
        async {
            sleep(Duration::from_millis(500)).await;
            phone.person_opens(page("Pay"));
            // Another agent's look says nothing about what this one saw.
            h.text("screenshot", json!({"device": DEVICE})).await;
        },
    );
    assert_refused(queued);
    assert_eq!(taps(&phone), 0);
}

#[tokio::test(start_paused = true)]
async fn a_batch_stops_at_coordinates_once_a_person_touched_the_device() {
    let (h, phone) = phone();
    h.text("screenshot", json!({"device": DEVICE})).await;
    let (batch, ()) = tokio::join!(
        h.call(
            "batch",
            json!({"device": DEVICE, "steps": [
                {"tool": "tap", "x": 196, "y": 625},
                {"tool": "tap", "label": "Later", "when": {"label": "Later", "timeout_ms": 2000}},
                {"tool": "tap", "x": 196, "y": 625},
            ]}),
        ),
        async {
            sleep(Duration::from_millis(1000)).await;
            phone.person_opens(page("Pay"));
        },
    );
    let text = match batch {
        Ok(output) => output.joined_text(),
        Err(error) => error.to_string(),
    };
    assert!(text.contains("screen_changed: "), "{text}");
    assert_eq!(taps(&phone), 1);
}

#[tokio::test(start_paused = true)]
async fn an_agents_own_input_leaves_its_coordinates_alone() {
    let (h, phone) = phone();
    h.text("screenshot", json!({"device": DEVICE})).await;
    for _ in 0..3 {
        h.call("tap", at_the_button(json!({}))).await.unwrap();
    }
    assert_eq!(taps(&phone), 3);
}

#[tokio::test(start_paused = true)]
async fn a_new_connection_goes_by_the_last_look_any_agent_took() {
    let (h, phone) = phone();
    // Each `tether` command is a connection of its own.
    let connection = || ToolSession::new(h.host.clone(), AgentClient::new("tether"));
    let device = json!({"device": DEVICE});
    let tap = at_the_button(json!({}));
    // Nobody looked yet, so there is no screen the coordinates could be older than.
    phone.person_opens(page("Next"));
    connection()
        .call("tap", tap.as_object().unwrap())
        .await
        .unwrap();
    connection()
        .call("screenshot", device.as_object().unwrap())
        .await
        .unwrap();
    phone.person_opens(page("Pay"));
    assert_refused(connection().call("tap", tap.as_object().unwrap()).await);
    assert_eq!(taps(&phone), 1);
}

#[tokio::test(start_paused = true)]
async fn an_element_is_found_again_after_a_persons_touch() {
    let (h, phone) = phone();
    h.text("describe_ui", json!({"device": DEVICE, "refs": true}))
        .await;
    phone.person_opens(page("Next"));
    h.call("tap", json!({"device": DEVICE, "label": "Next"}))
        .await
        .unwrap();
    h.call("tap", json!({"device": DEVICE, "ref": "@e1"}))
        .await
        .unwrap();
    assert_eq!(taps(&phone), 2);
}

#[tokio::test(start_paused = true)]
async fn a_frame_a_person_watches_counts_as_a_look_for_that_viewer_only() {
    let (h, phone) = phone();
    let viewer = ToolSession::new(h.host.clone(), AgentClient::new("tether watch"));
    let device = json!({"device": DEVICE});
    let tap = at_the_button(json!({}));
    h.text("screenshot", device.clone()).await;
    phone.person_opens(page("Pay"));
    assert_refused(viewer.call("tap", tap.as_object().unwrap()).await);
    viewer
        .call("watch_frame", device.as_object().unwrap())
        .await
        .unwrap();
    viewer.call("tap", tap.as_object().unwrap()).await.unwrap();
    assert_eq!(taps(&phone), 1);

    // No agent has seen the frames of someone's viewer.
    let other = ToolSession::new(h.host.clone(), AgentClient::new("tether"));
    assert_refused(other.call("tap", tap.as_object().unwrap()).await);
    assert_refused(h.call("tap", tap).await);
    assert_eq!(taps(&phone), 1);
}

#[tokio::test(start_paused = true)]
async fn the_screen_a_batch_returns_counts_as_a_look() {
    let steps = [
        // Skipped, as its `when` does not hold.
        json!({"tool": "tap", "label": "Later", "when": {"label": "Later"}}),
        // Repeated until its condition holds, which it does already.
        json!({"tool": "tap", "label": "Pay", "repeat_until": {"label": "Pay", "max_times": 2}}),
        // Stopped, as the tap changes nothing.
        json!({"tool": "tap", "label": "Pay",
            "repeat_until": {"label": "Later", "max_times": 2}}),
    ];
    for step in steps {
        let (h, phone) = phone();
        h.text("screenshot", json!({"device": DEVICE})).await;
        phone.person_opens(page("Pay"));
        assert_refused(h.call("tap", at_the_button(json!({}))).await);
        let batch = h
            .call(
                "batch",
                json!({"device": DEVICE, "return_ui": true, "steps": [step]}),
            )
            .await
            .unwrap()
            .joined_text();
        assert!(batch.contains("Pay"), "{batch}");
        let before = taps(&phone);
        h.call("tap", at_the_button(json!({}))).await.unwrap();
        assert_eq!(taps(&phone), before + 1, "{step}");

        // Without the screen, the agent has seen nothing new.
        phone.person_opens(page("Pay"));
        let _ = h
            .call("batch", json!({"device": DEVICE, "steps": [step]}))
            .await;
        assert_refused(h.call("tap", at_the_button(json!({}))).await);
    }
}

#[tokio::test(start_paused = true)]
async fn a_tool_a_person_runs_from_a_paired_page_counts_as_their_use() {
    // The keyboard tools work on what the made-up phone has; the rest go by the same list.
    let calls = [
        ("open_url", json!({"url": "example://pay"})),
        ("hide_keyboard", json!({})),
        ("toggle_keyboard", json!({})),
    ];
    for (tool, arguments) in calls {
        let (h, phone) = phone();
        let page = RemoteTools::new(h.host.clone());
        phone.set_keyboard_up(true);
        h.text("screenshot", json!({"device": DEVICE})).await;
        page.call(
            AgentClient::new("Browser"),
            DEVICE,
            tool,
            &arguments.to_string(),
            Duration::from_secs(10),
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_refused(h.call("tap", at_the_button(json!({}))).await);
        assert_eq!(taps(&phone), 0, "{tool}");
    }
}
