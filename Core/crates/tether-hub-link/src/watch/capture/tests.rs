use super::*;

fn send(session: &mut Session, event: &Value) -> Option<Update> {
    session.accept(event.as_object().unwrap().clone())
}

fn start() -> Value {
    json!({"capture":"verify","verification":{"flow":1,"attempt":1,"refined":false,"steps":2}})
}

fn new_session(exports: bool) -> Session {
    let mut session = Session::default();
    assert!(matches!(
        session.accept(Marker::Enable { exports }.request().arguments),
        Some(Update::Enabled)
    ));
    session
}

fn step(number: usize, action: &str, status: &str) -> Value {
    json!({"flow":1,"step":number,"action":action,"status":status})
}

fn complete(session: &mut Session) {
    for (number, action) in [(1, "clear_state"), (2, "launch")] {
        for status in ["running", "passed"] {
            let Some(Update::Broadcast(value)) = send(session, &step(number, action, status))
            else {
                panic!("step rejected")
            };
            assert_eq!(value["verification"]["attempt"], 1);
        }
    }
}

#[test]
fn test_rows_keep_the_plain_activity_allowlist_and_require_negotiation() {
    let mut test = step(1, "type", "running");
    test["test"] = json!(1);
    assert!(Activity::parse(&test.to_string()).is_none());
    let mut session = Session::default();
    assert!(send(&mut session, &test).is_none());
    assert!(send(&mut session, &start()).is_none());
    let mut session = new_session(false);
    assert!(
        session
            .accept(Marker::Enable { exports: true }.request().arguments)
            .is_none()
    );
    for (key, value) in [
        ("test", json!(0)),
        ("test", json!(-1)),
        ("test", json!("text")),
        ("text", json!("private")),
        ("result", json!({})),
        ("name", json!("title")),
    ] {
        let mut invalid = test.clone();
        invalid[key] = value;
        assert!(send(&mut session, &invalid).is_none());
    }
    assert!(matches!(send(&mut session, &test), Some(Update::Broadcast(value)) if value == test));
    let mut named = start();
    named["verification"]["name"] = json!("private");
    assert!(send(&mut session, &named).is_none());
    assert!(send(&mut session, &start()).is_some());
    assert!(send(&mut session, &test).is_none());
    complete(&mut session);
    assert!(send(&mut session, &json!({"capture":"result","flow":1,"result":{"status":"passed","yaml":"# MCP capture verified on try 1 (private)"}})).is_none());
    assert!(
        send(
            &mut session,
            &json!({"capture":"result","flow":1,"result":{"status":"passed"}})
        )
        .is_some()
    );
}

#[test]
fn rejects_invalid_names_out_of_order_results_and_payloads_on_failure() {
    let mut session = new_session(true);
    for (key, value) in [
        ("name", json!("   ")),
        ("name", json!("bad\nname")),
        ("name", json!("é".repeat(65))),
        ("attempt", json!(0)),
        ("flow", json!(0)),
        ("steps", json!(1)),
        ("refined", json!(true)),
        ("url", json!("hidden")),
    ] {
        let mut invalid = start();
        invalid["verification"][key] = value;
        assert!(send(&mut session, &invalid).is_none());
    }
    let finish = |result: Value| json!({"capture":"result","flow":1,"result":result});
    let success = finish(json!({"status":"passed"}));
    assert!(send(&mut session, &success).is_none());
    assert!(send(&mut session, &start()).is_some());
    for event in [
        start(),
        success.clone(),
        step(1, "tap", "running"),
        step(1, "clear_state", "passed"),
        step(2, "launch", "running"),
    ] {
        assert!(send(&mut session, &event).is_none());
    }
    assert!(send(&mut session, &step(1, "clear_state", "running")).is_some());
    assert!(send(&mut session, &step(1, "clear_state", "failed")).is_some());
    for event in [
        success,
        step(2, "launch", "running"),
        finish(json!({"status":"failed","step":2})),
        finish(json!({"status":"failed","step":1,"yaml":"private"})),
        finish(json!({"status":"unavailable","message":"private"})),
    ] {
        assert!(send(&mut session, &event).is_none());
    }
    let failure = finish(json!({"status":"failed","step":1}));
    assert!(send(&mut session, &failure).is_some());
    assert!(send(&mut session, &failure).is_none());
    assert!(send(&mut session, &start()).is_none());
}

#[test]
fn escaped_yaml_budget_is_enforced_by_both_client_and_hub() {
    let header = "# MCP capture verified on try 1 (2 recorded steps).\n";
    let exact = format!(
        "{header}{}",
        "a".repeat(YAML_LIMIT - json!(header).to_string().len())
    );
    let oversized = format!("{header}{}", "\n".repeat(YAML_LIMIT / 2));
    let mut session = new_session(true);
    assert!(send(&mut session, &start()).is_some());
    complete(&mut session);
    for yaml in [&oversized, "steps: []", "# MCP capture verified on try 2 ("] {
        assert!(
            send(
                &mut session,
                &json!({"capture":"result","flow":1,"result":{"status":"passed","yaml":yaml}})
            )
            .is_none()
        );
    }
    for (source, omitted) in [(&exact, false), (&oversized, true)] {
        let request = Marker::Result {
            flow: 1,
            result: Outcome::passed(Some(source)),
        }
        .request();
        assert!(serde_json::to_vec(&request).unwrap().len() < crate::agent::MAX_REQUEST);
        assert_eq!(request.arguments["result"].get("yaml").is_none(), omitted);
        if omitted {
            assert_eq!(request.arguments["result"]["oversized"], true);
        }
    }
    assert!(
        session
            .accept(
                Marker::Result {
                    flow: 1,
                    result: Outcome::passed(Some(&exact))
                }
                .request()
                .arguments
            )
            .is_some()
    );
}
