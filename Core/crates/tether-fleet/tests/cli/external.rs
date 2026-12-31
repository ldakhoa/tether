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
    list_devices(listener, true);
}

fn list_devices(listener: &TcpListener, warm: bool) {
    let mut phone = json!({"host":"Lab","sessionId":"a".repeat(43),"name":"Phone","displayName":"Test Phone","kind":"emulator","platform":"android","state":"shutdown","busy":false,"hidden":false});
    if !warm {
        phone["revision"] = json!("r".repeat(43));
    }
    phone["model"] = json!("Pixel 9");
    phone["osVersion"] = json!("15.1");
    phone["capabilities"] = json!(["end_session"]);
    let mut items = vec![phone.clone()];
    if warm {
        items[0]["name"] = json!("Spare");
        items[0]["sessionId"] = json!("b".repeat(43));
        phone["state"] = json!("booted");
        items.push(phone);
    }
    let data = json!({"items":items});
    http(listener, "/api/v1/devices", "200 OK", &data.to_string());
}

fn agent_session(listener: &TcpListener, wrong_mac: bool, sharing: bool) -> Vec<String> {
    session(listener, wrong_mac, sharing, None)
}

fn session(
    listener: &TcpListener,
    wrong_mac: bool,
    sharing: bool,
    boot: Option<Reply>,
) -> Vec<String> {
    session_with_report(listener, wrong_mac, sharing, boot, sharing, true, None)
}

enum Fault<'a> {
    Revoke(&'a Path),
    LoseBootReply,
    LoseReleaseReply,
    WrongReleaseReply,
    MissingDeviceAck,
    MissingStartAck,
    RevokeDuringVideo,
    StallProof(&'a Path),
}

fn session_with_report(
    listener: &TcpListener,
    wrong_mac: bool,
    sharing: bool,
    boot: Option<Reply>,
    deferred_cases: bool,
    first_lease: bool,
    fault: Option<Fault<'_>>,
) -> Vec<String> {
    let cold = boot.is_some();
    let mut reserve = first_lease && !wrong_mac;
    let mut boot = boot;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let server = tokio::net::TcpListener::from_std(listener.try_clone().unwrap()).unwrap();
            let (socket, _) = server.accept().await.unwrap();
            use tokio_tungstenite::tungstenite::handshake::server::Request as Handshake;
            let mut stream = WsByteStream::new(
                tokio_tungstenite::accept_hdr_async(socket, |request: &Handshake, response| {
                    let query = cold.then(|| format!("revision={}", "r".repeat(43)));
                    assert_eq!(request.uri().query(), query.as_deref());
                    Ok(response)
                })
                .await
                .unwrap(),
            );
            agent::send(&mut stream, &Reply::Ready, agent::MAX_REPLY)
                .await
                .unwrap();
            let mut actions = Vec::new();
            loop {
                let cmd: agent::Request = agent::receive(&mut stream, agent::MAX_REQUEST)
                    .await
                    .unwrap();
                let reply = match cmd.tool.as_str() {
                    "boot_device" if matches!(fault, Some(Fault::LoseBootReply)) => {
                        actions.push(cmd.tool);
                        break;
                    }
                    local::CHECK if matches!(fault, Some(Fault::StallProof(path)) if path.exists()) => {
                        actions.push(cmd.tool);
                        // Wait for the client to abandon the channel. Never acknowledge release.
                        assert!(agent::receive::<agent::Request>(&mut stream, agent::MAX_REQUEST).await.is_err());
                        break;
                    }
                    "boot_device" => {
                        assert_eq!(cmd.arguments["admission"], "immediate");
                        boot.take().expect("unexpected boot")
                    }
                    local::CHECK if matches!(fault, Some(Fault::RevokeDuringVideo))
                        && actions.iter().any(|tool| tool == agent::VIDEO_START) => Reply::Failed {
                        message: "private-response".into(),
                    },
                    local::CHECK if matches!(fault, Some(Fault::Revoke(path)) if path.exists()) => Reply::Failed {
                        message: "private-response".into(),
                    },
                    local::CHECK | local::CHECK_SHUTDOWN => {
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
                    "disconnect_device" if matches!(fault, Some(Fault::LoseReleaseReply)) => {
                        actions.push(cmd.tool);
                        break;
                    }
                    "disconnect_device" if matches!(fault, Some(Fault::WrongReleaseReply)) => Reply::Done {
                        text: "private-response".into(),
                    },
                    "disconnect_device" => Reply::Released,
                    other => panic!("unexpected device input {other}"),
                };
                agent::send(&mut stream, &reply, agent::MAX_REPLY)
                    .await
                    .unwrap();
                if reserve && matches!(cmd.tool.as_str(), local::CHECK | local::CHECK_SHUTDOWN) {
                    reserve = false;
                    let create = http(
                        listener,
                        "/api/v1/runs",
                        "201 Created",
                        &json!({"id":ID,"deferredCases":true}).to_string(),
                    );
                    let body: Value = serde_json::from_slice(&create).unwrap();
                    assert_eq!(body["flows"], json!([{"name":"External command"}]));
                    assert_eq!(body["deferredCases"] == true, deferred_cases);
                }
                if (sharing && cmd.tool == agent::SHARE) || (!sharing && cmd.tool == "check_flow") {
                    let attached = !matches!(fault, Some(Fault::MissingDeviceAck));
                    let device = http(listener, &format!("/api/v1/runs/{ID}/device"), "200 OK",
                        if attached { OK } else { r#"{"error":"private-response"}"# });
                    let device: Value = serde_json::from_slice(&device).unwrap();
                    assert_eq!(device["cold"], cold);
                    assert_eq!(device["watchId"].as_str(), sharing.then_some(ID));
                    assert_eq!(device["deviceId"], "a".repeat(43));
                    if attached {
                        http(
                            listener,
                            &format!("/api/v1/runs/{ID}/flows/0/start"),
                            "200 OK",
                            if matches!(fault, Some(Fault::MissingStartAck)) { "private-response" } else { OK },
                        );
                    }
                }
                let disconnect = cmd.tool == "disconnect_device";
                actions.push(cmd.tool);
                if disconnect {
                    break;
                }
            }
            actions
        })
        .await
        .unwrap()
    })
}

fn interrupted(listener: &TcpListener, code: i32, reason: &str) {
    let body = http(listener, &format!("/api/v1/runs/{ID}/finish"), "200 OK", OK);
    let result: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(result["status"], "aborted");
    assert_eq!(result["exitCode"], code);
    let message = result["errorMessage"].as_str().unwrap();
    assert!(
        message.contains(reason),
        "{message:?} should contain {reason:?}"
    );
    assert!(message.contains("cleanup is unconfirmed"));
    assert!(message.contains("command did not start"));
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
    // `stored`: the hub takes the results together with the list of test cases.
    for (mismatch, stored) in [(true, false), (false, false), (false, true)] {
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
                    local::CHECK,
                    local::CHECK,
                    agent::VIDEO_STOP,
                    agent::VIDEO_READ,
                    "disconnect_device"
                ]
            );
            let answer = if stored {
                r#"{"ok":true,"resultsStored":true}"#
            } else {
                OK
            };
            let cases = http(
                &listener,
                &format!("/api/v1/runs/{ID}/cases"),
                "200 OK",
                answer,
            );
            let body: Value = serde_json::from_slice(&cases).unwrap();
            let flows = body["flows"].as_array().unwrap();
            let names: Vec<_> = flows.iter().map(|flow| &flow["name"]).collect();
            assert_eq!(names, ["before", "ready", "login"]);
            let base = format!("/api/v1/runs/{ID}");
            let item = |suffix: &str| -> Value {
                serde_json::from_slice(&http(&listener, &format!("{base}/{suffix}"), "200 OK", OK))
                    .unwrap()
            };
            if !stored {
                for (index, flow) in flows.iter().enumerate() {
                    assert_eq!(item(&format!("flows/{index}")), flow["result"]);
                }
            }
            assert_eq!(flows[0]["result"]["status"], "skipped");
            let passed = &flows[1]["result"];
            assert_eq!(passed["status"], "passed");
            assert!(passed.get("videoPending").is_none());
            let result = &flows[2]["result"];
            assert_eq!(result["status"], "failed");
            assert_eq!(result["deviceName"], "Test Phone");
            assert_eq!(result["deviceId"], "a".repeat(43));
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
        let output=invoke(cli(root.path()).env("ANDROID_HOME",root.path()).args(["run","--timings","--hub",&origin,"--mac","Lab","--platform","android","--model","Pixel 9","--min-os","15","--max-os","15.1","--kind","emulator","--capabilities","end_session","--share-live","--share-video","--junit","output.xml","--","/bin/sh","-ec",r#"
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
            let sample = admission_sample(&output);
            assert_eq!(sample["grants"], 1);
            assert!(sample["bootRequestUs"].is_null());
        } else {
            assert!(!output.contains("tether-fleet: Admission "));
        }
        server.join().unwrap();
    }
}

#[test]
fn stopping_a_command_after_release_sends_no_more_video_data() {
    use rustix::process::{Pid, Signal, kill_process};
    for opened in [false, true] {
        let root = tempdir().unwrap();
        fake_adb(root.path());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let mut child = cli(root.path())
            .env("ANDROID_HOME", root.path())
            .args([
                "run",
                "--hub",
                &origin,
                "--device",
                "Phone",
                "--share-video",
                "--",
                "/bin/sh",
                "-ec",
                "exit 0",
            ])
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = child.stderr.take().unwrap();
        let (sent, observed) = std::sync::mpsc::channel();
        let messages = thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                if line.unwrap().contains("cancelling the run") {
                    sent.send(()).unwrap();
                }
            }
        });

        listing(&listener);
        let actions = session_with_report(&listener, false, false, None, false, true, None);
        assert!(actions.ends_with(&[agent::VIDEO_READ.into(), "disconnect_device".into()]));
        let base = format!("/api/v1/runs/{ID}/flows/0");
        let (path, status, body) = if opened {
            http(&listener, &base, "200 OK", OK);
            (
                format!("{base}/video/open"),
                "201 Created",
                r#"{"ok":true,"nextSeq":0}"#,
            )
        } else {
            (base.clone(), "200 OK", OK)
        };
        // Stop after the publisher sent its request and before it receives the acknowledgement.
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        before_ack(&listener, &response, |request| {
            assert_eq!(
                request.headers.split_whitespace().nth(1),
                Some(path.as_str())
            );
            kill_process(Pid::from_child(&child), Signal::TERM).unwrap();
            observed.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        if opened {
            let end = http(&listener, &format!("{base}/video/end"), "200 OK", OK);
            assert_eq!(
                serde_json::from_slice::<Value>(&end).unwrap(),
                json!({"lastSeq":-1,"reason":"cancelled"})
            );
        }
        let finish = http(
            &listener,
            &format!("/api/v1/runs/{ID}/finish"),
            "200 OK",
            OK,
        );
        let finish: Value = serde_json::from_slice(&finish).unwrap();
        assert_eq!(finish["status"], "aborted");
        assert_eq!(finish["exitCode"], 143);
        assert_eq!(child.wait().unwrap().code(), Some(143));
        messages.join().unwrap();
    }
}

#[test]
fn interrupted_junit_publication_sends_no_later_cases_or_retries() {
    use rustix::process::{Pid, Signal, kill_process};
    for (at, busy) in [("cases", false), ("flows/0", false), ("flows/0", true)] {
        let root = tempdir().unwrap();
        fake_adb(root.path());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let mut child = cli(root.path())
            .env("ANDROID_HOME", root.path())
            .args([
                "run", "--hub", &origin, "--device", "Phone", "--share-messages", "--junit", "output.xml",
                "--", "/bin/sh", "-ec",
                r#"echo once >> ran
                   echo '<testsuite><testcase name="first"/><testcase name="second"><failure message="later message"/></testcase></testsuite>' >output.xml"#,
            ])
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = child.stderr.take().unwrap();
        let (sent, observed) = std::sync::mpsc::channel();
        let messages = thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                if line.unwrap().contains("cancelling the run") {
                    sent.send(()).unwrap();
                }
            }
        });

        listing(&listener);
        let actions = session_with_report(&listener, false, false, None, true, true, None);
        assert_eq!(actions.last().unwrap(), "disconnect_device");
        let base = format!("/api/v1/runs/{ID}");
        if at != "cases" {
            // This hub needs separate results even after accepting the case list.
            http(&listener, &format!("{base}/cases"), "200 OK", OK);
        }
        let status = if busy {
            "503 Service Unavailable\r\nRetry-After: 1\r\nX-Tether-Hub: busy"
        } else {
            "200 OK"
        };
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{OK}",
            OK.len()
        );
        before_ack(&listener, &response, |request| {
            assert_eq!(
                request.headers.split_whitespace().nth(1),
                Some(format!("{base}/{at}").as_str())
            );
            kill_process(Pid::from_child(&child), Signal::TERM).unwrap();
            observed.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        let finish = http(&listener, &format!("{base}/finish"), "200 OK", OK);
        let finish: Value = serde_json::from_slice(&finish).unwrap();
        assert_eq!(finish["status"], "aborted");
        assert_eq!(finish["exitCode"], 143);
        assert!(!finish.to_string().contains("later message"));
        assert_eq!(child.wait().unwrap().code(), Some(143));
        messages.join().unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("ran")).unwrap(),
            "once\n"
        );
    }
}

#[test]
fn an_incomplete_command_report_keeps_the_process_exit_code() {
    for (failed, code, expected) in [("cases", 17, 17), ("flows/0", 31, 31), ("cases", 0, 2)] {
        let root = tempdir().unwrap();
        fake_adb(root.path());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            listing(&listener);
            session_with_report(&listener, false, false, None, true, true, None);
            let base = format!("/api/v1/runs/{ID}");
            if failed != "cases" {
                http(&listener, &format!("{base}/cases"), "200 OK", OK);
            }
            http(&listener, &format!("{base}/{failed}"), "200 OK", "{}");
            let finish = http(&listener, &format!("{base}/finish"), "200 OK", OK);
            let finish: Value = serde_json::from_slice(&finish).unwrap();
            assert_eq!(finish["status"], "aborted");
            assert_eq!(finish["errorMessage"], "The Fleet report is incomplete.");
            assert_eq!(finish["exitCode"], expected);
        });
        invoke(
            cli(root.path()).env("ANDROID_HOME", root.path()).args([
                "run", "--hub", &origin, "--device", "Phone", "--junit", "output.xml",
                "--", "/bin/sh", "-ec",
                &format!(r#"echo '<testsuite><testcase name="result"/></testsuite>' >output.xml; exit {code}"#),
            ]),
            expected,
        );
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
        ("echo partial > partial.xml; sleep 20", 2, "aborted"),
    ] {
        let root = tempdir().unwrap();
        fake_adb(root.path());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            listing(&listener);
            let actions = session_with_report(&listener, false, false, None, code == 2, true, None);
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
            if code == 2 {
                assert_eq!(result["failureKind"], "environment");
                assert_eq!(
                    result["failureMessage"],
                    "External command exceeded its time limit."
                );
            }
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
            .args(["run", "--hub", &origin, "--device", "Phone"])
            .args(if code == 2 {
                &["--command-timeout", "1", "--junit", "partial.xml"][..]
            } else {
                &[]
            })
            .args(["--", "/bin/sh", "-ec", script])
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
        vec!["--command-timeout", "0"],
        vec!["--command-timeout", "86401"],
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

fn fake_avd(dir: &Path) {
    fake_adb(dir);
    let avd = dir.join("Pixel_API.avd");
    fs::create_dir(&avd).unwrap();
    fs::write(avd.join("config.ini"), "AvdId=Pixel_API\n").unwrap();
    fs::write(
        dir.join("Pixel_API.ini"),
        format!("path={}\n", avd.display()),
    )
    .unwrap();
}

fn admission_sample(stderr: &str) -> Value {
    let mut lines = stderr
        .lines()
        .filter_map(|line| line.strip_prefix("tether-fleet: Admission "));
    let sample: Value = serde_json::from_str(lines.next().expect("missing timings")).unwrap();
    assert!(lines.next().is_none());
    assert_eq!(sample.as_object().unwrap().len(), 3);
    assert!(sample["requestToGrantUs"].is_u64());
    sample
}

#[test]
fn cold_emulator_requires_local_proof_on_every_lease_and_a_live_serial() {
    for case in ["wrong", "denied", "storage", "missing", "retry", "lost"] {
        let root = tempdir().unwrap();
        let dir = root.path();
        fake_avd(dir);
        if case == "missing" {
            fs::write(dir.join("platform-tools/adb"), "#!/bin/sh\nexit 0\n").unwrap();
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            list_devices(&listener, false);
            let check = local::CHECK_SHUTDOWN;
            let release = "disconnect_device";
            let boot = "boot_device";
            if case == "retry" {
                let wait = Reply::Waiting {
                    reason: agent::Admission::Load,
                };
                assert_eq!(
                    session(&listener, false, false, Some(wait)),
                    [check, boot, release]
                );
            }
            let reply = if matches!(case, "denied" | "storage") {
                Reply::Failed {
                    message: if case == "storage" {
                        agent::START_STORAGE_FAILURE.into()
                    } else {
                        format!("{} private-response", agent::START_STORAGE_FAILURE)
                    },
                }
            } else {
                Reply::Done {
                    text: "started".into(),
                }
            };
            let actions = session_with_report(
                &listener,
                case == "wrong",
                case == "missing",
                Some(reply),
                false,
                case != "retry",
                (case == "lost").then_some(Fault::LoseBootReply),
            );
            if matches!(case, "missing" | "denied" | "storage" | "lost") {
                interrupted(
                    &listener,
                    if case == "lost" { 8 } else { 2 },
                    match case {
                        "lost" => "Boot result unknown. Release was not confirmed.",
                        "denied" => "Device boot failed or was refused.",
                        "storage" => agent::START_STORAGE_FAILURE,
                        "missing" => "Local device identification failed.",
                        _ => unreachable!(),
                    },
                );
            }
            match case {
                "lost" => assert_eq!(actions, [check, boot]),
                "wrong" => assert_eq!(actions, [check, release]),
                "denied" | "storage" => assert_eq!(actions, [check, boot, release]),
                "missing" => {
                    assert_eq!(actions, [check, boot, local::CHECK, "check_flow", release])
                }
                _ => {
                    assert_eq!(
                        actions,
                        [
                            check,
                            boot,
                            local::CHECK,
                            "check_flow",
                            local::CHECK,
                            local::CHECK,
                            release
                        ]
                    );
                    let base = format!("/api/v1/runs/{ID}");
                    http(&listener, &format!("{base}/flows/0"), "200 OK", OK);
                    http(&listener, &format!("{base}/finish"), "200 OK", OK);
                }
            }
        });
        let (stdout, output) = invoke_streams(
            cli(dir)
                .env("ANDROID_HOME", dir)
                .env("ANDROID_AVD_HOME", dir)
                .args([
                    "run",
                    "--timings",
                    "--hub",
                    &origin,
                    "--platform",
                    "android",
                    "--",
                    "/bin/sh",
                    "-ec",
                    r#"test "$ANDROID_SERIAL" = emulator-5556 && touch began"#,
                ]),
            match case {
                "retry" => 0,
                "lost" => 8,
                _ => 2,
            },
        );
        assert!(!stdout.contains("tether-fleet: Admission "));
        if case == "retry" {
            let timing = admission_sample(&output);
            assert_eq!(timing["grants"], 2);
            assert!(timing["requestToGrantUs"].as_u64().unwrap() >= 2_000_000);
            assert!(timing["bootRequestUs"].is_u64());
        } else {
            assert!(!output.contains("tether-fleet: Admission "));
        }
        if case == "lost" {
            assert!(
                output.contains("Boot result unknown. Release was not confirmed."),
                "{output}"
            );
        }
        assert!(!output.contains("private-response"));
        assert_eq!(
            output.contains(agent::START_STORAGE_FAILURE),
            case == "storage",
            "{case}"
        );
        assert_eq!(dir.join("began").exists(), case == "retry", "{case}");
        server.join().unwrap();
    }
}

#[test]
fn missing_setup_ack_releases_before_aborting_without_dispatch() {
    for fault in [Fault::MissingDeviceAck, Fault::MissingStartAck] {
        let root = tempdir().unwrap();
        fake_adb(root.path());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            listing(&listener);
            assert_eq!(
                session_with_report(&listener, false, false, None, false, true, Some(fault)),
                [local::CHECK, "check_flow", "disconnect_device"]
            );
            interrupted(&listener, 2, "Fleet did not confirm the run setup.");
        });
        let output = invoke(
            cli(root.path()).env("ANDROID_HOME", root.path()).args([
                "run",
                "--hub",
                &origin,
                "--session",
                &"a".repeat(43),
                "--",
                "/usr/bin/touch",
                "began",
            ]),
            2,
        );
        assert!(!output.contains("private-response"));
        assert!(!root.path().join("began").exists());
        server.join().unwrap();
    }
}

#[test]
fn cancellation_or_timeout_while_waiting_never_starts_the_command() {
    use rustix::process::{Pid, Signal, kill_process};
    for cancel in [false, true] {
        let root = tempdir().unwrap();
        fake_avd(root.path());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let mut child = cli(root.path())
            .env("ANDROID_HOME", root.path())
            .env("ANDROID_AVD_HOME", root.path())
            .args([
                "run",
                "--hub",
                &origin,
                "--device",
                "Phone",
                "--admission-timeout",
                if cancel { "60" } else { "0" },
                "--",
                "/usr/bin/touch",
                "began",
            ])
            .spawn()
            .unwrap();
        list_devices(&listener, false);
        let wait = Reply::Waiting {
            reason: agent::Admission::Capacity,
        };
        assert_eq!(
            session(&listener, false, false, Some(wait)),
            [local::CHECK_SHUTDOWN, "boot_device", "disconnect_device"]
        );
        if cancel {
            kill_process(Pid::from_child(&child), Signal::TERM).unwrap();
        }
        interrupted(
            &listener,
            if cancel { 143 } else { 11 },
            if cancel {
                "Device preparation cancelled."
            } else {
                "Fleet admission timed out."
            },
        );
        assert_eq!(
            child.wait().unwrap().code(),
            Some(if cancel { 143 } else { 11 })
        );
        assert!(!root.path().join("began").exists());
    }
}

#[test]
fn shutdown_selection_requires_an_explicit_target_and_unambiguous_host() {
    let root = tempdir().unwrap();
    fake_avd(root.path());
    let phone = json!({"host":"Lab","sessionId":"a".repeat(43),"name":"Phone","displayName":"Test Phone","kind":"emulator","platform":"android","state":"shutdown","busy":false,"hidden":false});
    let mut second = phone.clone();
    second["host"] = json!("Studio");
    second["model"] = json!("Pixel 8");
    second["osVersion"] = json!("15");
    let pinned = "a".repeat(43);
    second["sessionId"] = json!("b".repeat(43));
    for (args, reason) in [
        (vec![], "no matching fleet device"),
        (vec!["--platform", "android"], "choose the local Mac"),
        (vec!["--device", "Phone"], "ambiguous fleet device name"),
        (
            vec!["--device", "Phone", "--model", "Pixel 8"],
            "ambiguous fleet device name",
        ),
        (
            vec!["--session", &pinned, "--model", "Pixel 8"],
            "no matching fleet device",
        ),
        (
            vec!["--session", &pinned, "--min-os", "14"],
            "no matching fleet device",
        ),
        (
            vec!["--session", &pinned, "--capabilities", "end_session"],
            "no matching fleet device",
        ),
        (
            vec!["--mac", "Unknown", "--platform", "android"],
            "no matching fleet device",
        ),
    ] {
        let (origin, server) = hub("200 OK", &json!({"items":[phone,second]}).to_string());
        let output = invoke(
            cli(root.path())
                .env("ANDROID_HOME", root.path())
                .env("ANDROID_AVD_HOME", root.path())
                .args(["run", "--hub", &origin])
                .args(args)
                .args(["--", "/usr/bin/touch", "began"]),
            if reason.starts_with("no matching") {
                10
            } else {
                2
            },
        );
        assert!(output.contains(reason), "{output}");
        server.join().unwrap();
        assert!(!root.path().join("began").exists());
    }
}

#[test]
fn revoked_or_stalled_proof_aborts_without_replaying_the_command() {
    for (script, expected, stall) in [
        ("echo once >> revoked; exit 0", 12, false),
        (
            "echo $$ > driver.pid; echo once >> revoked; exec sleep 30",
            12,
            true,
        ),
        (
            r#"echo '<testsuite><testcase name="private-response"/></testsuite>' > output.xml; echo once >> revoked; exit 17"#,
            17,
            false,
        ),
    ] {
        let root = tempdir().unwrap();
        fake_adb(root.path());
        let marker = root.path().join("revoked");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            listing(&listener);
            let actions = session_with_report(
                &listener,
                false,
                false,
                None,
                expected == 17,
                true,
                Some(if stall {
                    Fault::StallProof(&marker)
                } else {
                    Fault::Revoke(&marker)
                }),
            );
            let base = format!("/api/v1/runs/{ID}");
            let read = |suffix: &str| -> Value {
                serde_json::from_slice(&http(&listener, &format!("{base}/{suffix}"), "200 OK", OK))
                    .unwrap()
            };
            let result = read("flows/0");
            let finish = read("finish");
            assert_eq!(result["status"], "failed");
            assert_eq!(result["failureKind"], "environment");
            assert!(result.get("videoPending").is_none());
            assert_eq!(
                actions.iter().any(|s| s == agent::VIDEO_START),
                expected == 17
            );
            assert!(
                !actions
                    .iter()
                    .any(|s| matches!(s.as_str(), agent::VIDEO_STOP | agent::VIDEO_READ))
            );
            assert_eq!(finish["status"], "aborted");
            assert_eq!(finish["exitCode"], expected);
            assert_eq!(finish["errorMessage"], result["failureMessage"]);
            let message = result["failureMessage"].as_str().unwrap();
            assert!(!message.contains("private-response"));
            assert!(!message.contains("command did not start"));
            assert_eq!(message.contains("release was not confirmed"), stall);
            if stall {
                assert!(message.starts_with("Device ownership check timed out."));
                assert_eq!(actions.last().unwrap(), local::CHECK);
            } else {
                assert_eq!(actions.last().unwrap(), "disconnect_device");
                assert_eq!(actions[actions.len() - 2], local::CHECK);
            }
            assert!(
                actions
                    .iter()
                    .filter(|action| *action == local::CHECK)
                    .count()
                    >= 3
            );
        });
        let output = invoke(
            cli(root.path())
                .env("ANDROID_HOME", root.path())
                .args(["run", "--hub", &origin, "--device", "Phone"])
                .args(stall.then_some("--timings"))
                .args(if expected == 17 {
                    &["--share-video", "--junit", "output.xml"][..]
                } else {
                    &[]
                })
                .args(["--", "/bin/sh", "-ec", script]),
            expected,
        );
        server.join().unwrap();
        let mut samples = output
            .lines()
            .filter_map(|line| line.strip_prefix("tether-fleet: Ownership "));
        if stall {
            let sample: Value =
                serde_json::from_str(samples.next().expect("proof timings")).unwrap();
            assert_eq!(sample.as_object().unwrap().len(), 5);
            assert!(sample["checks"].as_u64().unwrap() >= 2);
            assert!(sample["maxReplyUs"].as_u64().unwrap() < 5_000_000);
            assert!(sample["lastSentUs"].is_u64());
            assert_eq!(sample["lastReplyUs"], Value::Null);
            assert!(sample["lastElapsedUs"].as_u64().unwrap() >= 5_000_000);
            assert!(
                output.contains("Device ownership check timed out."),
                "{output}"
            );
            assert!(output.contains("Release was not confirmed."), "{output}");
            let pid = fs::read_to_string(root.path().join("driver.pid")).unwrap();
            let pid = rustix::process::Pid::from_raw(pid.trim().parse().unwrap()).unwrap();
            assert_eq!(
                rustix::process::test_kill_process(pid),
                Err(rustix::io::Errno::SRCH)
            );
        }
        assert!(samples.next().is_none());
        assert_eq!(
            fs::read_to_string(root.path().join("revoked")).unwrap(),
            "once\n"
        );
    }
}

#[test]
fn staged_command_video_is_not_shared_without_a_confirmed_release() {
    for (fault, child, expected, acknowledged) in [
        (Fault::LoseReleaseReply, 0, 2, true),
        (Fault::WrongReleaseReply, 17, 17, true),
        (Fault::LoseReleaseReply, 0, 2, false),
        (Fault::WrongReleaseReply, 17, 17, false),
    ] {
        let root = tempdir().unwrap();
        fake_adb(root.path());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            listing(&listener);
            let actions =
                session_with_report(&listener, false, false, None, false, true, Some(fault));
            assert!(
                actions.ends_with(&[
                    agent::VIDEO_STOP.to_owned(),
                    agent::VIDEO_READ.to_owned(),
                    "disconnect_device".to_owned()
                ]),
                "{actions:?}"
            );
            let base = format!("/api/v1/runs/{ID}");
            let read = |suffix: &str, reply: &str| -> Value {
                serde_json::from_slice(&http(
                    &listener,
                    &format!("{base}/{suffix}"),
                    "200 OK",
                    reply,
                ))
                .unwrap()
            };
            let reply = if acknowledged {
                OK
            } else {
                r#"{"error":"private-response"}"#
            };
            let result = read("flows/0", reply);
            assert_eq!(result["failureKind"], "environment");
            assert!(result.get("videoPending").is_none());
            assert!(result.get("suiteRecording").is_none());
            // No video transaction may start after the missing release acknowledgement.
            let finish = read("finish", OK);
            assert_eq!(finish["status"], "aborted");
            assert_eq!(finish["exitCode"], expected);
            let reason = result["failureMessage"].as_str().unwrap();
            assert!(reason.contains("release"));
            if acknowledged {
                assert_eq!(finish["errorMessage"], reason);
            } else {
                assert_eq!(finish["failureKind"], "environment");
                assert_eq!(
                    finish["errorMessage"],
                    format!("{reason} The Fleet report is incomplete.")
                );
            }
        });
        invoke(
            cli(root.path()).env("ANDROID_HOME", root.path()).args([
                "run",
                "--hub",
                &origin,
                "--device",
                "Phone",
                "--share-video",
                "--",
                "/bin/sh",
                "-ec",
                &format!("echo once >> ran; exit {child}"),
            ]),
            expected,
        );
        server.join().unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("ran")).unwrap(),
            "once\n"
        );
    }
}

#[test]
fn ownership_loss_during_video_setup_prevents_native_dispatch() {
    let root = tempdir().unwrap();
    fake_adb(root.path());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        listing(&listener);
        let actions = session_with_report(
            &listener,
            false,
            false,
            None,
            false,
            true,
            Some(Fault::RevokeDuringVideo),
        );
        let base = format!("/api/v1/runs/{ID}");
        let read = |suffix: &str| -> Value {
            serde_json::from_slice(&http(&listener, &format!("{base}/{suffix}"), "200 OK", OK))
                .unwrap()
        };
        let result = read("flows/0");
        let finish = read("finish");
        assert_eq!(result["failureKind"], "environment");
        assert!(result.get("videoPending").is_none());
        assert_eq!(finish["status"], "aborted");
        assert_eq!(finish["exitCode"], 2);
        assert_eq!(finish["errorMessage"], result["failureMessage"]);
        assert!(
            finish["errorMessage"]
                .as_str()
                .unwrap()
                .ends_with("The command did not start.")
        );
        assert_eq!(
            actions,
            [
                local::CHECK,
                "check_flow",
                local::CHECK,
                agent::VIDEO_START,
                local::CHECK,
                "disconnect_device",
            ]
        );
    });
    let output = invoke(
        cli(root.path()).env("ANDROID_HOME", root.path()).args([
            "run",
            "--hub",
            &origin,
            "--device",
            "Phone",
            "--share-video",
            "--",
            "/usr/bin/touch",
            "dispatched",
        ]),
        2,
    );
    server.join().unwrap();
    assert!(!output.contains("private-response"));
    assert!(!root.path().join("dispatched").exists());
}
