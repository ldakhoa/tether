use super::*;
use tether_core::testing::switch_clock;

fn control(checked: bool) -> Value {
    json!({"ref":"@e1", "identifier":"sound","label":"Private label","role":"Switch","enabled":true,
        "center":{"x":70,"y":52},"checked":checked})
}

fn screen(elements: Value) -> Value {
    json!({"checkedTap":true, "screen":{"width":300,"height":500},"elements":elements})
}

fn play(steps: &str, call: impl FnMut(Request) -> Result<String, &'static str>) -> (bool, String) {
    let result = switch_clock::paused(|| {
        connected_online(
            Source::Inline(format!("steps: [{steps}]")),
            &CancellationToken::new(),
            None,
            FleetPolicy::default(),
            call,
        )
    })
    .unwrap();
    let message = json!(result);
    assert!(!message.to_string().contains("Private label"));
    let report = message["content"][0]["text"].as_str().unwrap();
    (result.is_error == Some(true), report.to_owned())
}

#[test]
fn switch_intent_changes_once_or_leaves_it_alone_and_then_runs_the_separate_check() {
    for wanted in [true, false] {
        for start in [true, false] {
            let step = if wanted { "turn_on" } else { "turnOff" };
            let mut presses = 0;
            let mut reads = 0;
            let mut state = start;
            let steps =
                format!("{{{step}: {{id: sound}}}}, {{visible: {{id: sound, checked: {wanted}}}}}");
            for repeat in [false, true] {
                let before = reads;
                let (failed, report) = play(&steps, |request| {
                    if request.tool == "tap" {
                        assert_eq!(
                            json!(request.arguments),
                            json!({"ref":"@e1","if_checked":!wanted})
                        );
                        assert_eq!(request.operation().unwrap().0, "tap");
                        assert_ne!(state, wanted);
                        presses += 1;
                        state = wanted;
                        return Ok(json!({"reach":"verified","point":[70,52]}).to_string());
                    }
                    assert_eq!(request.tool, "query_ui_tree");
                    reads += 1;
                    Ok(screen(json!([control(state)])).to_string())
                });
                assert!(!failed, "{report}");
                assert_eq!(presses, usize::from(start != wanted));
                if repeat || start == wanted {
                    assert_eq!(reads - before, 4);
                    assert!(
                        report.contains("already_satisfied") && !report.contains("confirmed"),
                        "{report}"
                    );
                } else {
                    assert_eq!(reads - before, 6);
                    assert!(
                        report.contains("changed") && report.contains("confirmed"),
                        "{report}"
                    );
                }
            }
        }
    }
}

#[test]
fn watch_reports_switch_steps_once_even_when_the_last_press_is_uncertain() {
    let mut checked = false;
    let mut presses = 0;
    let mut events = Vec::new();
    let result = connected_online(
        Source::Inline(
            "steps: [{turnOn: {id: sound}}, {turn_on: {id: sound}}, {turnOff: {id: sound}}, back]"
                .into(),
        ),
        &CancellationToken::new(),
        Some(3),
        FleetPolicy::default(),
        |request| match request.tool.as_str() {
            tether_hub_link::agent::ACTIVITY => {
                let event = Value::Object(request.arguments);
                assert!(tether_hub_link::watch::Activity::parse(&event.to_string()).is_some());
                events.push(event);
                Ok(String::new())
            }
            "query_ui_tree" => Ok(screen(json!([control(checked)])).to_string()),
            "tap" => {
                assert_eq!(request.arguments["if_checked"], checked);
                presses += 1;
                if presses == 1 {
                    checked = true;
                    Ok(json!({"reach":"verified","point":[70,52]}).to_string())
                } else {
                    Ok(String::new()) // No receipt. A second press could reverse the change.
                }
            }
            _ => panic!("unexpected operation after an uncertain press"),
        },
    )
    .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert!(json!(result).to_string().contains("uncertain"));
    assert_eq!(presses, 2);
    let event = |step, action: &str, status: &str| json!({"flow":3,"step":step,"action":action,"status":status});
    assert_eq!(
        events,
        [
            event(1, "turn_on", "running"),
            event(1, "turn_on", "passed"),
            event(2, "turn_on", "running"),
            event(2, "turn_on", "passed"),
            event(3, "turn_off", "running"),
            event(3, "turn_off", "failed"),
        ]
    );
}

#[test]
fn a_late_restore_can_avoid_the_press_and_a_late_change_never_repeats_it() {
    for restore in [true, false] {
        let mut presses = 0;
        let mut reads = 0;
        let (failed, report) = play("{turnOn: {id: sound}}", |request| {
            if request.tool == "tap" {
                presses += 1;
                return Ok(json!({"reach":"verified"}).to_string());
            }
            assert_eq!(request.tool, "query_ui_tree");
            reads += 1;
            let current = if restore { reads > 1 } else { reads > 3 };
            Ok(screen(json!([control(current)])).to_string())
        });
        assert!(!failed, "{report}");
        assert_eq!((reads, presses), if restore { (3, 0) } else { (5, 1) });
    }
}

#[test]
fn an_unreadable_or_unsupported_target_never_enters_the_press_path() {
    for field in [
        "legacy",
        "missing",
        "disabled",
        "ambiguous",
        "radio",
        "invalid ref",
        "zero",
        "leading zero",
        "overflow",
        "duplicate ref",
        "changed",
    ] {
        let mut reads = 0;
        let (failed, report) = play("{turn_on: {id: sound}}", |request| {
            assert_eq!(request.tool, "query_ui_tree");
            reads += 1;
            let mut tree = screen(json!([control(false)]));
            let row = &mut tree["elements"][0];
            match field {
                "legacy" => {
                    tree.as_object_mut().unwrap().remove("checkedTap");
                }
                "missing" => row["checked"] = Value::Null,
                "disabled" => row["enabled"] = json!(false),
                "ambiguous" => tree["elements"] = json!([control(false), control(true)]),
                "radio" => row["role"] = json!("RadioButton"),
                "invalid ref" => row["ref"] = json!(""),
                "zero" => row["ref"] = json!("@e0"),
                "leading zero" => row["ref"] = json!("@e01"),
                "overflow" => row["ref"] = json!("@e18446744073709551616"),
                "duplicate ref" => {
                    let mut other = control(true);
                    other["identifier"] = json!("other");
                    tree["elements"] = json!([control(false), other]);
                }
                "changed" if reads > 1 => row["role"] = json!("Checkbox"),
                _ => (),
            }
            Ok(tree.to_string())
        });
        assert!(failed && report.contains("refused"), "{field}: {report}");
        assert!(reads <= 2);
    }
}

#[test]
fn a_refusal_a_lost_receipt_a_takeover_and_a_wrong_result_are_distinct_and_final() {
    for (failure, expected) in [
        ("covered", "refused"),
        ("stale", "refused"),
        ("lost", "uncertain"),
        ("incomplete", "uncertain"),
        ("takeover", "uncertain"),
        ("wrong", "failed"),
    ] {
        let mut presses = 0;
        let mut reads = 0;
        let (failed, report) = play("{turnOn: {id: sound, within: 1}}, back", |request| {
            if request.tool == "tap" {
                presses += 1;
                return match failure {
                    "covered" => Err(tether_core::tools::reach::COVERED),
                    "stale" => Err(tether_core::tools::reach::STATE_CHANGED),
                    "lost" => Err("Connection lost"),
                    "incomplete" => Ok(String::new()),
                    _ => Ok(json!({"reach":"verified"}).to_string()),
                };
            }
            assert_eq!(request.tool, "query_ui_tree");
            reads += 1;
            if failure == "takeover" && presses > 0 {
                return Err("Control lost");
            }
            Ok(screen(json!([control(false)])).to_string())
        });
        assert!(failed, "{failure}: {report}");
        let case: Value = serde_json::from_str(&report).unwrap();
        assert_eq!(
            case["steps"][0]["state_change"], expected,
            "{failure}: {report}"
        );
        assert_eq!(presses, 1);
        if !matches!(failure, "wrong" | "takeover") {
            assert_eq!(reads, 2);
        }
    }
}

#[test]
fn a_guarded_fleet_tap_cannot_name_a_second_target_or_hold() {
    for extra in [
        json!({"ref":"@e1","if_checked":"false"}),
        json!({"ref":"@e1","if_checked":null}),
        json!({"if_checked":true}),
        json!({"ref":"@e1","if_checked":true,"holdMs":20}),
        json!({"ref":"@e1","if_checked":false,"x":1,"y":2}),
    ] {
        assert!(fleet_request(LocalTool::Tap, extra).is_none());
    }
}

fn after_press(
    mut observe: impl FnMut(usize, &CancellationToken) -> Result<bool, &'static str>,
) -> super::super::Case {
    let flow = reviewed_flow(Source::Inline(
        "steps: [{turnOn: {id: sound, within: 1}}]".into(),
    ))
    .unwrap();
    let cancel = CancellationToken::new();
    let mut presses = 0;
    let mut observations = 0;
    let mut reply = |request: Request| match request.tool.as_str() {
        PREPARE_NETWORK => Ok(NETWORK_READY.into()),
        "tap" => {
            assert_eq!(request.arguments["if_checked"], false);
            presses += 1;
            Ok(json!({"reach":"verified"}).to_string())
        }
        "query_ui_tree" => {
            let checked = if presses == 0 {
                false
            } else {
                observations += 1;
                observe(observations, &cancel)?
            };
            Ok(screen(json!([control(checked)])).to_string())
        }
        _ => panic!("unexpected operation"),
    };
    let case = switch_clock::paused(|| {
        run_connected(
            &flow,
            &Bindings::new(),
            &cancel,
            None,
            FleetPolicy::default(),
            &mut reply,
            |_, _, _| Ok(()),
        )
    })
    .unwrap();
    assert_eq!(presses, 1);
    assert!(observations > 0);
    assert_eq!(case.steps[0].evidence.reach, Some("verified"));
    case
}

fn assert_uncertain(case: super::super::Case) {
    // Only product failures are eligible for --retries.
    assert_eq!(case.last_outcome(), "environment");
    let evidence = &case.steps[0].evidence;
    assert_eq!(evidence.state_change, Some("uncertain"));
    assert_eq!(evidence.effect, None);
    assert!(evidence.message.is_some());
}

#[test]
fn a_late_wrong_read_cannot_authorize_a_retry() {
    // The first two reads cost one 200 ms poll. The first read after the
    // press is late if it takes the remaining 800 ms, even at equality.
    for millis in [800, 801] {
        assert_uncertain(after_press(|read, _| {
            assert_eq!(read, 1);
            switch_clock::advance(Duration::from_millis(millis));
            Ok(false)
        }));
    }
}

#[test]
fn a_late_read_after_a_timely_wrong_value_still_blocks_a_retry() {
    let mut reads = 0;
    let case = after_press(|count, _| {
        reads = count;
        if count == 2 {
            switch_clock::advance(Duration::from_secs(1));
        }
        Ok(false)
    });
    assert_eq!(reads, 2);
    assert_uncertain(case);
}

#[test]
fn cancellation_during_the_confirming_read_cannot_claim_success() {
    let mut reads = 0;
    assert_uncertain(after_press(|read, cancel| {
        reads = read;
        if read == 2 {
            cancel.cancel();
        }
        Ok(true)
    }));
    assert_eq!(reads, 2);
}

#[test]
fn a_refusal_during_verification_cannot_authorize_a_retry() {
    assert_uncertain(after_press(|_, _| Err(tether_core::tools::reach::COVERED)));
}

#[test]
fn timely_observations_still_distinguish_a_change_from_a_wrong_state() {
    let changed = after_press(|_, _| Ok(true));
    assert_eq!(changed.last_outcome(), "passed");
    assert_eq!(changed.steps[0].evidence.state_change, Some("changed"));
    assert_eq!(changed.steps[0].evidence.effect, Some("confirmed"));

    // Repeated timely wrong observations and one ending 1 ms before the
    // deadline must both produce a definite failure, with no second press.
    for (duration, expected_reads) in [(0, 4), (799, 1)] {
        let mut reads = 0;
        let wrong = after_press(|read, _| {
            reads = read;
            switch_clock::advance(Duration::from_millis(duration));
            Ok(false)
        });
        assert_eq!(reads, expected_reads);
        assert_eq!(wrong.last_outcome(), "product");
        assert_eq!(wrong.steps[0].evidence.state_change, Some("failed"));
        assert_eq!(wrong.steps[0].evidence.effect, Some("failed"));
    }
}

#[test]
fn cancellation_during_an_already_satisfied_read_never_reports_a_pass() {
    for stop in [1, 2] {
        let flow = reviewed_flow(Source::Inline(
            "steps: [{turnOn: {id: sound, within: 2}}]".into(),
        ))
        .unwrap();
        let cancel = CancellationToken::new();
        let mut reads = 0;
        let case = run_connected(
            &flow,
            &Bindings::new(),
            &cancel,
            None,
            FleetPolicy::default(),
            &mut |request| match request.tool.as_str() {
                PREPARE_NETWORK => Ok(NETWORK_READY.into()),
                "query_ui_tree" => {
                    reads += 1;
                    if reads == stop {
                        cancel.cancel();
                    }
                    Ok(screen(json!([control(true)])).to_string())
                }
                _ => panic!("a cancelled observation must send no input"),
            },
            |_, _, _| Ok(()),
        )
        .unwrap();
        assert_eq!(reads, stop);
        assert_eq!(case.last_outcome(), "environment");
        assert_eq!(case.steps[0].status, "failed");
        assert_eq!(case.steps[0].evidence.state_change, Some("refused"));
        assert_eq!(case.steps[0].evidence.reach, None);
    }
}
