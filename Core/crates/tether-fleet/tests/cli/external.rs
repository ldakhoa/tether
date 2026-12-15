use super::*;
use serde_json::json;
use tether_hub_link::{
    WsByteStream,
    agent::{self, Reply, local},
};

const ID: &str = "00000000-0000-4000-8000-00000000a001";
const OK: &str = r#"{"ok":true}"#;

fn http(listener: &TcpListener, path: &str, status: &str, reply: &str) -> Vec<u8> {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    );
    let request = exchange(listener, &response);
    let key = if path == "/api/v1/devices" {
        TOKEN
    } else {
        WRITER
    };
    assert_eq!(request.headers.split_whitespace().nth(1), Some(path));
    assert!(
        request
            .headers
            .contains(&format!("authorization: Bearer {key}\r\n"))
    );
    for secret in [
        "emulator-5556",
        "private-response",
        "private command",
        "Pixel_API",
    ] {
        assert!(!String::from_utf8_lossy(&request.body).contains(secret));
    }
    request.body
}

fn listing(listener: &TcpListener) {
    let data = json!({"items":[{"host":"Lab","sessionId":"a".repeat(43),"name":"Phone","displayName":"Test Phone","kind":"emulator","platform":"android","state":"booted","busy":false,"hidden":false}]});
    http(listener, "/api/v1/devices", "200 OK", &data.to_string());
}

fn agent_session(listener: &TcpListener, wrong_mac: bool, sharing: bool) -> Vec<String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let server = tokio::net::TcpListener::from_std(listener.try_clone().unwrap()).unwrap();
            let (socket, _) = server.accept().await.unwrap();
            let mut stream =
                WsByteStream::new(tokio_tungstenite::accept_async(socket).await.unwrap());
            agent::send(&mut stream, &Reply::Ready, agent::MAX_REPLY)
                .await
                .unwrap();
            let mut actions = Vec::new();
            loop {
                let cmd: agent::Request = agent::receive(&mut stream, agent::MAX_REQUEST)
                    .await
                    .unwrap();
                let reply = match cmd.tool.as_str() {
                    local::CHECK => {
                        let nonce = cmd.arguments["nonce"].as_str().unwrap();
                        let proof =
                            local::proof(if wrong_mac { "Other" } else { "Pixel_API" }, nonce)
                                .unwrap();
                        Reply::Done { text: proof }
                    }
                    "check_flow" => Reply::Done {
                        text: "flow-ready".into(),
                    },
                    agent::SHARE => Reply::Watching {
                        id: ID.into(),
                        origin: None,
                    },
                    agent::VIDEO_START => Reply::Done {
                        text: "video-started".into(),
                    },
                    agent::VIDEO_STOP => Reply::FlowVideo {
                        bytes: 12,
                        limited: false,
                    },
                    agent::VIDEO_READ => Reply::VideoChunk {
                        data: "AAAADGZ0eXBpc29t".into(),
                    },
                    "disconnect_device" => Reply::Released,
                    other => panic!("unexpected device input {other}"),
                };
                agent::send(&mut stream, &reply, agent::MAX_REPLY)
                    .await
                    .unwrap();
                if (sharing && cmd.tool == agent::SHARE) || (!sharing && cmd.tool == "check_flow") {
                    let create = http(
                        listener,
                        "/api/v1/runs",
                        "201 Created",
                        &json!({"id":ID,"deferredCases":true}).to_string(),
                    );
                    let body: Value = serde_json::from_slice(&create).unwrap();
                    assert_eq!(body["flows"], json!([{"name":"External command"}]));
                    assert_eq!(body["deferredCases"] == true, sharing);
                    let device = http(listener, &format!("/api/v1/runs/{ID}/device"), "200 OK", OK);
                    let device: Value = serde_json::from_slice(&device).unwrap();
                    assert_eq!(device["watchId"].as_str(), sharing.then_some(ID));
                    assert_eq!(device["deviceId"], "a".repeat(43));
                    http(
                        listener,
                        &format!("/api/v1/runs/{ID}/flows/0/start"),
                        "200 OK",
                        OK,
                    );
                }
                actions.push(cmd.tool);
                if matches!(reply, Reply::Released) {
                    break;
                }
            }
            actions
        })
        .await
        .unwrap()
    })
}

fn fake_adb(root: &Path) {
    let folder = root.join("platform-tools");
    fs::create_dir(&folder).unwrap();
    let adb = folder.join("adb");
    fs::write(
        &adb,
        r#"#!/bin/sh
case "$*" in
 devices) echo 'emulator-5556 device';;
 '-s emulator-5556 emu avd name') echo Pixel_API; echo OK;;
 *) exit 3;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(adb, Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn held_command_checks_identity_keeps_secrets_local_and_releases_before_publish() {
    for mismatch in [true, false] {
        let root = tempdir().unwrap();
        fake_adb(root.path());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            listing(&listener);
            let actions = agent_session(&listener, mismatch, true);
            if mismatch {
                assert_eq!(actions, [local::CHECK, "disconnect_device"]);
                return;
            }
            assert_eq!(
                actions,
                [
                    local::CHECK,
                    "check_flow",
                    agent::SHARE,
                    local::CHECK,
                    agent::VIDEO_START,
                    agent::VIDEO_STOP,
                    agent::VIDEO_READ,
                    "disconnect_device"
                ]
            );
            let create = http(&listener, &format!("/api/v1/runs/{ID}/cases"), "200 OK", OK);
            let body: Value = serde_json::from_slice(&create).unwrap();
            assert_eq!(
                body["flows"],
                json!([{"name":"before"},{"name":"ready"},{"name":"login"}])
            );
            let base = format!("/api/v1/runs/{ID}");
            let item = |suffix: &str| -> Value {
                serde_json::from_slice(&http(&listener, &format!("{base}/{suffix}"), "200 OK", OK))
                    .unwrap()
            };
            assert_eq!(item("flows/0")["status"], "skipped");
            let passed = item("flows/1");
            assert_eq!(passed["status"], "passed");
            assert!(passed.get("videoPending").is_none());
            let result = item("flows/2");
            assert_eq!(result["status"], "failed");
            assert_eq!(result["deviceName"], "Test Phone");
            assert_eq!(result["platform"], "android");
            assert_eq!(result["videoPending"], true);
            assert_eq!(result["suiteRecording"], true);
            let video = format!("{base}/flows/2/video");
            http(
                &listener,
                &format!("{video}/open"),
                "201 Created",
                r#"{"ok":true,"nextSeq":0}"#,
            );
            let bytes = http(
                &listener,
                &format!("{video}/chunks/0"),
                "200 OK",
                r#"{"ok":true,"nextSeq":1}"#,
            );
            assert_eq!(bytes, b"\0\0\0\x0cftypisom");
            assert_eq!(item("flows/2/video/end")["reason"], "done");
            assert_eq!(item("finish"), json!({"status":"failed","exitCode":17}));
        });
        let output=invoke(cli(root.path()).env("ANDROID_HOME",root.path()).args(["run","--hub",&origin,"--mac","Lab","--platform","android","--share-live","--share-video","--junit","output.xml","--","/bin/sh","-ec",r#"
            touch began
            test "$1" = 'private command'
            test "$TETHER_DEVICE_ID" = emulator-5556
            test "$ANDROID_SERIAL" = "$TETHER_DEVICE_ID"
            test "$TETHER_PLATFORM" = android
            test -z "$TETHER_HUB_API_TOKEN$TETHER_HUB_RUN_TOKEN$TETHER_AUTH_TOKEN$TETHER_DEVICE"
            echo '<testsuite><testcase name="before"><skipped/></testcase><testcase name="ready"/><testcase name="login"><failure message="private-response"/></testcase></testsuite>' >output.xml
            exit 17
        "#,"suite","private command"]),if mismatch{2}else{17});
        assert_eq!(root.path().join("began").exists(), !mismatch);
        if !mismatch {
            assert!(output.contains("/watch#"));
        }
        server.join().unwrap();
    }
}

#[test]
fn command_with_no_report_preserves_exit_status_and_interruptions() {
    use rustix::process::{Pid, Signal, kill_process};
    for (script, code, outcome) in [
        ("exit 0", 0, "passed"),
        ("exit 23", 23, "failed"),
        ("kill -KILL $$", 137, "failed"),
        ("touch started; sleep 20", 143, "aborted"),
    ] {
        let root = tempdir().unwrap();
        fake_adb(root.path());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            listing(&listener);
            let actions = agent_session(&listener, false, false);
            assert_eq!(actions.last().unwrap(), "disconnect_device");
            let result = http(
                &listener,
                &format!("/api/v1/runs/{ID}/flows/0"),
                "200 OK",
                OK,
            );
            let result: Value = serde_json::from_slice(&result).unwrap();
            assert_eq!(
                result["status"],
                if code == 0 { "passed" } else { "failed" }
            );
            let finish = http(
                &listener,
                &format!("/api/v1/runs/{ID}/finish"),
                "200 OK",
                OK,
            );
            let finish: Value = serde_json::from_slice(&finish).unwrap();
            assert_eq!(finish["exitCode"], code);
            assert_eq!(finish["status"], outcome);
        });
        let mut child = cli(root.path())
            .env("ANDROID_HOME", root.path())
            .args([
                "run", "--hub", &origin, "--device", "Phone", "--", "/bin/sh", "-ec", script,
            ])
            .spawn()
            .unwrap();
        if code == 143 {
            let start = Instant::now();
            while !root.path().join("started").exists() {
                assert!(start.elapsed() < Duration::from_secs(8));
                thread::sleep(Duration::from_millis(10));
            }
            kill_process(Pid::from_child(&child), Signal::TERM).unwrap();
        }
        assert_eq!(child.wait().unwrap().code(), Some(code));
        server.join().unwrap();
    }
}

#[test]
fn old_reports_and_invalid_arguments_never_connect_or_launch() {
    let root = tempdir().unwrap();
    fs::write(root.path().join("existing.xml"), "earlier report").unwrap();
    for opts in [
        vec!["--junit", "existing.xml"],
        vec!["--share-messages"],
        vec!["--json"],
        vec!["--platform", "invalid"],
    ] {
        invoke(
            cli(root.path())
                .args(["run", "--hub", "http://127.0.0.1:1"])
                .args(opts)
                .args(["--", "/usr/bin/touch", "started"]),
            2,
        );
    }
    assert!(!root.path().join("started").exists());
    assert_eq!(
        fs::read_to_string(root.path().join("existing.xml")).unwrap(),
        "earlier report"
    );
}
