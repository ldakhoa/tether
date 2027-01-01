//! `run_on_devices`: text commands on several devices at the same time, each run as `run_steps`
//! does on its own device.
mod common;

use std::sync::Arc;

use common::Harness;
use serde_json::json;
use tether_core::model::{DeviceState, Rect, TouchPhase, UiElement};
use tether_core::testing::{FakeSession, sample_devices};
use tether_core::tools::{Content, ToolFailure};

fn page(title: &str, buttons: &[&str]) -> UiElement {
    let mut nodes = vec![
        UiElement::new("NavigationBar", Rect::new(0., 60., 402., 44.)).children(vec![
            UiElement::new("StaticText", Rect::new(150., 70., 100., 24.)).label(title),
        ]),
    ];
    for (index, label) in buttons.iter().enumerate() {
        let y = 200. + 60. * index as f64;
        nodes.push(UiElement::new("Button", Rect::new(25., y, 150., 40.)).label(*label));
    }
    UiElement::new("Application", Rect::new(0., 0., 402., 874.))
        .label("Example")
        .children(nodes)
}

fn taps(phone: &FakeSession) -> usize {
    phone
        .touches()
        .iter()
        .filter(|(phase, _)| *phase == TouchPhase::Began)
        .count()
}

/// An iPhone and an iPad, both booted, with the pages given.
fn two(iphone: UiElement, ipad: UiElement) -> (Harness, Arc<FakeSession>, Arc<FakeSession>) {
    let h = Harness::new(vec![]);
    let mut devices = sample_devices("fake");
    devices[1].state = DeviceState::Booted;
    h.backend.set_devices(devices);
    let (first, second) = (h.phone(), h.backend.fake_session("FAKE-IPAD").unwrap());
    first.set_ui_tree(iphone);
    second.set_ui_tree(ipad);
    (h, first, second)
}

fn blocks(content: &[Content]) -> Vec<&str> {
    content
        .iter()
        .map(|block| match block {
            Content::Text(text) => text.as_str(),
            Content::Image { .. } => panic!("no picture was asked for"),
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn shared_commands_run_on_every_device_and_each_screen_comes_back() {
    let (h, iphone, ipad) = two(page("Phone", &["Sign In"]), page("Tablet", &["Sign In"]));
    let output = h
        .call(
            "run_on_devices",
            json!({
                "devices": [{"device": "Fake iPhone"}, {"device": "FAKE-IPAD"}],
                "commands": "tap \"Sign In\"",
            }),
        )
        .await
        .unwrap();
    let texts = blocks(&output.content);
    assert!(!output.is_error, "{texts:?}");
    assert_eq!(
        texts[0],
        "Fake iPhone (FAKE-IPHONE): Ran 1 command\nFake iPad (FAKE-IPAD): Ran 1 command"
    );
    assert!(texts[1].starts_with("== Fake iPhone (FAKE-IPHONE), iOS 26.3\n1. tap"));
    assert!(texts[1].contains("\"Phone\"") && texts[1].contains("@e"));
    assert!(texts[2].starts_with("== Fake iPad (FAKE-IPAD), iPadOS 26.3\n1. tap"));
    assert!(texts[2].contains("\"Tablet\"") && !texts[2].contains("\"Phone\""));
    assert_eq!((taps(&iphone), taps(&ipad)), (1, 1));
    // One entry for the call, one for each device's run, and one for each command.
    let mut tools: Vec<_> = h.feed.finished().into_iter().map(|a| a.tool).collect();
    assert_eq!(tools.remove(0), "run_on_devices");
    tools.sort();
    assert_eq!(tools, ["run_steps", "run_steps", "tap", "tap"]);
}

#[tokio::test(start_paused = true)]
async fn a_device_gets_its_own_commands_and_its_failure_leaves_the_others_running() {
    let (h, iphone, ipad) = two(page("Phone", &["Sign In"]), page("Tablet", &["Log in"]));
    let output = h
        .call(
            "run_on_devices",
            json!({
                "devices": [
                    {"device": "FAKE-IPHONE", "commands": "tap \"Absent\""},
                    {"device": "FAKE-IPAD"},
                ],
                "commands": "tap \"Log in\"",
            }),
        )
        .await
        .unwrap();
    let texts = blocks(&output.content);
    assert!(output.is_error);
    assert!(
        texts[0].contains("(FAKE-IPHONE): Failed at line 1"),
        "{}",
        texts[0]
    );
    assert!(texts[0].contains("(FAKE-IPAD): Ran 1 command"));
    assert_eq!(output.summary.as_deref(), Some("Failed on 1 of 2 devices"));
    assert_eq!((taps(&iphone), taps(&ipad)), (0, 1));
}

/// Paused time stands still while a task has work, so the clock shows whether waits overlapped.
#[tokio::test(start_paused = true)]
async fn the_devices_run_at_the_same_time() {
    let (h, _, _) = two(page("Phone", &["Next"]), page("Tablet", &["Next"]));
    let began = tokio::time::Instant::now();
    let _ = h
        .call(
            "run_steps",
            json!({"device": "FAKE-IPHONE", "commands": "wait \"Absent\""}),
        )
        .await;
    let one = began.elapsed();
    assert!(!one.is_zero());
    let began = tokio::time::Instant::now();
    let output = h
        .call(
            "run_on_devices",
            json!({
                "devices": [{"device": "FAKE-IPHONE"}, {"device": "FAKE-IPAD"}],
                "commands": "wait \"Absent\"",
            }),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    assert!(began.elapsed() < one * 3 / 2, "{:?}", began.elapsed());
}

#[tokio::test(start_paused = true)]
async fn a_mistake_for_one_device_refuses_the_call_before_any_is_touched() {
    let (h, iphone, ipad) = two(page("Phone", &["Next"]), page("Tablet", &["Next"]));
    let both = json!([{"device": "FAKE-IPHONE"}, {"device": "FAKE-IPAD"}]);
    for (arguments, says) in [
        (json!({"commands": "back"}), "\"devices\" is required"),
        (
            json!({"devices": [{"device": "FAKE-IPHONE"}], "commands": "back"}),
            "2 to 8 devices",
        ),
        (json!({"devices": both}), "has no commands"),
        (
            json!({"devices": both, "commands": "tap @e1"}),
            "belongs to one device's screen",
        ),
        (
            json!({"devices": both, "commands": "fill @e2 \"hunter2\""}),
            "line 1 (fill @e2 (text hidden)) of the shared commands",
        ),
        (
            json!({"devices": both, "commands": "tap \"Next\"\ndone \"Yes\""}),
            "ends a goal",
        ),
        (
            json!({"devices": [
                {"device": "FAKE-IPHONE"},
                {"device": "FAKE-IPAD", "commands": "press the button"},
            ], "commands": "tap \"Next\""}),
            "(\"FAKE-IPAD\"): line 1",
        ),
        (
            json!({"devices": [{"device": "FAKE-IPHONE"}, {"device": "Fake iPhone"}],
                "commands": "tap \"Next\""}),
            "named twice",
        ),
        (
            json!({"devices": [{"device": "FAKE-IPHONE"}, {"device": "Nobody"}],
                "commands": "tap \"Next\""}),
            "Nothing was done",
        ),
    ] {
        let failure = h.call("run_on_devices", arguments).await.unwrap_err();
        assert!(!matches!(failure, ToolFailure::Cancelled));
        assert!(failure.to_string().contains(says), "{failure}");
        assert!(!failure.to_string().contains("hunter2"), "{failure}");
    }
    let mut devices = sample_devices("fake");
    devices[1].state = DeviceState::Shutdown;
    h.backend.set_devices(devices);
    let failure = h
        .call(
            "run_on_devices",
            json!({"devices": both, "commands": "tap \"Next\""}),
        )
        .await
        .unwrap_err();
    assert!(failure.to_string().contains("boot_device"), "{failure}");
    assert_eq!((taps(&iphone), taps(&ipad)), (0, 0));
}
