//! What a person or an agent hears from the `tether` program when it is asked for something that
//! does not exist or that cannot go together: a tool or a method the fleet MCP server does not
//! have, and options of `tether hub serve --join` that exclude each other.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

/// A fleet MCP session over a pipe. The hub address is never dialed by these requests.
struct Session {
    child: std::process::Child,
    input: std::process::ChildStdin,
    output: BufReader<std::process::ChildStdout>,
    next: u64,
}

impl Session {
    fn start(home: &std::path::Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_tether"))
            .args(["mcp", "fleet", "http://127.0.0.1:9", "--allow-devices"])
            .current_dir(home)
            .env_clear()
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("TETHER_MCP_SOCKET", home.join("no-app.sock"))
            .env("TETHER_MCP_NO_LAUNCH", "1")
            .env("TETHER_HUB_API_TOKEN", "test-fleet-reader")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut session = Self {
            child,
            input,
            output,
            next: 0,
        };
        let init = session.ask(
            "initialize",
            json!({"protocolVersion":"2025-06-18","capabilities":{},
                   "clientInfo":{"name":"test","version":"1"}}),
        );
        assert_eq!(init["result"]["serverInfo"]["name"], "tether-fleet");
        writeln!(
            session.input,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .unwrap();
        session
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        writeln!(
            self.input,
            "{}",
            json!({"jsonrpc":"2.0","id":self.next,"method":method,"params":params})
        )
        .unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(answer["id"], self.next, "{answer}");
        answer
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn an_unknown_tool_or_method_is_answered_with_a_sentence_and_the_session_goes_on() {
    let home = std::env::temp_dir().join(format!("fleet-mcp-unknown-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let mut session = Session::start(&home);

    let tool = session.ask("tools/call", json!({"name":"warp","arguments":{}}));
    assert_eq!(tool["error"]["code"], -32602, "{tool}");
    // The sentence names what to check and does not repeat the name that was asked for.
    assert_eq!(
        tool["error"]["message"], "Check the sessionId, enabled tools and arguments.",
        "{tool}"
    );
    assert!(!tool.to_string().contains("warp"), "{tool}");
    assert!(tool.get("result").is_none());

    let method = session.ask("warp/now", json!({}));
    assert_eq!(method["error"]["code"], -32601, "{method}");
    // This server names the method that it does not know; it asks nothing else of the caller.
    assert_eq!(method["error"]["message"], "warp/now", "{method}");
    assert!(method.get("result").is_none());

    // Nothing that was asked is repeated into a log or kept: the next valid request works.
    let tools = session.ask("tools/list", json!({}));
    assert!(
        tools["result"]["tools"]
            .as_array()
            .is_some_and(|tools| !tools.is_empty()),
        "{tools}"
    );
    drop(session);
    let _ = std::fs::remove_dir_all(&home);
}

/// Runs `tether` with no app running and nothing it could start, and returns what it said.
fn run(home: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tether"))
        .args(args)
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("TETHER_MCP_SOCKET", home.join("no-app.sock"))
        .env("TETHER_MCP_NO_LAUNCH", "1")
        .output()
        .unwrap()
}

#[test]
fn joining_with_options_that_cannot_go_together_is_refused_before_anything_starts() {
    let home = std::env::temp_dir().join(format!("hub-join-refused-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    for (args, says) in [
        (
            &[
                "hub",
                "serve",
                "--join",
                "--device-sound",
                "--no-device-sound",
            ][..],
            "--device-sound and --no-device-sound cannot be used together",
        ),
        (
            &["hub", "serve", "--join", "--no-such-option"][..],
            "--no-such-option",
        ),
        (
            &["hub", "serve", "--allow-display-sleep"][..],
            "--allow-display-sleep",
        ),
    ] {
        let answer = run(&home, args);
        assert_eq!(answer.status.code(), Some(2), "{args:?}");
        assert!(answer.stdout.is_empty(), "{args:?}");
        let said = String::from_utf8_lossy(&answer.stderr).into_owned();
        assert!(said.contains(says), "{args:?}: {said}");
    }
    // Nothing was started or written: the hub's state folder was never made.
    let written: Vec<_> = std::fs::read_dir(&home)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(written.is_empty(), "{written:?}");
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn lend_refuses_words_and_options_that_do_not_go_together() {
    let home = std::env::temp_dir().join(format!("fleet-lend-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    for (args, code, says) in [
        (&["join", "https://example.com"][..], 2, "not a link"),
        (&["join", "--allow", "everything"], 2, "or none"),
        (&["join", "status", "--yes"], 2, "takes --json only"),
        (
            &["join", "leave", "--allow", "agents"],
            2,
            "--yes and --json",
        ),
        (&["join", "--help"], 0, "tether join leave"),
        (&["lend", "everything"], 2, "status, stop or remove"),
        (&["lend", "--devices", "0"], 2, "from 1 through 16"),
        (&["lend", "--devices", "17"], 2, "from 1 through 16"),
        (&["lend", "--port", "0"], 2, "from 1 through 65535"),
        (&["lend", "status", "--yes"], 2, "takes --json only"),
        (&["lend", "stop", "--devices", "2"], 2, "takes --json only"),
        (&["lend", "remove", "--foreground"], 2, "--yes and --json"),
        (
            &["lend", "--hub", "https://fleet.example.com"],
            2,
            "go together",
        ),
        (&["lend", "--hub-token-file", "tokens"], 2, "go together"),
        (
            &[
                "lend",
                "--hub",
                "https://fleet.example.com",
                "--hub-token-file",
                "tokens",
                "--port",
                "4000",
            ],
            2,
            "leave them out with --hub",
        ),
        (&["lend", "--help"], 0, "tether lend remove"),
    ] {
        let answer = run(&home, args);
        let said = String::from_utf8_lossy(&[answer.stdout, answer.stderr].concat()).into_owned();
        assert_eq!(answer.status.code(), Some(code), "{args:?}: {said}");
        assert!(said.contains(says), "{args:?}: {said}");
    }
    let written = std::fs::read_dir(&home).unwrap().count();
    assert_eq!(written, 0, "a refused command writes nothing");
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn borrow_and_return_are_answered_by_the_fleets_client() {
    let home = std::env::temp_dir().join(format!("fleet-borrow-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    for (args, code, says) in [
        (&["borrow"][..], 2, "tether"),
        (&["borrow", "iPhone", "--os", "new"], 2, "tether"),
        // No hub was named or saved, and none is guessed.
        (&["borrow", "iPhone"], 2, "tether"),
        (&["return", "phone"], 9, "No device is held here"),
        (&["borrow", "--help"], 0, "tether borrow \"Pixel 9\" --"),
        (&["return", "--help"], 0, "tether return iphone-17-pro"),
    ] {
        let answer = run(&home, args);
        let said = String::from_utf8_lossy(&[answer.stdout, answer.stderr].concat()).into_owned();
        assert_eq!(answer.status.code(), Some(code), "{args:?}: {said}");
        assert!(said.contains(says), "{args:?}: {said}");
        assert!(!said.contains("the command table"), "{args:?}: {said}");
    }
    let _ = std::fs::remove_dir_all(&home);
}
