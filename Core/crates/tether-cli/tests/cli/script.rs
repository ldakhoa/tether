use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

use super::*;

const HOME: &str = r#"{"tool":"press_button","arguments":{"button":"home"}}"#;
const DEVICES: &str = r#"{"tool":"list_devices"}"#;

#[test]
fn records_only_successful_tool_calls_with_resolved_arguments() {
    let world = allow();
    let path = world.folder().join("steps.jsonl");
    assert_eq!(world.tether(&["press", "home"]).code, 0);
    let failed = world.tether(&["tap", "Nowhere", "--save-script", "steps.jsonl"]);
    assert_eq!(failed.code, 1);
    assert!(!path.exists());

    let tap = world.tether(&[
        "--save-script",
        "steps.jsonl",
        "tap",
        "--id",
        "sign-in",
        "-d",
        "FAKE-IPHONE",
    ]);
    assert_eq!(tap.code, 0, "{}", tap.stderr);
    assert!(tap.stdout.contains("Tapped"));
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let url = format!("http://{}", world.bridge());
    let raw = world.tether(&[
        "--url",
        &url,
        "--auth-token",
        TOKEN,
        "call",
        "tap",
        "--args",
        r#"{"x":1,"y":2}"#,
        "x=25.5",
        "device=FAKE-IPHONE",
        "--save-script=steps.jsonl",
        "--json",
    ]);
    assert_eq!(raw.code, 0, "{}", raw.stderr);
    assert!(raw.json()["content"].is_array());
    assert_eq!(
        world
            .tether(&["tap", "Nowhere", "--save-script", "steps.jsonl"])
            .code,
        1
    );

    let script = fs::read_to_string(&path).unwrap();
    let steps: Vec<Value> = script
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        steps,
        [
            json!({"tool": "tap", "arguments": {"identifier": "sign-in"}}),
            json!({"tool": "tap", "arguments": {"x": 25.5, "y": 2}}),
        ]
    );
    assert!(!script.contains(TOKEN) && !script.contains(&url));

    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    phone.clear_events();
    let wrong_device = run(
        &world.socket,
        &["replay", "steps.jsonl"],
        &[("TETHER_DEVICE", "FAKE-IPAD")],
    );
    assert_eq!(wrong_device.code, 1, "{}", wrong_device.stderr);
    assert!(phone.touches().is_empty());
    let replay = run(
        &world.socket,
        &["replay", "steps.jsonl", "--device", "FAKE-IPHONE", "--json"],
        &[("TETHER_DEVICE", "FAKE-IPAD")],
    );
    assert_eq!(replay.code, 0, "{}", replay.stderr);
    assert_eq!(replay.json().as_array().unwrap().len(), 2);
    assert!(
        phone
            .touches()
            .iter()
            .any(|(_, point)| point.x == 25.5 && point.y == 2.0)
    );
    assert_eq!(fs::read_to_string(path).unwrap(), script);
}

#[test]
fn replay_keeps_approval_and_stops_at_the_first_tool_error() {
    let world = World::start(ApprovalDecision::Deny);
    let denied = world.tether(&["open-url", "https://example.com", "--save-script", "steps"]);
    assert_eq!(denied.code, 4, "{}", denied.stderr);
    assert!(!world.folder().join("steps").exists());

    for (middle, code) in [
        (
            json!({"tool":"open_url","arguments":{"url":"https://example.com"}}),
            4,
        ),
        (
            json!({"tool":"tap","arguments":{"label":"Not on screen"}}),
            1,
        ),
    ] {
        fs::write(
            world.folder().join("steps"),
            format!("{DEVICES}\n\n{middle}\n{HOME}"),
        )
        .unwrap();
        let replay = world.tether(&["replay", "steps", "--json"]);
        assert_eq!(replay.code, code, "{}", replay.stderr);
        assert!(replay.stderr.contains("Step 2 of 3"));
        if code == 4 {
            assert!(replay.stderr.contains("Asking for approval"));
        }
        let results = replay.json();
        assert_eq!(results.as_array().unwrap().len(), 2);
        assert_eq!(results[1]["isError"], true);
        assert!(world.events().is_empty());
    }
}

#[test]
fn recording_input_requires_separate_consent_including_inside_batch() {
    let world = allow();
    let path = world.folder().join("steps");
    let batch = r#"{"steps":[{"tool":"type_text","arguments":{"text":"sample-input"}}]}"#;
    for args in [
        &["type", "sample-input"][..],
        &["fill", "Email=sample-input"],
        &["key-sequence", "a", "b", "c"],
        &["paste", "sample-input"],
        &["call", "batch", "--args", batch],
        &[
            "defaults",
            "com.example.Test",
            "set",
            "AuthToken",
            "sample-input",
        ],
        &["open-url", "https://example.com/?token=sample-input"],
        &[
            "launch",
            "com.example.Test",
            "--env",
            "SESSION=sample-input",
        ],
    ] {
        let mut args = args.to_vec();
        args.extend(["--save-script", "steps"]);
        let refused = world.tether(&args);
        assert_eq!(refused.code, 2, "{args:?}: {}", refused.stderr);
        assert!(refused.stderr.contains("--save-script-input"));
        assert!(!refused.stderr.contains("sample-input"));
        assert!(!path.exists());
    }
    assert!(world.events().is_empty());

    let ran = world.tether(&[
        "call",
        "batch",
        "--args",
        batch,
        "--save-script",
        "steps",
        "--save-script-input",
    ]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let step: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(step["tool"], "batch");
    assert_eq!(
        step["arguments"],
        serde_json::from_str::<Value>(batch).unwrap()
    );
    let replay = world.tether(&["replay", "steps"]);
    assert_eq!(replay.code, 0, "{}", replay.stderr);
    assert!(replay.stdout.contains("Ran 1 step"));
}

#[test]
fn replay_checks_the_whole_script_before_acting() {
    let world = allow();
    for (last, code) in [
        ("malformed", 2),
        (r#"["list_devices",{}]"#, 2),
        (r#"{"tool":"shutdown_device"}"#, 2),
        (r#"{"tool":"tap","arguments":[]}"#, 2),
        (r#"{"tool":"tap","arguments":{"x":10}}"#, 2),
        (
            r#"{"tool":"tap","arguments":{"label":"Sign In","device":"other"}}"#,
            2,
        ),
        (r#"{"tool":"list_devices","unexpected":true}"#, 2),
        (r#"{"tool":"tool_not_available"}"#, 5),
    ] {
        fs::write(world.folder().join("steps"), format!("{HOME}\n{last}")).unwrap();
        let replay = run(
            &world.socket,
            &["replay", "steps"],
            &[("TETHER_DEVICE", "")],
        );
        assert_eq!(replay.code, code, "{last}: {}", replay.stderr);
        assert!(world.events().is_empty());
    }
    for args in [
        &["tools", "--save-script", "unused"][..],
        &["replay", "steps", "--save-script", "unused"],
        &["tap", "Sign In", "--save-script-input"],
        &["replay"],
        &["replay", "steps", "-d", " "],
        &["screenshot", "-o", "unused", "--save-script", "unused"],
    ] {
        assert_eq!(world.tether(args).code, 2, "{args:?}");
    }
    assert!(!world.folder().join("unused").exists());
}

#[test]
fn append_protects_existing_files_and_handles_a_missing_final_newline() {
    let world = allow();
    let path = world.folder().join("steps");
    let link = world.folder().join("link");
    let record = |target| world.tether(&["press", "home", "--save-script", target]);
    fs::write(&path, DEVICES).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_ne!(record("steps").code, 0);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&path, &link).unwrap();
    assert_ne!(record("link").code, 0);
    fs::remove_file(&link).unwrap();
    fs::hard_link(&path, &link).unwrap();
    assert_ne!(record("steps").code, 0);
    fs::remove_file(&link).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), DEVICES);

    fs::write(&path, "unrelated file").unwrap();
    assert_ne!(record("steps").code, 0);
    assert_eq!(fs::read_to_string(&path).unwrap(), "unrelated file");
    assert!(world.events().is_empty());
    fs::write(&path, DEVICES).unwrap();
    let ran = record("steps");
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let script = fs::read_to_string(&path).unwrap();
    assert_eq!(script.lines().count(), 2);
    assert_eq!(script.lines().next(), Some(DEVICES));
    let replay = world.tether(&["replay", "steps"]);
    assert_eq!(replay.code, 0, "{}", replay.stderr);
    assert!(replay.stdout.contains("Fake iPhone"));
}

#[test]
fn hand_written_steps_from_stdin_use_the_normal_video_tools() {
    let world = allow();
    let mut command = cli(&world.socket, &["replay", "-"]);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            br#"{"tool":"start_recording","arguments":{"path":"/movies/clip.mov"}}
{"tool":"stop_recording"}"#,
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("/movies/clip.mov"));
    assert!(stdout.contains("/recordings/take.mov"));
}

#[test]
fn streaming_replay_flushes_before_eof_and_never_runs_an_unfinished_line() {
    use std::sync::mpsc;
    let world = allow();
    let mut child = cli(&world.socket, &["replay", "-", "--stream"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let _ = tx.send(lines.next().unwrap().unwrap());
    });
    writeln!(input, "{DEVICES}").unwrap();
    let line = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("result before stdin closes");
    assert!(serde_json::from_str::<Value>(&line).unwrap()["content"].is_array());
    reader.join().unwrap();
    write!(input, "{HOME}").unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing newline"));
    assert!(world.events().is_empty());
}

#[test]
fn streaming_replay_stops_at_a_denial_and_rejects_file_input() {
    let world = World::start(ApprovalDecision::Deny);
    assert_ne!(world.tether(&["replay", "steps", "--stream"]).code, 0);
    let mut child = cli(&world.socket, &["replay", "-", "--stream"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        r#"{{"tool":"open_url","arguments":{{"url":"https://example.com"}}}}
{HOME}"#
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["isError"], true);
    assert!(world.events().is_empty());
}

#[test]
fn scripts_cannot_capture_or_replay_multiple_recipients() {
    let world = two_booted();
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    let tablet = world.backend.fake_session("FAKE-IPAD").unwrap();
    let args = json!({"devices":[{"device":"FAKE-IPHONE"},{"device":"FAKE-IPAD"}],
                      "commands":"tap #sign-in"})
    .to_string();
    let script = format!(r#"{{"tool":"run_on_devices","arguments":{args}}}"#);
    let path = world.folder().join("compare.jsonl");
    for mut call in [
        vec![
            "steps",
            "--text",
            "tap #sign-in",
            "-d",
            "FAKE-IPHONE",
            "-d",
            "FAKE-IPAD",
        ],
        vec!["call", "run_on_devices", "--args", &args],
    ] {
        call.extend(["--save-script", "compare.jsonl", "--save-script-input"]);
        assert_eq!(world.tether(&call).code, 2);
        assert!(!path.exists());
    }
    fs::write(&path, format!("{HOME}\n{script}\n")).unwrap();
    assert_eq!(
        world
            .tether(&["replay", "compare.jsonl", "-d", "FAKE-IPHONE"])
            .code,
        2
    );
    let mut child = cli(
        &world.socket,
        &["replay", "-", "--stream", "-d", "FAKE-IPHONE"],
    )
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    writeln!(child.stdin.take().unwrap(), "{script}").unwrap();
    assert_eq!(child.wait_with_output().unwrap().status.code(), Some(2));
    assert!(phone.events().is_empty() && tablet.events().is_empty());
    assert!(phone.touches().is_empty() && tablet.touches().is_empty());
}

#[test]
fn saving_typed_step_commands_requires_consent() {
    let world = allow();
    let path = world.folder().join("commands.jsonl");
    for args in [
        [
            "steps",
            "--text",
            r#"type "sample-input""#,
            "--save-script",
            "commands.jsonl",
        ],
        [
            "steps",
            "--text",
            r#"fill #email "sample-input""#,
            "--save-script",
            "commands.jsonl",
        ],
    ] {
        let refused = world.tether(&args);
        assert_eq!(refused.code, 2);
        assert!(refused.stderr.contains("--save-script-input"));
        assert!(!refused.stderr.contains("sample-input"));
        assert!(!path.exists());
    }
    assert!(world.events().is_empty());
    let ran = world.tether(&[
        "steps",
        "--text",
        r#"type "sample-input""#,
        "--save-script",
        "commands.jsonl",
        "--save-script-input",
    ]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(fs::read_to_string(&path).unwrap().contains("sample-input"));
    let tap = world.tether(&[
        "steps",
        "--text",
        "tap #sign-in",
        "--save-script",
        "commands.jsonl",
    ]);
    assert_eq!(tap.code, 0, "{}", tap.stderr);
}

#[derive(Default)]
struct ReplaceAfterStep {
    phone: std::sync::OnceLock<Arc<tether_core::testing::FakeSession>>,
    after: &'static str,
}

impl tether_core::host::ServerObserver for ReplaceAfterStep {
    fn status_changed(&self, _: tether_core::host::ServerStatus) {}

    fn activity(&self, activity: tether_core::host::AgentActivity) {
        if activity.tool == self.after
            && activity.outcome == tether_core::host::ActivityOutcome::Succeeded
        {
            self.phone
                .get()
                .unwrap()
                .set_emulator_generation("replacement");
        }
    }
}

#[test]
fn regular_and_streamed_replay_keep_the_first_registration_for_every_step() {
    use tether_core::model::TouchPhase;
    for stream in [false, true] {
        for selector in [None, Some("Fake iPhone"), Some("FAKE-IPHONE")] {
            let observer = Arc::new(ReplaceAfterStep {
                after: "tap",
                ..Default::default()
            });
            let world = World::start_with(ApprovalDecision::AllowOnce, |host| {
                host.observer = observer.clone()
            });
            let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
            assert!(observer.phone.set(phone.clone()).is_ok());
            let mut args = vec!["replay", "-"];
            if stream {
                args.push("--stream");
            }
            if let Some(device) = selector {
                args.extend(["-d", device]);
            }
            let mut child = cli(&world.socket, &args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let tap = r#"{"tool":"tap","arguments":{"x":40,"y":100}}"#;
            writeln!(child.stdin.take().unwrap(), "{tap}\n{DEVICES}\n{tap}").unwrap();
            let result = child.wait_with_output().unwrap();
            let taps = phone
                .touches()
                .iter()
                .filter(|(phase, _)| *phase == TouchPhase::Began)
                .count();
            assert_eq!(
                taps,
                1,
                "{args:?}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(!result.status.success(), "{args:?}");
        }
    }
}

#[test]
fn the_script_selects_before_a_host_only_first_line_even_through_the_http_bridge() {
    for remote in [false, true] {
        let observer = Arc::new(ReplaceAfterStep {
            after: "list_devices",
            ..Default::default()
        });
        let world = World::start_with(ApprovalDecision::AllowOnce, |host| {
            host.observer = observer.clone()
        });
        let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
        assert!(observer.phone.set(phone.clone()).is_ok());
        fs::write(world.folder().join("steps"), format!("{DEVICES}\n{HOME}")).unwrap();
        let result = if remote {
            let url = format!("http://{}", world.bridge());
            world.tether(&[
                "--url",
                &url,
                "--auth-token",
                TOKEN,
                "replay",
                "steps",
                "-d",
                "Fake iPhone",
            ])
        } else {
            world.tether(&["replay", "steps", "-d", "Fake iPhone"])
        };
        assert_ne!(result.code, 0);
        assert!(result.stderr.contains("Step 2 of 2"));
        assert!(phone.events().is_empty());
    }
}

#[test]
fn steps_for_several_devices_are_not_saved_and_never_ignore_the_replay_device() {
    let world = two_booted();
    let launch = "launch \"com.example.Notes\"";
    let pair = ["--device", "FAKE-IPHONE", "--device", "FAKE-IPAD"];
    let launches = |device: &str| world.backend.fake_session(device).unwrap().events().len();

    let save = ["steps", "--text", launch, "--save-script", "steps"];
    let saved = world.tether(&[&save[..], &pair].concat());
    assert_eq!(saved.code, 2, "{}", saved.stderr);
    assert!(saved.stderr.contains("several devices"), "{}", saved.stderr);
    assert!(!world.folder().join("steps").exists());

    let step = json!({"tool": "run_on_devices", "arguments": {
        "commands": launch,
        "devices": [{"device": "FAKE-IPHONE"}, {"device": "FAKE-IPAD"}],
    }});
    fs::write(world.folder().join("steps"), format!("{HOME}\n{step}")).unwrap();
    let replay = ["replay", "steps"];
    for refused in [
        world.tether(&[&replay[..], &["--device", "FAKE-IPAD"]].concat()),
        run(&world.socket, &replay, &[("TETHER_DEVICE", "FAKE-IPAD")]),
    ] {
        assert_eq!(refused.code, 2, "{}", refused.stderr);
        assert!(refused.stderr.contains("Step 2 of 2 (run_on_devices)"));
        assert!(refused.stderr.contains("TETHER_DEVICE"));
    }
    assert_eq!((launches("FAKE-IPHONE"), launches("FAKE-IPAD")), (0, 0));

    fs::write(world.folder().join("steps"), step.to_string()).unwrap();
    let ran = run(&world.socket, &replay, &[("TETHER_DEVICE", "")]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!((launches("FAKE-IPHONE"), launches("FAKE-IPAD")), (1, 1));
}

#[test]
fn an_explicit_group_cannot_be_mixed_streamed_or_extended_by_a_recorder() {
    let world = two_booted();
    let file = world.folder().join("compare.jsonl");
    let group = json!({"tool":"run_on_devices","arguments":{
        "devices":[{"device":"FAKE-IPHONE"},{"device":"FAKE-IPAD"}],
        "commands": r#"launch "com.example.Notes""#
    }})
    .to_string();
    for script in [
        format!("{DEVICES}\n{group}"),
        format!("{group}\n{HOME}"),
        format!("{group}\n{group}"),
    ] {
        fs::write(&file, script).unwrap();
        let result = run(
            &world.socket,
            &["replay", "compare.jsonl"],
            &[("TETHER_DEVICE", "")],
        );
        assert_eq!(result.code, 2, "{}", result.stderr);
        assert!(result.stderr.contains("Replay it alone"));
    }

    let mut child = cli(&world.socket, &["replay", "-", "--stream"])
        .env_remove("TETHER_DEVICE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{group}").unwrap();
    assert_eq!(child.wait_with_output().unwrap().status.code(), Some(2));

    fs::write(&file, &group).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let append = world.tether(&[
        "press",
        "home",
        "-d",
        "FAKE-IPHONE",
        "--save-script",
        "compare.jsonl",
    ]);
    assert_ne!(append.code, 0);
    assert!(
        append.stderr.contains("several devices"),
        "{}",
        append.stderr
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), group);
    for id in ["FAKE-IPHONE", "FAKE-IPAD"] {
        let session = world.backend.fake_session(id).unwrap();
        assert!(session.events().is_empty() && session.touches().is_empty());
    }
}
