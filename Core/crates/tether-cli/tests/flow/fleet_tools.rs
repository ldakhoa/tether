//! Direct device tools of the fleet MCP server, called with arguments through the real
//! `tether mcp fleet` program against a scripted Mac that records every request it receives.

use std::process::ChildStdin;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use tether_hub_link::WsByteStream;
use tether_hub_link::agent::{self, Reply, Request};

use super::*;

const HUB_TOKEN: &str = "fleet-test-tools";
const TREE: &str = r#"{"checkedTap":true,"screen":{"width":300,"height":500},"elements":[{"ref":"@e1","role":"button","label":"Example","enabled":true,"center":{"x":50,"y":80},"frame":{"x":20,"y":60,"width":60,"height":40}},
{"ref":"@e2","role":"Switch","identifier":"sound","enabled":true,"checked":false,"center":{"x":50,"y":180}}]}"#;

type Log = Arc<Mutex<Vec<(String, Value)>>>;

/// Accepts the next device connection. The MCP server also asks the hub for the device list once
/// at start; that plain request is answered and skipped.
async fn accept_device(listener: &tokio::net::TcpListener) -> WsByteStream<tokio::net::TcpStream> {
    use tokio::io::AsyncWriteExt;
    loop {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut head = [0; 24];
        let read = socket.peek(&mut head).await.unwrap();
        if head[..read].starts_with(b"GET /api/v1/devices ") {
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n[]",
                )
                .await
                .unwrap();
            continue;
        }
        return WsByteStream::new(tokio_tungstenite::accept_async(socket).await.unwrap());
    }
}

/// A Mac that records each request and answers by tool. `press_button lock` is a device that has
/// no such button; `disconnect_device` ends the circuit.
async fn scripted_mac(listener: tokio::net::TcpListener, log: Log) {
    loop {
        let mut stream = accept_device(&listener).await;
        agent::send(&mut stream, &Reply::Ready, agent::MAX_REPLY)
            .await
            .unwrap();
        while let Ok(request) = agent::receive::<Request>(&mut stream, agent::MAX_REQUEST).await {
            let arguments = Value::Object(request.arguments.clone());
            log.lock()
                .unwrap()
                .push((request.tool.clone(), arguments.clone()));
            let reply = match request.tool.as_str() {
                "query_ui_tree" => Reply::Done { text: TREE.into() },
                agent::PREPARE_NETWORK => Reply::Done {
                    text: agent::NETWORK_READY.into(),
                },
                "swipe" => Reply::delivered(Some(true)),
                "press_button" if arguments["button"] == "lock" => Reply::Failed {
                    message: "This device has no lock button.".into(),
                },
                "disconnect_device" => Reply::Released,
                _ => Reply::delivered(None),
            };
            agent::send(&mut stream, &reply, agent::MAX_REPLY)
                .await
                .unwrap();
            if request.tool == "disconnect_device" {
                break;
            }
        }
    }
}

struct Client {
    input: ChildStdin,
    lines: Receiver<String>,
}

impl Client {
    fn start(command: Command) -> (Foreground, Self) {
        let mut command = command;
        command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
        command.stdin(Stdio::piped());
        let (mut child, lines) = Foreground::start(command);
        let mut client = Self {
            input: child.0.stdin.take().unwrap(),
            lines,
        };
        let init = client.ask(
            "initialize",
            json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}),
        );
        assert_eq!(init["result"]["serverInfo"]["name"], "tether-fleet");
        writeln!(
            client.input,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .unwrap();
        (child, client)
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        writeln!(
            self.input,
            "{}",
            json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
        )
        .unwrap();
        let response = self.lines.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(!response.contains(HUB_TOKEN));
        serde_json::from_str(&response).unwrap()
    }

    fn tool(&mut self, name: &str, args: Value) -> Value {
        self.ask("tools/call", json!({"name":name,"arguments":args}))
    }
}

fn text(result: &Value) -> String {
    result["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

fn failed(result: &Value) -> bool {
    result["result"]["isError"] == true
}

fn sent(log: &Log) -> Vec<String> {
    log.lock()
        .unwrap()
        .iter()
        .map(|(tool, _)| tool.clone())
        .collect()
}

#[test]
fn direct_device_tools_reach_the_mac_with_their_arguments_and_refuse_bad_ones_before_it() {
    let world = allow();
    let listener = world
        .runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let log: Log = Default::default();
    let mac = world.runtime.spawn(scripted_mac(listener, log.clone()));
    let command = cli(&world.socket, &["mcp", "fleet", &origin, "--allow-devices"]);
    let (_child, mut client) = Client::start(command);
    let id = "A".repeat(43);
    let session = json!({"sessionId":id});

    // A tool without a connection never leaves the server.
    let early = client.tool("press_button", json!({"sessionId":id,"button":"home"}));
    assert!(failed(&early), "{early}");
    assert!(text(&early).contains("connect_device"), "{early}");
    assert!(sent(&log).is_empty());

    let connected = client.tool("connect_device", session.clone());
    assert!(text(&connected).contains("connected"), "{connected}");

    // Success: each tool delivers its own name and exactly its own arguments.
    let swipe = client.tool(
        "swipe",
        json!({"sessionId":id,"from_x":10,"from_y":20,"to_x":30,"to_y":40,"duration_ms":250}),
    );
    assert!(!failed(&swipe), "{swipe}");
    assert!(text(&swipe).contains("verified"), "{swipe}");
    let home = client.tool("press_button", json!({"sessionId":id,"button":"home"}));
    assert!(!failed(&home), "{home}");
    let key = client.tool("press_key", json!({"sessionId":id,"key":"return"}));
    assert!(!failed(&key), "{key}");
    let ime = client.tool("press_key", json!({"sessionId":id,"key":"ime_action"}));
    assert!(!failed(&ime), "{ime}");
    let typed = client.tool(
        "type_text",
        json!({"sessionId":id,"text":"sample","clear":true}),
    );
    assert!(!failed(&typed), "{typed}");
    let plain = client.tool("type_text", json!({"sessionId":id,"text":"more"}));
    assert!(!failed(&plain), "{plain}");
    let tree = client.tool("query_ui_tree", session.clone());
    assert!(!failed(&tree), "{tree}");
    assert!(text(&tree).contains("Example"), "{tree}");

    // The device can refuse: the failure is reported and the hold stays usable.
    let lock = client.tool("press_button", json!({"sessionId":id,"button":"lock"}));
    assert!(failed(&lock), "{lock}");
    assert!(text(&lock).contains("no lock button"), "{lock}");
    let after = client.tool("press_key", json!({"sessionId":id,"key":"return"}));
    assert!(!failed(&after), "{after}");

    // Refusal: wrong arguments are protocol errors and nothing reaches the Mac.
    let before = sent(&log).len();
    for (name, args) in [
        (
            "swipe",
            json!({"sessionId":id,"from_x":1,"from_y":2,"to_x":3}),
        ),
        (
            "swipe",
            json!({"sessionId":id,"from_x":1,"from_y":2,"to_x":3,"to_y":4,"duration_ms":0}),
        ),
        (
            "swipe",
            json!({"sessionId":id,"from_x":1,"from_y":2,"to_x":3,"to_y":4,"duration_ms":60001}),
        ),
        ("press_button", json!({"sessionId":id})),
        ("press_button", json!({"sessionId":id,"button":"teleport"})),
        ("press_button", json!({"sessionId":id,"button":7})),
        (
            "press_button",
            json!({"sessionId":id,"button":"home","device":"other"}),
        ),
        ("press_key", json!({"sessionId":id})),
        ("press_key", json!({"sessionId":id,"key":"not-a-key"})),
        (
            "press_key",
            json!({"sessionId":id,"key":"return","modifiers":["shift"]}),
        ),
        ("type_text", json!({"sessionId":id})),
        ("type_text", json!({"sessionId":id,"text":"x","ref":"@e1"})),
        (
            "type_text",
            json!({"sessionId":id,"text":"x","clear":"yes"}),
        ),
        ("type_text", json!({"sessionId":id,"text":7})),
        (
            "query_ui_tree",
            json!({"sessionId":id,"format":"json","refs":false}),
        ),
        ("shutdown_device", json!({"sessionId":id,"device":"other"})),
        ("disconnect_device", json!({"sessionId":id,"force":true})),
    ] {
        let result = client.tool(name, args.clone());
        assert_eq!(result["error"]["code"], -32602, "{name} {args}: {result}");
    }
    assert_eq!(sent(&log).len(), before, "a refused call reached the Mac");

    // Another session's id never reaches this hold either.
    let other = client.tool("shutdown_device", json!({"sessionId":"B".repeat(43)}));
    assert!(failed(&other), "{other}");
    assert_eq!(sent(&log).len(), before);

    let down = client.tool("shutdown_device", session.clone());
    assert!(!failed(&down), "{down}");
    let released = client.tool("disconnect_device", session.clone());
    assert!(!failed(&released), "{released}");
    assert!(text(&released).contains("released"), "{released}");
    let stale = client.tool("query_ui_tree", session);
    assert!(failed(&stale), "{stale}");
    assert!(text(&stale).contains("connect_device"), "{stale}");

    let log = log.lock().unwrap().clone();
    let tools = log
        .iter()
        .map(|(tool, _)| tool.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        tools,
        [
            "swipe",
            "press_button",
            "press_key",
            "press_key",
            "type_text",
            "type_text",
            "query_ui_tree",
            "press_button",
            "press_key",
            "shutdown_device",
            "disconnect_device"
        ]
    );
    let swipe = &log[0].1;
    for (key, value) in [
        ("from_x", 10.0),
        ("from_y", 20.0),
        ("to_x", 30.0),
        ("to_y", 40.0),
    ] {
        assert_eq!(swipe[key].as_f64(), Some(value), "{swipe}");
    }
    assert_eq!(swipe["duration_ms"].as_u64(), Some(250));
    assert_eq!(log[1].1, json!({"button":"home"}));
    assert_eq!(log[2].1, json!({"key":"return"}));
    assert_eq!(log[3].1, json!({"key":"ime_action"}));
    assert_eq!(log[4].1, json!({"text":"sample","clear":true}));
    assert_eq!(log[5].1, json!({"text":"more"}));
    assert_eq!(log[7].1, json!({"button":"lock"}));
    assert_eq!(log[9].1, json!({}));
    assert_eq!(log[10].1, json!({}));
    mac.abort();
}

#[test]
fn an_unreachable_hub_is_named_by_the_mcp_server_and_by_flow_run() {
    let world = allow();
    let mut command = cli(
        &world.socket,
        &["mcp", "fleet", "http://127.0.0.1:1", "--allow-devices"],
    );
    command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
    let (_child, mut client) = Client::start(command);
    for (tool, args) in [
        ("list_devices", json!({})),
        ("explain_devices", json!({})),
        ("list_builds", json!({})),
    ] {
        let result = client.tool(tool, args);
        let message = text(&result);
        assert!(failed(&result), "{tool}: {result}");
        assert!(
            message.contains("Cannot reach 127.0.0.1:1")
                && message.contains("Check the address, the port and the network."),
            "{tool}: {result}"
        );
        assert!(!message.to_lowercase().contains("certificate"), "{result}");
    }

    let flow = world.folder().join("hub-down.yml");
    std::fs::write(&flow, "steps: [back]").unwrap();
    let ran = cli(
        &world.socket,
        &[
            "flow",
            "run",
            "--hub",
            "http://127.0.0.1:1",
            flow.to_str().unwrap(),
        ],
    )
    .env("TETHER_HUB_API_TOKEN", HUB_TOKEN)
    .output()
    .unwrap();
    let report = format!(
        "{}{}",
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    );
    assert!(!ran.status.success(), "{report}");
    assert!(
        report.contains("Cannot reach 127.0.0.1:1")
            && report.contains("Check the address, the port and the network."),
        "{report}"
    );
    assert!(!report.to_lowercase().contains("certificate"), "{report}");
}

#[test]
fn the_flows_topic_teaches_checks_and_refuses_unknown_topics() {
    let world = allow();
    for devices in [false, true] {
        let mut command = cli(&world.socket, &["mcp", "fleet", "http://127.0.0.1:1"]);
        if devices {
            command.arg("--allow-devices");
        }
        let (_child, mut client) = Client::start(command);
        let tools = client.ask("tools/list", json!({}));
        let guide = tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "get_testing_guide")
            .unwrap()
            .clone();
        assert_eq!(
            guide["inputSchema"]["properties"]["topic"]["enum"],
            json!(["testing", "migration", "flows", "ci", "cloud"])
        );
        let cloud = text(&client.tool("get_testing_guide", json!({"topic":"cloud"})));
        assert!(cloud.contains("get_build_access") && cloud.contains("builder local"));
        let flows = text(&client.tool("get_testing_guide", json!({"topic":"flows"})));
        for phrase in [
            "query_ui_tree",
            "expect",
            "appear",
            "gone",
            "ignore_numbers",
            "field_value",
            "checked: false",
            "turn_on",
            "turn_off",
            "Never retry with a plain tap",
            "ime_action",
            "run_flow",
            "absent",
            "list_captured_steps",
            "flow run",
            "Never write a secret",
            "tapOn",
            "flow schema",
            "at: [x, y]",
            "wait_seconds",
            "terminate_app",
            "launch-defaults.yaml",
            "remove_lines",
            "--retries",
            "loosen a check",
        ] {
            assert!(flows.contains(phrase), "{phrase}: {flows}");
        }
        // An agent reads the whole guide at once: it stays short.
        assert!(flows.len() < 6 * 1024, "{} bytes", flows.len());
        if devices {
            let run_flow = tools["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == "run_flow")
                .unwrap();
            let description = run_flow["description"].as_str().unwrap();
            assert!(
                description.contains("open_url, terminate,"),
                "{description}"
            );
        }
        let testing = text(&client.tool("get_testing_guide", json!({})));
        assert_ne!(testing, flows);
        let ci = text(&client.tool("get_testing_guide", json!({"topic":"ci"})));
        assert!(ci.contains("close-run") && ci.len() < 6 * 1024, "{ci}");
        for args in [
            json!({"topic":"unknown"}),
            json!({"topic":"flows","extra":true}),
            json!({"topic":["flows"]}),
        ] {
            let refused = client.tool("get_testing_guide", args.clone());
            assert_eq!(refused["error"]["code"], -32602, "{args}: {refused}");
        }
    }
}

#[test]
fn checks_run_during_a_capture_are_recorded_and_a_flow_that_types_is_not() {
    let world = allow();
    let listener = world
        .runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let log: Log = Default::default();
    let mac = world.runtime.spawn(scripted_mac(listener, log.clone()));
    let command = cli(&world.socket, &["mcp", "fleet", &origin, "--allow-devices"]);
    let (_child, mut client) = Client::start(command);
    let id = "A".repeat(43);
    let connected = client.tool("connect_device", json!({"sessionId":id,"capture":true}));
    assert!(text(&connected).contains("connected"), "{connected}");

    // A capture cannot record that something is gone or that a slow thing showed. The agent runs
    // those checks itself, and they become steps of the capture.
    let checks = "steps: [{visible: {label: Example, within: 2}}, {absent: {label: Spinner, within: 2}}, {visible: {id: sound, checked: false}}]";
    let ran = client.tool("run_flow", json!({"sessionId":id,"yaml":checks}));
    assert!(!failed(&ran), "{ran}");
    let listed = client.tool("list_captured_steps", json!({"sessionId":id}));
    let steps: Value = serde_json::from_str(&text(&listed)).unwrap();
    assert_eq!(steps["count"], 3, "{steps}");
    for (index, action) in ["visible", "absent", "visible"].into_iter().enumerate() {
        assert_eq!(steps["steps"][index]["action"], action, "{steps}");
        assert_eq!(steps["steps"][index]["source"], "run_flow", "{steps}");
    }

    assert!(
        sent(&log)
            .iter()
            .all(|tool| matches!(tool.as_str(), "query_ui_tree" | agent::PREPARE_NETWORK)),
        "{:?}",
        sent(&log)
    );
    let settled = client.tool(
        "run_flow",
        json!({"sessionId":id,"yaml":"steps: [{turnOff: {id: sound}}]"}),
    );
    assert!(
        !failed(&settled) && text(&settled).contains("already_satisfied"),
        "{settled}"
    );
    assert!(!sent(&log).iter().any(|tool| tool == "tap"));
    let invalid = client.tool(
        "run_flow",
        json!({"sessionId":id,"yaml":"steps: [{assertVisible: {id: sound, checked: 'false'}}]"}),
    );
    assert!(failed(&invalid), "{invalid}");

    // Typing cannot be recorded from a written flow, so none of it runs or is added.
    let before = sent(&log).len();
    let typing = client.tool(
        "run_flow",
        json!({"sessionId":id,"yaml":"steps: [back, {type: {text: sample}}]"}),
    );
    assert!(failed(&typing), "{typing}");
    assert!(text(&typing).contains("No steps ran"), "{typing}");
    assert_eq!(sent(&log).len(), before, "a refused flow reached the Mac");
    let listed = client.tool("list_captured_steps", json!({"sessionId":id}));
    let steps: Value = serde_json::from_str(&text(&listed)).unwrap();
    assert_eq!(steps["count"], 4, "{steps}");
    assert_eq!(steps["steps"][3]["action"], "turn_off");

    let before = sent(&log).len();
    for at in [json!([1.1, 0.5]), json!([0.25]), json!([false, 0.5])] {
        let invalid = client.tool("tap", json!({"sessionId":id,"text":"Example","at":at}));
        assert_eq!(invalid["error"]["code"], -32602, "{invalid}");
    }
    assert_eq!(sent(&log).len(), before);
    let missing = client.tool("tap", json!({"sessionId":id,"ref":"@e2","at":[0.9,0.5]}));
    assert!(
        failed(&missing) && text(&missing).contains("No input sent"),
        "{missing}"
    );
    assert_eq!(&sent(&log)[before..], ["query_ui_tree"]);

    for hold in [None, None, Some(700)] {
        let mut args = json!({"sessionId":id,"text":"Example","at":[0.9,0.25]});
        if let Some(duration) = hold {
            args["holdMs"] = json!(duration);
        }
        let reply = client.tool("tap", args);
        assert!(!failed(&reply) && reply.get("error").is_none(), "{reply}");
    }
    let presses: Vec<_> = log
        .lock()
        .unwrap()
        .iter()
        .filter(|(tool, _)| tool == "tap")
        .map(|(_, args)| args.clone())
        .collect();
    assert_eq!(
        presses,
        [
            json!({"ref":"@e1","at":[0.9,0.25]}),
            json!({"ref":"@e1","at":[0.9,0.25]}),
            json!({"ref":"@e1","at":[0.9,0.25],"holdMs":700}),
        ]
    );
    let listed = client.tool("list_captured_steps", json!({"sessionId":id}));
    let steps: Value = serde_json::from_str(&text(&listed)).unwrap();
    assert_eq!(steps["count"], 7, "{steps}");
    for (pos, action) in [
        "visible",
        "absent",
        "visible",
        "turn_off",
        "tap",
        "tap",
        "long_press",
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(steps["steps"][pos]["action"], action, "{steps}");
        if pos >= 4 {
            assert_eq!(steps["steps"][pos]["at"], json!([0.9, 0.25]));
        }
    }
    mac.abort();
}
