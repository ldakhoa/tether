//! What a Mac with too little free disk space refuses (`tether serve --free-disk`), and what still
//! works on it.

mod common;

use common::*;
use serde_json::{Value, json};
use tether_core::host::ApprovalDecision;
use tether_core::tools::ToolFailure;

const SHORT: &str = "insufficient_disk: This Mac has 2 GB of disk space free and keeps 4 GB free. Nothing was changed. Free some space on it and try again.";

fn short() -> Option<String> {
    Some(SHORT.to_owned())
}

fn app() -> Value {
    let path = tether_scratch::folder("disk-space").join("Sample.app");
    std::fs::create_dir_all(&path).unwrap();
    json!({"device": "FAKE-IPHONE", "path": path})
}

#[tokio::test]
async fn nothing_that_fills_the_disk_begins_and_nobody_is_asked() {
    let h = Harness::new(vec![]);
    *h.backend.disk_shortages.lock().unwrap() = vec![short()];
    let devices = h.host.registry.devices(true).await.len();
    for (tool, arguments) in [
        ("install_app", app()),
        ("start_recording", json!({"path": "/tmp/clip.mov"})),
        (
            "create_simulator",
            json!({"name": "Test iPhone", "model": "iPhone 17"}),
        ),
    ] {
        assert_eq!(
            h.call(tool, arguments).await.unwrap_err(),
            ToolFailure::Failed(SHORT.into()),
            "{tool}"
        );
    }
    assert!(h.approvals.asked_titles().is_empty());
    assert!(h.phone().events().is_empty());
    assert_eq!(h.host.registry.devices(true).await.len(), devices);
}

#[tokio::test]
async fn a_disk_that_fills_while_a_person_decides_stops_the_install() {
    let h = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    *h.backend.disk_shortages.lock().unwrap() = vec![None, short()];
    let refused = h.call("install_app", app()).await.unwrap_err();
    assert_eq!(refused, ToolFailure::Failed(SHORT.into()));
    assert_eq!(h.approvals.asked_titles().len(), 1);
    assert!(h.phone().events().is_empty());
}

#[tokio::test]
async fn what_runs_goes_on_when_the_disk_fills() {
    let h = Harness::new(vec![]);
    h.text("start_recording", json!({"path": "/tmp/clip.mov"}))
        .await;
    *h.backend.disk_shortages.lock().unwrap() = vec![short()];
    h.text("tap", json!({"label": "sign in"})).await;
    assert_eq!(
        h.text("stop_recording", json!({})).await,
        "Saved the recording of Fake iPhone to /tmp/clip.mov."
    );
}
