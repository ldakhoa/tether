//! What `tether-fleet` tells a person when there is no hub to ask, and when the hub (or a proxy in
//! front of it) answers with a status the command has no sentence of its own for. The exit code
//! is the one docs/fleet-cli.md lists under "Exit statuses".

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use tempfile::tempdir;

const TOKEN: &str = "test-only-device-credential";

fn cli(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tether-fleet"));
    command
        .env_clear()
        .current_dir(root)
        .env("HOME", root)
        .env("TETHER_HUB_API_TOKEN", TOKEN);
    command
}

/// Runs the command and returns its exit code with everything it printed.
fn run(command: &mut Command) -> (Option<i32>, String) {
    let output = command.output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap()
    );
    assert!(!text.contains(TOKEN), "the token was printed: {text}");
    (output.status.code(), text)
}

/// A hub on loopback that answers the one request it gets with `status` and a body the command
/// must not repeat.
fn hub_answering(status: &str) -> (String, thread::JoinHandle<String>) {
    let body = if status.starts_with("200") {
        r#"{"items":[]}"#
    } else {
        r#"{"error":"private-response from the hub"}"#
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let server = thread::spawn(move || {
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
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert!(input.read_line(&mut head).unwrap() > 0);
        }
        let _ = socket.write_all(reply.as_bytes());
        head
    });
    (origin, server)
}

#[test]
fn a_command_that_needs_a_hub_says_how_to_name_one_and_changes_nothing() {
    let home = tempdir().unwrap();
    let (code, text) = run(cli(home.path()).args(["devices", "list"]));
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains(
            "set TETHER_HUB_URL, pass --hub <origin>, or run tether-fleet login <origin>"
        ),
        "{text}"
    );
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);

    // Each of the three ways the sentence names is enough: here the second.
    let (origin, server) = hub_answering("200 OK");
    let (code, text) = run(cli(home.path()).args(["--hub", &origin, "devices", "list"]));
    assert!(
        !text.contains("set TETHER_HUB_URL"),
        "an explicit hub was ignored: {text}"
    );
    assert_eq!(code, Some(0), "{text}");
    assert!(
        server
            .join()
            .unwrap()
            .starts_with("GET /api/v1/devices HTTP/1.1")
    );
}

#[test]
fn a_status_with_no_sentence_of_its_own_is_named_by_number_and_the_run_could_not_be_done() {
    for (status, number) in [("418 I'm a teapot", 418), ("302 Found", 302)] {
        let home = tempdir().unwrap();
        let (origin, server) = hub_answering(status);
        let (code, text) = run(cli(home.path()).args(["--hub", &origin, "devices", "list"]));
        server.join().unwrap();
        assert_eq!(code, Some(2), "{status}: {text}");
        assert!(
            text.contains(&format!("unexpected HTTP status {number}")),
            "{status}: {text}"
        );
        assert!(!text.contains("private-response"), "{status}: {text}");
    }
}

#[test]
fn a_refusal_with_a_code_is_told_in_the_hubs_words_and_a_strangers_answer_is_not() {
    for (body, expected) in [
        (
            r#"{"error":"This build has no provisioning profile.","code":"bad_request","retryable":false}"#,
            "the hub refused the request (HTTP 400): This build has no provisioning profile.",
        ),
        (
            r#"{"error":"private-response from a proxy"}"#,
            "unexpected HTTP status 400",
        ),
    ] {
        let home = tempdir().unwrap();
        let (origin, server) = hub_saying(vec![("400 Bad Request", body)]);
        let (_, text) = run(cli(home.path()).args(["--hub", &origin, "devices", "list"]));
        server.join().unwrap();
        assert!(text.contains(expected), "{text}");
        assert!(!text.contains("private-response"), "{text}");
    }
}

#[test]
fn a_hub_that_failed_inside_sends_the_person_to_its_log_without_repeating_what_it_said() {
    for (status, number, sentence) in [
        (
            "500 Internal Server Error",
            500,
            "the hub or a proxy in front of it failed (HTTP 500). Check the hub's log",
        ),
        (
            "502 Bad Gateway",
            502,
            "the hub or a proxy in front of it failed (HTTP 502). Check the hub's log",
        ),
        (
            "507 Insufficient Storage",
            507,
            "the hub is out of disk space (HTTP 507)",
        ),
    ] {
        let home = tempdir().unwrap();
        let (origin, server) = hub_answering(status);
        let (code, text) = run(cli(home.path()).args(["--hub", &origin, "devices", "list"]));
        server.join().unwrap();
        assert_eq!(code, Some(2), "{number}: {text}");
        assert!(text.contains(sentence), "{number}: {text}");
        assert!(!text.contains("private-response"), "{number}: {text}");
    }
}

/// A hub on loopback that gives these answers, one per connection, and returns what was asked.
fn hub_saying(
    answers: Vec<(&'static str, &'static str)>,
) -> (String, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut asked = Vec::new();
        for (status, body) in answers {
            let start = Instant::now();
            let mut socket = loop {
                if let Ok((stream, _)) = listener.accept() {
                    break stream;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(20),
                    "no request after {asked:?}"
                );
                thread::sleep(Duration::from_millis(5));
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut input = BufReader::new(&socket);
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                assert!(input.read_line(&mut head).unwrap() > 0);
            }
            let _ = write!(
                socket,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            asked.push(head);
        }
        asked
    });
    (origin, server)
}

/// The one object a failed command with `--json` prints, and its exit status.
fn failure(command: &mut Command) -> (i32, serde_json::Value) {
    let output = command.output().unwrap();
    assert!(output.stdout.is_empty(), "{output:?}");
    let failure: serde_json::Value =
        serde_json::from_slice(&output.stderr).unwrap_or_else(|_| panic!("{output:?}"));
    let status = output.status.code().unwrap();
    assert_eq!(failure["exitStatus"], status);
    assert!(!failure["message"].as_str().unwrap().is_empty());
    (status, failure)
}

#[test]
fn a_failure_with_json_is_one_object_on_standard_error() {
    let home = tempdir().unwrap();
    let list = |origin: &str| {
        let mut command = cli(home.path());
        command.args(["--hub", origin, "devices", "list", "--json"]);
        command
    };
    for (status, body, expected, code, retryable) in [
        (
            "403 Forbidden",
            r#"{"error":"Not allowed.","code":"forbidden","retryable":false}"#,
            10,
            "forbidden",
            false,
        ),
        // An older hub sends no code.
        (
            "403 Forbidden",
            r#"{"error":"Not allowed."}"#,
            10,
            "forbidden",
            false,
        ),
        (
            "426 Upgrade Required",
            r#"{"error":"Update the client.","code":"client_too_old","retryable":false,"requiredVersion":"9.1.0"}"#,
            10,
            "client_too_old",
            false,
        ),
    ] {
        let (origin, server) = hub_saying(vec![(status, body)]);
        let (exit, failure) = failure(&mut list(&origin));
        let asked = server.join().unwrap();
        assert!(
            asked[0]
                .to_lowercase()
                .contains("x-tether-client: tether-fleet/"),
            "{asked:?}"
        );
        assert_eq!(exit, expected, "{failure}");
        assert_eq!(failure["code"], code, "{failure}");
        assert_eq!(failure["retryable"], retryable, "{failure}");
        if code == "client_too_old" {
            assert_eq!(failure["requiredVersion"], "9.1.0");
        }
    }
    // Nobody listens there.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let (exit, failure) = failure(&mut list(&origin));
    assert_eq!(exit, 3, "{failure}");
    assert_eq!(failure["code"], "hub_unreachable");
}

#[test]
fn an_older_hub_that_cannot_describe_a_token_is_named_by_the_version_it_needs() {
    let home = tempdir().unwrap();
    for command in [&["whoami"][..], &["token", "status"]] {
        let (origin, server) = hub_saying(vec![("404 Not Found", r#"{"error":"Not found."}"#)]);
        let (code, text) = run(cli(home.path()).args(["--hub", &origin]).args(command));
        assert!(server.join().unwrap()[0].starts_with("GET /api/v1/token HTTP/1.1"));
        assert_eq!(code, Some(10), "{text}");
        assert!(text.contains("newer than 0.7.0"), "{text}");
    }
}

#[cfg(unix)]
#[test]
fn a_replaced_token_file_works_while_the_mcp_server_runs() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempdir().unwrap();
    let file = home.path().join("token");
    let write = |token: &str| {
        let next = home.path().join("next");
        std::fs::write(&next, format!("{token}\n")).unwrap();
        std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::rename(&next, &file).unwrap();
    };
    write("first-test-token");
    const REFUSED: (&str, &str) = ("401 Unauthorized", r#"{"error":"Sign in."}"#);
    const DEVICES: (&str, &str) = ("200 OK", r#"{"items":[]}"#);
    let (origin, server) = hub_saying(vec![DEVICES, DEVICES, REFUSED, DEVICES, REFUSED]);
    let mut child = cli(home.path())
        .env_remove("TETHER_HUB_API_TOKEN")
        .env("TETHER_HUB_API_TOKEN_FILE", &file)
        .args(["mcp", "--hub", &origin, "--allow-devices"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut say = |message: serde_json::Value| writeln!(input, "{message}").unwrap();
    let mut answer = || {
        let mut line = String::new();
        assert!(output.read_line(&mut line).unwrap() > 0, "the server ended");
        serde_json::from_str::<serde_json::Value>(&line).unwrap()
    };
    say(
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
    );
    assert_eq!(answer()["id"], 1);
    say(serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    let list = |id: i32| {
        serde_json::json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{
            "name":"list_devices","arguments":{}}})
    };
    say(list(2));
    assert_ne!(answer()["result"]["isError"], true);
    write("second-test-token");
    say(list(3));
    assert_ne!(answer()["result"]["isError"], true);
    // The file still holds the refused token: it is not tried again and again.
    say(list(4));
    assert_eq!(answer()["result"]["isError"], true);
    let asked = server.join().unwrap();
    let tokens: Vec<bool> = asked
        .iter()
        .map(|head| head.contains("Bearer second-test-token"))
        .collect();
    assert_eq!(tokens, [false, false, false, true, true], "{asked:?}");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A hub that is reached through the proxy the environment names: requests and the health check
/// ask the proxy for the hub's name, and its refusal is told without its password.
#[test]
fn a_proxy_in_the_environment_is_asked_for_the_hub_and_its_refusal_is_told() {
    let root = tempdir().unwrap();
    let origin = "https://fleet.example.invalid";
    for (arguments, no_proxy) in [
        (&["devices", "list", "--hub", origin][..], ""),
        (&["doctor", "hub", "--hub", origin], ""),
        (&["devices", "list", "--hub", origin], "example.invalid"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let proxy = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = String::new();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            while !request.ends_with("\r\n\r\n") && reader.read_line(&mut request).unwrap() > 0 {}
            socket
                .write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n")
                .ok();
            request
        });
        let (code, text) = run(cli(root.path())
            .args(arguments)
            .env("HTTPS_PROXY", format!("http://someone:hidden@{address}"))
            .env("NO_PROXY", no_proxy));
        assert_ne!(code, Some(0), "{text}");
        assert!(!text.contains("hidden"), "{text}");
        let refusal = format!(
            "the proxy at {address} refused to connect to fleet.example.invalid:443 (HTTP 403)"
        );
        if !no_proxy.is_empty() {
            assert!(!text.contains("proxy"), "{text}");
            // Nobody asked the proxy; let it go.
            drop(std::net::TcpStream::connect(address).unwrap());
            assert_eq!(proxy.join().unwrap(), "");
            continue;
        }
        assert!(text.contains(&refusal), "{text}");
        let request = proxy.join().unwrap();
        assert!(
            request.starts_with("CONNECT fleet.example.invalid:443 HTTP/1.1\r\n"),
            "{request}"
        );
        assert!(!request.contains(TOKEN), "{request}");
    }
}
