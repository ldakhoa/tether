//! The `tether-hub` program itself, started the way an operator starts it: with flags and
//! environment variables, a private state folder and a free loopback port. What it listens on,
//! where it keeps its state, who the first administrator is, how large an upload may be and how
//! long a build is kept all come from those settings, so they are checked here and not in process.

mod support;

use std::io::{BufRead, BufReader, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use bytes::Bytes;
use http::StatusCode;
use rawzip::{CompressionMethod, ZipArchiveWriter};
use serde_json::{Value, json};
use support::{Answer, View, eventually, scratch};

const PASSWORD: &str = "correct horse passing";
const FORM: &str = "multipart/form-data; boundary=TestBoundary";

/// A `tether-hub serve` that is running, and what it has written to its log.
struct Running {
    child: Child,
    lines: mpsc::Receiver<String>,
    log: Vec<String>,
    address: SocketAddr,
}

/// A `tether-hub` that ended: its exit code and everything it wrote to standard error.
#[derive(Debug)]
struct Ended {
    code: Option<i32>,
    stderr: String,
}

fn program(home: Option<&Path>, arguments: &[&str], variables: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tether-hub"));
    command.env_clear().args(arguments).stdin(Stdio::null());
    if let Some(home) = home {
        command.env("HOME", home);
    }
    for (name, value) in variables {
        command.env(name, value);
    }
    command
}

/// Runs a command that is meant to end and returns how.
fn finish(mut command: Command) -> Ended {
    let output = command.output().unwrap();
    Ended {
        code: output.status.code(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

impl Running {
    /// Starts `serve` and waits for the line that says where it listens, or for it to end.
    fn start(arguments: &[&str], variables: &[(&str, &str)]) -> Result<Self, Ended> {
        let home = scratch("home");
        std::fs::create_dir_all(&home).unwrap();
        let mut command = program(Some(&home), arguments, variables);
        command.stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        let mut log = Vec::new();
        loop {
            match lines.recv_timeout(Duration::from_secs(60)) {
                Ok(line) => {
                    let address = line
                        .split_once("the hub listens on ")
                        .map(|(_, address)| address.parse::<SocketAddr>().unwrap());
                    log.push(line);
                    if let Some(address) = address {
                        return Ok(Self {
                            child,
                            lines,
                            log,
                            address,
                        });
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let status = child.wait().unwrap();
                    return Err(Ended {
                        code: status.code(),
                        stderr: log.join("\n"),
                    });
                }
                Err(mpsc::RecvTimeoutError::Timeout) => panic!("the hub did not start: {log:?}"),
            }
        }
    }

    fn view(&self) -> View {
        View(self.address)
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.address.port())
    }

    /// Stops the hub the way an operator does, with SIGTERM, and returns its exit code and log.
    fn stop(mut self) -> Ended {
        let status = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status()
            .unwrap();
        assert!(status.success());
        let code = self.child.wait().unwrap().code();
        while let Ok(line) = self.lines.recv_timeout(Duration::from_secs(5)) {
            self.log.push(line);
        }
        Ended {
            code,
            stderr: self.log.join("\n"),
        }
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        cookie: &str,
        content_type: &str,
        body: impl Into<Bytes>,
    ) -> Answer {
        self.view()
            .send(
                method,
                path,
                &[
                    ("origin", &self.origin()),
                    ("cookie", cookie),
                    ("content-type", content_type),
                ],
                body,
            )
            .await
    }

    async fn account(&self, cookie: &str, body: Value) -> Answer {
        self.request(
            "POST",
            "/api/account",
            cookie,
            "application/json",
            body.to_string(),
        )
        .await
    }

    /// Signs in as the administrator the variables made, or panics.
    async fn sign_in(&self) -> String {
        let answer = self.try_sign_in("admin@example.com", PASSWORD).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
        answer
            .header("set-cookie")
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    }

    async fn try_sign_in(&self, email: &str, password: &str) -> Answer {
        self.account(
            "",
            json!({"action": "sign_in", "email": email, "password": password}),
        )
        .await
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn administrator() -> Vec<(&'static str, &'static str)> {
    vec![
        ("TETHER_HUB_ADMIN_EMAIL", "admin@example.com"),
        ("TETHER_HUB_ADMIN_PASSWORD", PASSWORD),
    ]
}

fn state_folder(name: &str) -> PathBuf {
    scratch(name)
}

fn files_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

// MARK: Where the hub listens and keeps its state

#[tokio::test]
async fn the_hub_listens_and_keeps_its_state_where_the_flags_or_variables_say() {
    // A port alone means this machine's loopback address and that port; 0 asks for a free one.
    let flags = state_folder("flags");
    let hub = Running::start(
        &[
            "serve",
            "--listen",
            "0",
            "--state-dir",
            flags.to_str().unwrap(),
        ],
        &[],
    )
    .unwrap();
    assert!(
        hub.address.ip().is_loopback() && hub.address.port() != 0,
        "{}",
        hub.address
    );
    let anonymous = hub.view().get("/api/fleet", "").await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    let kept = files_in(&flags);
    assert!(kept.iter().any(|name| name == "hub.json"), "{kept:?}");
    let ended = hub.stop();
    assert_eq!(ended.code, Some(0), "{}", ended.stderr);
    assert!(ended.stderr.contains("stopping"), "{}", ended.stderr);

    // The same settings from the environment.
    let variables = state_folder("variables");
    let hub = Running::start(
        &["serve"],
        &[
            ("TETHER_HUB_LISTEN", "127.0.0.1:0"),
            ("TETHER_HUB_STATE_DIR", variables.to_str().unwrap()),
        ],
    )
    .unwrap();
    assert_eq!(
        hub.view().get("/api/fleet", "").await.status,
        StatusCode::UNAUTHORIZED
    );
    assert!(files_in(&variables).iter().any(|name| name == "hub.json"));
    drop(hub);

    // A flag wins over its variable: the variable names a folder that must stay untouched and an
    // address nobody can listen on.
    let (chosen, ignored) = (state_folder("chosen"), state_folder("ignored"));
    let hub = Running::start(
        &[
            "serve",
            "--listen=127.0.0.1:0",
            "--state-dir",
            chosen.to_str().unwrap(),
        ],
        &[
            ("TETHER_HUB_LISTEN", "not an address"),
            ("TETHER_HUB_STATE_DIR", ignored.to_str().unwrap()),
        ],
    )
    .unwrap();
    assert!(files_in(&chosen).iter().any(|name| name == "hub.json"));
    assert!(!ignored.exists(), "{:?}", files_in(&ignored));
    drop(hub);
}

#[test]
fn a_hub_that_cannot_start_says_what_to_change_and_exits_one() {
    let folder = state_folder("refused");
    let folder = folder.to_str().unwrap();
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken_address = taken.local_addr().unwrap().to_string();
    let a_file = scratch("a-file");
    std::fs::write(&a_file, "not a folder").unwrap();

    let home = scratch("home-refused");
    std::fs::create_dir_all(&home).unwrap();
    let wrong = |arguments: &[&str], variables: &[(&str, &str)]| {
        finish(program(Some(&home), arguments, variables))
    };
    for (ended, says) in [
        (
            wrong(
                &["serve", "--listen", "not an address", "--state-dir", folder],
                &[],
            ),
            "“not an address” is not an address to listen on, such as 127.0.0.1:48640",
        ),
        (
            wrong(
                &["serve", "--state-dir", folder],
                &[("TETHER_HUB_LISTEN", "99999")],
            ),
            "“99999” is not an address to listen on",
        ),
        (
            wrong(
                &["serve", "--listen", "0.0.0.0:0", "--state-dir", folder],
                &[],
            ),
            "which other computers can reach over HTTP. Set --public-origin https://…",
        ),
        (
            wrong(
                &["serve", "--listen", &taken_address, "--state-dir", folder],
                &[],
            ),
            "--listen",
        ),
        (
            wrong(
                &[
                    "serve",
                    "--listen",
                    "0",
                    "--state-dir",
                    a_file.to_str().unwrap(),
                ],
                &[],
            ),
            "--state-dir",
        ),
        (
            wrong(
                &[
                    "serve",
                    "--listen",
                    "0",
                    "--public-origin",
                    "http://fleet.example.com",
                    "--state-dir",
                    folder,
                ],
                &[],
            ),
            "The public origin must use https://",
        ),
    ] {
        assert_eq!(ended.code, Some(1), "{}", ended.stderr);
        assert!(ended.stderr.contains(says), "{says}: {}", ended.stderr);
        // One failure, said once, with nothing about the machine beyond what was asked for.
        assert!(!ended.stderr.contains("panicked"), "{}", ended.stderr);
    }

    // With no flag, no variable and no home folder there is no state folder to use.
    let none = finish(program(None, &["serve", "--listen", "0"], &[]));
    assert_eq!(none.code, Some(1));
    assert!(
        none.stderr.contains(
            "Give a folder for the hub's state with --state-dir or TETHER_HUB_STATE_DIR."
        ),
        "{}",
        none.stderr
    );

    // An option the hub does not have, such as another program's name for the port, is a
    // mistake in the command and not a failure to start.
    let unknown = wrong(&["serve", "--port", "48640"], &[]);
    assert_eq!(unknown.code, Some(2));
    assert_eq!(unknown.stderr.trim(), "Unknown option --port.");
    std::fs::remove_file(a_file).unwrap();
}

// MARK: The first administrator

#[tokio::test]
async fn the_first_administrator_comes_from_two_variables_and_is_never_replaced_by_them() {
    let state = state_folder("admin-variables");
    let state = state.to_str().unwrap();
    let hub = Running::start(
        &["serve", "--listen", "0", "--state-dir", state],
        &administrator(),
    )
    .unwrap();
    let cookie = hub.sign_in().await;
    assert_eq!(
        hub.view().get("/api/fleet", &cookie).await.status,
        StatusCode::OK
    );
    assert_eq!(
        hub.try_sign_in("admin@example.com", "not the password")
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    drop(hub);

    // Once an administrator exists the variables are not read again: another pair neither
    // replaces the account nor adds one.
    let hub = Running::start(
        &["serve", "--listen", "0", "--state-dir", state],
        &[
            ("TETHER_HUB_ADMIN_EMAIL", "second@example.com"),
            ("TETHER_HUB_ADMIN_PASSWORD", "another long password"),
        ],
    )
    .unwrap();
    hub.sign_in().await;
    assert_eq!(
        hub.try_sign_in("second@example.com", "another long password")
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    drop(hub);

    // Half a pair, or a password that is too short, stops the hub before it listens, and creates
    // no account.
    for (variables, says) in [
        (
            vec![("TETHER_HUB_ADMIN_EMAIL", "admin@example.com")],
            "Set both TETHER_HUB_ADMIN_EMAIL and TETHER_HUB_ADMIN_PASSWORD, or neither.",
        ),
        (
            vec![("TETHER_HUB_ADMIN_PASSWORD", PASSWORD)],
            "Set both TETHER_HUB_ADMIN_EMAIL and TETHER_HUB_ADMIN_PASSWORD, or neither.",
        ),
        (
            vec![
                ("TETHER_HUB_ADMIN_EMAIL", "admin@example.com"),
                ("TETHER_HUB_ADMIN_PASSWORD", "short"),
            ],
            "8 characters",
        ),
    ] {
        let fresh = state_folder("admin-refused");
        let home = scratch("admin-home");
        std::fs::create_dir_all(&home).unwrap();
        let ended = finish(program(
            Some(&home),
            &[
                "serve",
                "--listen",
                "0",
                "--state-dir",
                fresh.to_str().unwrap(),
            ],
            &variables,
        ));
        assert_eq!(ended.code, Some(1), "{}", ended.stderr);
        assert!(ended.stderr.contains(says), "{says}: {}", ended.stderr);
        assert!(!ended.stderr.contains(PASSWORD));
        // Nothing was set up: a hub started on that folder asks for its first administrator.
        let hub = Running::start(
            &[
                "serve",
                "--listen",
                "0",
                "--state-dir",
                fresh.to_str().unwrap(),
            ],
            &[],
        )
        .unwrap();
        let settings = hub.view().get("/api/account", "").await.json();
        assert_eq!(settings["initialized"], false, "{settings}");
    }
}

#[test]
fn admin_init_needs_a_terminal_and_changes_nothing_without_one() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let state = state_folder("admin-init");
    std::fs::create_dir_all(&state).unwrap();
    let home = scratch("admin-init-home");
    std::fs::create_dir_all(&home).unwrap();
    let mut command = program(
        Some(&home),
        &["admin", "init", "--state-dir", state.to_str().unwrap()],
        &administrator(),
    );
    let ended = {
        command.stderr(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn().unwrap();
        // A pipe that carries a password is still not a terminal.
        child.stdin.take().map(|mut stdin| {
            stdin.write_all(format!("admin@example.com\n{PASSWORD}\n").as_bytes())
        });
        let output = child.wait_with_output().unwrap();
        Ended {
            code: output.status.code(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        }
    };
    assert_eq!(ended.code, Some(1), "{}", ended.stderr);
    assert_eq!(
        ended.stderr.trim(),
        "Run admin init in an interactive terminal on the hub machine."
    );
    assert!(!ended.stderr.contains(PASSWORD));
    // A hub started on that folder, without the variables, still asks for its first
    // administrator.
    let hub = Running::start(
        &[
            "serve",
            "--listen",
            "0",
            "--state-dir",
            state.to_str().unwrap(),
        ],
        &[],
    )
    .unwrap();
    let account = runtime.block_on(async { hub.view().get("/api/account", "").await.json() });
    assert_eq!(account["initialized"], false, "{account}");
}

// MARK: Upload limits and how long a build is kept

fn apk() -> Vec<u8> {
    let mut archive = ZipArchiveWriter::new(Vec::new());
    let (mut entry, config) = archive
        .new_file("AndroidManifest.xml")
        .compression_method(CompressionMethod::STORE)
        .start()
        .unwrap();
    let mut writer = config.wrap(&mut entry);
    writer.write_all(br#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="com.example.notes" android:versionCode="9" android:versionName="1.2"><application android:label="Notes"/></manifest>"#).unwrap();
    let (_, description) = writer.finish().unwrap();
    entry.finish(description).unwrap();
    archive.finish().unwrap()
}

const PNG: &[u8] =
    b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";

fn multipart(name: &str, bytes: &[u8], fields: &[(&str, &str)]) -> Vec<u8> {
    let mut data = format!("--TestBoundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").into_bytes();
    data.extend_from_slice(bytes);
    for (key, value) in fields {
        write!(
            data,
            "\r\n--TestBoundary\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{value}"
        )
        .unwrap();
    }
    data.extend_from_slice(b"\r\n--TestBoundary--\r\n");
    data
}

const TOO_LARGE: &str = "This upload exceeds the hub’s size limit.";

/// A hub with an administrator and these settings, and that administrator's session.
async fn hub_with(variables: &[(&str, &str)], name: &str) -> (Running, String) {
    let state = state_folder(name);
    let mut all = administrator();
    all.extend_from_slice(variables);
    let hub = Running::start(
        &[
            "serve",
            "--listen",
            "0",
            "--state-dir",
            state.to_str().unwrap(),
        ],
        &all,
    )
    .unwrap();
    let cookie = hub.sign_in().await;
    (hub, cookie)
}

async fn upload_build(hub: &Running, cookie: &str) -> Answer {
    hub.request(
        "POST",
        "/api/v1/builds",
        cookie,
        FORM,
        multipart("sample.apk", &apk(), &[]),
    )
    .await
}

async fn upload_comment(hub: &Running, cookie: &str) -> Answer {
    hub.request(
        "POST",
        "/api/v1/comments",
        cookie,
        FORM,
        multipart(
            "note.png",
            PNG,
            &[("build_id", "1"), ("body", "Looks right")],
        ),
    )
    .await
}

async fn upload_recording(hub: &Running, cookie: &str) -> Answer {
    hub.request(
        "POST",
        "/api/v1/recordings/upload?buildId=1",
        cookie,
        FORM,
        multipart("flow.mp4", &[7; 200], &[]),
    )
    .await
}

fn refused_as_too_large(answer: &Answer) {
    assert_eq!(
        answer.status,
        StatusCode::PAYLOAD_TOO_LARGE,
        "{}",
        answer.text()
    );
    assert_eq!(
        answer.json(),
        json!({"error": TOO_LARGE, "code": "too_large", "retryable": false})
    );
}

fn not_refused_as_too_large(answer: &Answer) {
    assert_ne!(
        answer.status,
        StatusCode::PAYLOAD_TOO_LARGE,
        "{}",
        answer.text()
    );
}

#[tokio::test]
async fn an_upload_limit_from_a_variable_refuses_the_file_that_is_larger() {
    // A limit that is zero, a word or empty is ignored, so the defaults apply (the same small
    // files are well inside them). Each variable is wrong in a different way. The other wrong
    // values are told apart in `library::tests`.
    let (hub, cookie) = hub_with(
        &[
            ("TETHER_MAX_BUILD_BYTES", "0"),
            ("TETHER_MAX_COMMENT_BYTES", "many"),
            ("TETHER_MAX_RECORDING_BYTES", ""),
        ],
        "limits-ignored",
    )
    .await;
    assert_eq!(
        upload_build(&hub, &cookie).await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        upload_comment(&hub, &cookie).await.status,
        StatusCode::CREATED
    );
    not_refused_as_too_large(&upload_recording(&hub, &cookie).await);
    drop(hub);

    // A build and a recording limit below the files' sizes refuse them, nothing is kept, and
    // the comment, which has its own limit, still goes through.
    let (hub, cookie) = hub_with(
        &[
            ("TETHER_MAX_BUILD_BYTES", "100"),
            ("TETHER_MAX_RECORDING_BYTES", "10"),
        ],
        "limits-build",
    )
    .await;
    refused_as_too_large(&upload_build(&hub, &cookie).await);
    assert_eq!(
        hub.view().get("/api/v1/builds/1", &cookie).await.status,
        StatusCode::NOT_FOUND
    );
    refused_as_too_large(&upload_recording(&hub, &cookie).await);
    drop(hub);

    // A comment limit refuses a comment only: the build and the recording have their own.
    let (hub, cookie) = hub_with(&[("TETHER_MAX_COMMENT_BYTES", "10")], "limits-comment").await;
    assert_eq!(
        upload_build(&hub, &cookie).await.status,
        StatusCode::CREATED
    );
    refused_as_too_large(&upload_comment(&hub, &cookie).await);
    not_refused_as_too_large(&upload_recording(&hub, &cookie).await);
}

#[tokio::test]
async fn the_fleet_answer_offers_the_recording_limit_under_the_upload_limit() {
    const MIB: i64 = 1024 * 1024;
    // The default, a chosen size, and one above what the hub takes of an upload, which is then
    // what the page is told, with room for the last frames.
    for (variables, expected) in [
        (vec![("TETHER_HUB_RECORDING_LIMIT", "")], 512 * MIB),
        (vec![("TETHER_HUB_RECORDING_LIMIT", "100")], 100 * MIB),
        (
            vec![
                ("TETHER_HUB_RECORDING_LIMIT", "2048"),
                ("TETHER_MAX_RECORDING_BYTES", "134217728"),
            ],
            124 * MIB,
        ),
    ] {
        let (hub, cookie) = hub_with(&variables, "recording-limit").await;
        let answer = hub.view().get("/api/fleet", &cookie).await;
        assert_eq!(
            answer.json()["max_recording_bytes"],
            expected,
            "{variables:?}"
        );
    }
}

#[tokio::test]
async fn a_build_is_kept_for_the_days_the_variable_gives_and_a_bad_value_means_seven() {
    let seconds = |days: i64| days * 86_400;
    // The days given, the longest keep time when more is asked, and the default when the value
    // is not a number of days. The other wrong values are told apart in `library::tests`.
    for (value, days) in [("2", 2), ("99999999", 36_500), ("a week", 7)] {
        let (hub, cookie) = hub_with(&[("TETHER_BUILD_TTL_DAYS", value)], "ttl").await;
        assert_eq!(
            upload_build(&hub, &cookie).await.status,
            StatusCode::CREATED
        );
        let before = chrono::Utc::now().timestamp();
        let answer = hub
            .request(
                "POST",
                "/api/v1/builds/1/schedule-deletion",
                &cookie,
                "application/json",
                "{}",
            )
            .await;
        let after = chrono::Utc::now().timestamp();
        assert_eq!(
            answer.status,
            StatusCode::OK,
            "{value:?}: {}",
            answer.text()
        );
        let deadline = answer.json()["delete_after"].as_i64().unwrap();
        assert!(
            (before + seconds(days)..=after + seconds(days)).contains(&deadline),
            "{value:?}: deleted after {} days, wanted {days}",
            (deadline - before) / 86_400
        );
        // Cancelling the schedule keeps the build for good.
        let cancelled = hub
            .request(
                "DELETE",
                "/api/v1/builds/1/schedule-deletion",
                &cookie,
                "application/json",
                "{}",
            )
            .await;
        assert_eq!(cancelled.json()["delete_after"], Value::Null);
    }
}

// MARK: The log a service manager writes to a file

/// The command docs/fleet-hub.md gives for rotating a log file that the hub holds open.
fn rotation_command() -> String {
    let guide = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/fleet-hub.md"),
    )
    .unwrap();
    let section = guide.split_once("### How much the hub logs").unwrap().1;
    let block = section.split_once("```sh\n").unwrap().1;
    block.split_once("\n```").unwrap().0.to_owned()
}

#[tokio::test]
async fn the_guides_rotation_keeps_the_log_file_the_hub_holds_open_and_a_rename_does_not() {
    let home = scratch("rotation-home");
    let logs = home.join("Library/Logs");
    std::fs::create_dir_all(&logs).unwrap();
    let file = logs.join("tether-hub.log");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    // As a service manager opens it: for appending, and handed to the hub as standard error.
    let stderr = std::fs::File::options()
        .create(true)
        .append(true)
        .open(&file)
        .unwrap();
    let state = state_folder("rotation");
    let mut command = program(
        Some(&home),
        &[
            "serve",
            "--listen",
            "0",
            "--state-dir",
            state.to_str().unwrap(),
        ],
        &[],
    );
    let child = command.stderr(stderr).spawn().unwrap();
    // Guarded from here on, so that a failed check does not leave the hub running.
    let mut hub = Running {
        child,
        lines: mpsc::channel().1,
        log: Vec::new(),
        address: SocketAddr::from(([127, 0, 0, 1], 0)),
    };
    let listening = || {
        read(&file).split_inclusive('\n').find_map(|line| {
            let (_, address) = line.strip_suffix('\n')?.split_once("the hub listens on ")?;
            address.parse::<SocketAddr>().ok()
        })
    };
    eventually("the hub listens", async || listening().is_some()).await;
    hub.address = listening().unwrap();

    // Renaming alone, as `newsyslog` does, leaves the hub writing to the renamed file.
    let renamed = logs.join("renamed.log");
    std::fs::rename(&file, &renamed).unwrap();
    let refused = hub
        .view()
        .send("GET", "/", &[("host", "elsewhere.example.com")], "")
        .await;
    assert_eq!(refused.status, StatusCode::MISDIRECTED_REQUEST);
    eventually("the line reaches the renamed file", async || {
        read(&renamed).contains("HTTP 421")
    })
    .await;
    assert!(!file.exists(), "the hub opened its log again");

    // The guide's command copies the file and empties it, and the hub goes on writing there.
    std::fs::rename(&renamed, &file).unwrap();
    let rotated = std::process::Command::new("sh")
        .arg("-c")
        .arg(rotation_command())
        .env_clear()
        .env("PATH", "/bin:/usr/bin")
        .env("HOME", &home)
        .status()
        .unwrap();
    assert!(rotated.success());
    let kept = read(&logs.join("tether-hub.log.1"));
    assert!(
        kept.contains("the hub listens on ") && kept.contains("HTTP 421"),
        "{kept}"
    );
    assert_eq!(read(&file), "");
    let refused = hub
        .view()
        .send(
            "POST",
            "/api/account",
            &[("origin", "http://elsewhere.example.com")],
            "{}",
        )
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    eventually("the next line reaches the emptied file", async || {
        read(&file).contains("HTTP 403")
    })
    .await;
    // Written at the start of the emptied file, not after a hole of the old length.
    assert!(!read(&file).contains('\0'));
    assert!(!read(&file).contains("HTTP 421"));
    // And the hub keeps no log file of its own beside its state.
    assert!(files_in(&state).iter().all(|name| !name.ends_with(".log")));
}
