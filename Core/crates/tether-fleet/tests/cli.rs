use std::fs::{self, Permissions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::tempdir;

const TOKEN: &str = "test-only-device-credential";
const WRITER: &str = "test-only-report-credential";
const EMPTY: &str = r#"{"items":[]}"#;

#[test]
fn standalone_help_and_version_need_no_host_or_profile_and_bad_paths_do_not_panic() {
    let home = tempdir().unwrap();
    let version = invoke(cli(home.path()).arg("--version"), 0);
    assert_eq!(
        version.trim(),
        concat!("tether-fleet ", env!("CARGO_PKG_VERSION"))
    );
    for name in [
        "flow", "mcp", "runs", "builds", "apps", "devices", "login", "logout", "doctor", "setup",
        "migrate", "admin",
    ] {
        let help = invoke(cli(home.path()).args([name, "--help"]), 0);
        assert!(help.contains("Usage: tether-fleet"));
        assert!(!help.contains("--socket") && !help.contains("--record-hub"));
    }
    let path = std::ffi::OsStr::from_bytes(b"invalid-\xff.yml");
    assert!(invoke(cli(home.path()).args(["flow", "check"]).arg(path), 2).contains("UTF-8"));
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn a_reader_that_ended_stops_a_command_without_a_message() {
    let home = tempdir().unwrap();
    for words in [&["--help"][..], &["--version"], &["flow", "schema"]] {
        // A program that another test starts just now holds the read end for a moment.
        let stopped = (0..50).any(|_| {
            let (reader, writer) = std::io::pipe().unwrap();
            drop(reader);
            let ended = cli(home.path())
                .args(words)
                .stdout(writer)
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&ended.stderr), "", "{words:?}");
            ended.status.code() == Some(141)
        });
        assert!(stopped, "{words:?}");
    }
}

#[test]
fn android_doctor_reports_locally_without_running_sdk_tools_or_reading_profiles() {
    let home = tempdir().unwrap();
    let root = home.path().join("private-response");
    let report = invoke(
        cli(home.path())
            .env("ANDROID_HOME", &root)
            .args(["--json", "doctor", "android", "--listen", "0"]),
        1,
    );
    let json: Value = serde_json::from_str(&report).unwrap();
    assert_eq!(json["ok"], false);
    assert!(json["ios"].is_null());
    assert_eq!(json["common"][0]["status"], "warning");
    assert_eq!(json["android"][1]["status"], "fail");
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
    fs::create_dir_all(root.join("platform-tools")).unwrap();
    let adb = root.join("platform-tools/adb");
    fs::write(&adb, "#!/bin/sh\ntouch ran-adb").unwrap();
    fs::set_permissions(&adb, Permissions::from_mode(0o700)).unwrap();
    let report = invoke(
        cli(home.path()).env("ANDROID_SDK_ROOT", &root).args([
            "doctor",
            "android",
            "--listen=0",
            "--json",
        ]),
        1,
    );
    let json: Value = serde_json::from_str(&report).unwrap();
    assert!(
        json["android"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == "adb" && item["status"] == "ok")
    );
    assert!(!home.path().join("ran-adb").exists());
    for args in [
        &["--hub", "http://localhost", "doctor", "android"][..],
        &["doctor", "android", "--json", "--json"],
        &["doctor", "android", "ios"],
        &["doctor", "net-filter", "--listen", "0"],
        &["doctor", "hub", "--listen", "42", "--listen=43"],
        &["doctor", "hub", "--listen"],
        &["doctor", "hub", "--listen=65536"],
        &["doctor", "hub", "--listen", "private-response"],
    ] {
        assert!(invoke(cli(home.path()).args(args), 2).contains("Usage:"));
    }
}

#[test]
fn android_doctor_with_serve_adds_the_lines_for_leased_emulators() {
    let home = tempdir().unwrap();
    let root = home.path().join("sdk");
    let report = invoke(
        cli(home.path())
            .env("ANDROID_HOME", &root)
            .args(["doctor", "android", "--serve", "--json"]),
        1,
    );
    let json: Value = serde_json::from_str(&report).unwrap();
    let ids: Vec<&str> = json["android"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    // Without an SDK its line stands alone; the rest is the machine.
    assert_eq!(
        ids,
        [
            "sdk",
            "serve_image",
            "serve_acceleration",
            "serve_disk",
            "serve_memory",
            "serve_virtual",
            "serve_helper"
        ]
    );
    assert!(json["common"].is_null());
    assert!(!report.contains(&home.path().display().to_string()));
    let plain = invoke(
        cli(home.path())
            .env("ANDROID_HOME", &root)
            .args(["doctor", "android", "--json"]),
        1,
    );
    assert!(!plain.contains("serve_"));
    // An SDK with only what a worker needs: no line asks for a JDK or build tools.
    for tool in ["emulator/emulator", "platform-tools/adb"] {
        let file = root.join(tool);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64-v8a"
    } else {
        "x86_64"
    };
    let image = root
        .join("system-images/android-36.1/google_apis")
        .join(arch);
    fs::create_dir_all(&image).unwrap();
    fs::write(image.join("system.img"), "").unwrap();
    let output = cli(home.path())
        .env("ANDROID_HOME", &root)
        .args(["doctor", "android", "--serve", "--json"])
        .output()
        .unwrap();
    // Whether this machine can accelerate an emulator is its own matter; the rest is ready.
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    for item in json["android"].as_array().unwrap() {
        let id = item["id"].as_str().unwrap();
        assert!(
            !["jdk", "cmdline_tools", "aapt", "avd"].contains(&id),
            "{id}"
        );
        if ["sdk", "adb", "emulator", "serve_image"].contains(&id) {
            assert_eq!(item["status"], "ok", "{item}");
        }
    }
    for args in [
        &["doctor", "ios", "--serve"][..],
        &["doctor", "--serve"],
        &["doctor", "android", "--serve", "--serve"],
        &["doctor", "android", "--serve", "--listen", "0"],
    ] {
        assert!(
            invoke(cli(home.path()).args(args), 2).contains("Usage:"),
            "{args:?}"
        );
    }
}

#[test]
fn doctor_says_which_argument_is_wrong_and_what_to_type_without_repeating_values() {
    let home = tempdir().unwrap();
    for (args, says, usage) in [
        (
            &["doctor", "private-response"][..],
            "doctor takes one check: ios, android, hub, net-filter, worker or workers.",
            "doctor [ios|android|hub]",
        ),
        (
            &["doctor", "hub", "--private-response"],
            "doctor takes only --hub, --listen and --json",
            "doctor [ios|android|hub]",
        ),
        (
            &[
                "doctor",
                "hub",
                "--hub",
                "http://private-response.example.com",
            ],
            "must be on this Mac",
            "doctor hub --hub <origin>",
        ),
        (
            &[
                "doctor",
                "hub",
                "--hub",
                "https://private-response.example.com/path",
            ],
            "For example: --hub https://fleet.example.com",
            "doctor hub --hub <origin>",
        ),
        (
            &[
                "doctor",
                "hub",
                "--hub",
                "https://example.com",
                "--listen",
                "42",
            ],
            "--hub and --listen check different things",
            "doctor hub --hub <origin>",
        ),
        (
            &["doctor", "android", "--hub", "https://example.com"],
            "--hub goes with doctor hub.",
            "doctor hub --hub <origin>",
        ),
        (
            &["doctor", "hub", "--hub"],
            "--hub needs the hub's origin",
            "doctor hub --hub <origin>",
        ),
        (
            &["doctor", "hub", "--listen"],
            "--listen needs a port",
            "--listen <address>",
        ),
        (
            &["doctor", "hub", "--listen", "private-response"],
            "for --listen or TETHER_HUB_LISTEN",
            "--listen <address>",
        ),
        (
            &["doctor", "hub", "--json", "--json"],
            "--json was given twice",
            "doctor [ios|android|hub]",
        ),
        (
            &["doctor", "net-filter", "--listen", "0"],
            "doctor net-filter takes no --listen.",
            "doctor net-filter",
        ),
        (
            &["doctor", "worker"],
            "doctor worker needs --state-dir",
            "doctor worker --state-dir",
        ),
        (
            &["doctor", "worker", "--state-dir"],
            "--state-dir needs an absolute path.",
            "doctor worker --state-dir",
        ),
        (
            &["doctor", "worker", "--state-dir", "private-response"],
            "--state-dir needs an absolute path without . or ..",
            "doctor worker --state-dir",
        ),
        (
            &["doctor", "worker", "--state-dir", "/tmp", "--listen", "0"],
            "leave out --hub and --listen",
            "doctor worker --state-dir",
        ),
        (
            &["doctor", "worker", "--private-response", "/tmp"],
            "doctor worker takes only --state-dir, --pool-slot and --json.",
            "doctor worker --state-dir",
        ),
        (
            &["doctor", "workers"],
            "doctor workers takes one workers file and --json.",
            "doctor workers <workers-file>",
        ),
        (
            &["doctor", "workers", "/tmp/a.json", "private-response"],
            "doctor workers takes one workers file and --json.",
            "doctor workers <workers-file>",
        ),
        (
            &["doctor", "workers", "--private-response"],
            "doctor workers takes one workers file and --json.",
            "doctor workers <workers-file>",
        ),
        (
            &["doctor", "workers", "/tmp/a.json", "--listen", "0"],
            "leave out --hub and --listen",
            "doctor workers <workers-file>",
        ),
    ] {
        let output = invoke(cli(home.path()).args(args), 2);
        assert!(output.contains(says), "{args:?}: {output}");
        assert!(
            output.contains(&format!("Usage: tether-fleet {usage}")) || output.contains(usage),
            "{args:?}: {output}"
        );
        // One sentence and the one form that fits, not the whole help.
        assert!(output.trim().lines().count() <= 3, "{args:?}: {output}");
    }
    let help = invoke(cli(home.path()).args(["doctor", "worker", "--help"]), 0);
    assert!(help.contains("Usage: tether-fleet doctor"));
    let help = invoke(cli(home.path()).args(["doctor", "workers", "--help"]), 0);
    assert!(help.contains("doctor workers <workers-file>"));
}

#[test]
fn piped_setup_lists_missing_packages_but_cannot_run_a_local_installer() {
    let home = tempdir().unwrap();
    let sdk = home.path().join("private-response");
    let manager = sdk.join("cmdline-tools/latest/bin/sdkmanager");
    fs::create_dir_all(manager.parent().unwrap()).unwrap();
    fs::write(&manager, "#!/bin/sh\necho leak > ran-sdkmanager").unwrap();
    fs::set_permissions(&manager, Permissions::from_mode(0o700)).unwrap();
    let output = invoke(
        cli(home.path())
            .env("ANDROID_HOME", &sdk)
            .args(["setup", "android"]),
        1,
    );
    assert!(output.contains("Read-only setup"));
    assert!(output.contains("sdkmanager --sdk_root=") && output.contains("'platform-tools'"));
    assert!(output.contains("SETUP INCOMPLETE"));
    assert!(!home.path().join("ran-sdkmanager").exists());
    assert!(!home.path().join(".zshrc").exists());
    for args in [
        &["setup", "android", "--json"][..],
        &["--hub", "http://localhost", "setup", "android"],
        &["setup", "android", "--ignore-running-devices"],
        &["setup", "ios", "android"],
    ] {
        assert!(invoke(cli(home.path()).args(args), 2).contains("Usage:"));
    }
}

#[test]
fn network_setup_never_runs_unattended_or_targets_the_hub() {
    let home = tempdir().unwrap();
    for args in [
        &["setup", "ios"][..],
        &["migrate", "net-filter", "--ignore-running-devices"],
    ] {
        let result = invoke(cli(home.path()).args(args).env("SSH_TTY", "test"), 2);
        assert!(result.contains("local terminal"));
    }
    for args in [
        &["doctor", "net-filter", "--ignore-running-devices"][..],
        &["--hub", "http://localhost", "migrate", "net-filter"],
        &["setup", "ios", "--ignore-running-devices"],
    ] {
        assert!(invoke(cli(home.path()).args(args), 2).contains("Usage: tether-fleet"));
    }
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

/// The command runs in a folder of its own, given as `--home`, and writes no token.
#[test]
fn setup_agent_shows_the_change_writes_it_once_and_takes_it_out_again() {
    let root = tempdir().unwrap();
    let home = root.path().join("home");
    fs::create_dir(&home).unwrap();
    let home_text = home.to_str().unwrap();
    let setup = |more: &[&str]| {
        let mut command = cli(root.path());
        command
            .args(["setup", "agent", "claude-code", "--home", home_text])
            .args(more);
        command
    };
    let add = ["--hub", "https://hub.example.com", "--allow-devices"];
    let file = home.join(".claude.json");

    let shown = invoke(&mut setup(&add), 0);
    assert!(shown.contains("Nothing was changed"), "{shown}");
    assert!(shown.contains("--allow-devices"), "{shown}");
    assert_eq!(fs::read_dir(&home).unwrap().count(), 0);

    let written = invoke(setup(&add).arg("--write"), 0);
    assert!(written.contains("Written."), "{written}");
    let text = fs::read_to_string(&file).unwrap();
    assert!(!text.contains(TOKEN) && !text.contains(WRITER), "{text}");
    let json: Value = serde_json::from_str(&text).unwrap();
    let entry = &json["mcpServers"]["tether-fleet"];
    assert_eq!(
        entry["args"],
        json!(["mcp", "--hub", "https://hub.example.com", "--allow-devices"])
    );
    assert_eq!(
        entry["env"]["TETHER_HUB_API_TOKEN"],
        "${TETHER_HUB_API_TOKEN}"
    );
    assert!(home.join(".claude/skills/tether/SKILL.md").is_file());

    let report = invoke(setup(&add).args(["--write", "--json"]), 0);
    let report: Value = serde_json::from_str(&report).unwrap();
    assert_eq!(report["changed"], false);
    assert_eq!(report["written"], false);
    assert_eq!(
        report["tokenFrom"],
        "the variable TETHER_HUB_API_TOKEN where Claude Code starts"
    );

    // Removing needs no hub.
    invoke(
        setup(&["--remove", "--write"]).env_remove("TETHER_HUB_API_TOKEN"),
        0,
    );
    let text = fs::read_to_string(&file).unwrap();
    assert!(!text.contains("hub.example.com"), "{text}");
    assert!(!home.join(".claude/skills/tether").exists());

    for (more, why) in [
        (&["--allow-logs"][..], "requires --allow-devices"),
        (&["--scope", "machine"], "--scope is user or project"),
        (&["--hub", "http://hub.example.com"], "requires HTTPS"),
        (
            &["--hub", "https://hub.example.com", "--allow-token", "x"],
            "unknown option",
        ),
    ] {
        let refused = invoke(&mut setup(more), 2);
        assert!(refused.contains(why), "{more:?}: {refused}");
    }
}

#[test]
fn instructions_prints_each_guide_without_a_hub_or_a_token() {
    let home = tempdir().unwrap();
    let print = |words: &[&str], expected| {
        let mut command = cli(home.path());
        command
            .env_remove("TETHER_HUB_API_TOKEN")
            .arg("instructions")
            .args(words);
        invoke(&mut command, expected)
    };
    assert_eq!(print(&[], 0), print(&["testing"], 0));
    for (topic, phrases) in [
        ("testing", ["list_builds", "tether-fleet flow check"]),
        ("flows", ["flow check", "tether-fleet flow run"]),
        ("migration", ["flow import", "tether-fleet flow import"]),
        ("ci", ["close-run", "tether-fleet flow run"]),
    ] {
        let text = print(&[topic], 0);
        for phrase in phrases {
            assert!(text.contains(phrase), "{topic}: {text}");
        }
        assert!(!text.contains("tether flow "), "{topic}: {text}");
        let json: Value = serde_json::from_str(&print(&[topic, "--json"], 0)).unwrap();
        assert_eq!(json["topic"], topic);
        assert_eq!(json["text"], text);
    }
    // Cloud instructions cover two environments: the connected Mac uses
    // tether locally, while the remote agent uses the standalone Fleet CLI.
    let cloud = print(&["cloud"], 0);
    assert!(cloud.contains("tether-fleet builder serve") && cloud.contains("tether flow check"));
    assert!(!cloud.contains("](references/"));
    let json: Value = serde_json::from_str(&print(&["cloud", "--json"], 0)).unwrap();
    assert_eq!(json["topic"], "cloud");
    assert_eq!(json["text"], cloud);
    for words in [&["deploy"][..], &["ci", "flows"]] {
        assert!(print(words, 2).contains("name one topic"), "{words:?}");
    }
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

/// Small Linux images come without any certificate authority. macOS and Windows always have theirs.
#[cfg(target_os = "linux")]
#[test]
fn a_computer_without_certificate_authorities_says_what_to_install() {
    let root = tempdir().unwrap();
    let none = root.path().join("none.pem");
    fs::write(&none, "").unwrap();
    let mut command = cli(root.path());
    command
        .args(["devices", "list", "--hub", "https://127.0.0.1:1"])
        .env("SSL_CERT_FILE", &none);
    let (_, error) = invoke_streams(&mut command, 2);
    assert!(
        error.contains("No trusted certificate authorities"),
        "{error}"
    );
    assert!(error.contains("ca-certificates package"), "{error}");
}

fn cli(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tether-fleet"));
    command
        .env_clear()
        .current_dir(root)
        .env("HOME", root)
        .env("TETHER_HUB_API_TOKEN", TOKEN)
        .env("TETHER_HUB_RUN_TOKEN", WRITER)
        .env("TETHER_AUTH_TOKEN", "unrelated-local-token")
        .env("TETHER_DEVICE", "local-only");
    command
}

fn invoke_streams(command: &mut Command, expected: i32) -> (String, String) {
    let output = command.output().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    for secret in [TOKEN, WRITER, "unrelated-local-token", "private-response"] {
        assert!(!stdout.contains(secret) && !stderr.contains(secret));
    }
    assert_eq!(output.status.code(), Some(expected), "{stdout} {stderr}");
    (stdout, stderr)
}

fn invoke(command: &mut Command, expected: i32) -> String {
    let (stdout, stderr) = invoke_streams(command, expected);
    if expected == 0 {
        stdout
    } else {
        format!("{stdout} {stderr}")
    }
}

struct Request {
    headers: String,
    body: Vec<u8>,
}

fn hub(status: &str, body: &str) -> (String, thread::JoinHandle<Request>) {
    server(status, body, true)
}

fn server(status: &str, body: &str, authorized: bool) -> (String, thread::JoinHandle<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let handle = thread::spawn(move || {
        let request = exchange(&listener, &reply);
        let headers = request.headers.as_str();
        if authorized {
            assert!(headers.contains(&format!("authorization: Bearer {TOKEN}\r\n")));
        } else {
            assert_eq!(
                headers,
                "GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
            );
        }
        assert!(!headers.contains(WRITER) && !headers.contains("unrelated-local-token"));
        request
    });
    (origin, handle)
}

fn exchange(listener: &TcpListener, reply: &str) -> Request {
    before_ack(listener, reply, |_| {})
}

fn before_ack(listener: &TcpListener, reply: &str, received: impl FnOnce(&Request)) -> Request {
    let start = Instant::now();
    let mut socket = loop {
        if let Ok((stream, _)) = listener.accept() {
            break stream;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no request");
        thread::sleep(Duration::from_millis(5));
    };
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut input = BufReader::new(&socket);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert!(input.read_line(&mut headers).unwrap() > 0);
        assert!(headers.len() < 16 * 1024);
    }
    let length = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .map(|size| size.parse::<usize>().unwrap())
        .unwrap_or_default();
    assert!(length < 512 * 1024);
    let mut body = vec![0; length];
    input.read_exact(&mut body).unwrap();
    let request = Request { headers, body };
    received(&request);
    let _ = socket.write_all(reply.as_bytes());
    request
}

#[test]
fn explicit_hub_doctor_checks_identity_without_credentials_or_redirects() {
    let home = tempdir().unwrap();
    let large = "x".repeat(4097);
    for (headers, body, code) in [
        ("200 OK\r\nX-Tether-Hub: ok", "ok\n", 0),
        ("200 OK", "ok\n", 1),
        ("200 OK\r\nx-tether-hub: ok\r\nx-tether-hub: ok", "ok\n", 1),
        ("200 OK\r\nx-tether-hub: ok", "private-response", 1),
        ("200 OK\r\nx-tether-hub: ok", large.as_str(), 1),
        (
            "302 Found\r\nLocation: https://private-response.invalid",
            "",
            1,
        ),
        ("503 Unavailable\r\nx-tether-hub: ok", "ok\n", 1),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let reply = format!(
            "HTTP/1.1 {headers}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let server = thread::spawn(move || exchange(&listener, &reply));
        let result = invoke(
            cli(home.path())
                .env("TETHER_HUB_LISTEN", "private-response")
                .env("TETHER_HUB_URL", "https://private-response.invalid")
                .args([
                    "doctor",
                    "hub",
                    "--json",
                    "--hub",
                    &format!("http://{address}/"),
                ]),
            code,
        );
        let request = server.join().unwrap();
        let headers = request.headers.to_ascii_lowercase();
        assert!(headers.starts_with("get /healthz http/1.1\r\n"));
        assert!(headers.contains(&format!("host: {address}\r\n")));
        assert!(!headers.contains("authorization") && !headers.contains("cookie"));
        assert!(request.body.is_empty());
        let result: Value = serde_json::from_str(result.trim()).unwrap();
        assert_eq!(result["ok"], code == 0);
        assert_eq!(result["common"][0]["id"], "hub_health");
        assert!(result["ios"].is_null() && result["android"].is_null());
    }
    for address in [
        "http://192.0.2.1",
        "https://private-response@localhost",
        "https://localhost/path",
        "https://localhost?private-response",
        "https://localhost#frag",
    ] {
        invoke(
            cli(home.path()).args(["doctor", "hub", "--hub", address]),
            2,
        );
    }
    for args in [
        &[
            "doctor",
            "hub",
            "--hub",
            "https://localhost",
            "--listen",
            "42",
        ][..],
        &[
            "doctor",
            "hub",
            "--hub=http://localhost",
            "--hub=https://localhost",
        ],
        &["doctor", "android", "--hub=https://localhost"],
    ] {
        invoke(cli(home.path()).args(args), 2);
    }
}

#[test]
fn hub_doctor_checks_only_the_configured_loopback_endpoint_without_credentials() {
    let home = tempdir().unwrap();
    for (status, body, expected, code) in [
        ("200 OK\r\nx-tether-hub: ok", "ok\n", "ok", 0),
        ("200 OK", "ok\n", "warning", 0),
        ("200 OK", "private-response", "fail", 1),
        ("503 Unavailable", "ok\n", "fail", 1),
        (
            "302 Found\r\nLocation: https://private-response.invalid",
            "",
            "fail",
            1,
        ),
    ] {
        let (origin, handle) = server(status, body, false);
        let port = origin.rsplit_once(':').unwrap().1;
        let report = invoke(
            cli(home.path())
                .env("TETHER_HUB_LISTEN", format!("0.0.0.0:{port}"))
                .args(["doctor", "hub", "--json"]),
            code,
        );
        assert!(handle.join().unwrap().body.is_empty());
        let result: Value = serde_json::from_str(&report).unwrap();
        assert_eq!(result["ok"], code == 0);
        assert!(result["ios"].is_null() && result["android"].is_null());
        assert_eq!(result["common"].as_array().unwrap().len(), 1);
        assert_eq!(result["common"][0]["id"], "hub_port");
        assert_eq!(result["common"][0]["status"], expected);
        assert!(report.contains(&format!("127.0.0.1:{port}")));
    }
    let (origin, handle) = server("200 OK\r\nx-tether-hub: ok", "ok\n", false);
    let port = origin.rsplit_once(':').unwrap().1;
    let output = invoke(
        cli(home.path())
            .env("TETHER_HUB_LISTEN", "private-response")
            .args(["doctor", "hub", "--listen", &format!("localhost:{port}")]),
        0,
    );
    handle.join().unwrap();
    assert!(output.contains("already running"));
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn latest_build_is_scoped_to_one_app_and_platform_and_matches_labels_exactly() {
    let home = tempdir().unwrap();
    let args = ["builds", "latest", "--app-id", "7", "--platform", "ios"];
    let page = r#"{"items":[{"id":23,"app_id":7,"platform":"ios","version_label":"main-v2"},{"id":21,"app_id":7,"platform":"ios","version_label":"main"},{"id":19,"app_id":7,"platform":"ios","version_label":"main"}],"total":3}"#;
    for (label, expected) in [("main", 0), ("Main", 10), ("unknown", 10)] {
        let (origin, server) = hub("200 OK", page);
        let output = invoke(
            cli(home.path())
                .args(args)
                .args(["--hub", &origin, "--label", label, "--json"]),
            expected,
        );
        let headers = server.join().unwrap().headers;
        assert!(
            headers.contains("app_id=7")
                && headers.contains("platform=ios")
                && headers.contains("target=simulator")
                && headers.contains("limit=100")
        );
        if expected == 0 {
            assert_eq!(serde_json::from_str::<Value>(&output).unwrap()["id"], 21);
        }
    }
    let (origin, server) = hub("200 OK", page);
    assert_eq!(
        invoke(cli(home.path()).args(args).args(["--hub", &origin]), 0).trim(),
        "23"
    );
    assert!(server.join().unwrap().headers.contains("limit=1"));
    for invalid in [
        page.replace("ios", "android"),
        page.replace("\"app_id\":7", "\"app_id\":8"),
        page.replace("23", "0"),
    ] {
        let (origin, server) = hub("200 OK", &invalid);
        assert!(
            invoke(cli(home.path()).args(args).args(["--hub", &origin]), 2).contains("outside")
        );
        server.join().unwrap();
    }
}

#[test]
fn builds_for_real_devices_are_asked_for_by_name_and_never_guessed_from_an_older_hub() {
    let home = tempdir().unwrap();
    let args = ["builds", "latest", "--app-id", "7", "--platform", "ios"];
    let page = |target: &str| {
        format!(r#"{{"items":[{{"id":23,"app_id":7,"platform":"ios"{target}}}],"total":1}}"#)
    };
    // The hub that knows targets, one that answers with the wrong one, and one from before them.
    for (target, wanted, expected) in [
        (r#","target":"device""#, "device", 0),
        (r#","target":"simulator""#, "simulator", 0),
        (r#","target":"device""#, "simulator", 2),
        ("", "simulator", 0),
        ("", "device", 10),
    ] {
        let (origin, server) = hub("200 OK", &page(target));
        invoke(
            cli(home.path())
                .args(args)
                .args(["--hub", &origin, "--target", wanted]),
            expected,
        );
        let headers = server.join().unwrap().headers;
        assert!(headers.contains(&format!("target={wanted}")), "{headers}");
    }
    let (origin, server) = hub("200 OK", &page(""));
    let list = ["builds", "list", "--target", "device", "--hub", &origin];
    assert!(invoke(cli(home.path()).args(list), 10).contains("real devices"));
    server.join().unwrap();
    for wrong in [
        &[
            "builds",
            "latest",
            "--app-id",
            "7",
            "--platform",
            "ios",
            "--target",
            "phone",
        ][..],
        &["builds", "upload", "file.apk", "--target", "device"],
    ] {
        invoke(
            cli(home.path())
                .env("TETHER_HUB_URL", "http://127.0.0.1:9")
                .args(wrong),
            2,
        );
    }
}

#[test]
fn login_persists_only_the_verified_origin_and_failed_replacement_is_atomic() {
    let home = tempdir().unwrap();
    let (origin, server) = hub("200 OK", EMPTY);
    let login = invoke(
        cli(home.path()).args(["login", &format!("{origin}/"), "--json"]),
        0,
    );
    assert_eq!(
        serde_json::from_str::<Value>(&login).unwrap()["origin"],
        origin
    );
    assert!(
        server
            .join()
            .unwrap()
            .headers
            .starts_with("GET /api/v1/builds?limit=1 ")
    );
    let profile = home.path().join(".config/tether/fleet-origin");
    assert_eq!(fs::read_to_string(&profile).unwrap(), origin);
    assert_eq!(
        fs::metadata(&profile).unwrap().permissions().mode() & 0o777,
        0o600
    );
    for (status, response, code) in [
        ("401 Unauthorized", "private-response", 10),
        ("200 OK", "{}", 3),
        ("200 OK", "not JSON", 3),
    ] {
        let (other, server) = hub(status, response);
        invoke(cli(home.path()).args(["login", &other]), code);
        server.join().unwrap();
        assert_eq!(fs::read_to_string(&profile).unwrap(), origin);
    }
    let denied = invoke(
        cli(home.path())
            .args(["devices", "list"])
            .env_remove("TETHER_HUB_API_TOKEN"),
        2,
    );
    assert!(denied.contains("TETHER_HUB_API_TOKEN"));
    for _ in 0..2 {
        invoke(cli(home.path()).arg("logout"), 0);
    }
    assert!(!profile.exists());
}

/// A hub that gives these answers in turn, each a status line and a body.
fn hub_answering(
    replies: &[(&'static str, &'static str)],
) -> (String, thread::JoinHandle<Vec<Request>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let replies = replies.to_vec();
    let handle = thread::spawn(move || {
        let answer = |(status, body): (&str, &str)| {
            let length = body.len();
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
            );
            exchange(&listener, &reply)
        };
        replies.into_iter().map(answer).collect()
    });
    (origin, handle)
}

const PAIRING: (&str, &str) = (
    "200 OK",
    r#"{"device_code":"device-secret","user_code":"BCDF-GHJK","page":"/cli-login","expires_in":600,"interval":1}"#,
);
const PENDING: (&str, &str) = ("202 Accepted", r#"{"status":"pending","interval":1}"#);
const GIVEN: (&str, &str) = (
    "200 OK",
    r#"{"id":"token-id","token":"thub_api_example","kind":"device","name":"Laptop","person":"Someone\u001b[2J","expires":1767225600,"ungranted":true}"#,
);

#[test]
fn login_in_the_browser_writes_a_private_token_file_and_saves_only_the_origin() {
    let home = tempdir().unwrap();
    let (origin, server) = hub_answering(&[PAIRING, PENDING, ("502 Bad Gateway", "{}"), GIVEN]);
    let file = home.path().join("token");
    let (out, told) = invoke_streams(
        cli(home.path())
            .args(["login", &origin, "--browser", "--name", "Laptop"])
            .arg("--token-file")
            .arg(&file),
        0,
    );
    let page = format!("{origin}/cli-login");
    assert!(told.contains(&page) && told.contains("BCDF-GHJK"), "{told}");
    assert!(told.contains("Signed in as Someone[2J"), "{told}");
    assert!(told.contains("token-id"), "the operator needs it: {told}");
    for secret in ["thub_api_example", "device-secret"] {
        assert!(!out.contains(secret) && !told.contains(secret));
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), "thub_api_example\n");
    let mode = fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let profile = home.path().join(".config/tether/fleet-origin");
    assert_eq!(fs::read_to_string(profile).unwrap(), origin);
    let asked = server.join().unwrap();
    for request in &asked {
        let headers = request.headers.to_ascii_lowercase();
        assert!(!headers.contains("authorization"), "{headers}");
        assert!(!headers.contains("\r\norigin:"), "{headers}");
    }
    assert!(asked[0].headers.starts_with("POST /api/v1/cli/logins "));
    let body = |request: &Request| serde_json::from_slice::<Value>(&request.body).unwrap();
    assert_eq!(body(&asked[0]), json!({"client":"Laptop"}));
    for request in &asked[1..] {
        assert!(
            request
                .headers
                .starts_with("POST /api/v1/cli/logins/token ")
        );
        assert_eq!(body(request), json!({"device_code":"device-secret"}));
    }

    // The next one replaces it, and --print gives the token to nobody but standard output.
    let (origin, server) = hub_answering(&[PAIRING, GIVEN]);
    let (out, told) = invoke_streams(
        cli(home.path()).args(["login", &origin, "--browser", "--print"]),
        0,
    );
    server.join().unwrap();
    assert_eq!(out, "thub_api_example\n");
    assert!(!told.contains("thub_api_example"));
    let (origin, server) = hub_answering(&[PAIRING, GIVEN]);
    let (out, told) = invoke_streams(
        cli(home.path())
            .args(["--json", "login", &origin, "--browser", "--token-file"])
            .arg(&file),
        0,
    );
    server.join().unwrap();
    let out: Value = serde_json::from_str(&out).unwrap();
    assert!(out.get("token").is_none());
    assert_eq!(out["id"], "token-id");
    assert_eq!(out["origin"], origin);
    let told: Value = serde_json::from_str(&told).unwrap();
    assert_eq!(told["userCode"], "BCDF-GHJK");
}

#[test]
fn login_in_the_browser_asks_nothing_before_the_token_has_a_safe_place() {
    let home = tempdir().unwrap();
    let place = |name: &str, text: &str, mode: u32| {
        let path = home.path().join(name);
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(mode)).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let open = place("open", "old-token", 0o644);
    let notes = place("notes", "two words\n", 0o600);
    symlink(&notes, home.path().join("link")).unwrap();
    let login = |words: &[&str]| {
        invoke(
            cli(home.path())
                .args(["login", "http://127.0.0.1:1"])
                .args(words),
            2,
        )
    };
    assert!(login(&["--browser"]).contains("--token-file"));
    login(&["--browser", "--print", "--token-file", "token"]);
    login(&["--print"]);
    login(&["--name", "Laptop"]);
    for bad in [
        open.as_str(),
        notes.as_str(),
        "link",
        "none/token",
        ".",
        "/",
    ] {
        login(&["--browser", "--token-file", bad]);
    }
    assert_eq!(fs::read_to_string(open).unwrap(), "old-token");
    assert_eq!(fs::read_to_string(notes).unwrap(), "two words\n");
    assert!(!home.path().join(".config").exists());
}

#[test]
fn login_in_the_browser_ends_with_a_reason_when_no_token_comes() {
    const STRANGE: (&str, &str) = (
        "200 OK",
        r#"{"device_code":"d","user_code":"BCDF-GHJK","page":"//elsewhere.example.com","expires_in":600,"interval":1}"#,
    );
    const ORIGIN: (&str, &str) = ("403 Forbidden", r#"{"error":"private-response"}"#);
    const OFF: (&str, &str) = ("409 Conflict", r#"{"error":"private-response"}"#);
    const NO: (&str, &str) = ("403 Forbidden", r#"{"error":"private-response"}"#);
    const OVER: (&str, &str) = ("410 Gone", r#"{"error":"private-response"}"#);
    let home = tempdir().unwrap();
    for (replies, code, reason) in [
        (&[ORIGIN][..], 10, "update it"),
        (&[OFF][..], 10, "Settings"),
        (&[STRANGE][..], 3, "not valid"),
        (&[PAIRING, PENDING, NO][..], 10, "refused"),
        (&[PAIRING, OVER][..], 10, "ended"),
    ] {
        let (origin, server) = hub_answering(replies);
        let told = invoke(
            cli(home.path())
                .args(["login", &origin, "--browser", "--token-file"])
                .arg(home.path().join("token")),
            code,
        );
        assert!(told.contains(reason), "{told}");
        server.join().unwrap();
    }
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn explicit_and_environment_hubs_override_but_never_rewrite_the_profile() {
    let home = tempdir().unwrap();
    let folder = home.path().join(".config/tether");
    fs::create_dir_all(&folder).unwrap();
    let profile = folder.join("fleet-origin");
    fs::write(&profile, "http://example.com").unwrap();
    fs::set_permissions(&profile, Permissions::from_mode(0o644)).unwrap();
    assert!(invoke(cli(home.path()).args(["runs", "list"]), 2).contains("unsafe"));
    let (origin, server) = hub("200 OK", EMPTY);
    let output = invoke(
        cli(home.path())
            .env("TETHER_HUB_URL", "http://example.com")
            .args([
                "--json",
                "--hub",
                &origin,
                "runs",
                "list",
                "--ci",
                "false",
                "--flow",
                "A & B",
                "--limit",
                "5",
                "--has-selector-patch",
                "true",
                "--flaky",
                "true",
                "--flow-failure-kind",
                "product",
                "--context",
                "fix/qa",
            ]),
        0,
    );
    assert_eq!(output.trim(), EMPTY);
    assert!(
        server
            .join()
            .unwrap()
            .headers
            .starts_with("GET /api/v1/runs?ci=0&context=fix%2Fqa&flaky=1&flow=A+%26+B&flowFailureKind=product&hasSelectorPatch=1&limit=5 ")
    );
    let invalid = invoke(
        cli(home.path())
            .env("TETHER_HUB_URL", "http://127.0.0.1:1")
            .args(["runs", "list", "--has-selector-patch", "yes"]),
        2,
    );
    assert!(invalid.contains("--has-selector-patch requires true or false"));
    let (origin, server) = hub("200 OK", r#"{"items":[{"name":"Demo\u001b[2J\nname"}]}"#);
    let output = invoke(
        cli(home.path())
            .env("TETHER_HUB_URL", origin)
            .args(["devices", "list"]),
        0,
    );
    assert!(!output.contains('\x1b') && output.contains("Demo[2Jname"));
    assert!(
        server
            .join()
            .unwrap()
            .headers
            .starts_with("GET /api/v1/devices ")
    );
    assert_eq!(fs::read_to_string(profile).unwrap(), "http://example.com");
}

#[test]
fn device_constraints_are_encoded_and_checked_again_on_legacy_hubs() {
    let home = tempdir().unwrap();
    let (origin, server) = hub(
        "200 OK",
        r#"{"items":[
      {"name":"match","platform":"iPadOS","model":"A + B","osVersion":"18.10","capabilities":["end_session"]},
      {"name":"old","platform":"iOS","model":"A + B","osVersion":"18.8","capabilities":["end_session"]},
      {"name":"missing","platform":"iOS","model":"A + B","osVersion":"18.10"}
    ]}"#,
    );
    let output = invoke(
        cli(home.path()).env("TETHER_HUB_URL", origin).args([
            "devices",
            "list",
            "--json",
            "--platform",
            "ios",
            "--model",
            "A + B",
            "--min-os",
            "18.9",
            "--max-os",
            "18.10",
            "--capabilities",
            "end_session",
        ]),
        0,
    );
    let data: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(data["items"].as_array().unwrap().len(), 1);
    assert_eq!(data["items"][0]["name"], "match");
    assert!(server.join().unwrap().headers.starts_with("GET /api/v1/devices?capabilities=end_session&maxOs=18.10&minOs=18.9&model=A+%2B+B&platform=ios "));
}

#[test]
fn origins_credentials_and_scope_flags_fail_closed() {
    let home = tempdir().unwrap();
    for origin in [
        "http://example.com",
        "https://user:pass@example.com",
        "https://example.com/path",
        "https://example.com?token=private-response",
        "https://example.com#private-response",
        "",
        "file:///tmp",
    ] {
        invoke(cli(home.path()).args(["mcp", origin]), 2);
    }
    for args in [
        &["devices", "list", "--token", TOKEN][..],
        &["runs", "list", "--auth-token", WRITER],
        &["login", "--hub", "http://localhost", "http://localhost"],
        &[
            "login",
            "--hub",
            "http://localhost",
            "--hub",
            "http://localhost",
        ],
        &[
            "flow",
            "run",
            "test.yml",
            "--record-hub",
            "http://localhost",
        ],
        &["flow", "run", "test.yml", "--socket", "demo.sock"],
        &["mcp", "--json"],
        &["mcp", "--allow-clear-state"],
        &["mcp", "--allow-installs"],
        &["mcp", "--allow-flow-files"],
        &["mcp", "--allow-save-flows"],
        &["mcp", "--share-live"],
        &["mcp", "--live-grid"],
        &["mcp", "--allow-devices", "--live-grid"],
        &["mcp", "--share-verified-flows"],
        &[
            "mcp",
            "--allow-devices",
            "--share-live",
            "--share-verified-flows",
        ],
        &[
            "mcp",
            "--allow-devices",
            "--allow-clear-state",
            "--share-verified-flows",
        ],
        &["runs", "list", "--limit", "0"],
        &["runs", "list", "--before", "2", "--after", "1"],
        &["builds", "list", "--platform", "other"],
        &["builds", "list", "--label", "bad"],
        &["builds", "upload", "file.apk", "--page", "0"],
    ] {
        invoke(
            cli(home.path())
                .env("TETHER_HUB_URL", "http://127.0.0.1:1")
                .args(args),
            2,
        );
    }
    let error = invoke(
        cli(home.path())
            .env("TETHER_HUB_API_TOKEN", "bad\r\ntoken")
            .args(["login", "http://localhost"]),
        2,
    );
    assert!(error.contains("valid TETHER_HUB_API_TOKEN"));
}

#[test]
fn redirects_never_forward_bearer_tokens_and_large_or_invalid_pages_fail() {
    let home = tempdir().unwrap();
    let sink = TcpListener::bind("127.0.0.1:0").unwrap();
    sink.set_nonblocking(true).unwrap();
    let redirect = format!(
        "307 Temporary Redirect\r\nLocation: http://{}",
        sink.local_addr().unwrap()
    );
    let (origin, server) = hub(&redirect, "private-response");
    assert!(invoke(cli(home.path()).args(["runs", "list", "--hub", &origin]), 2).contains("307"));
    server.join().unwrap();
    assert!(sink.accept().is_err());
    for body in [
        r#"{"items":[1]}"#.to_string(),
        format!(
            r#"{{"items":[],"padding":"{}"}}"#,
            "x".repeat(2 * 1024 * 1024)
        ),
    ] {
        let (origin, server) = hub("200 OK", &body);
        invoke(
            cli(home.path()).args(["builds", "list", "--hub", &origin]),
            3,
        );
        server.join().unwrap();
    }
}

#[test]
fn multipart_upload_preserves_large_binary_and_utf8_and_checks_the_receipt() {
    let home = tempdir().unwrap();
    let bytes: Vec<u8> = (0..=255).cycle().take(210_257).collect();
    fs::write(home.path().join("demo.apk"), &bytes).unwrap();
    for (status, data, code) in [
        ("201 Created", r#"{"id":7,"app_id":2}"#, 0),
        ("201 Created", r#"{"id":-3}"#, 3),
        ("403 Forbidden", "private-response", 10),
    ] {
        let (origin, server) = hub(status, data);
        let output = invoke(
            cli(home.path()).env("TETHER_HUB_URL", origin).args([
                "builds",
                "upload",
                "demo.apk",
                "--comment",
                "Test ✓\nreview",
                "--json",
            ]),
            code,
        );
        if code == 0 {
            assert_eq!(serde_json::from_str::<Value>(&output).unwrap()["id"], 7);
        }
        let request = server.join().unwrap();
        assert!(request.headers.starts_with("POST /api/v1/builds "));
        let boundary = request
            .headers
            .lines()
            .find_map(|line| line.strip_prefix("content-type: multipart/form-data; boundary="))
            .unwrap();
        let prefix = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"comment\"\r\n\r\nTest ✓\nreview\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"demo.apk\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        );
        assert_eq!(
            request
                .body
                .strip_prefix(prefix.as_bytes())
                .unwrap()
                .strip_suffix(format!("\r\n--{boundary}--\r\n").as_bytes())
                .unwrap(),
            bytes
        );
    }
}

#[test]
fn unsafe_or_empty_files_and_invalid_metadata_never_reach_the_network() {
    let home = tempdir().unwrap();
    fs::write(home.path().join("valid.apk"), [1]).unwrap();
    fs::write(home.path().join("bad\r\nfile.apk"), [2]).unwrap();
    fs::File::create(home.path().join("empty.app.zip")).unwrap();
    fs::File::create(home.path().join("large.apk"))
        .unwrap()
        .set_len(500 * 1024 * 1024 + 1)
        .unwrap();
    fs::create_dir(home.path().join("folder.apk")).unwrap();
    symlink("valid.apk", home.path().join("link.apk")).unwrap();
    let sink = TcpListener::bind("127.0.0.1:0").unwrap();
    sink.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", sink.local_addr().unwrap());
    for args in [
        &["empty.app.zip"][..],
        &["bad\r\nfile.apk"],
        &["folder.apk"],
        &["link.apk"],
        &["large.apk"],
        &["missing.apk"],
        &["valid.apk", "--status", "unknown"],
        &["valid.apk", "--app-id", "0"],
        &["valid.apk", "--label", "x", "--label", "y"],
    ] {
        let error = invoke(
            cli(home.path())
                .env("TETHER_HUB_URL", &origin)
                .args(["builds", "upload"])
                .args(args),
            2,
        );
        assert!(!error.contains("connection"));
        assert!(sink.accept().is_err());
    }
}

#[test]
fn summaries_reject_aliased_reports_and_require_reporting_for_dashboard_links() {
    let home = tempdir().unwrap();
    let root = home.path();
    fs::write(root.join("case.yml"), "steps: [back]").unwrap();
    fs::write(root.join("public.md"), "prior job\n").unwrap();
    fs::hard_link(root.join("public.md"), root.join("local.xml")).unwrap();
    let summary = ["flow", "run", "case.yml", "--summary", "public.md"];
    let conflict = invoke(cli(root).args(summary).args(["--junit", "local.xml"]), 2);
    assert!(conflict.contains("separate from --junit"));
    assert_eq!(
        fs::read_to_string(root.join("public.md")).unwrap(),
        "prior job\n"
    );
    for stage in ["check", "import"] {
        let response = invoke(
            cli(root).args(["flow", stage, "case.yml", "--summary", "public.md"]),
            2,
        );
        assert!(response.contains("requires flow run"));
    }
    let response = invoke(
        cli(root).args(summary).args([
            "--hub",
            "http://localhost",
            "--no-record",
            "--dashboard-origin",
            "https://review.example.com",
        ]),
        2,
    );
    assert!(response.contains("requires run reporting"));
    let result = fs::read_to_string(root.join("public.md")).unwrap();
    assert!(result.contains("Environment problem"));
    assert!(!result.contains("http") && !result.contains("case.yml"));
}

#[test]
fn selector_patch_checks_one_copy_offline_without_overwriting_any_path() {
    let home = tempdir().unwrap();
    let root = home.path();
    let original = "steps:\n  - tap: ${BUTTON} # old name\n  - visible: ${DONE}\n";
    fs::write(root.join("test.yml"), original).unwrap();
    fs::write(
        root.join("patch.json"),
        r#"[{"op":"replace","path":"/steps/0/tap","value":{"id":"save"}}]"#,
    )
    .unwrap();
    symlink("test.yml", root.join("alias.yml")).unwrap();
    let args = [
        "flow",
        "check",
        "test.yml",
        "--selector-patch",
        "patch.json",
        "--var",
        "BUTTON=Old",
        "--var",
        "DONE=Success",
        "--write-copy",
    ];
    for path in ["test.yml", "alias.yml", "patch.json"] {
        invoke(cli(root).args(args).arg(path), 2);
    }
    invoke(
        cli(root)
            .args(args)
            .args(["copy.yml", "--junit", "test.yml"]),
        2,
    );
    invoke(cli(root).args(args).args(["copy.yml", "test.yml"]), 2);
    invoke(
        cli(root)
            .args(args)
            .args(["copy.yml", "--secret", "SECRET"]),
        2,
    );
    assert!(!root.join("copy.yml").exists());
    let result = invoke(
        cli(root)
            .env("TETHER_HUB_URL", "invalid")
            .args(args)
            .args(["copy.yml", "--json"]),
        0,
    );
    let report: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(report["flows"][0]["file"], "copy.yml");
    assert_eq!(report["flows"][0]["status"], "checked");
    assert_eq!(fs::read_to_string(root.join("test.yml")).unwrap(), original);
    let copy = root.join("copy.yml");
    assert_eq!(
        fs::read_to_string(&copy).unwrap(),
        original.replace("${BUTTON}", r#"{"id":"save"}"#)
    );
    assert_eq!(fs::metadata(copy).unwrap().permissions().mode() & 0o077, 0);
}

#[test]
fn a_folder_of_flows_reads_its_launch_defaults_as_defaults() {
    let home = tempdir().unwrap();
    let root = home.path();
    let flows = root.join("flows");
    fs::create_dir(&flows).unwrap();
    fs::write(
        flows.join("a.yaml"),
        "app_id: com.example.Notes\nsteps: [back]\n",
    )
    .unwrap();
    let defaults = flows.join("launch-defaults.yaml");
    fs::write(&defaults, "com.example.Notes: {arguments: {mode: demo}}\n").unwrap();
    let out = invoke(cli(root).args(["flow", "check", "flows", "--json"]), 0);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["flows"].as_array().unwrap().len(), 1);
    assert_eq!(report["flows"][0]["status"], "checked");

    assert_eq!(report["flows"][0]["assertions"], 0);
    fs::write(
        flows.join("a.yaml"),
        "app_id: com.example.Notes\nsteps:\n  - tap: Save\n  - visible: Done\n  - absent: Error\n",
    )
    .unwrap();
    let out = invoke(cli(root).args(["flow", "check", "flows", "--json"]), 0);
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["flows"][0]["assertions"], 2);

    fs::write(&defaults, "com.example.Notes: {colour: red}\n").unwrap();
    let refused = invoke(cli(root).args(["flow", "check", "flows"]), 2);
    assert!(refused.contains("unknown setting colour"), "{refused}");
    // A folder that holds only the defaults has no flow to run.
    fs::remove_file(flows.join("a.yaml")).unwrap();
    // Refused before the hub is reached: nothing listens at this address.
    let refused = invoke(
        cli(root)
            .env("TETHER_HUB_API_TOKEN", "test")
            .args(["flow", "run", "flows", "--device", "Test"])
            .args(["--hub", "http://127.0.0.1:9"]),
        2,
    );
    assert!(refused.contains("no flow files"), "{refused}");
}

#[test]
fn edit_one_expected_change_offline_and_verify_the_copy() {
    let home = tempdir().unwrap();
    let root = home.path();
    let source = "# Tùy chọn\r\nsteps:\r\n  - back\r\n  - tap: Save # Keep\r\n    expect:\r\n      appear:\r\n        - text: Page 1\r\n          role: text\r\n        - id: done\r\n      gone: [{id: loading}]\r\n  - visible: Saved\r\n";
    fs::write(root.join("test.yml"), source).unwrap();
    let edit = |input: &str, change: &str, output: &str, code| {
        invoke(
            cli(root).args([
                "flow",
                "check",
                input,
                "--edit-expect",
                change,
                "--write-copy",
                output,
            ]),
            code,
        );
    };
    for invalid in [
        "0:appear:1:remove",
        "2:gone:0:remove",
        "2:gone:2:remove",
        "2:gone:1:ignore-numbers",
        "2:appear:1:delete",
        "2:appear:1:remove:extra",
        "1:appear:1:remove",
        "02:appear:1:remove",
    ] {
        edit("test.yml", invalid, "bad.yml", 2);
    }
    edit("test.yml", "2:appear:1:remove", "test.yml", 2);
    edit("test.yml", "2:appear:1:ignore-numbers", "relaxed.yml", 0);
    let copy = fs::read_to_string(root.join("relaxed.yml")).unwrap();
    assert!(copy.starts_with(source.split("expect:").next().unwrap()));
    assert!(copy.ends_with("\r\n  - visible: Saved\r\n"));
    assert!(copy.contains(r#""ignore_numbers":true"#));
    edit("relaxed.yml", "2:appear:1:ignore-numbers", "bad.yml", 2);
    edit("relaxed.yml", "2:gone:1:remove", "short.yml", 0);
    edit("short.yml", "2:appear:2:remove", "one.yml", 0);
    edit("one.yml", "2:appear:1:remove", "none.yml", 0);
    let last = fs::read_to_string(root.join("none.yml")).unwrap();
    assert!(last.contains(r#"{"tap":"Save"}"#));
    assert!(!last.contains("expect"));
    assert_eq!(fs::read_to_string(root.join("test.yml")).unwrap(), source);
    for (index, source) in [
        "steps: [{tap: Save, expect: {gone: [{text: Page1}]}}]",
        "steps:\n  - tap: Save\n    expect:\n      gone:\n        - text: Page1\n",
        "steps:\n  - tap: Save\n    expect:\n      gone:\n        - text: 'Page 1' # trailing\n",
    ]
    .iter()
    .enumerate()
    {
        fs::write(root.join("inline.yml"), source).unwrap();
        for action in ["remove", "ignore-numbers"] {
            edit(
                "inline.yml",
                &format!("1:gone:1:{action}"),
                &format!("out-{index}-{action}.yml"),
                0,
            );
        }
    }
    for source in [
        "steps: [{tap: Save, expect: {appear: [{text: Ready}]}}]",
        "steps: [{tap: Save, expect: {appear: [{text: Page1}, {text: Page2, ignore_numbers: true}]}}]",
        "steps: [{tap: Save, expect: {visible: Ready}}]",
        "steps: [{tap: Save, expect: {appear: [&name {text: Page1}]}}]",
    ] {
        fs::write(root.join("guard.yml"), source).unwrap();
        edit("guard.yml", "1:appear:1:ignore-numbers", "bad.yml", 2);
    }
    fs::write(root.join("conflict.yml"), "steps: [{tap: Save, expect: {appear: [{text: Page1, role: text}], gone: [{text: Page2}]}}]").unwrap();
    invoke(cli(root).args(["flow", "check", "conflict.yml"]), 0);
    edit("conflict.yml", "1:gone:1:ignore-numbers", "bad.yml", 2);
    for extra in [
        ["--selector-patch", "patch.json"],
        ["--secret", "PRIVATE"],
        ["--edit-expect", "2:gone:1:remove"],
    ] {
        invoke(
            cli(root)
                .args([
                    "flow",
                    "check",
                    "test.yml",
                    "--edit-expect",
                    "2:appear:1:remove",
                    "--write-copy",
                    "bad.yml",
                ])
                .args(extra),
            2,
        );
    }
    assert!(!root.join("bad.yml").exists());
}

#[test]
fn check_is_offline_sorted_and_bounded_and_run_has_no_local_fallback() {
    let home = tempdir().unwrap();
    let folder = home.path().join("flows");
    fs::create_dir_all(folder.join("nested")).unwrap();
    for name in ["z.yml", "a.yaml", "nested/b.YML"] {
        fs::write(folder.join(name), "steps: [back]").unwrap();
    }
    for name in [".hidden.yml", "notes.md"] {
        fs::write(folder.join(name), "invalid").unwrap();
    }
    symlink("..", folder.join("recursive")).unwrap();
    symlink(".hidden.yml", folder.join("alias.yml")).unwrap();
    let output = invoke(
        cli(home.path())
            .env_remove("TETHER_HUB_API_TOKEN")
            .env("TETHER_HUB_URL", "invalid")
            .args(["flow", "check", "flows", "--json"]),
        0,
    );
    let checked: Value = serde_json::from_str(&output).unwrap();
    let files: Vec<_> = checked["flows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| case["file"].as_str().unwrap())
        .collect();
    assert_eq!(files, ["flows/a.yaml", "flows/nested/b.YML", "flows/z.yml"]);
    assert!(invoke(cli(home.path()).args(["flow", "run", "flows"]), 2).contains("TETHER_HUB_URL"));
    invoke(
        cli(home.path()).args(["flow", "check", "flows/alias.yml"]),
        2,
    );
    invoke(
        cli(home.path())
            .args(["flow", "check"])
            .args(std::iter::repeat_n("flows/z.yml", 501)),
        2,
    );
    let result = invoke(
        cli(home.path()).env("TETHER_HUB_RUN_TOKEN", TOKEN).args([
            "flow",
            "run",
            "flows",
            "--hub",
            "http://localhost",
            "--device",
            "Test",
        ]),
        2,
    );
    assert!(result.contains("separate device control"));
}

#[test]
fn junit_import_uses_only_the_writer_and_aborts_partial_uploads() {
    let home = tempdir().unwrap();
    fs::write(home.path().join("report.xml"),"<testsuite><testcase name='login'><failure message='private-response'>private-response</failure></testcase></testsuite>").unwrap();
    for abort in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let id = "00000000-0000-4000-8000-00000000a001";
            let request = |suffix: &str, status: &str, body: &str| {
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let req = exchange(&listener, &reply);
                assert!(
                    req.headers
                        .starts_with(&format!("POST /api/v1/runs{suffix} "))
                );
                assert!(
                    req.headers
                        .contains(&format!("authorization: Bearer {WRITER}\r\n"))
                );
                assert!(!req.headers.contains(TOKEN));
                let body: Value = serde_json::from_slice(&req.body).unwrap();
                assert!(!body.to_string().contains("private-response"));
                body
            };
            let create = request("", "201 Created", &format!(r#"{{"id":"{id}"}}"#));
            assert_eq!(create["buildId"], 42);
            assert_eq!(create["flows"][0]["name"], "login");
            // This hub does not say that it stored the result, so it is posted again.
            assert_eq!(create["flows"][0]["result"]["status"], "failed");
            let result = request(
                &format!("/{id}/flows/0"),
                "200 OK",
                if abort { "{}" } else { r#"{"ok":true}"# },
            );
            assert_eq!(result, create["flows"][0]["result"]);
            let finish = request(&format!("/{id}/finish"), "200 OK", r#"{"ok":true}"#);
            assert_eq!(finish["status"], if abort { "aborted" } else { "failed" });
        });
        let output = invoke(
            cli(home.path()).args([
                "runs",
                "import",
                "report.xml",
                "--hub",
                &origin,
                "--build",
                "42",
                "--json",
            ]),
            if abort { 2 } else { 1 },
        );
        server.join().unwrap();
        assert!(output.contains(if abort { "aborted" } else { "failed" }));
    }
}

const RUN: &str = "/api/v1/runs/00000000-0000-4000-8000-00000000a001";

/// Imports `report` with its messages into a hub that gives `answers` first and then takes every
/// request. Returns the path and body of each request, up to the one that ends the run.
fn import(report: &str, answers: Vec<(u16, Value)>, expected: i32) -> Vec<(String, Value)> {
    let home = tempdir().unwrap();
    fs::write(home.path().join("report.xml"), report).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut answers = answers.into_iter();
        let mut requests = Vec::new();
        loop {
            let (status, body) = answers.next().unwrap_or((200, json!({"ok":true})));
            let body = body.to_string();
            let reply = format!(
                "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let request = exchange(&listener, &reply);
            let path = request.headers.split(' ').nth(1).unwrap().to_owned();
            let ended = path.ends_with("/finish");
            requests.push((path, serde_json::from_slice(&request.body).unwrap()));
            if ended {
                return requests;
            }
        }
    });
    invoke(
        cli(home.path()).args([
            "runs",
            "import",
            "report.xml",
            "--hub",
            &origin,
            "--share-messages",
        ]),
        expected,
    );
    server.join().unwrap()
}

fn created(stored: bool) -> (u16, Value) {
    let mut answer = json!({"id":RUN.rsplit('/').next()});
    if stored {
        answer["resultsStored"] = json!(true);
    }
    (201, answer)
}

#[test]
fn junit_import_sends_the_results_with_the_run_unless_the_hub_cannot_take_them() {
    let suite = |cases: String| format!("<testsuite>{cases}</testsuite>");
    let report = suite(
        "<testcase name='ok'/>".repeat(498)
            + "<testcase name='bad'><failure message='No reply'/></testcase><testcase name='later'><skipped/></testcase>",
    );
    let one_by_one = |requests: &[(String, Value)], count: usize| {
        assert_eq!(requests.len(), count + 1);
        for (index, (path, _)) in requests[..count].iter().enumerate() {
            assert_eq!(*path, format!("{RUN}/flows/{index}"));
        }
        assert_eq!(requests[count].0, format!("{RUN}/finish"));
    };

    let together = import(&report, vec![created(true)], 1);
    let paths: Vec<_> = together.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["/api/v1/runs", &format!("{RUN}/finish")]);
    let flows = together[0].1["flows"].as_array().unwrap();
    assert_eq!(flows.len(), 500);
    assert_eq!(flows[498]["result"]["failureMessage"], "No reply");
    assert_eq!(flows[499]["result"]["status"], "skipped");
    assert_eq!(together[1].1, json!({"status":"failed","exitCode":1}));

    // An older hub does not say that it stored them.
    let apart = import(&report, vec![created(false)], 1);
    assert_eq!(apart[0], together[0]);
    one_by_one(&apart[1..], 500);
    for ((_, sent), flow) in apart[1..].iter().zip(flows) {
        assert_eq!(*sent, flow["result"]);
    }
    println!(
        "MEASURE requests for an import of 500 cases: {} one by one, {} together",
        apart.len(),
        together.len()
    );

    // The hub cannot tell which device the results are about, and takes the run without them.
    let refusal = json!({"error":"Name the device.","code":"nothing_kept","retryable":false});
    let single = suite("<testcase name='ok'/>".into());
    let refused = import(&single, vec![(409, refusal), created(false)], 0);
    assert_eq!(refused[0].1["flows"][0]["result"]["status"], "passed");
    assert_eq!(refused[1].0, "/api/v1/runs");
    assert_eq!(refused[1].1["flows"], json!([{"name":"ok"}]));
    one_by_one(&refused[2..], 1);

    // Together these are larger than one request may be.
    let message = "x".repeat(4000);
    let long =
        format!("<testcase name='bad'><failure message='{message}'/></testcase>").repeat(300);
    let large = import(&suite(long), vec![created(false)], 1);
    assert_eq!(large[0].1["flows"], json!(vec![json!({"name":"bad"}); 300]));
    one_by_one(&large[1..], 300);
    assert_eq!(large[300].1["failureMessage"], message);
}

/// Starts `mcp --allow-devices` against a hub that answers the device list with `status`, waits
/// until the hub has been asked and, when `refusal` is given, until standard error says it, then
/// closes the client's input. Returns what was written to standard error.
fn mcp_start(status: &str, body: &str, refusal: Option<&str>) -> String {
    let home = tempdir().unwrap();
    let (origin, hub) = hub(status, body);
    let mut child = cli(home.path())
        .args(["mcp", "--hub", &origin, "--allow-devices"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    assert!(
        hub.join()
            .unwrap()
            .headers
            .starts_with("GET /api/v1/devices ")
    );
    let mut errors = child.stderr.take().unwrap();
    let (sender, written) = std::sync::mpsc::channel();
    let reader = thread::spawn(move || {
        let mut chunk = [0; 1024];
        loop {
            let length = std::io::Read::read(&mut errors, &mut chunk).unwrap();
            if length == 0 || sender.send(chunk[..length].to_vec()).is_err() {
                break;
            }
        }
    });
    let mut stderr = Vec::new();
    if let Some(refusal) = refusal {
        // The sentence is written after the hub's answer, while the input is still open.
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !String::from_utf8_lossy(&stderr).contains(refusal) {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match written.recv_timeout(left) {
                Ok(chunk) => stderr.extend(chunk),
                Err(error) => panic!("{error}: {}", String::from_utf8_lossy(&stderr)),
            }
        }
    } else {
        // Nothing should be said about the token; give a wrong warning time to appear.
        thread::sleep(Duration::from_millis(500));
    }
    drop(child.stdin.take());
    child.wait_with_output().unwrap();
    reader.join().unwrap();
    stderr.extend(written.try_iter().flatten());
    for secret in [TOKEN, WRITER] {
        assert!(!String::from_utf8_lossy(&stderr).contains(secret));
    }
    String::from_utf8(stderr).unwrap()
}

#[test]
fn mcp_with_device_access_names_a_token_that_may_not_control_devices_when_it_starts() {
    let refusal = "the token is not allowed to do this (HTTP 403). Controlling devices";
    let stderr = mcp_start("403 Forbidden", r#"{"error":"forbidden"}"#, Some(refusal));
    assert!(stderr.contains(refusal), "{stderr}");
    let refusal = "did not accept the token (HTTP 401)";
    let stderr = mcp_start("401 Unauthorized", r#"{"error":"no"}"#, Some(refusal));
    assert!(stderr.contains(refusal), "{stderr}");
    let stderr = mcp_start("200 OK", EMPTY, None);
    assert!(!stderr.contains("token"), "{stderr}");
    assert!(
        stderr.contains("the client closed the connection before the session started"),
        "{stderr}"
    );
}

#[path = "cli/builder.rs"]
mod builder;

#[cfg(target_os = "macos")]
#[path = "cli/external.rs"]
mod external;

#[test]
fn flow_constraints_cannot_redirect_session_pins_or_select_unreported_features() {
    let root = tempdir().unwrap();
    fs::write(
        root.path().join("smoke.yml"),
        "version: 1\nname: smoke\nsteps:\n  - launch: com.example.Notes\n",
    )
    .unwrap();
    let pinned = "a".repeat(43);
    let devices = serde_json::json!({"items":[
        {"name":"First","displayName":"First","sessionId":pinned,"kind":"simulator","platform":"iOS","model":"Phone A","osVersion":"18.9","busy":false,"hidden":false,"state":"booted"},
        {"name":"Second","displayName":"Second","sessionId":"b".repeat(43),"kind":"simulator","platform":"iOS","model":"Phone B","osVersion":"18.10","busy":false,"hidden":false,"state":"booted"}
    ]});
    for args in [
        vec!["--session", &pinned, "--model", "Phone B"],
        vec!["--session", &pinned, "--min-os", "18.10"],
        vec![
            "--platform",
            "ios",
            "--parallel",
            "2",
            "--capabilities",
            "manage_devices",
        ],
    ] {
        // The run asks first whether the hub adds variables to the app, then for the devices.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let listed = devices.to_string();
        let server = thread::spawn(move || {
            for (path, status, body) in [
                ("/api/v1/launch-defaults", "404 Not Found", "{}"),
                ("/api/v1/devices", "200 OK", listed.as_str()),
            ] {
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let headers = exchange(&listener, &reply).headers;
                assert!(headers.starts_with(&format!("GET {path} ")), "{headers}");
            }
        });
        let output = invoke(
            cli(root.path())
                .args(["flow", "run", "smoke.yml", "--hub", &origin, "--no-record"])
                .args(args),
            2,
        );
        assert!(output.contains("no matching fleet device"), "{output}");
        server.join().unwrap();
    }
}

#[test]
fn worker_doctor_checks_shared_shutdown_without_disclosing_or_consuming_markers() {
    let home = tempdir().unwrap();
    let state = home.path();
    fs::set_permissions(state, Permissions::from_mode(0o700)).unwrap();
    let journal = state.join("FleetShutdown");
    let digest = "a".repeat(64);
    let check = |pending: bool| {
        let text = invoke(
            cli(state)
                .args(["doctor", "worker", "--json", "--state-dir"])
                .arg(state),
            i32::from(pending),
        );
        assert!(!text.contains(&digest));
        let result: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(result["ok"], !pending);
        let shared = result["common"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["id"] == "shared_cleanup")
            .unwrap();
        assert_eq!(shared["status"], if pending { "fail" } else { "ok" });
    };
    check(false);
    assert!(!journal.exists());
    fs::create_dir(&journal).unwrap();
    fs::set_permissions(&journal, Permissions::from_mode(0o700)).unwrap();
    check(false);
    let marker = journal.join(digest.as_str());
    fs::create_dir(&marker).unwrap();
    check(true);
    fs::remove_dir(marker).unwrap();
    let hidden = journal.join(".private-response");
    fs::write(&hidden, b"private-response").unwrap();
    check(true);
    assert_eq!(fs::read(&hidden).unwrap(), b"private-response");
    fs::remove_file(&hidden).unwrap();
    symlink("missing", &hidden).unwrap();
    check(true);
    fs::remove_file(hidden).unwrap();
    for mode in [0o500, 0o750] {
        fs::set_permissions(&journal, Permissions::from_mode(mode)).unwrap();
        check(true);
    }
    fs::set_permissions(&journal, Permissions::from_mode(0o700)).unwrap();
    check(false);
    fs::remove_dir(&journal).unwrap();
    let other = state.join("private-response");
    fs::create_dir(&other).unwrap();
    fs::set_permissions(&other, Permissions::from_mode(0o700)).unwrap();
    symlink(other, journal).unwrap();
    check(true);
}

#[test]
fn worker_doctor_reports_both_fences_without_opening_device_files() {
    let home = tempdir().unwrap();
    let state = home.path().join("private-response");
    let check = |code| {
        let text = invoke(
            cli(home.path())
                .args(["doctor", "worker", "--json", "--state-dir"])
                .arg(&state),
            code,
        );
        let result: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(result["ok"], code == 0);
        result
    };
    check(1);
    assert!(!state.exists());
    fs::create_dir(&state).unwrap();
    fs::set_permissions(&state, Permissions::from_mode(0o700)).unwrap();
    check(0);
    assert_eq!(fs::read_dir(&state).unwrap().count(), 0);
    let android = state.join("FleetAVDs");
    let ios = state.join("FleetDevices");
    fs::create_dir(&android).unwrap();
    fs::create_dir(&ios).unwrap();
    fs::set_permissions(&ios, Permissions::from_mode(0o700)).unwrap();
    let pending = ios.join(".tether-pending");
    fs::create_dir(&pending).unwrap();
    let result = check(1);
    assert_eq!(result["common"][1]["status"], "fail");
    assert_eq!(result["common"][2]["status"], "fail");
    fs::remove_dir(&pending).unwrap();
    fs::remove_dir(&android).unwrap();
    let world = state.join("FleetWorld");
    fs::create_dir(&world).unwrap();
    assert_eq!(check(1)["common"][1]["status"], "fail");
    fs::remove_dir(&world).unwrap();
    let uuid = ios.join("00112233-4455-6677-8899-aabbccddeeff");
    symlink("missing", &uuid).unwrap();
    assert_eq!(check(1)["common"][2]["status"], "fail");
    fs::remove_file(uuid).unwrap();
    symlink("missing", &android).unwrap();
    assert_eq!(check(1)["common"][1]["status"], "fail");
    fs::remove_file(android).unwrap();
    let seed = state.join("FleetSeed");
    fs::create_dir(&seed).unwrap();
    assert_eq!(check(1)["common"][2]["status"], "fail");
    fs::remove_dir(&seed).unwrap();
    fs::write(ios.join("device_set.plist"), b"private-response").unwrap();
    check(0);
    fs::set_permissions(&ios, Permissions::from_mode(0o755)).unwrap();
    check(1);
    fs::remove_file(ios.join("device_set.plist")).unwrap();
    fs::remove_dir(&ios).unwrap();
    symlink(&state, ios).unwrap();
    check(1);
}

#[test]
fn worker_doctor_refuses_linked_roots_and_ambiguous_options() {
    let home = tempdir().unwrap();
    let link = home.path().join("link");
    fs::set_permissions(home.path(), Permissions::from_mode(0o700)).unwrap();
    symlink(home.path(), &link).unwrap();
    for suffix in ["", "/"] {
        invoke(
            cli(home.path())
                .args(["doctor", "worker", "--state-dir"])
                .arg(format!("{}{suffix}", link.display())),
            1,
        );
    }
    for args in [
        &["doctor", "worker"][..],
        &["doctor", "worker", "--state-dir", "relative"],
        &["doctor", "worker", "--state-dir", "/tmp/../tmp"],
        &[
            "doctor",
            "worker",
            "--state-dir",
            "/tmp",
            "--hub",
            "https://example.com",
        ],
        &["doctor", "worker", "--state-dir", "/tmp", "--listen", "0"],
    ] {
        invoke(cli(home.path()).args(args), 2);
    }
}

#[test]
fn worker_doctor_checks_the_logged_slot_even_before_guest_creation() {
    let home = tempdir().unwrap();
    let pool = home.path().join("private-response");
    let slot = pool.join("16");
    let marker = slot.join(".tether-occupied");
    fs::set_permissions(home.path(), Permissions::from_mode(0o700)).unwrap();
    let check = |code| {
        let text = invoke(
            cli(home.path())
                .args(["doctor", "worker", "--pool-slot"])
                .arg(format!("{}/", slot.display()))
                .args(["--json", "--state-dir"])
                .arg(home.path()),
            code,
        );
        let result: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(result["ok"], code == 0);
        assert_eq!(result["common"][3]["id"], "pool_slot_cleanup");
        assert_eq!(
            result["common"][3]["status"],
            if code == 0 { "ok" } else { "fail" }
        );
    };
    check(1);
    assert!(!pool.exists());
    for dir in [
        &pool,
        &slot,
        &pool.join("1"),
        &pool.join("1/.tether-occupied"),
    ] {
        fs::create_dir(dir).unwrap();
        fs::set_permissions(dir, Permissions::from_mode(0o700)).unwrap();
    }
    check(0);
    let sibling = pool.join("2");
    symlink(&slot, &sibling).unwrap();
    check(1);
    fs::remove_file(&sibling).unwrap();
    fs::create_dir(&sibling).unwrap();
    fs::set_permissions(&sibling, Permissions::from_mode(0o700)).unwrap();
    symlink("missing", sibling.join(".tether-occupied")).unwrap();
    check(1);
    fs::remove_file(sibling.join(".tether-occupied")).unwrap();
    check(0);
    fs::create_dir(&marker).unwrap();
    check(1);
    fs::remove_dir(&marker).unwrap();
    symlink("missing", &marker).unwrap();
    check(1);
    fs::remove_file(&marker).unwrap();
    for dir in [&pool, &slot] {
        fs::set_permissions(dir, Permissions::from_mode(0o755)).unwrap();
        check(1);
        fs::set_permissions(dir, Permissions::from_mode(0o700)).unwrap();
    }
    fs::remove_dir(&slot).unwrap();
    symlink(home.path(), &slot).unwrap();
    check(1);
    fs::remove_file(&slot).unwrap();
    let moved = home.path().join("moved");
    fs::rename(&pool, &moved).unwrap();
    fs::create_dir(moved.join("16")).unwrap();
    fs::set_permissions(moved.join("16"), Permissions::from_mode(0o700)).unwrap();
    symlink(&moved, &pool).unwrap();
    check(1);
    for invalid in [
        "relative/1",
        "/tmp/../1",
        "/tmp/0",
        "/tmp/01",
        "/tmp/17",
        "/tmp/a",
    ] {
        invoke(
            cli(home.path())
                .args(["doctor", "worker", "--state-dir"])
                .arg(home.path())
                .args(["--pool-slot", invalid]),
            2,
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn doctor_correlates_only_a_complete_record_on_the_original_directories() {
    use rustix::fs::{XattrFlags, fsetxattr};
    use std::os::unix::fs::MetadataExt;
    let home = tempdir().unwrap();
    let state = home.path().join("private-response");
    let slot = home.path().join("1");
    let marker = slot.join(".tether-occupied");
    for dir in [&state, &slot, &marker] {
        fs::create_dir(dir).unwrap();
        fs::set_permissions(dir, Permissions::from_mode(0o700)).unwrap();
    }
    fs::set_permissions(home.path(), Permissions::from_mode(0o700)).unwrap();
    let inspect = || {
        let text = invoke(
            cli(home.path())
                .args(["doctor", "worker", "--json", "--state-dir"])
                .arg(&state)
                .arg("--pool-slot")
                .arg(&slot),
            1,
        );
        let value: Value = serde_json::from_str(&text).unwrap();
        let item = &value["common"][3];
        assert_eq!(item["status"], "fail");
        item.get("worker_generation").cloned()
    };
    let identity = |path: &Path| {
        let info = fs::metadata(path).unwrap();
        format!("{}:{}", info.dev() as i32, info.ino())
    };
    let generation = "00000000-0000-4000-8000-000000000001";
    let record = format!(
        "{generation}:1:{}:{}:{}",
        identity(&state),
        identity(&slot),
        identity(&marker)
    );
    let set = |bytes: &[u8]| {
        fsetxattr(
            fs::File::open(&marker).unwrap(),
            if cfg!(target_os = "linux") {
                "user.dev.tether.fleet.worker.v1"
            } else {
                "dev.tether.fleet.worker.v1"
            },
            bytes,
            XattrFlags::empty(),
        )
        .unwrap();
    };
    assert_eq!(inspect(), None);
    for bad in [
        b"private-response".as_slice(),
        &[255; 32],
        &[65; 512],
        record.replace(generation, "private-response").as_bytes(),
    ] {
        set(bad);
        assert_eq!(inspect(), None);
    }
    set(record.as_bytes());
    assert_eq!(inspect(), Some(serde_json::json!(generation)));
    // Recreate the logged slot empty while the same state and original
    // occupancy still exist in a renumbered directory.
    let moved = home.path().join("16");
    fs::rename(&slot, &moved).unwrap();
    fs::create_dir(&slot).unwrap();
    fs::set_permissions(&slot, Permissions::from_mode(0o700)).unwrap();
    assert_eq!(inspect(), None);
    // A different state can use the free slot.
    let other = home.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::set_permissions(&other, Permissions::from_mode(0o700)).unwrap();
    invoke(
        cli(home.path())
            .args(["doctor", "worker", "--json", "--state-dir"])
            .arg(&other)
            .arg("--pool-slot")
            .arg(&slot),
        0,
    );
    fs::remove_dir(&slot).unwrap();
    fs::rename(&moved, &slot).unwrap();
    assert_eq!(inspect(), Some(serde_json::json!(generation)));
    fs::rename(&marker, slot.join("previous")).unwrap();
    fs::create_dir(&marker).unwrap();
    fs::set_permissions(&marker, Permissions::from_mode(0o700)).unwrap();
    set(record.as_bytes());
    assert_eq!(inspect(), None);
}

#[test]
fn readiness_uses_a_read_only_route_and_rejects_unpinned_revisions() {
    let home = tempdir().unwrap();
    let (origin, server) = hub(
        "200 OK",
        r#"{"items":[],"status":"unknown","advice":"Refresh discovery."}"#,
    );
    let output = invoke(
        cli(home.path()).env("TETHER_HUB_URL", &origin).args([
            "devices",
            "explain",
            "--platform",
            "ios",
            "--json",
        ]),
        0,
    );
    assert_eq!(
        serde_json::from_str::<Value>(&output).unwrap()["status"],
        "unknown"
    );
    assert!(
        server
            .join()
            .unwrap()
            .headers
            .starts_with("GET /api/v1/devices/explain?platform=ios ")
    );
    assert!(
        invoke(
            cli(home.path()).env("TETHER_HUB_URL", origin).args([
                "devices",
                "explain",
                "--revision",
                &"x".repeat(43)
            ]),
            2
        )
        .contains("session ID")
    );
}

#[test]
fn explain_asks_about_a_build_and_about_lab_phones() {
    let home = tempdir().unwrap();
    let explain = |origin: &str, args: &[&str], status| {
        let arguments = ["devices", "explain"].iter().chain(args);
        invoke(
            cli(home.path())
                .env("TETHER_HUB_URL", origin)
                .args(arguments),
            status,
        )
    };
    let phone = r#"{"items":[{"kind":"physical","unknown":[],"missing":[],"requirements":{},"reason":"wrong_target"}],"status":"incompatible","advice":"The build does not run there."}"#;
    let (origin, server) = hub("200 OK", phone);
    let answer = explain(&origin, &["--build", "7", "--physical"], 0);
    assert!(answer.contains("wrong_target"), "{answer}");
    let headers = server.join().unwrap().headers.to_ascii_lowercase();
    assert!(headers.starts_with("get /api/v1/devices/explain?buildid=7 "));
    assert!(headers.contains("x-tether-real-devices: 1"), "{headers}");

    // Without --physical nothing is said about real devices.
    let (origin, server) = hub(
        "200 OK",
        r#"{"items":[],"status":"unknown","advice":"None."}"#,
    );
    explain(&origin, &[], 0);
    let headers = server.join().unwrap().headers.to_ascii_lowercase();
    assert!(!headers.contains("x-tether-real-devices"), "{headers}");

    // Hubs from before either question.
    let (origin, server) = hub("400 Bad Request", r#"{"error":"Invalid device filter."}"#);
    let answer = explain(&origin, &["--build", "7"], 10);
    assert!(answer.contains("Update it"), "{answer}");
    server.join().unwrap();
    for action in ["list", "explain"] {
        let (origin, server) = hub("200 OK", r#"{"items":[{"kind":"simulator"}]}"#);
        let answer = invoke(
            cli(home.path())
                .env("TETHER_HUB_URL", origin)
                .args(["devices", action, "--physical"]),
            10,
        );
        assert!(
            answer.contains("does not lend lab phones. Update the hub."),
            "{answer}"
        );
        assert!(!answer.contains("leave out --physical"), "{answer}");
        let headers = server.join().unwrap().headers.to_ascii_lowercase();
        assert!(headers.contains("x-tether-real-devices: 1"), "{headers}");
    }

    for args in [&["--build", "0"][..], &["--build", "x"]] {
        explain("http://127.0.0.1:9", args, 2);
    }
    invoke(
        cli(home.path())
            .env("TETHER_HUB_URL", "http://127.0.0.1:9")
            .args(["devices", "list", "--build", "7"]),
        2,
    );
}

#[test]
fn booking_id_is_known_before_sending_the_creation_request() {
    let home = tempdir().unwrap();
    let id = invoke(cli(home.path()).args(["bookings", "new-id"]), 0);
    let id = id.trim();
    let (origin, server) = hub("200 OK", r#"{"status":"pending"}"#);
    let reply = invoke(
        cli(home.path()).env("TETHER_HUB_URL", origin).args([
            "bookings",
            "create",
            id,
            "--session",
            &"s".repeat(43),
            "--revision",
            &"v".repeat(43),
            "--lease-seconds",
            "120",
            "--max-lease-seconds",
            "180",
        ]),
        0,
    );
    assert_eq!(
        serde_json::from_str::<Value>(&reply).unwrap()["requestId"],
        id
    );
    let request = server.join().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body).unwrap()["maxLeaseSeconds"],
        180
    );
    assert!(
        request
            .headers
            .starts_with(&format!("POST /api/v1/bookings/{id} "))
    );
}

#[test]
fn booking_checks_the_exact_library_build_without_installing_or_accepting_a_substitute() {
    let home = tempdir().unwrap();
    let (session, revision) = ("s".repeat(43), "v".repeat(43));
    let ask = |origin: &str, value: &str, exit| {
        bookings(
            home.path(),
            origin,
            &[
                "create",
                BOOKING_ID,
                "--session",
                &session,
                "--revision",
                &revision,
                "--preload-build",
                value,
            ],
            exit,
        )
    };
    let receipt =
        json!({"status":"pending","sessionId":session,"revision":revision,"preloadBuildId":17});
    let (origin, server) = hub("200 OK", &receipt.to_string());
    let result = ask(&origin, "17", 0);
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap()["preloadBuildId"],
        17
    );
    let request = server.join().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body).unwrap(),
        json!({
            "sessionId": session, "revision": revision, "preloadBuildId": 17,
        })
    );
    for value in ["0", "example.invalid/build.apk", "1.2"] {
        assert!(ask("http://127.0.0.1:9", value, 2).contains("--preload-build"));
    }
    bookings(
        home.path(),
        "http://127.0.0.1:9",
        &[
            "create",
            BOOKING_ID,
            "--platform",
            "ios",
            "--preload-build",
            "17",
        ],
        2,
    );
    for (field, changed) in [
        ("sessionId", json!("d".repeat(43))),
        ("revision", json!("r".repeat(43))),
        ("preloadBuildId", json!(18)),
        ("revision", Value::Null),
    ] {
        let mut wrong = receipt.clone();
        wrong["status"] = "reserved".into();
        wrong[field] = changed;
        let (origin, server) = hub("200 OK", &wrong.to_string());
        assert!(ask(&origin, "17", 10).contains("did not confirm"));
        server.join().unwrap();
    }
    let (origin, server) = hub("200 OK", r#"{"status":"interrupted"}"#);
    let interrupted = ask(&origin, "17", 0);
    assert_eq!(
        serde_json::from_str::<Value>(&interrupted).unwrap()["status"],
        "interrupted"
    );
    server.join().unwrap();
}

#[test]
fn a_booking_without_a_length_is_sent_without_one_and_the_hub_chooses() {
    let home = tempdir().unwrap();
    let id = invoke(cli(home.path()).args(["bookings", "new-id"]), 0);
    let id = id.trim();
    let (origin, server) = hub("200 OK", r#"{"status":"pending"}"#);
    invoke(
        cli(home.path()).env("TETHER_HUB_URL", origin).args([
            "bookings",
            "create",
            id,
            "--session",
            &"s".repeat(43),
            "--revision",
            &"v".repeat(43),
        ]),
        0,
    );
    let body: Value = serde_json::from_slice(&server.join().unwrap().body).unwrap();
    assert!(body.get("leaseSeconds").is_none(), "{body}");
}

#[test]
fn a_booking_may_ask_for_any_length_the_hub_could_allow_and_the_hub_decides() {
    let home = tempdir().unwrap();
    let id = invoke(cli(home.path()).args(["bookings", "new-id"]), 0);
    let id = id.trim();
    let create = |length: &str| {
        let mut command = cli(home.path());
        command.args([
            "bookings",
            "create",
            id,
            "--session",
            &"s".repeat(43),
            "--revision",
            &"v".repeat(43),
            "--lease-seconds",
            length,
        ]);
        command
    };
    let (origin, server) = hub("200 OK", r#"{"status":"pending"}"#);
    invoke(create("43200").env("TETHER_HUB_URL", origin), 0);
    let body: Value = serde_json::from_slice(&server.join().unwrap().body).unwrap();
    assert_eq!(body["leaseSeconds"], 43200);
    // Past what any hub allows, nothing is sent.
    let (origin, _server) = hub("200 OK", r#"{"status":"pending"}"#);
    for length in ["0", "43201"] {
        let error = invoke(create(length).env("TETHER_HUB_URL", &origin), 2);
        assert!(
            error.contains("--lease-seconds takes 1 to 43200"),
            "{error}"
        );
    }
    // Within it, the hub's own limit is the one that refuses, and its sentence reaches the person.
    let (origin, server) = hub(
        "400 Bad Request",
        r#"{"error":"This hub allows a booking of 1h at most."}"#,
    );
    let error = invoke(create("7200").env("TETHER_HUB_URL", origin), 2);
    assert!(error.contains("HTTP 400"), "{error}");
    assert!(
        error.contains("This hub allows a booking of 1h at most."),
        "{error}"
    );
    server.join().unwrap();
}

#[test]
fn booking_wait_is_a_bounded_status_read() {
    let home = tempdir().unwrap();
    let id = invoke(cli(home.path()).args(["bookings", "new-id"]), 0);
    let id = id.trim();
    let (origin, server) = hub("200 OK", r#"{"status":"pending"}"#);
    let args = ["bookings", "status", id, "--wait-seconds"];
    // Keep the server listening so that a request which should have been
    // rejected locally cannot pass the test with a connection error.
    for disallowed in [
        &["new-id", "--session", id][..],
        &["renew", id, "--lease-seconds", "30", "--session", id],
        &["close-run", id, "--run", id],
        &["list", "--wait-seconds", "2"],
        &["cancel", id, "--wait-seconds", "2"],
        &["stats", "--session", id],
    ] {
        let error = invoke(
            cli(home.path())
                .env("TETHER_HUB_URL", &origin)
                .arg("bookings")
                .args(disallowed),
            2,
        );
        assert!(error.contains("bookings --help"));
    }
    for extra in [
        &["0"][..],
        &["6"],
        &["1", "--lease-seconds", "3"],
        &["1", "--run", id],
    ] {
        invoke(
            cli(home.path())
                .env("TETHER_HUB_URL", &origin)
                .args(args)
                .args(extra),
            2,
        );
    }
    invoke(
        cli(home.path())
            .env("TETHER_HUB_URL", &origin)
            .args(args)
            .arg("5"),
        0,
    );
    let request = server.join().unwrap();
    assert!(
        request
            .headers
            .starts_with(&format!("GET /api/v1/bookings/{id}?wait=5 "))
    );
    assert!(request.body.is_empty());
}

#[test]
fn booking_renewal_names_the_total_budget() {
    let home = tempdir().unwrap();
    let id = invoke(cli(home.path()).args(["bookings", "new-id"]), 0);
    let id = id.trim();
    let (origin, server) = hub("200 OK", r#"{"status":"attached","leaseSeconds":90}"#);
    let args = ["bookings", "renew", id, "--lease-seconds", "90"];
    invoke(
        cli(home.path()).env("TETHER_HUB_URL", &origin).args(args),
        0,
    );
    let request = server.join().unwrap();
    assert!(
        request
            .headers
            .starts_with(&format!("POST /api/v1/bookings/{id}/renew "))
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body).unwrap(),
        serde_json::json!({"leaseSeconds":90})
    );
}

#[test]
fn readiness_carries_profile_criteria_to_explain_and_catalog() {
    let home = tempdir().unwrap();
    let (origin, server) = hub(
        "200 OK",
        r#"{"items":[{"unknown":["abi"],"missing":[],"requirements":{"form":{"actual":"phone","source":"operator"},"abi":{"actual":null,"source":"unknown"},"device_location":{"actual":"eu","source":"operator","stale":true}}}],"status":"unknown","advice":"Check declarations."}"#,
    );
    let result = invoke(
        cli(home.path()).env("TETHER_HUB_URL", &origin).args([
            "devices",
            "explain",
            "--require",
            "abi=arm64,form=phone,device_location=eu",
        ]),
        0,
    );
    assert!(server.join().unwrap().headers.starts_with(
        "GET /api/v1/devices/explain?require=abi%3Darm64%2Cform%3Dphone%2Cdevice_location%3Deu "
    ));
    assert!(result.contains("\tabi\t"), "{result}");
    assert!(result.contains("form=phone (operator)"), "{result}");
    assert!(
        result.contains("device_location=eu (operator, stale)"),
        "{result}"
    );
    assert!(result.contains("abi=unknown"), "{result}");
    let (origin, server) = hub(
        "200 OK",
        r#"{"items":[{"deviceLocation":"eu","image":"android-36.google_apis.arm64-v8a"}]}"#,
    );
    let shown = invoke(
        cli(home.path()).env("TETHER_HUB_URL", &origin).args([
            "devices",
            "catalog",
            "--require",
            "abi=arm64-v8a,device_location=eu",
        ]),
        0,
    );
    assert!(
        shown.contains("android-36.google_apis.arm64-v8a\teu"),
        "{shown}"
    );
    assert!(
        server
            .join()
            .unwrap()
            .headers
            .starts_with("GET /api/v1/catalog?require=abi%3Darm64-v8a%2Cdevice_location%3Deu ")
    );
    for (action, query) in [
        ("list", "abi=arm64"),
        ("catalog", "device_location=eu,device_location=us"),
        ("explain", "device_location=wrong"),
        ("explain", "abi=x,abi=y"),
        ("explain", "access=admin"),
    ] {
        invoke(
            cli(home.path()).env("TETHER_HUB_URL", &origin).args([
                "devices",
                action,
                "--require",
                query,
            ]),
            2,
        );
    }
}

#[test]
fn booking_cleanup_uses_a_distinct_run_id_and_refuses_ambiguous_commands() {
    let home = tempdir().unwrap();
    let new_id = || {
        invoke(cli(home.path()).args(["bookings", "new-id"]), 0)
            .trim()
            .to_owned()
    };
    let run = new_id();
    let id = new_id();
    let (origin, server) = hub("200 OK", r#"{"status":"pending"}"#);
    invoke(
        cli(home.path()).env("TETHER_HUB_URL", &origin).args([
            "bookings",
            "create",
            &id,
            "--session",
            &"s".repeat(43),
            "--revision",
            &"r".repeat(43),
            "--lease-seconds",
            "60",
            "--run",
            &run,
        ]),
        0,
    );
    let request = server.join().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body).unwrap()["runId"],
        run
    );
    let (origin, server) = hub("200 OK", r#"{"status":"closed","matched":1}"#);
    let args = ["bookings", "close-run", &run];
    let result = invoke(
        cli(home.path()).env("TETHER_HUB_URL", &origin).args(args),
        0,
    );
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap()["runId"],
        run
    );
    assert!(
        server
            .join()
            .unwrap()
            .headers
            .starts_with(&format!("POST /api/v1/bookings/{run}/close-run "))
    );
    invoke(
        cli(home.path())
            .env("TETHER_HUB_URL", &origin)
            .args(args)
            .args(["--run", &id]),
        2,
    );
}

#[test]
fn booking_stats_are_read_only_and_reject_extra_selection_options() {
    let home = tempdir().unwrap();
    let (origin, server) = hub(
        "200 OK",
        r#"{"items":[],"minimumSamples":5,"windowSeconds":3600}"#,
    );
    let result = invoke(
        cli(home.path())
            .env("TETHER_HUB_URL", &origin)
            .args(["bookings", "stats"]),
        0,
    );
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap()["items"],
        serde_json::json!([])
    );
    assert!(
        server
            .join()
            .unwrap()
            .headers
            .starts_with("GET /api/v1/bookings/stats ")
    );
    invoke(
        cli(home.path()).env("TETHER_HUB_URL", origin).args([
            "bookings",
            "stats",
            "--run",
            "unrelated",
        ]),
        2,
    );
}

/// `--since` asks the hub's history, which a hub from before it does not have.
#[test]
fn booking_stats_since_reads_the_hubs_history() {
    let home = tempdir().unwrap();
    let (origin, server) = hub("200 OK", r#"{"grants":3,"windowSeconds":604800}"#);
    let since = |origin: &str, since: &str, code| {
        invoke(
            cli(home.path())
                .env("TETHER_HUB_URL", origin)
                .args(["bookings", "stats", "--since", since]),
            code,
        )
    };
    let result = since(&origin, "7d", 0);
    assert_eq!(serde_json::from_str::<Value>(&result).unwrap()["grants"], 3);
    assert!(
        server
            .join()
            .unwrap()
            .headers
            .starts_with("GET /api/v1/bookings/stats?since=7d ")
    );
    // A malformed duration never reaches the hub.
    for bad in ["7d&token=x", "7д"] {
        assert!(since(&origin, bad, 2).contains("Give --since as a duration"));
    }
}

#[test]
fn booking_list_only_gets_active_requests_for_the_selected_run() {
    let home = tempdir().unwrap();
    let id = invoke(cli(home.path()).args(["bookings", "new-id"]), 0);
    let run = id.trim();
    let (origin, server) = hub("200 OK", r#"{"items":[]}"#);
    let result = invoke(
        cli(home.path())
            .env("TETHER_HUB_URL", &origin)
            .args(["bookings", "list", "--run", run]),
        0,
    );
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap()["items"],
        serde_json::json!([])
    );
    assert!(
        server
            .join()
            .unwrap()
            .headers
            .starts_with(&format!("GET /api/v1/bookings/active?runId={run} "))
    );
    for args in [["--run", "bad"], ["--wait-seconds", "5"]] {
        invoke(
            cli(home.path())
                .env("TETHER_HUB_URL", &origin)
                .args(["bookings", "list"])
                .args(args),
            2,
        );
    }
}

#[test]
fn pool_commands_only_toggle_local_admission_and_preserve_occupied_slots() {
    let home = tempdir().unwrap();
    let root = home.path().join("pool");
    let flag = root.join(".tether-drain");
    let occupied = root.join("3/.tether-occupied");
    let snapshot = |action, expected| {
        invoke(
            cli(home.path())
                .args(["pool", action])
                .arg(&root)
                .arg("--json"),
            expected,
        )
    };
    assert!(snapshot("drain", 2).contains("private"));
    assert!(!root.exists());
    for dir in [&root, &root.join("3"), &root.join("16"), &occupied] {
        fs::create_dir(dir).unwrap();
        fs::set_permissions(dir, Permissions::from_mode(0o700)).unwrap();
    }
    for (action, draining) in [
        ("status", false),
        ("drain", true),
        ("drain", true),
        ("status", true),
        ("resume", false),
        ("resume", false),
    ] {
        let result: Value = serde_json::from_str(&snapshot(action, 0)).unwrap();
        assert_eq!(
            result,
            serde_json::json!({"slots":2,"occupied":[3],"draining":draining})
        );
        assert_eq!(flag.is_dir(), draining);
        assert!(occupied.is_dir());
    }
    invoke(
        cli(home.path())
            .args(["--hub", "http://localhost", "pool", "drain"])
            .arg(&root),
        2,
    );
    invoke(cli(home.path()).args(["pool", "drain", "pool"]), 2);
    assert!(!flag.exists());
    symlink(&occupied, &flag).unwrap();
    assert!(snapshot("resume", 2).contains("Cannot confirm"));
    assert!(flag.is_symlink() && occupied.exists());
    fs::remove_file(&flag).unwrap();
    snapshot("drain", 0);
    fs::write(flag.join("operator-note"), "keep").unwrap();
    assert!(!snapshot("resume", 2).contains("operator-note"));
    assert_eq!(
        fs::read_to_string(flag.join("operator-note")).unwrap(),
        "keep"
    );
    symlink(&root, root.join("2")).unwrap();
    assert!(snapshot("status", 2).contains("private"));
}

#[test]
fn pool_status_identifies_reserved_capacity_and_drain_survives_damaged_rules() {
    let home = tempdir().unwrap();
    let root = home.path().join("pool");
    for name in [
        "",
        "2",
        "2/.tether-ios-only",
        "5",
        "5/.tether-android-only",
        "5/.tether-on-demand",
    ] {
        let path = root.join(name);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o700)).unwrap();
    }
    let read = |action: &str| -> Value {
        let output = invoke(
            cli(home.path())
                .args(["pool", action])
                .arg(&root)
                .arg("--json"),
            0,
        );
        serde_json::from_str(&output).unwrap()
    };
    assert_eq!(
        read("status")["restrictions"],
        serde_json::json!([
            {"slot":2, "platform":"ios", "onDemandOnly":false},
            {"slot":5, "platform":"android", "onDemandOnly":true}
        ])
    );
    let status = || invoke(cli(home.path()).args(["pool", "status"]).arg(&root), 0);
    assert!(status().contains("Slot 5 supports Android, on demand only."));
    symlink(&root, root.join("2/.tether-android-only")).unwrap();
    assert!(status().contains("Pool blocked by invalid slot restrictions."));
    let drained = read("drain");
    assert_eq!(drained["draining"], true);
    assert_eq!(
        drained["restrictions"][0],
        serde_json::json!({"slot":2,"invalid":true})
    );
    invoke(cli(home.path()).args(["pool", "resume"]).arg(&root), 2);
    assert!(root.join(".tether-drain").is_dir());
    assert!(root.join("2/.tether-android-only").is_symlink());
}

#[test]
fn hub_doctor_sends_the_service_headers_and_shows_only_their_names() {
    let home = tempdir().unwrap();
    let file = home.path().join("headers.json");
    // The secret is one of the words `invoke` checks never appears in the output.
    fs::write(&file, r#"{"X-Access-Client-Secret": "private-response"}"#).unwrap();
    fs::set_permissions(&file, Permissions::from_mode(0o600)).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        exchange(
            &listener,
            "HTTP/1.1 200 OK\r\nX-Tether-Hub: ok\r\nContent-Length: 3\r\nConnection: close\r\n\r\nok\n",
        )
    });
    let result = invoke(
        cli(home.path())
            .env("TETHER_FLEET_HEADERS_FILE", &file)
            .args([
                "doctor",
                "hub",
                "--json",
                "--hub",
                &format!("http://{address}"),
            ]),
        0,
    );
    let request = server.join().unwrap().headers.to_ascii_lowercase();
    assert!(
        request.contains("x-access-client-secret: private-response\r\n"),
        "{request}"
    );
    assert!(!request.contains("authorization"));
    let result: Value = serde_json::from_str(result.trim()).unwrap();
    assert_eq!(result["common"][1]["id"], "service_headers");
    assert_eq!(result["common"][1]["status"], "ok");
    assert!(
        result["common"][1]["message"]
            .as_str()
            .unwrap()
            .contains("x-access-client-secret")
    );

    // A file others can read is refused, by name of the rule and without its value.
    fs::set_permissions(&file, Permissions::from_mode(0o644)).unwrap();
    let free = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let result = invoke(
        cli(home.path())
            .env("TETHER_FLEET_HEADERS_FILE", &file)
            .args([
                "doctor",
                "hub",
                "--json",
                "--hub",
                &format!("http://{free}"),
            ]),
        1,
    );
    let result: Value = serde_json::from_str(result.trim()).unwrap();
    assert_eq!(result["common"][1]["status"], "fail");
    assert!(
        result["common"][1]["message"]
            .as_str()
            .unwrap()
            .contains("chmod 600")
    );
}

#[test]
fn baselines_of_the_workers_are_listed_and_an_older_hub_is_explained() {
    let home = tempdir().unwrap();
    let digest = "0".repeat(64);
    let (origin, server) = hub(
        "200 OK",
        &format!(
            r#"{{"items":[{{"name":"shop","version":2,"kind":"image","platform":"ios","digest":"{digest}","stale":"runtime_changed\u001b[2J","workers":3}}]}}"#
        ),
    );
    let output = invoke(
        cli(home.path())
            .env("TETHER_HUB_URL", origin)
            .arg("baselines"),
        0,
    );
    assert!(
        output.contains("shop\t2\timage\tios\t3\truntime_changed[2J"),
        "{output}"
    );
    let request = server.join().unwrap();
    assert!(request.headers.starts_with("GET /api/v1/baselines "));

    let (origin, server) = hub("404 Not Found", "private-response");
    let output = invoke(
        cli(home.path())
            .env("TETHER_HUB_URL", origin)
            .arg("baselines"),
        10,
    );
    assert!(output.contains("before saved devices") && !output.contains("private-response"));
    server.join().unwrap();
    // Any other refusal says nothing about the hub's age.
    let (origin, server) = hub("401 Unauthorized", "private-response");
    let output = invoke(
        cli(home.path())
            .env("TETHER_HUB_URL", origin)
            .arg("baselines"),
        10,
    );
    assert!(!output.contains("before saved devices"), "{output}");
    server.join().unwrap();
    invoke(cli(home.path()).args(["baselines", "extra"]), 2);
}

#[test]
fn the_catalog_lists_what_macs_could_make_and_an_older_hub_is_explained() {
    let home = tempdir().unwrap();
    let at = |origin: String, args: &[&str], exit| {
        let mut command = cli(home.path());
        command.env("TETHER_HUB_URL", origin).args(args);
        invoke(&mut command, exit)
    };
    let row = r#"{"items":[{"platform":"android","kind":"emulator","modelKey":"google/pixel-9","name":"Pixel 9\u001b[2J","form":"phone","osVersion":"16","image":"android-36.google_apis.arm64-v8a","imageTag":"google_apis","workers":3,"open":1}],"cut":true}"#;
    let (origin, server) = hub("200 OK", row);
    let args = [
        "devices",
        "catalog",
        "--platform",
        "android",
        "--form",
        "phone",
        "--image-tag",
        "google_apis",
    ];
    let output = at(origin, &args, 0);
    let shown = "google/pixel-9\tPixel 9[2J\tandroid\t16\tphone\tgoogle_apis\t3\t1";
    assert!(output.contains(shown), "{output}");
    assert!(output.contains("More than one answer holds"), "{output}");
    let headers = server.join().unwrap().headers;
    let (line, _) = headers.split_once(" HTTP").unwrap();
    assert!(line.starts_with("GET /api/v1/catalog?"), "{line}");
    for part in ["platform=android", "form=phone", "imageTag=google_apis"] {
        assert!(line.contains(part), "{line}");
    }

    let (origin, server) = hub("404 Not Found", "private-response");
    let output = at(origin, &["devices", "catalog"], 10);
    assert!(output.contains("no catalog of devices to make yet") && !output.contains("private"));
    server.join().unwrap();
    // A hub from before refuses the filters it does not know.
    for action in ["list", "explain"] {
        let (origin, server) = hub("400 Bad Request", "private-response");
        let output = at(origin, &["devices", action, "--form", "phone"], 10);
        assert!(
            output.contains("by form, image tag or baseline yet") && !output.contains("private")
        );
        server.join().unwrap();
    }
    for wrong in [
        &["--physical"][..],
        &["--session", "abc"],
        &["--baseline", "shop"],
        &["--allow-download"],
    ] {
        let mut args = vec!["devices", "catalog"];
        args.extend(wrong);
        let output = at("http://127.0.0.1:1".into(), &args, 2);
        assert!(output.contains(wrong[0]), "{output}");
        if wrong[0] == "--physical" {
            assert!(output.contains("devices list --physical"), "{output}");
            assert!(!output.contains("Leave out --physical"), "{output}");
        }
    }
}

#[test]
fn apps_are_listed_and_added_and_a_bad_request_never_reaches_the_hub() {
    let home = tempdir().unwrap();
    let (origin, server) = hub("201 Created", r#"{"id":3,"ok":true}"#);
    let output = invoke(
        cli(home.path()).env("TETHER_HUB_URL", origin).args([
            "apps",
            "create",
            "--name",
            "Notes",
            "--bundle-id",
            "com.example.notes",
            "--platform",
            "ios",
        ]),
        0,
    );
    assert_eq!(output.trim(), "Added app 3.");
    let request = server.join().unwrap();
    assert!(request.headers.starts_with("POST /api/v1/apps "));
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body).unwrap(),
        serde_json::json!({"name":"Notes","bundle_id_key":"com.example.notes","platform":"ios"})
    );

    let (origin, server) = hub("409 Conflict", "private-response");
    let output = invoke(
        cli(home.path()).env("TETHER_HUB_URL", origin).args([
            "apps",
            "create",
            "--name",
            "Notes",
            "--bundle-id",
            "com.example.notes",
            "--platform",
            "ios",
        ]),
        10,
    );
    assert!(output.contains("already uses that bundle ID") && !output.contains("private-response"));
    server.join().unwrap();

    let (origin, server) = hub(
        "200 OK",
        r#"[{"id":3,"name":"Notes","bundle_ids":{"ios":"com.example.notes","android":null},"version_name":null,"build_number":null}]"#,
    );
    let output = invoke(
        cli(home.path())
            .env("TETHER_HUB_URL", origin)
            .args(["apps", "list"]),
        0,
    );
    assert!(output.contains("Notes") && output.contains("ios=com.example.notes"));
    assert!(
        server
            .join()
            .unwrap()
            .headers
            .starts_with("GET /api/v1/apps ")
    );

    // Nothing listens here: a refused argument is refused before any request.
    for args in [
        &["apps", "create", "--name", "N", "--platform", "ios"][..],
        &[
            "apps",
            "create",
            "--name",
            "N",
            "--bundle-id",
            "a b",
            "--platform",
            "ios",
        ],
        &[
            "apps",
            "create",
            "--name",
            "N",
            "--bundle-id",
            "a",
            "--platform",
            "web",
        ],
        &["apps", "list", "--name", "N"],
    ] {
        let output = invoke(
            cli(home.path())
                .env("TETHER_HUB_URL", "http://127.0.0.1:9")
                .args(args),
            2,
        );
        assert!(
            !output.contains("did not answer") && !output.contains("connect"),
            "{output}"
        );
    }
}

/// Every option whose help states a default, held to the value the code applies. An option that
/// gains a default has no row here and fails until it gets one.
#[test]
fn every_default_the_fleet_help_states_is_the_one_the_code_uses() {
    use tether_fleet_client::defaults as used;
    let stated: Vec<(&str, &str, String)> = vec![
        (
            "builds",
            "limit",
            format!("(default {})", tether_hub::BUILD_PAGE_SIZE),
        ),
        (
            "runs",
            "limit",
            format!("(default {})", tether_hub::RUN_PAGE_SIZE),
        ),
        (
            "run",
            "command-timeout",
            format!("(default {})", used::COMMAND_SECONDS),
        ),
        (
            "run",
            "admission-timeout",
            format!("(default {};", used::ADMISSION_SECONDS),
        ),
        (
            "flow",
            "admission-timeout",
            format!("(default {};", used::ADMISSION_SECONDS),
        ),
        ("flow", "out", format!("(default {})", used::FLOWS_FOLDER)),
        (
            "flow",
            "agent-timeout",
            format!("(default {})", used::AGENT_SECONDS),
        ),
        (
            "flow",
            "minutes",
            format!("(default {})", used::FINISH_MINUTES),
        ),
        (
            "flow",
            "within",
            format!("deadline, {} seconds", used::WITHIN_SECONDS),
        ),
        ("flow", "retries", format!("Default {}.", used::RETRIES)),
        (
            "flow",
            "artifacts",
            format!("Default {}.", used::ARTIFACTS_FOLDER),
        ),
        ("flow", "typing", "Default auto.".into()),
        (
            "flow",
            "launch-defaults",
            "Default: launch-defaults.yaml beside the flows.".into(),
        ),
        (
            "device",
            "name",
            "(default: TETHER_FLEET_DEVICE, or the only one)".into(),
        ),
        (
            "device",
            "wait",
            format!(
                "(default: the hub's queue-wait, else {}). With save-baseline: how long to wait until the device is saved (default {}).",
                used::BUSY_WAIT_SECONDS,
                used::SAVE_SECONDS
            ),
        ),
        (
            "device",
            "lease-seconds",
            format!("(default: the hub's own, or {})", used::LEASE_SECONDS),
        ),
        ("device", "typing", "Default auto.".into()),
        ("device", "shell", "Default sh.".into()),
        ("mcp", "allow-files", "Off by default.".into()),
        ("mcp", "allow-hosts", "Off by default.".into()),
        (
            "bookings",
            "lease-seconds",
            "leave it out for the hub's default.".into(),
        ),
        (
            "bookings",
            "wait-seconds",
            "(default: the hub's queue-wait, else 0)".into(),
        ),
    ];
    let home = tempdir().unwrap();
    let mut seen = 0;
    for command in [
        "flow", "mcp", "runs", "builds", "apps", "devices", "bookings", "run", "device",
    ] {
        let help = invoke(cli(home.path()).args([command, "--help"]), 0);
        let lines: Vec<&str> = help.lines().collect();
        for pair in lines.windows(2) {
            // An option that takes a value; a flag is off unless given.
            let Some(option) = pair[0]
                .strip_prefix("  --")
                .filter(|line| line.ends_with('>'))
                .and_then(|line| line.split_once(" <"))
                .map(|(option, _)| option)
            else {
                continue;
            };
            if !pair[1].to_ascii_lowercase().contains("default") {
                continue;
            }
            let expected = stated
                .iter()
                .find(|(c, o, _)| *c == command && *o == option)
                .unwrap_or_else(|| panic!("{command} --{option} states an unchecked default"));
            assert!(
                pair[1].contains(&expected.2),
                "{command} --{option}: help says {:?}, the code uses {:?}",
                pair[1].trim(),
                expected.2
            );
            seen += 1;
        }
    }
    assert_eq!(seen, stated.len(), "a row names an option no help shows");
}

/// A hub that answers one request after the other, each on a connection of its own.
fn hub_with(replies: &[&'static str]) -> (String, thread::JoinHandle<Vec<Request>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let replies = replies.to_vec();
    let handle = thread::spawn(move || {
        replies
            .into_iter()
            .map(|body| {
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                exchange(&listener, &reply)
            })
            .collect()
    });
    (origin, handle)
}

const BOOKS: &str = r#"{"kind":"device","scope":"devices","pools":null,"limits":{"leaseMax":3600},"hub":{"features":["booking-match","booking-events","booking-handover"]}}"#;
const CREATES: &str = r#"{"kind":"device","scope":"devices","pools":null,"limits":{"leaseMax":3600},"hub":{"features":["booking-match","booking-create"]}}"#;
const DOWNLOADS: &str = r#"{"kind":"device","scope":"devices","pools":null,"limits":{"leaseMax":3600},"hub":{"features":["booking-match","booking-create","booking-download"]}}"#;
const BEFORE: &str = r#"{"kind":"device","scope":"devices","pools":null,"limits":{"leaseMax":3600},"hub":{"features":[]}}"#;
const BOOKING_ID: &str = "1767225600-00000000-0000-4000-8000-00000000a001";

fn bookings(home: &Path, origin: &str, words: &[&str], expected: i32) -> String {
    invoke(
        cli(home)
            .env("TETHER_HUB_URL", origin)
            .arg("bookings")
            .args(words),
        expected,
    )
}

#[test]
fn a_booking_says_what_the_device_must_be_or_names_a_few() {
    let home = tempdir().unwrap();
    let body = |words: &[&str]| -> Value {
        let (origin, server) = hub_with(&[BOOKS, r#"{"status":"pending"}"#]);
        let words = [&["create", BOOKING_ID][..], words].concat();
        bookings(home.path(), &origin, &words, 0);
        serde_json::from_slice(&server.join().unwrap()[1].body).unwrap()
    };
    assert_eq!(
        body(&[
            "--platform",
            "ios",
            "--tag",
            "ci",
            "--require",
            "gpu=metal",
            "--service-tier",
            "lean",
            "--except",
            "push",
            "--label",
            "Checkout",
            "--wait-seconds",
            "60",
        ]),
        json!({"match":{"platform":"ios","require":"tag=ci,gpu=metal"},
            "serviceTier":{"name":"lean","except":["push"]},"label":"Checkout","waitSeconds":60})
    );
    assert_eq!(
        body(&["--kind", "device"]),
        json!({"match":{"kind":"device"}}),
        "a wait nobody named is the hub's to choose"
    );
    let (a, b, r) = ("a".repeat(43), "b".repeat(43), "r".repeat(43));
    assert_eq!(
        body(&["--candidates", &format!("{a}:{r},{b}:{r}")])["candidates"],
        json!([{"sessionId":a,"revision":r},{"sessionId":b,"revision":r}])
    );

    // What is wrong is said before anything is asked of the hub.
    for wrong in [
        &["--session", &a, "--revision", &r, "--platform", "ios"][..],
        &["--candidates", &a],
        &["--session", &a],
        &["--os-version", "26", "--min-os", "25"],
        &["--keep", "push"],
        &["--label", " two "],
        &["--create", "--kind", "device"],
        &["--create", "--baseline", "shop"],
        &["--session", &a, "--revision", &r, "--create"],
        &["--allow-download", "--os-version", "27.1"],
        &["--create", "--allow-download", "--min-os", "27.1"],
        &["--any-change"],
        &["--allow", "files"],
    ] {
        let words = [&["create", BOOKING_ID][..], wrong].concat();
        bookings(home.path(), "http://127.0.0.1:9", &words, 2);
    }
    // A hub from before would answer a request it does not understand with a riddle.
    let (origin, server) = hub_with(&[BEFORE]);
    let words = ["create", BOOKING_ID, "--platform", "ios"];
    let error = bookings(home.path(), &origin, &words, 10);
    assert!(error.contains("Update the hub"), "{error}");
    assert_eq!(server.join().unwrap().len(), 1);
    // `--booking-meta` needs a hub that says it keeps it; `BOOKS` does not.
    let (origin, server) = hub_with(&[BOOKS]);
    let words = [
        "create",
        BOOKING_ID,
        "--session",
        &"a".repeat(43),
        "--revision",
        &"r".repeat(43),
        "--booking-meta",
        "ticket=QA-1",
    ];
    let error = bookings(home.path(), &origin, &words, 10);
    assert!(error.contains("--booking-meta"), "{error}");
    assert_eq!(server.join().unwrap().len(), 1);
}

#[test]
fn a_variable_names_the_baseline_that_no_option_does() {
    let home = tempdir().unwrap();
    let (a, r) = ("a".repeat(43), "r".repeat(43));
    let booked = |variable: &str, words: &[&str]| -> Value {
        // Only what the hub is to choose needs a look at what it can do.
        let asks = [BOOKS, r#"{"status":"pending"}"#];
        let first = usize::from(words.contains(&"--session"));
        let (origin, server) = hub_with(&asks[first..]);
        let mut command = cli(home.path());
        command
            .env("TETHER_HUB_URL", &origin)
            .env("TETHER_FLEET_BASELINE", variable)
            .args(["bookings", "create", BOOKING_ID])
            .args(words);
        invoke(&mut command, 0);
        let requests = server.join().unwrap();
        serde_json::from_slice(&requests.last().unwrap().body).unwrap()
    };
    let ios = ["--platform", "ios"];
    let from = |variable, words: &[&str]| booked(variable, words)["match"]["baseline"].clone();
    assert_eq!(from("shop", &ios), "shop");
    assert_eq!(from("shop@2", &ios), "shop@2");
    assert_eq!(from("shop", &["--baseline", "phone@1"]), "phone@1");
    // Nothing is asked for by an empty value, of a real phone, of a device that is made for the
    // booking, or of one that is named.
    assert_eq!(from("", &ios), Value::Null);
    assert_eq!(from("shop", &["--kind", "device"]), Value::Null);
    let named = booked("shop", &["--session", &a, "--revision", &r]);
    assert_eq!(named["sessionId"], a);
    assert!(named.get("match").is_none(), "{named}");

    let listed = |variable: &str, words: &[&str]| {
        let (origin, server) = hub("200 OK", r#"{"items":[],"status":"unknown","advice":""}"#);
        let mut command = cli(home.path());
        command
            .env("TETHER_HUB_URL", origin)
            .env("TETHER_FLEET_BASELINE", variable)
            .arg("devices")
            .args(words)
            .arg("--json");
        invoke(&mut command, 0);
        let headers = server.join().unwrap().headers;
        headers.split_once(" HTTP").unwrap().0.to_owned()
    };
    for action in ["list", "explain"] {
        assert!(listed("shop", &[action]).contains("baseline=shop"));
        let option = listed("shop", &[action, "--baseline", "phone"]);
        assert!(option.contains("baseline=phone"), "{option}");
        assert!(!listed("", &[action]).contains("baseline"));
        assert!(!listed("shop", &[action, "--physical"]).contains("baseline"));
    }
    assert!(!listed("shop", &["explain", "--session", &a]).contains("baseline"));

    // A wrong value is the caller's mistake, said with the variable's name before the hub is asked.
    for words in [
        &["bookings", "create", BOOKING_ID, "--platform", "ios"][..],
        &["devices", "list"],
        &["device", "connect", "one", "--platform", "ios"],
        &["mcp"],
    ] {
        let mut command = cli(home.path());
        command
            .env("TETHER_HUB_URL", "http://127.0.0.1:9")
            .env("TETHER_FLEET_BASELINE", "../shop")
            .args(words);
        let said = invoke(&mut command, 2);
        assert!(said.contains("TETHER_FLEET_BASELINE"), "{words:?}: {said}");
    }
}

#[test]
fn a_device_is_made_only_when_asked_and_only_by_a_hub_that_can() {
    let home = tempdir().unwrap();
    let words = ["create", BOOKING_ID, "--platform", "ios", "--create"];
    let (origin, server) = hub_with(&[CREATES, r#"{"status":"pending"}"#]);
    bookings(home.path(), &origin, &words, 0);
    let sent: Value = serde_json::from_slice(&server.join().unwrap()[1].body).unwrap();
    assert_eq!(sent, json!({"match":{"platform":"ios","create":true}}));
    let (origin, server) = hub_with(&[BOOKS]);
    let error = bookings(home.path(), &origin, &words, 10);
    assert!(error.contains("Update the hub"), "{error}");
    assert_eq!(server.join().unwrap().len(), 1);

    // A system is installed for it only with a word of its own, and only by a hub that knows it.
    let words = [&words[..], &["--os-version", "27.1", "--allow-download"]].concat();
    let (origin, server) = hub_with(&[DOWNLOADS, r#"{"status":"pending"}"#]);
    bookings(home.path(), &origin, &words, 0);
    let sent: Value = serde_json::from_slice(&server.join().unwrap()[1].body).unwrap();
    assert_eq!(
        sent,
        json!({"match":{"platform":"ios","osVersion":"27.1","create":true,"allowDownload":true}})
    );
    let (origin, server) = hub_with(&[CREATES]);
    let error = bookings(home.path(), &origin, &words, 10);
    assert!(error.contains("--allow-download"), "{error}");
    assert_eq!(server.join().unwrap().len(), 1);
}

#[test]
fn waiting_for_a_booking_ends_with_its_device_its_end_or_its_first_change() {
    let home = tempdir().unwrap();
    let wait = |replies: &[&'static str], more: &[&str], code: i32| {
        let (origin, server) = hub_with(replies);
        let words = [&["wait", BOOKING_ID][..], more].concat();
        let said = bookings(home.path(), &origin, &words, code);
        (said, server.join().unwrap())
    };
    let queued = r#"{"status":"pending","queuePosition":2}"#;
    let (said, requests) = wait(&[queued, queued, r#"{"status":"reserved"}"#], &[], 0);
    assert_eq!(
        serde_json::from_str::<Value>(&said).unwrap()["status"],
        "reserved"
    );
    let asks = format!("GET /api/v1/bookings/{BOOKING_ID}?wait=5 ");
    assert!(requests[1].headers.starts_with(&asks));

    let next = r#"{"status":"pending","queuePosition":1}"#;
    let (said, _) = wait(&[queued, queued, next], &["--any-change"], 0);
    assert_eq!(
        serde_json::from_str::<Value>(&said).unwrap()["queuePosition"],
        1
    );
    // A device that is being made is one to wait for, and each stage is a change.
    let creating = r#"{"status":"preparing","creation":{"stage":"creating"}}"#;
    let booting = r#"{"status":"preparing","creation":{"stage":"booting"}}"#;
    wait(
        &[queued, creating, booting, r#"{"status":"reserved"}"#],
        &[],
        0,
    );
    let (said, _) = wait(&[creating, booting], &["--any-change"], 0);
    assert_eq!(
        serde_json::from_str::<Value>(&said).unwrap()["creation"]["stage"],
        "booting"
    );
    let failed = r#"{"status":"unavailable","code":"create_failed","creation":{"stage":"failed","reason":"boot"}}"#;
    wait(&[creating, failed], &[], 11);
    // Over without a device: the exit status says why, with the code of the hub.
    wait(&[r#"{"status":"expired","code":"queue_expired"}"#], &[], 11);
    // Nothing changed in time: the booking is shown as it is.
    let once = ["--any-change", "--wait-seconds", "1"];
    let (said, _) = wait(&[queued, queued], &once, 0);
    assert!(said.contains("pending"), "{said}");
    for wrong in ["0", "3601", "soon"] {
        let words = ["wait", BOOKING_ID, "--wait-seconds", wrong];
        bookings(home.path(), "http://127.0.0.1:9", &words, 2);
    }
}

#[test]
fn a_booking_is_handed_over_and_taken_back_by_its_id() {
    let home = tempdir().unwrap();
    let secret = r#"{"secret":"thub_hold_example","allow":["files"],"status":"reserved"}"#;
    let (origin, server) = hub_with(&[BOOKS, secret]);
    let words = ["handover", BOOKING_ID, "--allow", "files"];
    let said = bookings(home.path(), &origin, &words, 0);
    let reply: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(reply["secret"], "thub_hold_example");
    assert_eq!(reply["requestId"], BOOKING_ID);
    let request = &server.join().unwrap()[1];
    let post = format!("POST /api/v1/bookings/{BOOKING_ID}/handover ");
    assert!(request.headers.starts_with(&post), "{}", request.headers);
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body).unwrap(),
        json!({"allow":["files"]})
    );

    let (origin, server) = hub_with(&[BOOKS, r#"{"status":"reserved"}"#]);
    bookings(home.path(), &origin, &["revoke-handover", BOOKING_ID], 0);
    let post = format!("POST /api/v1/bookings/{BOOKING_ID}/handover/revoke ");
    assert!(server.join().unwrap()[1].headers.starts_with(&post));

    let (origin, _server) = hub_with(&[BEFORE]);
    let error = bookings(home.path(), &origin, &["handover", BOOKING_ID], 10);
    assert!(error.contains("Update the hub"), "{error}");
    for allow in ["everything", "baselines"] {
        let words = ["handover", BOOKING_ID, "--allow", allow];
        bookings(home.path(), "http://127.0.0.1:9", &words, 2);
    }
}

/// `tether-fleet admin` with the administrator token, which must never be the API token.
fn admin(root: &Path, origin: &str) -> Command {
    let mut command = cli(root);
    command
        .env("TETHER_HUB_API_TOKEN", WRITER)
        .env("TETHER_HUB_ADMIN_TOKEN", TOKEN)
        .args(["admin", "--hub", origin]);
    command
}

#[test]
fn admin_prints_what_the_hub_writes_and_sends_only_the_administrator_token() {
    let home = tempdir().unwrap();
    let reply = r#"{"holds":[],"text":"Nobody holds a device or waits for one.\n"}"#;
    let (origin, server) = hub("200 OK", reply);
    let printed = invoke(admin(home.path(), &origin).arg("holds"), 0);
    assert_eq!(printed, "Nobody holds a device or waits for one.\n");
    let asked = server.join().unwrap().headers;
    assert!(
        asked.starts_with("GET /api/v1/admin/holds?format=text HTTP/1.1\r\n"),
        "{asked}"
    );

    let (origin, server) = hub("200 OK", r#"{"holds":[]}"#);
    let printed = invoke(admin(home.path(), &origin).args(["holds", "--json"]), 0);
    let json: Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(json, serde_json::json!({"holds": []}));
    let asked = server.join().unwrap().headers;
    assert!(
        asked.starts_with("GET /api/v1/admin/holds HTTP/1.1\r\n"),
        "{asked}"
    );

    // From a file only its owner can read.
    let file = home.path().join("admin-token");
    fs::write(&file, format!("{TOKEN}\n")).unwrap();
    fs::set_permissions(&file, Permissions::from_mode(0o600)).unwrap();
    let (origin, server) = hub("200 OK", r#"{"text":"Drained.\n"}"#);
    let printed = invoke(
        cli(home.path())
            .env("TETHER_HUB_ADMIN_TOKEN_FILE", &file)
            .args(["admin", "--hub", &origin, "drain", "Studio Mac"]),
        0,
    );
    assert_eq!(printed, "Drained.\n");
    let asked = server.join().unwrap();
    let path = "POST /api/v1/admin/hosts/Studio%20Mac/drain?format=text HTTP/1.1\r\n";
    assert!(asked.headers.starts_with(path), "{}", asked.headers);
    assert_eq!(asked.body, b"{}");

    // A device is one part of the path, and its tags are put, not posted.
    let (origin, server) = hub("200 OK", r#"{"text":"Tagged.\n"}"#);
    let mut command = admin(home.path(), &origin);
    let words = ["device", "tag", "Studio Mac/Test iPhone", "--set", "gpu,ci"];
    assert_eq!(invoke(command.args(words), 0), "Tagged.\n");
    let asked = server.join().unwrap();
    let path =
        "PUT /api/v1/admin/devices/Studio%20Mac%2FTest%20iPhone/tags?format=text HTTP/1.1\r\n";
    assert!(asked.headers.starts_with(path), "{}", asked.headers);
    let body: Value = serde_json::from_slice(&asked.body).unwrap();
    assert_eq!(body, serde_json::json!({"tags": ["gpu", "ci"]}));
}

#[test]
fn admin_says_which_holds_match_and_how_a_release_came_out() {
    let home = tempdir().unwrap();
    let refusal = r#"{"error":"2 holds match. Nothing was released; confirm with yes to end them all.","code":"confirmation_needed","matches":["h1  Test iPhone on Studio Mac, held by Night build"],"more":1}"#;
    let (origin, server) = hub("409 Conflict", refusal);
    let said = invoke(admin(home.path(), &origin).args(["release", "--all"]), 2);
    for part in ["2 holds match", "held by Night build", "and 1 more"] {
        assert!(said.contains(part), "{part}: {said}");
    }
    let body: Value = serde_json::from_slice(&server.join().unwrap().body).unwrap();
    assert_eq!(body, serde_json::json!({"all": true, "yes": false}));

    let away = r#"{"id":"r1","settled":true,"items":[{"result":"unreachable"}],"text":"Test iPhone on Studio Mac: unreachable.\n"}"#;
    let (origin, server) = hub("202 Accepted", away);
    let mut command = admin(home.path(), &origin);
    let (printed, warned) = invoke_streams(command.args(["release", "h1"]), 1);
    assert_eq!(printed, "Test iPhone on Studio Mac: unreachable.\n");
    assert!(
        warned.contains("Not every device is known to be free."),
        "{warned}"
    );
    server.join().unwrap();
}

#[test]
fn admin_needs_its_own_token_and_never_sends_it_in_the_clear() {
    let home = tempdir().unwrap();
    // The API token does not stand in for it, and nothing is asked without one.
    let mut without = cli(home.path());
    let said = invoke(
        without.args(["admin", "--hub", "http://127.0.0.1:9", "holds"]),
        2,
    );
    assert!(said.contains("TETHER_HUB_ADMIN_TOKEN"), "{said}");
    let mut plain = admin(home.path(), "http://hub.example.com");
    assert!(!plain.arg("holds").output().unwrap().status.success());
    invoke(&mut plain, 2);
    let mut unknown = admin(home.path(), "http://127.0.0.1:9");
    assert!(invoke(unknown.arg("people"), 2).contains("admin takes"));
}

#[test]
fn admin_follows_the_events_and_goes_on_after_the_last_one() {
    let home = tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let hub = thread::spawn(move || {
        let stream = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
                      id: s:7\ndata: {\"event\":\"hub.started\",\"text\":\"one\"}\n\n\
                      id: s:8\ndata: {\"event\":\"hub.reloaded\",\"text\":\"two\"}\n\n\
                      :\nid: s:12\n\n\
                      id: s:13\ndata: {\"event\":\"cut";
        let busy =
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let body = r#"{"error":"This needs an administrator token that works now."}"#;
        let ended = format!(
            "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        [stream, busy, &ended].map(|reply| exchange(&listener, reply).headers)
    });
    let mut command = admin(home.path(), &origin);
    let words = ["events", "--follow", "--since", "1h"];
    let (printed, said) = invoke_streams(command.args(words), 10);
    assert_eq!(printed, "one\ntwo\n");
    assert_eq!(said.matches("Trying again").count(), 1, "{said}");
    assert!(said.contains("administrator token that works"), "{said}");
    let asked = hub.join().unwrap();
    for (headers, last) in asked.iter().zip([None, Some("s:12"), Some("s:12")]) {
        assert!(
            headers
                .starts_with("GET /api/v1/admin/events/stream?since=1h&format=text HTTP/1.1\r\n"),
            "{headers}"
        );
        let sent = (headers.lines()).find_map(|line| line.strip_prefix("last-event-id: "));
        assert_eq!(sent, last, "{headers}");
    }
}

#[test]
fn admin_does_not_wait_for_a_stream_that_was_never_there() {
    let home = tempdir().unwrap();
    for (status, body, code, part) in [
        ("404 Not Found", r#"{"error":"Nothing here."}"#, 10, "older"),
        (
            "429 Too Many Requests",
            r#"{"error":"Too many listeners."}"#,
            2,
            "Too many listeners",
        ),
        ("200 OK", r#"{"events":[]}"#, 2, "no stream of events"),
    ] {
        let (origin, server) = hub(status, body);
        let mut command = admin(home.path(), &origin);
        let (printed, said) = invoke_streams(command.args(["events", "--follow"]), code);
        assert!(printed.is_empty(), "{printed}");
        assert!(said.contains(part), "{status}: {said}");
        server.join().unwrap();
    }
}

/// The ids in the first column of the "Doctor checks" table of the troubleshooting guide.
fn checks_in_the_guide() -> Vec<String> {
    let guide = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/fleet-troubleshooting.md"),
    )
    .unwrap()
    .replace("\r\n", "\n");
    let section = guide.split_once("\n## Doctor checks\n").unwrap().1;
    // The table comes before the section's first subsection.
    let section = section.split("\n#").next().unwrap();
    section
        .lines()
        .filter(|line| line.starts_with("| `"))
        .flat_map(|line| {
            let ids = line.split('|').nth(1).unwrap();
            ids.split('`').skip(1).step_by(2).map(str::to_owned)
        })
        .collect()
}

#[test]
fn every_doctor_check_a_person_can_fail_is_in_the_troubleshooting_guide() {
    let listed = checks_in_the_guide();
    let home = tempdir().unwrap();
    let absent = home.path().join("absent");
    let mut printed = Vec::new();
    for (words, code) in [
        (vec!["doctor", "android", "--listen", "0", "--json"], 1),
        (vec!["doctor", "android", "--serve", "--json"], 1),
        (
            vec!["doctor", "workers", absent.to_str().unwrap(), "--json"],
            1,
        ),
    ] {
        let report = invoke(
            cli(home.path()).env("ANDROID_HOME", &absent).args(&words),
            code,
        );
        let report: Value = serde_json::from_str(&report).unwrap();
        for group in ["common", "ios", "android"] {
            for check in report[group].as_array().into_iter().flatten() {
                printed.push(check["id"].as_str().unwrap().to_owned());
            }
        }
    }
    assert!(printed.len() > 10, "{printed:?}");
    for id in printed {
        assert!(listed.contains(&id), "`{id}` is not in the guide's table");
    }
    // And the table names no check that the programs do not have.
    let mut sources = String::new();
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut folders = vec![
        crates.join("tether-fleet/src"),
        crates.join("tether-android-host/src"),
    ];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                sources += &fs::read_to_string(path).unwrap();
            }
        }
    }
    for id in listed {
        assert!(
            sources.contains(&format!("\"{id}\"")),
            "the guide lists `{id}`, which no program prints"
        );
    }
}
