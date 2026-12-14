use std::time::{Duration, Instant};

use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::flow::replay::{Source, connected_online as connected};

fn screen(read: usize, top: usize, width: usize, label: &str) -> String {
    json!({
        "screen":{"width":width,"height":600},
        "elements":[{
            "ref":format!("@e{read}"),"enabled":true,"role":"button","label":label,
            "center":{"x":70,"y":top+10},"frame":{"x":50,"y":top,"width":40,"height":20}
        }]
    })
    .to_string()
}

#[test]
fn gestures_wait_for_motion_not_text_or_ref_churn() {
    let source = Source::Inline("steps: [{tap: [0.25, 0.5]}, {double_tap: [0.5, 0.5]}, {long_press: [0.5, 0.5]}, {pinch: {target: [0.5, 0.5], scale: 2}}, {swipe: {from: [0.1, 0.2], to: [0.8, 0.5]}}, scroll]".into());
    let mut reads = 0;
    let mut tools = Vec::new();
    let result = connected(
        source,
        &CancellationToken::new(),
        None,
        Default::default(),
        |request| {
            let (tool, args) = request.operation().unwrap();
            if tool == "describe_ui" {
                reads += 1;
                assert!(reads <= 3);
                return Ok(screen(
                    reads,
                    if reads == 1 { 90 } else { 60 },
                    320,
                    &format!("Clock {reads}"),
                ));
            }
            assert_eq!(reads, 3, "{tool}");
            reads = 0;
            tools.push(tool);
            if tool == "tap" {
                assert_eq!(args["x"], 80.0);
            }
            Ok(String::new())
        },
    )
    .unwrap();
    assert_ne!(result.is_error, Some(true));
    assert_eq!(
        tools,
        [
            "tap",
            "double_tap",
            "long_press",
            "pinch",
            "swipe",
            "scroll"
        ]
    );
}

#[test]
fn a_rotation_or_new_effect_during_the_wait_prevents_input() {
    for (constraint, reason) in [
        ("viewport: [300, 600]", "viewport mismatch"),
        ("expect: {visible: Ready}", "already true"),
    ] {
        let mut reads = 0;
        let source = Source::Inline(format!("steps: [{{tap: [0.5, 0.5], {constraint}}}]"));
        let result = connected(
            source,
            &CancellationToken::new(),
            None,
            Default::default(),
            |request| {
                assert_eq!(request.tool, "query_ui_tree");
                reads += 1;
                Ok(if reads == 1 {
                    screen(reads, 40, 300, "Loading")
                } else {
                    screen(reads, 40, 400, "Ready")
                })
            },
        )
        .unwrap();
        assert_eq!(reads, 3);
        assert_eq!(result.is_error, Some(true));
        assert!(json!(result).to_string().contains(reason));
    }
}

#[test]
fn cancellation_or_a_failed_screen_read_never_delivers_a_point() {
    for cancel in [false, true] {
        let token = CancellationToken::new();
        let mut reads = 0;
        let result = connected(
            Source::Inline("steps: [scroll]".into()),
            &token,
            None,
            Default::default(),
            |request| {
                assert_eq!(request.tool, "query_ui_tree");
                reads += 1;
                if reads == 2 {
                    return Err("disconnected");
                }
                if cancel {
                    token.cancel();
                }
                Ok(screen(reads, 10, 300, "Loading"))
            },
        )
        .unwrap();
        assert_eq!(reads, if cancel { 1 } else { 2 });
        assert_eq!(result.is_error, Some(true));
        assert!(json!(result).to_string().contains("environment"));
    }
}

#[test]
fn perpetual_motion_uses_the_last_size_after_a_bounded_wait() {
    let start = Instant::now();
    let mut reads = 0;
    let mut taps = 0;
    let result = connected(
        Source::Inline("steps: [{tap: [0.5, 0.5]}]".into()),
        &CancellationToken::new(),
        None,
        Default::default(),
        |request| {
            let (tool, args) = request.operation().unwrap();
            if tool == "describe_ui" {
                reads += 1;
                assert!(reads <= 22);
                return Ok(screen(reads, reads, 300 + reads, "Moving"));
            }
            assert_eq!(tool, "tap");
            assert!(start.elapsed() >= Duration::from_secs(3));
            assert_eq!(args["x"], (300 + reads) as f64 / 2.0);
            taps += 1;
            Ok(String::new())
        },
    )
    .unwrap();
    assert_ne!(result.is_error, Some(true));
    assert_eq!(taps, 1);
}
