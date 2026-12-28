//! Replay on a hub device: the steps that wait for an element to go, the keyboard's own action
//! and a touch whose starting screen could not be read.

use super::*;

fn screen(elements: Value) -> String {
    json!({"screen":{"width":300,"height":500},"elements":elements}).to_string()
}

fn banner() -> Value {
    json!([{"ref":"@e1","label":"Banner","role":"StaticText","enabled":true,"center":{"x":50,"y":80}}])
}

#[test]
fn absent_alone_waits_for_the_element_to_go_and_fails_past_its_time_without_naming_it() {
    let run = |yaml: &str, mut read: Box<dyn FnMut(usize) -> Result<String, &'static str>>| {
        let mut reads = 0;
        let result = connected_online(
            Source::Inline(yaml.into()),
            &CancellationToken::new(),
            None,
            FleetPolicy::default(),
            |request| {
                assert_eq!(request.tool, "query_ui_tree");
                reads += 1;
                read(reads)
            },
        )
        .unwrap();
        (
            result.is_error == Some(true),
            json!(result).to_string(),
            reads,
        )
    };
    let yaml = "steps: [{absent: {label: Banner, within: 2}}]";
    let (failed, report, reads) = run(
        yaml,
        Box::new(|read| Ok(screen(if read < 3 { banner() } else { json!([]) }))),
    );
    assert!(!failed, "{report}");
    assert_eq!(reads, 3, "it keeps reading until the element is gone");

    // Still there at the end of `within`: the app is at fault, and the report keeps the label out.
    let (failed, report, reads) = run(
        "steps: [{absent: {label: Banner, within: 0.05}}]",
        Box::new(|_| Ok(screen(banner()))),
    );
    assert!(failed && report.contains("product"), "{report}");
    assert!(!report.contains("Banner"), "{report}");
    assert!(reads >= 1);

    // A screen that cannot be read proves nothing, so it is the environment's failure, not a pass.
    for unreadable in [Err("offline"), Ok("{}".to_owned())] {
        let (failed, report, _) = run(
            "steps: [{absent: {label: Banner, within: 0.05}}]",
            Box::new(move |_| unreadable.clone()),
        );
        assert!(failed && report.contains("environment"), "{report}");
    }
}

#[test]
fn ime_action_presses_the_fields_own_action_once_and_a_failing_device_stops_the_flow() {
    let run = |outcome: Result<&'static str, &'static str>| {
        let mut calls = Vec::new();
        let result = connected_online(
            Source::Inline("steps: [ime_action, {button: home}]".into()),
            &CancellationToken::new(),
            None,
            FleetPolicy::default(),
            |request| {
                calls.push((request.tool.clone(), Value::Object(request.arguments)));
                outcome.map(str::to_owned)
            },
        )
        .unwrap();
        (
            result.is_error == Some(true),
            json!(result).to_string(),
            calls,
        )
    };
    let (failed, report, calls) = run(Ok("Done."));
    assert!(!failed, "{report}");
    assert_eq!(
        calls,
        [
            ("press_key".to_owned(), json!({"key":"ime_action"})),
            ("press_button".to_owned(), json!({"button":"home"})),
        ]
    );
    let (failed, report, calls) = run(Err("The keyboard has no action."));
    assert!(failed && report.contains("environment"), "{report}");
    assert_eq!(calls.len(), 1, "the next step must not run: {calls:?}");
    assert_eq!(calls[0].0, "press_key");
}

#[test]
fn a_point_touch_with_an_unreadable_starting_screen_sends_no_touch_and_is_the_environments() {
    let yaml = "steps: [{tap: [0.5, 0.75], expect: {appear: [{id: done}]}}, back]";
    let run = |before: Result<String, &'static str>| {
        let mut calls: Vec<String> = Vec::new();
        let result = connected_online(
            Source::Inline(yaml.into()),
            &CancellationToken::new(),
            None,
            FleetPolicy::default(),
            |request| {
                calls.push(request.tool.clone());
                match request.tool.as_str() {
                    "query_ui_tree" if !calls.iter().any(|tool| tool == "tap") => before.clone(),
                    "query_ui_tree" => Ok(screen(json!([{
                        "ref":"@e1","identifier":"done","role":"button","enabled":true,
                        "center":{"x":50,"y":80}
                    }]))),
                    "tap" => Ok(json!({"reach":"verified"}).to_string()),
                    "go_back" => Ok("Done.".into()),
                    _ => panic!("unexpected call: {calls:?}"),
                }
            },
        )
        .unwrap();
        (
            result.is_error == Some(true),
            json!(result).to_string(),
            calls,
        )
    };
    let (failed, report, calls) = run(Ok(screen(json!([]))));
    assert!(!failed, "{report}");
    assert_eq!(calls.iter().filter(|tool| *tool == "tap").count(), 1);
    assert_eq!(calls.last().map(String::as_str), Some("go_back"));

    for unreadable in [
        Err("offline"),
        Ok("{}".to_owned()),
        Ok("not json".to_owned()),
    ] {
        let (failed, report, calls) = run(unreadable);
        assert!(failed && report.contains("environment"), "{report}");
        assert!(
            !calls.iter().any(|tool| tool == "tap" || tool == "go_back"),
            "a touch was sent blind: {calls:?}"
        );
    }
}

#[test]
fn a_count_kept_on_a_server_is_checked_without_its_numbers_and_nothing_else_is_forgiven() {
    let run = |check: &str, shown: &'static str| {
        let yaml =
            format!("steps: [{{tap: {{id: next, within: 0.05}}, expect: {{appear: [{check}]}}}}]");
        let mut calls = Vec::new();
        let result = connected_online(
            Source::Inline(yaml),
            &CancellationToken::new(),
            None,
            FleetPolicy::default(),
            |request| {
                calls.push(request.tool.clone());
                if request.tool == "tap" {
                    return Ok(json!({"reach":"verified"}).to_string());
                }
                let label = if calls.iter().any(|tool| tool == "tap") { shown } else { "Loading" };
                Ok(screen(json!([
                    {"ref":"@e1","identifier":"next","role":"button","enabled":true,"center":{"x":50,"y":80}},
                    {"ref":"@e2","label":label,"role":"StaticText","enabled":true,"center":{"x":50,"y":160}}
                ])))
            },
        )
        .unwrap();
        let report = json!(result).to_string();
        // The report also holds how many milliseconds each step took. No run lasts long enough for
        // that to contain this count by chance.
        assert!(
            !report.contains("98765432109"),
            "the shown count stays out of the report: {report}"
        );
        (
            result.is_error == Some(true),
            report,
            calls.iter().filter(|tool| *tool == "tap").count(),
        )
    };
    let loose = "{text: 'Page 1/20', ignore_numbers: true, role: text}";
    let (failed, report, taps) = run(loose, "Page 4/98765432109");
    assert!(!failed, "{report}");
    assert_eq!(taps, 1);
    // The same check without the option is exact, and the option never forgives other differences.
    for (check, shown) in [
        ("{text: 'Page 1/20', role: text}", "Page 4/98765432109"),
        (loose, "Page 4"),
    ] {
        let (failed, report, taps) = run(check, shown);
        assert!(
            failed && report.contains("product"),
            "{check} {shown}: {report}"
        );
        assert_eq!(taps, 1, "the touch is never sent twice to find out");
    }
}
