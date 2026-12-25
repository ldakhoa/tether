//! `set_camera_feed` against the scripted host: choosing a source, launching an app with the
//! camera, asking before a Mac camera, and a device without the camera.

mod common;

use std::path::PathBuf;

use common::*;
use serde_json::json;
use tether_core::camera::CameraSource;
use tether_core::host::ApprovalDecision;
use tether_core::testing::FakeEvent;
use tether_core::tools::{ToolFailure, ToolOutput};

const NOTES: &str = "com.example.Notes";

fn failure(result: Result<ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

/// The camera events among those a fake device recorded.
fn camera_events(h: &Harness) -> Vec<FakeEvent> {
    h.phone()
        .events()
        .into_iter()
        .filter(|e| matches!(e, FakeEvent::CameraFeed(_) | FakeEvent::LaunchWithCamera(_)))
        .collect()
}

/// An image file that exists (its contents do not matter to the fake device).
fn image_file(name: &str) -> PathBuf {
    let path = tether_scratch::folder("camera").join(name);
    std::fs::write(&path, b"not really a picture").unwrap();
    path
}

#[tokio::test]
async fn an_image_is_shown_and_the_app_launched_with_the_camera_without_asking() {
    // An empty script denies anything it is asked, so a prompt would fail the call.
    let h = Harness::new(vec![]);
    let image = image_file("red.png");
    let text = h
        .text(
            "set_camera_feed",
            json!({"source": "image", "path": image.to_string_lossy(), "bundle_id": NOTES}),
        )
        .await;
    assert_eq!(
        text,
        "The camera of Fake iPhone shows red.png, 1080×1920 portrait. Launched com.example.Notes (process 4242) with the camera."
    );
    assert_eq!(
        camera_events(&h),
        vec![
            FakeEvent::CameraFeed(Some(CameraSource::Image(image.clone()))),
            FakeEvent::LaunchWithCamera(NOTES.into()),
        ]
    );
    let launches = h.phone().launches();
    assert!(launches.last().unwrap().1.terminate_running);
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn changing_the_source_reaches_a_running_app_and_off_shows_black() {
    let h = Harness::new(vec![]);
    let video = image_file("clip.MOV");
    let text = h
        .text(
            "set_camera_feed",
            json!({"source": "video", "path": video.to_string_lossy()}),
        )
        .await;
    assert!(
        text.starts_with("The camera of Fake iPhone plays clip.MOV in a loop, 1080×1920 portrait. Apps already launched with the camera see the change at once"),
        "{text}"
    );
    let text = h.text("set_camera_feed", json!({"source": "off"})).await;
    assert!(
        text.starts_with("Turned the camera of Fake iPhone off; apps launched with it see black."),
        "{text}"
    );
    assert_eq!(
        camera_events(&h),
        vec![
            FakeEvent::CameraFeed(Some(CameraSource::Video(video))),
            FakeEvent::CameraFeed(None),
        ]
    );
}

#[tokio::test]
async fn a_missing_file_fails_before_the_device_is_touched() {
    let h = Harness::new(vec![]);
    let message = failure(
        h.call(
            "set_camera_feed",
            json!({"source": "image", "path": "/nowhere/at/all.png"}),
        )
        .await,
    );
    assert_eq!(message, "There is no file at /nowhere/at/all.png.");
    assert!(camera_events(&h).is_empty());
}

#[tokio::test]
async fn a_mac_camera_asks_first() {
    let h = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let text = h
        .text("set_camera_feed", json!({"source": "mac_camera"}))
        .await;
    assert!(
        text.starts_with("The camera of Fake iPhone shows FaceTime HD Camera, 1080×1920 portrait."),
        "{text}"
    );
    assert_eq!(
        h.approvals.asked_titles(),
        vec!["Show this Mac's camera to apps on Fake iPhone?".to_owned()]
    );
    assert_eq!(
        camera_events(&h),
        vec![FakeEvent::CameraFeed(Some(CameraSource::MacCamera(None)))]
    );
}

#[tokio::test]
async fn a_declined_mac_camera_is_not_used() {
    let h = Harness::new(vec![Some(ApprovalDecision::Deny)]);
    let result = h
        .call(
            "set_camera_feed",
            json!({"source": "mac_camera", "mac_camera": "Studio Display Camera"}),
        )
        .await;
    assert_eq!(
        result,
        Err(ToolFailure::Denied(
            "The user declined to use this Mac's camera.".into()
        ))
    );
    assert!(camera_events(&h).is_empty());
}

#[tokio::test]
async fn a_device_without_the_camera_says_so_in_one_sentence() {
    let h = Harness::new(vec![]);
    h.phone().set_camera_supported(false);
    let message = failure(h.call("set_camera_feed", json!({"source": "off"})).await);
    assert_eq!(
        message,
        "The simulator camera works on iPhone and iPad simulators only, and Fake iPhone does not support it."
    );
}

#[tokio::test]
async fn an_app_that_is_not_installed_is_named() {
    let h = Harness::new(vec![]);
    let message = failure(
        h.call(
            "set_camera_feed",
            json!({"source": "off", "bundle_id": "com.example.missing"}),
        )
        .await,
    );
    assert!(
        message.contains("com.example.missing is not installed"),
        "{message}"
    );
}
