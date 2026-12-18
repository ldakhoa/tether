use std::fs::{self, Permissions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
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
        "flow", "mcp", "runs", "builds", "devices", "login", "logout", "doctor", "setup", "migrate",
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
fn doctor_says_which_argument_is_wrong_and_what_to_type_without_repeating_values() {
    let home = tempdir().unwrap();
    for (args, says, usage) in [
        (
            &["doctor", "private-response"][..],
            "doctor takes one check: ios, android, hub, net-filter or worker.",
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
    let _ = socket.write_all(reply.as_bytes());
    Request { headers, body }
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
    for (label, expected) in [("main", 0), ("Main", 2), ("unknown", 2)] {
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
    for (status, response) in [
        ("401 Unauthorized", "private-response"),
        ("200 OK", "{}"),
        ("200 OK", "not JSON"),
    ] {
        let (other, server) = hub(status, response);
        invoke(cli(home.path()).args(["login", &other]), 2);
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
            2,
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
        ("201 Created", r#"{"id":-3}"#, 2),
        ("403 Forbidden", "private-response", 2),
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
            let result = request(
                &format!("/{id}/flows/0"),
                "200 OK",
                if abort { "{}" } else { r#"{"ok":true}"# },
            );
            assert_eq!(result["status"], "failed");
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

/// Starts `mcp --allow-devices` against a hub that answers the device list with `status`, waits
/// until the hub has been asked, then closes the client's input. Returns what was written to
/// standard error.
fn mcp_start(status: &str, body: &str) -> String {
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
    // The sentence is written after the hub's answer; give it time before the input closes.
    thread::sleep(Duration::from_millis(500));
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    for secret in [TOKEN, WRITER] {
        assert!(!String::from_utf8_lossy(&output.stderr).contains(secret));
    }
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn mcp_with_device_access_names_a_token_that_may_not_control_devices_when_it_starts() {
    let stderr = mcp_start("403 Forbidden", r#"{"error":"forbidden"}"#);
    assert!(
        stderr.contains("the token is not allowed to do this (HTTP 403). Controlling devices"),
        "{stderr}"
    );
    let stderr = mcp_start("401 Unauthorized", r#"{"error":"no"}"#);
    assert!(
        stderr.contains("did not accept the token (HTTP 401)"),
        "{stderr}"
    );
    let stderr = mcp_start("200 OK", EMPTY);
    assert!(!stderr.contains("token"), "{stderr}");
    assert!(
        stderr.contains("the client closed the connection before the session started"),
        "{stderr}"
    );
}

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
        let (origin, server) = hub("200 OK", &devices.to_string());
        let output = invoke(
            cli(root.path())
                .args(["flow", "run", "smoke.yml", "--hub", &origin, "--no-record"])
                .args(args),
            2,
        );
        assert!(output.contains("no matching fleet device"), "{output}");
        assert!(
            server
                .join()
                .unwrap()
                .headers
                .starts_with("GET /api/v1/devices ")
        );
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
    let uuid = ios.join("00112233-4455-6677-8899-aabbccddeeff");
    symlink("missing", &uuid).unwrap();
    assert_eq!(check(1)["common"][2]["status"], "fail");
    fs::remove_file(uuid).unwrap();
    symlink("missing", &android).unwrap();
    assert_eq!(check(1)["common"][1]["status"], "fail");
    fs::remove_file(android).unwrap();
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
            "dev.tether.fleet.worker.v1",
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
