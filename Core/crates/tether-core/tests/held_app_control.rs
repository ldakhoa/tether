//! Opening a link and ending an app on a held device: a session pinned to the held device
//! reaches the device for both, refuses both once the hold is over, and never opens a `file:`
//! address, which can name a file of the Mac.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::{Value, json};
use tether_core::device_holds::fake::FakeDeviceHolds;
use tether_core::host::{AgentClient, ApprovalDecision};
use tether_core::testing::FakeEvent;
use tether_core::tools::{ToolFailure, ToolSession};

const DEVICE: &str = "FAKE-IPHONE";

fn pinned(host: &Harness, holds: &Arc<FakeDeviceHolds>) -> ToolSession {
    ToolSession::new(host.host.clone(), AgentClient::new("Fleet agent"))
        .pin_virtual_device(DEVICE.to_owned(), holds.clone())
}

fn open(url: &str) -> Value {
    json!({"device": DEVICE, "url": url})
}

fn end(app: &str) -> Value {
    json!({"device": DEVICE, "bundle_id": app})
}

#[tokio::test]
async fn a_pinned_session_opens_a_link_and_ends_an_app_on_the_held_device() {
    let host = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let session = pinned(&host, &holds);
    session
        .call("open_url", open("example://open?x=1").as_object().unwrap())
        .await
        .unwrap();
    session
        .call(
            "terminate_app",
            end("com.example.Notes").as_object().unwrap(),
        )
        .await
        .unwrap();
    let events = host.phone().events();
    assert!(events.contains(&FakeEvent::OpenUrl("example://open?x=1".into())));
    assert!(events.contains(&FakeEvent::Terminate("com.example.Notes".into())));
    // The person at the Mac was asked about the link, as for a local agent.
    assert_eq!(host.approvals.asked_titles().len(), 1);
}

#[tokio::test]
async fn both_are_refused_once_the_hold_is_over_and_nothing_reaches_the_device() {
    let host = Harness::new(vec![Some(ApprovalDecision::AllowOnce); 2]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let session = pinned(&host, &holds);
    holds.hold_for_person(DEVICE);
    let url = session
        .call("open_url", open("example://open").as_object().unwrap())
        .await;
    let app = session
        .call(
            "terminate_app",
            end("com.example.Notes").as_object().unwrap(),
        )
        .await;
    assert!(
        matches!(&url, Err(ToolFailure::Failed(m)) if m.contains("in use")),
        "{url:?}"
    );
    assert!(
        matches!(&app, Err(ToolFailure::Failed(m)) if m.contains("in use")),
        "{app:?}"
    );
    assert!(
        host.phone()
            .events()
            .iter()
            .all(|event| !matches!(event, FakeEvent::OpenUrl(_) | FakeEvent::Terminate(_)))
    );
}

#[tokio::test]
async fn a_file_address_is_never_opened_in_any_letter_case() {
    for url in ["file:///etc/hosts", "FILE:/etc/hosts", "File:///private/x"] {
        let host = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
        let holds = Arc::new(FakeDeviceHolds::default());
        let result = pinned(&host, &holds)
            .call("open_url", open(url).as_object().unwrap())
            .await;
        assert!(
            matches!(&result, Err(ToolFailure::Invalid(message)) if message.contains("file:")),
            "{url}: {result:?}"
        );
        assert!(host.approvals.asked_titles().is_empty(), "{url}");
        assert!(
            host.phone()
                .events()
                .iter()
                .all(|event| !matches!(event, FakeEvent::OpenUrl(_)))
        );
    }
}

#[tokio::test]
async fn a_declined_link_is_not_opened_and_a_session_for_another_device_cannot_reach_it() {
    let host = Harness::new(vec![Some(ApprovalDecision::Deny)]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let session = pinned(&host, &holds);
    let result = session
        .call("open_url", open("example://open").as_object().unwrap())
        .await;
    assert!(
        matches!(&result, Err(ToolFailure::Denied(message)) if message.starts_with("The user declined")),
        "{result:?}"
    );
    let other = json!({"device": "SOMEONE-ELSE", "url": "example://open"});
    let result = session.call("open_url", other.as_object().unwrap()).await;
    assert!(matches!(result, Err(ToolFailure::Denied(_))), "{result:?}");
    assert!(
        host.phone()
            .events()
            .iter()
            .all(|event| !matches!(event, FakeEvent::OpenUrl(_)))
    );
}
