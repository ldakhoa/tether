//! The `tether` binary end to end against a real `AgentServer` with fake devices on a scratch
//! socket. Nothing here touches the person's Tether: every run sets `TETHER_MCP_SOCKET`, and the
//! command that may launch the app launches a stub.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use async_trait::async_trait;
use serde_json::{Value, json};
use tether_core::device::DeviceRegistry;
use tether_core::host::{ApprovalDecision, FixedApprovals, NoObserver, RecordingService};
use tether_core::model::{HardwareButton, Recording};
use tether_core::server::AgentServer;
use tether_core::server::socket::scratch_socket_path;
use tether_core::statefile::{ServerState, ServerSwitch, write_state};
use tether_core::testing::{FakeBackend, FakeEvent, TINY_PNG};
use tether_core::tools::{HostPaths, ToolHost};

/// Pretends to record, and says where the movie went.
struct FakeRecorder;

#[async_trait]
impl RecordingService for FakeRecorder {
    async fn start_recording(
        &self,
        device_id: &str,
        path: Option<PathBuf>,
    ) -> Result<Recording, String> {
        Ok(Recording {
            device_id: device_id.into(),
            path: path
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| "default.mov".into()),
            started_at: SystemTime::now(),
        })
    }

    async fn stop_recording(&self, _device_id: &str) -> Result<PathBuf, String> {
        Ok(PathBuf::from("/recordings/take.mov"))
    }
}

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Ran {
    fn json(&self) -> Value {
        serde_json::from_str(&self.stdout)
            .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {}", self.stdout))
    }
}

/// A server with fake devices, and the scratch folder the commands run in.
struct World {
    runtime: tokio::runtime::Runtime,
    server: AgentServer,
    backend: Arc<FakeBackend>,
    socket: PathBuf,
}

impl World {
    fn start(decision: ApprovalDecision) -> Self {
        let socket = scratch_socket_path("cli");
        let backend = Arc::new(FakeBackend::new());
        let registry = DeviceRegistry::new(vec![backend.clone()]);
        let mut host = ToolHost::new(
            registry,
            Arc::new(FixedApprovals(decision)),
            Arc::new(NoObserver),
        );
        host.recording = Some(Arc::new(FakeRecorder));
        // Anything a tool writes without being told where goes into the scratch folder.
        host.paths = HostPaths::for_home(socket.parent().unwrap().to_path_buf());
        let server = AgentServer::new(host, socket.clone(), "0.1.0");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(server.start()).unwrap();
        Self {
            runtime,
            server,
            backend,
            socket,
        }
    }

    fn folder(&self) -> &Path {
        self.socket.parent().unwrap()
    }

    fn events(&self) -> Vec<FakeEvent> {
        self.backend.fake_session("FAKE-IPHONE").unwrap().events()
    }

    fn tether(&self, args: &[&str]) -> Ran {
        run(&self.socket, args, &[])
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.runtime.block_on(self.server.stop());
        let _ = std::fs::remove_dir_all(self.folder());
    }
}

fn run(socket: &Path, args: &[&str], extra: &[(&str, &str)]) -> Ran {
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_tether"));
    command
        .args(args)
        .current_dir(socket.parent().unwrap())
        .env("TETHER_MCP_SOCKET", socket)
        .env("TETHER_MCP_NO_LAUNCH", "1")
        .env("TETHER_MCP_OPEN_COMMAND", "/usr/bin/false")
        .stdin(Stdio::null());
    for (key, value) in extra {
        command.env(key, value);
    }
    let output = command.output().unwrap();
    Ran {
        code: output.status.code().expect("exited by a signal"),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn allow() -> World {
    World::start(ApprovalDecision::AllowOnce)
}

// MARK: Status

#[test]
fn status_with_the_server_on() {
    let world = allow();
    let ran = world.tether(&["status"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(
        ran.stdout.contains("its MCP server is on"),
        "{}",
        ran.stdout
    );
    assert!(
        ran.stdout.contains("Server: tether 0.1.0"),
        "{}",
        ran.stdout
    );
    assert!(
        ran.stdout.contains("Devices: 3 (1 booted)"),
        "{}",
        ran.stdout
    );

    let report = world.tether(&["status", "--json"]).json();
    assert_eq!(report["state"], "ready");
    assert_eq!(report["running"], true);
    assert_eq!(report["server_on"], true);
    assert_eq!(report["server"]["name"], "tether");
    assert_eq!(report["devices"], json!({"total": 3, "booted": 1}));
    assert!(report["tools"].as_u64().unwrap() > 20);
}

#[test]
fn status_with_the_server_off() {
    let socket = scratch_socket_path("cli");
    // This test process plays the app: alive, server off.
    write_state(&socket, &ServerState::current(ServerSwitch::Off)).unwrap();
    let ran = run(&socket, &["status"], &[]);
    assert_eq!(ran.code, 3);
    assert!(ran.stdout.contains("MCP server is off"), "{}", ran.stdout);
    let report = run(&socket, &["status", "--json"], &[]).json();
    assert_eq!(report["state"], "server_off");
    assert_eq!(report["running"], true);
    assert_eq!(report["server_on"], false);
    let _ = std::fs::remove_dir_all(socket.parent().unwrap());
}

#[test]
fn status_with_no_tether() {
    let socket = scratch_socket_path("cli");
    let ran = run(&socket, &["status"], &[]);
    assert_eq!(ran.code, 3);
    assert!(
        ran.stdout.contains("Tether is not running"),
        "{}",
        ran.stdout
    );
    let report = run(&socket, &["status", "--json"], &[]).json();
    assert_eq!(report["state"], "not_running");
    assert_eq!(report["running"], false);
    let _ = std::fs::remove_dir_all(socket.parent().unwrap());
}

#[test]
fn a_command_with_no_tether_says_so_and_exits_3() {
    let socket = scratch_socket_path("cli");
    let ran = run(&socket, &["devices"], &[]);
    assert_eq!(ran.code, 3);
    assert!(ran.stdout.is_empty());
    assert!(
        ran.stderr.contains("TETHER_MCP_NO_LAUNCH is set"),
        "{}",
        ran.stderr
    );

    let ran = run(
        &socket,
        &["devices", "--no-launch"],
        &[("TETHER_MCP_NO_LAUNCH", "")],
    );
    assert_eq!(ran.code, 3);
    assert!(
        ran.stderr.contains("starting it automatically is disabled"),
        "{}",
        ran.stderr
    );

    // With the server off, the message is the one the app's own helper gives.
    write_state(&socket, &ServerState::current(ServerSwitch::Off)).unwrap();
    let ran = run(&socket, &["devices"], &[("TETHER_MCP_NO_LAUNCH", "")]);
    assert_eq!(ran.code, 3);
    assert!(
        ran.stderr.contains("Tether's MCP server is off"),
        "{}",
        ran.stderr
    );
    let _ = std::fs::remove_dir_all(socket.parent().unwrap());
}

#[test]
fn starts_tether_when_it_is_not_running() {
    let socket = scratch_socket_path("cli");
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

    let socket_for_child = socket.clone();
    let stub_path = stub.to_str().unwrap().to_owned();
    let child = std::thread::spawn(move || {
        run(
            &socket_for_child,
            &["devices", "--booted"],
            &[
                ("TETHER_MCP_NO_LAUNCH", ""),
                ("TETHER_MCP_OPEN_COMMAND", &stub_path),
            ],
        )
    });
    // The stub "opens" the app; the app starts its server a moment later.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !marker.exists() {
        assert!(Instant::now() < deadline, "open was not run");
        std::thread::sleep(Duration::from_millis(20));
    }
    let registry = DeviceRegistry::new(vec![Arc::new(FakeBackend::new())]);
    let host = ToolHost::new(
        registry,
        Arc::new(FixedApprovals(ApprovalDecision::AllowOnce)),
        Arc::new(NoObserver),
    );
    let server = AgentServer::new(host, socket.clone(), "0.1.0");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(server.start()).unwrap();
    let ran = child.join().unwrap();
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(ran.stdout.contains("Fake iPhone"), "{}", ran.stdout);
    assert!(
        ran.stderr.contains("Tether is not running; starting it"),
        "{}",
        ran.stderr
    );
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap().trim(),
        "-g -j -b dev.tether.Tether --args --launched-by-agent"
    );
    runtime.block_on(server.stop());
    let _ = std::fs::remove_dir_all(socket.parent().unwrap());
}

// MARK: Tools and call

#[test]
fn lists_the_tools() {
    let world = allow();
    let ran = world.tether(&["tools"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let line = ran.stdout.lines().find(|l| l.starts_with("tap ")).unwrap();
    assert!(line.contains("Tap a point"), "{line}");
    assert!(ran.stdout.lines().any(|l| l.starts_with("list_devices")));
    // Every line is one tool: a name, then a sentence.
    assert!(ran.stdout.lines().all(|l| l.contains("  ")));

    let full = world.tether(&["tools", "--json"]).json();
    let tools = full["tools"].as_array().unwrap();
    let tap = tools.iter().find(|t| t["name"] == "tap").unwrap();
    assert_eq!(tap["inputSchema"]["properties"]["label"]["type"], "string");
}

#[test]
fn calls_a_tool_with_key_value_words() {
    let world = allow();
    let ran = world.tether(&["call", "tap", "label=Sign In"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(ran.stdout, "Tapped \"Sign In\" at (201, 295).\n");

    // Numbers are typed by the schema.
    let ran = world.tether(&["call", "tap", "x=100", "y=200.5"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(ran.stdout, "Tapped (100, 200.5).\n");
    let touches = world.backend.fake_session("FAKE-IPHONE").unwrap().touches();
    assert!(touches.iter().any(|(_, p)| p.x == 201.0 && p.y == 295.0));
    assert!(touches.iter().any(|(_, p)| p.x == 100.0 && p.y == 200.5));
}

#[test]
fn a_value_stays_text_when_the_tool_wants_text() {
    let world = allow();
    // label=123 is the text "123": the tool looks for it and fails (1), instead of rejecting a number (2).
    let ran = world.tether(&["call", "tap", "label=123"]);
    assert_eq!(ran.code, 1, "{}", ran.stderr);
    assert!(ran.stderr.contains("123"), "{}", ran.stderr);
    assert!(ran.stdout.is_empty());
}

#[test]
fn calls_a_tool_with_json_arguments() {
    let world = allow();
    let ran = world.tether(&["call", "tap", "--args", "{\"label\":\"Sign In\"}"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(ran.stdout, "Tapped \"Sign In\" at (201, 295).\n");

    // Words override the JSON, and a structured argument goes in as JSON.
    let ran = world.tether(&[
        "call",
        "swipe",
        "--args",
        "{\"from_x\":1,\"from_y\":1,\"to_x\":2,\"to_y\":2}",
        "to_x=150",
        "to_y=300",
    ]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let ran = world.tether(&[
        "call",
        "swipe",
        "path=[{\"x\":10,\"y\":10},{\"x\":20,\"y\":30}]",
    ]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let touches = world.backend.fake_session("FAKE-IPHONE").unwrap().touches();
    assert!(touches.iter().any(|(_, p)| p.x == 150.0 && p.y == 300.0));
    assert!(touches.iter().any(|(_, p)| p.x == 20.0 && p.y == 30.0));
}

#[test]
fn json_prints_the_result_as_received() {
    let world = allow();
    let result = world
        .tether(&["call", "tap", "label=Sign In", "--json"])
        .json();
    assert_eq!(
        result,
        json!({"content": [{"type": "text", "text": "Tapped \"Sign In\" at (201, 295)."}], "isError": false})
    );
    let devices = world.tether(&["devices", "--json"]).json();
    assert!(
        devices["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("FAKE-IPAD")
    );
    // A failure keeps its JSON on stdout, and its exit status.
    let ran = world.tether(&["tap", "Nonexistent", "--json"]);
    assert_eq!(ran.code, 1);
    assert_eq!(ran.json()["isError"], true);
}

// MARK: Exit codes

#[test]
fn bad_usage_exits_2() {
    let world = allow();
    for args in [
        vec!["fly"],
        vec![],
        vec!["tap"],
        vec!["tap", "a", "b"],
        vec!["tap", "--wat"],
        vec!["tap", "--x", "1"],
        vec!["call"],
        vec!["call", "tap", "label"],
        vec!["call", "tap", "--args", "[]"],
        vec!["call", "tap", "x=left"],
        vec!["devices", "--timeout", "soon"],
        vec!["record", "rewind"],
    ] {
        let ran = world.tether(&args);
        assert_eq!(ran.code, 2, "{args:?}: {}", ran.stderr);
        assert!(ran.stdout.is_empty(), "{args:?}");
        assert!(
            ran.stderr.starts_with("tether: "),
            "{args:?}: {}",
            ran.stderr
        );
    }
    // The server's own "invalid params" is a usage error too.
    let ran = world.tether(&["call", "scroll", "direction=sideways"]);
    assert_eq!(ran.code, 2, "{}", ran.stderr);
}

#[test]
fn a_tool_error_exits_1() {
    let world = allow();
    let ran = world.tether(&["tap", "Nonexistent"]);
    assert_eq!(ran.code, 1);
    assert!(ran.stdout.is_empty());
    assert!(!ran.stderr.is_empty());
    assert_eq!(world.tether(&["schemes", "no-such-project"]).code, 1);
}

#[test]
fn a_declined_approval_exits_4() {
    let world = World::start(ApprovalDecision::Deny);
    std::fs::create_dir(world.folder().join("Notes.app")).unwrap();
    let ran = world.tether(&["install", "Notes.app"]);
    assert_eq!(ran.code, 4, "{}", ran.stderr);
    assert!(ran.stdout.is_empty());
    assert!(
        ran.stderr.contains("Waiting for approval in Tether"),
        "{}",
        ran.stderr
    );
    assert!(
        ran.stderr.contains("The user declined to"),
        "{}",
        ran.stderr
    );
    assert!(
        !world
            .events()
            .iter()
            .any(|e| matches!(e, FakeEvent::Install(_)))
    );

    for args in [
        vec!["open-url", "https://example.com"],
        vec!["uninstall", "com.example.Notes"],
        vec!["app-data", "com.example.Notes"],
        vec!["call", "open_url", "url=https://example.com", "--json"],
    ] {
        assert_eq!(world.tether(&args).code, 4, "{args:?}");
    }
    // What needs no approval still works with approvals refused.
    assert_eq!(world.tether(&["tap", "Sign In"]).code, 0);
}

#[test]
fn a_tool_the_server_lacks_exits_5() {
    let world = allow();
    // The inspection tools are only offered when the app has LookinServer access.
    let ran = world.tether(&["call", "lookin_status"]);
    assert_eq!(ran.code, 5, "{}", ran.stderr);
    assert!(ran.stderr.contains("\"lookin_status\""), "{}", ran.stderr);
    assert!(ran.stderr.contains("tether tools"), "{}", ran.stderr);
    assert_eq!(world.tether(&["call", "no_such_tool"]).code, 5);
}

#[test]
fn gives_up_after_the_timeout() {
    let world = allow();
    world
        .backend
        .fake_session("FAKE-IPHONE")
        .unwrap()
        .set_touch_delay(Duration::from_secs(4));
    let started = Instant::now();
    let ran = world.tether(&["tap", "Sign In", "--timeout", "0.5"]);
    assert_eq!(ran.code, 1, "{}", ran.stderr);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert!(ran.stderr.contains("did not answer"), "{}", ran.stderr);
}

// MARK: One command from each group

#[test]
fn devices_boot_and_shutdown() {
    let world = allow();
    let ran = world.tether(&["devices"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(ran.stdout.contains("Fake iPad"));
    assert!(ran.stdout.contains("Fake Phone"));
    let booted = world.tether(&["devices", "--booted"]);
    assert!(booted.stdout.contains("Fake iPhone") && !booted.stdout.contains("Fake iPad"));

    let ran = world.tether(&["boot", "Fake iPad"]);
    assert_eq!(ran.stdout, "Booted Fake iPad.\n", "{}", ran.stderr);
    assert!(
        world
            .tether(&["devices", "--booted"])
            .stdout
            .contains("Fake iPad")
    );
    let ran = world.tether(&["shutdown", "FAKE-IPAD"]);
    assert_eq!(ran.stdout, "Shut down Fake iPad.\n", "{}", ran.stderr);
    assert!(
        !world
            .tether(&["devices", "--booted"])
            .stdout
            .contains("Fake iPad")
    );
    // The device can also come from --device.
    assert_eq!(world.tether(&["boot", "--device", "Fake iPad"]).code, 0);
}

#[test]
fn screenshot_writes_a_valid_png() {
    let world = allow();
    let target = world.folder().join("shot.png");
    let ran = world.tether(&["screenshot", "-o", target.to_str().unwrap()]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    // The path, and only the path, is the result; the tool's note goes to stderr.
    assert_eq!(ran.stdout, format!("{}\n", target.display()));
    assert!(ran.stderr.contains("Screen is"), "{}", ran.stderr);
    let bytes = std::fs::read(&target).unwrap();
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(bytes, TINY_PNG);
}

#[test]
fn screenshot_without_a_name_uses_a_dated_one_in_the_current_folder() {
    let world = allow();
    let ran = world.tether(&["screenshot"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let path = ran.stdout.trim();
    assert!(
        path.starts_with("./tether-screenshot-") && path.ends_with(".png"),
        "{path}"
    );
    assert_eq!(std::fs::read(world.folder().join(path)).unwrap(), TINY_PNG);

    // A folder gets the default name inside it; .jpg asks for a JPEG.
    std::fs::create_dir(world.folder().join("shots")).unwrap();
    let ran = world.tether(&["screenshot", "-o", "shots"]);
    assert!(
        ran.stdout.trim().starts_with("shots/tether-screenshot-"),
        "{}",
        ran.stdout
    );
    let ran = world.tether(&["screenshot", "-o", "photo.jpg"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(world.folder().join("photo.jpg").exists());
    let formats: Vec<String> = world
        .events()
        .iter()
        .filter_map(|e| match e {
            FakeEvent::Screenshot(request) => Some(format!("{:?}", request.format)),
            _ => None,
        })
        .collect();
    assert!(formats.last().unwrap().starts_with("Jpeg"), "{formats:?}");

    // --json prints the result as received and saves only when asked.
    let before = std::fs::read_dir(world.folder()).unwrap().count();
    let result = world.tether(&["screenshot", "--json"]).json();
    assert_eq!(result["content"][0]["type"], "image");
    assert_eq!(std::fs::read_dir(world.folder()).unwrap().count(), before);
}

#[test]
fn elements_record_and_device_choice() {
    let world = allow();
    let ran = world.tether(&["elements", "--interactive"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(ran.stdout.contains("Sign In"), "{}", ran.stdout);

    let ran = world.tether(&["record", "start", "--path", "/movies/clip.mov"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(ran.stdout.contains("/movies/clip.mov"), "{}", ran.stdout);
    let ran = world.tether(&["record", "stop"]);
    assert!(
        ran.stdout.contains("/recordings/take.mov"),
        "{}",
        ran.stdout
    );

    // --device reaches the tool: the iPad is not booted, so naming it fails, naming the iPad.
    let ran = world.tether(&["tap", "Sign In", "--device", "Fake iPad"]);
    assert_eq!(ran.code, 1);
    assert!(ran.stderr.contains("Fake iPad"), "{}", ran.stderr);
    assert_eq!(
        world.tether(&["tap", "Sign In", "-d", "FAKE-IPHONE"]).code,
        0
    );
}

#[test]
fn touch_and_key_commands_reach_their_tools() {
    let world = allow();
    let session = world.backend.fake_session("FAKE-IPHONE").unwrap();

    let ran = world.tether(&["tap", "Sign In"]);
    assert_eq!(
        ran.stdout, "Tapped \"Sign In\" at (201, 295).\n",
        "{}",
        ran.stderr
    );
    let ran = world.tether(&["tap", "--x", "10", "--y", "20"]);
    assert_eq!(ran.stdout, "Tapped (10, 20).\n", "{}", ran.stderr);
    let ran = world.tether(&["double-tap", "--id", "sign-in"]);
    assert!(
        ran.stdout.starts_with("Double-tapped"),
        "{}{}",
        ran.stdout,
        ran.stderr
    );
    let ran = world.tether(&["long-press", "Sign In", "--duration", "50"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(
        ran.stdout.starts_with("Long-pressed") || ran.stdout.contains("Sign In"),
        "{}",
        ran.stdout
    );

    session.clear_events();
    let ran = world.tether(&[
        "swipe",
        "--from",
        "200,600",
        "--to",
        "200,200",
        "--duration",
        "40",
    ]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let touches = session.touches();
    assert_eq!(
        (touches.first().unwrap().1.x, touches.first().unwrap().1.y),
        (200.0, 600.0)
    );
    assert_eq!(
        (touches.last().unwrap().1.x, touches.last().unwrap().1.y),
        (200.0, 200.0)
    );

    session.clear_events();
    assert_eq!(
        world.tether(&["scroll", "down", "--distance", "0.3"]).code,
        0
    );
    assert!(!session.touches().is_empty());
    session.clear_events();
    assert_eq!(world.tether(&["pinch", "out"]).code, 0);
    assert!(
        session
            .events()
            .iter()
            .any(|e| matches!(e, FakeEvent::ExtraTouch(_)))
    );
    assert_eq!(
        world
            .tether(&["drag", "--from", "1,1", "--to", "50,50", "--hold", "0"])
            .code,
        0
    );

    session.clear_events();
    let ran = world.tether(&["press", "home"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(
        session
            .events()
            .contains(&FakeEvent::Button(HardwareButton::Home))
    );
    assert_eq!(world.tether(&["press", "volume", "up"]).code, 0);
    assert!(
        session
            .events()
            .contains(&FakeEvent::Button(HardwareButton::VolumeUp))
    );
    assert_eq!(world.tether(&["system", "shake"]).code, 0);

    session.clear_events();
    assert_eq!(world.tether(&["key", "return"]).code, 0);
    assert!(
        session
            .events()
            .iter()
            .any(|e| matches!(e, FakeEvent::Key(..)))
    );
    session.clear_events();
    assert_eq!(world.tether(&["key", "command+a"]).code, 0);
    assert!(
        session
            .events()
            .iter()
            .filter(|e| matches!(e, FakeEvent::Key(..)))
            .count()
            >= 3
    );

    session.clear_events();
    assert_eq!(
        world.tether(&["type", "hello", "world", "--submit"]).code,
        0
    );
    assert!(
        session
            .events()
            .iter()
            .any(|e| matches!(e, FakeEvent::Key(..)))
    );

    let ran = world.tether(&["wait-for", "Sign In", "--within", "1"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let ran = world.tether(&["wait-for", "Nothing Like This", "--within", "0.3"]);
    assert_eq!(ran.code, 1);
    assert_eq!(
        world
            .tether(&["wait-for", "Nothing Like This", "--gone"])
            .code,
        0
    );

    let ran = world.tether(&[
        "fill",
        "Email=me@example.com",
        "#email-field=other@example.com",
    ]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
}

#[test]
fn app_commands_reach_their_tools() {
    let world = allow();
    let bundle = "com.example.Notes";

    let ran = world.tether(&["apps"]);
    assert!(
        ran.stdout.contains("Notes Demo") && !ran.stdout.contains("Safari"),
        "{}",
        ran.stdout
    );
    assert!(
        world
            .tether(&["apps", "--system"])
            .stdout
            .contains("Safari")
    );

    let ran = world.tether(&["launch", bundle, "--restart", "--", "-ResetData", "YES"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(world.tether(&["terminate", bundle]).code, 0);
    assert_eq!(world.tether(&["open-url", "https://example.com"]).code, 0);
    assert_eq!(world.tether(&["uninstall", bundle]).code, 0);
    let events = world.events();
    assert!(events.contains(&FakeEvent::Launch(bundle.into())));
    assert!(events.contains(&FakeEvent::Terminate(bundle.into())));
    assert!(events.contains(&FakeEvent::OpenUrl("https://example.com".into())));
    assert!(events.contains(&FakeEvent::Uninstall(bundle.into())));

    // A relative path is made absolute against the folder the command ran in.
    std::fs::create_dir(world.folder().join("Notes.app")).unwrap();
    let ran = world.tether(&["install", "Notes.app"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(
        ran.stderr.contains("Waiting for approval in Tether"),
        "{}",
        ran.stderr
    );
    let installed = world
        .events()
        .into_iter()
        .find_map(|e| match e {
            FakeEvent::Install(path) => Some(path),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        installed.canonicalize().unwrap(),
        world.folder().join("Notes.app").canonicalize().unwrap()
    );

    assert!(world.tether(&["foreground"]).code == 0);
    let ran = world.tether(&["crashes", "--kind", "crash"]);
    assert!(
        ran.stdout.contains("NotesDemo-2026-12-03-101500.ips"),
        "{}",
        ran.stdout
    );
    assert!(!ran.stdout.contains("Jetsam"), "{}", ran.stdout);
    let ran = world.tether(&["crash", "NotesDemo-2026-12-03-101500.ips"]);
    assert!(
        ran.stdout.contains("EXC_BREAKPOINT"),
        "{}{}",
        ran.stdout,
        ran.stderr
    );
    let ran = world.tether(&[
        "logs",
        "--process",
        "NotesDemo",
        "--level",
        "error",
        "--limit",
        "5",
    ]);
    assert!(
        ran.stdout.contains("Sync failed") && !ran.stdout.contains("Sync started"),
        "{}",
        ran.stdout
    );

    let destination = world.folder().join("dump");
    let ran = world.tether(&["app-data", bundle, "--to", destination.to_str().unwrap()]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(
        world
            .events()
            .contains(&FakeEvent::DownloadAppData(bundle.into()))
    );
}

#[test]
fn build_commands_name_their_tools() {
    let world = allow();
    // A project that does not exist: the tool fails before it runs xcodebuild.
    let ran = world.tether(&["schemes", "no-such-project"]);
    assert_eq!(ran.code, 1);
    assert!(ran.stderr.contains("no-such-project"), "{}", ran.stderr);
    let ran = world.tether(&["build-run", "no-such-project", "--scheme", "App"]);
    assert_eq!(ran.code, 1, "{}", ran.stderr);
    assert!(
        ran.stderr.contains("Waiting for approval in Tether"),
        "{}",
        ran.stderr
    );
    let denying = World::start(ApprovalDecision::Deny);
    assert_eq!(denying.tether(&["build-run", "no-such-project"]).code, 4);
}

// MARK: Help and the protocol trace

#[test]
fn help_lists_the_commands_in_groups_and_the_exit_codes() {
    let world = allow();
    let ran = world.tether(&["--help"]);
    assert_eq!(ran.code, 0);
    for heading in [
        "Control:",
        "Devices:",
        "Screen:",
        "Touch and keys:",
        "Apps:",
        "Build:",
        "Exit codes:",
    ] {
        assert!(ran.stdout.contains(heading), "{heading}");
    }
    for command in tether_cli::commands::COMMANDS {
        assert!(
            ran.stdout
                .lines()
                .any(|l| l.trim_start().starts_with(command.name)),
            "{}",
            command.name
        );
    }
    for code in [
        "0  success",
        "1  the tool reported",
        "2  bad usage",
        "3  Tether is not running",
        "4  you declined",
        "5  the running Tether",
    ] {
        assert!(ran.stdout.contains(code), "{code}");
    }
    assert_eq!(world.tether(&["help"]).stdout, ran.stdout);
    assert!(world.tether(&["--version"]).stdout.starts_with("tether 0."));
}

#[test]
fn every_command_has_help_with_an_example() {
    // No server needed: help never connects.
    let socket = scratch_socket_path("cli");
    for command in tether_cli::commands::COMMANDS {
        let ran = run(&socket, &[command.name, "--help"], &[]);
        assert_eq!(ran.code, 0, "{}", command.name);
        assert!(ran.stdout.contains("Example:"), "{}", command.name);
        assert!(
            ran.stdout.contains(&format!("tether {}", command.name)),
            "{}",
            command.name
        );
        let ran = run(&socket, &["help", command.name], &[]);
        assert_eq!(ran.code, 0);
    }
    let _ = std::fs::remove_dir_all(socket.parent().unwrap());
}

#[test]
fn verbose_shows_the_protocol_on_stderr() {
    let world = allow();
    let ran = world.tether(&["tap", "Sign In", "--verbose"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(ran.stdout, "Tapped \"Sign In\" at (201, 295).\n");
    assert!(
        ran.stderr.contains("→ {") && ran.stderr.contains("\"method\":\"initialize\""),
        "{}",
        ran.stderr
    );
    assert!(
        ran.stderr.contains("\"method\":\"tools/call\""),
        "{}",
        ran.stderr
    );
    assert!(ran.stderr.contains("← "), "{}", ran.stderr);
}
