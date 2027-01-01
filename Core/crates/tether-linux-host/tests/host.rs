//! The host as `tether serve` and an agent meet it: its own process, a socket and a made-up
//! launcher.
#![cfg(target_os = "linux")]

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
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

/// Starts the host, which has said where it listens.
fn start(root: &Path, arguments: &[&str]) -> (Host, BufReader<ChildStdout>) {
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
    let mut host = Host(daemon(root, &path).args(arguments).spawn().unwrap());
    let mut line = String::new();
    let mut says = BufReader::new(host.0.stdout.take().unwrap());
    says.read_line(&mut line).unwrap();
    assert!(line.contains("mcp.sock"), "{line}");
    (host, says)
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
    let (mut host, _says) = start(root.path(), &[]);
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
fn the_browser_page_is_served_with_a_private_link() {
    let root = tempfile::tempdir().unwrap();
    let page = root.path().join("page");
    fs::create_dir(&page).unwrap();
    fs::write(page.join("index.html"), "<title>Tether</title>").unwrap();
    let web_root = page.to_str().unwrap();
    let options = [
        "--json",
        "--web",
        "--session-pair",
        "--web-port",
        "0",
        "--allow",
        "start_browser_pairing",
    ];
    let (_host, mut says) = start(
        root.path(),
        &[&options[..], &["--web-root", web_root]].concat(),
    );
    let mut line = String::new();
    says.read_line(&mut line).unwrap();
    let pairing: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(pairing["event"], "pairing");
    let (port, code) = (pairing["port"].as_str(), pairing["code"].as_str());
    let (port, code) = (port.unwrap(), code.unwrap());
    assert_eq!(
        pairing["url"],
        format!("http://localhost:{port}/#pair={code}")
    );

    let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
    write!(stream, "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(answer.ends_with("<title>Tether</title>"), "{answer}");

    // `tether remote browser` asks for the same link over the agents' socket.
    let mut agent = Agent::connect(root.path());
    let (ok, link) = agent.call("start_browser_pairing", json!({}));
    assert!(ok && link.contains(code), "{link}");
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
    let refused = |argument: &str| {
        let host = daemon(root.path(), "/nowhere").arg(argument).output();
        let host = host.unwrap();
        (host.status.code(), String::from_utf8(host.stderr).unwrap())
    };
    // No page is installed beside this program.
    let (code, message) = refused("--web");
    assert!(code == Some(1) && message.contains("--no-web"), "{message}");
    let (code, message) = refused("--network");
    assert!(code == Some(2) && message.contains("ssh -L"), "{message}");
}
