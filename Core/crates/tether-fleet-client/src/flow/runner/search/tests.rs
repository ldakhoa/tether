use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::flow::replay::{Source, connected_online as connected};

fn row(label: &str, left: f64, top: f64) -> Value {
    json!({"ref":"@e1","enabled":true,"role":"Button","label":label,
        "center":{"x":left+20.0,"y":top+10.0},
        "frame":{"x":left,"y":top,"width":40.0,"height":20.0}})
}

fn screen(elements: Vec<Value>) -> Value {
    json!({"screen":{"width":300,"height":500},"scrollSearch":true,"elements":elements})
}

fn reachable(target: &Value) -> Value {
    let frame = &target["frame"];
    json!({"state":"reachable","atCentre":true,"frame":frame,
        "point":[frame["x"].as_f64().unwrap()+20.0,frame["y"].as_f64().unwrap()+10.0]})
}

fn run(step: &str, mut reply: impl FnMut(&str, &Value) -> Result<Value, &'static str>) -> Value {
    let source = Source::Inline(format!("steps: [{step}]"));
    let result = connected(
        source,
        &CancellationToken::new(),
        None,
        Default::default(),
        |request| {
            let (tool, args) = request.operation().unwrap();
            reply(tool, &Value::Object(args)).map(|value| value.to_string())
        },
    )
    .unwrap();
    serde_json::from_str(json!(result)["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn no_input_for_a_reachable_match_or_a_legacy_snapshot() {
    for modern in [true, false] {
        let mut checks = 0;
        let result = run("{scroll: {until: Row}}", |tool, args| {
            assert_eq!(tool, "describe_ui");
            if let Some(target) = args["reach"].get(0) {
                assert_eq!(target["centreOnly"], true);
                assert_eq!(target["label"], "Row 21");
                checks += 1;
                return Ok(json!({"results":[reachable(target)]}));
            }
            let mut snapshot = screen(vec![row("Row 21", 90.0, 100.0)]);
            if !modern {
                snapshot.as_object_mut().unwrap().remove("scrollSearch");
            }
            Ok(snapshot)
        });
        assert_eq!(result["status"], "passed");
        assert!(result["steps"][0].get("reach").is_none());
        assert_eq!(checks, usize::from(modern));
    }
}

#[test]
fn exact_label_waits_past_partial_matches_and_the_covered_centre() {
    let mut drags = 0;
    let mut checks = 0;
    let result = run(
        "{scroll: {until: {label: Row 2, exact: true}}}",
        |tool, args| match tool {
            "describe_ui" if args.get("reach").is_some() => {
                let target = &args["reach"][0];
                assert_eq!(target["label"], "Row 2");
                checks += 1;
                let outcome = if drags == 1 {
                    json!({"state":"occluded", "by":"TabBar"})
                } else {
                    reachable(target)
                };
                Ok(json!({"results":[outcome]}))
            }
            "describe_ui" => Ok(screen(vec![row(
                if drags == 0 { "Row 20" } else { "Row 2" },
                100.0,
                470.0 - 100.0 * f64::from(drags),
            )])),
            "scroll" => {
                assert_eq!(
                    args,
                    &json!({"direction":"down","distance":0.4,"stop_before_lift":true})
                );
                drags += 1;
                Ok(Value::Null)
            }
            "settle" => Ok(Value::Null),
            _ => panic!("unexpected command {tool}"),
        },
    );
    assert_eq!((drags, checks), (2, 2));
    assert_eq!(result["status"], "passed");
    assert_eq!(result["steps"][0]["reach"], "delivered");
}

#[test]
fn checks_only_the_incoming_edge_and_preserves_a_custom_distance() {
    for (direction, left, top, expected) in [
        ("up", 10.0, -3.0, 1),
        ("down", 10.0, 480.0, 1),
        ("left", -8.0, 90.0, 1),
        ("right", 266.0, 80.0, 1),
        ("down", 10.0, -3.0, 0),
        ("left", 266.0, 80.0, 0),
    ] {
        let mut drags = 0;
        let step = format!("{{scroll: {{direction: {direction}, distance: 0.23, until: Target}}}}");
        let result = run(&step, |tool, args| match tool {
            "describe_ui" if args.get("reach").is_some() => {
                Ok(json!({"results":[{"state":"unknown","reason":tether_reach::UNSUPPORTED}]}))
            }
            "describe_ui" => Ok(screen(vec![if drags == 0 {
                row("Target", left, top)
            } else {
                row("Target", 100.0, 220.0)
            }])),
            "scroll" => {
                drags += 1;
                assert_eq!(args["distance"], 0.23);
                assert_eq!(args["direction"], direction);
                Ok(Value::Null)
            }
            "settle" => Ok(Value::Null),
            _ => panic!("unexpected command {tool}"),
        });
        assert_eq!(result["status"], "passed");
        assert_eq!(drags, expected, "{step}");
    }
}

#[test]
fn a_fixed_cut_control_must_be_reachable_and_a_stalled_pager_gets_one_fling() {
    for (moving, covered, expected) in [(true, false, 2), (false, false, 3), (false, true, 3)] {
        let mut drags = 0;
        let result = run("{scroll: {until: Save}}", |tool, args| match tool {
            "describe_ui" if args.get("reach").is_some() => {
                let mut outcome = reachable(&args["reach"][0]);
                outcome["frame"]["height"] = json!(12);
                if covered {
                    outcome = json!({"state":"occluded"});
                }
                Ok(json!({"results":[outcome]}))
            }
            "describe_ui" => {
                let mut button = row("Save", 100.0, 180.0);
                button["ref"] = json!(format!("@e{}", drags + 1));
                let mut item = row(
                    "Item",
                    100.0,
                    if moving {
                        100.0 - f64::from(drags) * 10.0
                    } else {
                        100.0
                    },
                );
                item["ref"] = json!("@e50");
                Ok(screen(vec![button, item]))
            }
            "scroll" => {
                assert_eq!(args["stop_before_lift"] == true, drags < 2);
                drags += 1;
                assert!(drags <= expected);
                Ok(Value::Null)
            }
            "settle" => Ok(Value::Null),
            _ => panic!("unexpected command {tool}"),
        });
        assert_eq!(drags, expected);
        assert_eq!(result["status"], if covered { "failed" } else { "passed" });
        if covered {
            assert_eq!(result["problem"]["kind"], "product");
        }
    }
}

#[test]
fn a_countdown_is_not_motion_but_a_single_replacement_is() {
    for loading in [true, false] {
        let mut reads = 0;
        let mut drags = 0;
        let result = run("{scroll: {until: More}}", |tool, args| match tool {
            "describe_ui" if args.get("reach").is_some() => {
                Ok(json!({"results":[reachable(&args["reach"][0])]}))
            }
            "describe_ui" => {
                reads += 1;
                let label = if loading && drags == 4 {
                    "More".into()
                } else if loading {
                    if drags < 3 {
                        "Loading".into()
                    } else {
                        "Page two".into()
                    }
                } else {
                    format!("Time: {reads}")
                };
                Ok(screen(vec![row(&label, 40.0, 60.0)]))
            }
            "scroll" => {
                assert_eq!(args["stop_before_lift"] == true, drags != 2);
                drags += 1;
                assert!(drags <= 4);
                Ok(Value::Null)
            }
            "settle" => Ok(Value::Null),
            _ => panic!("unexpected command {tool}"),
        });
        assert_eq!((reads, drags), if loading { (6, 4) } else { (10, 3) });
        assert_eq!(result["status"], if loading { "passed" } else { "failed" });
    }
}

#[test]
fn stale_probes_refresh_once_and_never_drag_on_ambiguous_identity() {
    for recovers in [true, false] {
        let mut reads = 0;
        let mut checks = 0;
        let result = run("{scroll: {until: {id: save}}}", |tool, args| {
            assert_eq!(tool, "describe_ui");
            if let Some(target) = args["reach"].get(0) {
                checks += 1;
                assert_eq!(target["identifier"], "save");
                assert!(target.get("label").is_none());
                assert!(target.get("value").is_none());
                let outcome = if recovers && reads == 2 {
                    reachable(target)
                } else {
                    json!({"state":"missing","candidates":2})
                };
                return Ok(json!({"results":[outcome]}));
            }
            reads += 1;
            let mut target = row("Private", 100.0, if reads == 1 { 180.0 } else { 100.0 });
            target["identifier"] = json!("save");
            target["value"] = json!("Private value");
            Ok(screen(vec![target]))
        });
        assert_eq!((reads, checks), (2, 2));
        assert_eq!(result["status"], if recovers { "passed" } else { "failed" });
        assert!(!result.to_string().contains("Private"));
    }
}

#[test]
fn a_second_equal_label_can_be_clear_while_the_first_is_covered() {
    let mut probes = 0;
    let result = run("{scroll: {until: Save}}", |tool, args| {
        assert_eq!(tool, "describe_ui");
        if let Some(target) = args["reach"].get(0) {
            probes += 1;
            let answer = if probes == 1 {
                json!({"state":"occluded"})
            } else {
                reachable(target)
            };
            return Ok(json!({"results":[answer]}));
        }
        Ok(screen(vec![
            row("Save", 60.0, 220.0),
            row("Save", 60.0, 300.0),
        ]))
    });
    assert_eq!(probes, 2);
    assert_eq!(result["status"], "passed");
}

#[test]
fn nested_clipping_still_applies_without_hit_testing() {
    let mut drags = 0;
    let result = run("{scroll: {until: Save}}", |tool, args| match tool {
        "describe_ui" if args.get("reach").is_some() => {
            Ok(json!({"results":[{"state":"unknown","reason":tether_reach::UNSUPPORTED}]}))
        }
        "describe_ui" => {
            let mut target = row("Save", 100.0, 210.0);
            if drags == 0 {
                target["visibleFrame"] = json!({"x":100,"y":210,"width":40,"height":13});
            }
            Ok(screen(vec![target]))
        }
        "scroll" => {
            drags += 1;
            Ok(Value::Null)
        }
        "settle" => Ok(Value::Null),
        _ => panic!("unexpected command {tool}"),
    });
    assert_eq!(drags, 1);
    assert_eq!(result["status"], "passed");
}

#[test]
fn settling_failure_preserves_the_delivery_receipt_without_repeating_input() {
    let mut commands = Vec::new();
    let result = run("{scroll: {until: More}}", |tool, _| {
        commands.push(tool.to_owned());
        match tool {
            "describe_ui" => Ok(screen(vec![])),
            "scroll" => Ok(Value::Null),
            "settle" => Err("lost reply"),
            _ => panic!("unexpected command {tool}"),
        }
    });
    assert_eq!(commands, ["describe_ui", "scroll", "settle"]);
    assert_eq!(result["steps"][0]["reach"], "delivered");
    assert_eq!(result["problem"]["kind"], "environment");
}

#[test]
fn cancellation_during_a_stationary_read_prevents_any_more_input() {
    let token = CancellationToken::new();
    let mut reads = 0;
    let mut drags = 0;
    let result = connected(
        Source::Inline("steps: [{scroll: {until: More}}]".into()),
        &token,
        None,
        Default::default(),
        |request| {
            let (tool, _) = request.operation().unwrap();
            match tool {
                "describe_ui" => {
                    reads += 1;
                    if reads == 2 {
                        token.cancel();
                    }
                    Ok(screen(vec![row(&format!("Timer {reads}"), 20.0, 20.0)]).to_string())
                }
                "scroll" => {
                    drags += 1;
                    Ok(String::new())
                }
                "settle" => Ok(String::new()),
                _ => panic!("unexpected command {tool}"),
            }
        },
    )
    .unwrap();
    assert_eq!((reads, drags), (2, 1));
    assert!(
        json!(result)["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("environment")
    );
}

#[test]
fn malformed_or_uncertain_checks_never_cause_a_drag() {
    for answer in [
        json!({"results":[]}),
        json!({"results":[{"state":"unknown","reason":"busy"}]}),
        json!({"results":[{"state":"reachable","atCentre":true,"point":[111.0,110.0],"frame":{"x":100,"y":100,"width":40,"height":20}}]}),
    ] {
        let result = run("{scroll: {until: Save}}", |tool, args| {
            assert_eq!(tool, "describe_ui");
            if args.get("reach").is_some() {
                Ok(answer.clone())
            } else {
                Ok(screen(vec![row("Save", 100.0, 100.0)]))
            }
        });
        assert_eq!(result["problem"]["kind"], "environment");
    }
}

#[test]
fn an_expired_search_or_lost_reply_never_repeats_a_drag() {
    for expired in [true, false] {
        let mut drags = 0;
        let step = if expired {
            "{scroll: {until: {id: more, within: 0.002}}}"
        } else {
            "{scroll: {until: more}}"
        };
        let result = run(step, |tool, _| match tool {
            "describe_ui" => {
                if expired {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Ok(screen(vec![]))
            }
            "scroll" => {
                drags += 1;
                Err("lost acknowledgement")
            }
            _ => panic!("unexpected command {tool}"),
        });
        assert_eq!(drags, usize::from(!expired));
        assert_eq!(
            result["problem"]["kind"],
            if expired { "product" } else { "environment" }
        );
    }
}
