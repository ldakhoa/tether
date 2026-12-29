use super::*;

fn control(checked: bool) -> Value {
    json!({"ref":"@e1", "identifier":"sound","label":"Private label","role":"Switch","enabled":true,
        "center":{"x":70,"y":52},"checked":checked})
}

fn screen(elements: Value) -> Value {
    json!({"checkedTap":true, "screen":{"width":300,"height":500},"elements":elements})
}

fn play(steps: &str, call: impl FnMut(Request) -> Result<String, &'static str>) -> (bool, String) {
    let result = connected_online(
        Source::Inline(format!("steps: [{steps}]")),
        &CancellationToken::new(),
        None,
        FleetPolicy::default(),
        call,
    )
    .unwrap();
    let report = json!(result).to_string();
    assert!(!report.contains("Private label"));
    (result.is_error == Some(true), report)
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
        assert!(
            failed && report.contains(expected) && report.contains("state_change"),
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
