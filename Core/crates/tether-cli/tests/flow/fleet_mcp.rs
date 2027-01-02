use std::net::TcpListener;
use std::process::ChildStdin;
use std::sync::mpsc::Receiver;

use base64::{Engine, engine::general_purpose::STANDARD};
use tether_hub_link::WsByteStream;

use super::*;

const RUN: &str = "00000000-0000-0000-0000-00000000a001";
const HUB_TOKEN: &str = "fleet-test-reader";

/// Accepts the next device connection. The MCP server also asks the hub for the device list once
/// at start, on the same address in these tests; that plain request is answered and skipped.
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

fn reports(listener: TcpListener, large: bool) -> Vec<String> {
    let mut paths = Vec::new();
    for stream in listener.incoming() {
        let mut stream = stream.unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut lines = BufReader::new(&stream).lines();
        let Some(line) = lines.next() else {
            break;
        };
        let line = line.unwrap();
        let path = line
            .strip_prefix("GET ")
            .unwrap()
            .strip_suffix(" HTTP/1.1")
            .unwrap();
        let headers = lines
            .map_while(Result::ok)
            .take_while(|line| !line.is_empty())
            .collect::<Vec<_>>();
        assert!(headers.contains(&format!("authorization: Bearer {HUB_TOKEN}")));
        assert!(
            !headers
                .iter()
                .any(|line| line.contains("device-test-token"))
        );
        paths.push(path.to_owned());
        let mut status = 200;
        let body = if path == "/api/v1/devices" {
            json!({"items":[{"sessionId":"S".repeat(43), "revision":"R".repeat(43),
                "kind":"emulator","platform":"Android"}]})
            .to_string()
            .into_bytes()
        } else if path == format!("/api/v1/bookings/1700000099-{RUN}") {
            // Before the hub included a device summary it returned both pins.
            json!({"status":"reserved","sessionId":"S".repeat(43),
                "revision":"R".repeat(43)})
            .to_string()
            .into_bytes()
        } else if path == format!("/api/v1/bookings/1700000000-{RUN}?wait=2") {
            json!({"status":"expired"}).to_string().into_bytes()
        } else if path.starts_with("/api/v1/bookings/") && path.contains("/attach?") {
            // Stop at the upgrade. A compatible reservation gets exactly one attempt.
            status = 409;
            b"Booking cannot be attached.".to_vec()
        } else if path.starts_with("/api/v1/bookings/") && path.ends_with(RUN) {
            let (_, (kind, _, _, legacy)) = HANDOVERS
                .iter()
                .enumerate()
                .find(|(i, _)| path == format!("/api/v1/bookings/17000000{i:02}-{RUN}"))
                .unwrap();
            let mut receipt = json!({"status":"reserved","device":{"kind":kind}});
            if !legacy {
                receipt["sessionId"] = json!("S".repeat(43));
                receipt["revision"] = json!("R".repeat(43));
            }
            receipt.to_string().into_bytes()
        } else if path == "/api/v1/bookings/active" {
            json!({"items":[]}).to_string().into_bytes()
        } else if path == "/api/v1/bookings/stats" {
            json!({"items":[],"minimumSamples":5,"windowSeconds":3600})
                .to_string()
                .into_bytes()
        } else if path == "/api/v1/devices/explain?platform=ios&require=abi%3Darm64" {
            json!({"status":"busy","advice":"Wait for release.","items":[]})
                .to_string()
                .into_bytes()
        } else if path.ends_with("/screenshot") {
            let mut image = TINY_PNG.to_vec();
            if large {
                image.splice(48..48, std::iter::repeat_n(0, 1536 * 1024));
            }
            image
        } else if path.ends_with(RUN) {
            let flows = (0..6).map(|idx| json!({
                "idx":idx,"status":if idx == 0 {"passed"} else {"failed"},"hasScreenshot":true,
                "steps":[{"name":"tap"}],"file":"test.yml","video":"not sent","imageIndex":42
            })).collect::<Vec<_>>();
            json!({"id":RUN,"flows":flows,"status":"failed","failureKind":"product"})
                .to_string()
                .into_bytes()
        } else if path.contains("status=running") {
            status = 307;
            HUB_TOKEN.as_bytes().to_vec()
        } else {
            json!({"items":[{"id":1}]}).to_string().into_bytes()
        };
        write!(stream, "HTTP/1.1 {status} Reply\r\nContent-Length: {}\r\nLocation: /forbidden\r\nConnection: close\r\n\r\n",body.len()).unwrap();
        let _ = stream.write_all(&body);
    }
    paths
}

struct Agent {
    input: ChildStdin,
    lines: Receiver<String>,
}

impl Agent {
    fn start(mut command: Command, server: &str) -> (Foreground, Self) {
        command.stdin(Stdio::piped());
        let (mut child, lines) = Foreground::start(command);
        let mut agent = Self {
            input: child.0.stdin.take().unwrap(),
            lines,
        };
        let init = agent.ask("initialize", json!({
            "protocolVersion":"2025-06-18", "capabilities":{}, "clientInfo":{"name":"test","version":"1"}
        }));
        assert_eq!(init["result"]["serverInfo"]["name"], server);
        writeln!(
            agent.input,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .unwrap();
        (child, agent)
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

pub(super) fn catalog(socket: &Path) -> Vec<Value> {
    // Every opt-in that adds a tool, so the skill may name it.
    let files = std::env::temp_dir();
    let mut command = cli(
        socket,
        &[
            "mcp",
            "fleet",
            "http://127.0.0.1",
            "--build-project",
            "notes@ABCDEFGHIJKLMNOPQRSTUV",
            "--allow-devices",
            "--allow-clear-state",
            "--allow-files",
            files.to_str().unwrap(),
            "--allow-ports",
            "--allow-hosts",
            "api.internal:443",
            "--allow-egress",
            "--allow-device-changes",
            "--allow-logs",
            "--allow-guest-commands",
            "--allow-save-baseline",
            "--allow-adb",
        ],
    );
    command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
    let (_child, mut agent) = Agent::start(command, "tether-fleet");
    let mut catalog = agent.ask("tools/list", json!({}))["result"]["tools"]
        .as_array()
        .unwrap()
        .clone();
    catalog.retain(|entry| {
        entry["name"]
            .as_str()
            .and_then(tether_core::tools::Tool::from_name)
            .is_none()
    });
    let mut command = cli(
        socket,
        &[
            "mcp",
            "replay",
            "--device",
            "FAKE-IPHONE",
            "--watch-hub",
            "http://127.0.0.1",
        ],
    );
    command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
    let (_replay, mut runner) = Agent::start(command, "tether-replay");
    catalog.extend_from_slice(
        runner.ask("tools/list", json!({}))["result"]["tools"]
            .as_array()
            .unwrap(),
    );
    catalog
}

fn replay(socket: &Path, id: &str) -> (Foreground, Agent) {
    let mut command = cli(socket, &["mcp", "replay", "--device", id]);
    command
        .env("TETHER_URL", "http://127.0.0.1:1")
        .env("TEST_PRIVATE", "sensitive-example");
    Agent::start(command, "tether-replay")
}

#[test]
fn replay_watch_requires_operator_opt_in_and_a_one_use_explicit_id() {
    let world = allow();
    let yaml = "steps: [{type: 'example'}]";
    let (_child, mut standard) = replay(&world.socket, "FAKE-IPHONE");
    assert_eq!(
        standard.tool("prepare_watch", json!({}))["error"]["code"],
        -32602
    );
    assert_eq!(
        standard.tool("run_flow", json!({"yaml":yaml,"watchId":RUN}))["error"]["code"],
        -32602
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut command = cli(
        &world.socket,
        &[
            "mcp",
            "replay",
            "--device",
            "FAKE-IPHONE",
            "--watch-hub",
            &origin,
        ],
    );
    command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
    let (_child, mut agent) = Agent::start(command, "tether-replay");
    let hub = std::thread::spawn(move || {
        let mut messages = Vec::new();
        for _ in 0..2 {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = [0; 256];
            let length = socket.peek(&mut request).unwrap();
            assert!(request[..length].starts_with(b"GET /api/v1/watch HTTP/1.1"));
            messages.push(super::flow_record::watch(socket));
        }
        messages
    });
    let mut prepare = || {
        let reply = agent.tool("prepare_watch", json!({}));
        let data: Value =
            serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert!(
            data["watchUrl"]
                .as_str()
                .unwrap()
                .starts_with("https://hub.example.com/watch#")
        );
        assert_eq!(data["expiresInSeconds"], 120);
        data["watchId"].clone()
    };
    let old = prepare();
    let current = prepare();
    assert_ne!(old, current);
    assert!(world.events().is_empty());
    assert_eq!(
        agent.tool("run_flow", json!({"watchId":old,"yaml":yaml}))["result"]["isError"],
        true
    );
    assert!(world.events().is_empty());
    assert_ne!(
        agent.tool("run_flow", json!({"yaml":yaml}))["result"]["isError"],
        true
    );
    assert!(
        !world
            .events()
            .iter()
            .any(|event| matches!(event, FakeEvent::Screenshot(_)))
    );
    let args = json!({"yaml":yaml, "watchId":current});
    let result = agent.tool("run_flow", args.clone());
    assert!(result.to_string().contains("passed"), "{result}");
    assert_eq!(agent.tool("run_flow", args)["result"]["isError"], true);
    let messages = hub.join().unwrap();
    assert!(messages[0].is_empty());
    assert_eq!(messages[1][0].0, "frame");
    assert_eq!(messages[1].last().unwrap().1["characters"], 7);
    assert!(
        !serde_json::to_string(&messages)
            .unwrap()
            .contains("example")
    );
    assert!(!world.folder().join(".tether").exists());
}

#[test]
fn replay_accepts_one_reviewed_flow_but_no_secret_overrides_or_links() {
    let world = allow();
    let folder = world.folder();
    let yaml = "steps: [{tap: [0.2, 0.3]}]";
    std::fs::create_dir(folder.join("flows")).unwrap();
    std::fs::write(folder.join("flows/demo.yaml"), yaml).unwrap();
    std::fs::write(
        folder.join("flows/private.yml"),
        "steps: [{tap: [0.2, 0.3]}, {type: {secret: TEST_PRIVATE}}]",
    )
    .unwrap();
    std::os::unix::fs::symlink("flows/demo.yaml", folder.join("alias.yml")).unwrap();
    std::os::unix::fs::symlink("flows", folder.join("alias")).unwrap();
    let (_child, mut agent) = replay(&world.socket, "FAKE-IPHONE");
    let list = agent.ask("tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "run_flow");
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], false);
    for args in [
        json!({"yaml":yaml,"device":"FAKE-IPAD"}),
        json!({"yaml":yaml,"path":"flows/demo.yaml"}),
        json!({"yaml":yaml,"secret":"TEST_PRIVATE"}),
        json!({}),
    ] {
        assert_eq!(agent.tool("run_flow", args)["error"]["code"], -32602);
    }
    for args in [
        json!({"path":"alias.yml"}),
        json!({"path":"alias/demo.yaml"}),
        json!({"path":"flows/../flows/demo.yaml"}),
        json!({"path":folder.join("flows/demo.yaml")}),
        json!({"path":"flows/private.yml"}),
        json!({"yaml":"steps: [{type: {secret: TEST_PRIVATE}}]"}),
    ] {
        let refused = agent.tool("run_flow", args);
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert!(!refused.to_string().contains("sensitive-example"));
    }
    assert!(world.events().is_empty());
    for args in [json!({"yaml":yaml}), json!({"path":"./flows/demo.yaml"})] {
        let result = agent.tool("run_flow", args);
        let output = result["result"]["content"][0]["text"].as_str().unwrap();
        let case: Value = serde_json::from_str(output).unwrap_or_else(|_| panic!("{output}"));
        assert_eq!(case["status"], "passed");
        assert_eq!(case["steps"][0]["reach"], "delivered");
    }
    let failure = agent.tool(
        "run_flow",
        json!({"yaml":"steps: [{visible: {label: NotHere, within: 0.001}}]"}),
    );
    assert_eq!(failure["result"]["isError"], true);
    assert!(failure.to_string().contains("product"), "{failure}");
    assert_eq!(
        world
            .backend
            .fake_session("FAKE-IPHONE")
            .unwrap()
            .touches()
            .len(),
        4
    );
    assert!(
        !world
            .events()
            .iter()
            .any(|event| matches!(event, FakeEvent::Screenshot(_)))
    );
    assert!(!folder.join(".tether").exists());
}

#[test]
fn replay_reports_each_unmet_expectation_and_distinguishes_an_approval_refusal() {
    let world = World::start(ApprovalDecision::Deny);
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    phone.set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("Button", Rect::new(20.0, 100.0, 150.0, 30.0))
                .label("Private action")
                .identifier("submit"),
        ]),
    );
    let (_child, mut agent) = replay(&world.socket, "FAKE-IPHONE");
    let read = |response: Value, failed: bool| -> Value {
        assert_eq!(response["result"]["isError"] == true, failed, "{response}");
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!text.contains("Private") && !text.contains("submit"));
        serde_json::from_str(text).unwrap_or_else(|_| panic!("{text}"))
    };
    let pass = read(
        agent.tool(
            "run_flow",
            json!({"yaml":"steps: [{visible: {id: submit}}]"}),
        ),
        false,
    );
    assert_eq!(pass["status"], "passed");
    assert_eq!(pass["steps"][0]["name"], "visible");
    let denied = read(
        agent.tool(
            "run_flow",
            json!({"yaml":"steps: [{open_url: 'https://example.com'}]"}),
        ),
        true,
    );
    assert_eq!(denied["problem"]["kind"], "environment");
    assert_eq!(denied["steps"][0]["name"], "open_url");
    let yaml = r#"
steps:
  - visible: {id: submit}
  - tap: {id: submit}
    expect:
      appear: [{text: Private result}, {id: missing}]
      gone: [{id: absent}, {text: Private action}]
"#;
    // Replay uses the full default wait for changes, longer than the usual test RPC deadline.
    writeln!(
        agent.input,
        "{}",
        json!({"jsonrpc":"2.0","id":23,"method":"tools/call",
        "params":{"name":"run_flow","arguments":{"yaml":yaml}}})
    )
    .unwrap();
    let line = agent.lines.recv_timeout(Duration::from_secs(20)).unwrap();
    let failed = read(serde_json::from_str(&line).unwrap(), true);
    assert_eq!(failed["problem"]["kind"], "product");
    assert_eq!(
        failed["problem"]["message"],
        "step 2 (tap): unmet expectations: appear #1, appear #2, gone #2"
    );
    assert_eq!(failed["steps"][0]["name"], "visible");
    assert_eq!(failed["steps"][1]["name"], "tap");
    assert_eq!(failed["steps"][1]["effect"], "failed");
    assert_eq!(phone.touches().len(), 2);
    assert!(!world.folder().join(".tether").exists());
}

#[test]
fn replay_needs_a_pinned_virtual_device_and_obeys_holds_and_approvals() {
    let holds = Arc::new(tether_core::device_holds::fake::FakeDeviceHolds::default());
    let world = World::start_with(ApprovalDecision::Deny, |host| {
        host.holds = Some(holds.clone())
    });
    let mut devices = tether_core::testing::sample_devices("fake");
    devices[2].state = tether_core::model::DeviceState::Booted;
    devices[2].unavailability_reason = None;
    world.backend.set_devices(devices);
    for args in [
        vec!["mcp", "replay"],
        vec![
            "mcp",
            "replay",
            "--device",
            "FAKE-IPHONE",
            "--url",
            "http://127.0.0.1",
        ],
        vec![
            "mcp",
            "replay",
            "--device",
            "FAKE-IPHONE",
            "--allow-screenshots",
        ],
    ] {
        assert_eq!(
            run(&world.socket, &args, &[("TETHER_DEVICE", "FAKE-IPHONE")]).code,
            2
        );
    }
    let tap = json!({"yaml":"steps: [{tap: [0.2, 0.3]}]"});
    for id in ["Fake iPhone", "FAKE-IPAD", "FAKE-PHONE"] {
        let (_child, mut agent) = replay(&world.socket, id);
        assert_eq!(
            agent.tool("run_flow", tap.clone())["result"]["isError"],
            true
        );
    }
    let (_child, mut agent) = replay(&world.socket, "FAKE-IPHONE");
    let denied = agent.tool(
        "run_flow",
        json!({"yaml":"steps: [{open_url: 'https://example.com'}]"}),
    );
    assert_eq!(denied["result"]["isError"], true);
    assert!(denied.to_string().contains("environment"));
    holds.hold_for_person("FAKE-IPHONE");
    let busy = agent.tool("run_flow", tap);
    assert_eq!(busy["result"]["isError"], true);
    assert!(busy.to_string().contains("environment"));
    assert!(world.events().is_empty());
}

#[test]
fn replay_stops_on_cancellation_or_eof_and_releases_the_device() {
    for disconnect in [false, true] {
        let holds = Arc::new(tether_core::device_holds::fake::FakeDeviceHolds::default());
        let world = World::start_with(ApprovalDecision::AllowOnce, |host| {
            host.holds = Some(holds.clone())
        });
        let (_child, mut agent) = replay(&world.socket, "FAKE-IPHONE");
        let yaml = "steps: [{tap: [0.2, 0.3]}, {visible: NotHere}, {tap: [0.6, 0.8]}]";
        writeln!(agent.input,"{}",json!({"jsonrpc":"2.0","id":42,"method":"tools/call","params":{"name":"run_flow","arguments":{"yaml":yaml}}})).unwrap();
        let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
        let until = Instant::now() + Duration::from_secs(4);
        while phone.touches().len() < 2 {
            assert!(Instant::now() < until, "replay did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            agent.tool("run_flow", json!({"yaml":yaml}))["error"]["code"],
            -32603
        );
        if disconnect {
            drop(agent.input);
        } else {
            writeln!(agent.input,"{}",json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":42}})).unwrap();
        }
        while !holds.held_by_agents.lock().unwrap().is_empty() {
            assert!(
                Instant::now() < until,
                "device remained held after cancellation"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(phone.touches().len(), 2);
    }
}

#[test]
fn author_flow_and_save_flow_have_separate_permissions_and_never_overwrite() {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    let world = allow();
    let root = world.folder().join(".tether");
    let flows = root.join("flows");
    let file = flows.join("notes.yaml");
    let start = |flags: &[&str]| {
        let mut command = cli(&world.socket, &["mcp", "fleet", "http://127.0.0.1:1"]);
        command.args(flags).env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
        Agent::start(command, "tether-fleet")
    };
    let prompt = json!({"name":"author_flow"});
    let simple = json!({"name":"notes","yaml":"steps: [{visible: Welcome}]"});
    for flags in [&[][..], &["--allow-devices", "--allow-flow-files"]] {
        let (_child, mut agent) = start(flags);
        let list = agent.ask("prompts/list", json!({}));
        let draft = agent.ask("prompts/get", prompt.clone());
        if flags.is_empty() {
            assert!(list["result"]["prompts"].as_array().unwrap().is_empty());
            assert!(draft.get("error").is_some());
        } else {
            assert_eq!(list["result"]["prompts"][0]["name"], "author_flow");
            assert!(draft.to_string().contains("File creation is disabled"));
        }
        assert!(
            !agent
                .ask("tools/list", json!({}))
                .to_string()
                .contains("save_flow")
        );
        assert_eq!(
            agent.tool("save_flow", simple.clone())["error"]["code"],
            -32602
        );
        assert!(!root.exists());
    }
    let (_child, mut agent) = start(&["--allow-devices", "--allow-save-flows"]);
    let catalog = agent.ask("tools/list", json!({}));
    let tools = catalog["result"]["tools"].as_array().unwrap();
    let save = tools
        .iter()
        .find(|tool| tool["name"] == "save_flow")
        .unwrap();
    assert_eq!(save["annotations"]["readOnlyHint"], false);
    assert_eq!(save["annotations"]["destructiveHint"], false);
    let replay = tools
        .iter()
        .find(|tool| tool["name"] == "run_flow")
        .unwrap();
    assert!(replay["inputSchema"]["properties"].get("path").is_none());
    for invalid in [
        json!({"name":"other"}),
        json!({"name":"author_flow","arguments":{"yaml":"private"}}),
    ] {
        assert_eq!(agent.ask("prompts/get", invalid)["error"]["code"], -32602);
    }
    let draft = agent.ask("prompts/get", prompt);
    let text = draft["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    for expected in [
        "query_ui_tree",
        "list_captured_steps",
        "disconnect_device",
        "save_flow",
    ] {
        assert!(text.contains(expected));
    }
    let yaml = text
        .split_once("```yaml\n")
        .unwrap()
        .1
        .split_once("```")
        .unwrap()
        .0;
    for name in [
        "",
        "../outside",
        "folder/name",
        "/tmp/out",
        "notes.yaml",
        "-option",
        "a\\b",
        &"x".repeat(81),
    ] {
        assert_eq!(
            agent.tool("save_flow", json!({"name":name,"yaml":yaml}))["result"]["isError"],
            true
        );
    }
    for invalid in [
        "steps: []",
        "version: 9\nsteps: [launch]",
        "steps: [{unknown: private}]",
        "steps: [{tap: [3, 4]}]",
    ] {
        let reply = agent.tool("save_flow", json!({"name":"notes","yaml":invalid}));
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        assert!(!reply.to_string().contains("private"));
    }
    for invalid in [
        json!({"name":"notes"}),
        json!({"name":"notes","yaml":yaml,"overwrite":true}),
        json!({"name":"notes","yaml":"a".repeat(1048577)}),
    ] {
        assert_eq!(agent.tool("save_flow", invalid)["error"]["code"], -32602);
    }
    assert!(!root.exists());
    let outside = world.folder().join("other");
    fs::create_dir(&outside).unwrap();
    for link in [&root, &flows] {
        symlink(&outside, link).unwrap();
        assert_eq!(
            agent.tool("save_flow", simple.clone())["result"]["isError"],
            true
        );
        fs::remove_file(link).unwrap();
        fs::create_dir(link).unwrap();
    }
    symlink(outside.join("target"), &file).unwrap();
    assert_eq!(
        agent.tool("save_flow", simple.clone())["result"]["isError"],
        true
    );
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    fs::remove_file(&file).unwrap();
    fs::remove_dir(&flows).unwrap();
    let saved = agent.tool("save_flow", json!({"name":"notes","yaml":yaml}));
    let detail: Value =
        serde_json::from_str(saved["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        detail,
        json!({"path":".tether/flows/notes.yaml","steps":2,"validated":true,"replayed":false})
    );
    assert_eq!(agent.tool("save_flow", simple)["result"]["isError"], true);
    assert_eq!(fs::read_to_string(&file).unwrap(), yaml);
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o077, 0);
    assert_eq!(fs::read_dir(&flows).unwrap().count(), 1);
    assert_eq!(
        world
            .tether(&["flow", "check", ".tether/flows/notes.yaml"])
            .code,
        0
    );
    assert!(world.events().is_empty());
}

#[test]
fn fleet_controls_require_opt_in_and_reject_overrides_before_dialing() {
    let world = allow();
    let id = "A".repeat(43);
    for devices in [false, true] {
        let mut command = cli(&world.socket, &["mcp", "fleet", "http://127.0.0.1:1"]);
        if devices {
            command.arg("--allow-devices");
        }
        command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
        let (_child, mut agent) = Agent::start(command, "tether-fleet");
        let catalog = agent.ask("tools/list", json!({}));
        let listed = catalog["result"]["tools"].as_array().unwrap();
        assert!(!listed.iter().any(|tool| tool["name"] == "install_app"));
        assert!(!listed.iter().any(|tool| tool["name"] == "capture_flow"));
        for name in [
            "start_recording",
            "stop_recording",
            "start_flow_video",
            "read_flow_video",
        ] {
            assert!(!listed.iter().any(|tool| tool["name"] == name));
            assert_eq!(
                agent.tool(name, json!({"sessionId":id}))["error"]["code"],
                -32602
            );
        }
        assert_eq!(
            listed.iter().any(|tool| tool["name"] == "explain_devices"
                && tool["annotations"]["readOnlyHint"] == true),
            devices
        );
        assert_eq!(
            agent.tool("explain_devices", json!({"revision":"r".repeat(43)}))["error"]["code"],
            -32602
        );
        assert_eq!(
            listed
                .iter()
                .any(|tool| tool["name"] == "list_captured_steps"
                    && tool["annotations"]["readOnlyHint"] == true),
            devices
        );
        assert_eq!(
            listed.iter().any(|tool| tool["name"] == "connect_device"
                && tool["inputSchema"]["properties"]["routing"]["enum"] == json!(["list", "warm"])
                && tool["annotations"]["readOnlyHint"] == false),
            devices
        );
        for (name, args) in [
            ("connect_device", json!({"sessionId":"../api"})),
            (
                "connect_device",
                json!({"sessionId":id,"revision":"r".repeat(43),"waitSeconds":5,"routing":"warm"}),
            ),
            ("connect_device", json!({"sessionId":id,"capture":"true"})),
            ("capture_flow", json!({"sessionId":id})),
            ("list_captured_steps", json!({"sessionId":id,"limit":21})),
            ("list_captured_steps", json!({"sessionId":id,"from":0})),
            ("connect_device", json!({"sessionId":id,"shareLive":true})),
            (
                "boot_device",
                json!({"sessionId":id,"admission":"immediate"}),
            ),
            (
                "boot_device",
                json!({"sessionId":id,"admission":"immediate","serviceTier":{"name":"slim","keep":[]}}),
            ),
            ("restart_device", json!({"sessionId":id})),
            ("watch_frame", json!({"sessionId":id})),
            ("share_live", json!({"sessionId":id})),
            ("watch_activity", json!({"sessionId":id})),
            (
                "connect_device",
                json!({"sessionId":id,"device":"FAKE-IPHONE"}),
            ),
            ("tap", json!({"sessionId":id,"label":"OK","x":1,"y":2})),
            ("install_app", json!({"sessionId":id,"buildId":1})),
            (
                "clear_app_data",
                json!({"sessionId":id,"bundle_id":"com.example.Notes"}),
            ),
            (
                "run_flow",
                json!({"sessionId":id,"yaml":"steps: [back]","buildId":0}),
            ),
            (
                "launch_app",
                json!({"sessionId":id,"bundle_id":"test","buildId":1}),
            ),
            (
                "launch_app",
                json!({"sessionId":id,"bundle_id":"test","environment":{}}),
            ),
            ("screenshot", json!({"sessionId":id})),
            ("run_flow", json!({"sessionId":id,"path":"review.yaml"})),
            (
                "run_flow",
                json!({"sessionId":id,"yaml":"steps: [back]","device":"other"}),
            ),
            ("set_tether_setting", json!({"sessionId":id})),
            ("fold", json!({"sessionId":id,"value":"half_open"})),
            (
                "rotate",
                json!({"sessionId":id,"orientation":"portrait","device":"other"}),
            ),
            (
                "set_device_setting",
                json!({"sessionId":id,"setting":"posture","value":"open"}),
            ),
            ("release_device", json!({"sessionId":id})),
        ] {
            assert_eq!(agent.tool(name, args)["error"]["code"], -32602);
        }
        let attempt = agent.tool("tap", json!({"sessionId":id,"label":"OK"}));
        if devices {
            assert_eq!(attempt["result"]["isError"], true);
            assert!(attempt.to_string().contains("connect_device"));
        } else {
            assert_eq!(attempt["error"]["code"], -32602);
        }
    }
}

#[test]
fn fleet_connection_loss_requires_reconnecting_before_another_action() {
    use tether_hub_link::agent::{self, Reply, Request};
    let world = allow();
    let listener = world
        .runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let host = world.runtime.spawn(async move {
        for expected in [
            "screenshot",
            "query_ui_tree",
            "tap",
            agent::PREPARE_NETWORK,
            "check_flow",
            "go_back",
        ] {
            let mut stream = accept_device(&listener).await;
            agent::send(&mut stream, &Reply::Ready, agent::MAX_REPLY)
                .await
                .unwrap();
            let mut request = agent::receive::<Request>(&mut stream, agent::MAX_REQUEST)
                .await
                .unwrap();
            if expected == "go_back" {
                assert_eq!(request.tool, agent::PREPARE_NETWORK);
                let ready = Reply::Done {
                    text: agent::NETWORK_READY.into(),
                };
                agent::send(&mut stream, &ready, agent::MAX_REPLY)
                    .await
                    .unwrap();
                request = agent::receive(&mut stream, agent::MAX_REQUEST)
                    .await
                    .unwrap();
            }
            assert_eq!(request.tool, expected);
        }
    });
    let mut command = cli(
        &world.socket,
        &[
            "mcp",
            "fleet",
            &origin,
            "--allow-devices",
            "--allow-screenshots",
        ],
    );
    command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
    let (_child, mut client) = Agent::start(command, "tether-fleet");
    let id = "A".repeat(43);
    let session = json!({"sessionId":id});
    for (tool, args) in [
        ("screenshot", session.clone()),
        ("query_ui_tree", session.clone()),
        ("tap", json!({"sessionId":id,"x":12,"y":15})),
        ("run_flow", json!({"sessionId":id,"yaml":"steps: [back]"})),
        (
            "run_flow",
            json!({"sessionId":id,"yaml":"steps: [back]","buildId":2}),
        ),
        (
            "run_flow",
            json!({"sessionId":id,"yaml":"steps: [back, back]"}),
        ),
    ] {
        let connected = client.tool("connect_device", session.clone());
        assert!(connected.to_string().contains("connected"), "{connected}");
        let result = client.tool(tool, args);
        assert_eq!(result["result"]["isError"], true, "{result}");
        assert!(
            result.to_string().contains("connect_device again"),
            "{result}"
        );
        let after = client.tool("query_ui_tree", session.clone());
        assert!(after.to_string().contains("for this sessionId first"));
    }
    world.runtime.block_on(host).unwrap();
}

#[test]
fn the_rotate_tool_turns_the_held_device_and_says_how_it_lies() {
    use tether_hub_link::agent::{self, Reply, Request};
    let world = allow();
    let listener = world
        .runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let host = world.runtime.spawn(async move {
        let mut stream = accept_device(&listener).await;
        agent::send(&mut stream, &Reply::Ready, agent::MAX_REPLY)
            .await
            .unwrap();
        let request = agent::receive::<Request>(&mut stream, agent::MAX_REQUEST)
            .await
            .unwrap();
        assert_eq!(request.tool, "rotate");
        assert_eq!(request.arguments["orientation"], "landscape_left");
        let turned = Reply::Done {
            text: json!({"before":"portrait","orientation":"landscape_left"}).to_string(),
        };
        agent::send(&mut stream, &turned, agent::MAX_REPLY)
            .await
            .unwrap();
    });
    let mut command = cli(&world.socket, &["mcp", "fleet", &origin, "--allow-devices"]);
    command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
    let (_child, mut client) = Agent::start(command, "tether-fleet");
    let id = "A".repeat(43);
    let connected = client.tool("connect_device", json!({"sessionId":id}));
    assert!(connected.to_string().contains("connected"), "{connected}");
    let turned = client.tool(
        "rotate",
        json!({"sessionId":id,"orientation":"landscape_left"}),
    );
    assert_ne!(turned["result"]["isError"], true, "{turned}");
    assert!(turned.to_string().contains("landscape_left"), "{turned}");
    world.runtime.block_on(host).unwrap();
}

#[test]
fn a_device_can_be_connected_again_at_once_after_its_hold_ended_unused() {
    use tether_hub_link::agent::{self, Reply};
    let world = allow();
    let listener = world
        .runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let host = world.runtime.spawn(async move {
        let mut first = accept_device(&listener).await;
        agent::send(&mut first, &Reply::Ready, agent::MAX_REPLY)
            .await
            .unwrap();
        // What a hub does when nobody used the device for too long.
        drop(first);
        let mut second = accept_device(&listener).await;
        agent::send(&mut second, &Reply::Ready, agent::MAX_REPLY)
            .await
            .unwrap();
        let _ = stopped.await;
    });
    let mut command = cli(&world.socket, &["mcp", "fleet", &origin, "--allow-devices"]);
    command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
    let (_child, mut client) = Agent::start(command, "tether-fleet");
    let session = json!({"sessionId": "A".repeat(43)});
    let connected = client.tool("connect_device", session.clone());
    assert!(connected.to_string().contains("connected"), "{connected}");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut again = client.tool("connect_device", session.clone());
    while again["result"]["isError"] == true && Instant::now() < deadline {
        // The end may still be on its way.
        std::thread::sleep(Duration::from_millis(50));
        again = client.tool("connect_device", session.clone());
    }
    assert_ne!(again["result"]["isError"], true, "{again}");
    // A hold that goes on is not replaced.
    let refused = client.tool("connect_device", session);
    assert!(
        refused
            .to_string()
            .contains("Disconnect the current device first"),
        "{refused}"
    );
    stop.send(()).unwrap();
    world.runtime.block_on(host).unwrap();
}

#[test]
fn fleet_mcp_recordings_are_private_scoped_and_only_keep_complete_clips() {
    use tether_hub_link::agent::{self, Reply, Request};
    for scenario in ["complete", "broken", "disconnect", "cancel"] {
        let world = allow();
        let folder = world.folder().join("clips");
        std::fs::create_dir(&folder).unwrap();
        let listener = world
            .runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (reading, started) = std::sync::mpsc::channel();
        let host = world.runtime.spawn(async move {
            let mut stream = accept_device(&listener).await;
            agent::send(&mut stream, &Reply::Ready, agent::MAX_REPLY)
                .await
                .unwrap();
            let mut starts = 0;
            let mut sequence = 0;
            while let Ok(request) = agent::receive::<Request>(&mut stream, agent::MAX_REQUEST).await
            {
                let reply = match request.tool.as_str() {
                    agent::VIDEO_START => {
                        assert!(request.arguments.is_empty());
                        starts += 1;
                        Reply::Done {
                            text: if starts == 1 {
                                "video-no-keyframe"
                            } else {
                                "video-started"
                            }
                            .into(),
                        }
                    }
                    "tap" => Reply::Gesture {
                        point: [0.1, 0.5],
                        end: None,
                        pinch_radii: None,
                        verified: None,
                    },
                    agent::VIDEO_STOP => {
                        assert!(request.arguments.is_empty());
                        Reply::FlowVideo {
                            bytes: agent::VIDEO_CHUNK + 3,
                            limited: true,
                        }
                    }
                    agent::VIDEO_READ => {
                        assert_eq!(json!(request.arguments), json!({"seq":sequence}));
                        sequence += 1;
                        let data = if sequence == 1 {
                            let mut chunk = vec![0; agent::VIDEO_CHUNK as usize];
                            chunk[4..8].copy_from_slice(b"ftyp");
                            STANDARD.encode(chunk)
                        } else if scenario == "cancel" {
                            reading.send(()).unwrap();
                            assert!(
                                agent::receive::<Request>(&mut stream, agent::MAX_REQUEST)
                                    .await
                                    .is_err()
                            );
                            break;
                        } else if scenario == "broken" {
                            "!!!!".into()
                        } else {
                            STANDARD.encode(b"end")
                        };
                        Reply::VideoChunk { data }
                    }
                    "disconnect_device" => Reply::Released,
                    other => panic!("unexpected call: {other}"),
                };
                agent::send(&mut stream, &reply, agent::MAX_REPLY)
                    .await
                    .unwrap();
            }
            assert_eq!(starts, 2);
            assert_eq!(sequence, if scenario == "disconnect" { 0 } else { 2 });
        });
        let mut command = cli(
            &world.socket,
            &[
                "mcp",
                "fleet",
                &origin,
                "--allow-devices",
                "--allow-recordings",
            ],
        );
        command
            .env("TETHER_HUB_API_TOKEN", HUB_TOKEN)
            .env("TMPDIR", &folder);
        let (_child, mut agent) = Agent::start(command, "tether-fleet");
        let id = "A".repeat(43);
        let args = json!({"sessionId":id});
        let catalog = agent.ask("tools/list", json!({}));
        let tools = catalog["result"]["tools"].as_array().unwrap();
        assert!(!tools.iter().any(|tool| tool["name"] == "screenshot"));
        for name in ["start_recording", "stop_recording"] {
            assert!(
                tools
                    .iter()
                    .any(|tool| tool["name"] == name
                        && tool["annotations"]["destructiveHint"] == true)
            );
            assert_eq!(
                agent.tool(name, json!({"sessionId":id,"path":"outside.mp4"}))["error"]["code"],
                -32602
            );
            assert_eq!(agent.tool(name, args.clone())["result"]["isError"], true);
        }
        assert!(
            agent
                .tool("connect_device", json!({"sessionId":id,"capture":true}))
                .to_string()
                .contains("connected")
        );
        assert!(
            agent
                .tool("start_recording", args.clone())
                .to_string()
                .contains("flow capture")
        );
        agent.tool("connect_device", json!({"sessionId":id,"capture":false}));
        assert!(
            agent
                .tool("start_recording", args.clone())
                .to_string()
                .contains("No screen frame")
        );
        assert!(
            agent
                .tool("start_recording", args.clone())
                .to_string()
                .contains("maxBytes")
        );
        assert_eq!(
            agent.tool("start_recording", args.clone())["result"]["isError"],
            true
        );
        assert_eq!(
            agent.tool("connect_device", json!({"sessionId":id,"capture":true}))["result"]["isError"],
            true
        );
        assert_eq!(
            agent.tool("stop_recording", json!({"sessionId":"B".repeat(43)}))["result"]["isError"],
            true
        );
        assert!(
            agent
                .tool("tap", json!({"sessionId":id,"x":10,"y":20}))
                .to_string()
                .contains("Done.")
        );
        match scenario {
            "cancel" => {
                writeln!(agent.input,"{}",json!({"jsonrpc":"2.0","id":42,"method":"tools/call","params":{"name":"stop_recording","arguments":args}})).unwrap();
                started.recv_timeout(Duration::from_secs(10)).unwrap();
                writeln!(agent.input,"{}",json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":42}})).unwrap();
            }
            "broken" => assert_eq!(
                agent.tool("stop_recording", args.clone())["result"]["isError"],
                true
            ),
            "complete" => {
                let saved = agent.tool("stop_recording", args.clone());
                let clip: Value =
                    serde_json::from_str(saved["result"]["content"][0]["text"].as_str().unwrap())
                        .unwrap();
                assert_eq!(clip["limited"], true);
                assert_eq!(clip["bytes"], agent::VIDEO_CHUNK + 3);
                let file = Path::new(clip["path"].as_str().unwrap());
                assert_eq!(file.parent(), Some(folder.as_path()));
                assert_eq!(file.metadata().unwrap().permissions().mode() & 0o077, 0);
                assert!(std::fs::read(file).unwrap().ends_with(b"end"));
                assert_eq!(
                    agent.tool("stop_recording", args.clone())["result"]["isError"],
                    true
                );
            }
            _ => {}
        }
        if matches!(scenario, "complete" | "disconnect") {
            assert!(
                agent
                    .tool("disconnect_device", args)
                    .to_string()
                    .contains("released")
            );
        }
        world.runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), host)
                .await
                .unwrap()
                .unwrap()
        });
        assert_eq!(
            std::fs::read_dir(folder).unwrap().count(),
            usize::from(scenario == "complete")
        );
    }
}

#[test]
fn fleet_capture_verification_needs_opt_in_and_never_accepts_yaml_or_raw_steps() {
    let world = allow();
    let mut command = cli(
        &world.socket,
        &[
            "mcp",
            "fleet",
            "http://127.0.0.1:1",
            "--allow-devices",
            "--allow-clear-state",
        ],
    );
    command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
    let (_child, mut agent) = Agent::start(command, "tether-fleet");
    let catalog = agent.ask("tools/list", json!({}));
    assert!(
        catalog["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "capture_flow"
                && tool["annotations"]["destructiveHint"] == true)
    );
    let id = "A".repeat(43);
    for args in [
        json!({"sessionId":id,"yaml":"steps: [back]"}),
        json!({"sessionId":id,"path":"flow.yml"}),
        json!({"sessionId":id,"expect":[{"step":1,"candidate":1,"text":"extra"}]}),
        json!({"sessionId":id,"secrets":[{"step":1,"name":"KEY","value":"private"}]}),
        json!({"sessionId":id,"drop":vec![1;501]}),
        json!({"sessionId":id,"steps":["clear_state"]}),
    ] {
        assert_eq!(agent.tool("capture_flow", args)["error"]["code"], -32602);
    }
    for name in ["capture_flow", "list_captured_steps"] {
        let missing = agent.tool(name, json!({"sessionId":id}));
        assert_eq!(missing["result"]["isError"], true);
        assert!(missing.to_string().contains("No capture is open"));
    }
}

#[test]
fn live_grid_requires_launcher_consent_and_never_gives_the_model_screenshots() {
    let world = allow();
    for listed in [false, true] {
        let mut args = vec![
            "mcp",
            "fleet",
            "http://127.0.0.1:1",
            "--allow-devices",
            "--share-live",
        ];
        if listed {
            args.push("--live-grid");
        }
        let mut command = cli(&world.socket, &args);
        command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
        let (_child, mut agent) = Agent::start(command, "tether-fleet");
        let catalog = agent.ask("tools/list", json!({}));
        let tools = catalog["result"]["tools"].as_array().unwrap();
        let connect = tools
            .iter()
            .find(|tool| tool["name"] == "connect_device")
            .unwrap();
        assert_eq!(
            connect["description"]
                .as_str()
                .unwrap()
                .contains("Live Grid"),
            listed
        );
        assert!(!connect["inputSchema"].to_string().contains("liveGrid"));
        assert!(!tools.iter().any(|tool| tool["name"] == "screenshot"));
    }
}

#[test]
fn shared_sessions_do_not_grant_screenshots_to_the_model() {
    let world = allow();
    let mut command = cli(
        &world.socket,
        &[
            "mcp",
            "fleet",
            "http://127.0.0.1:1",
            "--allow-devices",
            "--share-live",
        ],
    );
    command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
    let (_child, mut agent) = Agent::start(command, "tether-fleet");
    let catalog = agent.ask("tools/list", json!({}));
    let tools = catalog["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| tool["name"] == "connect_device"
        && tool["description"].as_str().unwrap().contains("watchUrl")));
    for name in ["screenshot", "watch_frame", "watch_activity", "share_live"] {
        assert!(!tools.iter().any(|tool| tool["name"] == name));
        assert_eq!(
            agent.tool(name, json!({"sessionId":"A".repeat(43)}))["error"]["code"],
            -32602
        );
    }
}

#[test]
fn fleet_library_installs_only_accept_an_explicit_build_id() {
    let world = allow();
    let id = "A".repeat(43);
    let mut command = cli(
        &world.socket,
        &[
            "mcp",
            "fleet",
            "http://127.0.0.1:1",
            "--allow-devices",
            "--allow-installs",
        ],
    );
    command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
    let (_child, mut agent) = Agent::start(command, "tether-fleet");
    let tools = agent.ask("tools/list", json!({}));
    let spec = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "install_app")
        .unwrap();
    assert_eq!(
        spec["inputSchema"]["required"],
        json!(["sessionId", "buildId"])
    );
    assert_eq!(spec["annotations"]["destructiveHint"], true);
    let connect = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "connect_device")
        .unwrap();
    assert_eq!(
        connect["inputSchema"]["properties"]["preloadBuildId"]["minimum"],
        1
    );
    assert_eq!(
        agent.tool(
            "connect_device",
            json!({"sessionId":id,"revision":"R".repeat(43),"preloadBuildId":7})
        )["error"]["code"],
        -32602
    );
    for tool in ["install_app", "launch_app"] {
        for args in [
            json!({"sessionId":id,"buildId":0}),
            json!({"sessionId":id,"buildId":"12"}),
            json!({"sessionId":id,"buildId":12,"path":"/tmp/test.apk"}),
            json!({"sessionId":id,"url":"https://example.com"}),
        ] {
            assert_eq!(agent.tool(tool, args)["error"]["code"], -32602);
        }
        assert!(
            agent
                .tool(tool, json!({"sessionId":id,"buildId":1}))
                .to_string()
                .contains("connect_device")
        );
    }
}

// The initial token check runs concurrently with tool calls. Require exactly
// one inventory read, but keep the order of the tool calls independent of it.
fn tool_requests(mut paths: Vec<String>) -> Vec<String> {
    let startup = paths
        .iter()
        .position(|path| path == "/api/v1/devices")
        .unwrap();
    paths.remove(startup);
    paths
}

// Device kind, explicit pin, library install, older receipt without pins.
const HANDOVERS: &[(&str, bool, bool, bool)] = &[
    ("physical", false, false, false),
    ("simulator", false, false, false),
    ("emulator", true, false, false),
    ("physical", true, false, false),
    ("simulator", true, true, false),
    ("physical", true, true, false),
    ("unknown", true, false, false),
    ("simulator", true, false, true),
];

#[test]
fn a_booking_from_before_device_summaries_needs_inventory_confirmation() {
    for (physical, preload) in [(false, false), (true, false), (false, true)] {
        let world = allow();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let origin = format!("http://{address}");
        let hub = std::thread::spawn(move || reports(listener, false));
        let mut command = cli(
            &world.socket,
            &[
                "mcp",
                "fleet",
                &origin,
                "--allow-devices",
                "--allow-installs",
            ],
        );
        if physical {
            command.arg("--physical");
        }
        command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
        let (_child, mut agent) = Agent::start(command, "tether-fleet");
        let (id, session, revision) = (format!("1700000099-{RUN}"), "S".repeat(43), "R".repeat(43));
        let mut args = json!({"bookingId":id,"sessionId":session,"revision":revision});
        if preload {
            args["preloadBuildId"] = json!(7);
        }
        let result = agent.tool("connect_device", args);
        drop(agent);
        let _ = TcpStream::connect(address);
        let mut paths = hub.join().unwrap();
        let total = paths.len();
        paths.retain(|path| path != "/api/v1/devices");
        // One startup check. Only a plain attach may use the inventory for an older receipt.
        assert_eq!(total - paths.len(), if preload { 1 } else { 2 });
        let status = format!("/api/v1/bookings/{id}");
        if physical || preload {
            assert_eq!(
                result["result"]["structuredContent"]["code"], "hub_too_old",
                "{result}"
            );
            assert_eq!(paths, [status]);
        } else {
            let attach = format!("{status}/attach?sessionId={session}&revision={revision}");
            assert_eq!(paths, [status, attach]);
        }
    }
}

#[test]
fn an_adopted_booking_cannot_cross_from_virtual_devices_to_lab_phones_or_back() {
    for physical in [false, true] {
        let world = allow();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let origin = format!("http://{address}");
        let hub = std::thread::spawn(move || reports(listener, false));
        let mut command = cli(
            &world.socket,
            &[
                "mcp",
                "fleet",
                &origin,
                "--allow-devices",
                "--allow-installs",
            ],
        );
        if physical {
            command.arg("--physical");
        }
        command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
        let (_child, mut agent) = Agent::start(command, "tether-fleet");
        let (session, revision) = ("S".repeat(43), "R".repeat(43));
        let mut expected = Vec::new();
        for (i, &(kind, pin, preload, _)) in HANDOVERS.iter().enumerate() {
            let id = format!("17000000{i:02}-{RUN}");
            let mut args = json!({"bookingId":id});
            if pin {
                args["sessionId"] = json!(session);
                args["revision"] = json!(revision);
            }
            if preload {
                args["preloadBuildId"] = json!(7);
            }
            let result = agent.tool("connect_device", args);
            let problem = &result["result"]["structuredContent"];
            let path = format!("/api/v1/bookings/{id}");
            expected.push(path.clone());
            if kind == "unknown" {
                assert_eq!(problem["code"], "hub_too_old", "{result}");
            } else if physical != (kind == "physical") {
                assert_eq!(problem["code"], "wrong_target", "{result}");
                assert_eq!(problem["retryable"], false);
            } else {
                expected.push(format!(
                    "{path}/attach?sessionId={session}&revision={revision}"
                ));
            }
        }
        drop(agent);
        let _ = TcpStream::connect(address);
        assert_eq!(tool_requests(hub.join().unwrap()), expected);
    }
}

#[test]
fn explain_devices_only_reads_the_filtered_inventory() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let origin = format!("http://{address}");
    let hub = std::thread::spawn(move || reports(listener, false));
    let socket = tether_scratch::socket_path("fleet-explain");
    let mut command = cli(&socket, &["mcp", "fleet", &origin, "--allow-devices"]);
    command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
    let (_child, mut agent) = Agent::start(command, "tether-fleet");
    let result = agent.tool(
        "explain_devices",
        json!({"platform":"ios","require":"abi=arm64"}),
    );
    let report: Value =
        serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(report["status"], "busy");
    assert_eq!(report["advice"], "Wait for release.");
    assert_eq!(
        agent.tool("explain_devices", json!({"platform":"ios","boot":true}))["error"]["code"],
        -32602
    );
    assert_eq!(
        agent.tool("booking_stats", json!({"sessionId":"unrelated"}))["error"]["code"],
        -32602
    );
    let stats = agent.tool("booking_stats", json!({}));
    let report: Value =
        serde_json::from_str(stats["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(report["minimumSamples"], 5);
    assert_eq!(
        agent.tool("list_bookings", json!({"runId":"../x"}))["error"]["code"],
        -32602
    );
    let active = agent.tool("list_bookings", json!({}));
    let result: Value =
        serde_json::from_str(active["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["items"], json!([]));
    let id = format!("1700000000-{RUN}");
    for bad in [
        json!({"bookingId":"../x"}),
        json!({"bookingId":id,"waitSeconds":6}),
        json!({"bookingId":id,"leaseSeconds":1}),
        json!({"bookingId":id,"waitSeconds":null}),
    ] {
        assert_eq!(agent.tool("get_booking", bad)["error"]["code"], -32602);
    }
    let read = agent.tool("get_booking", json!({"bookingId":id,"waitSeconds":2}));
    let receipt: Value =
        serde_json::from_str(read["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(receipt, json!({"requestId":id,"status":"expired"}));
    drop(agent);
    let _ = TcpStream::connect(address);
    assert_eq!(
        tool_requests(hub.join().unwrap()),
        [
            "/api/v1/devices/explain?platform=ios&require=abi%3Darm64",
            "/api/v1/bookings/stats",
            "/api/v1/bookings/active",
            &format!("/api/v1/bookings/{id}?wait=2")
        ]
    );
    std::fs::remove_dir_all(socket.parent().unwrap()).unwrap();
}

#[test]
fn fleet_reader_scopes_tools_filters_links_and_screenshots() {
    for (screenshots, large, expected) in [(false, false, 0), (true, false, 4), (true, true, 2)] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let origin = format!("http://{address}");
        let hub = std::thread::spawn(move || reports(listener, large));
        let socket = tether_scratch::socket_path("fleet-reader");
        let mut command = cli(&socket, &["mcp", "fleet", &origin]);
        if screenshots {
            command.arg("--allow-screenshots");
        }
        command
            .env("TETHER_HUB_API_TOKEN", HUB_TOKEN)
            .env("TETHER_AUTH_TOKEN", "device-test-token");
        let (mut child, mut agent) = Agent::start(command, "tether-fleet");
        let listed = agent.ask("tools/list", json!({}));
        let tools = listed["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 4);
        assert!(
            tools
                .iter()
                .all(|tool| tool["annotations"]["readOnlyHint"] == true)
        );
        assert!(
            agent
                .tool("get_testing_guide", json!({}))
                .to_string()
                .contains("environment failure")
        );
        let migration = agent.tool("get_testing_guide", json!({"topic":"migration"}));
        assert!(migration.to_string().contains("flow import"));
        assert!(migration.to_string().contains("unsupported-assertion"));
        for (name, args) in [
            ("get_testing_guide", json!({"topic":"unknown"})),
            (
                "get_testing_guide",
                json!({"topic":"migration","command":"run"}),
            ),
            ("get_run", json!({"id":"../../admin"})),
            ("get_run", json!({"id":RUN,"url":"https://example.com"})),
            ("list_runs", json!({"limit":101})),
            ("list_runs", json!({"after":1,"before":2})),
            ("list_runs", json!({"status":"unknown"})),
            ("list_runs", json!({"failureKind":"unknown"})),
            ("list_runs", json!({"flowFailureKind":"failed"})),
            ("list_runs", json!({"hasSelectorPatch":1})),
            ("list_runs", json!({"context":" " })),
            ("list_runs", json!({"context":"x".repeat(501)})),
            ("list_builds", json!({"appId":-1})),
            ("delete_build", json!({"id":1})),
        ] {
            assert_eq!(agent.tool(name, args)["error"]["code"], -32602);
        }
        for (name, args) in [
            (
                "list_builds",
                json!({"page":2,"platform":"android","appId":3}),
            ),
            (
                "list_runs",
                json!({"buildId":5,"flow":"A & B","ci":false,"before":3,"status":"failed","failureKind":"product","flowFailureKind":"environment","hasSelectorPatch":false,"context":"fix/#1"}),
            ),
        ] {
            let data = agent.tool(name, args);
            assert_eq!(
                data["result"]["content"][0]["text"],
                r#"{"items":[{"id":1}]}"#
            );
        }
        let redirected = agent.tool("list_runs", json!({"status":"running"}));
        assert_eq!(redirected["result"]["isError"], true);
        assert!(redirected.to_string().contains("307"));
        let detail = agent.tool("get_run", json!({"id":RUN}));
        let content = detail["result"]["content"].as_array().unwrap();
        assert_eq!(content.len(), expected + 1);
        let report: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(report["url"], format!("{origin}/?run={RUN}#runs"));
        assert_eq!(report["flows"][0]["stepCount"], 1);
        assert!(report["flows"][0].get("steps").is_none());
        assert_eq!(report["flows"][1]["steps"][0]["name"], "tap");
        assert!(!report.to_string().contains("not sent"));
        for (index, image) in content.iter().skip(1).enumerate() {
            assert_eq!(report["flows"][index + 1]["imageIndex"], index);
            assert_eq!(image["mimeType"], "image/png");
            if !large {
                assert_eq!(image["data"], STANDARD.encode(TINY_PNG));
            }
        }
        assert!(report["flows"][expected + 1].get("imageIndex").is_none());
        drop(agent);
        let until = Instant::now() + Duration::from_secs(5);
        while child.0.try_wait().unwrap().is_none() {
            assert!(Instant::now() < until, "MCP did not stop after EOF");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(child.0.wait().unwrap().success());
        let _ = TcpStream::connect(address);
        let paths = hub.join().unwrap();
        assert_eq!(
            paths[0],
            "/api/v1/builds?limit=10&app_id=3&page=2&platform=android"
        );
        assert_eq!(
            paths[1],
            "/api/v1/runs?limit=10&before=3&build=5&ci=0&context=fix%2F%231&failureKind=product&flow=A+%26+B&flowFailureKind=environment&hasSelectorPatch=0&status=failed"
        );
        assert_eq!(paths[2], "/api/v1/runs?limit=10&status=running");
        assert_eq!(paths[3], format!("/api/v1/runs/{RUN}"));
        assert_eq!(paths.len(), if screenshots { 8 } else { 4 });
        for (offset, path) in paths[4..].iter().enumerate() {
            assert_eq!(
                *path,
                format!("/api/v1/runs/{RUN}/flows/{}/screenshot", offset + 1)
            );
        }
        std::fs::remove_dir_all(socket.parent().unwrap()).unwrap();
    }
}

#[test]
fn fleet_reader_requires_a_separate_token_and_fixed_origin() {
    let socket = tether_scratch::socket_path("fleet-invalid");
    let origin = "https://hub.example.com";
    let refused = run(
        &socket,
        &["mcp", "fleet", origin],
        &[("TETHER_AUTH_TOKEN", "device-test-token")],
    );
    assert_eq!(refused.code, 2);
    assert!(refused.stderr.contains("TETHER_HUB_API_TOKEN"));
    for args in [
        vec!["mcp", "fleet"],
        vec!["mcp", "status", "--allow-screenshots"],
        vec!["mcp", "fleet", origin, "--allow-flow-files"],
        vec!["mcp", "fleet", origin, "--allow-save-flows"],
        vec!["mcp", "fleet", origin, "--allow-recordings"],
        vec!["mcp", "fleet", origin, "--allow-installs"],
        vec!["mcp", "fleet", origin, "--allow-clear-state"],
        vec!["mcp", "fleet", origin, "--share-live"],
        vec!["mcp", "fleet", origin, "--live-grid"],
        vec!["mcp", "fleet", origin, "--allow-devices", "--live-grid"],
        vec!["mcp", "fleet", origin, "--share-verified-flows"],
        vec![
            "mcp",
            "fleet",
            origin,
            "--allow-devices",
            "--share-live",
            "--share-verified-flows",
        ],
        vec![
            "mcp",
            "fleet",
            origin,
            "--allow-devices",
            "--allow-clear-state",
            "--share-verified-flows",
        ],
        vec![
            "mcp",
            "replay",
            "--device",
            "FAKE-IPHONE",
            "--allow-devices",
        ],
        vec![
            "mcp",
            "fleet",
            origin,
            "--allow-devices",
            "--device",
            "FAKE-IPHONE",
        ],
        vec!["mcp", "fleet", "http://hub.example.com"],
        vec!["mcp", "fleet", "https://hub.example.com/runs"],
        vec!["mcp", "fleet", origin, "--auth-token", "device-test-token"],
    ] {
        let ran = run(&socket, &args, &[("TETHER_HUB_API_TOKEN", HUB_TOKEN)]);
        assert_eq!(ran.code, 2, "{args:?}");
        assert!(!ran.stderr.contains(HUB_TOKEN));
    }
    std::fs::remove_dir_all(socket.parent().unwrap()).unwrap();
}

#[test]
fn slow_fleet_calls_report_progress_only_on_request_and_stop_at_completion() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (resume, wait) = std::sync::mpsc::channel();
    let hub = std::thread::spawn(move || {
        for requested in [true, false] {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut lines = BufReader::new(&socket).lines();
            assert!(
                lines
                    .next()
                    .unwrap()
                    .unwrap()
                    .starts_with("GET /api/v1/runs?")
            );
            for line in lines {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            if requested {
                let _ = wait.recv_timeout(Duration::from_secs(5));
            } else {
                std::thread::sleep(Duration::from_millis(1300));
            }
            let body = r#"{"items":[]}"#;
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let socket = tether_scratch::socket_path("fleet-progress");
    let mut command = cli(&socket, &["mcp", "fleet", &origin]);
    command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
    let (_child, mut agent) = Agent::start(command, "tether-fleet");
    let first=agent.ask("tools/call",json!({
        "name":"list_runs","arguments":{"context":"private-fixture"},"_meta":{"progressToken":"this-call"}
    }));
    assert_eq!(first["method"], "notifications/progress", "{first}");
    assert_eq!(first["params"]["progressToken"], "this-call");
    assert!(first["params"]["progress"].as_f64().unwrap() > 0.0);
    assert!(first["params"].get("total").is_none());
    assert!(!first.to_string().contains("private-fixture"));
    resume.send(()).unwrap();
    let done: Value =
        serde_json::from_str(&agent.lines.recv_timeout(Duration::from_secs(5)).unwrap()).unwrap();
    assert_eq!(done["id"], 1);
    assert!(done["result"]["content"].is_array());
    let quiet = agent.tool("list_runs", json!({}));
    assert_eq!(quiet["id"], 1, "{quiet}");
    assert!(quiet["result"]["content"].is_array());
    hub.join().unwrap();
    std::fs::remove_dir_all(socket.parent().unwrap()).unwrap();
}

#[test]
fn a_capture_survives_a_lost_connection_for_the_same_agent_only() {
    use tether_hub_link::agent::{self, Reply, Request};
    let world = allow();
    let listener = world
        .runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let tree = json!({"screen":{"width":400,"height":800},"elements":[{
        "ref":"@e1","role":"Button","identifier":"book","enabled":true,
        "center":{"x":200,"y":122},"frame":{"x":0,"y":100,"width":400,"height":44}}]})
    .to_string();
    let host = world.runtime.spawn(async move {
        // The first connection answers one tap and is lost on the next; later ones last.
        let mut first = true;
        loop {
            let mut stream = accept_device(&listener).await;
            let tree = tree.clone();
            let lost = std::mem::take(&mut first);
            tokio::spawn(async move {
                agent::send(&mut stream, &Reply::Ready, agent::MAX_REPLY)
                    .await
                    .unwrap();
                let mut answered = 0;
                while let Ok(request) =
                    agent::receive::<Request>(&mut stream, agent::MAX_REQUEST).await
                {
                    // Dropping the stream here loses the connection with the action unanswered.
                    if lost && answered == 3 {
                        break;
                    }
                    answered += 1;
                    let text = if request.tool == "query_ui_tree" {
                        tree.clone()
                    } else {
                        "Done.".into()
                    };
                    agent::send(&mut stream, &Reply::Done { text }, agent::MAX_REPLY)
                        .await
                        .unwrap();
                }
            });
        }
    });
    let start = || {
        let mut command = cli(&world.socket, &["mcp", "fleet", &origin, "--allow-devices"]);
        command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
        Agent::start(command, "tether-fleet")
    };
    let (_child, mut client) = start();
    let id = "A".repeat(43);
    let tap = json!({"sessionId":id,"x":200,"y":122});
    let list = json!({"sessionId":id});

    client.tool("connect_device", json!({"sessionId":id,"capture":true}));
    let first = client.tool("tap", tap.clone());
    assert_ne!(first["result"]["isError"], true, "{first}");
    let lost = client.tool("tap", tap.clone());
    assert_eq!(lost["result"]["isError"], true, "{lost}");

    let again = client.tool("connect_device", list.clone());
    assert!(again.to_string().contains(r#"\"capture\":true"#), "{again}");
    let second = client.tool("tap", tap.clone());
    assert_ne!(second["result"]["isError"], true, "{second}");
    let steps = client.tool("list_captured_steps", list.clone()).to_string();
    assert_eq!(steps.matches("book").count(), 2, "{steps}");

    // Another agent that holds the device starts with nothing.
    let (_other_child, mut other) = start();
    let held = other.tool("connect_device", list.clone());
    assert!(held.to_string().contains(r#"\"capture\":false"#), "{held}");
    let none = other.tool("list_captured_steps", list.clone()).to_string();
    assert!(none.contains("No capture is open"), "{none}");
    host.abort();
}

#[test]
fn private_watch_refuses_a_team_link_and_never_retries_with_wider_sharing() {
    use tether_hub_link::agent::{self, Reply, Request};
    let world = allow();
    let listener = world
        .runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let host = world.runtime.spawn(async move {
        let mut stream = accept_device(&listener).await;
        agent::send(&mut stream, &Reply::Ready, agent::MAX_REPLY)
            .await
            .unwrap();
        let request = agent::receive::<Request>(&mut stream, agent::MAX_REQUEST)
            .await
            .unwrap();
        assert_eq!(request.tool, agent::SHARE);
        assert_eq!(json!(request.arguments), json!({"ownerOnly":true}));
        agent::send(
            &mut stream,
            &Reply::Watching {
                id: RUN.into(),
                origin: None,
            },
            agent::MAX_REPLY,
        )
        .await
        .unwrap();
        let next = tokio::time::timeout(
            Duration::from_secs(5),
            agent::receive::<Request>(&mut stream, agent::MAX_REQUEST),
        )
        .await
        .unwrap();
        assert!(next.is_err());
    });
    let mut command = cli(
        &world.socket,
        &[
            "mcp",
            "fleet",
            &origin,
            "--allow-devices",
            "--watch-private",
        ],
    );
    command.env("TETHER_HUB_API_TOKEN", HUB_TOKEN);
    let (_child, mut client) = Agent::start(command, "tether-fleet");
    let result = client.tool("connect_device", json!({"sessionId":"A".repeat(43)}));
    assert_eq!(result["result"]["isError"], true, "{result}");
    assert!(
        result.to_string().contains("Private Watch") && !result.to_string().contains("/watch#")
    );
    world.runtime.block_on(host).unwrap();
}
