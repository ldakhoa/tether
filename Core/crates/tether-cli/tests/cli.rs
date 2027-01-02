//! The `tether` binary end to end against a real `AgentServer` with fake devices on a scratch
//! socket. Nothing here touches the person's Tether: every run sets `TETHER_MCP_SOCKET`, and the
//! command that may launch the app launches a stub.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use async_trait::async_trait;
use serde_json::{Value, json};
use tether_cli::http_bridge::Bridge;
use tether_core::device::{DeviceRegistry, RunningDevice};
use tether_core::host::{ApprovalDecision, FixedApprovals, NoObserver, RecordingService};
use tether_core::model::{HardwareButton, Recording, Rect, UiElement};
use tether_core::server::AgentServer;
use tether_core::statefile::{ServerState, ServerSwitch, write_local_use_off, write_state};
use tether_core::testing::{FakeBackend, FakeEvent, TINY_PNG};
use tether_core::tools::{HostPaths, ToolHost};

#[path = "flow/fleet_mcp.rs"]
mod fleet_mcp;
#[path = "flow/fleet_tools.rs"]
mod fleet_tools;
#[path = "flow/fleet.rs"]
mod flow_fleet;
#[path = "flow/import.rs"]
mod flow_import;
#[path = "flow/record.rs"]
mod flow_record;

#[path = "cli/script.rs"]
mod script;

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

struct FakeBuffer;

#[async_trait]
impl tether_core::tools::buffer::RollingBufferHost for FakeBuffer {
    async fn buffer(
        &self,
        device_id: &str,
        call: &tether_core::tools::buffer::BufferCall,
    ) -> Result<tether_core::tools::buffer::BufferResult, String> {
        Ok(tether_core::tools::buffer::BufferResult {
            json:
                json!({"device": device_id, "tool": call.tool.name(), "arguments": call.arguments})
                    .to_string(),
            jpeg: None,
        })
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
        Self::start_with(decision, |_| {})
    }

    /// `adjust` may change the host before the server starts, for example to offer more tools.
    fn start_with(decision: ApprovalDecision, adjust: impl FnOnce(&mut ToolHost)) -> Self {
        let socket = tether_scratch::socket_path("cli");
        let backend = Arc::new(FakeBackend::new());
        let registry = DeviceRegistry::new(vec![backend.clone()]);
        let mut host = ToolHost::new(
            registry,
            Arc::new(FixedApprovals(decision)),
            Arc::new(NoObserver),
        );
        host.recording = Some(Arc::new(FakeRecorder));
        host.rolling_buffer = Some(Arc::new(FakeBuffer));
        // Anything a tool writes without being told where goes into the scratch folder.
        host.paths = HostPaths::for_home(socket.parent().unwrap().to_path_buf());
        host.reviews = Arc::new(tether_core::review::ReviewStore::new(
            socket.parent().unwrap().join("reviews"),
        ));
        adjust(&mut host);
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

    fn bridge(&self) -> SocketAddr {
        let bridge = self
            .runtime
            .block_on(Bridge::bind(self.socket.clone(), 0, TOKEN))
            .unwrap();
        let addr = bridge.local_addr().unwrap();
        self.runtime.spawn(bridge.serve());
        addr
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.runtime.block_on(self.server.stop());
        let _ = std::fs::remove_dir_all(self.folder());
    }
}

fn cli(socket: &Path, args: &[&str]) -> Command {
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_tether"));
    command
        .args(args)
        .current_dir(socket.parent().unwrap())
        .env("TETHER_MCP_SOCKET", socket)
        .env("TETHER_MCP_NO_LAUNCH", "1")
        .env("TETHER_MCP_OPEN_COMMAND", "/usr/bin/false")
        .stdin(Stdio::null())
        .env("XDG_CONFIG_HOME", socket.parent().unwrap().join("config"))
        .env_remove("TETHER_URL")
        .env_remove("TETHER_HUB_API_TOKEN")
        .env_remove("TETHER_HUB_RUN_TOKEN")
        .env_remove("TETHER_AUTH_TOKEN")
        // The tests name the agent themselves, whatever runs them.
        .env_remove("TETHER_AGENT")
        .env_remove("CLAUDECODE")
        // A CI job that runs these tests must not put its own run on their bookings.
        .env_remove("TETHER_FLEET_AGENT")
        .env_remove("TETHER_FLEET_BASELINE")
        .env_remove("TETHER_FLEET_RUN")
        .env_remove("GITHUB_ACTIONS");
    command
}

fn run(socket: &Path, args: &[&str], extra: &[(&str, &str)]) -> Ran {
    let mut command = cli(socket, args);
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

#[test]
fn flow_clear_needs_an_exact_device_before_any_file_and_is_never_retried() {
    let world = allow();
    let app = "com.example.Notes";
    std::fs::write(
        world.folder().join("start.yml"),
        "steps: [{launch: com.example.Notes}]",
    )
    .unwrap();
    std::fs::write(
        world.folder().join("fresh.yml"),
        "app_id: com.example.Notes\nsteps: [clear_state, launch]",
    )
    .unwrap();
    for selection in [
        vec![],
        vec!["--device", "Fake iPhone"],
        vec!["--device", "fake-iphone"],
        vec!["--device", "FAKE-IPAD"],
        vec!["--device", "FAKE-IPHONE", "--device", "FAKE-IPAD"],
        vec!["--device", "FAKE-IPHONE", "--device", "Fake iPhone"],
    ] {
        let mut args = vec!["flow", "run", "start.yml", "fresh.yml"];
        args.extend(selection);
        assert_eq!(world.tether(&args).code, 2);
        assert!(world.events().is_empty());
    }
    let args = [
        "flow",
        "run",
        "fresh.yml",
        "--device",
        "FAKE-IPHONE",
        "--json",
    ];
    let result = world.tether(&args);
    assert_eq!(result.code, 0, "{}", result.stdout);
    assert_eq!(
        world.events(),
        [
            FakeEvent::ClearAppData(app.into()),
            FakeEvent::Launch(app.into())
        ]
    );
    let refused = World::start(ApprovalDecision::Deny);
    std::fs::copy(
        world.folder().join("fresh.yml"),
        refused.folder().join("fresh.yml"),
    )
    .unwrap();
    let result = refused.tether(&args);
    assert_eq!(result.code, 2);
    assert_eq!(
        result.json()["flows"][0]["steps"].as_array().unwrap().len(),
        1
    );
    assert_eq!(result.json()["flows"][0]["problem"]["kind"], "environment");
    assert!(refused.events().is_empty());
}

/// The sample devices with the iPad booted beside the iPhone.
fn two_booted() -> World {
    let world = allow();
    let mut devices = tether_core::testing::sample_devices("fake");
    devices[1].state = tether_core::model::DeviceState::Booted;
    world.backend.set_devices(devices);
    world
}

#[test]
fn each_device_runs_every_file_on_every_device() {
    let world = two_booted();
    for (name, app) in [
        ("notes.yml", "com.example.Notes"),
        ("settings.yml", "com.apple.Preferences"),
    ] {
        std::fs::write(
            world.folder().join(name),
            format!("steps: [{{launch: {app}}}]"),
        )
        .unwrap();
    }
    let both = [
        "flow",
        "run",
        "notes.yml",
        "settings.yml",
        "--device",
        "FAKE-IPHONE",
        "--device",
        "FAKE-IPAD",
        "--each-device",
        "--json",
    ];
    let result = world.tether(&both);
    assert_eq!(result.code, 0, "{} {}", result.stdout, result.stderr);
    let report = result.json();
    let ran: Vec<_> = report["flows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|flow| {
            assert_eq!(flow["status"], "passed");
            (
                flow["file"].as_str().unwrap(),
                flow["device"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        ran,
        [
            ("notes.yml", "Fake iPhone"),
            ("notes.yml", "Fake iPad"),
            ("settings.yml", "Fake iPhone"),
            ("settings.yml", "Fake iPad"),
        ]
    );
    for device in ["FAKE-IPHONE", "FAKE-IPAD"] {
        assert_eq!(
            world.backend.fake_session(device).unwrap().events(),
            [
                FakeEvent::Launch("com.example.Notes".into()),
                FakeEvent::Launch("com.apple.Preferences".into())
            ]
        );
    }
    let one = world.tether(&[
        "flow",
        "run",
        "notes.yml",
        "--device",
        "FAKE-IPHONE",
        "--each-device",
    ]);
    assert_eq!(one.code, 2);
    assert!(
        one.stderr.contains("two or more --device"),
        "{}",
        one.stderr
    );
}

#[test]
fn steps_with_several_devices_run_on_all_of_them() {
    let world = two_booted();
    let ran = world.tether(&[
        "steps",
        "--text",
        "launch \"com.example.Notes\"",
        "--device",
        "FAKE-IPHONE",
        "--device",
        "FAKE-IPAD",
    ]);
    assert_eq!(ran.code, 0, "{} {}", ran.stdout, ran.stderr);
    assert!(ran.stdout.contains("== Fake iPhone") && ran.stdout.contains("== Fake iPad"));
    for device in ["FAKE-IPHONE", "FAKE-IPAD"] {
        assert_eq!(
            world.backend.fake_session(device).unwrap().events(),
            [FakeEvent::Launch("com.example.Notes".into())]
        );
    }
}

#[test]
fn a_filtered_clear_never_runs_or_forces_an_unrelated_flow_to_clear() {
    let world = allow();
    std::fs::write(
        world.folder().join("start.yml"),
        "steps: [{launch: com.example.Notes}]",
    )
    .unwrap();
    std::fs::write(
        world.folder().join("clear.yml"),
        "tags: [fresh]\napp_id: com.example.Notes\nsteps: [clear_state]",
    )
    .unwrap();
    let result = world.tether(&[
        "flow",
        "run",
        "clear.yml",
        "start.yml",
        "--device",
        "Fake iPhone",
        "--exclude-tags",
        "fresh",
        "--json",
    ]);
    assert_eq!(result.code, 0, "{}", result.stdout);
    assert_eq!(result.json()["flows"][0]["status"], "skipped");
    assert_eq!(
        world.events(),
        [FakeEvent::Launch("com.example.Notes".into())]
    );
}

#[test]
fn flow_check_is_offline_and_run_preflights_every_file() {
    let socket = tether_scratch::socket_path("flow");
    let folder = socket.parent().unwrap();
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join("one.yml"), "steps: [{tap: Save}]").unwrap();
    std::fs::write(
        folder.join("two.yml"),
        "steps: [{type: {secret: EXAMPLE_INPUT}}]",
    )
    .unwrap();
    let checked = run(
        &socket,
        &["flow", "check", "one.yml", "two.yml", "--json"],
        &[],
    );
    assert_eq!(checked.code, 0, "{}", checked.stderr);
    assert_eq!(checked.json()["flows"][1]["status"], "checked");
    let refused = run(
        &socket,
        &["flow", "run", "one.yml", "two.yml"],
        &[("EXAMPLE_INPUT", "not-permitted")],
    );
    assert_eq!(refused.code, 2);
    assert!(refused.stderr.contains("--secret EXAMPLE_INPUT"));
    let missing = run(
        &socket,
        &[
            "flow",
            "run",
            "one.yml",
            "two.yml",
            "--secret",
            "EXAMPLE_INPUT",
            "--junit",
            "missing.xml",
        ],
        &[("EXAMPLE_INPUT", "")],
    );
    assert_eq!(missing.code, 2);
    assert!(missing.stderr.contains("missing or empty"));
    let report = std::fs::read_to_string(folder.join("missing.xml")).unwrap();
    assert!(report.contains("errors=\"1\" skipped=\"1\""));
    assert!(report.contains("<error type=\"environment\""));
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn flow_replays_refs_waits_and_checks_the_effect_of_a_tap() {
    let world = allow();
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    let page = |label: &str| {
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("Button", Rect::new(20.0, 100.0, 150.0, 30.0))
                .label(label)
                .identifier("action"),
        ])
    };
    phone.set_ui_tree(page("Open"));
    phone.set_tree_after_tap(page("Close"));
    std::fs::write(
        world.folder().join("action.yaml"),
        r#"
name: Open & close
variables: {button: Cancel}
steps:
  - wait_for: {identifier: action}
  - tap: {role: button, label: "${button}"}
    expect: {visible: Close}
  - absent: Open
  - scroll: {direction: down, until: Close}
  - visible: {id: action}
"#,
    )
    .unwrap();
    let ran = world.tether(&[
        "flow",
        "run",
        "action.yaml",
        "--device",
        "FAKE-IPHONE",
        "--var",
        "button=Open",
        "--within",
        "0.1",
        "--json",
    ]);
    assert_eq!(ran.code, 0, "{} {}", ran.stdout, ran.stderr);
    let result = &ran.json()["flows"][0];
    assert_eq!(result["status"], "passed");
    assert_eq!(result["steps"].as_array().unwrap().len(), 5);
    assert_eq!(result["steps"][1]["reach"], "unchecked");
    assert_eq!(result["steps"][1]["effect"], "confirmed");
    assert!(result["steps"][3].get("reach").is_none());
    assert_eq!(phone.touches().len(), 2);
    assert_eq!(phone.touches()[0].1.x, 95.0);
}

#[test]
fn flow_refreshes_a_stale_ref_before_touch_and_rechecks_the_effect() {
    for already_done in [false, true] {
        let world = allow();
        let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
        let page = |top, ready| {
            let mut rows = vec![
                UiElement::new("Button", Rect::new(20.0, top, 150.0, 30.0))
                    .label("Open")
                    .identifier("open"),
            ];
            if ready {
                rows.push(
                    UiElement::new("StaticText", Rect::new(20.0, 50.0, 80.0, 20.0)).label("Ready"),
                );
            }
            UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(rows)
        };
        phone.show_ui_trees_first(vec![
            page(100.0, false),
            UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)),
        ]);
        phone.set_ui_tree(page(180.0, already_done));
        phone.set_tree_after_tap(page(180.0, true));
        std::fs::write(
            world.folder().join("fresh.yaml"),
            "steps: [{tap: {id: open, within: 2}, expect: {appear: [{text: Ready, role: text}, {id: open, selected: false}], gone: [{id: spinner}]}}]",
        )
        .unwrap();
        let ran = world.tether(&["flow", "run", "fresh.yaml", "--json"]);
        assert_eq!(
            ran.code,
            i32::from(already_done),
            "{} {}",
            ran.stdout,
            ran.stderr
        );
        if already_done {
            assert!(ran.stdout.contains("already true"));
            assert!(phone.touches().is_empty());
        } else {
            assert_eq!(phone.touches().len(), 2);
            assert_eq!(phone.touches()[0].1.y, 195.0);
            assert_eq!(ran.json()["flows"][0]["steps"][0]["effect"], "confirmed");
        }
    }
}

#[test]
fn flow_expect_checks_state_and_exact_labels_on_screen_and_redacts_failures() {
    for success in [false, true] {
        let world = allow();
        let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
        let screen = |after| {
            let mut toggle = UiElement::new("Switch", Rect::new(30.0, 50.0, 60.0, 40.0))
                .identifier("setting")
                .value(if after { "0" } else { "1" });
            if after {
                toggle.traits.push("selected".into());
            }
            let label = |role, text, top| {
                UiElement::new(role, Rect::new(30.0, top, 200.0, 30.0)).label(text)
            };
            UiElement::new("Application", Rect::new(0.0, 0.0, 400.0, 880.0)).children(vec![
                toggle,
                label("StaticText", "Sensitive result!", 100.0),
                label("StaticText", "sensitive result", 150.0),
                label("Button", "Sensitive result", 200.0),
                label("StaticText", "Other", 250.0)
                    .identifier("Sensitive result")
                    .value("Sensitive result"),
                label(
                    "StaticText",
                    "Sensitive result",
                    if after && success { 300.0 } else { 910.0 },
                ),
                label(
                    "Button",
                    "Private action",
                    if after && success { 920.0 } else { 350.0 },
                ),
            ])
        };
        phone.set_ui_tree(screen(false));
        phone.set_tree_after_tap(screen(true));
        std::fs::write(
            world.folder().join("effect.yaml"),
            r#"
variables: {result: Sensitive result}
steps:
  - tap: {id: setting}
    expect:
      appear: [{id: setting, checked: false, selected: true}, {text: "${result}", role: text}]
      gone: [{id: setting, checked: true}, {text: Private action}]
"#,
        )
        .unwrap();
        let ran = world.tether(&[
            "flow",
            "run",
            "effect.yaml",
            "--within",
            "0.04",
            "--junit",
            "out.xml",
            "--json",
        ]);
        assert_eq!(
            ran.code,
            i32::from(!success),
            "{} {}",
            ran.stdout,
            ran.stderr
        );
        assert_eq!(phone.touches().len(), 2);
        let report = &ran.json()["flows"][0];
        assert_eq!(
            report["steps"][0]["effect"],
            if success { "confirmed" } else { "failed" }
        );
        let junit = std::fs::read_to_string(world.folder().join("out.xml")).unwrap();
        if !success {
            assert_eq!(report["problem"]["kind"], "product");
            assert_eq!(
                report["problem"]["message"],
                "step 1 (tap): unmet expectations: appear #2, gone #2"
            );
            assert!(junit.contains("appear #2, gone #2"));
        }
        for output in [ran.stdout, ran.stderr, junit] {
            assert!(!output.contains("Sensitive result") && !output.contains("Private action"));
        }
    }
}

#[test]
fn flow_ambiguity_never_taps_and_product_failure_wins_in_mixed_reports() {
    let world = World::start(ApprovalDecision::Deny);
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    phone.set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("Button", Rect::new(20.0, 100.0, 150.0, 30.0))
                .label("Open")
                .identifier("first"),
            UiElement::new("Button", Rect::new(20.0, 200.0, 150.0, 30.0))
                .label("Open")
                .identifier("second"),
        ]),
    );
    for (file, yaml) in [
        (
            "ambiguous.yml",
            "name: 'A & <B>'\nsteps: [{visible: Open}, {tap: Open}, {tap: first}]",
        ),
        ("approval.yml", "steps: [{open_url: 'https://example.com'}]"),
        ("slow.yml", "tags: [slow]\nsteps: [{tap: first}]"),
    ] {
        std::fs::write(world.folder().join(file), yaml).unwrap();
    }
    let ran = world.tether(&[
        "flow",
        "run",
        "ambiguous.yml",
        "approval.yml",
        "slow.yml",
        "--exclude-tags",
        "slow",
        "--artifacts",
        "details",
        "--junit",
        "junit.xml",
        "--json",
    ]);
    assert_eq!(ran.code, 1, "{} {}", ran.stdout, ran.stderr);
    let cases = &ran.json()["flows"];
    assert_eq!(
        cases[0]["problem"]["suggestions"],
        json!([{"id":"first"},{"id":"second"}])
    );
    assert_eq!(cases[0]["steps"].as_array().unwrap().len(), 2);
    assert_eq!(cases[1]["problem"]["kind"], "environment");
    assert_eq!(cases[2]["status"], "skipped");
    assert!(phone.touches().is_empty());
    assert!(
        !world
            .events()
            .iter()
            .any(|event| matches!(event, FakeEvent::OpenUrl(_)))
    );
    let folder = world.folder().join(cases[0]["artifacts"].as_str().unwrap());
    assert_eq!(std::fs::read(folder.join("screen.png")).unwrap(), TINY_PNG);
    let saved: Value =
        serde_json::from_slice(&std::fs::read(folder.join("failure.json")).unwrap()).unwrap();
    assert_eq!(saved, cases[0]);
    let source = std::fs::read(world.folder().join("ambiguous.yml")).unwrap();
    let digest = tether_fleet_client::skill::digest(&source);
    for (number, id) in [(1, "first"), (2, "second")] {
        let file = folder.join(format!("selector-{number}.patch.json"));
        let patch: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        assert_eq!(
            patch,
            json!([{"op":"replace","path":"/steps/1/tap","value":{"id":id},"sourceSha256":digest}])
        );
    }
    let report = std::fs::read_to_string(world.folder().join("junit.xml")).unwrap();
    for expected in [
        "A &amp; &lt;B&gt;",
        "failures=\"1\"",
        "errors=\"1\"",
        "<failure ",
        "<error ",
        "<skipped/>",
    ] {
        assert!(report.contains(expected), "{report}");
    }
}

#[test]
fn selector_patches_address_only_the_target_and_leave_the_original_untouched() {
    let world = allow();
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    phone.set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("Button", Rect::new(20.0, 100.0, 150.0, 30.0))
                .label("Save")
                .identifier("submit"),
        ]),
    );
    for (action, mut options) in [
        ("tap", json!({})),
        ("double_tap", json!({})),
        ("long_press", json!({"duration_ms":900})),
        ("pinch", json!({"scale":1.5})),
    ] {
        options["target"] = json!({"label":"Savee","within":0.001});
        let mut doc =
            json!({"steps":[{"visible":"Save"},{(action):options,"expect":{"visible":"Saved"}}]});
        let original = doc.to_string();
        let file = world.folder().join("nested.yml");
        std::fs::write(&file, &original).unwrap();
        let ran = world.tether(&["flow", "run", "nested.yml", "--json"]);
        assert_eq!(ran.code, 1, "{} {}", ran.stdout, ran.stderr);
        let case = &ran.json()["flows"][0];
        let folder = world.folder().join(case["artifacts"].as_str().unwrap());
        let patch: Value =
            serde_json::from_slice(&std::fs::read(folder.join("selector-1.patch.json")).unwrap())
                .unwrap();
        let path = format!("/steps/1/{action}/target");
        assert_eq!(case["selector_path"], path);
        let digest = tether_fleet_client::skill::digest(original.as_bytes());
        assert!(!ran.stdout.contains(&digest));
        assert_eq!(
            patch,
            json!([{"op":"replace","path":path,"value":{"id":"submit","within":0.001},"sourceSha256":digest}])
        );
        *doc.pointer_mut(&path).unwrap() = patch[0]["value"].clone();
        options["target"] = patch[0]["value"].clone();
        assert_eq!(doc["steps"][1][action], options);
        assert_eq!(doc["steps"][1]["expect"]["visible"], "Saved");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
        let output = format!("fixed-{action}.yml");
        let patch_file = folder.join("selector-1.patch.json");
        let args = [
            "flow",
            "check",
            "nested.yml",
            "--selector-patch",
            patch_file.to_str().unwrap(),
            "--write-copy",
            &output,
        ];
        std::fs::write(&file, original.replace("Saved", "Other")).unwrap();
        let refused = world.tether(&args);
        assert_eq!(refused.code, 2);
        assert!(
            refused.stderr.contains("file revision"),
            "{}",
            refused.stderr
        );
        assert!(!world.folder().join(&output).exists());
        std::fs::write(&file, &original).unwrap();
        let checked = world.tether(&args);
        assert_eq!(checked.code, 0, "{} {}", checked.stdout, checked.stderr);
        assert_eq!(world.tether(&["flow", "check", &output]).code, 0);
        assert_eq!(world.tether(&args).code, 2);
        assert_eq!(
            std::fs::read_to_string(world.folder().join(&output)).unwrap(),
            doc.to_string()
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
        if action == "tap" {
            let mut legacy = patch;
            legacy[0].as_object_mut().unwrap().remove("sourceSha256");
            std::fs::write(&patch_file, legacy.to_string()).unwrap();
            let mut args = args;
            args[6] = "legacy.yml";
            let result = world.tether(&args);
            assert_eq!(result.code, 0, "{}", result.stderr);
            assert!(
                result.stderr.contains("no file revision"),
                "{}",
                result.stderr
            );
        }
    }
    assert!(phone.touches().is_empty());
}

#[test]
fn reviewed_selector_keeps_the_written_touch_options_and_checked_expectation() {
    let world = allow();
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    phone.set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("Button", Rect::new(20.0, 100.0, 150.0, 30.0))
                .label("Save")
                .identifier("submit"),
        ]),
    );
    for (path, touch, replacement) in [
        (
            "tapOn",
            json!({"tapOn":{"text":"Savee","timeout":0.001,"at":[0,1]}}),
            json!({"id":"submit","timeout":0.001,"at":[0,1]}),
        ),
        (
            "double_tap/target",
            json!({"double_tap":{"target":{"label":"Savee","within":0.001,"at":[0.2,1]}}}),
            json!({"id":"submit","within":0.001,"at":[0.2,1]}),
        ),
        (
            "longPressOn/on",
            json!({"longPressOn":{"on":{"label":"Savee","within":0.001},"at":[0,1],"durationMs":900}}),
            json!({"id":"submit","within":0.001}),
        ),
    ] {
        let mut doc = json!({"steps":[{"assertVisible":"Save"},touch]});
        doc["steps"][1]["expect"] = json!({"appear":[{"id":"saved","checked":true}]});
        let original = doc.to_string();
        let file = world.folder().join("flow.yml");
        std::fs::write(&file, &original).unwrap();
        let ran = world.tether(&["flow", "run", "flow.yml", "--json"]);
        assert_eq!(ran.code, 1, "{}", ran.stderr);
        let case = &ran.json()["flows"][0];
        let path = format!("/steps/1/{path}");
        assert_eq!(case["selector_path"], path);
        let folder = world.folder().join(case["artifacts"].as_str().unwrap());
        let patch_file = folder.join("selector-1.patch.json");
        let patch: Value = serde_json::from_slice(&std::fs::read(&patch_file).unwrap()).unwrap();
        let digest = tether_fleet_client::skill::digest(original.as_bytes());
        assert_eq!(
            patch,
            json!([{"op":"replace","path":path,"value":replacement,"sourceSha256":digest}])
        );
        let output = format!("copy-{}.yml", path.replace('/', "-"));
        let args = [
            "flow",
            "check",
            "flow.yml",
            "--selector-patch",
            patch_file.to_str().unwrap(),
            "--write-copy",
            &output,
        ];
        let mut stale = patch.clone();
        stale[0]["value"]["at"] = json!([0.5, 0.5]);
        std::fs::write(&patch_file, stale.to_string()).unwrap();
        assert_eq!(world.tether(&args).code, 2);
        let copy = world.folder().join(&output);
        assert!(!copy.exists());
        std::fs::write(&patch_file, patch.to_string()).unwrap();
        let checked = world.tether(&args);
        assert_eq!(checked.code, 0, "{}", checked.stderr);
        *doc.pointer_mut(&path).unwrap() = replacement;
        assert_eq!(std::fs::read_to_string(copy).unwrap(), doc.to_string());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    }
    assert!(phone.touches().is_empty());
}

#[test]
fn flow_limits_stalled_searches_and_repairs_touches_but_not_assertions() {
    let world = allow();
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    phone.set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("Button", Rect::new(20.0, 100.0, 150.0, 30.0))
                .label("Save")
                .identifier("submit"),
        ]),
    );
    for (file, yaml) in [
        ("touch.yml", "steps: [{tap: Savee}]"),
        ("assert.yml", "steps: [{visible: Savee}]"),
        (
            "scroll.yml",
            "steps: [{scroll: {direction: down, until: {id: missing}}}]",
        ),
    ] {
        std::fs::write(world.folder().join(file), yaml).unwrap();
    }
    let ran = world.tether(&[
        "flow",
        "run",
        "touch.yml",
        "assert.yml",
        "scroll.yml",
        "--within",
        "0.001",
        "--json",
    ]);
    assert_eq!(ran.code, 1, "{} {}", ran.stdout, ran.stderr);
    let cases = &ran.json()["flows"];
    assert_eq!(cases[0]["problem"]["suggestions"], json!([{"id":"submit"}]));
    assert_eq!(cases[1]["problem"]["suggestions"], json!([]));
    assert_eq!(cases[2]["problem"]["kind"], "product", "{}", ran.stdout);
    let releases = phone
        .touches()
        .iter()
        .filter(|(phase, _)| *phase == tether_core::model::TouchPhase::Ended)
        .count();
    assert_eq!(releases, 3);
}

#[test]
fn flow_replays_captured_points_only_at_their_recorded_size() {
    let world = allow();
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    std::fs::write(
        world.folder().join("capture.yaml"),
        r#"version: 1
name: "Test capture"
steps:
  - {"tap":[0.2,0.1],"viewport":[402,874]}
  - {"swipe":{"from":[0.2,0.1],"to":[0.9,0.1],"duration_ms":250},"viewport":[874,402]}
"#,
    )
    .unwrap();
    let ran = world.tether(&["flow", "run", "capture.yaml", "--json"]);
    assert_eq!(ran.code, 2, "{} {}", ran.stdout, ran.stderr);
    let result = &ran.json()["flows"][0];
    assert_eq!(result["problem"]["kind"], "environment");
    assert!(result["problem"].to_string().contains("viewport mismatch"));
    assert_eq!(result["steps"][0]["reach"], "delivered");
    assert!(result["steps"][1].get("reach").is_none());
    assert_eq!(result["steps"].as_array().unwrap().len(), 2);
    assert_eq!(phone.touches().len(), 2);
}

#[test]
fn flow_respects_person_holds_and_refuses_a_different_viewport() {
    let holds = Arc::new(tether_core::device_holds::fake::FakeDeviceHolds::default());
    let world = World::start_with(ApprovalDecision::AllowOnce, |host| {
        host.holds = Some(holds.clone())
    });
    std::fs::write(
        world.folder().join("point.yaml"),
        "viewport: [10, 20]\nsteps: [{tap: [0.5, 0.5]}]",
    )
    .unwrap();
    let mismatch = world.tether(&["flow", "run", "point.yaml"]);
    assert_eq!(mismatch.code, 2, "{}", mismatch.stderr);
    assert!(mismatch.stderr.contains("viewport mismatch"));
    holds.hold_for_person("FAKE-IPHONE");
    std::fs::write(
        world.folder().join("held.yaml"),
        "steps: [{tap: [0.5, 0.5]}]",
    )
    .unwrap();
    let denied = world.tether(&["flow", "run", "held.yaml", "--json"]);
    assert_eq!(denied.code, 2, "{} {}", denied.stdout, denied.stderr);
    assert_eq!(denied.json()["flows"][0]["problem"]["kind"], "environment");
    assert!(world.events().is_empty());
}

#[test]
fn flow_secret_input_is_sent_but_not_traced_or_saved() {
    let world = allow();
    let input = "example-only-123";
    std::fs::write(
        world.folder().join("private.yaml"),
        "steps: [{type: {secret: EXAMPLE_INPUT}}, {visible: Missing}]",
    )
    .unwrap();
    let ran = run(
        &world.socket,
        &[
            "flow",
            "run",
            "private.yaml",
            "--secret",
            "EXAMPLE_INPUT",
            "--within",
            "0.001",
            "--verbose",
            "--json",
            "--junit",
            "report.xml",
        ],
        &[("EXAMPLE_INPUT", input)],
    );
    assert_eq!(ran.code, 1, "{} {}", ran.stdout, ran.stderr);
    assert!(
        world
            .events()
            .iter()
            .any(|event| matches!(event, FakeEvent::Key(_, _)))
    );
    assert!(
        !world
            .events()
            .iter()
            .any(|event| matches!(event, FakeEvent::Screenshot(_)))
    );
    let folder = world
        .folder()
        .join(ran.json()["flows"][0]["artifacts"].as_str().unwrap());
    assert!(!folder.join("screen.png").exists());
    for text in [
        ran.stdout,
        ran.stderr,
        std::fs::read_to_string(folder.join("failure.json")).unwrap(),
        std::fs::read_to_string(world.folder().join("report.xml")).unwrap(),
    ] {
        assert!(!text.contains(input));
    }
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
    let socket = tether_scratch::socket_path("cli");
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
fn a_command_waits_for_a_host_that_is_getting_ready() {
    let socket = tether_scratch::socket_path("cli");
    let registry = DeviceRegistry::new(vec![Arc::new(FakeBackend::new())]);
    let host = ToolHost::new(
        registry,
        Arc::new(FixedApprovals(ApprovalDecision::AllowOnce)),
        Arc::new(NoObserver),
    );
    let server = AgentServer::starting(host, socket.clone(), "0.1.0");
    let report = run(&socket, &["status", "--json"], &[]).json();
    assert_eq!(report["state"], "starting");
    assert_eq!(report["server_on"], false);

    let path = socket.clone();
    let command =
        std::thread::spawn(move || run(&path, &["devices"], &[("TETHER_MCP_NO_LAUNCH", "")]));
    // real-time: longer than the second given to a server that is off
    std::thread::sleep(Duration::from_millis(1800));
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(server.start()).unwrap();
    let ran = command.join().unwrap();
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(ran.stdout.contains("Fake iPhone"), "{}", ran.stdout);
    runtime.block_on(server.stop());
    let _ = std::fs::remove_dir_all(socket.parent().unwrap());
}

#[test]
fn status_with_no_tether() {
    let socket = tether_scratch::socket_path("cli");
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
fn a_mac_that_lends_its_devices_says_so_and_exits_as_for_a_refusal() {
    let socket = tether_scratch::socket_path("cli");
    // This test process plays the Mac's `tether serve --fleet-agents-only`: alive, no socket,
    // and its server recorded as off, as that host records it.
    write_state(&socket, &ServerState::current(ServerSwitch::Off)).unwrap();
    write_local_use_off(&socket, "https://hub.example.com/").unwrap();
    let sentence = "This Mac lends its devices to a fleet and takes no local commands. Ask for a \
                    device through https://hub.example.com.";
    let ran = run(&socket, &["devices"], &[]);
    assert_eq!(ran.code, 10, "{}", ran.stderr);
    assert!(ran.stderr.contains(sentence), "{}", ran.stderr);
    let ran = run(&socket, &["status"], &[]);
    assert_eq!(ran.code, 10);
    assert!(ran.stdout.contains(sentence), "{}", ran.stdout);
    let report = run(&socket, &["status", "--json"], &[]).json();
    assert_eq!(report["state"], "local_use_off");
    assert_eq!(report["code"], "local_use_off");
    assert_eq!(report["hub"], "https://hub.example.com");
    let _ = std::fs::remove_dir_all(socket.parent().unwrap());
}

#[test]
fn a_command_with_no_tether_says_so_and_exits_3() {
    let socket = tether_scratch::socket_path("cli");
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
    let socket = tether_scratch::socket_path("cli");
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let marker = socket.parent().unwrap().join("open-args");
    let stub = socket.parent().unwrap().join("open");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\necho \"$@\" > '{}'\ntest -z \"${{TETHER_HUB_API_TOKEN+x}}\"\n",
            marker.display()
        ),
    )
    .unwrap();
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
                ("TETHER_HUB_API_TOKEN", "test-only-hub-token"),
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
    // Every line up to the closing hint is one tool: a name, then a sentence.
    let (list, hint) = ran.stdout.split_once("\n\n").unwrap();
    assert!(list.lines().all(|l| l.contains("  ")), "{list}");
    assert_eq!(
        hint,
        "`tether tools <tool>` shows a tool's full description and arguments.\n"
    );

    let full = world.tether(&["tools", "--json"]).json();
    let tools = full["tools"].as_array().unwrap();
    let tap = tools.iter().find(|t| t["name"] == "tap").unwrap();
    assert_eq!(tap["inputSchema"]["properties"]["label"]["type"], "string");
}

#[test]
fn shows_one_tool_with_its_arguments() {
    let world = allow();
    let ran = world.tether(&["tools", "type_text"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(
        ran.stdout.starts_with("type_text\n\nType text into"),
        "{}",
        ran.stdout
    );
    for expected in [
        "Arguments (key=value after the name in `tether call type_text`, or --args '<json>'):",
        "  text  string, required\n      The text to type.",
        "  clear  boolean, optional\n      Replace the focused field. Direct typing requests one edit without sending Delete first.",
        "  submit  boolean, optional",
    ] {
        assert!(ran.stdout.contains(expected), "{expected}\n{}", ran.stdout);
    }

    let json = world.tether(&["tools", "tap", "--json"]).json();
    assert_eq!(json["name"], "tap");
    assert_eq!(json["inputSchema"]["properties"]["label"]["type"], "string");

    let unknown = world.tether(&["tools", "fly"]);
    assert_eq!(unknown.code, 1);
    assert!(
        unknown
            .stderr
            .contains("does not offer a tool called \"fly\""),
        "{}",
        unknown.stderr
    );
    assert!(unknown.stdout.is_empty());
}

#[test]
fn errors_name_commands_not_tools() {
    let world = allow();
    let ran = world.tether(&["tap", "Nowhere"]);
    assert_eq!(ran.code, 1);
    assert_eq!(
        ran.stderr,
        "No element with label \"Nowhere\" is on screen. Call `tether elements` to see what is available.\n"
    );
    // --json is the tool's own text, untouched.
    let json = world.tether(&["tap", "Nowhere", "--json"]);
    assert_eq!(json.code, 1);
    assert!(
        json.stdout.contains("Call describe_ui to see"),
        "{}",
        json.stdout
    );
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
fn the_approval_line_shows_only_when_someone_is_asked() {
    use tether_core::model::{DevicePlatform, SharedCacheStatus, SimulatorRuntimeCache};
    let runtime = |id: &str, name: &str, version: &str, status| SimulatorRuntimeCache {
        id: id.into(),
        name: name.into(),
        platform: DevicePlatform::Ios,
        version: version.into(),
        build: "23A000".into(),
        status: Some(status),
        building: false,
    };
    let world = allow();
    world.backend.set_runtimes(vec![
        runtime(
            "com.apple.CoreSimulator.SimRuntime.iOS-26-3",
            "iOS 26.3",
            "26.3",
            SharedCacheStatus::Missing,
        ),
        runtime(
            "com.apple.CoreSimulator.SimRuntime.iOS-27-0",
            "iOS 27.0",
            "27.0",
            SharedCacheStatus::Present,
        ),
    ]);
    // Refused, and already built: the answer alone.
    let ran = world.tether(&["sim-cache", "build", "iOS 12.0"]);
    assert_eq!(ran.code, 1, "{}", ran.stderr);
    assert!(
        !ran.stderr.contains("Asking for approval"),
        "{}",
        ran.stderr
    );
    let ran = world.tether(&["sim-cache", "build", "27.0"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(
        !ran.stderr.contains("Asking for approval"),
        "{}",
        ran.stderr
    );
    assert!(ran.stdout.contains("Nothing was built."), "{}", ran.stdout);
    // A build that is asked about says so first.
    let ran = world.tether(&["sim-cache", "build", "26.3"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(ran.stderr.contains("Asking for approval"), "{}", ran.stderr);
    assert_eq!(
        world.backend.built_caches(),
        ["com.apple.CoreSimulator.SimRuntime.iOS-26-3"]
    );
}

#[test]
fn a_declined_approval_exits_4() {
    let world = World::start(ApprovalDecision::Deny);
    std::fs::create_dir(world.folder().join("Notes.app")).unwrap();
    let ran = world.tether(&["install", "Notes.app"]);
    assert_eq!(ran.code, 4, "{}", ran.stderr);
    assert!(ran.stdout.is_empty());
    assert!(ran.stderr.contains("Asking for approval"), "{}", ran.stderr);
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
fn ref_snapshots_and_settle_work_across_cli_invocations() {
    let world = allow();
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    let page = |title: &str, button: &str| {
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("Heading", Rect::new(20.0, 50.0, 150.0, 30.0)).label(title),
            UiElement::new("Button", Rect::new(20.0, 100.0, 150.0, 30.0))
                .label(button)
                .identifier("action"),
            UiElement::new("Button", Rect::new(20.0, 900.0, 150.0, 30.0))
                .label("Below")
                .identifier("below"),
        ])
    };
    phone.set_ui_tree(page("List", "Open"));

    let visible = world.tether(&["elements", "--refs"]);
    assert_eq!(visible.code, 0, "{}", visible.stderr);
    assert!(visible.stdout.contains("@e2 Button \"Open\""));
    assert!(!visible.stdout.contains("Below"));

    let all = world
        .tether(&["elements", "--refs", "--all", "--json"])
        .json();
    let snapshot: Value =
        serde_json::from_str(all["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(snapshot["elements"][2]["ref"], "@e3");
    assert_eq!(snapshot["elements"][2]["offscreen"], true);

    let offscreen = world.tether(&["tap", "@e3"]);
    assert_eq!(offscreen.code, 1);
    assert!(offscreen.stderr.contains("offscreen:"));
    assert!(phone.touches().is_empty());

    phone.set_tree_after_tap(page("Details", "Close"));
    let tapped = world.tether(&["tap", "@e2", "--settle", "--timeout", "1500"]);
    assert_eq!(tapped.code, 0, "{}", tapped.stderr);
    assert!(tapped.stdout.contains("Tapped @e2 \"Open\""));
    assert!(tapped.stdout.contains("Settled (ax-quiet)"));
    assert!(tapped.stdout.contains("+ @e5 Button \"Close\""));

    let stale = world.tether(&["tap", "@e2"]);
    assert_eq!(stale.code, 1);
    assert!(stale.stderr.contains("stale_ref:"));

    let double = world.tether(&["double-tap", "@e5", "--settle", "--timeout", "10"]);
    assert_eq!(double.code, 0, "{}", double.stderr);
    assert!(double.stdout.starts_with("Double-tapped @e5"));
    assert!(double.stdout.contains("Timed out"));
    let long = world.tether(&[
        "long-press",
        "@e5",
        "--duration",
        "10",
        "--settle",
        "--timeout",
        "10",
    ]);
    assert_eq!(long.code, 0, "{}", long.stderr);
    assert!(long.stdout.starts_with("Long-pressed @e5"));

    let settled = world.tether(&["settle", "--timeout", "10", "--json"]);
    assert_eq!(settled.code, 0, "{}", settled.stderr);
    let report: Value =
        serde_json::from_str(settled.json()["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(report["settled"], false);
    assert_eq!(report["reason"], "timeout");
    assert_eq!(
        report["diff"],
        json!({"added": [], "removed": [], "changed": []})
    );
}

#[test]
fn ref_and_settle_arguments_are_validated() {
    let world = allow();
    for args in [
        vec!["elements", "--all"],
        vec!["tap", "@e1", "--id", "open"],
        vec!["double-tap", "@e1", "--x", "10", "--y", "20"],
        vec!["long-press", "@e1", "--settle", "--timeout", "1.5"],
        vec!["settle", "--timeout", "0"],
        vec!["settle", "--timeout", "30001"],
    ] {
        let ran = world.tether(&args);
        assert_eq!(ran.code, 2, "{args:?}: {}", ran.stderr);
    }
    let help = world.tether(&["settle", "--help"]);
    assert!(help.stdout.contains("--timeout <ms>"));
    assert!(!help.stdout.contains("--timeout <seconds>"));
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
    assert_eq!(
        world
            .tether(&["clear-app-data", bundle, "--device", "FAKE-IPHONE"])
            .code,
        0
    );
    assert_eq!(world.tether(&["uninstall", bundle]).code, 0);
    let events = world.events();
    assert!(events.contains(&FakeEvent::ClearAppData(bundle.into())));
    assert!(events.contains(&FakeEvent::Launch(bundle.into())));
    assert!(events.contains(&FakeEvent::Terminate(bundle.into())));
    assert!(events.contains(&FakeEvent::OpenUrl("https://example.com".into())));
    assert!(events.contains(&FakeEvent::Uninstall(bundle.into())));

    // A relative path is made absolute against the folder the command ran in.
    std::fs::create_dir(world.folder().join("Notes.app")).unwrap();
    let ran = world.tether(&["install", "Notes.app"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(ran.stderr.contains("Asking for approval"), "{}", ran.stderr);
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
    assert!(ran.stderr.contains("Asking for approval"), "{}", ran.stderr);
    let denying = World::start(ApprovalDecision::Deny);
    assert_eq!(denying.tether(&["build-run", "no-such-project"]).code, 4);
}

// MARK: The live screen

#[test]
fn watch_needs_a_terminal() {
    // No server needed: it looks at its output before it connects.
    let socket = tether_scratch::socket_path("cli");
    for args in [
        &["watch"][..],
        &["watch", "--force", "--device", "Test iPhone"],
    ] {
        let ran = run(&socket, args, &[]);
        assert_eq!(ran.code, 1, "{args:?}");
        assert_eq!(ran.stdout, "");
        assert_eq!(
            ran.stderr,
            "tether: watch needs a terminal: standard output is not one.\n"
        );
    }
    let ran = run(&socket, &["watch", "--fps", "60"], &[]);
    assert_eq!(ran.code, 2, "{}", ran.stderr);
    let help = run(&socket, &["watch", "--help"], &[]);
    assert!(help.stdout.contains("--fps <count>"), "{}", help.stdout);
    assert!(!help.stdout.contains("--json"), "{}", help.stdout);
    let _ = std::fs::remove_dir_all(socket.parent().unwrap());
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
    let socket = tether_scratch::socket_path("cli");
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

// MARK: Alerts

/// `tether goal` end to end: the command names the agent, the server starts that agent's program
/// (here a script that speaks Claude Code's stream-json and always answers `done`) in a folder of
/// its own, and prints the outcome.
#[test]
fn goal_runs_the_named_agents_program_and_prints_the_outcome() {
    let programs = std::env::temp_dir().join(format!("tether-goal-cli-{}", std::process::id()));
    std::fs::create_dir_all(&programs).unwrap();
    let seen = programs.join("seen");
    let script = programs.join("claude");
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
echo "$@" > "{seen}/arguments"
pwd > "{seen}/folder"
while read -r line; do
  echo '{{"type":"system","subtype":"init","tools":[],"mcp_servers":[]}}'
  echo '{{"type":"assistant","message":{{"content":[{{"type":"text","text":"done \"The list is open\""}}]}}}}'
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"done"}}'
done
"#,
            seen = seen.display()
        ),
    )
    .unwrap();
    std::fs::create_dir_all(&seen).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let folders = programs.clone();
    let world = World::start_with(ApprovalDecision::AllowOnce, move |host| {
        host.goals.set_enabled(true);
        host.goals.set_search_folders(Some(vec![folders.clone()]));
        host.goals.set_home(folders);
    });

    // Without an agent named, the command is not one of the three agents.
    let refused = world.tether(&["goal", "Open the list"]);
    assert_ne!(refused.code, 0);
    assert!(refused.stderr.contains("run_goal"), "{}", refused.stderr);

    let saved = programs.join("list.steps");
    let ran = run(
        &world.socket,
        &[
            "goal",
            "Open the list",
            "--max-steps",
            "3",
            "--save",
            saved.to_str().unwrap(),
        ],
        &[("TETHER_AGENT", "claude-code")],
    );
    assert_eq!(ran.code, 0, "{}{}", ran.stdout, ran.stderr);
    assert!(ran.stdout.contains("Status: done"), "{}", ran.stdout);
    assert!(ran.stdout.contains("The list is open"), "{}", ran.stdout);
    // The model was done at once, so there is nothing for --save to write.
    assert!(
        ran.stdout.contains(&format!(
            "Nothing was saved to {}: no command ran.",
            saved.display()
        )),
        "{}",
        ran.stdout
    );
    // The model ran as a plain text model, in a folder of its own that is gone afterwards.
    let arguments = std::fs::read_to_string(seen.join("arguments")).unwrap();
    assert!(arguments.contains("--model haiku"), "{arguments}");
    assert!(arguments.contains("--strict-mcp-config"), "{arguments}");
    let folder = std::fs::read_to_string(seen.join("folder")).unwrap();
    assert!(!Path::new(folder.trim()).exists(), "{folder}");
    std::fs::remove_dir_all(&programs).unwrap();
}

mod alerts {
    use tether_core::prompts::fake::FakePromptHost;
    use tether_core::prompts::{Prompt, PromptButton};

    use super::*;

    fn button(label: &str, role: &str) -> PromptButton {
        PromptButton {
            label: label.into(),
            role: role.into(),
            enabled: true,
        }
    }

    fn location() -> Prompt {
        Prompt {
            kind: "permission".into(),
            permission: Some("location".into()),
            app: Some("Fixture".into()),
            title: Some("Allow Fixture to use your location?".into()),
            message: None,
            buttons: vec![
                button("Allow Once", "allowOnce"),
                button("Don't Allow", "dontAllow"),
            ],
            needs_person: false,
        }
    }

    fn passcode() -> Prompt {
        Prompt {
            kind: "passcode".into(),
            permission: None,
            app: None,
            title: Some("Enter Passcode".into()),
            message: None,
            buttons: vec![button("Cancel", "cancel")],
            needs_person: true,
        }
    }

    /// A world whose iPhone shows `prompt`, and the host that holds it.
    fn showing(prompt: Prompt) -> (World, Arc<FakePromptHost>) {
        let host = Arc::new(FakePromptHost::default());
        host.show("FAKE-IPHONE", prompt);
        let for_server = host.clone();
        let world = World::start_with(ApprovalDecision::Deny, move |tools| {
            tools.prompts = Some(for_server);
        });
        (world, host)
    }

    #[test]
    fn prints_the_prompt_on_screen() {
        let (world, host) = showing(location());
        let ran = world.tether(&["alert"]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        assert!(ran.stdout.contains("Allow Once"), "{}", ran.stdout);
        assert!(ran.stdout.contains("needs_person: false"), "{}", ran.stdout);
        assert!(host.answers().is_empty());
    }

    #[test]
    fn answers_without_asking_the_person_first() {
        // The world refuses every approval; answering an alert is a tap and needs none.
        let (world, host) = showing(location());
        let ran = world.tether(&["alert", "accept"]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        assert!(ran.stdout.contains("Allow Once"), "{}", ran.stdout);
        assert_eq!(host.answers(), [("FAKE-IPHONE".into(), "accept".into())]);
    }

    #[test]
    fn several_words_are_one_label() {
        let (world, host) = showing(location());
        let ran = world.tether(&["alert", "Don't", "Allow"]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        assert_eq!(host.answers()[0].1, "Don't Allow");
    }

    #[test]
    fn a_prompt_for_the_person_is_refused() {
        let (world, host) = showing(passcode());
        let ran = world.tether(&["alert", "accept"]);
        assert_eq!(ran.code, 1, "{}", ran.stderr);
        assert!(ran.stderr.contains("`tether ask`"), "{}", ran.stderr);
        assert!(host.answers().is_empty());
    }
}

// MARK: Web views

mod web_views {
    use tether_core::webinspector::fake::FakeWebInspectorHost;
    use tether_core::webinspector::*;

    use super::*;

    fn page() -> WebPage {
        WebPage {
            id: "PID:7/1".into(),
            kind: "page".into(),
            title: "Web Fixture".into(),
            url: "http://127.0.0.1:8000/index.html".into(),
            app_name: Some("Fixture".into()),
            bundle_id: Some("dev.example.Fixture".into()),
            in_use: false,
        }
    }

    fn target() -> WebElement {
        WebElement {
            page: page(),
            tag: "BUTTON".into(),
            attributes: vec![WebAttribute {
                name: "id".into(),
                value: "target".into(),
            }],
            text: "Tap me".into(),
            rect: WebRect {
                x: 40.0,
                y: 200.0,
                width: 120.0,
                height: 60.0,
            },
            viewport: WebViewport {
                width: 393.0,
                height: 700.0,
                scroll_x: 0.0,
                scroll_y: 0.0,
            },
            matches: 1,
            in_view: true,
            web_view_frame: Some(WebRect {
                x: 0.0,
                y: 122.0,
                width: 393.0,
                height: 700.0,
            }),
            screen_rect: None,
            tap_point: Some(WebPoint { x: 100.0, y: 352.0 }),
            selector: None,
        }
    }

    /// A world whose iPhone has the fixture page, answering approvals with `decision`.
    fn with_page(decision: ApprovalDecision) -> (World, Arc<FakeWebInspectorHost>) {
        let host = Arc::new(FakeWebInspectorHost::default());
        host.list(
            "FAKE-IPHONE",
            WebListing {
                apps: vec![WebApp {
                    name: Some("Fixture".into()),
                    bundle_id: Some("dev.example.Fixture".into()),
                    foreground: true,
                    pages: vec![page()],
                    listing_timed_out: false,
                }],
                empty: None,
            },
        );
        host.element_for("#target", target());
        host.html_for("", "<html><body>Hello</body></html>", 0);
        host.html_for("#target", "<button id=\"target\">Tap me</button>", 1);
        host.console_of(
            "FAKE-IPHONE",
            vec![WebConsoleMessage {
                level: "log".into(),
                source: "console-api".into(),
                text: "fixture loaded".into(),
                url: None,
                line: None,
                repeat_count: 1,
            }],
        );
        host.evaluation_for(
            "document.title",
            WebEvaluation {
                page: page(),
                js_type: "string".into(),
                subtype: None,
                value_json: Some("\"Web Fixture\"".into()),
                description: None,
                thrown: false,
            },
        );
        let for_server = host.clone();
        let world = World::start_with(decision, move |tools| {
            tools.webinspector = Some(for_server);
        });
        (world, host)
    }

    #[test]
    fn webviews_lists_the_pages() {
        let (world, _) = with_page(ApprovalDecision::Deny);
        let ran = world.tether(&["webviews"]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        assert!(
            ran.stdout.contains("PID:7/1: page \"Web Fixture\""),
            "{}",
            ran.stdout
        );
    }

    #[test]
    fn web_element_prints_the_point_to_tap() {
        let (world, host) = with_page(ApprovalDecision::Deny);
        let ran = world.tether(&["web-element", "#target", "--page", "PID:7/1"]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        assert!(
            ran.stdout.contains("tap_point: x 100, y 352"),
            "{}",
            ran.stdout
        );
        let calls = host.calls();
        assert_eq!(calls[0].page.as_deref(), Some("PID:7/1"));
        assert_eq!(calls[0].argument.as_deref(), Some("#target"));
    }

    #[test]
    fn web_element_reads_what_is_at_a_point() {
        let (world, host) = with_page(ApprovalDecision::Deny);
        let mut found = target();
        found.selector = Some("#target".into());
        host.element_for("100,352", found);
        let ran = world.tether(&["web-element", "--x", "100", "--y", "352"]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        assert!(ran.stdout.contains("selector: #target"), "{}", ran.stdout);
        assert_eq!(host.calls()[0].operation, "element_at");
        let half = world.tether(&["web-element", "#target", "--x", "1"]);
        assert_eq!(half.code, 2, "{}", half.stderr);
    }

    #[test]
    fn a_selector_that_matches_nothing_exits_1_and_says_how_to_look() {
        let (world, _) = with_page(ApprovalDecision::Deny);
        let ran = world.tether(&["web-element", "#nothing-here"]);
        assert_eq!(ran.code, 1, "{}", ran.stderr);
        assert!(
            ran.stderr.contains("No element matches \"#nothing-here\""),
            "{}",
            ran.stderr
        );
        // The text names the command, not the tool it calls.
        assert!(ran.stderr.contains("`tether web-html`"), "{}", ran.stderr);
        assert!(!ran.stderr.contains("get_webview_html"), "{}", ran.stderr);
    }

    #[test]
    fn web_html_prints_the_document_or_an_element_cut_to_max() {
        let (world, _) = with_page(ApprovalDecision::Deny);
        let ran = world.tether(&["web-html"]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        assert!(
            ran.stdout.contains("<html><body>Hello</body></html>"),
            "{}",
            ran.stdout
        );
        let ran = world.tether(&["web-html", "#target", "--max", "10"]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        assert!(
            ran.stdout.contains("<button id\n[Cut at 10 of"),
            "{}",
            ran.stdout
        );
    }

    #[test]
    fn web_console_prints_the_messages() {
        let (world, _) = with_page(ApprovalDecision::Deny);
        let ran = world.tether(&["web-console", "--limit", "5"]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        assert!(
            ran.stdout.contains("[log] fixture loaded"),
            "{}",
            ran.stdout
        );
    }

    #[test]
    fn web_eval_runs_after_the_person_allows_it() {
        let (world, host) = with_page(ApprovalDecision::AllowOnce);
        let ran = world.tether(&["web-eval", "document.title"]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        assert!(
            ran.stdout.contains("value: \"Web Fixture\""),
            "{}",
            ran.stdout
        );
        assert!(host.calls().iter().any(|c| c.operation == "evaluate"));
    }
}

// MARK: The agent skill

mod skill {
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicU32, Ordering};

    use tether_cli::skill as embedded;
    use tether_core::lookin::fake::FakeLookinHost;
    use tether_core::network::fake::FakeNetworkHost;
    use tether_core::prompts::fake::FakePromptHost;
    use tether_core::webinspector::fake::FakeWebInspectorHost;

    use super::*;

    const SKILL: &str = include_str!("../skill/tether/SKILL.md");
    const REFERENCE: &str = include_str!("../skill/tether/reference.md");

    // MARK: Checking the text against the tools the server offers

    struct Schema {
        /// Every argument name and choice the schema mentions, nested ones too.
        words: BTreeSet<String>,
        required: BTreeSet<String>,
    }

    fn gather(schema: &Value, words: &mut BTreeSet<String>) {
        if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
            for (name, property) in properties {
                words.insert(name.clone());
                gather(property, words);
            }
        }
        if let Some(items) = schema.get("items") {
            gather(items, words);
        }
        if let Some(choices) = schema.get("enum").and_then(Value::as_array) {
            words.extend(choices.iter().filter_map(Value::as_str).map(str::to_owned));
        }
    }

    /// Every tool this Tether offers, with `lookin_*`, `network_*` and the device control tools
    /// switched on.
    fn offered_tools() -> BTreeMap<String, Schema> {
        let world = World::start_with(ApprovalDecision::AllowOnce, |host| {
            host.lookin = Some(Arc::new(FakeLookinHost::default()));
            host.network = Some(Arc::new(FakeNetworkHost::default()));
            host.prompts = Some(Arc::new(FakePromptHost::default()));
            host.webinspector = Some(Arc::new(FakeWebInspectorHost::default()));
            host.window = Some(Arc::new(
                tether_core::window::fake::FakeWindowHost::default(),
            ));
            host.app = Some(Arc::new(
                tether_core::app_host::fake::FakeAppHost::default().controlling(),
            ));
            host.browser = Some(Arc::new(
                tether_core::browser_host::fake::FakeBrowserHost::default()
                    .with_client_management(),
            ));
            // A Mac that keeps one person per device offers `release_device`.
            host.holds = Some(Arc::new(
                tether_core::device_holds::fake::FakeDeviceHolds::default(),
            ));
            // run_goal is listed for an agent whose program is found: a stand-in `claude`.
            let programs = std::env::temp_dir().join("tether-skill-programs");
            fs::create_dir_all(&programs).unwrap();
            let claude = programs.join("claude");
            fs::write(&claude, "#!/bin/sh\n").unwrap();
            fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
            host.goals.set_enabled(true);
            host.goals.set_search_folders(Some(vec![programs]));
            host.build_history = Some(Arc::new(tether_core::build_history::BuildHistory::new(
                tether_core::build_history::HistoryConfig {
                    store: std::env::temp_dir().join("tether-skill-builds.jsonl"),
                    roots: tether_core::build_history::LogRoots::Fixed(Vec::new()),
                },
            )));
        });
        // A watch makes `rotate_crown` listed, so the skill may name it.
        let mut devices = tether_core::testing::sample_devices("fake");
        let mut watch = devices[1].clone();
        watch.id = "FAKE-WATCH".into();
        watch.platform = tether_core::model::DevicePlatform::WatchOs;
        devices.push(watch);
        world.backend.set_devices(devices);
        let listed = run(
            &world.socket,
            &["tools", "--json"],
            &[("TETHER_AGENT", "claude-code")],
        )
        .json();
        let fleet = fleet_mcp::catalog(&world.socket);
        listed["tools"]
            .as_array()
            .unwrap()
            .iter()
            .chain(&fleet)
            .map(|tool| {
                let schema = &tool["inputSchema"];
                let mut words = BTreeSet::new();
                gather(schema, &mut words);
                let required = schema["required"]
                    .as_array()
                    .map(|names| {
                        names
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                (
                    tool["name"].as_str().unwrap().to_owned(),
                    Schema { words, required },
                )
            })
            .collect()
    }

    /// The text between backticks, in order.
    fn code_spans(text: &str) -> Vec<&str> {
        text.split('`').skip(1).step_by(2).collect()
    }

    /// `limit` from `limit`, `limit=5` or `limit="5"`; `None` for anything that is not a bare
    /// name (a command line, a number, a path).
    fn name_of(span: &str) -> Option<&str> {
        let name = span.split_once('=').map_or(span, |(name, _)| name);
        let plain = !name.is_empty()
            && name.starts_with(|c: char| c.is_ascii_lowercase())
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        plain.then_some(name)
    }

    /// Words that are neither tools nor arguments, and may stand in backticks.
    /// `restart_with_build` is offered by the fleet server, not by a Mac's own.
    const OTHER_WORDS: &[&str] = &["tether", "xcodebuild", "restart_with_build"];

    /// One paragraph or bullet at a time: every name in backticks must be a tool, or an
    /// argument or choice of a tool named in the same paragraph or bullet.
    fn blocks(text: &str) -> Vec<String> {
        let mut blocks: Vec<String> = Vec::new();
        let mut open = false;
        for line in text.lines() {
            let starts_item = line.starts_with("- ")
                || line.starts_with("# ")
                || line.starts_with("## ")
                || line
                    .trim_start()
                    .split_once(". ")
                    .is_some_and(|(n, _)| n.parse::<u32>().is_ok());
            if line.trim().is_empty() {
                open = false;
            } else if open && !starts_item {
                let last = blocks.last_mut().unwrap();
                last.push(' ');
                last.push_str(line.trim());
            } else {
                blocks.push(line.trim().to_owned());
                open = true;
            }
        }
        blocks
    }

    fn body(text: &str) -> &str {
        // The front matter is checked on its own.
        text.split_once("\n---\n").map_or(text, |(_, rest)| rest)
    }

    fn check_names(text: &str, tools: &BTreeMap<String, Schema>) -> Vec<String> {
        let everything: BTreeSet<&str> = tools
            .values()
            .flat_map(|t| t.words.iter().map(String::as_str))
            .chain(tools.keys().map(String::as_str))
            .chain(OTHER_WORDS.iter().copied())
            .collect();
        let mut problems = Vec::new();
        for block in blocks(body(text)) {
            let spans = code_spans(&block);
            let named: Vec<&Schema> = spans
                .iter()
                .filter_map(|s| name_of(s))
                .filter_map(|n| tools.get(n))
                .collect();
            for span in spans {
                let Some(name) = name_of(span) else { continue };
                if tools.contains_key(name) || OTHER_WORDS.contains(&name) {
                    continue;
                }
                if !everything.contains(name) {
                    problems.push(format!("`{span}` is no tool, argument or choice: {block}"));
                } else if !named.is_empty() && !named.iter().any(|t| t.words.contains(name)) {
                    problems.push(format!(
                        "`{span}` belongs to none of the tools named beside it: {block}"
                    ));
                }
                // A quoted value must be one of the choices of the tools beside it.
                if let Some((_, value)) = span.split_once('=')
                    && let Some(value) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"'))
                    && !named.iter().any(|t| t.words.contains(value))
                {
                    problems.push(format!("`{span}` has a value no tool offers: {block}"));
                }
            }
        }
        problems
    }

    #[test]
    fn every_tool_and_argument_the_skill_names_exists() {
        let tools = offered_tools();
        assert!(tools.contains_key("lookin_hierarchy") && tools.contains_key("network_start"));
        for (file, text) in [("SKILL.md", SKILL), ("reference.md", REFERENCE)] {
            let problems = check_names(text, &tools);
            assert!(problems.is_empty(), "{file}:\n{}", problems.join("\n"));
        }
    }

    #[test]
    fn the_reference_lists_each_tools_arguments_and_marks_the_required_ones() {
        let tools = offered_tools();
        let mut listed = BTreeSet::new();
        for block in blocks(REFERENCE).iter().filter(|b| b.starts_with("- `")) {
            let (head, tail) = block.split_once(": ").unwrap_or((block, ""));
            let head_tools: Vec<&str> = code_spans(head).into_iter().collect();
            for name in &head_tools {
                assert!(tools.contains_key(*name), "no tool {name}: {block}");
                listed.insert((*name).to_owned());
            }
            let tail_tools: Vec<&str> = code_spans(tail)
                .into_iter()
                .filter(|s| tools.contains_key(*s))
                .collect();
            let mut words: BTreeSet<&str> = BTreeSet::new();
            for name in head_tools.iter().chain(&tail_tools) {
                words.extend(tools[*name].words.iter().map(String::as_str));
            }
            for span in code_spans(tail) {
                if let Some(name) = name_of(span).filter(|n| !tools.contains_key(*n)) {
                    assert!(
                        words.contains(name),
                        "`{name}` is not in the schema of {head}: {block}"
                    );
                }
            }
            for name in &head_tools {
                for required in &tools[*name].required {
                    assert!(
                        block.contains(&format!("`{required}`*")),
                        "{name}: `{required}` is required and the reference does not say so: {block}"
                    );
                }
            }
        }
        // Everything the skill's text names has an entry in the reference.
        for span in code_spans(body(SKILL)) {
            if let Some(name) = name_of(span).filter(|n| tools.contains_key(*n)) {
                assert!(
                    listed.contains(name),
                    "SKILL.md names {name}; reference.md does not list it"
                );
            }
        }
    }

    /// The plugin's `device-driver` agent names its tools twice: as the plugin's server offers
    /// them and as a server added by hand does. Both lists must hold the same real tools, and
    /// what the prompt tells the agent to call must be among them.
    #[test]
    fn the_device_driver_agent_names_tools_that_exist() {
        const AGENT: &str = include_str!("../skill/agents/device-driver.md");
        const PREFIXES: [&str; 2] = ["mcp__plugin_tether_tether__", "mcp__tether__"];
        let rest = AGENT
            .strip_prefix("---\n")
            .expect("starts with front matter");
        let (front, prompt) = rest.split_once("\n---\n").expect("front matter ends");
        let fields: BTreeMap<&str, &str> = front
            .lines()
            .map(|line| line.split_once(": ").expect("key: value"))
            .collect();
        assert_eq!(
            fields.keys().copied().collect::<Vec<_>>(),
            ["description", "model", "name", "tools"]
        );
        assert_eq!(fields["name"], "device-driver");
        assert_eq!(fields["model"], "haiku");
        let offered = offered_tools();
        let [plugin, by_hand] = PREFIXES.map(|prefix| {
            fields["tools"]
                .split(", ")
                .filter_map(|tool| tool.strip_prefix(prefix))
                .collect::<Vec<_>>()
        });
        assert_eq!(plugin, by_hand);
        assert_eq!(
            plugin.len() * 2,
            fields["tools"].split(", ").count(),
            "a tool with another prefix"
        );
        for tool in &plugin {
            assert!(offered.contains_key(*tool), "no tool {tool}");
        }
        for span in code_spans(prompt) {
            if let Some(name) = name_of(span).filter(|name| offered.contains_key(*name)) {
                assert!(
                    plugin.contains(&name),
                    "the prompt names {name}, the agent may not call it"
                );
            }
        }
        let problems = check_names(prompt, &offered);
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    /// The plugin for people who install Tether themselves names tools too.
    #[test]
    fn the_skill_only_plugin_names_tools_that_exist() {
        const GUIDE: &str =
            include_str!("../../../../Tools/tether-devices-plugin/skills/tether-devices/SKILL.md");
        let problems = check_names(GUIDE, &offered_tools());
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    /// Claude's plugin directory takes a plugin only when it runs an exact version of a package,
    /// and people get a new one only when the plugin's own version changes with it.
    #[test]
    fn the_plugin_runs_the_package_version_it_is_numbered_after() {
        let manifest: Value =
            serde_json::from_str(include_str!("../skill/.claude-plugin/plugin.json")).unwrap();
        let version = manifest["version"].as_str().expect("a version");
        assert!(
            version.split('.').count() == 3
                && version.split('.').all(|part| part.parse::<u32>().is_ok()),
            "{version} is not an exact version"
        );
        assert_eq!(
            manifest["mcpServers"]["tether"]["args"],
            json!(["-y", format!("@tether-cli/tether@{version}"), "tether-mcp"])
        );
    }

    #[test]
    fn the_skill_reads_as_a_skill() {
        // Front matter: `---`, `name: …` and `description: …` lines, `---`.
        let rest = SKILL
            .strip_prefix("---\n")
            .expect("starts with front matter");
        let (front, text) = rest.split_once("\n---\n").expect("front matter ends");
        let fields: BTreeMap<&str, &str> = front
            .lines()
            .map(|line| line.split_once(": ").expect("key: value"))
            .collect();
        assert_eq!(
            fields.keys().copied().collect::<Vec<_>>(),
            ["description", "name"]
        );
        assert_eq!(fields["name"], "tether");
        assert_eq!(fields["name"], embedded::FOLDER);
        let description = fields["description"];
        assert!(
            description.len() > 80 && description.len() <= 1024,
            "{}",
            description.len()
        );
        assert!(
            !description.contains(": "),
            "a colon would need YAML quoting"
        );
        assert!(!description.starts_with(['"', '\'', '>', '|', '[', '{']));
        assert!(
            text.trim_start().starts_with("# "),
            "the body opens with a title"
        );
        assert!(
            SKILL.lines().count() < 250,
            "{} lines",
            SKILL.lines().count()
        );
        // Nothing of the machine it was written on.
        for file in [SKILL, REFERENCE] {
            assert!(!file.contains("/Users/") && !file.contains("/home/"));
        }
        // Every "section N" points at a heading.
        for reference in text.split("section ").skip(1) {
            let number: String = reference.chars().take_while(char::is_ascii_digit).collect();
            assert!(
                SKILL.contains(&format!("\n## {number}. ")),
                "no section {number}"
            );
        }
    }

    // MARK: The command

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let folder = std::env::temp_dir().join(format!(
                "tether-skill-cli-{label}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(folder.join("home")).unwrap();
            fs::create_dir_all(folder.join("project")).unwrap();
            Self(folder)
        }

        fn home(&self) -> PathBuf {
            self.0.join("home")
        }

        fn project(&self) -> PathBuf {
            self.0.join("project")
        }

        /// A home folder in which the agents' own folders exist.
        fn with_agents(label: &str, claude: bool, codex: bool) -> Self {
            let scratch = Self::new(label);
            if claude {
                fs::create_dir_all(scratch.home().join(".claude")).unwrap();
            }
            if codex {
                fs::create_dir_all(scratch.home().join(".codex")).unwrap();
            }
            scratch
        }

        /// Runs `tether skill …` with this scratch folder as the home folder and the project
        /// folder as the working folder, with no Tether to talk to.
        fn tether(&self, args: &[&str]) -> Ran {
            let mut words = vec!["skill"];
            words.extend_from_slice(args);
            self.raw(&words)
        }

        /// Runs `tether` with exactly these words.
        fn raw(&self, words: &[&str]) -> Ran {
            let output = Command::new(env!("CARGO_BIN_EXE_tether"))
                .args(words)
                .current_dir(self.project())
                .env("HOME", self.home())
                .env("TETHER_MCP_SOCKET", self.0.join("no-socket"))
                .env("TETHER_MCP_NO_LAUNCH", "1")
                .stdin(Stdio::null())
                .output()
                .unwrap();
            Ran {
                code: output.status.code().expect("exited by a signal"),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            }
        }

        fn claude_folder(&self) -> PathBuf {
            self.home().join(".claude/skills/tether")
        }

        fn codex_folder(&self) -> PathBuf {
            self.home().join(".agents/skills/tether")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn names_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    const OWN_FILES: [&str; 3] = [".tether-skill.json", "SKILL.md", "reference.md"];

    #[test]
    fn install_goes_where_the_agents_are() {
        let s = Scratch::with_agents("both", true, true);
        let ran = s.tether(&["install"]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        for folder in [s.claude_folder(), s.codex_folder()] {
            assert_eq!(names_in(&folder), OWN_FILES, "{}", folder.display());
            assert_eq!(fs::read_to_string(folder.join("SKILL.md")).unwrap(), SKILL);
            assert_eq!(
                fs::read_to_string(folder.join("reference.md")).unwrap(),
                REFERENCE
            );
            assert!(
                ran.stdout
                    .contains(&format!("wrote {}", folder.join("SKILL.md").display()))
            );
        }
        assert!(ran.stdout.contains("Claude Code") && ran.stdout.contains("Codex"));
        // Nothing went anywhere else.
        assert_eq!(names_in(&s.project()), Vec::<String>::new());
    }

    #[test]
    fn a_project_install_leaves_the_home_folder_alone() {
        let s = Scratch::with_agents("project", true, true);
        // The working folder is the project; `.` is a path relative to it.
        let ran = s.tether(&["install", "--project", ".", "--claude", "--codex"]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        let project = s.project();
        assert!(project.join(".claude/skills/tether/SKILL.md").is_file());
        assert!(project.join(".agents/skills/tether/reference.md").is_file());
        assert!(!s.claude_folder().exists() && !s.codex_folder().exists());

        // Without agent flags, the agents found in the home folder.
        let other = s.0.join("other");
        fs::create_dir_all(&other).unwrap();
        let ran = s.tether(&["install", "--project", other.to_str().unwrap()]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        assert!(other.join(".claude/skills/tether/SKILL.md").is_file());
        assert!(other.join(".agents/skills/tether/SKILL.md").is_file());

        let ran = s.tether(&["uninstall", "--project", ".", "--claude"]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        assert!(!project.join(".claude/skills/tether").exists());
        assert!(project.join(".agents/skills/tether/SKILL.md").is_file());
    }

    #[test]
    fn a_project_that_is_not_a_folder_is_a_usage_error() {
        let s = Scratch::with_agents("no-project", true, false);
        let ran = s.tether(&["install", "--project", "missing"]);
        assert_eq!(ran.code, 2);
        assert!(ran.stderr.contains("not a folder"), "{}", ran.stderr);
        assert!(!s.claude_folder().exists());
    }

    #[test]
    fn installing_again_replaces_own_files_and_reports_unchanged_ones() {
        let s = Scratch::with_agents("again", true, false);
        assert_eq!(s.tether(&["install"]).code, 0);
        let again = s.tether(&["install"]);
        assert_eq!(again.code, 0, "{}", again.stderr);
        assert!(again.stdout.contains("unchanged"), "{}", again.stdout);
        assert!(!again.stdout.contains("wrote "), "{}", again.stdout);

        // An edited copy of our own file is put right, with no --force.
        fs::write(s.claude_folder().join("SKILL.md"), "edited").unwrap();
        let fixed = s.tether(&["install"]);
        assert_eq!(fixed.code, 0, "{}", fixed.stderr);
        assert_eq!(
            fs::read_to_string(s.claude_folder().join("SKILL.md")).unwrap(),
            SKILL
        );
        assert_eq!(
            names_in(&s.claude_folder()),
            OWN_FILES,
            "no temporary files are left"
        );
    }

    #[test]
    fn a_folder_with_foreign_files_is_not_touched_without_force() {
        let s = Scratch::with_agents("foreign", true, true);
        let folder = s.claude_folder();
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("SKILL.md"), "my own skill").unwrap();
        fs::write(folder.join("notes.md"), "my notes").unwrap();

        let ran = s.tether(&["install"]);
        assert_eq!(ran.code, 1);
        assert!(
            ran.stderr.contains("--force") && ran.stderr.contains("notes.md"),
            "{}",
            ran.stderr
        );
        assert_eq!(names_in(&folder), ["SKILL.md", "notes.md"]);
        assert_eq!(
            fs::read_to_string(folder.join("SKILL.md")).unwrap(),
            "my own skill"
        );
        // The other agent, with a clean folder, still got the skill.
        assert!(s.codex_folder().join("SKILL.md").is_file());

        // --force replaces the file of the skill's own name and leaves the rest.
        let forced = s.tether(&["install", "--claude", "--force"]);
        assert_eq!(forced.code, 0, "{}", forced.stderr);
        assert_eq!(fs::read_to_string(folder.join("SKILL.md")).unwrap(), SKILL);
        assert_eq!(
            fs::read_to_string(folder.join("notes.md")).unwrap(),
            "my notes"
        );

        // Uninstall takes away what install wrote, and keeps the folder for what remains.
        let gone = s.tether(&["uninstall", "--claude"]);
        assert_eq!(gone.code, 0, "{}", gone.stderr);
        assert_eq!(names_in(&folder), ["notes.md"]);
        assert!(gone.stdout.contains("kept"), "{}", gone.stdout);
    }

    #[test]
    fn uninstall_only_removes_what_it_installed() {
        let s = Scratch::with_agents("uninstall", true, true);
        // Nothing installed: fine, and it says so.
        let none = s.tether(&["uninstall"]);
        assert_eq!(none.code, 0, "{}", none.stderr);
        assert!(none.stdout.contains("not installed"), "{}", none.stdout);

        // A folder some other tool made: refused, untouched.
        let folder = s.codex_folder();
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("SKILL.md"), "not ours").unwrap();
        let refused = s.tether(&["uninstall", "--codex"]);
        assert_eq!(refused.code, 1);
        assert!(
            refused.stderr.contains("not installed by"),
            "{}",
            refused.stderr
        );
        assert_eq!(
            fs::read_to_string(folder.join("SKILL.md")).unwrap(),
            "not ours"
        );

        // A real install goes away completely; a stray file next to it stays.
        let claude = s.claude_folder();
        assert_eq!(s.tether(&["install", "--claude"]).code, 0);
        fs::write(claude.parent().unwrap().join("other.md"), "another skill").unwrap();
        let ran = s.tether(&["uninstall", "--claude"]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        assert!(!claude.exists());
        assert!(claude.parent().unwrap().join("other.md").is_file());
    }

    #[test]
    fn a_symbolic_link_in_the_way_is_never_followed() {
        let s = Scratch::with_agents("symlink", true, false);
        let target = s.0.join("elsewhere");
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(s.claude_folder().parent().unwrap()).unwrap();
        symlink(&target, s.claude_folder()).unwrap();
        for args in [["install", "--force"], ["uninstall", "--claude"]] {
            let ran = s.tether(&args);
            assert_eq!(ran.code, 1, "{args:?}: {}", ran.stderr);
            assert!(ran.stderr.contains("symbolic link"), "{}", ran.stderr);
        }
        assert_eq!(names_in(&target), Vec::<String>::new());
    }

    #[test]
    fn show_prints_the_skill_without_a_running_tether() {
        let s = Scratch::new("show");
        let ran = s.tether(&["show"]);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        assert_eq!(ran.stdout, SKILL.trim_end_matches('\n').to_owned() + "\n");
    }

    #[test]
    fn path_says_where_each_agent_reads_the_skill() {
        let s = Scratch::with_agents("path", true, true);
        let before = s.tether(&["path"]);
        assert_eq!(before.code, 0, "{}", before.stderr);
        let lines: Vec<&str> = before.stdout.lines().collect();
        assert_eq!(lines.len(), 2, "{}", before.stdout);
        assert!(
            lines[0].starts_with("Claude Code:")
                && lines[0].contains(".claude/skills/tether")
                && lines[0].ends_with("(not installed)")
        );
        assert!(
            lines[1].starts_with("Codex:")
                && lines[1].contains(".agents/skills/tether")
                && lines[1].ends_with("(not installed)")
        );

        assert_eq!(s.tether(&["install", "--codex"]).code, 0);
        let after = s.tether(&["path"]);
        let lines: Vec<&str> = after.stdout.lines().collect();
        assert!(lines[0].ends_with("(not installed)"), "{}", after.stdout);
        assert!(lines[1].ends_with("(installed)"), "{}", after.stdout);

        let only = s.tether(&["path", "--claude", "--project", "."]);
        assert_eq!(only.stdout.lines().count(), 1, "{}", only.stdout);
        assert!(
            only.stdout.contains(&s.project().display().to_string()),
            "{}",
            only.stdout
        );
    }

    #[test]
    fn mistakes_are_usage_errors() {
        let s = Scratch::with_agents("usage", true, true);
        for args in [
            vec![],
            vec!["fly"],
            vec!["install", "extra"],
            vec!["uninstall", "--force"],
            vec!["show", "--force"],
            vec!["install", "--wat"],
            vec!["install", "--project"],
        ] {
            let ran = s.tether(&args);
            assert_eq!(ran.code, 2, "{args:?}: {}", ran.stderr);
            assert!(ran.stdout.is_empty(), "{args:?}");
        }
        assert_eq!(names_in(&s.home()), [".claude", ".codex"]);
    }

    #[test]
    fn help_describes_each_action() {
        let s = Scratch::new("help");
        let page = s.tether(&["--help"]);
        assert_eq!(page.code, 0, "{}", page.stderr);
        for needle in [
            "install",
            "uninstall",
            "show",
            "path",
            "--claude",
            "--codex",
            "--project <dir>",
            "--force",
            "Example:",
        ] {
            assert!(page.stdout.contains(needle), "{needle}\n{}", page.stdout);
        }
        // The connection options mean nothing here and are not offered.
        assert!(!page.stdout.contains("--timeout") && !page.stdout.contains("--device"));
        let overview = s.raw(&["--help"]);
        assert!(
            overview.stdout.contains("Agent setup:"),
            "{}",
            overview.stdout
        );
        assert!(
            overview.stdout.contains("tether skill install"),
            "{}",
            overview.stdout
        );
    }
}

/// An `open` stub that leaves a marker file when anything runs it.
fn open_stub(folder: &Path) -> (PathBuf, PathBuf) {
    std::fs::create_dir_all(folder).unwrap();
    let marker = folder.join("opened");
    let stub = folder.join("open-stub");
    std::fs::write(
        &stub,
        format!("#!/bin/sh\necho \"$@\" > '{}'\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    (stub, marker)
}

#[test]
fn logs_and_mcp_never_start_tether_even_when_launching_is_allowed() {
    let socket = tether_scratch::socket_path("cli");
    let folder = socket.parent().unwrap().to_path_buf();
    let (stub, marker) = open_stub(&folder);
    let allow = [
        ("TETHER_MCP_NO_LAUNCH", ""),
        ("TETHER_MCP_OPEN_COMMAND", stub.to_str().unwrap()),
    ];

    let ran = run(&socket, &["logs", "--last", "5"], &allow);
    assert_eq!(ran.code, 3, "{}", ran.stderr);

    // A state file from this test process, so `mcp` reads it and not Tether's preference.
    write_state(&socket, &ServerState::current(ServerSwitch::Off)).unwrap();
    let ran = run(&socket, &["mcp"], &allow);
    assert_eq!(ran.code, 3, "{}", ran.stderr);
    assert!(
        ran.stdout.contains("with its MCP server off"),
        "{}",
        ran.stdout
    );
    assert!(
        ran.stdout
            .contains(&format!("Socket: {}", socket.display()))
    );

    write_state(&socket, &ServerState::current(ServerSwitch::On)).unwrap();
    let ran = run(&socket, &["mcp", "status", "--json"], &allow);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let report = ran.json();
    assert_eq!(report["state"], "on");
    assert_eq!(report["pid"], json!(std::process::id()));

    assert!(!marker.exists(), "something ran open");
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn window_commands_reach_the_window() {
    use tether_core::window::WindowAction;
    use tether_core::window::fake::FakeWindowHost;

    let window = Arc::new(FakeWindowHost::default());
    let host = window.clone();
    let world = World::start_with(ApprovalDecision::Deny, move |h| h.window = Some(host));

    let ran = world.tether(&["devices", "select", "Fake iPad"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(ran.stdout.trim(), "Did selectDevice for FAKE-IPAD.");
    for (verb, action) in [
        ("start", WindowAction::StartMirroring),
        ("reconnect", WindowAction::ReconnectMirroring),
        ("stop", WindowAction::StopMirroring),
    ] {
        let ran = world.tether(&["mirror", verb]);
        assert_eq!(ran.code, 0, "{verb}: {}", ran.stderr);
        assert_eq!(
            ran.stdout.trim(),
            format!("Did {} for FAKE-IPHONE.", action.as_str())
        );
    }
    let ran = world.tether(&["devices", "remove", "Fake iPad"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);

    assert_eq!(
        window.calls(),
        [
            (WindowAction::SelectDevice, "FAKE-IPAD".to_owned()),
            (WindowAction::StartMirroring, "FAKE-IPHONE".to_owned()),
            (WindowAction::ReconnectMirroring, "FAKE-IPHONE".to_owned()),
            (WindowAction::StopMirroring, "FAKE-IPHONE".to_owned()),
            (WindowAction::RemoveFromList, "FAKE-IPAD".to_owned()),
        ]
    );
}

/// Answers every question the same way and counts them.
struct CountingApprovals {
    decision: ApprovalDecision,
    asked: std::sync::Mutex<Vec<(String, bool)>>,
}

#[async_trait]
impl tether_core::host::ApprovalProvider for CountingApprovals {
    async fn decide(&self, request: tether_core::host::ApprovalRequest) -> ApprovalDecision {
        self.asked
            .lock()
            .unwrap()
            .push((request.tool, request.erases_data));
        self.decision
    }
}

#[test]
fn unpair_asks_for_approval_and_reaches_the_window() {
    use tether_core::window::WindowAction;
    use tether_core::window::fake::FakeWindowHost;

    let window = Arc::new(FakeWindowHost::default());
    let approvals = Arc::new(CountingApprovals {
        decision: ApprovalDecision::AllowOnce,
        asked: Default::default(),
    });
    let (host, counted) = (window.clone(), approvals.clone());
    let world = World::start_with(ApprovalDecision::AllowOnce, move |h| {
        h.window = Some(host);
        h.approvals = counted;
    });
    let ran = world.tether(&["devices", "unpair", "Fake Phone"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(ran.stdout.trim(), "Did unpairDevice for FAKE-PHONE.");
    assert_eq!(
        *approvals.asked.lock().unwrap(),
        [("unpair_device".to_owned(), true)]
    );
    assert_eq!(
        window.calls(),
        [(WindowAction::UnpairDevice, "FAKE-PHONE".to_owned())]
    );
}

#[test]
fn settings_and_diagnostics_commands_reach_the_app() {
    use tether_core::app_host::fake::FakeAppHost;

    let app = Arc::new(FakeAppHost::default());
    let host = app.clone();
    // The world declines every approval, so a change must be asked for and fail with exit 4.
    let world = World::start_with(ApprovalDecision::Deny, move |h| h.app = Some(host));

    let ran = world.tether(&["settings"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(ran.stdout.contains("\"appearance\""), "{}", ran.stdout);
    assert!(
        ran.stdout.contains("only_the_person_changes"),
        "{}",
        ran.stdout
    );

    let ran = world.tether(&["settings", "set", "appearance", "dark"]);
    assert_eq!(ran.code, 4, "{}{}", ran.stdout, ran.stderr);
    assert!(app.changes().is_empty());

    // Diagnostics need no approval; the default folder is the scratch downloads folder.
    let ran = world.tether(&["diagnostics"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(
        ran.stdout.contains("Wrote Tether's diagnostics to"),
        "{}",
        ran.stdout
    );
    let ran = world.tether(&["diagnostics", "--output", "reports"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let exports = app.exports();
    assert_eq!(exports.len(), 2);
    assert!(exports[1].ends_with("/reports"), "{exports:?}");
    assert!(world.folder().join("reports").is_dir());
}

// MARK: Remote control in a browser

#[test]
fn remote_browser_prints_the_links_and_the_forward() {
    use tether_core::browser_host::fake::FakeBrowserHost;

    let browser = Arc::new(FakeBrowserHost::default());
    let host = browser.clone();
    let world = World::start_with(ApprovalDecision::AllowOnce, move |h| {
        h.browser = Some(host);
    });
    let ran = world.tether(&["remote", "browser"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(
        ran.stdout
            .starts_with("Link:      http://localhost:48632/#pair=428913\n"),
        "{}",
        ran.stdout
    );
    assert!(
        ran.stdout
            .contains("ssh -L 48632:localhost:48632 <this Mac>"),
        "{}",
        ran.stdout
    );
    assert!(ran.stdout.contains("Code:      428913"), "{}", ran.stdout);
    assert!(ran.stderr.contains("Asking for approval"), "{}", ran.stderr);

    // --json: the same data as one object, not the MCP result around it.
    let value = world
        .tether(&[
            "remote",
            "browser",
            "--network",
            "--allow-host",
            "mac.example.ts.net",
            "--json",
        ])
        .json();
    assert_eq!(value["code"], "428913");
    assert_eq!(
        value["links"]["network"][0],
        "https://test-mac.local:48634/#pair=428913"
    );
    assert_eq!(value["certificate_fingerprint"], "AB CD EF 01");
    assert_eq!(value["allowed_hosts"], json!(["mac.example.ts.net"]));
    assert!(value.get("content").is_none());
    assert_eq!(browser.requests().len(), 2);
    assert!(browser.requests()[1].network);

    // --tailscale: the tailnet links, the MagicDNS name first.
    let ran = world.tether(&["remote", "browser", "--tailscale"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(
        ran.stdout.contains(
            "Tailscale: https://test-mac.example-tailnet.ts.net:48634/#pair=428913\n           https://100.64.0.5:48634/#pair=428913\n"
        ),
        "{}",
        ran.stdout
    );
    assert!(browser.requests()[2].tailscale && !browser.requests()[2].network);
}

#[test]
fn remote_browser_declined_failed_missing_or_unreachable_says_why() {
    use tether_core::browser_host::fake::FakeBrowserHost;

    let browser = Arc::new(FakeBrowserHost::default());
    let host = browser.clone();
    let declining = World::start_with(ApprovalDecision::Deny, move |h| h.browser = Some(host));
    let ran = declining.tether(&["remote", "browser"]);
    assert_eq!(ran.code, 4, "{}{}", ran.stdout, ran.stderr);
    assert!(browser.requests().is_empty());

    let refusing = Arc::new(FakeBrowserHost::default());
    refusing.refuse("The page's port 48632 is in use by another program.");
    let host = refusing.clone();
    let failing = World::start_with(ApprovalDecision::AllowOnce, move |h| {
        h.browser = Some(host);
    });
    let ran = failing.tether(&["remote", "browser"]);
    assert_eq!(ran.code, 1);
    assert!(
        ran.stderr.contains("in use by another program"),
        "{}",
        ran.stderr
    );

    // A Tether without browser access does not offer the tool.
    let without = allow();
    let ran = without.tether(&["remote", "browser"]);
    assert_eq!(ran.code, 5, "{}", ran.stderr);
    assert!(
        ran.stderr.contains("start_browser_pairing"),
        "{}",
        ran.stderr
    );

    // No Tether at all: exit 3 and what to start, even with launching allowed.
    let socket = tether_scratch::socket_path("cli");
    let ran = run(
        &socket,
        &["remote", "browser"],
        &[("TETHER_MCP_NO_LAUNCH", "")],
    );
    assert_eq!(ran.code, 3, "{}", ran.stderr);
    assert!(
        ran.stderr.contains("tether headless --remote-browser"),
        "{}",
        ran.stderr
    );
    let _ = std::fs::remove_dir_all(socket.parent().unwrap());
}

#[test]
fn cloning_and_erasing_simulators_use_the_copy_id_and_respect_denials() {
    let world = allow();
    let cloned = world.tether(&["sim-clone", "Fake iPad", "Test Copy"]);
    assert_eq!(cloned.code, 0, "{}", cloned.stderr);
    let id = tether_core::tools::simulators::created_simulator_id(&cloned.stdout).unwrap();
    assert_ne!(id, "FAKE-IPAD");
    let erased = world.tether(&["sim-erase", "Test Copy"]);
    assert_eq!(erased.code, 0, "{}", erased.stderr);
    assert_eq!(world.backend.wiped(), [id]);
    assert!(world.backend.deleted().is_empty());

    let refused = World::start(ApprovalDecision::Deny);
    let result = refused.tether(&["sim-erase", "FAKE-IPAD"]);
    assert_eq!(result.code, 4, "{}", result.stderr);
    assert!(refused.backend.wiped().is_empty());
}

// MARK: Temporary simulators

/// Waits a moment for `check`: the server deletes a closed connection's simulators in the
/// background.
fn within_a_moment(mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    check()
}

#[test]
fn a_temporary_simulator_is_deleted_when_the_connection_that_made_it_closes() {
    let world = World::start(ApprovalDecision::Deny);
    let ran = world.tether(&[
        "call",
        "create_simulator",
        "name=TetherTest-Cli-Temp",
        "model=iPhone 17",
        "temporary=true",
    ]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(ran.stdout.contains("temporary"), "{}", ran.stdout);
    assert_eq!(world.backend.created_temporary(), ["FAKE-CREATED-1"]);
    // The command is over, so its connection is closed, and Tether deletes the simulator.
    assert!(
        within_a_moment(|| world.backend.deleted() == ["FAKE-CREATED-1"]),
        "{:?}",
        world.backend.deleted()
    );

    // One that was not made as temporary stays.
    let ran = world.tether(&[
        "call",
        "create_simulator",
        "name=TetherTest-Cli-Plain",
        "model=iPhone 17",
    ]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(world.backend.deleted(), ["FAKE-CREATED-1"]);
}

#[test]
fn simulator_run_makes_boots_runs_and_deletes_a_temporary_simulator() {
    // Approvals are denied: deleting its own temporary simulator must not ask.
    let world = World::start(ApprovalDecision::Deny);
    let ran = world.tether(&[
        "simulator",
        "run",
        "--model",
        "iPhone 17 Pro",
        "--os",
        "26.3",
        "--name",
        "TetherTest-Run",
        "--",
        "/bin/sh",
        "-c",
        "echo \"device=$TETHER_DEVICE\"",
    ]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(ran.stdout, "device=FAKE-CREATED-1\n");
    assert_eq!(
        world.backend.created(),
        [(
            "TetherTest-Run".to_owned(),
            "iPhone 17 Pro".to_owned(),
            Some("26.3".to_owned())
        )]
    );
    assert_eq!(world.backend.created_temporary(), ["FAKE-CREATED-1"]);
    assert_eq!(world.backend.deleted(), ["FAKE-CREATED-1"]);
}

#[test]
fn simulator_run_uses_a_default_model_and_name_when_given_neither() {
    let world = World::start(ApprovalDecision::Deny);
    let ran = world.tether(&["simulator", "run", "--", "/usr/bin/true"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let created = world.backend.created();
    assert_eq!(created.len(), 1);
    assert!(created[0].0.starts_with("tether-run-"), "{created:?}");
    assert_eq!(created[0].1, "iPhone 17 Pro");
    assert_eq!(created[0].2, None);
}

#[test]
fn simulator_run_keep_leaves_the_simulator_and_prints_its_id() {
    let world = World::start(ApprovalDecision::Deny);
    let ran = world.tether(&[
        "simulator",
        "run",
        "--keep",
        "--name",
        "TetherTest-Keep",
        "--",
        "/bin/sh",
        "-c",
        "echo ran",
    ]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(ran.stdout, "ran\nFAKE-CREATED-1\n");
    // Kept means not temporary: it outlives the connection.
    assert!(world.backend.created_temporary().is_empty());
    std::thread::sleep(Duration::from_millis(200));
    assert!(world.backend.deleted().is_empty());
    let devices = world.tether(&["devices"]);
    assert!(
        devices.stdout.contains("TetherTest-Keep"),
        "{}",
        devices.stdout
    );
}

#[test]
fn simulator_run_passes_a_terminate_signal_to_the_command_and_still_deletes() {
    let world = World::start(ApprovalDecision::Deny);
    let ready = world.folder().join("ready");
    let mut command = Command::new(env!("CARGO_BIN_EXE_tether"));
    command
        .args(["simulator", "run", "--", "/bin/sh", "-c"])
        .arg(format!(
            "trap 'exit 42' TERM; echo up > '{}'; while :; do sleep 0.05; done",
            ready.display()
        ))
        .current_dir(world.folder())
        .env("TETHER_MCP_SOCKET", &world.socket)
        .env("TETHER_MCP_NO_LAUNCH", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command.spawn().unwrap();
    assert!(
        within_a_moment(|| ready.exists()),
        "the command never started"
    );
    // Our own child, by the process id we got when we started it.
    let status = Command::new("/bin/kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(status.success());
    let outcome = child.wait().unwrap();
    assert_eq!(outcome.code(), Some(42));
    assert_eq!(world.backend.deleted(), ["FAKE-CREATED-1"]);
}

#[test]
fn the_device_environment_variable_narrows_saved_reviews_and_a_gone_device_needs_no_after() {
    let world = allow();
    let note = r#"{"notes":[{"text":"Move the button","shapes":[{"kind":"rect","frame":{"x":20,"y":100,"width":120,"height":30}}]}]}"#;
    let saved = world.tether(&["call", "save_review", "--args", note]);
    assert_eq!(saved.code, 0, "{}", saved.stderr);

    // Another device in $TETHER_DEVICE neither shows nor resolves the review, as --device would.
    let elsewhere = [("TETHER_DEVICE", "FAKE-IPAD")];
    for id in ["r1", "latest"] {
        let shown = run(
            &world.socket,
            &["review", "show", id, "--no-images"],
            &elsewhere,
        );
        assert_ne!(shown.code, 0, "{}", shown.stdout);
        assert!(
            !shown.stdout.contains("Move the button"),
            "{}",
            shown.stdout
        );
    }
    let resolved = run(
        &world.socket,
        &["review", "resolve", "r1", "1", "Done"],
        &elsewhere,
    );
    assert_ne!(resolved.code, 0, "{}", resolved.stdout);
    let own = [("TETHER_DEVICE", "FAKE-IPHONE")];
    let shown = run(
        &world.socket,
        &["review", "show", "r1", "--no-images"],
        &own,
    );
    assert_eq!(shown.code, 0, "{}", shown.stderr);
    assert!(shown.stdout.contains("Move the button"), "{}", shown.stdout);

    // Once its device is gone, a capturing resolve says what to do instead, and --no-after works.
    world.backend.set_devices(vec![]);
    let gone = world.tether(&["review", "resolve", "r1", "1", "Done"]);
    assert_ne!(gone.code, 0, "{}", gone.stdout);
    let said = format!("{}{}", gone.stdout, gone.stderr);
    assert!(said.contains("--no-after"), "{said}");
    let filtered = ["review", "resolve", "r1", "1", "Done", "--no-after"];
    let wrong = run(&world.socket, &filtered, &elsewhere);
    assert_ne!(wrong.code, 0, "{}", wrong.stdout);
    let explicit = world.tether(&[
        "review",
        "resolve",
        "r1",
        "1",
        "Done",
        "--no-after",
        "--device",
        "FAKE-IPHONE",
    ]);
    assert_eq!(explicit.code, 0, "{}", explicit.stderr);
    let via_env = run(
        &world.socket,
        &["review", "resolve", "latest", "1", "Help", "--needs-user"],
        &own,
    );
    assert_eq!(via_env.code, 0, "{}", via_env.stderr);
    let plain = world.tether(&["review", "resolve", "r1", "1", "Done", "--no-after"]);
    assert_eq!(plain.code, 0, "{}", plain.stderr);
}

#[test]
fn the_device_environment_variable_stands_in_for_the_device_argument() {
    let world = allow();
    // Not given and not set: the only booted device is used, as before.
    let ran = world.tether(&["tap", "--x", "10", "--y", "20"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    assert!(
        phone
            .touches()
            .iter()
            .any(|(_, p)| p.x == 10.0 && p.y == 20.0)
    );

    // Set: that device, which the iPad is not booted for, so the command says why.
    let ran = run(
        &world.socket,
        &["tap", "--x", "30", "--y", "40"],
        &[("TETHER_DEVICE", "FAKE-IPAD")],
    );
    assert_ne!(ran.code, 0, "{}", ran.stdout);
    assert!(
        !phone.touches().iter().any(|(_, p)| p.x == 30.0),
        "the tap went to the phone"
    );

    // An argument beats the variable.
    let ran = run(
        &world.socket,
        &["tap", "--x", "50", "--y", "60", "--device", "FAKE-IPHONE"],
        &[("TETHER_DEVICE", "FAKE-IPAD")],
    );
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(
        phone
            .touches()
            .iter()
            .any(|(_, p)| p.x == 50.0 && p.y == 60.0)
    );
}

fn started(id: &str, used_by: Option<&str>) -> RunningDevice {
    RunningDevice {
        id: id.into(),
        name: format!("Test {id}"),
        os: "iOS 26.3".into(),
        registration: Some(format!("start of {id}")),
        used_by: used_by.map(str::to_owned),
        use_id: used_by.map(|_| format!("use of {id}")),
    }
}

/// The test process has no terminal, so without `--yes` nobody is asked and nothing stops.
#[test]
fn shutting_down_everything_needs_a_yes_and_leaves_what_is_in_use() {
    let world = allow();
    let old = world.tether(&["shutdown", "--all", "--yes"]);
    assert_eq!(old.code, 5, "{}", old.stderr);
    *world.backend.running.lock().unwrap() = Some(vec![
        started("FAKE-IPHONE", None),
        started("FAKE-IPAD", Some("held by an agent")),
        RunningDevice {
            registration: None,
            ..started("FAKE-PHONE", None)
        },
    ]);
    for arguments in [
        &["shutdown", "--all"][..],
        &["shutdown", "--all", "--include-held"],
    ] {
        let ran = world.tether(arguments);
        assert_eq!(ran.code, 7, "{}", ran.stderr);
        assert!(
            ran.stderr.contains("nothing was shut down"),
            "{}",
            ran.stderr
        );
    }
    for arguments in [
        &["shutdown", "--all", "FAKE-IPAD"][..],
        &["shutdown", "--all", "--yes", "--include-held"],
        &["shutdown", "--yes", "FAKE-IPAD"],
        &["shutdown", "--include-held", "FAKE-IPAD"],
    ] {
        let ran = world.tether(arguments);
        assert_eq!(ran.code, 2, "{arguments:?}: {}", ran.stderr);
    }
    assert!(world.backend.power().is_empty());

    let ran = world.tether(&["shutdown", "--all", "--yes", "--json"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let report: Value = serde_json::from_str(&ran.stdout).unwrap();
    assert_eq!(report["shut_down"][0]["id"], "FAKE-IPHONE");
    assert_eq!(report["skipped"][0]["used_by"], "held by an agent");
    assert_eq!(report["not_started_here"][0]["id"], "FAKE-PHONE");
    assert_eq!(world.backend.power(), ["stop FAKE-IPHONE"]);
}

const TOKEN: &str = "test-token";

fn http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (String, String) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    )
    .unwrap();
    for (key, value) in headers {
        write!(stream, "{key}: {value}\r\n").unwrap();
    }
    write!(stream, "\r\n{body}").unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    (head.to_owned(), body.to_owned())
}

#[test]
fn the_bridge_checks_every_route_and_forwards_json_rpc_to_the_socket() {
    let world = allow();
    let addr = world.bridge();
    assert!(addr.ip().is_loopback());
    for path in ["/health", "/health?token=test-token", "/mcp", "/other"] {
        let method = if path == "/mcp" { "POST" } else { "GET" };
        let (head, _) = http(addr, method, path, &[], "");
        assert!(head.starts_with("HTTP/1.1 401"), "{head}");
        assert!(head.to_lowercase().contains("www-authenticate: bearer"));
    }
    let auth = [("Authorization", "Bearer test-token")];
    let (head, body) = http(addr, "GET", "/health", &auth, "");
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        json!({"status": "ok"})
    );

    let initialize = json!({"jsonrpc": "2.0", "id": "init", "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "HTTP test", "version": "1"}
    }});
    let (head, body) = http(addr, "POST", "/mcp", &auth, &initialize.to_string());
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let response: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(response["id"], "init");
    assert_eq!(response["result"]["serverInfo"]["name"], "tether");
    let session = head
        .lines()
        .find_map(|line| line.strip_prefix("mcp-session-id: "))
        .unwrap();
    let headers = [auth[0], ("Mcp-Session-Id", session)];
    let (head, _) = http(
        addr,
        "POST",
        "/mcp",
        &headers,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    );
    assert!(head.starts_with("HTTP/1.1 202"), "{head}");
    let (head, body) = http(
        addr,
        "POST",
        "/mcp",
        &headers,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    );
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let response: Value = serde_json::from_str(&body).unwrap();
    assert!(
        response["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "list_devices")
    );
    // Everyone's devices are the person's at the Mac to shut down, not a remote client's.
    *world.backend.running.lock().unwrap() = Some(vec![started("FAKE-IPHONE", None)]);
    for method in tether_core::server::LOCAL_METHODS {
        let request = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": {
            "id": "FAKE-IPHONE", "registration": "start of FAKE-IPHONE", "use_id": "use of FAKE-IPHONE"
        }});
        let (head, body) = http(addr, "POST", "/mcp", &headers, &request.to_string());
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let response: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(response["id"], 7);
        assert_eq!(response["error"]["code"], -32601);
    }
    assert_eq!(
        world
            .backend
            .running
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .len(),
        1
    );
    let (head, _) = http(addr, "DELETE", "/mcp", &headers, "");
    assert!(head.starts_with("HTTP/1.1 204"), "{head}");
    let (head, _) = http(
        addr,
        "POST",
        "/mcp",
        &headers,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
    );
    assert!(head.starts_with("HTTP/1.1 404"), "{head}");
}

#[test]
fn ten_wrong_http_tokens_lock_out_the_loopback_bucket() {
    let world = allow();
    let addr = world.bridge();
    for _ in 0..10 {
        let (head, _) = http(
            addr,
            "GET",
            "/health",
            &[("Authorization", "Bearer wrong")],
            "",
        );
        assert!(head.starts_with("HTTP/1.1 401"), "{head}");
    }
    for token in ["Bearer wrong", "Bearer test-token"] {
        let (head, _) = http(addr, "GET", "/health", &[("Authorization", token)], "");
        assert!(head.starts_with("HTTP/1.1 429"), "{head}");
        assert!(head.contains("retry-after: 60"), "{head}");
    }
}

#[test]
fn connect_saves_only_the_validated_url_and_selects_targets_in_order() {
    let world = allow();
    let url = format!("http://{}", world.bridge());
    let profile = world.folder().join("config/tether/remote.json");
    let token_env = [("TETHER_AUTH_TOKEN", TOKEN)];
    assert_eq!(
        world.tether(&["connect", "--json"]).json(),
        json!({"url": null})
    );

    let missing = world.tether(&["connect", &url]);
    assert_eq!(missing.code, 2, "{}", missing.stderr);
    let wrong = world.tether(&["connect", &url, "--auth-token", "wrong"]);
    assert_eq!(wrong.code, 3, "{}", wrong.stderr);
    assert!(wrong.stderr.contains("401"));
    assert!(!profile.exists());

    let saved = world.tether(&[
        "connect",
        &format!("{url}/"),
        "--auth-token",
        TOKEN,
        "--json",
    ]);
    assert_eq!(saved.code, 0, "{}", saved.stderr);
    assert_eq!(saved.json(), json!({"url": url}));
    assert_eq!(
        std::fs::metadata(&profile).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let contents = std::fs::read_to_string(&profile).unwrap();
    assert!(!contents.contains(TOKEN));
    assert_eq!(
        serde_json::from_str::<Value>(&contents).unwrap(),
        json!({"url": url})
    );
    assert_eq!(world.tether(&["connect"]).stdout.trim(), url);
    assert_eq!(
        world.tether(&["devices"]).code,
        2,
        "the token must be supplied again"
    );

    let from_profile = run(&world.socket, &["status", "--json"], &token_env);
    assert_eq!(from_profile.json()["url"], url);
    let other_url = format!("http://{}", world.bridge());
    let from_env = run(
        &world.socket,
        &["status", "--json"],
        &[token_env[0], ("TETHER_URL", &other_url)],
    );
    assert_eq!(from_env.json()["url"], other_url);
    let from_flag = run(
        &world.socket,
        &["--url", &url, "status", "--json", "--auth-token", TOKEN],
        &[("TETHER_URL", &other_url), ("TETHER_AUTH_TOKEN", "wrong")],
    );
    assert_eq!(from_flag.json()["url"], url);
    // A named socket is a Tether on this Mac: neither the variable nor the saved connection may
    // send the command to another one. Only an address given with it does.
    let socket = world.socket.to_str().unwrap();
    for extra in [&[][..], &[token_env[0], ("TETHER_URL", &other_url)]] {
        let named = run(
            &world.socket,
            &["--socket", socket, "status", "--json"],
            extra,
        );
        assert_eq!(named.code, 0, "{}", named.stderr);
        assert_eq!(named.json()["socket"], socket);
        assert_eq!(named.json()["url"], Value::Null);
        let devices = run(&world.socket, &["--socket", socket, "devices"], extra);
        assert_eq!(devices.code, 0, "{}", devices.stderr);
    }
    let both = run(
        &world.socket,
        &["--socket", socket, "--url", &url, "status", "--json"],
        &token_env,
    );
    assert_eq!(both.json()["url"], url);

    let invalid = world.tether(&[
        "connect",
        "https://example.com/?token=secret",
        "--auth-token",
        TOKEN,
    ]);
    assert_eq!(invalid.code, 2, "{}", invalid.stderr);
    assert_eq!(std::fs::read_to_string(&profile).unwrap(), contents);
    assert_eq!(
        world.tether(&["disconnect", "--json"]).json(),
        json!({"url": null})
    );
    assert_eq!(world.tether(&["disconnect"]).code, 0);
    assert!(!profile.exists());
    assert_eq!(
        world.tether(&["status", "--json"]).json()["socket"],
        world.socket.to_str().unwrap()
    );
}

#[test]
fn ordinary_commands_work_remotely_without_a_local_socket() {
    let world = allow();
    let url = format!("http://{}", world.bridge());
    let socket = world.folder().join("missing.sock");
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    phone.set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("Button", Rect::new(20.0, 100.0, 150.0, 30.0))
                .label("Open")
                .identifier("action"),
        ]),
    );
    let remote = |args: &[&str]| {
        run(
            &socket,
            args,
            &[("TETHER_URL", &url), ("TETHER_AUTH_TOKEN", TOKEN)],
        )
    };
    let devices = remote(&["devices"]);
    assert_eq!(devices.code, 0, "{}", devices.stderr);
    assert!(devices.stdout.contains("Fake iPhone"), "{}", devices.stdout);
    let elements = remote(&["elements", "--refs"]);
    assert_eq!(elements.code, 0, "{}", elements.stderr);
    assert!(
        elements.stdout.contains("@e1 Button \"Open\""),
        "{}",
        elements.stdout
    );
    let tap = remote(&["tap", "@e1"]);
    assert_eq!(tap.code, 0, "{}", tap.stderr);
    assert!(tap.stdout.contains("Tapped @e1 \"Open\""));
    assert!(!phone.touches().is_empty());
    let shot = remote(&["screenshot", "-o", "remote.png"]);
    assert_eq!(shot.code, 0, "{}", shot.stderr);
    assert_eq!(
        std::fs::read(world.folder().join("remote.png")).unwrap(),
        TINY_PNG
    );
}

/// A foreground command that is stopped even when an assertion fails.
struct Foreground(Child);

impl Foreground {
    fn start(mut command: Command) -> (Self, std::sync::mpsc::Receiver<String>) {
        let mut child = command.stdout(Stdio::piped()).spawn().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        (Self(child), rx)
    }

    fn interrupt(&mut self) {
        // SAFETY: the PID belongs to the child we started above.
        assert_eq!(
            unsafe { libc::kill(self.0.id() as libc::pid_t, libc::SIGINT) },
            0
        );
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                assert!(status.success(), "{status}");
                return;
            }
            assert!(Instant::now() < until, "tunnel did not stop after SIGINT");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Foreground {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn fake_cloudflared(folder: &Path) {
    let script = folder.join("cloudflared");
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > tunnel-args\nprintf '%s\\n' \"$$\" > tunnel-pid\necho 'INF | https://test-quick.trycloudflare.com |' >&2\nexec /bin/sleep 60\n",
    ).unwrap();
    std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o700)).unwrap();
}

fn fake_tunnel_stopped(folder: &Path) {
    let pid: libc::pid_t = std::fs::read_to_string(folder.join("tunnel-pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 only checks whether the fake command is alive.
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

#[test]
fn tunnel_validates_its_origin_and_requires_the_local_mcp_server() {
    let world = allow();
    let missing = world.folder().join("missing.sock");
    assert_eq!(
        run(
            &missing,
            &["tunnel", "--public-origin", "https://example.com"],
            &[]
        )
        .code,
        3
    );
    let invalid = world.tether(&["tunnel", "--public-origin", "https://example.com/path"]);
    assert_eq!(invalid.code, 2);
    assert!(invalid.stderr.contains("--public-origin"));
    let missing_binary = run(
        &world.socket,
        &["tunnel"],
        &[("PATH", world.folder().to_str().unwrap())],
    );
    assert_eq!(missing_binary.code, 1);
    assert!(missing_binary.stderr.contains("brew install cloudflared"));
}

#[test]
fn tunnel_public_origin_skips_cloudflared_and_serves_until_interrupted() {
    let world = allow();
    let mut cmd = cli(
        &world.socket,
        &[
            "tunnel",
            "--public-origin",
            "https://EXAMPLE.COM:8443/",
            "--json",
        ],
    );
    cmd.env("PATH", world.folder());
    let (mut child, lines) = Foreground::start(cmd);
    let report: Value =
        serde_json::from_str(&lines.recv_timeout(Duration::from_secs(5)).unwrap()).unwrap();
    assert_eq!(report["public_url"], "https://example.com:8443");
    let url = report["local_url"].as_str().unwrap();
    let token = report["token"].as_str().unwrap();
    let generated =
        base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, token).unwrap();
    assert_eq!(generated.len(), 32);
    let addr = url.strip_prefix("http://").unwrap().parse().unwrap();
    let (head, _) = http(
        addr,
        "GET",
        "/health",
        &[("Authorization", &format!("Bearer {token}"))],
        "",
    );
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    child.interrupt();
    assert!(TcpStream::connect(addr).is_err());
}

#[test]
fn tunnel_starts_cloudflared_and_reaps_it_on_interrupt() {
    let world = allow();
    fake_cloudflared(world.folder());
    let mut cmd = cli(&world.socket, &["tunnel", "--auth-token", TOKEN]);
    cmd.env("PATH", world.folder());
    let (mut child, lines) = Foreground::start(cmd);
    let next = || lines.recv_timeout(Duration::from_secs(5)).unwrap();
    let local = next().strip_prefix("Local URL:  ").unwrap().to_owned();
    assert_eq!(next(), "Public URL: https://test-quick.trycloudflare.com");
    assert_eq!(next(), "Token:      test-token");
    assert_eq!(next(), "");
    assert_eq!(next(), "On the client machine:");
    assert_eq!(next(), "  export TETHER_AUTH_TOKEN='test-token'");
    assert_eq!(
        next(),
        "  tether connect 'https://test-quick.trycloudflare.com'"
    );
    assert_eq!(
        std::fs::read_to_string(world.folder().join("tunnel-args")).unwrap(),
        format!("tunnel\n--url\n{local}\n--no-autoupdate\n")
    );
    child.interrupt();
    fake_tunnel_stopped(world.folder());
}

#[test]
fn remote_browser_public_origin_allows_host_and_prints_public_link() {
    use tether_core::browser_host::fake::FakeBrowserHost;

    let browser = Arc::new(FakeBrowserHost::default());
    let host = browser.clone();
    let world = World::start_with(ApprovalDecision::AllowOnce, move |h| {
        h.browser = Some(host);
    });
    let ran = world.tether(&[
        "remote",
        "browser",
        "--public-origin",
        "https://SIM.EXAMPLE.COM:8443/",
    ]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(
        ran.stdout
            .contains("Public:    https://sim.example.com:8443/#pair=428913\n"),
        "{}",
        ran.stdout
    );
    assert_eq!(browser.requests()[0].allow_hosts, ["sim.example.com:8443"]);

    let json = world
        .tether(&[
            "remote",
            "browser",
            "--public-origin",
            "https://sim.example.com",
            "--json",
        ])
        .json();
    assert_eq!(json["public_url"], "https://sim.example.com/#pair=428913");
    assert_eq!(json["allowed_hosts"], json!(["sim.example.com"]));
}

#[test]
fn remote_browser_tunnel_allows_quick_host_and_reaps_cloudflared_on_interrupt() {
    use tether_core::browser_host::fake::FakeBrowserHost;

    let browser = Arc::new(FakeBrowserHost::default());
    let host = browser.clone();
    let world = World::start_with(ApprovalDecision::AllowOnce, move |h| {
        h.browser = Some(host);
    });
    fake_cloudflared(world.folder());

    let mut cmd = cli(&world.socket, &["remote", "browser", "--tunnel", "--json"]);
    cmd.env("PATH", world.folder());
    let (mut child, lines) = Foreground::start(cmd);
    let report: Value =
        serde_json::from_str(&lines.recv_timeout(Duration::from_secs(5)).unwrap()).unwrap();
    assert_eq!(
        report["public_url"],
        "https://test-quick.trycloudflare.com/#pair=428913"
    );
    assert_eq!(
        report["allowed_hosts"],
        json!(["test-quick.trycloudflare.com"])
    );
    assert_eq!(
        browser.requests()[0].allow_hosts,
        ["test-quick.trycloudflare.com"]
    );
    let args = std::fs::read_to_string(world.folder().join("tunnel-args")).unwrap();
    assert!(
        args.starts_with("tunnel\n--url\nhttp://127.0.0.1:"),
        "{args}"
    );
    child.interrupt();
    fake_tunnel_stopped(world.folder());
}

#[test]
fn remote_browser_tunnel_reaps_cloudflared_when_declined() {
    use tether_core::browser_host::fake::FakeBrowserHost;

    let browser = Arc::new(FakeBrowserHost::default());
    let host = browser.clone();
    let world = World::start_with(ApprovalDecision::Deny, move |h| {
        h.browser = Some(host);
    });
    fake_cloudflared(world.folder());

    let ran = run(
        &world.socket,
        &["remote", "browser", "--tunnel"],
        &[("PATH", world.folder().to_str().unwrap())],
    );
    assert_eq!(ran.code, 4, "{}{}", ran.stdout, ran.stderr);
    fake_tunnel_stopped(world.folder());
}

#[test]
fn offline_recording_inspection_forwards_args_and_exit_without_a_server() {
    let socket = tether_scratch::socket_path("inspect-test");
    let scratch = socket.parent().unwrap();
    std::fs::create_dir(scratch).unwrap();
    let helper = scratch.join("mock inspect");
    std::fs::write(
        &helper,
        "#!/bin/sh\nprintf '<%s>\\n' \"$@\"\nprintf 'helper error\\n' >&2\nexit 37\n",
    )
    .unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    for args in [
        vec![
            "frame",
            "my movie.mov",
            "--at",
            "1.25",
            "--output",
            "my frame.png",
            "--index",
            "my index.jsonl",
            "--json",
        ],
        vec![
            "diff",
            "my movie.mov",
            "--from",
            "1",
            "--to",
            "2",
            "--threshold",
            "7",
        ],
        vec!["changes", "my movie.mov", "--from", "-0.2", "--json"],
    ] {
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_tether"))
            .current_dir(scratch)
            .env("TETHER_RECORDING_INSPECT", &helper)
            .arg("record")
            .args(&args)
            .output()
            .unwrap();
        let expected: String = args.iter().map(|arg| format!("<{arg}>\n")).collect();
        assert_eq!(result.status.code(), Some(37));
        assert_eq!(result.stdout, expected.as_bytes());
        assert_eq!(result.stderr, b"helper error\n");
    }
    std::fs::remove_dir_all(scratch).unwrap();
}

#[test]
fn rolling_buffer_cli_forwards_options_and_uses_no_approval() {
    let world = World::start(ApprovalDecision::Deny);
    let ran = world.tether(&[
        "buffer",
        "start",
        "--seconds",
        "15.5",
        "--fps",
        "3",
        "--quality",
        "0.7",
        "--json",
    ]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let response: Value =
        serde_json::from_str(ran.json()["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(response["tool"], "buffer_start");
    assert_eq!(
        response["arguments"],
        json!({"seconds": 15.5, "fps": 3, "jpeg_quality": 0.7})
    );
    let ran = world.tether(&[
        "buffer",
        "list",
        "--from",
        "500",
        "--to",
        "10",
        "--changed-only",
        "--json",
    ]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let response: Value =
        serde_json::from_str(ran.json()["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        response["arguments"],
        json!({"from_ms": 500.0, "to_ms": 10.0, "changed_only": true})
    );
}

#[test]
fn serve_launches_standalone_daemon_without_mac_app() {
    let scratch = tether_scratch::socket_path("serve");
    let dir = scratch.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    let fake_daemon = dir.join("tether-daemon");
    let args_file = dir.join("daemon-args");
    std::fs::write(
        &fake_daemon,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\n",
            args_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake_daemon, std::fs::Permissions::from_mode(0o755)).unwrap();

    let ran = run(
        &scratch,
        &[
            "serve",
            "--no-web",
            "--demo",
            "--detached",
            "--allow",
            "open_url",
        ],
        &[("TETHER_DAEMON", fake_daemon.to_str().unwrap())],
    );
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let recorded = std::fs::read_to_string(&args_file).unwrap();
    assert_eq!(
        recorded,
        format!(
            "--socket\n{}\n--allow\nopen_url\n--demo\n--detached\n",
            scratch.display()
        )
    );

    let ran = run(
        &scratch,
        &["serve", "--demo"],
        &[("TETHER_DAEMON", fake_daemon.to_str().unwrap())],
    );
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(
        std::fs::read_to_string(&args_file)
            .unwrap()
            .ends_with("--demo\n--session-web-if-available\n")
    );

    // Default `tether serve` starts the paired browser UI too.
    let ran = run(
        &scratch,
        &["serve", "--demo", "--port", "48639"],
        &[("TETHER_DAEMON", fake_daemon.to_str().unwrap())],
    );
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let recorded = std::fs::read_to_string(&args_file).unwrap();
    assert_eq!(
        recorded,
        format!(
            "--socket\n{}\n--demo\n--web\n--session-pair\n--web-port\n48639\n",
            scratch.display()
        )
    );

    for web_args in [
        vec!["--web-root", dir.to_str().unwrap()],
        vec!["--web-api-only"],
    ] {
        let mut args = vec!["serve", "--demo"];
        args.extend(web_args.iter().copied());
        let ran = run(
            &scratch,
            &args,
            &[("TETHER_DAEMON", fake_daemon.to_str().unwrap())],
        );
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        let recorded = std::fs::read_to_string(&args_file).unwrap();
        assert!(recorded.ends_with(&format!("--web\n--session-pair\n{}\n", web_args.join("\n"))));
    }

    let ran = run(
        &scratch,
        &[
            "serve",
            "--android-only",
            "--boot-avd",
            "Pixel_9",
            "--boot-avd",
            "Pixel Tablet",
            "--no-web",
        ],
        &[("TETHER_DAEMON", fake_daemon.to_str().unwrap())],
    );
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let recorded = std::fs::read_to_string(&args_file).unwrap();
    assert!(recorded.ends_with("--android-only\n--boot-avd\nPixel_9\n--boot-avd\nPixel Tablet\n"));

    // `tether serve --tunnel` launches cloudflared, passes its host, prints Public link, and reaps both on Ctrl+C.
    let tunnel_daemon = dir.join("tether-daemon-tunnel");
    let tunnel_args_file = dir.join("daemon-tunnel-args");
    std::fs::write(
        &tunnel_daemon,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\necho 'Open http://localhost:48639/#pair=428913 to pair. Code 428913 expires at 2026-12-08T05:00:00Z.'\nwhile :; do /bin/sleep 60; done\n",
            tunnel_args_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&tunnel_daemon, std::fs::Permissions::from_mode(0o755)).unwrap();
    fake_cloudflared(dir);

    let mut cmd = cli(&scratch, &["serve", "--tunnel", "--port", "48639"]);
    cmd.env("TETHER_DAEMON", &tunnel_daemon);
    cmd.env("PATH", dir);
    let (mut child, lines) = Foreground::start(cmd);
    let first = lines.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(first.contains("#pair=428913"), "{first}");
    let second = lines.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(
        second,
        "Public:    https://test-quick.trycloudflare.com/#pair=428913"
    );
    let daemon_args = std::fs::read_to_string(&tunnel_args_file).unwrap();
    assert!(
        daemon_args.contains("--allow-host\ntest-quick.trycloudflare.com\n"),
        "{daemon_args}"
    );
    child.interrupt();
    fake_tunnel_stopped(dir);
    let _ = std::fs::remove_dir_all(dir);
}

/// Waits for a line of JSON output with this event, skipping others.
fn next_event(lines: &std::sync::mpsc::Receiver<String>, event: &str) -> Value {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let line = lines
            .recv_timeout(left)
            .unwrap_or_else(|_| panic!("no {event} event"));
        if let Ok(value) = serde_json::from_str::<Value>(&line)
            && value["event"] == event
        {
            return value;
        }
    }
}

#[test]
fn hub_serve_join_runs_a_hub_with_this_mac_and_stops_the_mac_first() {
    let socket = tether_scratch::socket_path("hub");
    let dir = socket.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&dir).unwrap();
    let state = dir.join("hub state");
    // A daemon that records how it was started, says whether the hub still answered when it
    // was asked to stop, and otherwise waits.
    let daemon = dir.join("tether-daemon");
    std::fs::write(
        &daemon,
        format!(
            r#"#!/bin/bash
out="{dir}"
printf '%s\n' "$@" > "$out/daemon-args"
if [[ -n "${{TETHER_HUB_TOKEN+set}}" ]]; then echo set > "$out/daemon-env"; else echo unset > "$out/daemon-env"; fi
previous=
for argument in "$@"; do
    [[ "$previous" == --hub ]] && hub="$argument"
    previous="$argument"
done
port="${{hub##*:}}"
stop() {{
    if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then echo up > "$out/hub-at-stop"; else echo down > "$out/hub-at-stop"; fi
    exit 0
}}
trap stop TERM
echo '{{"event":"hub_connecting"}}'
while :; do /bin/sleep 0.05; done
"#,
            dir = dir.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&daemon, std::fs::Permissions::from_mode(0o755)).unwrap();

    let start = || {
        let mut command = cli(
            &socket,
            &[
                "hub",
                "serve",
                "--join",
                "--name",
                "Test Mac",
                "--listen",
                "127.0.0.1:0",
                "--state-dir",
                state.to_str().unwrap(),
                "--json",
            ],
        );
        command
            .env("TETHER_DAEMON", &daemon)
            .env("TETHER_HUB_TOKEN", "thub_host_from_the_environment")
            .env_remove("TETHER_HUB_LISTEN")
            .env_remove("TETHER_HUB_PUBLIC_ORIGIN")
            .env_remove("TETHER_HUB_WEB_ROOT")
            .stderr(Stdio::null());
        Foreground::start(command)
    };

    let (mut child, lines) = start();
    let serving = next_event(&lines, "hub_serving");
    let listen = serving["listen"].as_str().unwrap().to_owned();
    let port = listen.rsplit(':').next().unwrap();
    assert_eq!(serving["address"], format!("http://localhost:{port}"));
    let this_mac = next_event(&lines, "hub_this_mac");
    assert_eq!(this_mac["name"], "Test Mac");
    assert_eq!(this_mac["added"], true);
    assert_eq!(
        this_mac["grants"],
        "Every member of the fleet can then pair a browser with this Mac without anyone at the Mac approving."
    );
    let token_file = state.join("this-mac.token");
    assert_eq!(this_mac["token_file"], token_file.to_str().unwrap());
    let invite = next_event(&lines, "hub_invite");
    assert_eq!(invite["name"], "First invite");
    let link = invite["link"].as_str().unwrap();
    assert!(
        link.starts_with(&format!("http://localhost:{port}/join#")),
        "{link}"
    );
    next_event(&lines, "hub_connecting");

    // The daemon joins over loopback with the token file, never the token, and without the
    // variable that could carry one.
    let arguments = std::fs::read_to_string(dir.join("daemon-args")).unwrap();
    assert!(
        arguments.contains(&format!(
            "--hub\nhttp://{listen}\n--hub-token-file\n{}\n",
            token_file.display()
        )),
        "{arguments}"
    );
    assert!(arguments.ends_with("--json\n"), "{arguments}");
    let token = std::fs::read_to_string(&token_file).unwrap();
    assert!(token.starts_with("thub_host_"));
    assert!(!arguments.contains(token.trim()));
    assert_eq!(
        std::fs::read_to_string(dir.join("daemon-env")).unwrap(),
        "unset\n"
    );
    let mode = std::fs::metadata(&token_file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    child.interrupt();
    assert_eq!(
        std::fs::read_to_string(dir.join("hub-at-stop")).unwrap(),
        "up\n",
        "the hub stopped before the Mac left it"
    );
    next_event(&lines, "hub_closed");
    assert!(
        TcpStream::connect(&listen).is_err(),
        "the hub still listens"
    );

    // The next run is the same Mac with the same token, and makes no second invite.
    let (mut child, lines) = start();
    let this_mac = next_event(&lines, "hub_this_mac");
    assert_eq!(this_mac["added"], false);
    assert_eq!(this_mac["name"], "Test Mac");
    loop {
        let line = lines.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(!line.contains("hub_invite"), "a second invite: {line}");
        if line.contains("hub_connecting") {
            break;
        }
    }
    assert_eq!(std::fs::read_to_string(&token_file).unwrap(), token);
    child.interrupt();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn review_cli_save_list_show_and_resolve() {
    let world = allow();

    let saved = world.tether(&[
        "review",
        "save",
        "--note",
        "Increase contrast on Reserve button",
        "--kind",
        "bug",
        "--title",
        "Booking",
    ]);
    assert_eq!(saved.code, 0, "{}", saved.stderr);
    assert!(saved.stdout.contains("Review r1"), "{}", saved.stdout);

    let listed = world.tether(&["review", "list", "--open", "--json"]);
    assert_eq!(listed.code, 0, "{}", listed.stderr);
    let parsed: Value =
        serde_json::from_str(listed.json()["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(parsed["reviews"][0]["id"], "r1");
    assert_eq!(parsed["reviews"][0]["openNotes"], 1);

    let shown = world.tether(&["review", "show", "latest", "--no-images"]);
    assert_eq!(shown.code, 0, "{}", shown.stderr);
    assert!(
        shown.stdout.contains("Increase contrast on Reserve button"),
        "{}",
        shown.stdout
    );

    let resolved = world.tether(&[
        "review",
        "resolve",
        "r1",
        "1",
        "Adjusted button foreground contrast",
    ]);
    assert_eq!(resolved.code, 0, "{}", resolved.stderr);
    assert!(
        resolved
            .stdout
            .contains("All notes in this review are now addressed."),
        "{}",
        resolved.stdout
    );
}

#[test]
fn nightly_link_uses_its_bundle_and_leaves_stable_installs_alone() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let contents = home.join("Tether Nightly.app/Contents");
    let binary = contents.join("Helpers/tether");
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_tether"), &binary).unwrap();
    std::fs::write(
        contents.join("Info.plist"),
        r#"<plist version="1.0"><dict>
            <key>CFBundleIdentifier</key><string>dev.tether.Tether.nightly</string>
            <key>CFBundleShortVersionString</key><string>0.10.0</string>
            <key>CFBundleVersion</key><string>42</string>
        </dict></plist>"#,
    )
    .unwrap();
    let link = home.join("tether-nightly");
    std::os::unix::fs::symlink(binary, &link).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(&link)
            .args(args)
            .env_clear()
            .env("HOME", home)
            .env("TETHER_MCP_SOCKET", home.join("private.sock"))
            .env("TETHER_MCP_NO_LAUNCH", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(
        run(&["--version"]).trim(),
        "tether-nightly 0.10.0-nightly.42"
    );
    let profile = home.join(".config/tether/remote.json");
    std::fs::create_dir_all(profile.parent().unwrap()).unwrap();
    std::fs::write(&profile, "stable").unwrap();
    run(&["disconnect"]);
    assert_eq!(std::fs::read_to_string(profile).unwrap(), "stable");

    let skills = home.join(".agents/skills");
    std::fs::create_dir_all(skills.join("tether")).unwrap();
    let stable = skills.join("tether/SKILL.md");
    std::fs::write(&stable, "stable").unwrap();
    run(&["skill", "install", "--codex"]);
    let skill = std::fs::read_to_string(skills.join("tether-nightly/SKILL.md")).unwrap();
    assert!(skill.contains("name: tether-nightly\n"));
    assert!(skill.contains("mcp__tether-nightly__"));
    assert!(skill.contains("tether-nightly devices"));
    run(&["skill", "uninstall", "--codex"]);
    assert_eq!(std::fs::read_to_string(stable).unwrap(), "stable");
}
