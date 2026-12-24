use serde_json::{Value, json};

use super::*;
use crate::agent::Request;

fn asked(tool: &str, arguments: Value) -> Option<(&'static str, Value)> {
    Request {
        tool: tool.into(),
        arguments: arguments.as_object().unwrap().clone(),
    }
    .operation()
    .map(|(name, arguments)| (name, Value::Object(arguments)))
}

/// Every step once, with arguments a held device takes.
pub(crate) fn samples() -> Vec<(&'static str, Value)> {
    let app = "com.example.Notes";
    vec![
        ("list_apps", json!({"include_system":true})),
        ("get_foreground_app", json!({})),
        ("uninstall_app", json!({"bundle_id":app})),
        (
            "set_app_permission",
            json!({"bundle_id":app,"action":"grant","service":"photos"}),
        ),
        ("list_app_permissions", json!({"bundle_id":app})),
        (
            "get_user_defaults",
            json!({"bundle_id":app,"domain":"group.com.example.app","key":"tour"}),
        ),
        (
            "set_user_default",
            json!({"bundle_id":app,"key":"tour","value":{"seen":true},"type":"dictionary"}),
        ),
        (
            "delete_user_default",
            json!({"bundle_id":app,"domain":app,"key":"tour"}),
        ),
        ("get_device_settings", json!({})),
        (
            "set_device_setting",
            json!({"setting":"appearance","value":"dark"}),
        ),
        ("set_device_language", json!({"locale":"fr_FR"})),
        ("set_time_zone", json!({"zone":"Asia/Singapore"})),
        (
            "set_location",
            json!({"latitude":59.3293,"longitude":18.0686}),
        ),
        ("clear_location", json!({})),
        (
            "play_route",
            json!({"points":[{"latitude":1,"longitude":2},{"latitude":1.5,"longitude":2.5}],"speed":1.4}),
        ),
        (
            "set_status_bar",
            json!({"clean":true,"operator_name":"Test"}),
        ),
        ("clear_status_bar", json!({})),
        ("reset_keychain", json!({})),
        ("simulate_memory_warning", json!({})),
        (
            "simulate_biometric",
            json!({"sensor":"face_id","action":"match"}),
        ),
        (
            "send_push_notification",
            json!({"bundle_id":app,"payload":{"aps":{"alert":"Hello"}}}),
        ),
        ("incoming_call", json!({"action":"ring","number":"5550100"})),
        (
            "incoming_sms",
            json!({"number":"5550100","text":"Hi\nthere"}),
        ),
        (
            "read_logs",
            json!({"process":"Notes","level":"error","last_seconds":60,"limit":1000}),
        ),
        ("list_crash_reports", json!({"kind":"crash","limit":200})),
        (
            "read_crash_report",
            json!({"id":"0123456789abcdef0123456789abcdef","raw":true}),
        ),
    ]
}

#[test]
fn every_step_has_a_sample_and_runs_the_tool_of_the_same_name() {
    let samples = samples();
    assert_eq!(
        samples.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        names().collect::<Vec<_>>()
    );
    for (tool, arguments) in samples {
        let (name, sent) = asked(tool, arguments.clone()).unwrap_or_else(|| panic!("{tool}"));
        assert_eq!(name, tool);
        for (key, value) in arguments.as_object().unwrap() {
            assert_eq!(&sent[key], value, "{tool} {key}");
        }
        assert!(sent.get("device").is_none(), "{tool}");
    }
}

#[test]
fn a_device_an_unknown_field_or_a_missing_one_is_refused_for_every_step() {
    for (tool, arguments) in samples() {
        for (key, value) in [
            ("device", json!("Test iPhone")),
            ("path", json!("/Users/someone/file")),
            ("format", json!("text")),
        ] {
            let mut extra = arguments.clone();
            extra[key] = value;
            assert!(asked(tool, extra).is_none(), "{tool} {key}");
        }
        for field in find(tool).unwrap().fields.iter().filter(|f| f.required) {
            let mut less = arguments.clone();
            less.as_object_mut().unwrap().remove(field.name);
            assert!(asked(tool, less).is_none(), "{tool} without {}", field.name);
        }
    }
}

#[test]
fn a_complaint_names_the_argument_and_never_its_value() {
    let said = |tool: &str, arguments: Value| complaint(tool, arguments.as_object().unwrap());
    for (tool, arguments) in samples() {
        assert_eq!(said(tool, arguments), None, "{tool}");
    }
    for (tool, arguments, sentence) in [
        ("tap", json!({}), "There is no such step."),
        ("list_app_permissions", json!({}), "`bundle_id` is missing."),
        (
            "list_app_permissions",
            json!({"bundle_id":"/Users/someone/Notes.app"}),
            "`bundle_id` is a full bundle ID or package name.",
        ),
        (
            "read_logs",
            json!({"level":"loud"}),
            "`level` is one of: debug, info, notice, error, fault.",
        ),
        (
            "read_logs",
            json!({"limit":0}),
            "`limit` is a whole number from 1 to 1000.",
        ),
        (
            "clear_location",
            json!({"device":"Test iPhone"}),
            "This step takes no `device`.",
        ),
        (
            "set_device_setting",
            json!({"setting":"posture","value":"open"}),
            "The posture of a held device is set with a flow's fold step.",
        ),
    ] {
        assert_eq!(said(tool, arguments).as_deref(), Some(sentence), "{tool}");
    }
}

#[test]
fn a_value_of_another_type_or_too_long_is_refused_for_every_field() {
    for (tool, arguments) in samples() {
        for field in find(tool).unwrap().fields {
            let mut wrong = vec![Value::Null, json!("x".repeat(70_000))];
            if !matches!(field.check, Check::Json(_) | Check::Route) {
                wrong.push(json!([1]));
            }
            if !matches!(field.check, Check::Json(_) | Check::Object(_)) {
                wrong.push(json!({"a":1}));
            }
            if !matches!(field.check, Check::Json(_) | Check::Flag | Check::Setting) {
                wrong.push(json!(true));
            }
            for value in wrong {
                let mut other = arguments.clone();
                other[field.name] = value;
                assert!(asked(tool, other).is_none(), "{tool} {}", field.name);
            }
        }
    }
}

#[test]
fn a_path_never_stands_where_an_id_belongs() {
    for path in [
        "/Users/someone/Library",
        "../../Library/Preferences/com.apple.Preferences",
        "~/Library",
        "com.example/../x",
        "-g",
        "NSGlobalDomain",
        "",
    ] {
        for tool in ["uninstall_app", "list_app_permissions", "get_user_defaults"] {
            assert!(
                asked(tool, json!({"bundle_id":path})).is_none(),
                "{tool} {path}"
            );
        }
        assert!(
            asked(
                "get_user_defaults",
                json!({"bundle_id":"com.example.Notes","domain":path})
            )
            .is_none(),
            "{path}"
        );
        assert!(
            asked("read_crash_report", json!({"id":path})).is_none(),
            "{path}"
        );
    }
    // Another app's own preferences are not an app group.
    assert!(
        asked(
            "set_user_default",
            json!({"bundle_id":"com.example.Notes","domain":"com.apple.Preferences","key":"a","value":1})
        )
        .is_none()
    );
}

#[test]
fn the_rules_between_arguments_hold() {
    for (tool, arguments) in [
        ("set_device_language", json!({})),
        (
            "set_device_language",
            json!({"locale":"fr_FR","region":"FR"}),
        ),
        (
            "set_device_setting",
            json!({"setting":"posture","value":"open"}),
        ),
        (
            "set_device_setting",
            json!({"setting":"hinge_angle","value":90}),
        ),
        ("set_status_bar", json!({})),
        (
            "send_push_notification",
            json!({"bundle_id":"com.example.Notes","payload":{"Simulator Target Bundle":"com.example.Other","aps":{}}}),
        ),
        ("read_crash_report", json!({})),
        ("read_crash_report", json!({"app":"Notes"})),
        (
            "read_crash_report",
            json!({"id":"0123456789abcdef0123456789abcdef","latest":true}),
        ),
        ("read_logs", json!({"limit":1001})),
        ("set_location", json!({"latitude":91,"longitude":0})),
        (
            "play_route",
            json!({"points":[{"latitude":1,"longitude":2}]}),
        ),
        (
            "play_route",
            json!({"points":[{"latitude":1,"longitude":2},{"latitude":1,"longitude":2,"altitude":3}]}),
        ),
    ] {
        assert!(
            asked(tool, arguments.clone()).is_none(),
            "{tool} {arguments}"
        );
    }
    assert!(asked("read_crash_report", json!({"latest":true,"app":"Notes"})).is_some());
}

#[test]
fn an_older_mac_is_never_sent_a_step() {
    for (tool, arguments) in samples() {
        let request = Request {
            tool: tool.into(),
            arguments: arguments.as_object().unwrap().clone(),
        };
        assert_eq!(request.guest_refusal(false), Some(TOO_OLD), "{tool}");
        assert_eq!(request.guest_refusal(true), None, "{tool}");
    }
    for tool in ["tap", "open_url", "screenshot", "clear_app_data"] {
        let request = Request {
            tool: tool.into(),
            arguments: Map::new(),
        };
        assert_eq!(request.guest_refusal(false), None, "{tool}");
    }
}

#[test]
fn what_is_not_offered_says_what_to_use() {
    for (tools, sentence) in NOT_OFFERED {
        for tool in *tools {
            assert!(kind(tool).is_none(), "{tool}");
            assert!(asked(tool, json!({})).is_none(), "{tool}");
            for supported in [false, true] {
                let request = Request {
                    tool: (*tool).into(),
                    arguments: Map::new(),
                };
                assert_eq!(request.guest_refusal(supported), Some(*sentence), "{tool}");
            }
        }
    }
}

#[test]
fn what_is_read_waits_for_the_hold() {
    for tool in [
        "list_apps",
        "get_user_defaults",
        "read_logs",
        "read_crash_report",
    ] {
        assert!(reads(tool), "{tool}");
    }
    for tool in ["set_location", "uninstall_app", "tap"] {
        assert!(!reads(tool), "{tool}");
    }
}

#[test]
fn a_report_id_says_nothing_of_the_file_it_stands_for() {
    let native = "/Users/someone/Library/Logs/DiagnosticReports/Lakeside-2026-12-01-101500.ips";
    let id = report_id(native);
    assert!(is_report_id(&id), "{id}");
    assert_eq!(id, report_id(native));
    assert_ne!(id, report_id("Lakeside-2026-12-01-101500.ips"));
    assert!(!is_report_id(native) && !is_report_id(&id.to_uppercase()));
}
