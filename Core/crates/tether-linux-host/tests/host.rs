//! The host as `tether serve` and an agent meet it: its own process, a socket and a made-up
//! launcher.
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct Host(Child);

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn daemon(root: &Path, path: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tether-linux-daemon"));
    command
        .env_clear()
        .env("HOME", root)
        .env("PATH", path)
        .arg("--socket")
        .arg(root.join("mcp.sock"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn start(root: &Path, allow: &[&str]) -> Host {
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    // A link and no copy: Linux refuses to run a file that a test on another thread still has open
    // for writing in a process it is starting.
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../tether-x86sim/tests/fixtures/launcher.py"
    );
    symlink(fixture, bin.join("x86sim")).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let mut host = Host(
        daemon(root, &path)
            .arg("--json")
            .args(allow)
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(host.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert!(line.contains("mcp.sock"), "{line}");
    host
}

struct Agent {
    stream: UnixStream,
    answers: BufReader<UnixStream>,
    calls: u64,
}

impl Agent {
    fn connect(root: &Path) -> Self {
        let stream = UnixStream::connect(root.join("mcp.sock")).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let mut agent = Self {
            answers: BufReader::new(stream.try_clone().unwrap()),
            stream,
            calls: 0,
        };
        agent.ask(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "test", "version": "1"}}),
        );
        writeln!(
            agent.stream,
            "{}",
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
        )
        .unwrap();
        agent
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.calls += 1;
        let request =
            json!({"jsonrpc": "2.0", "id": self.calls, "method": method, "params": params});
        writeln!(self.stream, "{request}").unwrap();
        loop {
            let mut line = String::new();
            self.answers.read_line(&mut line).unwrap();
            let answer: Value = serde_json::from_str(&line).unwrap();
            if answer["id"] == self.calls {
                return answer["result"].clone();
            }
        }
    }

    /// Whether the tool succeeded, and its text.
    fn call(&mut self, tool: &str, arguments: Value) -> (bool, String) {
        let result = self.ask("tools/call", json!({"name": tool, "arguments": arguments}));
        let text = result["content"][0]["text"].as_str().unwrap_or_default();
        (result["isError"] != true, text.to_owned())
    }
}

#[test]
fn an_agent_starts_a_simulator_and_taps_on_it() {
    let root = tempfile::tempdir().unwrap();
    let mut host = start(root.path(), &[]);
    let mut agent = Agent::connect(root.path());
    let (_, devices) = agent.call("list_devices", json!({}));
    assert!(devices.contains("Work") && devices.contains("Tablet"));
    assert!(!devices.contains("TetherTest-"), "{devices}");

    let (ok, message) = agent.call("describe_ui", json!({"device": "Work"}));
    assert!(!ok && message.contains("not booted"), "{message}");
    assert!(agent.call("boot_device", json!({"device": "Work"})).0);
    let (_, before) = agent.call("describe_ui", json!({}));
    assert!(before.contains("Sign In"), "{before}");
    let (ok, message) = agent.call("tap", json!({"x": 40, "y": 100}));
    assert!(ok, "{message}");
    let (_, after) = agent.call("describe_ui", json!({}));
    assert!(after.contains("Done"), "{after}");

    // Nobody allowed this, and nobody is there to ask.
    let (ok, message) = agent.call("uninstall_app", json!({"bundle_id": "com.example.notes"}));
    assert!(!ok && message.contains("approve"), "{message}");
    let log = fs::read_to_string(root.path().join("bin/events")).unwrap();
    assert!(!log.contains("\"uninstall\""));

    // SAFETY: the child has not been waited for, so the process id is still its own.
    unsafe { libc::kill(host.0.id() as libc::pid_t, libc::SIGTERM) };
    let limit = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = host.0.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < limit, "the host stops when it is told to");
        // real-time: another process ends.
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success());
    assert!(!root.path().join("mcp.sock").exists());
}

#[test]
fn a_wrong_launcher_or_option_stops_the_host_with_a_reason() {
    let root = tempfile::tempdir().unwrap();
    let missing = daemon(root.path(), "/nowhere")
        .env("TETHER_X86SIM", root.path().join("x86sim"))
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("TETHER_X86SIM"));
    let page = daemon(root.path(), "/nowhere")
        .arg("--web")
        .output()
        .unwrap();
    assert_eq!(page.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&page.stderr).contains("--no-web"));
}

#[test]
#[cfg(target_os = "linux")]
fn missing_sdk_stops_before_discovery_or_adb() {
    let root = tempfile::tempdir().unwrap();
    for args in [
        &["--check-android"][..],
        &["--android-only", "--boot-avd", "left=phone@android-35"][..],
    ] {
        let output = daemon(root.path(), "/usr/bin")
            .env("TETHER_X86SIM", "/missing")
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success());
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(message.contains("ANDROID_HOME"), "{message}");
        assert!(!message.contains("TETHER_X86SIM"));
        assert!(!root.path().join("mcp.sock").exists());
    }
}
