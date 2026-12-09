//! `start_browser_pairing` against a fake browser host: offered only with one, asked about every
//! time, and the host is not touched until the person allows it.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::{Value, json};
use tether_core::browser_host::BrowserPairingRequest;
use tether_core::browser_host::fake::FakeBrowserHost;
use tether_core::host::ApprovalDecision;
use tether_core::tools::{Tool, ToolFailure};

fn setup(script: Vec<Option<ApprovalDecision>>) -> (Harness, Arc<FakeBrowserHost>) {
    let browser = Arc::new(FakeBrowserHost::default());
    let host = browser.clone();
    let h = Harness::with(script, move |t| t.browser = Some(host));
    (h, browser)
}

#[tokio::test]
async fn the_tool_is_listed_only_with_a_browser_host_and_headless_too() {
    let without = Harness::new(vec![]);
    assert!(!without.host.offers(Tool::StartBrowserPairing));
    assert!(
        !without
            .session
            .offered_tools()
            .await
            .contains(&Tool::StartBrowserPairing)
    );
    let browser = Arc::new(FakeBrowserHost::default());
    let headless = Harness::with(vec![], move |t| {
        t.browser = Some(browser);
        t.headless = true;
    });
    assert!(
        headless
            .session
            .offered_tools()
            .await
            .contains(&Tool::StartBrowserPairing)
    );
}

#[tokio::test]
async fn allowed_it_opens_pairing_and_returns_the_links() {
    let (h, browser) = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    let text = h
        .text(
            "start_browser_pairing",
            json!({"network": true, "allow_hosts": ["mac.example.ts.net"]}),
        )
        .await;
    let value: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["code"], "428913");
    assert_eq!(
        value["links"]["local"],
        "http://localhost:48632/#pair=428913"
    );
    assert_eq!(value["links"]["network"].as_array().unwrap().len(), 2);
    assert_eq!(
        browser.requests(),
        [BrowserPairingRequest {
            network: true,
            allow_hosts: vec!["mac.example.ts.net".into()],
        }]
    );
    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    let request = &asked[0];
    assert_eq!(
        request.title,
        "Let a web browser control this Mac's devices?"
    );
    assert_eq!(request.tool, "start_browser_pairing");
    assert_eq!(request.action_key, "start_browser_pairing");
    assert!(request.asked_every_time);
    // Never saved: no "Don't ask again" for it.
    assert!(!request.can_stop_asking);
    assert!(!request.erases_data);
    assert_eq!(request.device_id, None);
}

#[tokio::test]
async fn declined_it_never_reaches_the_app() {
    let (h, browser) = setup(vec![Some(ApprovalDecision::Deny)]);
    let result = h.call("start_browser_pairing", json!({})).await;
    assert_eq!(
        result,
        Err(ToolFailure::Denied(
            "The user declined to open browser pairing.".into()
        ))
    );
    assert!(browser.requests().is_empty());
}

#[tokio::test]
async fn allowing_it_for_the_session_does_not_cover_the_next_call() {
    let (h, browser) = setup(vec![
        Some(ApprovalDecision::AllowForSession),
        Some(ApprovalDecision::AllowOnce),
    ]);
    h.text("start_browser_pairing", json!({})).await;
    h.text("start_browser_pairing", json!({})).await;
    assert_eq!(h.approvals.asked_titles().len(), 2);
    assert_eq!(browser.requests().len(), 2);
}

#[tokio::test]
async fn a_refusal_from_the_app_is_the_agents_to_read() {
    let (h, browser) = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    browser.refuse("The page's port 48632 is in use by another program.");
    let result = h.call("start_browser_pairing", json!({})).await;
    assert_eq!(
        result,
        Err(ToolFailure::Failed(
            "The page's port 48632 is in use by another program.".into()
        ))
    );
}

#[tokio::test]
async fn a_bad_host_name_is_refused_before_anyone_is_asked() {
    let (h, browser) = setup(vec![]);
    let result = h
        .call(
            "start_browser_pairing",
            json!({"allow_hosts": ["https://mac.example.ts.net/"]}),
        )
        .await;
    assert!(matches!(result, Err(ToolFailure::Invalid(_))), "{result:?}");
    assert!(h.approvals.asked_titles().is_empty());
    assert!(browser.requests().is_empty());
}

#[tokio::test]
async fn it_cannot_run_inside_a_batch() {
    let (h, _) = setup(vec![]);
    let result = h
        .call(
            "batch",
            json!({"steps": [{"tool": "start_browser_pairing", "arguments": {}}]}),
        )
        .await;
    let Err(ToolFailure::Invalid(message)) = result else {
        panic!("expected invalid, got {result:?}");
    };
    assert!(message.contains("cannot run inside a batch"), "{message}");
}
