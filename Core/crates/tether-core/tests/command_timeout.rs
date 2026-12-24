//! The longest one command on a device may take (`tether serve --command-timeout`): what it stops,
//! what it never counts, and what the caller is told.

mod common;

use std::time::Duration;

use common::Harness;
use serde_json::{Value, json};
use tether_core::device::with_cancellation;
use tether_core::model::TouchPhase;
use tether_core::tools::{Tool, ToolFailure};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

fn limited(limit: Duration) -> Harness {
    Harness::with(vec![], |host| host.command_timeout = Some(limit))
}

fn long_gesture() -> Value {
    json!({"kind": "transform", "x": 120, "y": 250, "radius": 30, "scale": 2, "duration_ms": 5000})
}

#[tokio::test(start_paused = true)]
async fn a_command_that_takes_too_long_is_stopped_and_may_have_taken_effect() {
    let h = limited(Duration::from_secs(10));
    h.phone().set_screenshot_delay(Duration::from_secs(120));
    let start = Instant::now();
    let failure = h.call("screenshot", json!({})).await.unwrap_err();
    assert!(failure.stopped_at_limit(), "{failure}");
    assert_eq!(
        failure.to_string(),
        "screenshot was stopped after 10 seconds, the longest this Mac allows one command. It may have taken effect: look at the device before you repeat it."
    );
    // The limit, and at most the moment a command has to end by itself.
    assert!((10..=14).contains(&start.elapsed().as_secs()));

    // The device takes the next command.
    h.phone().set_screenshot_delay(Duration::from_secs(5));
    h.call("screenshot", json!({})).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn without_a_limit_a_command_takes_the_time_it_needs() {
    let h = Harness::new(vec![]);
    h.phone().set_screenshot_delay(Duration::from_secs(45));
    let result = h.call("screenshot", json!({})).await;
    assert!(!matches!(&result, Err(failure) if failure.stopped_at_limit()));
}

#[tokio::test(start_paused = true)]
async fn a_stopped_gesture_lifts_its_fingers() {
    let h = limited(Duration::from_secs(1));
    let failure = h.call("gesture", long_gesture()).await.unwrap_err();
    assert!(failure.stopped_at_limit(), "{failure}");
    let touches = h.phone().touches();
    assert_eq!(touches.first().unwrap().0, TouchPhase::Began);
    assert_eq!(touches.last().unwrap().0, TouchPhase::Cancelled);
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_cancels_is_not_told_about_the_limit() {
    let h = limited(Duration::from_secs(10));
    let token = CancellationToken::new();
    let (result, ()) = tokio::join!(
        with_cancellation(token.clone(), h.call("gesture", long_gesture())),
        async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            token.cancel();
        }
    );
    assert_eq!(result.unwrap_err(), ToolFailure::Cancelled);
}

/// Each step is a command of its own, so a long run of short ones goes on.
#[tokio::test(start_paused = true)]
async fn the_steps_of_a_batch_count_by_themselves() {
    let h = limited(Duration::from_secs(10));
    let step = json!({"tool": "gesture", "arguments": long_gesture()});
    let start = Instant::now();
    h.text("batch", json!({"steps": [step, step, step]})).await;
    assert!(start.elapsed() > Duration::from_secs(12));
}

/// A person who thinks about a question for longer than the limit stops nothing.
#[tokio::test(start_paused = true)]
async fn the_time_a_person_takes_to_approve_does_not_count() {
    let h = Harness::with(vec![None], |host| {
        host.command_timeout = Some(Duration::from_secs(10));
        host.approval_timeout = Duration::from_secs(60);
    });
    let start = Instant::now();
    let failure = h
        .call("uninstall_app", json!({"bundle_id": "com.example.Notes"}))
        .await
        .unwrap_err();
    assert!(!failure.stopped_at_limit(), "{failure}");
    assert!(start.elapsed() >= Duration::from_secs(60));
}

#[test]
fn starts_and_what_ends_something_have_no_such_limit() {
    for tool in [
        Tool::BootDevice,
        Tool::RestartDevice,
        Tool::EraseDevice,
        Tool::ShutdownDevice,
        Tool::ReleaseDevice,
        Tool::StopRecording,
        Tool::BuildAndRun,
    ] {
        assert!(!tool.has_time_limit(), "{}", tool.name());
    }
    for tool in [Tool::Screenshot, Tool::Gesture, Tool::InstallApp] {
        assert!(tool.has_time_limit(), "{}", tool.name());
    }
}
