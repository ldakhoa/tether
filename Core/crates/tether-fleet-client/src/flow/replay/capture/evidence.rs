//! What a recorded touch is named after when another control lies under the same point.

use super::*;

fn request(tool: &str, args: Value) -> Request {
    Request {
        tool: tool.into(),
        arguments: args.as_object().unwrap().clone(),
    }
}

fn screen(elements: Value) -> Snapshot {
    screen::parse(&json!({"screen":{"width":400,"height":800},"elements":elements}).to_string())
        .unwrap()
}

fn tab() -> Value {
    json!({"ref":"@e1","role":"Button","label":"Settings","identifier":"tab_settings",
        "enabled":true,"center":{"x":350,"y":770},"frame":{"x":300,"y":740,"width":100,"height":60}})
}

/// One wheel row of an iOS picker, smaller than the tab button it covers.
fn row(label: &str, width: f64) -> Value {
    json!({"ref":"@e2","role":"PickerWheel","label":label,"enabled":true,
        "center":{"x":350,"y":770},"frame":{"x":300,"y":755,"width":width,"height":30}})
}

fn captured(point: Value, elements: Value) -> Value {
    let mut capture = Capture::new("device".into());
    let launch = capture
        .prepare(
            &request("launch_app", json!({"buildId":7})),
            None,
            Some("com.example.Notes"),
        )
        .unwrap();
    capture.record(launch, None, None);
    let before = screen(elements);
    capture
        .prepare(&request("tap", point), Some(&before), None)
        .unwrap()
        .value
}

#[test]
fn a_tap_on_a_picker_row_over_the_tab_bar_is_named_after_the_row_never_the_button_beneath() {
    let point = json!({"x":350,"y":770});
    // The tab button alone is a unique target at that point.
    assert_eq!(
        captured(point.clone(), json!([tab()])),
        json!({"tap":{"id":"tab_settings"}})
    );
    // The smallest control at the point is the one touched, whatever order the tree lists them in.
    for elements in [
        json!([tab(), row("March", 100.0)]),
        json!([row("March", 100.0), tab()]),
    ] {
        let value = captured(point.clone(), elements);
        assert!(!value.to_string().contains("tab_settings"), "{value}");
        assert!(!value.to_string().contains("Settings"), "{value}");
        assert!(value.to_string().contains("March"), "{value}");
    }
    // A wheel larger than the button it covers: nothing says which is in front, so neither is
    // named.
    let large = json!({
        "ref":"@e3","role":"PickerWheel","label":"April","enabled":true,
        "center":{"x":200,"y":700},"frame":{"x":0,"y":600,"width":400,"height":200}
    });
    for elements in [json!([tab(), large]), json!([large, tab()])] {
        let value = captured(point.clone(), elements);
        assert!(
            !value.to_string().contains("tab_settings") && !value.to_string().contains("April"),
            "{value}"
        );
        assert!(value.to_string().contains("0.875"), "{value}");
    }
    // Two controls of the same size cannot be told apart, so the step keeps the position and
    // takes neither name.
    let value = captured(
        point,
        json!([
            tab(),
            json!({
                "ref":"@e3","role":"PickerWheel","label":"April","enabled":true,
                "center":{"x":350,"y":770},"frame":{"x":300,"y":740,"width":100,"height":60}
            })
        ]),
    );
    assert!(
        !value.to_string().contains("tab_settings") && !value.to_string().contains("April"),
        "{value}"
    );
    assert!(
        value.to_string().contains("0.875") && value.to_string().contains("0.9625"),
        "{value}"
    );
}

/// What a paired Mac and its app answer while a capture is verified, with `spinner` on screen or
/// gone.
fn device(spinner: bool) -> impl FnMut(Request) -> Result<String, &'static str> {
    move |request| match request.tool.as_str() {
        tether_hub_link::agent::PREPARE_CAPTURE => Ok(tether_hub_link::agent::CAPTURE_READY.into()),
        tether_hub_link::agent::PREPARE_NETWORK => Ok(tether_hub_link::agent::NETWORK_READY.into()),
        "check_flow" => Ok("build-ready".into()),
        "query_ui_tree" => {
            let mut elements = vec![tab()];
            if spinner {
                elements.push(row("Spinner", 100.0));
            }
            Ok(json!({"screen":{"width":400,"height":800},"elements":elements}).to_string())
        }
        _ => Ok("Done".into()),
    }
}

#[test]
fn a_check_run_during_a_capture_is_replayed_when_the_capture_is_verified() {
    let verify = |spinner: bool| {
        let mut capture = Capture::new("device".into());
        let launch = capture
            .prepare(
                &request("launch_app", json!({"buildId":7})),
                None,
                Some("com.example.Notes"),
            )
            .unwrap();
        capture.record(launch, None, None);
        capture
            .run_flow(
                Source::Inline("steps: [{absent: {label: Spinner, within: 0.05}}]".into()),
                &CancellationToken::new(),
                None,
                FleetPolicy::default(),
                &mut device(false),
            )
            .unwrap();
        let result = capture.verify(
            serde_json::from_value(json!({})).unwrap(),
            &CancellationToken::new(),
            || None,
            &mut device(spinner),
        );
        serde_json::from_str::<Value>(json!(result)["content"][0]["text"].as_str().unwrap())
            .unwrap()
    };
    let passed = verify(false);
    assert_eq!(passed["verified"], true, "{passed}");
    let header = passed["yaml"].as_str().unwrap();
    assert!(
        header.contains("# Reset before each replay: the app's data")
            && header.contains("iOS keychain"),
        "{header}"
    );
    assert!(passed["yaml"].as_str().unwrap().contains("absent:"));
    // The spinner stays during the replay: the recorded check fails and no flow is returned.
    let failed = verify(true);
    assert_eq!(failed["verified"], false, "{failed}");
    assert!(failed.get("yaml").is_none(), "{failed}");
}

#[test]
fn an_agent_capture_names_each_kind_of_element_by_identifier_then_label_then_position() {
    let element = |role: &str, label: Option<&str>, identifier: Option<&str>, y: f64| {
        let mut element = json!({"ref":"@e1","role":role,"enabled":true,
            "center":{"x":200,"y":y + 22.0},"frame":{"x":0,"y":y,"width":400,"height":44}});
        if let Some(label) = label {
            element["label"] = json!(label);
        }
        if let Some(identifier) = identifier {
            element["identifier"] = json!(identifier);
        }
        element
    };
    let tap = |elements: Value| captured(json!({"x":200,"y":122}), elements);
    let position = json!({"tap":[0.5,0.1525],"viewport":[400.0,800.0]});

    // An identifier wins over a label.
    assert_eq!(
        tap(json!([element(
            "Button",
            Some("Book"),
            Some("book"),
            100.0
        )])),
        json!({"tap":{"id":"book"}})
    );
    // A label alone is matched exactly.
    assert_eq!(
        tap(json!([element("Button", Some("Book"), None, 100.0)])),
        json!({"tap":{"label":"Book","exact":true}})
    );
    // Two controls with one label cannot be told apart by it.
    assert_eq!(
        tap(json!([
            element("Button", Some("Book"), None, 100.0),
            element("Button", Some("Book"), None, 300.0)
        ])),
        position
    );
    // An identifier two elements share is passed over for the label.
    assert_eq!(
        tap(json!([
            element("Button", Some("Book"), Some("row"), 100.0),
            element("Button", Some("Share"), Some("row"), 300.0)
        ])),
        json!({"tap":{"label":"Book","exact":true}})
    );
    // Nothing to name it by.
    assert_eq!(tap(json!([element("Button", None, None, 100.0)])), position);
    // A list row and a tab are named like any other control.
    assert_eq!(
        tap(json!([element("Cell", Some("Pine cabin"), None, 100.0)])),
        json!({"tap":{"label":"Pine cabin","exact":true}})
    );
    assert_eq!(
        captured(json!({"x":350,"y":770}), json!([tab()])),
        json!({"tap":{"id":"tab_settings"}})
    );
}
