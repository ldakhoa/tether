//! `open_web_inspector`: it asks Tether's window to show the person a page's Web Inspector,
//! asks nobody first, names the page to the window, and says it needs the window when Tether
//! runs headless.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::json;
use tether_core::model::{DeviceKind, DevicePlatform};
use tether_core::testing::sample_devices;
use tether_core::tools::{Tool, ToolFailure};
use tether_core::webinspector::fake::FakeWebInspectorHost;
use tether_core::window::WindowAction;
use tether_core::window::fake::FakeWindowHost;

const DEVICE: &str = "FAKE-IPHONE";

fn failure(result: Result<tether_core::tools::ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

/// A harness with a web inspector host and, unless `headless`, a window.
fn setup(headless: bool) -> (Harness, Arc<FakeWindowHost>, Arc<FakeWebInspectorHost>) {
    let window = Arc::new(FakeWindowHost::default());
    let web = Arc::new(FakeWebInspectorHost::default());
    let (w, i) = (window.clone(), web.clone());
    let h = Harness::with(vec![], move |t| {
        t.webinspector = Some(i);
        if !headless {
            t.window = Some(w);
        }
    });
    (h, window, web)
}

#[test]
fn the_catalog_entry_is_for_showing_the_person_and_points_agents_elsewhere() {
    let tool = Tool::OpenWebInspector;
    assert_eq!(tool.name(), "open_web_inspector");
    assert_eq!(Tool::from_name("open_web_inspector"), Some(tool));
    assert_eq!(tool.title(), "Open Web Inspector");
    assert!(!tool.needs_approval());
    let description = tool.description();
    for fragment in [
        "Show the person",
        "inspect_webview_element",
        "headless",
        "simulator",
        "list_webviews",
    ] {
        assert!(description.contains(fragment), "{fragment}: {description}");
    }
    let schema = serde_json::Value::Object(tool.input_schema());
    assert_eq!(schema["properties"]["device"]["type"], "string");
    assert_eq!(schema["properties"]["page"]["type"], "string");
    assert!(schema.get("required").is_none_or(|r| r == &json!([])));
    let notes = tool.annotations();
    assert!(!notes.read_only);
    assert_eq!(notes.destructive, Some(false));
    assert_eq!(notes.idempotent, Some(true));
    assert!(!tool.is_serialized());
}

#[tokio::test]
async fn it_opens_the_window_for_the_page_and_returns_its_title() {
    let (h, window, web) = setup(false);
    assert!(h.host.offers(Tool::OpenWebInspector));
    assert!(
        h.session
            .offered_tools()
            .await
            .contains(&Tool::OpenWebInspector)
    );
    let text = h
        .text("open_web_inspector", json!({"page": "PID:7/1"}))
        .await;
    // The window's answer (the title, in the app) is the tool's text.
    assert_eq!(text, "Did openWebInspector for FAKE-IPHONE.");
    assert_eq!(
        window.calls(),
        [(WindowAction::OpenWebInspector, DEVICE.to_owned())]
    );
    assert_eq!(window.pages(), [Some("PID:7/1".to_owned())]);
    // Nobody is asked, and the page is not read: the window does the rest.
    assert!(h.approvals.asked_titles().is_empty());
    assert!(web.calls().is_empty(), "{:?}", web.calls());

    // Without a page, the window is told none, so it takes the device's only web view.
    h.text("open_web_inspector", json!({})).await;
    assert_eq!(window.pages().last(), Some(&None));
}

#[tokio::test]
async fn the_windows_refusal_reaches_the_agent() {
    let (h, window, _) = setup(false);
    window.refuse("More than one web view matches; pass one as page: PID:7/1 (A), PID:7/2 (B).");
    let message = failure(h.call("open_web_inspector", json!({})).await);
    assert!(message.contains("pass one as page"), "{message}");
}

#[tokio::test]
async fn headless_it_says_it_needs_the_window() {
    let (h, window, _) = setup(true);
    // Offered headless like the other web view tools, so the agent learns why it cannot work.
    assert!(h.host.offers(Tool::OpenWebInspector));
    let message = failure(h.call("open_web_inspector", json!({"page": "x"})).await);
    assert!(message.contains("needs Tether's window"), "{message}");
    assert!(message.contains("headless"), "{message}");
    assert!(message.contains("inspect_webview_element"), "{message}");
    assert!(window.calls().is_empty());
}

#[tokio::test]
async fn real_and_android_devices_get_a_simulators_only_error() {
    let (h, window, _) = setup(false);
    let mut devices = sample_devices("fake");
    let mut pixel = devices[0].clone();
    pixel.id = "FAKE-PIXEL".into();
    pixel.platform = DevicePlatform::Android;
    pixel.kind = DeviceKind::Emulator;
    devices.push(pixel);
    h.backend.set_devices(devices);
    let message = failure(
        h.call("open_web_inspector", json!({"device": "FAKE-PIXEL"}))
            .await,
    );
    assert!(
        message.starts_with("open_web_inspector works on simulators only for now"),
        "{message}"
    );
    assert!(window.calls().is_empty());
}

#[tokio::test]
async fn a_page_that_is_not_text_is_refused_before_the_window_is_asked() {
    let (h, window, _) = setup(false);
    assert!(
        h.call("open_web_inspector", json!({"page": 7}))
            .await
            .is_err()
    );
    assert!(window.calls().is_empty());
}

#[test]
fn the_window_action_round_trips_by_name() {
    assert_eq!(WindowAction::OpenWebInspector.as_str(), "openWebInspector");
    assert_eq!(
        WindowAction::from_name("openWebInspector"),
        Some(WindowAction::OpenWebInspector)
    );
    assert!(WindowAction::ALL.contains(&WindowAction::OpenWebInspector));
}
