use super::*;

fn convert(source: &str) -> Outcome {
    let path = PathBuf::from("suite.yaml");
    let mut converter = Converter::default();
    converter
        .documents
        .insert(path.clone(), Rc::new(Document::parse(source).unwrap()));
    converter.convert(
        Paths {
            source: path,
            flow: "converted.yaml".into(),
            report: "converted.report.json".into(),
        },
        &Environment::default(),
    )
}

#[test]
fn commands_produce_checked_steps_with_native_units_and_notices() {
    let result = convert(
        r#"appId: org.example.App
jsEngine: ignored
---
- launchApp: {clearState: true, arguments: {debug: true}}
- clearState
- longPressOn: 'Buy (1+1)?'
- tapOn: {id: 'org.example.App:id/pay', retryTapIfNoChange: true, waitForAnimationToEnd: false, optional: false}
- assertVisible: {text: 'Pay \(now\)', timeout: 1234}
- extendedWaitUntil: {visible: {id: done}, timeout: 500}
- scrollUntilVisible: {element: 'Total.', direction: UP, speed: 60, visibilityPercentage: 100, centerElement: false}
- scroll
- setOrientation: PORTRAIT
- openLink: 'demo://open'
- back
- pressKey: Enter
- pressKey: Tab
- pressKey: Backspace
- swipe: {direction: LEFT, duration: 610}
- swipe: {start: '50%, 80%', end: '50%, 0%'}
- inputText: '001'
- eraseText
"#,
    );
    assert!(result.yaml.is_some(), "{}", result.report);
    let items = result.report["items"].as_array().unwrap();
    let steps: Vec<_> = items
        .iter()
        .filter(|item| item["kind"] == "step")
        .map(|item| &item["step"])
        .collect();
    assert_eq!(steps.len(), 68);
    assert_eq!(steps[0], &json!({"clear_state":"org.example.App"}));
    assert_eq!(
        steps[1],
        &json!({"launch":{"bundle_id":"org.example.App","arguments":{"debug":true},"terminate_running":true}})
    );
    assert_eq!(steps[2], steps[0]);
    assert_eq!(
        steps[3],
        &json!({"long_press":{"duration_ms":3000,"target":{"within":17.0,"label":"Buy (1+1)?","exact":true}}})
    );
    assert_eq!(
        steps[4],
        &json!({"tap":{"id":"org.example.App:id/pay","within":17.0}})
    );
    assert_eq!(
        steps[5],
        &json!({"visible":{"label":"Pay (now)","exact":true,"within":1.234}})
    );
    assert_eq!(steps[6], &json!({"visible":{"id":"done","within":0.5}}));
    assert_eq!(
        steps[7],
        &json!({"scroll":{"direction":"up","until":{"label":"Total.","exact":true,"within":20.0}}})
    );
    assert_eq!(steps[8], "scroll");
    assert_eq!(steps[9]["rotate"], "portrait");
    assert_eq!(steps[10]["open_url"], "demo://open");
    assert_eq!(steps[11], "back");
    assert_eq!(steps[12]["key"], "enter");
    assert_eq!(steps[13]["key"], "tab");
    assert_eq!(steps[14]["key"], "backspace");
    assert_eq!(
        steps[15],
        &json!({"swipe":{"from":[0.8,0.5],"to":[0.2,0.5],"duration_ms":610}})
    );
    assert_eq!(steps[16]["swipe"]["to"], json!([0.5, 0.0]));
    assert_eq!(steps[17]["type"], "001");
    assert!(steps[18..].iter().all(|step| step["key"] == "backspace"));
    assert_eq!(
        items
            .iter()
            .filter(|item| item["kind"] == "removed")
            .count(),
        7
    );
    for notice in ["Permissions", "Android", "exact", "clipped"] {
        assert!(items.iter().any(|item| {
            item["detail"]
                .as_str()
                .is_some_and(|text| text.contains(notice))
        }));
    }
}

#[test]
fn visible_checks_preserve_boolean_state_selectors_and_deadlines() {
    let result = convert(
        r#"- assertVisible: {id: sound, checked: false, timeout: 1225}
- extendedWaitUntil: {visible: {id: alerts, text: Alerts, checked: true}, timeout: 500}
- assertVisible: {text: Sound, checked: true}
- extendedWaitUntil: {visible: {id: sound, checked: false}}
- assertVisible: {id: sound}
"#,
    );
    assert!(result.yaml.is_some(), "{}", result.report);
    assert_eq!(
        result.report["assertions"],
        json!({"source":5,"converted":5})
    );
    let steps: Vec<_> = result.report["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| &item["step"]["visible"])
        .collect();
    assert_eq!(
        json!(steps),
        json!([
            {"id":"sound","checked":false,"within":1.225},
            {"id":"alerts","label":"Alerts","exact":true,"checked":true,"within":0.5},
            {"label":"Sound","exact":true,"checked":true,"within":17.0},
            {"id":"sound","checked":false,"within":17.0},
            {"id":"sound","within":17.0}
        ])
    );
}

#[test]
fn unsupported_checked_assertions_remain_gaps() {
    for command in [
        "assertVisible: {checked: false}",
        "assertVisible: {id: x, checked: 'false'}",
        "assertVisible: {text: x, checked: null}",
        "assertVisible: {text: x, checked: 0}",
        "assertVisible: {id: 'x.*', checked: true}",
        "assertVisible: {id: x, checked: true, selected: true}",
        "assertVisible: {id: x, checked: false, timeout: 0}",
        "assertNotVisible: {id: x, checked: false}",
        "extendedWaitUntil: {visible: {id: x, checked: 'true'}}",
        "extendedWaitUntil: {visible: {id: x, checked: false}, timeout: 600001}",
        "extendedWaitUntil: {visible: {id: x}, checked: true}",
        "extendedWaitUntil: {notVisible: {id: x, checked: false}}",
    ] {
        let result = convert(&format!("- {command}"));
        assert!(result.yaml.is_none(), "{command}");
        assert_eq!(
            result.report["assertions"],
            json!({"source":1,"converted":0})
        );
        assert_eq!(result.report["items"][0]["kind"], "gap");
    }
    for command in ["tapOn", "longPressOn"] {
        assert!(
            convert(&format!("- {command}: {{id: x, checked: false}}"))
                .yaml
                .is_none()
        );
    }
}

#[test]
fn selector_semantics_are_never_relaxed() {
    for option in [
        "below",
        "above",
        "leftOf",
        "rightOf",
        "childOf",
        "containsChild",
        "containsDescendants",
        "enabled",
        "checked",
        "selected",
        "focused",
        "width",
        "height",
        "tolerance",
        "traits",
        "css",
        "point",
        "index",
    ] {
        let result = convert(&format!("- tapOn: {{text: Save, {option}: 1}}"));
        assert_eq!(result.report["items"][0]["reason"], "selector", "{option}");
        assert!(result.yaml.is_none());
    }
    for pattern in [
        ".*",
        "^Save$",
        "Save|Cancel",
        "[0-9]",
        "\\s+",
        "a{2}",
        "foo\\",
        "\\(a+\\)",
    ] {
        let result = convert(&format!("- assertVisible: '{pattern}'"));
        assert!(result.yaml.is_none(), "{pattern}");
    }
    for pattern in ["a?", "a+", "a(b)"] {
        assert!(
            convert(&format!("- tapOn: {{id: '{pattern}'}}"))
                .yaml
                .is_none()
        );
        assert!(convert(&format!("- tapOn: '{pattern}'")).yaml.is_some());
    }
}

#[test]
fn no_partial_flows_for_invalid_options_expressions_or_unsupported_actions() {
    for command in [
        "tapOn: {text: Save, optional: true}",
        "tapOn: {text: Save, timeout: 0}",
        "assertNotVisible: Error",
        "extendedWaitUntil: {notVisible: foo}",
        "extendedWaitUntil: {visible: foo, timeout: 600001}",
        "launchApp: {clearState: true, permissions: {all: allow}}",
        "launchApp: {stopApp: false}",
        "launchApp: {clearKeychain: false}",
        "launchApp: {appId: org.other.App}",
        "clearState: org.other.App",
        "launchApp: {arguments: {ratio: 0.5}}",
        "launchApp: {arguments: {-flag: true}}",
        "setOrientation: LANDSCAPE",
        "scrollUntilVisible: {element: Foo, centerElement: true}",
        "scrollUntilVisible: {element: Foo, visibilityPercentage: 75}",
        "scrollUntilVisible: {element: {index: 1}}",
        "swipe: {start: '0, 100',end: '20%, 30%'}",
        "swipe: {direction: UP, duration: 0}",
        "swipe: {direction: DOWN, end: '50%,80%'}",
        "pressKey: Space",
        "eraseText: 0",
        "eraseText: 10001",
        "repeat: {times: 101, commands: [back]}",
        "runFlow: {file: x.yml, commands: [back]}",
        "retry: {commands: [back]}",
        "doubleTapOn: Save",
        "copyTextFrom: field",
        "tapOn: '${MISSING}'",
        "assertVisible: '${VAR.toLowerCase()}'",
        "inputText: '${TETHER_HUB_API_TOKEN}'",
    ] {
        let result = convert(&format!(
            "appId: com.example.App\n---\n- back\n- {command}\n- scroll"
        ));
        assert!(result.yaml.is_none(), "{command}");
        assert_eq!(result.report["items"][1]["kind"], "gap", "{command}");
        assert_eq!(result.report["items"][1]["origin"]["line"], 4, "{command}");
    }
    for source in [
        "- launchApp: com.example.App",
        "- clearState",
        "url: https://example.org\n---\n- scroll",
        "env: {X: null}\n---\n- back",
        "env: {X: '${Y}',Y: '${X}'}\n---\n- back",
    ] {
        assert!(convert(source).yaml.is_none(), "{source}");
    }
}
