//! The helper binary end to end: a live server, a server that is off, no server, and a
//! launch through a stub `open`.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tether_core::device::DeviceRegistry;
use tether_core::host::{ApprovalDecision, FixedApprovals, NoObserver};
use tether_core::server::AgentServer;
use tether_core::statefile::{ServerState, ServerSwitch, write_state};
use tether_core::testing::FakeBackend;
use tether_core::tools::ToolHost;

fn helper(socket: &Path, extra: &[(&str, &str)]) -> Child {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tether-mcp"));
    command
        .env("TETHER_MCP_SOCKET", socket)
        .env_remove("TETHER_MCP_NO_LAUNCH")
        .env("TETHER_MCP_OPEN_COMMAND", "/usr/bin/false")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in extra {
        command.env(key, value);
    }
    command.spawn().unwrap()
}

fn exchange(child: &mut Child, requests: &[Value]) -> Vec<Value> {
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut replies = Vec::new();
    for request in requests {
        writeln!(stdin, "{request}").unwrap();
        stdin.flush().unwrap();
        if request.get("id").is_none() {
            continue;
        }
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        replies.push(serde_json::from_str(&line).unwrap());
    }
    drop(stdin);
    replies
}

fn initialize() -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "helper-test", "version": "1"}}})
}

fn cleanup(socket: &Path) {
    let _ = std::fs::remove_dir_all(socket.parent().unwrap());
}

fn server(socket: PathBuf) -> AgentServer {
    AgentServer::new(tool_host(), socket, "0.1.0")
}

fn tool_host() -> ToolHost {
    let registry = DeviceRegistry::new(vec![Arc::new(FakeBackend::new())]);
    ToolHost::new(
        registry,
        Arc::new(FixedApprovals(ApprovalDecision::Deny)),
        Arc::new(NoObserver),
    )
}

#[test]
fn relays_to_a_live_server() {
    let socket = tether_scratch::socket_path("helper");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = server(socket.clone());
    runtime.block_on(server.start()).unwrap();
    let mut child = helper(&socket, &[]);
    let replies = exchange(
        &mut child,
        &[
            initialize(),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "tap", "arguments": {"label": "Sign In"}}}),
        ],
    );
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "tether");
    assert_eq!(
        replies[1]["result"]["content"][0]["text"],
        "Tapped \"Sign In\" at (201, 295)."
    );
    assert!(child.wait().unwrap().success());
    runtime.block_on(server.stop());
    cleanup(&socket);
}

#[test]
fn says_the_server_is_off_within_a_second() {
    let socket = tether_scratch::socket_path("helper");
    // This test process plays the app: alive, server off.
    write_state(&socket, &ServerState::current(ServerSwitch::Off)).unwrap();
    let started = Instant::now();
    let mut child = helper(&socket, &[]);
    let replies = exchange(&mut child, &[initialize()]);
    assert!(
        started.elapsed() < Duration::from_millis(1800),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        replies[0],
        json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32000, "message": "Tether's MCP server is off. Turn it on in Tether → Settings → MCP, then reconnect."}})
    );
    let mut stderr = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut stderr).unwrap();
    assert!(stderr.starts_with("tether-mcp: Tether's MCP server is off."));
    assert!(child.wait().unwrap().success());
    cleanup(&socket);
}

#[test]
fn does_not_launch_when_told_not_to() {
    let socket = tether_scratch::socket_path("helper");
    let mut child = helper(&socket, &[("TETHER_MCP_NO_LAUNCH", "1")]);
    let replies = exchange(&mut child, &[initialize()]);
    assert!(
        replies[0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("TETHER_MCP_NO_LAUNCH is set")
    );
    child.wait().unwrap();
}

#[test]
fn launches_through_open_and_waits_for_the_server() {
    let socket = tether_scratch::socket_path("helper");
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let marker = socket.parent().unwrap().join("open-args");
    let stub = socket.parent().unwrap().join("open");
    std::fs::write(
        &stub,
        format!("#!/bin/sh\necho \"$@\" > '{}'\n", marker.display()),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut child = helper(
        &socket,
        &[("TETHER_MCP_OPEN_COMMAND", stub.to_str().unwrap())],
    );
    // The stub "opens" the app; the app starts its server a moment later.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !marker.exists() {
        assert!(Instant::now() < deadline, "open was not run");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap().trim(),
        "-g -j -b dev.tether.Tether --args --launched-by-agent"
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = server(socket.clone());
    runtime.block_on(server.start()).unwrap();
    let replies = exchange(&mut child, &[initialize()]);
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "tether");
    child.wait().unwrap();
    runtime.block_on(server.stop());
    cleanup(&socket);
}

#[test]
fn a_failed_launch_is_reported() {
    let socket = tether_scratch::socket_path("helper");
    let mut child = helper(&socket, &[]);
    let replies = exchange(
        &mut child,
        &[
            initialize(),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        ],
    );
    let message = replies[1]["error"]["message"].as_str().unwrap();
    assert!(
        message.starts_with("Tether is not running and could not be started (open exited with"),
        "{message}"
    );
    child.wait().unwrap();
}

/// Agents that connect while the host still lists its devices wait for it, past the time given
/// to a server that is off.
#[test]
fn agents_wait_for_a_host_that_is_getting_ready() {
    let socket = tether_scratch::socket_path("helper");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = AgentServer::starting(tool_host(), socket.clone(), "0.1.0");
    let agents = [(); 2].map(|()| {
        let mut child = helper(&socket, &[]);
        std::thread::spawn(move || {
            let replies = exchange(&mut child, &[initialize()]);
            child.wait().unwrap();
            replies
        })
    });
    // real-time: longer than the second given to a server that is off
    std::thread::sleep(Duration::from_millis(1800));
    runtime.block_on(server.start()).unwrap();
    for agent in agents {
        let replies = agent.join().unwrap();
        assert_eq!(replies[0]["result"]["serverInfo"]["name"], "tether");
    }
    runtime.block_on(server.stop());
    cleanup(&socket);
}

/// The client's `initialize` was answered with an error. Once the server is on, its next request
/// works, whether that is a tool call or another `initialize`.
#[test]
fn a_refused_agent_works_once_the_server_is_on() {
    let tap = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "tap", "arguments": {"label": "Sign In"}}});
    for next in [vec![tap.clone()], vec![initialize(), tap]] {
        let socket = tether_scratch::socket_path("helper");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = server(socket.clone());
        let mut child = helper(&socket, &[]);
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut ask = |request: &Value| -> Value {
            writeln!(stdin, "{request}").unwrap();
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            serde_json::from_str(&line).unwrap()
        };
        let refused = ask(&initialize());
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .starts_with("Tether's MCP server is off."),
            "{refused}"
        );
        runtime.block_on(server.start()).unwrap();
        // real-time: requests sent all at once share one look, for 50 ms
        std::thread::sleep(Duration::from_millis(100));
        let mut last = Value::Null;
        for request in &next {
            last = ask(request);
            assert_eq!(last["id"], request["id"]);
        }
        assert_eq!(
            last["result"]["content"][0]["text"],
            "Tapped \"Sign In\" at (201, 295)."
        );
        drop(stdin);
        assert!(child.wait().unwrap().success());
        runtime.block_on(server.stop());
        cleanup(&socket);
    }
}
