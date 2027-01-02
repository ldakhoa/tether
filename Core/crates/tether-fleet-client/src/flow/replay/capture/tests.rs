use super::*;

const APP: &str = "com.example.Notes";
const PRIVATE: &str = "hidden-test-value";

fn request(tool: &str, args: Value) -> Request {
    Request {
        tool: tool.into(),
        arguments: args.as_object().unwrap().clone(),
    }
}

fn button() -> Value {
    json!({"ref":"@e1","role":"Button","label":"Continue","identifier":"next","enabled":true,
        "center":{"x":80,"y":100},"frame":{"x":40,"y":80,"width":80,"height":40}})
}

fn tree(elements: Value) -> String {
    json!({"screen":{"width":400,"height":800},"elements":elements}).to_string()
}

fn screen(elements: Value) -> Snapshot {
    screen::parse(&tree(elements)).unwrap()
}

fn data(result: CallToolResult) -> Value {
    serde_json::from_str(json!(result)["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn capture() -> Capture {
    let mut capture = Capture::new("device".into());
    let launch = capture
        .prepare(
            &request("launch_app", json!({"buildId":7})),
            None,
            Some(APP),
        )
        .unwrap();
    capture.record(launch, None, None);
    capture
}

fn record(
    capture: &mut Capture,
    tool: &str,
    args: Value,
    before: Option<&Snapshot>,
    after: Option<&Snapshot>,
) {
    let step = capture.prepare(&request(tool, args), before, None).unwrap();
    capture.record(step, before, after);
}

fn verify(
    capture: &mut Capture,
    selection: Value,
    mut call: impl FnMut(Request) -> Result<String, &'static str>,
) -> Value {
    let selection = serde_json::from_value(selection).unwrap();
    data(capture.verify(selection, &CancellationToken::new(), || None, &mut call))
}

fn success(request: Request) -> Result<String, &'static str> {
    match request.tool.as_str() {
        tether_hub_link::agent::PREPARE_CAPTURE => {
            assert!(request.arguments.is_empty());
            Ok(tether_hub_link::agent::CAPTURE_READY.into())
        }
        tether_hub_link::agent::PREPARE_NETWORK => {
            assert!(request.arguments.is_empty());
            Ok(tether_hub_link::agent::NETWORK_READY.into())
        }
        "check_flow" => {
            assert_eq!(
                json!(request.arguments),
                json!({"buildId":7,"bundle_id":APP,"requireInstalled":true})
            );
            Ok("build-ready".into())
        }
        "query_ui_tree" => Ok(tree(json!([button()]))),
        "launch_app" | "clear_app_data" => {
            assert_eq!(json!(request.arguments), json!({"bundle_id":APP}));
            Ok("Done".into())
        }
        _ => Ok("Done".into()),
    }
}

fn watched(
    capture: &mut Capture,
    exports: Option<bool>,
    mut device: impl FnMut(Request) -> Result<String, &'static str>,
) -> (Value, Vec<Value>) {
    use tether_hub_link::watch::capture::{Marker, Session, Update};
    let mut hub = Session::default();
    if let Some(exports) = exports {
        assert!(matches!(
            hub.accept(Marker::Enable { exports }.request().arguments),
            Some(Update::Enabled)
        ));
    }
    let mut events = Vec::new();
    let mut flow = 0;
    let result = capture.verify(
        serde_json::from_value(json!({"name":"Demo capture"})).unwrap(),
        &CancellationToken::new(),
        || {
            flow += 1;
            Some(WatchPass { flow, exports })
        },
        &mut |request| {
            if request.tool != tether_hub_link::agent::ACTIVITY {
                return device(request);
            }
            let Some(Update::Broadcast(event)) = hub.accept(request.arguments) else {
                panic!("hub rejected activity")
            };
            events.push(event);
            Ok(String::new())
        },
    );
    (data(result), events)
}

#[test]
fn watch_exports_require_negotiation_and_never_include_private_input() {
    for exports in [None, Some(false), Some(true)] {
        let mut capture = capture();
        record(
            &mut capture,
            "type_text",
            json!({"text":PRIVATE}),
            None,
            None,
        );
        let (result, events) = watched(&mut capture, exports, success);
        assert_eq!(result["verified"], true);
        let log = json!(events).to_string();
        assert!(!log.contains(PRIVATE));
        assert_eq!(log.contains("Demo capture"), exports == Some(true));
        assert_eq!(log.contains(APP), exports == Some(true));
        if exports.is_none() {
            assert!(
                events
                    .iter()
                    .all(|event| event.get("verification").is_none())
            );
            continue;
        }
        assert_eq!(events[0]["verification"]["attempt"], 1);
        assert_eq!(events[1]["action"], "clear_state");
        let last = &events.last().unwrap()["result"];
        assert_eq!(last["status"], "passed");
        if exports == Some(true) {
            assert_eq!(last["yaml"], result["yaml"]);
            assert!(last["yaml"].as_str().unwrap().contains("secret:"));
        } else {
            assert!(last.get("yaml").is_none());
        }
    }
}

#[test]
fn watch_distinguishes_preflight_reset_and_later_failures_without_raw_errors() {
    let mut capture = capture();
    record(
        &mut capture,
        "press_key",
        json!({"key":"enter"}),
        None,
        None,
    );
    for (index, failed) in ["check_flow", "clear_app_data", "launch_app", "press_key"]
        .iter()
        .enumerate()
    {
        let (result, events) = watched(&mut capture, Some(true), |request| {
            if request.tool == *failed {
                Err(PRIVATE)
            } else {
                success(request)
            }
        });
        assert_eq!(result["verified"], false);
        assert_eq!(events[0]["verification"]["attempt"], index + 1);
        assert!(!json!(events).to_string().contains(PRIVATE));
        let expected = if index == 0 {
            json!({"status":"unavailable"})
        } else {
            json!({"status":"failed","step":index})
        };
        assert_eq!(events.last().unwrap()["result"], expected);
    }
}

#[test]
fn a_build_launch_and_work_are_both_required() {
    for tool in [
        "install_app",
        "query_ui_tree",
        "screenshot",
        "boot_device",
        "clear_app_data",
    ] {
        assert!(!Capture::records(tool));
    }
    let mut empty = Capture::default();
    record(
        &mut empty,
        "launch_app",
        json!({"bundle_id":APP}),
        None,
        None,
    );
    record(&mut empty, "press_key", json!({"key":"return"}), None, None);
    assert!(
        verify(&mut empty, json!({}), |_| panic!())["reason"]
            .as_str()
            .unwrap()
            .contains("buildId")
    );
    let result = verify(&mut capture(), json!({}), |_| panic!());
    assert_eq!(result["refused"][0]["code"], "nothing-done");
    assert!(serde_json::from_value::<Selection>(json!({"yaml":"steps: [back]"})).is_err());
    assert!(
        serde_json::from_value::<Selection>(
            json!({"secrets":[{"step":2,"name":"KEY","text":"value"}]})
        )
        .is_err()
    );
}

#[test]
fn keys_and_written_typing_are_stopped_before_any_input() {
    let mut capture = capture();
    for key in ["a", "A", "space", "Space", "1", "!", " ", "\t", "unknown"] {
        assert!(
            capture
                .prepare(&request("press_key", json!({"key":key})), None, None)
                .is_err()
        );
    }
    for key in ["return", "backspace", "Escape", "left", "tab"] {
        assert!(
            capture
                .prepare(&request("press_key", json!({"key":key})), None, None)
                .is_ok()
        );
    }
    for yaml in [
        "steps: [back, {type: input}]",
        "steps: [back, {key: space}]",
        "steps: [back, {key: a}]",
        "steps: [back, {type: {secret: NAME}}]",
        "variables: {letter: b}\nsteps: [back, {key: '${letter}'}]",
    ] {
        let result = capture.run_flow(
            Source::Inline(yaml.into()),
            &CancellationToken::new(),
            None,
            FleetPolicy::default(),
            &mut |_| panic!("no calls"),
        );
        assert!(result.is_err());
    }
    assert_eq!(capture.steps.len(), 1);
}

#[test]
fn verification_preserves_native_replacement_and_the_keyboard_action_without_leaking_secrets() {
    let normal = screen(
        json!([{"ref":"@e2","center":{"x":10,"y":10},"role":"TextField","focused":true,"secure":false,"enabled":true}]),
    );
    let mut capture = capture();
    for (text, before) in [("guest", Some(&normal)), (PRIVATE, None)] {
        record(
            &mut capture,
            "type_text",
            json!({"text":text,"clear":true}),
            before,
            None,
        );
    }
    record(
        &mut capture,
        "press_key",
        json!({"key":"ime_action"}),
        None,
        None,
    );
    let listing = data(capture.list(1, 20));
    assert_eq!(listing["steps"][2]["clear"], true);
    assert!(!listing.to_string().contains(PRIVATE));
    let mut sent = Vec::new();
    let result = verify(&mut capture, json!({}), |request| {
        if matches!(request.tool.as_str(), "type_text" | "press_key") {
            sent.push(json!(request.arguments));
        }
        success(request)
    });
    assert_eq!(result["verified"], true, "{result}");
    assert_eq!(
        sent,
        vec![
            json!({"text":"guest","clear":true}),
            json!({"text":PRIVATE,"clear":true}),
            json!({"key":"ime_action"}),
            json!({"text":"guest","clear":true}),
            json!({"text":PRIVATE,"clear":true}),
            json!({"key":"ime_action"})
        ]
    );
    assert!(!result.to_string().contains(PRIVATE));
    let yaml = result["yaml"].as_str().unwrap();
    assert_eq!(yaml.matches("clear: true").count(), 2);
    assert!(yaml.contains("ime_action"));
}

#[test]
fn only_explicit_unambiguous_nonsecure_focus_can_produce_plain_text() {
    let plain = json!({"ref":"@e2","center":{"x":10,"y":10},"role":"TextField","focused":true,"secure":false,"enabled":true});
    for (field, secret) in [
        ("focused", json!(false)),
        ("secure", Value::Null),
        ("enabled", json!(false)),
        ("role", json!("Button")),
        ("role", json!("SecureTextField")),
    ] {
        let mut modified = plain.clone();
        modified[field] = secret;
        assert_ne!(screen::field(Some(&screen(json!([modified])))), Some(false));
    }
    assert_eq!(screen::field(Some(&screen(json!([plain, plain])))), None);
    let normal = screen(json!([plain]));
    let mut capture = capture();
    let mut secure = plain.clone();
    secure["secure"] = json!(true);
    let password = screen(json!([secure]));
    for (value, focus) in [
        ("guest", Some(&normal)),
        (PRIVATE, Some(&password)),
        (PRIVATE, Some(&normal)),
        ("secret2", Some(&password)),
        ("unknown", None),
        ("one\ttwo", Some(&normal)),
        ("one\rtwo", Some(&normal)),
        ("one\ntwo", Some(&normal)),
        ("${VAR}", Some(&normal)),
    ] {
        record(
            &mut capture,
            "type_text",
            json!({"text":value}),
            focus,
            None,
        );
    }
    let listed = data(capture.list(1, 20));
    assert!(!listed.to_string().contains(PRIVATE));
    assert_eq!(listed["steps"][1]["secret"], false);
    assert!(
        listed["steps"].as_array().unwrap()[2..]
            .iter()
            .all(|step| step["secret"] == true)
    );
    let mut typed = Vec::new();
    let mut activity = Vec::new();
    let result = data(capture.verify(
        Selection::default(),
        &CancellationToken::new(),
        || {
            Some(WatchPass {
                flow: 1,
                exports: Some(false),
            })
        },
        &mut |request| {
            if request.tool == "type_text" {
                typed.push(request.arguments["text"].clone());
            }
            if request.tool == tether_hub_link::agent::ACTIVITY {
                activity.push(json!(request.arguments));
            }
            success(request)
        },
    ));
    assert_eq!(result["verified"], true, "{result}");
    let one_pass = json!([
        "guest", PRIVATE, PRIVATE, "secret2", "unknown", "one\ttwo", "one\rtwo", "one\ntwo",
        "${VAR}"
    ]);
    let values = one_pass.as_array().unwrap();
    assert_eq!(typed.len(), 2 * values.len());
    for pass in typed.chunks_exact(values.len()) {
        assert_eq!(pass, values);
    }
    for private in [PRIVATE, "secret2", "unknown", "${VAR}"] {
        assert!(!result.to_string().contains(private));
        assert!(!json!(activity).to_string().contains(private));
    }
    let yaml = result["yaml"].as_str().unwrap();
    for expected in ["guest", "PASSWORD", "PASSWORD_2", "SECRET", "SECRET_2"] {
        assert!(yaml.contains(expected));
    }
}

#[test]
fn invalid_ranges_names_and_choices_never_dispatch_a_reset() {
    let mut capture = capture();
    for text in [PRIVATE, "another-example", PRIVATE] {
        record(&mut capture, "type_text", json!({"text":text}), None, None);
    }
    for (selection, code) in [
        (json!({"from":0}), "bad-range"),
        (json!({"from":3,"to":2}), "bad-range"),
        (json!({"to":5}), "bad-range"),
        (json!({"drop":[0]}), "out-of-range"),
        (json!({"drop":[5]}), "out-of-range"),
        (json!({"expect":[{"step":2,"candidate":0}]}), "no-candidate"),
        (json!({"expect":[{"step":5,"candidate":1}]}), "out-of-range"),
        (json!({"secrets":[{"step":0,"name":"NAME"}]}), "not-secret"),
        (json!({"secrets":[{"step":1,"name":"NAME"}]}), "not-secret"),
        (
            json!({"secrets":[{"step":2,"name":"2NAME"}]}),
            "bad-secret-name",
        ),
        (
            json!({"secrets":[{"step":2,"name":"NAME-1"}]}),
            "bad-secret-name",
        ),
        (
            json!({"secrets":[{"step":2,"name":"NAME"},{"step":3,"name":"NAME"}]}),
            "secret-name-taken",
        ),
        (json!({"name":PRIVATE}), "bad-name"),
    ] {
        let result = verify(&mut capture, selection, |_| {
            panic!("refused before device calls")
        });
        assert_eq!(result["verified"], false);
        assert_eq!(result["refused"][0]["code"], code);
        assert!(result.get("yaml").is_none());
        assert!(!result.to_string().contains(PRIVATE));
    }
    let success = verify(
        &mut capture,
        json!({"from":2,"secrets":[{"step":2,"name":"_TEST2"},{"step":4,"name":"_TEST2"}]}),
        success,
    );
    assert_eq!(
        success["yaml"].as_str().unwrap().matches("_TEST2").count(),
        2
    );
}

#[test]
fn gestures_prefer_unique_visible_anchors_and_reject_unsafe_fractions() {
    let capture = capture();
    let single = screen(json!([button()]));
    for args in [
        json!({"ref":"@e1"}),
        json!({"identifier":"next"}),
        json!({"x":80,"y":100}),
    ] {
        let step = capture
            .prepare(&request("tap", args), Some(&single), None)
            .unwrap();
        assert_eq!(step.value, json!({"tap":{"id":"next"}}));
    }
    let duplicate = screen(json!([button(), button()]));
    let step = capture
        .prepare(
            &request("tap", json!({"x":80,"y":100,"holdMs":450})),
            Some(&duplicate),
            None,
        )
        .unwrap();
    assert_eq!(
        step.value,
        json!({"long_press":{"target":[0.2,0.125],"duration_ms":450},"viewport":[400.0,800.0]})
    );
    for args in [
        json!({"ref":"@e10"}),
        json!({"x":-1,"y":1}),
        json!({"x":10,"y":801}),
    ] {
        assert!(
            capture
                .prepare(&request("tap", args), Some(&single), None)
                .is_err()
        );
    }
    assert!(
        capture
            .prepare(&request("tap", json!({"x":1,"y":1})), None, None)
            .is_err()
    );
}

#[test]
fn captured_swipes_keep_the_dispatched_duration_on_both_passes() {
    let snapshot = screen(json!([]));
    let swipe = |duration: Option<Value>| {
        let mut args = json!({"from_x":10,"from_y":20,"to_x":100,"to_y":300});
        if let Some(ms) = duration {
            args["duration_ms"] = ms;
        }
        request("swipe", args)
    };
    for (duration, expected) in [
        (None, 300),
        (Some(json!(875)), 875),
        (Some(json!(875.0)), 875),
        (Some(json!("875")), 875),
    ] {
        let mut capture = capture();
        let gesture = swipe(duration);
        let step = capture.prepare(&gesture, Some(&snapshot), None).unwrap();
        assert_eq!(step.value["swipe"]["duration_ms"], expected);
        capture.record(step, Some(&snapshot), None);
        let mut times = Vec::new();
        let result = verify(&mut capture, json!({}), |request| {
            if request.tool == "swipe" {
                times.push(request.arguments["duration_ms"].clone());
            }
            success(request)
        });
        assert_eq!(result["verified"], true, "{result}");
        assert_eq!(times, [json!(expected), json!(expected)]);
        let yaml: Value = serde_yaml_ng::from_str(result["yaml"].as_str().unwrap()).unwrap();
        assert_eq!(yaml["steps"][2]["swipe"]["duration_ms"], expected);
    }
    let capture = capture();
    for invalid in [
        json!(null),
        json!(0),
        json!(60001),
        json!(875.5),
        json!("bad"),
    ] {
        assert!(
            capture
                .prepare(&swipe(Some(invalid)), Some(&snapshot), None)
                .is_err()
        );
    }
    let mut unsupported = swipe(None);
    unsupported
        .arguments
        .insert("durationMs".into(), json!(875));
    assert!(unsupported.operation().is_none());
    assert!(
        capture
            .prepare(&unsupported, Some(&snapshot), None)
            .is_err()
    );
    let tree = screen(json!([button()]));
    for hold in [
        json!(null),
        json!("875"),
        json!(875.0),
        json!(0),
        json!(60001),
    ] {
        let invalid = request("tap", json!({"ref":"@e1","holdMs":hold}));
        assert!(invalid.operation().is_none());
        assert!(capture.prepare(&invalid, Some(&tree), None).is_err());
    }
}

#[test]
fn explicit_offsets_respect_the_visible_half_open_edges_and_the_last_point_inside() {
    let capture = capture();
    let press = |at: [f64; 2]| request("tap", json!({"identifier":"next","at":at}));
    let mut clipped = button();
    clipped["visibleFrame"] = json!({"x":40,"y":80,"width":40,"height":20});
    let tree = screen(json!([clipped]));
    for at in [[0.5, 0.25], [0.25, 0.5]] {
        assert!(capture.prepare(&press(at), Some(&tree), None).is_err());
    }
    assert!(
        capture
            .prepare(&press([0.49, 0.49]), Some(&tree), None)
            .is_ok()
    );
    // At the far end of the full frame, the host touches half a point inside.
    for (width, allowed) in [(79.5, false), (79.75, true), (80.0, true)] {
        clipped["visibleFrame"]["width"] = json!(width);
        clipped["visibleFrame"]["height"] = json!(40);
        let tree = screen(json!([clipped]));
        assert_eq!(
            capture
                .prepare(&press([1.0, 1.0]), Some(&tree), None)
                .is_ok(),
            allowed
        );
    }
    let mut edge = button();
    edge["frame"]["x"] = json!(360);
    assert!(
        capture
            .prepare(&press([0.5, 0.5]), Some(&screen(json!([edge]))), None)
            .is_err()
    );
}

#[test]
fn rounding_cannot_move_a_press_across_a_clip_or_make_it_a_switch_command() {
    let capture = capture();
    let mut item = button();
    item["role"] = json!("Switch");
    item["checked"] = json!(false);
    let tree = |item: &Value| {
        screen::parse(
            &json!({
                "checkedTap":true,"screen":{"width":400,"height":800},"elements":[item]
            })
            .to_string(),
        )
        .unwrap()
    };
    let receipt = r#"{"reach":"verified"}"#;
    let center = request("tap", json!({"x":80,"y":100}));
    let full = tree(&item);
    let step = capture.prepare(&center, Some(&full), None).unwrap();
    assert!(screen::watch_switch(&step, &full, receipt));
    let near = request("tap", json!({"x":80.001,"y":100}));
    let step = capture.prepare(&near, Some(&full), None).unwrap();
    assert!(step.review);
    assert_eq!(
        step.value,
        json!({"tap":[80.001 / 400.0, 0.125],"viewport":[400.0,800.0]})
    );
    assert!(!screen::watch_switch(&step, &full, receipt));

    item["visibleFrame"] = json!({"x":40,"y":80,"width":79.75,"height":40});
    let partial = tree(&item);
    let step = capture.prepare(&center, Some(&partial), None).unwrap();
    assert!(!screen::watch_switch(&step, &partial, receipt));

    item["visibleFrame"]["width"] = json!(60);
    let partial = tree(&item);
    let near_edge = request("tap", json!({"x":99.999,"y":100,"holdMs":750}));
    let step = capture.prepare(&near_edge, Some(&partial), None).unwrap();
    assert!(step.review);
    assert_eq!(
        step.value,
        json!({"long_press":{"target":[99.999 / 400.0,0.125],"duration_ms":750},"viewport":[400.0,800.0]})
    );
    assert!(screen::reanchor(&step.value, &partial, &capture.private).is_none());
}

#[test]
fn coordinate_flows_refuse_mismatched_or_unknown_size_before_reset() {
    let mut capture = capture();
    record(
        &mut capture,
        "swipe",
        json!({"from_x":10,"from_y":20,"to_x":100,"to_y":300}),
        Some(&screen(json!([]))),
        None,
    );
    for tree in [
        "invalid",
        r#"{"screen":{"width":800,"height":400},"elements":[]}"#,
    ] {
        let result = verify(&mut capture, json!({}), |request| {
            assert_eq!(request.tool, "query_ui_tree");
            Ok(tree.into())
        });
        assert_eq!(result["verified"], false);
        assert!(result.get("yaml").is_none());
    }
    let result = verify(&mut capture, json!({}), success);
    assert!(result["yaml"].as_str().unwrap().contains("Fragile: #2"));
}

#[test]
fn private_values_are_not_anchors_choices_or_feedback() {
    let mut capture = capture();
    let mut echo = button();
    echo["label"] = json!(format!("Copy {PRIVATE}"));
    let after = screen(json!([echo]));
    record(
        &mut capture,
        "type_text",
        json!({"text":PRIVATE}),
        None,
        Some(&after),
    );
    record(
        &mut capture,
        "tap",
        json!({"identifier":"next"}),
        Some(&after),
        Some(&after),
    );
    let list = data(capture.list(1, 10));
    assert!(!list.to_string().contains(PRIVATE));
    assert_eq!(list["steps"][1]["candidates"], json!([]));
    assert_eq!(list["steps"][2]["target"], "coordinates");
    let result = verify(&mut capture, json!({}), success);
    assert_eq!(result["verified"], true);
    assert!(!result.to_string().contains(PRIVATE));
    assert!(
        result["yaml"]
            .as_str()
            .unwrap()
            .contains("Private element name withheld")
    );
}

#[test]
fn appeared_and_preexisting_choices_are_distinct_and_only_selected_checks_are_run() {
    let mut capture = capture();
    let empty = screen(json!([]));
    let next = screen(json!([button()]));
    record(
        &mut capture,
        "press_key",
        json!({"key":"enter"}),
        Some(&empty),
        Some(&next),
    );
    record(
        &mut capture,
        "press_button",
        json!({"button":"home"}),
        Some(&next),
        Some(&next),
    );
    let page = data(capture.list(2, 1));
    assert_eq!(page["nextFrom"], 3);
    assert_eq!(page["steps"][0]["candidates"][0]["before"], false);
    assert_eq!(
        data(capture.list(3, 1))["steps"][0]["candidates"][0]["before"],
        true
    );
    let choice = json!({"expect":[{"step":2,"candidate":1}]});
    let result = verify(&mut capture, choice, success);
    let yaml = result["yaml"].as_str().unwrap();
    assert!(yaml.contains("visible:") && yaml.contains("exact: true"));
    assert!(!yaml.contains("Warning: no expectation"));
    let result = verify(
        &mut capture,
        json!({"expect":[{"step":3,"candidate":1}]}),
        success,
    );
    assert!(
        result["yaml"]
            .as_str()
            .unwrap()
            .contains("Warning: no expectation")
    );
    let result = verify(
        &mut capture,
        json!({"expect":[{"step":2,"candidate":1}],"drop":[2]}),
        |_| panic!(),
    );
    assert_eq!(result["refused"][0]["code"], "no-candidate");
}

#[test]
fn missing_build_approval_cancellation_and_failed_actions_never_export_yaml() {
    let mut capture = capture();
    for key in ["enter", "escape"] {
        record(&mut capture, "press_key", json!({"key":key}), None, None);
    }
    for failed in [
        "check_flow",
        tether_hub_link::agent::PREPARE_CAPTURE,
        "clear_app_data",
        "launch_app",
        "press_key",
    ] {
        let mut stopped = false;
        let result = verify(&mut capture, json!({}), |request| {
            assert!(!stopped);
            if request.tool == failed {
                stopped = true;
                return Err(PRIVATE);
            }
            success(request)
        });
        assert!(stopped);
        if failed == tether_hub_link::agent::PREPARE_CAPTURE {
            assert_eq!(result["reason"], super::super::CAPTURE_FAILURE);
            assert!(result.get("step").is_none());
        }
        assert_eq!(result["verified"], false);
        assert!(result.get("yaml").is_none());
        assert!(!result.to_string().contains(PRIVATE));
    }
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = data(capture.verify(Selection::default(), &token, || None, &mut |_| panic!()));
    assert_eq!(cancelled["verified"], false);
    let result = verify(&mut capture, json!({"drop":[2]}), success);
    assert!(
        result["yaml"]
            .as_str()
            .unwrap()
            .contains("dropped-after-verify-failure: #2")
    );
    assert_eq!(capture.steps.len(), 3);
}

#[test]
fn clean_capture_pins_the_launch_and_rechecks_disposability_before_each_pass() {
    let mut capture = capture();
    capture.reset_build = Some(7);
    for fields in [json!({"bundle_id":APP}), json!({"buildId":8})] {
        assert!(
            capture
                .prepare(&request("launch_app", fields), None, Some(APP))
                .is_err()
        );
    }
    assert!(
        capture
            .prepare(
                &request("launch_app", json!({"buildId":7})),
                None,
                Some(APP)
            )
            .is_ok()
    );
    for build_id in [None, Some(8)] {
        for action in ["launch", "clear_state"] {
            let body = json!({"app_id":APP,"steps":["back",action]});
            let policy = FleetPolicy {
                build_id,
                clear_state: true,
                require_installation: true,
            };
            assert!(
                capture
                    .run_flow(
                        Source::Inline(body.to_string()),
                        &CancellationToken::new(),
                        None,
                        policy,
                        &mut |_| panic!("mismatched build reached the device")
                    )
                    .is_err()
            );
        }
    }
    record(
        &mut capture,
        "press_key",
        json!({"key":"return"}),
        None,
        None,
    );
    for stop in [1, 2, 3] {
        let mut proofs = 0;
        let mut clears = 0;
        let result = verify(&mut capture, json!({}), |request| {
            if request.tool == "resolve_flow_build" {
                proofs += 1;
                assert_eq!(
                    json!(request.arguments),
                    json!({"buildId":7,"requireDisposable":true})
                );
                return if proofs == stop {
                    Err(PRIVATE)
                } else {
                    Ok(APP.into())
                };
            }
            if request.tool == "clear_app_data" {
                clears += 1;
                assert_eq!(clears, proofs);
            }
            success(request)
        });
        assert_eq!(result["verified"], stop == 3, "{result}");
        assert_eq!(result["yaml"].is_string(), stop == 3);
        assert_eq!(clears, stop - 1);
        assert!(!result.to_string().contains(PRIVATE));
    }
}

#[test]
fn successful_written_prefix_keeps_expanded_selectors_not_launch_arguments() {
    let mut capture = Capture::default();
    let source = Source::Inline("appId: com.example.Notes\nvariables: {target: Continue}\nsteps:\n- launch: {arguments: {flag: test-only}}\n- tap: {label: '${target}', exact: true}\n- back\n- settle".into());
    let policy = FleetPolicy {
        build_id: Some(7),
        clear_state: false,
        require_installation: false,
    };
    let result = capture
        .run_flow(
            source,
            &CancellationToken::new(),
            None,
            policy,
            &mut |request| match request.tool.as_str() {
                "go_back" => Err("not available"),
                "launch_app" => Ok(String::new()),
                _ => success(request),
            },
        )
        .unwrap();
    assert_eq!(result.is_error, Some(true));
    let list = data(capture.list(1, 10));
    assert!(list["steps"][0]["note"].is_string());
    assert!(!list.to_string().contains("test-only"));
    assert_eq!(list["steps"][2]["failedBlock"], true);
    assert_eq!(list["steps"][3]["failedBlock"], true);
    let result = verify(&mut capture, json!({}), |_| panic!());
    assert_eq!(result["refused"][0]["code"], "failed-block");
    let result = verify(&mut capture, json!({"to":2}), success);
    let yaml = result["yaml"].as_str().unwrap();
    assert!(!yaml.contains("test-only"));
    assert!(yaml.contains("label: Continue") && yaml.contains("run_flow blocks: 1"));
}

#[test]
fn capture_requires_a_distinct_confirmation_even_if_the_network_is_ready() {
    for reply in ["network-ready", "capture-ready ", "", PRIVATE] {
        let mut capture = capture();
        record(
            &mut capture,
            "press_key",
            json!({"key":"enter"}),
            None,
            None,
        );
        let result = verify(&mut capture, json!({}), |request| {
            match request.tool.as_str() {
                "check_flow" => success(request),
                tether_hub_link::agent::PREPARE_CAPTURE => Ok(reply.into()),
                _ => panic!("unexpected input before confirmation"),
            }
        });
        assert_eq!(result["verified"], false);
        assert_eq!(result["reason"], super::super::CAPTURE_FAILURE);
        assert!(!result.to_string().contains(PRIVATE));
        assert!(result.get("step").is_none());
        let retry = verify(&mut capture, json!({}), success);
        assert_eq!(retry["verified"], true);
        assert!(retry["resetNote"].as_str().unwrap().contains("keyboard"));
    }
}

#[test]
fn a_device_reset_replays_each_pass_on_the_device_put_in_place() {
    let log = std::cell::RefCell::new(Vec::new());
    let mut capture = capture();
    record(
        &mut capture,
        "press_key",
        json!({"key":"enter"}),
        None,
        None,
    );
    let mut renew = |build: i64, app: &str| {
        log.borrow_mut().push(format!("new device: {build} {app}"));
        Ok(())
    };
    let result = capture.verify_on(
        serde_json::from_value(json!({"reset":"device"})).unwrap(),
        &CancellationToken::new(),
        || None,
        Some(&mut renew),
        &mut |request| {
            if matches!(request.tool.as_str(), "clear_app_data" | "press_key") {
                log.borrow_mut().push(request.tool.clone());
            }
            success(request)
        },
    );
    assert_eq!(result["verified"], true, "{result}");
    // Both the answer and the file say which reset was used.
    assert_eq!(result["reset"], "device");
    assert!(
        result["resetNote"]
            .as_str()
            .unwrap()
            .contains("another disposable device")
    );
    let yaml = result["yaml"].as_str().unwrap();
    assert!(
        yaml.contains("# Reset before each replay: a new device."),
        "{yaml}"
    );
    let pass = [
        "new device: 7 com.example.Notes",
        "clear_app_data",
        "press_key",
    ];
    assert_eq!(*log.borrow(), [pass, pass].concat());

    // Without it the file names the app reset, as before.
    let result = verify(&mut capture, json!({}), success);
    assert_eq!(result["verified"], true);
    assert!(result.get("reset").is_none());
    let yaml = result["yaml"].as_str().unwrap();
    assert!(
        yaml.contains("# Reset before each replay: the app's data"),
        "{yaml}"
    );
}

#[test]
fn a_replay_without_its_new_device_sends_nothing_and_gives_the_reason() {
    for passes in [0, 1] {
        let mut capture = capture();
        record(
            &mut capture,
            "press_key",
            json!({"key":"enter"}),
            None,
            None,
        );
        let mut given = 0;
        let mut renew = |_: i64, _: &str| {
            given += 1;
            if given > passes {
                Err("No other one is free.".to_owned())
            } else {
                Ok(())
            }
        };
        let mut clears = 0;
        let result = capture.verify_on(
            serde_json::from_value(json!({"reset":"device"})).unwrap(),
            &CancellationToken::new(),
            || None,
            Some(&mut renew),
            &mut |request| {
                clears += usize::from(request.tool == "clear_app_data");
                success(request)
            },
        );
        assert_eq!(result["verified"], false);
        assert_eq!(result["reason"], "No other one is free.");
        assert_eq!(result["reset"], "device");
        assert!(result.get("yaml").is_none());
        assert_eq!(clears, passes);
    }
}

#[test]
fn only_a_device_reset_waits_for_a_device() {
    for (asked, bounded) in [
        (json!({}), true),
        (json!({"reset":"app"}), true),
        (json!({"reset":"device"}), true),
        (json!({"reset":"device","waitSeconds":120}), true),
        (json!({"reset":"device","waitSeconds":121}), false),
        (json!({"reset":"app","waitSeconds":5}), false),
        (json!({"waitSeconds":5}), false),
    ] {
        let selection: Selection = serde_json::from_value(asked.clone()).unwrap();
        assert_eq!(selection.bounded(), bounded, "{asked}");
        assert_eq!(selection.new_device().is_some(), asked["reset"] == "device");
    }
    for unknown in [json!({"reset":"phone"}), json!({"reset":true})] {
        assert!(serde_json::from_value::<Selection>(unknown).is_err());
    }
}

#[test]
fn selector_refinement_failure_never_publishes_the_first_version() {
    let mut capture = capture();
    record(
        &mut capture,
        "tap",
        json!({"label":"Continue"}),
        Some(&screen(json!([button()]))),
        None,
    );
    let mut resets = 0;
    let (result, events) = watched(&mut capture, Some(true), |request| {
        if request.tool == "clear_app_data" {
            resets += 1;
        }
        if resets == 2 && request.tool == "query_ui_tree" {
            let mut disabled = button();
            disabled["enabled"] = json!(false);
            return Ok(tree(json!([disabled])));
        }
        success(request)
    });
    assert_eq!(resets, 2);
    assert!(
        events
            .iter()
            .all(|event| event["result"].get("yaml").is_none())
    );
    assert_eq!(
        events.last().unwrap()["result"],
        json!({"status":"failed","step":3})
    );
    assert_eq!(result["verified"], false);
    assert_eq!(result["step"], 2);
    assert!(result.get("yaml").is_none());
}

#[test]
fn limits_fail_before_running_a_block_or_adding_a_step() {
    let mut capture = capture();
    capture.bytes = MAX_BYTES;
    let key = request("press_key", json!({"key":"tab"}));
    assert!(capture.prepare(&key, None, None).is_err());
    capture.bytes = 0;
    capture.steps.resize(MAX_STEPS, capture.steps[0].clone());
    assert!(capture.prepare(&key, None, None).is_err());
    let result = capture.run_flow(
        Source::Inline("steps: [back]".into()),
        &CancellationToken::new(),
        None,
        FleetPolicy::default(),
        &mut |_| panic!(),
    );
    assert_eq!(result.unwrap_err(), FULL);
}

#[test]
fn selector_changes_require_another_approved_reset_and_replay() {
    for reject_second in [false, true] {
        let mut capture = capture();
        record(
            &mut capture,
            "tap",
            json!({"label":"Continue"}),
            Some(&screen(json!([button()]))),
            None,
        );
        let mut resets = 0;
        let mut preparations = 0;
        let (result, events) = watched(&mut capture, Some(true), |request| {
            if request.tool == tether_hub_link::agent::PREPARE_CAPTURE {
                preparations += 1;
            }
            if request.tool == "clear_app_data" {
                resets += 1;
                assert_eq!(preparations, resets);
                if resets == 2 && reject_second {
                    return Err("denied");
                }
            }
            success(request)
        });
        assert_eq!(resets, 2);
        let results: Vec<_> = events
            .iter()
            .filter(|event| event.get("result").is_some())
            .collect();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0]["verification"]["flow"], 1);
        assert_eq!(results[1]["verification"]["flow"], 2);
        assert_eq!(results[1]["verification"]["refined"], true);
        assert_eq!(results[1]["verification"]["attempt"], 1);
        assert_eq!(results[0]["result"], json!({"status":"passed"}));
        assert_eq!(results[1]["result"].get("yaml"), result.get("yaml"));
        assert_eq!(result["verified"], !reject_second);
        if reject_second {
            assert!(result.get("yaml").is_none());
        } else {
            assert!(result["yaml"].as_str().unwrap().contains("id: next"));
        }
    }
}

#[test]
fn selected_tap_effect_must_be_new_during_replay() {
    let mut capture = capture();
    let initial = json!([button()]);
    let mut changed = initial.clone();
    changed
        .as_array_mut()
        .unwrap()
        .push(json!({"ref":"@e2","role":"StaticText","enabled":true,
        "center":{"x":40,"y":140},"label":"Submitted"}));
    record(
        &mut capture,
        "tap",
        json!({"identifier":"next"}),
        Some(&screen(initial.clone())),
        Some(&screen(changed.clone())),
    );
    let selection = json!({"expect":[{"step":2,"candidate":1}]});
    let mut taps = 0;
    let stale = verify(&mut capture, selection.clone(), |request| {
        match request.tool.as_str() {
            "query_ui_tree" => Ok(tree(changed.clone())),
            "tap" => {
                taps += 1;
                success(request)
            }
            _ => success(request),
        }
    });
    assert_eq!(taps, 0);
    assert_ne!(stale["verified"], true);
    assert!(stale["yaml"].is_null());
    let mut initial_screen = true;
    let passed = verify(&mut capture, selection, |request| {
        match request.tool.as_str() {
            "clear_app_data" => {
                initial_screen = true;
                success(request)
            }
            "query_ui_tree" => Ok(tree(if initial_screen {
                initial.clone()
            } else {
                changed.clone()
            })),
            "tap" => {
                initial_screen = false;
                taps += 1;
                success(request)
            }
            _ => success(request),
        }
    });
    assert_eq!(passed["verified"], true, "{passed}");
    assert!(passed["yaml"].as_str().unwrap().contains("expect:"));
    assert_eq!(taps, 2);
}

#[test]
fn two_fresh_passes_compare_a_stable_effect_even_for_an_unchanged_target() {
    for (long, drift) in [(false, false), (true, false), (false, true)] {
        let mut capture = capture();
        // The device here changes by how often it is read, so there is nothing to wait for.
        capture.windows = super::effects::Windows([0; 3]);
        let mut gesture = json!({"identifier":"next"});
        if long {
            gesture["holdMs"] = json!(750);
        }
        record(
            &mut capture,
            "tap",
            gesture,
            Some(&screen(json!([button()]))),
            None,
        );
        let mut resets = 0;
        let mut taps = 0;
        let mut post_reads = 0;
        let mut tapped = false;
        let (result, events) = watched(&mut capture, Some(true), |request| {
            match request.tool.as_str() {
                "clear_app_data" => {
                    resets += 1;
                    tapped = false;
                    post_reads = 0;
                }
                "tap" => {
                    taps += 1;
                    tapped = true;
                }
                "query_ui_tree" if tapped => {
                    post_reads += 1;
                    if post_reads == 1 {
                        return Ok(tree(json!([button()])));
                    }
                    let mut arrived = button();
                    arrived["identifier"] = json!(if drift && resets == 2 {
                        "other"
                    } else {
                        "result"
                    });
                    arrived["label"] = json!("Accepted");
                    return Ok(tree(json!([arrived])));
                }
                _ => {}
            }
            success(request)
        });
        assert_eq!(resets, 2, "{result}");
        assert_eq!(taps, 2);
        assert_eq!(result["verified"], !drift, "{result}");
        if drift {
            assert!(result.get("yaml").is_none());
            assert!(events.iter().all(|e| e["result"].get("yaml").is_none()));
            assert_eq!(result["step"], 2);
        } else {
            let yaml = result["yaml"].as_str().unwrap();
            for word in ["expect:", "appear:", "id: result", "gone:", "id: next"] {
                assert!(yaml.contains(word), "{word} {yaml}");
            }
            assert_eq!(yaml.contains("long_press:"), long);
            assert_eq!(
                events
                    .iter()
                    .filter(|e| e["result"].get("yaml").is_some())
                    .count(),
                1
            );
        }
    }
}

#[test]
fn library_availability_alone_can_never_authorize_the_capture_reset() {
    let mut capture = capture();
    record(
        &mut capture,
        "press_key",
        json!({"key":"return"}),
        None,
        None,
    );
    let mut calls = Vec::new();
    let reply = verify(&mut capture, json!({}), |r| {
        calls.push(r.tool.clone());
        match r.tool.as_str() {
            "check_flow" => Ok("flow-ready".into()),
            _ => success(r),
        }
    });
    assert_eq!(calls, ["check_flow"]);
    assert_eq!(reply["verified"], false);
    assert!(reply.get("yaml").is_none());
}

fn supports_offsets(mut request: Request) -> Result<String, &'static str> {
    if request.tool == "check_flow" {
        assert_eq!(request.arguments.remove("appControl"), Some(json!(true)));
    }
    success(request)
}

fn fixture_screen(example: &Value, key: &str) -> Value {
    let mut elements = example[key].clone();
    for (i, row) in elements.as_array_mut().unwrap().iter_mut().enumerate() {
        row["ref"] = json!(format!("@e{}", i + 1));
        let frame = &row["frame"];
        row["center"] = json!({
            "x":frame["x"].as_f64().unwrap() + frame["width"].as_f64().unwrap() / 2.0,
            "y":frame["y"].as_f64().unwrap() + frame["height"].as_f64().unwrap() / 2.0
        });
    }
    json!({"checkedTap":true, "screen":example["screen"], "elements":elements})
}

#[test]
fn browser_and_mcp_preserve_the_same_intent_through_both_passes_and_yaml() {
    let fixtures: Vec<Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../Scripts/fixtures/flow-capture.json"
    )))
    .unwrap();
    for example in fixtures {
        let name = &example["name"];
        let initial = fixture_screen(&example, "before");
        let final_state = fixture_screen(&example, "after");
        let before = screen::parse(&initial.to_string()).unwrap();
        let after = screen::parse(&final_state.to_string()).unwrap();
        let later = example
            .get("later")
            .map(|_| screen::parse(&fixture_screen(&example, "later").to_string()).unwrap());
        let mut capture = capture();
        capture.windows = super::effects::Windows([0; 3]);
        let mut gesture = json!({"x":example["point"][0],"y":example["point"][1]});
        if let Some(duration) = example.get("holdMs") {
            gesture["holdMs"] = duration.clone();
        }
        let mut step = capture
            .prepare(&request("tap", gesture), Some(&before), None)
            .unwrap();
        let delivered = r#"{"reach":"verified"}"#;
        if screen::watch_switch(&step, &before, delivered) {
            screen::confirm_switch(
                &mut step,
                &before,
                &after,
                later.as_ref().unwrap_or(&after),
                std::time::Duration::from_secs(2),
            );
        }
        let expected = &example["expected"];
        let checked = expected
            .get("turn_on")
            .map(|_| true)
            .or_else(|| expected.get("turn_off").map(|_| false));
        assert_eq!(step.value, *expected, "{name}");
        capture.record(step, Some(&before), Some(&after));
        if let Some(checked) = checked {
            capture.record(
                CapturedStep::new(
                    "visible",
                    json!({"visible":{"id":"sound","checked":checked}}),
                ),
                None,
                None,
            );
        }
        let mut resets = 0;
        let mut taps = 0;
        let mut reached = false;
        let offset = expected["tap"]
            .get("at")
            .or_else(|| expected["long_press"].get("at"));
        let result = verify(&mut capture, json!({}), |request| {
            match request.tool.as_str() {
                "clear_app_data" => {
                    resets += 1;
                    // Restore the opposite state first. The second pass must
                    // still assert the already satisfied state with no input.
                    reached = checked.is_some() && resets == 2;
                }
                "query_ui_tree" => {
                    return Ok(if reached {
                        final_state.to_string()
                    } else {
                        initial.to_string()
                    });
                }
                "tap" => {
                    taps += 1;
                    if let Some(checked) = checked {
                        assert!(!reached);
                        assert_eq!(request.arguments["if_checked"], !checked);
                        reached = true;
                    }
                    if let Some(place) = offset {
                        assert_eq!(request.arguments["at"], *place, "{name}");
                    }
                    if let Some(duration) = example.get("holdMs") {
                        assert_eq!(request.arguments["holdMs"], *duration, "{name}");
                    }
                    return Ok(delivered.into());
                }
                _ => {}
            }
            if offset.is_some() {
                supports_offsets(request)
            } else {
                success(request)
            }
        });
        assert_eq!(result["verified"], true, "{name} {result}");
        assert_eq!(
            (resets, taps),
            (2, if checked.is_some() { 1 } else { 2 }),
            "{name}"
        );
        let yaml: Value = serde_yaml_ng::from_str(result["yaml"].as_str().unwrap()).unwrap();
        assert_eq!(yaml["steps"][2], *expected, "{name}");
        if let Some(checked) = checked {
            assert_eq!(
                yaml["steps"][3],
                json!({"visible":{"id":"sound","checked":checked}})
            );
        }
    }
}

#[test]
fn capture_verification_warns_only_when_a_switch_press_may_have_reached_the_device() {
    const TARGET: &str = "private-toggle-id";
    const ERROR: &str = "private host details";
    for (failure, pass, expected_taps) in
        [("before", 1, 0), ("reply", 1, 1), ("confirmation", 2, 1)]
    {
        let mut capture = capture();
        record(
            &mut capture,
            "type_text",
            json!({"text":PRIVATE}),
            None,
            None,
        );
        capture.record(
            CapturedStep::new("turn_on", json!({"turn_on":{"id":TARGET}})),
            None,
            None,
        );
        let mut resets = 0;
        let mut taps = 0;
        let (result, events) = watched(&mut capture, Some(true), |request| {
            match request.tool.as_str() {
                "clear_app_data" => resets += 1,
                "type_text" => assert_eq!(request.arguments["text"], PRIVATE),
                "query_ui_tree" => {
                    if failure == "before" || taps > 0 {
                        return Err(ERROR);
                    }
                    // On a second-pass failure the first pass needed no press.
                    return Ok(
                        json!({"checkedTap":true,"screen":{"width":400,"height":800},
                        "elements":[{"ref":"@e42","role":"Switch","identifier":TARGET,
                            "center":{"x":80,"y":100},"enabled":true,"checked":resets < pass}]})
                        .to_string(),
                    );
                }
                "tap" => {
                    taps += 1;
                    assert_eq!(
                        json!(request.arguments),
                        json!({"ref":"@e42","if_checked":false})
                    );
                    return if failure == "reply" {
                        Err(ERROR)
                    } else {
                        Ok(r#"{"reach":"verified"}"#.into())
                    };
                }
                _ => {}
            }
            success(request)
        });
        assert_eq!((resets, taps), (pass, expected_taps), "{failure}");
        assert_eq!(result["verified"], false);
        assert_eq!(result["step"], 3);
        assert_eq!(result["flowStep"], 4);
        assert_eq!(
            events.last().unwrap()["result"],
            json!({"status":"failed","step":4})
        );
        assert_eq!(
            result["reason"],
            if failure == "before" {
                "Device operation failed. Check the hold, approval and device state."
            } else {
                "The switch may have been pressed. Check its state before trying again."
            }
        );
        assert!(result.get("yaml").is_none());
        assert!(
            events
                .iter()
                .all(|event| event["result"].get("yaml").is_none())
        );
        let report = json!([result, events]).to_string();
        for hidden in [PRIVATE, ERROR, TARGET, "@e42"] {
            assert!(!report.contains(hidden));
        }
    }
}

#[test]
fn switch_capture_requires_fresh_exclusive_evidence_and_a_verified_receipt() {
    let mut item = button();
    item["role"] = json!("Switch");
    item["checked"] = json!(false);
    let initial = json!({"checkedTap":true,"screen":{"width":400,"height":800},"elements":[item]});
    let mut changed = initial.clone();
    changed["elements"][0]["checked"] = json!(true);
    let before = screen::parse(&initial.to_string()).unwrap();
    let after = screen::parse(&changed.to_string()).unwrap();
    let capture = capture();
    let mut step = capture
        .prepare(&request("tap", json!({"ref":"@e1"})), Some(&before), None)
        .unwrap();
    for reply in [
        "",
        "Done",
        r#"{"reach":"delivered"}"#,
        r#"{"reach":"unchecked"}"#,
    ] {
        assert!(!screen::watch_switch(&step, &before, reply));
    }
    screen::confirm_switch(
        &mut step,
        &before,
        &after,
        &after,
        std::time::Duration::from_millis(3001),
    );
    assert!(step.review);
    assert_eq!(step.action, "tap");
    for mode in [
        "legacy",
        "unknown",
        "disabled",
        "clipped",
        "no frame",
        "shifted",
        "duplicate ref",
        "stale ref",
        "keyboard",
    ] {
        let mut updated = changed.clone();
        let row = &mut updated["elements"][0];
        match mode {
            "legacy" => updated["checkedTap"] = json!(false),
            "unknown" => row["checked"] = Value::Null,
            "disabled" => row["enabled"] = json!(false),
            "clipped" => row["visibleFrame"] = json!({"x":40,"y":80,"width":20,"height":40}),
            "no frame" => row["frame"] = Value::Null,
            "shifted" => row["frame"]["x"] = json!(80),
            "duplicate ref" => updated["elements"].as_array_mut().unwrap().push(button()),
            "stale ref" => row["ref"] = json!("@e0"),
            "keyboard" => {
                let mut key = button();
                key["identifier"] = json!("keyboard");
                key["role"] = json!("Keyboard");
                key["ref"] = json!("@e2");
                updated["elements"].as_array_mut().unwrap().push(key);
            }
            _ => unreachable!(),
        }
        let sample = screen::parse(&updated.to_string()).unwrap();
        screen::confirm_switch(
            &mut step,
            &before,
            &sample,
            &after,
            std::time::Duration::from_secs(2),
        );
        assert!(step.review, "{mode}");
        assert_eq!(step.action, "tap", "{mode}");
    }
    changed["omitted"] = json!(1);
    assert!(screen::parse(&changed.to_string()).is_none());
}

#[test]
fn interrupted_presses_remain_visible_and_unknown_delivery_never_replays() {
    let mut capture = capture();
    let before = screen(json!([button()]));
    let gesture = request("tap", json!({"ref":"@e1","at":[0.25,1]}));
    let step = capture.prepare(&gesture, Some(&before), None).unwrap();
    capture.stage_press(&step);
    let result = verify(&mut capture, json!({}), |_| {
        panic!("an unconfirmed tap must not reset the app")
    });
    assert_eq!(result["refused"][0]["code"], "unconfirmed-input");
    let list = data(capture.list(1, 10));
    assert_eq!(list["steps"][1]["unconfirmed"], true);
    assert_eq!(list["steps"][1]["at"], json!([0.25, 1]));
    capture.delivered_press();
    let list = data(capture.list(1, 10));
    assert_eq!(list["steps"][1]["review"], true);
    assert!(list["steps"][1].get("unconfirmed").is_none());
    let mut delivered = step;
    capture.finish_press(&mut delivered, false);
    capture.record(delivered, Some(&before), None);
    assert_eq!(data(capture.list(1, 10))["steps"][1]["review"], true);
    for args in [
        json!({"x":80,"y":100,"at":[0,0]}),
        json!({"ref":"@e1","at":[-0.1,0.5]}),
        json!({"ref":"@e1","at":[0,1,2]}),
        json!({"ref":"@e1","at":[0,"x"]}),
    ] {
        assert!(
            capture
                .prepare(&request("tap", args), Some(&before), None)
                .is_err()
        );
    }
    for mode in ["disabled", "missing", "ambiguous", "clipped"] {
        let mut item = button();
        let mut elements = vec![];
        match mode {
            "disabled" => item["enabled"] = json!(false),
            "missing" => item["frame"] = Value::Null,
            "ambiguous" => elements.push(item.clone()),
            "clipped" => item["visibleFrame"] = json!({"x":40,"y":80,"width":80,"height":20}),
            _ => unreachable!(),
        }
        elements.push(item);
        assert!(
            capture
                .prepare(&gesture, Some(&screen(json!(elements))), None)
                .is_err(),
            "{mode}"
        );
    }
}

#[test]
fn reanchoring_and_repeated_touches_keep_the_place_and_order() {
    let tree = screen(json!([button()]));
    let mut capture = capture();
    capture.windows = super::effects::Windows([0; 3]);
    for hold in [None, None, Some(750)] {
        let mut args = json!({"label":"Continue","at":[0.75,0.25]});
        if let Some(duration) = hold {
            args["holdMs"] = json!(duration);
        }
        record(&mut capture, "tap", args, Some(&tree), None);
    }
    let mut presses = Vec::new();
    let refused = verify(&mut capture, json!({}), |request| {
        assert!(matches!(
            request.tool.as_str(),
            "check_flow"
                | tether_hub_link::agent::PREPARE_NETWORK
                | tether_hub_link::agent::PREPARE_CAPTURE
        ));
        if request.tool == "check_flow" {
            assert_eq!(request.arguments["appControl"], true);
            return Err("not supported");
        }
        success(request)
    });
    assert_ne!(refused["verified"], true);
    assert!(refused.get("yaml").is_none());
    let result = verify(&mut capture, json!({}), |request| {
        if request.tool == "tap" {
            assert_eq!(request.arguments["at"], json!([0.75, 0.25]));
            presses.push(request.arguments.get("holdMs").and_then(Value::as_u64));
        }
        supports_offsets(request)
    });
    assert_eq!(result["verified"], true, "{result}");
    assert_eq!(presses, [None, None, Some(750), None, None, Some(750)]);
    let yaml: Value = serde_yaml_ng::from_str(result["yaml"].as_str().unwrap()).unwrap();
    for index in [2, 3] {
        assert_eq!(
            yaml["steps"][index],
            json!({"tap":{"id":"next","at":[0.75,0.25]}})
        );
    }
    assert_eq!(
        yaml["steps"][4],
        json!({"long_press":{"target":{"id":"next"},"at":[0.75,0.25],"duration_ms":750}})
    );
}
