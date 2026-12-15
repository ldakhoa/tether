//! Scripted touches and hinge angles through the same session used by MCP.

mod common;

use std::time::Duration;

use common::Harness;
use serde_json::{Value, json};
use tether_core::device::with_cancellation;
use tether_core::model::*;
use tether_core::orientation::DeviceOrientation;
use tether_core::testing::FakeEvent;
use tether_core::tools::{Tool, ToolFailure};
use tokio::time::{Instant, sleep};
use tokio_util::sync::CancellationToken;

fn touches(h: &Harness) -> Vec<TouchPoint> {
    h.phone()
        .events()
        .into_iter()
        .filter_map(|event| match event {
            FakeEvent::Touch(phase, at) => Some(TouchPoint::new(0, phase, at)),
            FakeEvent::ExtraTouch(touch) => Some(touch),
            _ => None,
        })
        .collect()
}

fn pair(phase: TouchPhase, first: (f64, f64), second: (f64, f64)) -> [TouchPoint; 2] {
    [
        TouchPoint::new(0, phase, Point::new(first.0, first.1)),
        TouchPoint::new(1, phase, Point::new(second.0, second.1)),
    ]
}

#[test]
fn both_tools_take_the_device_turn() {
    for tool in [Tool::Gesture, Tool::FoldTimeline] {
        assert!(tool.is_serialized());
        assert!(!tool.needs_approval());
        assert!(!tool.annotations().read_only);
        assert_eq!(tool.annotations().idempotent, Some(false));
    }
    let gesture = Tool::Gesture.input_schema();
    assert_eq!(gesture["required"], json!(["kind"]));
    assert_eq!(
        gesture["properties"]["samples"]["items"]["required"],
        json!(["at_ms", "points"])
    );
    let fold = Tool::FoldTimeline.input_schema();
    assert_eq!(fold["required"], json!(["keyframes"]));
    assert_eq!(
        fold["properties"]["keyframes"]["items"]["required"],
        json!(["at_ms", "angle"])
    );
}

#[tokio::test(start_paused = true)]
async fn combined_transform_scales_rotates_and_moves_the_same_pair() {
    let h = Harness::new(vec![]);
    let started = Instant::now();
    h.text(
        "gesture",
        json!({
            "kind":"transform", "x":120,"y":250,"radius":30,
            "degrees":90,"scale":2,"dx":10,"dy":-20,"duration_ms":320
        }),
    )
    .await;
    let points = touches(&h);
    assert_eq!(
        points[..2],
        pair(TouchPhase::Began, (90.0, 250.0), (150.0, 250.0))
    );
    assert_eq!(
        points[points.len() - 2..],
        pair(TouchPhase::Ended, (130.0, 170.0), (130.0, 290.0))
    );
    let (frames, remainder) = points.as_chunks::<2>();
    assert!(remainder.is_empty());
    for frame in frames {
        assert_eq!((frame[0].finger, frame[1].finger), (0, 1));
        assert_eq!(frame[0].phase, frame[1].phase);
    }
    // Halfway through, the centre is (125, 240), the radius 45 and the rotation 45°.
    let middle = frames[(frames.len() - 1) / 2][0].location;
    let component = 45.0 / 2.0_f64.sqrt();
    assert!((middle.x - (125.0 - component)).abs() < 1e-6);
    assert!((middle.y - (240.0 - component)).abs() < 1e-6);
    assert!((320..=322).contains(&started.elapsed().as_millis()));
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test(start_paused = true)]
async fn rotate_pan_tap_and_swipe_use_upright_display_points() {
    let h = Harness::new(vec![]);
    for (args, expected) in [
        (
            json!({"kind":"rotate","degrees":-90}),
            ((201.0, 477.0), (201.0, 397.0)),
        ),
        (
            json!({"kind":"pan","dx":10,"dy":-20}),
            ((171.0, 417.0), (251.0, 417.0)),
        ),
        (json!({"kind":"tap"}), ((161.0, 437.0), (241.0, 437.0))),
        (
            json!({"kind":"swipe","from_x":201,"from_y":437,"to_x":100,"to_y":30}),
            ((60.0, 30.0), (140.0, 30.0)),
        ),
    ] {
        h.phone().clear_events();
        h.text("gesture", args.clone()).await;
        let events = touches(&h);
        assert_eq!(
            events[..2],
            pair(TouchPhase::Began, (161.0, 437.0), (241.0, 437.0))
        );
        assert_eq!(
            events[events.len() - 2..],
            pair(TouchPhase::Ended, expected.0, expected.1)
        );
        assert_eq!(events.len() == 4, args["kind"] == "tap");
    }
    h.phone().clear_events();
    h.phone().set_orientation(DeviceOrientation::LandscapeLeft);
    h.text("gesture", json!({"kind":"tap","x":610,"y":200,"radius":25}))
        .await;
    assert_eq!(
        touches(&h)[..2],
        pair(TouchPhase::Began, (202.0, 585.0), (202.0, 635.0))
    );
}

fn path() -> Value {
    json!({"kind":"path","samples":[
        {"at_ms":0,"points":[{"x":10,"y":5},{"x":40,"y":50}]},
        {"at_ms":70,"points":[{"x":25,"y":5},{"x":30,"y":60}]},
        {"at_ms":500,"points":[{"x":30,"y":15},{"x":55,"y":75}]}
    ]})
}

#[tokio::test(start_paused = true)]
async fn timed_path_sends_samples_at_absolute_offsets_despite_input_latency() {
    let h = Harness::new(vec![]);
    h.phone().set_touch_delay(Duration::from_millis(20));
    let start = Instant::now();
    let observe = async {
        sleep(Duration::from_millis(45)).await;
        assert_eq!(
            touches(&h),
            pair(TouchPhase::Began, (10.0, 5.0), (40.0, 50.0))
        );
        sleep(Duration::from_millis(55)).await;
        assert_eq!(
            touches(&h)[2..],
            pair(TouchPhase::Moved, (25.0, 5.0), (30.0, 60.0))
        );
        sleep(Duration::from_millis(350)).await;
        assert_eq!(touches(&h).len(), 4);
    };
    tokio::join!(h.text("gesture", path()), observe);
    let events = touches(&h);
    assert_eq!(
        events[4..6],
        pair(TouchPhase::Moved, (30.0, 15.0), (55.0, 75.0))
    );
    assert_eq!(
        events[6..],
        pair(TouchPhase::Ended, (30.0, 15.0), (55.0, 75.0))
    );
    // Only the final move and lift take time beyond the 500 ms target.
    assert!((540..=544).contains(&start.elapsed().as_millis()));
}

#[tokio::test(start_paused = true)]
async fn cancellation_lifts_both_fingers_at_the_last_delivered_sample() {
    let h = Harness::new(vec![]);
    let token = CancellationToken::new();
    let (result, ()) = tokio::join!(
        with_cancellation(token.clone(), h.call("gesture", path())),
        async {
            sleep(Duration::from_millis(110)).await;
            token.cancel();
        }
    );
    assert_eq!(result, Err(ToolFailure::Cancelled));
    let events = touches(&h);
    assert_eq!(
        events[4..],
        pair(TouchPhase::Cancelled, (25.0, 5.0), (30.0, 60.0))
    );
}

#[tokio::test(start_paused = true)]
async fn cancellation_interrupts_a_blocked_move() {
    let h = Harness::new(vec![]);
    let token = CancellationToken::new();
    let start = Instant::now();
    let (result, ()) = tokio::join!(
        with_cancellation(token.clone(), h.call("gesture", path())),
        async {
            sleep(Duration::from_millis(20)).await;
            // The move at 70 ms stalls after both fingers went down normally.
            h.phone().set_touch_delay(Duration::from_secs(10));
            sleep(Duration::from_millis(80)).await;
            h.phone().set_touch_delay(Duration::ZERO);
            token.cancel();
        }
    );
    assert_eq!(result, Err(ToolFailure::Cancelled));
    assert!(start.elapsed() < Duration::from_secs(1));
    assert_eq!(
        touches(&h)[2..],
        pair(TouchPhase::Cancelled, (10.0, 5.0), (40.0, 50.0))
    );
}

#[tokio::test(start_paused = true)]
async fn a_timed_single_finger_can_hold_before_moving() {
    let h = Harness::new(vec![]);
    let start = Instant::now();
    h.text(
        "gesture",
        json!({"kind":"path","samples":[
            {"at_ms":0,"points":[{"x":12,"y":60}]},
            {"at_ms":700,"points":[{"x":12,"y":60}]},
            {"at_ms":900,"points":[{"x":90,"y":100}]}
        ]}),
    )
    .await;
    assert_eq!(
        h.phone().touches(),
        vec![
            (TouchPhase::Began, Point::new(12.0, 60.0)),
            (TouchPhase::Moved, Point::new(12.0, 60.0)),
            (TouchPhase::Moved, Point::new(90.0, 100.0)),
            (TouchPhase::Ended, Point::new(90.0, 100.0))
        ]
    );
    assert!((900..=902).contains(&start.elapsed().as_millis()));
}

#[tokio::test(start_paused = true)]
async fn invalid_trajectories_never_put_a_finger_down() {
    let h = Harness::new(vec![]);
    for invalid in [
        json!({}),
        json!({"kind":"tap","x":30}),
        json!({"kind":"swipe","from_x":20,"from_y":20}),
        json!({"kind":"tap","duration_ms":0}),
        json!({"kind":"tap","duration_ms":60001}),
        json!({"kind":"tap","radius":-10}),
        json!({"kind":"pan","dy":0}),
        json!({"kind":"rotate","degrees":"NaN"}),
        json!({"kind":"rotate","degrees":1500}),
        json!({"kind":"transform","scale":0.09}),
        json!({"kind":"transform","degrees":90,"samples":[]}),
        json!({"kind":"pan","dy":800}),
        // Both endpoints fit, but the rotation would take one finger past the top edge.
        json!({"kind":"rotate","degrees":180,"x":200,"y":25,"radius":50}),
        json!({"kind":"path","samples":[]}),
        json!({"kind":"path","samples":vec![json!({});1025]}),
    ] {
        assert!(
            matches!(
                h.call("gesture", invalid.clone()).await,
                Err(ToolFailure::Invalid(_))
            ),
            "{invalid}"
        );
    }
    for bad in [
        json!({"at_ms":70,"points":[{"x":20,"y":40}]}),
        json!({"at_ms":70,"points":[{"x":90,"y":50},{"x":90,"y":50}]}),
        json!({"at_ms":70,"points":[{"x":90,"y":50},{"x":402,"y":50}]}),
        json!({"at_ms":70,"points":[{"x":90,"y":50},{"x":-1,"y":50}]}),
        json!({"at_ms":70,"points":[{"x":90,"y":50},{"x":"NaN","y":50}]}),
        json!({"at_ms":70,"points":[{"x":1,"y":1},{"x":2,"y":2},{"x":3,"y":3}]}),
    ] {
        let mut args = path();
        args["samples"][1] = bad;
        assert!(matches!(
            h.call("gesture", args).await,
            Err(ToolFailure::Invalid(_))
        ));
    }
    assert!(touches(&h).is_empty());
}

fn keyframes() -> Value {
    json!({"keyframes":[{"at_ms":0,"angle":0},{"at_ms":150,"angle":112.5},{"at_ms":600,"angle":180}]})
}

fn foldable(h: &Harness, can_set: bool) {
    h.phone().set_posture_state(PostureState {
        posture: DevicePosture::Closed,
        settable: vec![DevicePosture::Closed, DevicePosture::Open],
        unsupported_reason: (!can_set).then(|| "Only presets are supported.".to_string()),
        display: None,
        hinge_angle: Some(0.0),
        angle_settable: can_set,
    });
}

fn folds(h: &Harness) -> Vec<f64> {
    h.phone()
        .events()
        .into_iter()
        .filter_map(|e| match e {
            FakeEvent::Fold(FoldRequest::HingeAngle(angle)) => Some(angle),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn fold_timeline_observes_offsets_and_reports_the_final_posture() {
    let h = Harness::new(vec![]);
    foldable(&h, true);
    let start = Instant::now();
    let (text, ()) = tokio::join!(h.text("fold_timeline", keyframes()), async {
        sleep(Duration::from_millis(100)).await;
        assert_eq!(folds(&h), vec![0.0]);
        sleep(Duration::from_millis(70)).await;
        assert_eq!(folds(&h), vec![0.0, 112.5]);
    });
    assert_eq!(folds(&h), vec![0.0, 112.5, 180.0]);
    assert!((600..=602).contains(&start.elapsed().as_millis()));
    assert!(
        text.contains("posture: open") && text.contains("hinge_angle: 180°"),
        "{text}"
    );
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test(start_paused = true)]
async fn fold_timeline_requires_angle_control_and_stops_on_cancellation() {
    let h = Harness::new(vec![]);
    let error = h.call("fold_timeline", keyframes()).await.unwrap_err();
    assert!(error.to_string().contains("cannot fold"));
    foldable(&h, false);
    let error = h.call("fold_timeline", keyframes()).await.unwrap_err();
    assert!(error.to_string().contains("Only presets"));
    assert!(folds(&h).is_empty());
    foldable(&h, true);
    let token = CancellationToken::new();
    let (result, ()) = tokio::join!(
        with_cancellation(token.clone(), h.call("fold_timeline", keyframes())),
        async {
            sleep(Duration::from_millis(200)).await;
            token.cancel();
        }
    );
    assert_eq!(result, Err(ToolFailure::Cancelled));
    assert_eq!(folds(&h), vec![0.0, 112.5]);
}

#[tokio::test(start_paused = true)]
async fn both_schedules_refuse_invalid_offsets_and_out_of_range_hinge_angles() {
    let h = Harness::new(vec![]);
    foldable(&h, true);
    for (tool, key, mut args) in [
        ("gesture", "samples", path()),
        ("fold_timeline", "keyframes", keyframes()),
    ] {
        for bad in [
            json!(-1),
            json!(0),
            json!(0.5),
            json!(60001),
            json!("inf"),
            json!(null),
        ] {
            args[key][2]["at_ms"] = bad;
            assert!(
                matches!(
                    h.call(tool, args.clone()).await,
                    Err(ToolFailure::Invalid(_))
                ),
                "{args}"
            );
        }
        args[key][2]["at_ms"] = json!(500);
        args[key][0]["at_ms"] = json!(1);
        assert!(matches!(
            h.call(tool, args).await,
            Err(ToolFailure::Invalid(_))
        ));
    }
    for bad in [
        json!(-1),
        json!(180.01),
        json!("NaN"),
        json!(false),
        json!(null),
    ] {
        let mut args = keyframes();
        args["keyframes"][2]["angle"] = bad;
        assert!(matches!(
            h.call("fold_timeline", args).await,
            Err(ToolFailure::Invalid(_))
        ));
    }
    assert!(matches!(
        h.call("fold_timeline", json!({"keyframes":vec![json!({});33]}))
            .await,
        Err(ToolFailure::Invalid(_))
    ));
    assert!(folds(&h).is_empty());
    assert!(touches(&h).is_empty());
}
