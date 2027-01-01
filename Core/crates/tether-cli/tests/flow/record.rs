use std::net::TcpListener;

use tokio_tungstenite::tungstenite::{Message, accept};

use super::*;

const HUB_TOKEN: &str = "hub-test-token";
const RUN_ID: &str = "00000000-0000-0000-0000-00000000a001";
const WATCH_ID: &str = "00000000-0000-4000-8000-00000000a002";

pub(super) fn watch(stream: TcpStream) -> Vec<(String, Value)> {
    let mut socket = accept(stream).unwrap();
    socket
        .send(Message::text(
            json!({"id":WATCH_ID,"origin":"https://hub.example.com"}).to_string(),
        ))
        .unwrap();
    let mut messages = Vec::new();
    loop {
        match socket.read().unwrap() {
            Message::Close(_) => return messages,
            Message::Text(text) => {
                messages.push(("action".into(), serde_json::from_str(&text).unwrap()))
            }
            Message::Binary(bytes) => {
                assert_eq!(bytes.as_ref(), &TINY_PNG);
                messages.push(("frame".into(), Value::Null));
            }
            Message::Ping(_) => (),
            _ => panic!("unexpected watch data"),
        }
    }
}

fn record(
    world: &World,
    args: &[&str],
    env: &[(&str, &str)],
    response: impl Fn(&str) -> Option<(u16, Value)> + Send + 'static,
) -> (Ran, Vec<(String, Value)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let origin = format!("http://{address}");
    let watching = args.contains(&"--share-live");
    let hub = std::thread::spawn(move || {
        let mut posts = Vec::new();
        let mut sockets = Vec::new();
        for connection in listener.incoming() {
            let mut stream = connection.unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut method = [0];
            if watching && stream.peek(&mut method).unwrap() == 1 && method[0] == b'G' {
                sockets.push(std::thread::spawn(move || watch(stream)));
                continue;
            }
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 {
                break;
            }
            let path = line
                .strip_prefix("POST ")
                .or_else(|| line.strip_prefix("GET "))
                .unwrap()
                .strip_suffix(" HTTP/1.1\r\n")
                .unwrap();
            let mut headers = std::collections::HashMap::new();
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                if header == "\r\n" {
                    break;
                }
                let (key, value) = header.trim().split_once(": ").unwrap();
                headers.insert(key.to_ascii_lowercase(), value.to_owned());
            }
            assert_eq!(headers["authorization"], format!("Bearer {HUB_TOKEN}"));
            assert!(!headers.contains_key("mcp-session-id"));
            let length: usize = headers
                .get("content-length")
                .map_or(0, |value| value.parse().unwrap());
            assert!(length <= 1_048_576);
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let payload = if line.starts_with("GET ") {
                assert!(path.starts_with("/api/v1/builds/"));
                assert!(body.is_empty());
                Value::Null
            } else if path.ends_with("/screenshot") {
                assert_eq!(headers["content-type"], "image/png");
                assert_eq!(body, TINY_PNG);
                Value::Null
            } else {
                assert_eq!(headers["content-type"], "application/json");
                serde_json::from_slice(&body).unwrap()
            };
            posts.push((path.to_owned(), payload));
            let (status, reply) = response(path).unwrap_or_else(|| {
                if path == "/api/v1/runs" {
                    (201, json!({"id":RUN_ID}))
                } else {
                    (200, json!({"ok":true}))
                }
            });
            let reply = reply.to_string();
            write!(stream, "HTTP/1.1 {status} Reply\r\nContent-Length: {}\r\nLocation: http://{address}/redirect\r\nMcp-Session-Id: ignored\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
        }
        for socket in sockets {
            posts.extend(socket.join().unwrap());
        }
        posts
    });
    let mut command = vec![
        "flow",
        "run",
        "--verbose",
        "--json",
        "--record-hub",
        &origin,
    ];
    command.extend_from_slice(args);
    let mut variables = vec![("TETHER_HUB_API_TOKEN", HUB_TOKEN)];
    variables.extend_from_slice(env);
    let ran = run(&world.socket, &command, &variables);
    let _ = TcpStream::connect(address);
    let posts = hub.join().unwrap();
    assert!(!ran.stdout.contains(HUB_TOKEN));
    assert!(!ran.stderr.contains(HUB_TOKEN));
    assert!(!serde_json::to_string(&posts).unwrap().contains(HUB_TOKEN));
    (ran, posts)
}

fn switch_fixture(world: &World, after: UiElement) -> Arc<tether_core::testing::FakeSession> {
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    let screen =
        |item| UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(vec![item]);
    let off = toggle("0");
    phone.set_ui_tree(screen(off.clone()));
    phone.set_tree_after_tap(screen(after));
    phone.set_hit_test(move |_| Ok(Some(off.clone())));
    phone
}

fn toggle(value: &str) -> UiElement {
    UiElement::new("Switch", Rect::new(20., 100., 60., 40.))
        .identifier("private_toggle")
        .value(value)
}

#[test]
fn switch_outcomes_match_the_local_result_without_sharing_a_private_run_or_selector() {
    for private in [false, true] {
        let world = allow();
        let phone = switch_fixture(&world, toggle("1"));
        std::fs::write(
            world.folder().join("switch.yml"),
            "steps:
  - turnOff: {id: private_toggle}
  - turn_on: {id: private_toggle}
  - visible: {id: private_toggle, checked: true}
  - turn_off: {id: missing_toggle, within: 0.2}",
        )
        .unwrap();
        let mut args = vec!["switch.yml"];
        if private {
            std::fs::write(
                world.folder().join("skipped.yml"),
                "tags: [skip]\nsteps: [{type: {secret: EXAMPLE_INPUT}}]",
            )
            .unwrap();
            args.extend(["skipped.yml", "--exclude-tags", "skip"]);
        }
        let (ran, posts) = record(&world, &args, &[], |_| None);
        assert_eq!(ran.code, 1, "{} {}", ran.stderr, ran.stdout);
        assert_eq!(phone.touches().len(), 2, "one press");
        let local = &ran.json()["flows"][0]["steps"];
        let mut sent = posts.iter().filter(|(path, _)| path.ends_with("/flows/0"));
        let report = &sent.next().unwrap().1;
        assert!(sent.next().is_none());
        assert_eq!(report["failureKind"], "product");
        assert_eq!(report["steps"].as_array().unwrap().len(), 4);
        for (index, expected) in [
            Some("already_satisfied"),
            Some("changed"),
            None,
            Some("refused"),
        ]
        .into_iter()
        .enumerate()
        {
            let step = &report["steps"][index];
            assert_eq!(local[index]["state_change"].as_str(), expected);
            assert_eq!(step["name"], local[index]["name"]);
            assert_eq!(step["status"], local[index]["status"]);
            if private && expected.is_some() {
                for field in ["reach", "effect", "message"] {
                    assert!(step.get(field).is_none(), "{field}");
                }
            }
            assert_eq!(
                step.get("stateChange"),
                expected.filter(|_| !private).map(Value::from).as_ref()
            );
        }
        assert!(!json!(posts).to_string().contains("_toggle"));
    }
}

#[test]
fn switch_outcomes_distinguish_a_wrong_value_from_lost_verification_without_repeating_input() {
    for (after, expected, kind, code) in [
        (toggle("0"), "failed", "product", 1),
        (
            UiElement::new("Button", Rect::new(20., 100., 60., 40.)).identifier("private_toggle"),
            "uncertain",
            "environment",
            2,
        ),
    ] {
        let world = allow();
        let phone = switch_fixture(&world, after);
        // After the guarded tap, keep the deadline between 200 ms polls.
        // A socket read that finishes late would make the wrong state uncertain.
        std::fs::write(
            world.folder().join("switch.yml"),
            "steps: [{turn_on: {id: private_toggle, within: 1.5}}, back]",
        )
        .unwrap();
        let retries = if expected == "uncertain" { "1" } else { "0" };
        let (ran, posts) = record(&world, &["switch.yml", "--retries", retries], &[], |_| None);
        assert_eq!(ran.code, code, "{} {}", ran.stderr, ran.stdout);
        assert_eq!(phone.touches().len(), 2);
        let mut sent = posts.iter().filter(|(path, _)| path.ends_with("/flows/0"));
        let report = &sent.next().unwrap().1;
        assert!(sent.next().is_none());
        assert_eq!(report["failureKind"], kind);
        assert!(report.get("attempts").is_none());
        assert_eq!(report["steps"].as_array().unwrap().len(), 1);
        assert_eq!(report["steps"][0]["reach"], "verified");
        assert_eq!(ran.json()["flows"][0]["steps"][0]["state_change"], expected);
        assert_eq!(report["steps"][0]["stateChange"], expected);
    }
}

#[test]
fn a_verified_touch_shares_the_actual_point_but_not_the_target_or_blocker() {
    let world = allow();
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    let button =
        UiElement::new("Button", Rect::new(20.0, 100.0, 150.0, 30.0)).label("Private target");
    phone.set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0))
            .children(vec![button.clone()]),
    );
    phone.set_hit_test(move |at| {
        Ok(Some(if at == button.center() {
            button.clone().label("Private overlay")
        } else {
            button.clone()
        }))
    });
    std::fs::write(
        world.folder().join("hit.yml"),
        "steps: [{tap: Private target}]",
    )
    .unwrap();
    let (ran, posts) = record(&world, &["hit.yml", "--share-live"], &[], |_| None);
    assert_eq!(ran.code, 0, "{} {}", ran.stderr, ran.stdout);
    assert_eq!(phone.touches().len(), 2);
    let point = phone.touches()[0].1;
    assert_eq!((point.x, point.y), (50.0, 115.0));
    let (_, passed) = posts
        .iter()
        .find(|(kind, event)| kind == "action" && event["status"] == "passed")
        .unwrap();
    assert_eq!(passed["point"], json!([point.x / 402.0, point.y / 874.0]));
    let (_, report) = posts
        .iter()
        .find(|(route, _)| route.ends_with("/flows/0"))
        .unwrap();
    assert_eq!(report["steps"][0]["reach"], "verified");
    assert!(report["steps"][0].get("reachNote").is_none());
    assert!(!json!(posts).to_string().contains("Private"));
}

#[test]
fn scroll_shares_only_delivered_strokes_and_never_the_search_text() {
    let world = allow();
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    let page = |top| {
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("Button", Rect::new(20.0, top, 150.0, 30.0)).label("Private row"),
        ])
    };
    phone.set_ui_tree(page(780.0));
    phone.set_tree_after_tap(page(430.0));
    phone.set_hit_test(move |at| {
        assert_eq!(at.x, 95.0);
        Ok(Some(match at.y {
            795.0 => UiElement::new("Button", Rect::new(20.0, 780.0, 150.0, 30.0))
                .label("Private overlay"),
            445.0 => {
                UiElement::new("Button", Rect::new(20.0, 430.0, 150.0, 30.0)).label("Private row")
            }
            _ => panic!("unexpected touch check at {at:?}"),
        }))
    });
    std::fs::write(
        world.folder().join("scroll.yml"),
        "steps: [{scroll: {until: Private row}}, {scroll: {until: Private row}}, scroll]",
    )
    .unwrap();
    let (ran, posts) = record(&world, &["scroll.yml", "--share-live"], &[], |_| None);
    assert_eq!(ran.code, 0, "{} {}", ran.stderr, ran.stdout);
    let ends = phone
        .touches()
        .into_iter()
        .filter(|(phase, _)| *phase == tether_core::model::TouchPhase::Ended)
        .map(|(_, point)| point.y)
        .collect::<Vec<_>>();
    assert_eq!(ends, [437.0 - 437.0 * 0.4, 218.5]);
    let events = posts
        .iter()
        .filter(|(kind, event)| kind == "action" && event["status"] == "passed")
        .map(|(_, event)| event)
        .collect::<Vec<_>>();
    assert_eq!(events.len(), 3);
    assert_eq!(events[0]["point"], json!([0.5, 0.7]));
    assert_eq!(events[0]["end"], json!([0.5, 0.3]));
    assert!(events[1].get("point").is_none() && events[1].get("end").is_none());
    assert_eq!(events[2]["point"], json!([0.5, 0.75]));
    assert_eq!(events[2]["end"], json!([0.5, 0.25]));
    assert!(!json!(posts).to_string().contains("Private"));
}

#[test]
fn opt_in_watch_shares_changed_frames_and_only_redacted_actions() {
    let world = allow();
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    phone.set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("Button", Rect::new(20.0, 100.0, 150.0, 30.0)).label("Unshared label"),
        ]),
    );
    std::fs::write(world.folder().join("live.yml"), "steps:\n  - tap: Unshared label\n  - type: 'sensitive'\n  - swipe: {from: [0.5, 0.8], to: [0.5, 0.2]}\n  - open_url: 'https://example.com/hidden'\n").unwrap();
    let (ran, posts) = record(&world, &["live.yml", "--share-live"], &[], |_| None);
    assert_eq!(ran.code, 0, "{} {}", ran.stderr, ran.stdout);
    if ["CI", "TF_BUILD", "JENKINS_URL"]
        .iter()
        .all(|key| std::env::var_os(key).is_none())
    {
        assert!(
            ran.stderr.contains(&format!(
                "watch this run: https://hub.example.com/watch#{WATCH_ID}"
            )),
            "{}",
            ran.stderr
        );
    }
    assert_eq!(posts.iter().filter(|post| post.0 == "frame").count(), 1);
    let events: Vec<_> = posts
        .iter()
        .filter(|post| post.0 == "action" && post.1["status"] == "passed")
        .map(|post| &post.1)
        .collect();
    assert_eq!(events.len(), 4);
    assert_eq!(events[0]["point"], json!([95.0 / 402.0, 115.0 / 874.0]));
    assert_eq!(events[1]["characters"], 9);
    assert_eq!(events[2]["point"], json!([0.5, 0.8]));
    assert_eq!(events[2]["end"], json!([0.5, 0.2]));
    assert_eq!(events[3]["action"], "open_url");
    let payload = serde_json::to_string(&posts).unwrap();
    for private in ["Unshared label", "sensitive", "hidden", WATCH_ID] {
        assert!(!payload.contains(private));
    }
    for key in ["TF_BUILD", "JENKINS_URL", "CI"] {
        let (ran, _) = record(&world, &["live.yml", "--share-live"], &[(key, "1")], |_| {
            None
        });
        assert!(ran.stderr.contains(RUN_ID));
        assert!(!ran.stderr.contains("http"));
    }
}

#[test]
fn verifies_app_before_loading_secrets_or_clearing_and_fails_closed_on_bad_metadata() {
    let world = allow();
    std::fs::write(
        world.folder().join("wrong.yml"),
        "app_id: other.app\nsteps: [clear_state, {type: {secret: NOT_GRANTED}}]",
    )
    .unwrap();
    std::fs::write(
        world.folder().join("fresh.yml"),
        "app_id: com.example.Notes\nsteps: [clear_state, launch]",
    )
    .unwrap();
    let args = [
        "wrong.yml",
        "fresh.yml",
        "--build-id",
        "7",
        "--device",
        "FAKE-IPHONE",
    ];
    for (status, body) in [
        (404, json!({})),
        (200, json!({"id":7})),
        (200, json!({"id":7,"bundle_id":"../com.example.Notes"})),
        (200, json!({"id":7,"bundle_id":null})),
        (200, json!({"id":8,"bundle_id":"com.example.Notes"})),
    ] {
        let (ran, calls) = record(&world, &args, &[], move |_| Some((status, body.clone())));
        assert_eq!(ran.code, 2);
        assert_eq!(calls, [("/api/v1/builds/7".to_owned(), Value::Null)]);
        assert!(world.events().is_empty());
    }
    let (ran, calls) = record(&world, &args, &[], |path| {
        (path == "/api/v1/builds/7").then(|| (200, json!({"id":7,"bundle_id":"com.example.Notes"})))
    });
    assert_eq!(ran.code, 0, "{} {}", ran.stderr, ran.stdout);
    assert_eq!(calls[0].0, "/api/v1/builds/7");
    assert_eq!(ran.json()["flows"][0]["status"], "skipped");
    assert_eq!(ran.json()["flows"][1]["status"], "passed");
    assert_eq!(
        world.events(),
        [
            FakeEvent::ClearAppData("com.example.Notes".into()),
            FakeEvent::Launch("com.example.Notes".into())
        ]
    );
}

#[test]
fn no_matching_app_skips_declared_and_explicit_targets_without_sending_private_values() {
    let world = allow();
    for (file, source) in [
        (
            "declared.yml",
            "appId: com.example.notes\nsteps: [clearState, launchApp]",
        ),
        (
            "explicit.yml",
            "steps: [back, {clear_state: com.example.Private}, {type: {secret: NOT_GRANTED}}]",
        ),
        (
            "multiple.yml",
            "steps: [{clear_state: com.example.Notes}, {clear_state: com.example.Other}]",
        ),
    ] {
        std::fs::write(world.folder().join(file), source).unwrap();
    }
    let (ran, calls) = record(
        &world,
        &[
            "declared.yml",
            "explicit.yml",
            "multiple.yml",
            "--build-id",
            "7",
        ],
        &[],
        |path| {
            (path == "/api/v1/builds/7")
                .then(|| (200, json!({"id":7,"bundle_id":"com.example.Notes"})))
        },
    );
    assert_eq!(ran.code, 2);
    let report = ran.json();
    let flows = report["flows"].as_array().unwrap();
    assert_eq!(flows.len(), 3);
    assert!(
        flows
            .iter()
            .all(|flow| flow["status"] == "skipped" && flow["steps"] == json!([]))
    );
    assert!(world.events().is_empty());
    assert_eq!(calls[0].0, "/api/v1/builds/7");
    assert_eq!(calls[1].0, "/api/v1/runs");
    let sent = serde_json::to_string(&calls).unwrap();
    for hidden in ["com.example", "NOT_GRANTED", ".yml"] {
        assert!(!sent.contains(hidden));
    }
}

#[test]
fn streams_in_order_with_separate_mcp_auth_and_public_metadata() {
    let world = allow();
    std::fs::write(world.folder().join("report.md"), "Existing job summary\n").unwrap();
    let bridge = world.bridge();
    std::fs::create_dir(world.folder().join("local-only")).unwrap();
    std::fs::write(
        world.folder().join("local-only/test.yml"),
        "steps: [{type: 'private input'}]",
    )
    .unwrap();
    std::fs::write(
        world.folder().join("slow.yml"),
        "name: Slow\ntags: [slow]\nsteps: [back]",
    )
    .unwrap();
    let backend = world.backend.clone();
    let (ran, posts) = record(
        &world,
        &[
            "local-only/test.yml",
            "slow.yml",
            "--exclude-tags",
            "slow",
            "--build-id",
            "12",
            "--ci-provider",
            "test",
            "--ci-branch",
            "release/1",
            "--ci-commit",
            "abcd1234",
            "--ci-job-url",
            "https://ci.example.com/jobs/12",
            "--summary",
            "report.md",
            "--dashboard-origin",
            "https://DASHBOARD.example.com:443/",
            "--url",
            &format!("http://{bridge}"),
            "--junit",
            "local.xml",
        ],
        &[("TETHER_AUTH_TOKEN", TOKEN)],
        move |path| {
            if path.ends_with("/start") {
                assert!(
                    backend
                        .fake_session("FAKE-IPHONE")
                        .unwrap()
                        .events()
                        .is_empty()
                );
            }
            None
        },
    );
    assert_eq!(ran.code, 0, "{} {}", ran.stdout, ran.stderr);
    assert_eq!(ran.json()["flows"][0]["file"], "local-only/test.yml");
    assert_eq!(ran.json()["run_id"], RUN_ID);
    assert_eq!(
        ran.json()["run_url"],
        format!("https://dashboard.example.com/?run={RUN_ID}#runs")
    );
    assert!(ran.json().get("first_failure_url").is_none());
    let summary = std::fs::read_to_string(world.folder().join("report.md")).unwrap();
    assert!(summary.starts_with("Existing job summary\n\n## Fleet flow run · Passed"));
    assert!(summary.contains(&format!(
        "[Open run](https://dashboard.example.com/?run={RUN_ID}#runs)"
    )));
    assert!(summary.contains("| 1 | Passed | 1 |"));
    assert!(summary.contains("| 2 | Skipped | 0 |"));
    for private in [
        "127.0.0.1",
        "local-only",
        "private input",
        "Slow",
        "release/1",
        HUB_TOKEN,
        TOKEN,
    ] {
        assert!(!summary.contains(private));
    }
    assert!(ran.stderr.contains(&format!("fleet run {RUN_ID}")));
    assert!(!ran.stderr.contains("?run="));
    assert!(
        std::fs::read_to_string(world.folder().join("local.xml"))
            .unwrap()
            .contains("local-only/test.yml")
    );
    assert_eq!(posts.len(), 5);
    assert_eq!(posts[0].0, "/api/v1/runs");
    assert_eq!(
        posts[0].1["flows"],
        json!([
            {"name":"test.yml","file":"test.yml"},
            {"name":"Slow","file":"slow.yml","result":posts[3].1},
        ])
    );
    assert_eq!(posts[0].1["buildId"], 12);
    assert_eq!(
        posts[0].1["ci"],
        json!({"provider":"test","branch":"release/1","commit":"abcd1234","jobUrl":"https://ci.example.com/jobs/12"})
    );
    for (offset, suffix) in ["flows/0/start", "flows/0", "flows/1", "finish"]
        .iter()
        .enumerate()
    {
        assert_eq!(
            posts[offset + 1].0,
            format!("/api/v1/runs/{RUN_ID}/{suffix}")
        );
    }
    assert!(posts[1].1["sessionId"].is_string());
    assert_eq!(posts[1].1["deviceId"], "FAKE-IPHONE");
    assert_eq!(posts[2].1["steps"][0]["index"], 0);
    assert_eq!(posts[2].1["steps"][0]["name"], "type");
    assert_eq!(posts[2].1["steps"][0]["status"], "passed");
    assert!(posts[2].1["steps"][0]["durationMs"].is_u64());
    assert_eq!(
        posts[3].1,
        json!({"status":"skipped","skipReason":"tag-filter","steps":[],"durationMs":0})
    );
    assert_eq!(posts[4].1, json!({"status":"passed","exitCode":0}));
    let payload = serde_json::to_string(&posts).unwrap();
    for private in ["local-only", "private input", "local.xml", TOKEN] {
        assert!(!payload.contains(private));
    }
}

#[test]
fn shared_effects_distinguish_an_unsent_touch_from_a_missing_change() {
    let world = allow();
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    phone.set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("Button", Rect::new(20.0, 100.0, 150.0, 30.0)).label("Open"),
        ]),
    );
    for (name, expected) in [("before", "Open"), ("after", "Private screen title 12")] {
        std::fs::write(
            world.folder().join(format!("{name}.yml")),
            format!("steps:\n  - tap: Open\n    expect: {{appear: [{{text: {expected}, selected: false}}], gone: [{{id: hidden}}]}}"),
        )
        .unwrap();
    }
    let (ran, posts) = record(
        &world,
        &[
            "before.yml",
            "after.yml",
            "--within",
            "0.001",
            "--junit",
            "effects.xml",
        ],
        &[],
        |_| None,
    );
    assert_eq!(ran.code, 1, "{} {}", ran.stdout, ran.stderr);
    let junit = std::fs::read_to_string(world.folder().join("effects.xml")).unwrap();
    assert!(junit.contains(
        "step 1 (tap): the expected change was already true before the touch (appear #1, gone #1)"
    ), "{junit}");
    assert!(junit.contains("step 1 (tap): unmet expectations: appear #1"));
    assert!(!junit.contains("Private screen title"));
    let before = &posts[2].1["steps"][0];
    let after = &posts[4].1["steps"][0];
    assert!(before.get("reach").is_none());
    assert_eq!(before["effect"], "failed");
    assert_eq!(after["reach"], "unchecked");
    assert_eq!(after["effect"], "failed");
    assert_ne!(before["message"], after["message"]);
    assert_eq!(
        before["expectations"],
        json!([
            {"group":"appear","entry":1,"before":true,"numeric":false,"line":3},
            {"group":"gone","entry":1,"before":true,"numeric":false,"line":3}
        ])
    );
    assert_eq!(
        after["expectations"],
        json!([
            {"group":"appear","entry":1,"before":false,"numeric":true,"line":3}
        ])
    );
    assert!(
        !serde_json::to_string(&posts)
            .unwrap()
            .contains("Private screen title")
    );
    assert_eq!(phone.touches().len(), 2);
    let (ran, posts) = record(
        &world,
        &["after.yml", "--within", "0.001", "--share-selectors"],
        &[],
        |_| None,
    );
    assert_eq!(ran.code, 1, "{} {}", ran.stdout, ran.stderr);
    assert_eq!(
        posts[2].1["steps"][0]["expectations"][0]["expected"],
        json!({"text":"Private screen title 12"})
    );
    std::fs::write(
        world.folder().join("skipped.yml"),
        "tags: [skip]\nsteps: [{type: {secret: EXAMPLE_INPUT}}]",
    )
    .unwrap();
    let (ran, posts) = record(
        &world,
        &[
            "before.yml",
            "skipped.yml",
            "--exclude-tags",
            "skip",
            "--within",
            "0.001",
            "--junit",
            "private.xml",
        ],
        &[],
        |_| None,
    );
    assert_eq!(ran.code, 1);
    assert_eq!(posts[2].1["steps"][0]["effect"], "failed");
    assert!(posts[2].1["steps"][0].get("expectations").is_none());
    let junit = std::fs::read_to_string(world.folder().join("private.xml")).unwrap();
    assert!(junit.contains("already true before the touch"));
    assert!(!junit.contains("appear #") && !junit.contains("gone #"));
}

#[test]
fn screenshots_follow_results_only_when_requested_and_failure_is_nonfatal() {
    let world = allow();
    std::fs::write(world.folder().join("pass.yml"), "steps: [{button: home}]").unwrap();
    std::fs::write(
        world.folder().join("fail.yml"),
        "steps: [{visible: NotThere}]",
    )
    .unwrap();
    let (ran, posts) = record(
        &world,
        &[
            "pass.yml",
            "fail.yml",
            "--share-screenshots",
            "--within",
            "0.001",
            "--junit",
            "local.xml",
        ],
        &[],
        |path| {
            path.ends_with("/0/screenshot")
                .then(|| (507, json!({"error": HUB_TOKEN})))
        },
    );
    assert_eq!(ran.code, 1, "{} {}", ran.stdout, ran.stderr);
    assert!(ran.stderr.contains("screenshot not shared for flow 1"));
    for (index, offset) in [(0, 2), (1, 5)] {
        assert!(posts[offset].0.ends_with(&format!("/flows/{index}")));
        assert_eq!(
            posts[offset + 1].0,
            format!("/api/v1/runs/{RUN_ID}/flows/{index}/screenshot")
        );
    }
    assert_eq!(posts[7].1["failureKind"], "product");
    assert_eq!(
        world
            .events()
            .iter()
            .filter(|event| matches!(event, FakeEvent::Screenshot(_)))
            .count(),
        2
    );
    for output in [
        ran.stdout,
        ran.stderr,
        std::fs::read_to_string(world.folder().join("local.xml")).unwrap(),
        serde_json::to_string(&posts).unwrap(),
    ] {
        assert!(!output.contains("iVBORw0KGgo"));
    }
}

#[test]
fn unavailable_images_are_reported_without_sending_data() {
    let world = allow();
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    std::fs::write(world.folder().join("pass.yml"), "steps: [{button: home}]").unwrap();
    for note in ["not-image", "not-taken"] {
        phone.set_screen_image(b"private data".to_vec());
        if note == "not-taken" {
            phone.fail_screenshots(Some("private error"));
        }
        let (ran, posts) = record(&world, &["pass.yml", "--share-screenshots"], &[], |_| None);
        assert_eq!(ran.code, 0);
        assert_eq!(posts.len(), 4);
        assert_eq!(posts[2].1["screenshotMissed"], note);
        assert!(!serde_json::to_string(&posts).unwrap().contains("private"));
    }
}

#[test]
fn only_opted_in_reports_include_checked_selectors_on_the_failed_step() {
    let world = allow();
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    phone.set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("Button", Rect::new(20.0, 100.0, 150.0, 30.0))
                .label("Save")
                .identifier("submit"),
        ]),
    );
    std::fs::write(
        world.folder().join("test.yml"),
        "steps: [{visible: Save}, {tap: Savee}]",
    )
    .unwrap();
    std::fs::write(
        world.folder().join("skipped.yml"),
        "tags: [skip]\nsteps: [{type: {secret: EXAMPLE_INPUT}}]",
    )
    .unwrap();
    for (share, private) in [(false, false), (true, false), (true, true)] {
        let mut args = vec!["test.yml", "--within", "0.001"];
        if share {
            args.push("--share-selectors");
            args.push("--share-screenshots");
        }
        if private {
            args.extend(["skipped.yml", "--exclude-tags", "skip", "--share-live"]);
        }
        let (ran, posts) = record(&world, &args, &[], |_| None);
        assert_eq!(ran.code, 1, "{} {}", ran.stdout, ran.stderr);
        assert_eq!(
            posts.iter().any(|post| post.0.ends_with("/screenshot")),
            share && !private
        );
        let steps = &posts[2].1["steps"];
        assert!(steps[0].get("suggestions").is_none());
        assert!(steps[0].get("sourceSha256").is_none());
        if share && !private {
            assert_eq!(steps[1]["selectorPath"], "/steps/1/tap");
            assert_eq!(
                steps[1]["sourceSha256"],
                "7655163cbe9eafeb22308c136cbce8b8b276062da30540321db766c2efe9eb8e"
            );
            assert_eq!(
                steps[1]["suggestions"],
                json!([{
                    "yaml":r#"{"id":"submit"}"#,
                    "element":{"id":"submit","label":"Save","role":"Button"}
                }])
            );
        } else {
            assert!(steps[1].get("selectorPath").is_none());
            assert!(steps[1].get("sourceSha256").is_none());
            assert!(steps[1].get("suggestions").is_none());
        }
        assert_eq!(posts[2].1.to_string().contains("Save"), share && !private);
    }
    assert_eq!(
        world
            .events()
            .iter()
            .filter(|event| matches!(event, FakeEvent::Screenshot(_)))
            .count(),
        2
    );
    assert!(phone.touches().is_empty());
}

#[test]
fn summary_links_failed_steps_by_ordinal_without_publishing_their_contents() {
    let world = allow();
    std::fs::write(
        world.folder().join("skip.yml"),
        "tags: [skip]\nsteps: [back]",
    )
    .unwrap();
    std::fs::write(
        world.folder().join("private.yml"),
        "name: Private\nsteps: [{button: home}, {visible: Missing}]",
    )
    .unwrap();
    let (ran, posts) = record(
        &world,
        &[
            "skip.yml",
            "private.yml",
            "--exclude-tags",
            "skip",
            "--within",
            "0.001",
            "--summary",
            "report.md",
            "--dashboard-origin",
            "https://dashboard.example.com",
        ],
        &[],
        |_| None,
    );
    assert_eq!(ran.code, 1, "{} {}", ran.stdout, ran.stderr);
    assert!(
        posts.iter().any(
            |(path, body)| path.ends_with("/flows/1") && body["steps"][1]["status"] == "failed"
        )
    );
    let summary = std::fs::read_to_string(world.folder().join("report.md")).unwrap();
    assert_eq!(
        ran.json()["first_failure_url"],
        format!("https://dashboard.example.com/?run={RUN_ID}&case=2&step=2#runs")
    );
    assert!(summary.contains(&format!("| 2 | [Product failure](https://dashboard.example.com/?run={RUN_ID}&case=2&step=2#runs) | 2 |")), "{summary}");
    for private in ["case=1", "Private", ".yml", "Missing", "home", TOKEN] {
        assert!(!summary.contains(private));
    }
}

#[test]
fn retry_keeps_the_first_failure_and_marks_a_recovered_flow_flaky() {
    let world = allow();
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    let button = |top| UiElement::new("Button", Rect::new(20.0, top, 150.0, 30.0)).label("Open");
    let page = || UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0));
    phone.show_ui_trees_first(vec![page().children(vec![button(100.0), button(200.0)])]);
    phone.set_ui_tree(page().children(vec![button(100.0)]));
    std::fs::write(
        world.folder().join("retry.yml"),
        "steps: [{tap: Open}, {visible: Open}]",
    )
    .unwrap();
    let (ran, posts) = record(
        &world,
        &[
            "retry.yml",
            "--retries",
            "3",
            "--junit",
            "retry.xml",
            "--summary",
            "retry.md",
            "--dashboard-origin",
            "https://dashboard.example.com",
        ],
        &[],
        |_| None,
    );
    assert_eq!(ran.code, 1, "{} {}", ran.stdout, ran.stderr);
    let case = &ran.json()["flows"][0];
    assert_eq!(case["flaky"], true, "{case}");
    assert_eq!(
        ran.json()["first_failure_url"],
        format!("https://dashboard.example.com/?run={RUN_ID}&case=1&step=1#runs")
    );
    assert_eq!(case["status"], "failed");
    assert_eq!(case["steps"][0]["status"], "failed");
    assert_eq!(phone.touches().len(), 2);
    assert_eq!(posts.len(), 4);
    let attempts = &posts[2].1["attempts"];
    assert_eq!(attempts.as_array().unwrap().len(), 2);
    assert_eq!(attempts[0]["outcome"], "product");
    assert_eq!(attempts[1]["outcome"], "passed");
    assert_eq!(attempts[1]["steps"], 2);
    assert!(attempts[0].get("artifacts").is_none());
    assert_eq!(
        case["duration_ms"],
        attempts[0]["durationMs"].as_u64().unwrap() + attempts[1]["durationMs"].as_u64().unwrap()
    );
    let xml = std::fs::read_to_string(world.folder().join("retry.xml")).unwrap();
    assert!(xml.contains("<failure type=\"flaky\"") && xml.contains("Attempt 2: passed"));
    assert!(
        std::fs::read_to_string(world.folder().join("retry.md"))
            .unwrap()
            .contains(&format!("[Flaky (2 attempts)](https://dashboard.example.com/?run={RUN_ID}&case=1&step=1#runs)"))
    );
}

#[test]
fn retry_limits_are_checked_before_device_actions() {
    let world = allow();
    std::fs::write(
        world.folder().join("fresh.yml"),
        "app_id: com.example.Notes\nsteps: [clear_state, launch]",
    )
    .unwrap();
    for args in [
        vec!["run", "--retries", "4"],
        vec!["run", "--retries", "-1"],
        vec!["run", "--retries", "one"],
        vec!["run", "--retries", "1", "--retries", "2"],
        vec!["check", "--retries", "1"],
        vec!["run", "--retries", "1"],
    ] {
        let mut command = vec!["flow"];
        command.extend(args);
        command.extend(["fresh.yml", "--device", "FAKE-IPHONE"]);
        let ran = world.tether(&command);
        assert_eq!(ran.code, 2, "{command:?} {}", ran.stderr);
        assert!(world.events().is_empty());
    }
}

#[test]
fn private_input_redacts_the_entire_run_including_other_files() {
    let world = World::start(ApprovalDecision::Deny);
    std::fs::write(
        world.folder().join("secret.yml"),
        "name: Sensitive\nsteps: [{type: {secret: EXAMPLE_INPUT}}, {tap: NotThere}]",
    )
    .unwrap();
    std::fs::write(
        world.folder().join("other.yml"),
        "steps: [{open_url: 'https://example.com/private'}]",
    )
    .unwrap();
    let (ran, posts) = record(
        &world,
        &[
            "secret.yml",
            "other.yml",
            "--retries",
            "3",
            "--summary",
            "public.md",
            "--share-live",
            "--share-selectors",
            "--share-screenshots",
            "--secret",
            "EXAMPLE_INPUT",
            "--within",
            "0.001",
        ],
        &[("EXAMPLE_INPUT", "private-value")],
        |_| None,
    );
    assert_eq!(ran.code, 1, "{} {}", ran.stdout, ran.stderr);
    assert_eq!(
        posts[0].1["flows"],
        json!([{"name":"Flow 1"},{"name":"Flow 2"}])
    );
    assert_eq!(posts[2].1["failureKind"], "product");
    assert_eq!(posts[2].1["steps"][1]["status"], "failed");
    assert_eq!(posts[2].1["attempts"].as_array().unwrap().len(), 4);
    assert!(posts[4].1.get("attempts").is_none());
    let attempts = &ran.json()["flows"][0]["attempts"];
    let folders: std::collections::HashSet<_> = attempts
        .as_array()
        .unwrap()
        .iter()
        .map(|attempt| attempt["artifacts"].as_str().unwrap())
        .collect();
    assert_eq!(folders.len(), 4);
    for folder in folders {
        let directory = world.folder().join(folder);
        assert!(!directory.join("screen.png").exists());
        assert!(
            !std::fs::read_to_string(directory.join("failure.json"))
                .unwrap()
                .contains("private-value")
        );
    }
    assert_eq!(posts[4].1["failureKind"], "environment");
    assert_eq!(
        posts[5].1,
        json!({"status":"failed","failureKind":"product","exitCode":1})
    );
    let payload = serde_json::to_string(&posts).unwrap();
    let summary = std::fs::read_to_string(world.folder().join("public.md")).unwrap();
    assert!(summary.contains(RUN_ID));
    assert!(summary.contains("| 1 | Product failure (4 attempts) | 2 |"));
    assert!(summary.contains("| 2 | Environment problem |"));
    assert!(!summary.contains("http") && !ran.stderr.contains("?run="));
    assert!(ran.json().get("run_url").is_none());
    assert!(ran.json().get("first_failure_url").is_none());
    for private in [
        ".yml",
        "Sensitive",
        "EXAMPLE_INPUT",
        "private-value",
        "NotThere",
        "example.com",
        "FAKE-IPHONE",
        "suggestions",
        "screenshot",
        "withheld",
        "artifacts",
    ] {
        assert!(!summary.contains(private));
        assert!(!payload.contains(private), "{payload}");
    }
}

#[test]
fn summary_never_interpolates_flow_text_and_write_errors_respect_exit_priority() {
    let world = allow();
    std::fs::write(
        world.folder().join("input.yml"),
        "name: '[click](https://secret.invalid)'\nsteps: [{button: home}]",
    )
    .unwrap();
    let command = |file, output| {
        run(
            &world.socket,
            &[
                "flow",
                "run",
                file,
                "--within",
                "0.001",
                "--summary",
                output,
                "--json",
            ],
            &[],
        )
    };
    let passed = command("input.yml", "summary.md");
    assert_eq!(passed.code, 0, "{} {}", passed.stderr, passed.stdout);
    assert!(passed.json().get("run_id").is_none());
    assert_eq!(command("missing.yml", "summary.md").code, 2);
    let summary = std::fs::read_to_string(world.folder().join("summary.md")).unwrap();
    assert_eq!(summary.matches("## Fleet flow run").count(), 2);
    assert!(summary.contains("Environment problem"));
    assert!(!summary.contains("https") && !summary.contains(".yml"));
    let failed_write = command("input.yml", ".");
    assert_eq!(failed_write.code, 2);
    assert!(
        failed_write
            .stderr
            .contains("could not append flow summary")
    );
    std::fs::write(
        world.folder().join("error.yml"),
        "steps: [{visible: NotThere}]",
    )
    .unwrap();
    assert_eq!(command("error.yml", ".").code, 1);
}

#[test]
fn recording_errors_never_replace_the_local_product_outcome() {
    let world = allow();
    std::fs::write(world.folder().join("pass.yml"), "steps: [{button: home}]").unwrap();
    std::fs::write(
        world.folder().join("fail.yml"),
        "steps: [{visible: NotThere}]",
    )
    .unwrap();
    for (status, body) in [
        (307, json!({"reason":HUB_TOKEN})),
        (201, json!({"id":"../../unexpected"})),
        (200, json!({"id":RUN_ID})),
    ] {
        let (ran, posts) = record(
            &world,
            &[
                "pass.yml",
                "--summary",
                "failed.md",
                "--dashboard-origin",
                "https://public.example.com",
            ],
            &[],
            move |_| Some((status, body.clone())),
        );
        assert!(ran.json().get("run_id").is_none());
        assert!(ran.json().get("run_url").is_none());
        assert!(ran.json().get("first_failure_url").is_none());
        assert!(
            !std::fs::read_to_string(world.folder().join("failed.md"))
                .unwrap()
                .contains("https")
        );
        assert_eq!(ran.code, 2);
        assert_eq!(ran.json()["exit_code"], 2);
        assert_eq!(ran.json()["flows"][0]["status"], "passed");
        assert!(ran.stderr.contains("hub reporting failed (create run)"));
        assert_eq!(posts.len(), 1);
    }
    let (ran, posts) = record(
        &world,
        &["fail.yml", "--within", "0.001", "--junit", "local.xml"],
        &[],
        |path| {
            path.ends_with("/flows/0")
                .then(|| (200, json!({"ok":false})))
        },
    );
    assert_eq!(ran.code, 1);
    assert_eq!(ran.json()["exit_code"], 1);
    assert!(ran.stderr.contains("hub reporting failed (report flow)"));
    assert!(
        std::fs::read_to_string(world.folder().join("local.xml"))
            .unwrap()
            .contains("<failure")
    );
    assert_eq!(posts.last().unwrap().1["failureKind"], "product");
    let (ran, _) = record(&world, &["pass.yml"], &[], |path| {
        path.ends_with("/finish")
            .then(|| (401, json!({"message":HUB_TOKEN})))
    });
    assert_eq!(ran.code, 2);
    assert!(ran.stderr.contains("finish run") && ran.stderr.contains("401"));
}

#[test]
fn filtered_and_unavailable_flows_have_results_without_false_starts() {
    let world = allow();
    std::fs::write(world.folder().join("file.yml"), "steps: [{button: home}]").unwrap();
    for (flag, status) in [("--include-tags", "skipped"), ("--device", "failed")] {
        let (ran, posts) = record(&world, &["file.yml", flag, "unavailable"], &[], |_| None);
        assert_eq!(ran.code, 2);
        assert_eq!(posts.len(), 3);
        assert!(posts[1].0.ends_with("/flows/0"));
        assert_eq!(posts[1].1["status"], status);
        assert_eq!(posts[1].1["steps"], json!([]));
        assert_eq!(
            posts[2].1,
            json!({"status":"aborted","exitCode":2,"failureKind":"environment"})
        );
        if status == "failed" {
            assert_eq!(posts[1].1["failureMessage"], "Device setup failed");
            assert!(ran.stdout.contains("no matching booted device"));
        }
    }
    let (ran, posts) = record(&world, &["file.yml", "missing.yml"], &[], |_| None);
    assert_eq!(ran.code, 2);
    assert!(posts.is_empty());
    assert!(world.events().is_empty());
}

#[test]
fn skipped_flows_are_reported_with_the_run_when_the_hub_takes_them() {
    let world = allow();
    std::fs::write(world.folder().join("file.yml"), "steps: [{button: home}]").unwrap();
    std::fs::write(
        world.folder().join("slow.yml"),
        "tags: [slow]\nsteps: [back]",
    )
    .unwrap();
    let stores = |path: &str| {
        (path == "/api/v1/runs").then(|| (201, json!({"id":RUN_ID,"resultsStored":true})))
    };
    let run = |files: &[&str]| {
        let args = [files, &["--exclude-tags", "slow"][..]].concat();
        let (ran, posts) = record(&world, &args, &[], stores);
        let skipped = &posts[0].1["flows"][0];
        assert_eq!(skipped["result"]["status"], "skipped");
        assert_eq!(skipped["result"]["skipReason"], "tag-filter");
        let paths: Vec<_> = (posts[1..].iter())
            .map(|(path, _)| {
                path.strip_prefix(&format!("/api/v1/runs/{RUN_ID}/"))
                    .unwrap()
                    .to_owned()
            })
            .collect();
        (ran.code, posts[0].1["flows"].clone(), paths)
    };
    // The flow that runs keeps its place in the list.
    let (code, flows, paths) = run(&["slow.yml", "file.yml"]);
    assert_eq!(code, 0);
    assert_eq!(flows[1], json!({"name":"file.yml","file":"file.yml"}));
    assert_eq!(paths, ["flows/1/start", "flows/1", "finish"]);
    let (code, _, paths) = run(&["slow.yml"]);
    assert_eq!(code, 2);
    assert_eq!(paths, ["finish"]);
}

#[test]
fn rejects_unsafe_origins_and_invalid_reporting_options_before_actions() {
    let world = allow();
    std::fs::write(world.folder().join("file.yml"), "steps: [{button: home}]").unwrap();
    for args in [
        vec!["--dashboard-origin", "https://public.example.com"],
        vec!["--summary", "a", "--summary", "b"],
        vec!["--summary", "report", "--junit", "./report"],
        vec![
            "--summary",
            "a",
            "--dashboard-origin",
            "https://public.example.com",
        ],
        vec!["--summary", "a", "--dashboard-origin", "http://localhost"],
        vec![
            "--summary",
            "a",
            "--dashboard-origin",
            "https://user:password@example.com",
        ],
        vec![
            "--summary",
            "a",
            "--dashboard-origin",
            "https://example.com/?query",
        ],
        vec![
            "--summary",
            "a",
            "--dashboard-origin",
            "https://example.com/#fragment",
        ],
        vec![
            "--summary",
            "a",
            "--dashboard-origin",
            "https://example.com/path",
        ],
        vec!["--share-selectors"],
        vec!["--share-screenshots"],
        vec!["--share-live"],
        vec!["--record-hub", "http://example.com"],
        vec!["--record-hub", "http://127.0.0.1@127.0.0.1:80"],
        vec!["--record-hub", "https://user:password@example.com"],
        vec!["--record-hub", "https://example.com/path"],
        vec!["--record-hub", "https://example.com/?password"],
        vec!["--record-hub", "https://example.com/#password"],
        vec!["--record-hub", "https://example.com", "--build-id", "0"],
        vec![
            "--record-hub",
            "https://example.com",
            "--ci-branch",
            "/private",
        ],
        vec!["--build-id", "1"],
        vec![
            "--record-hub",
            "https://example.com",
            "--ci-job-url",
            "https://ci.example.com/job?password",
        ],
        vec![
            "--record-hub",
            "https://example.com",
            "--ci-job-url",
            "https://user:password@ci.example.com",
        ],
        vec!["--secret", "TETHER_HUB_API_TOKEN"],
    ] {
        let mut command = vec!["flow", "run", "file.yml"];
        command.extend(args);
        let ran = run(
            &world.socket,
            &command,
            &[("TETHER_HUB_API_TOKEN", HUB_TOKEN)],
        );
        assert_eq!(ran.code, 2, "{}", ran.stderr);
        assert!(!ran.stderr.contains("password"));
        assert!(!ran.stderr.contains(HUB_TOKEN));
    }
    let args = [
        "flow",
        "run",
        "file.yml",
        "--record-hub",
        "https://example.com",
    ];
    let missing = run(&world.socket, &args, &[("TETHER_AUTH_TOKEN", TOKEN)]);
    assert_eq!(missing.code, 2);
    assert!(missing.stderr.contains("TETHER_HUB_API_TOKEN"));
    let mut check = args;
    check[1] = "check";
    let offline = world.tether(&check);
    assert_eq!(offline.code, 2);
    assert!(offline.stderr.contains("flow run only"));
    let mut many = args.to_vec();
    many.extend(std::iter::repeat_n("file.yml", 500));
    let oversized = world.tether(&many);
    assert_eq!(oversized.code, 2);
    assert!(oversized.stderr.contains("500 flows"));
    assert!(world.events().is_empty());
}

#[test]
fn distributes_selected_flows_once_and_preserves_per_device_order_and_holds() {
    let holds = Arc::new(tether_core::device_holds::fake::FakeDeviceHolds::default());
    let world = World::start_with(ApprovalDecision::AllowOnce, |host| {
        host.holds = Some(holds.clone())
    });
    let mut devices = tether_core::testing::sample_devices("fake");
    devices[1].state = tether_core::model::DeviceState::Booted;
    world.backend.set_devices(devices);
    for (name, bundle) in [
        ("one", "com.example.Notes"),
        ("two", "com.apple.Preferences"),
        ("three", "com.apple.mobilesafari"),
    ] {
        std::fs::write(
            world.folder().join(name),
            format!("steps: [{{launch: {bundle}}}]"),
        )
        .unwrap();
    }
    let duplicate = world.tether(&[
        "flow",
        "run",
        "one",
        "two",
        "--device",
        "Fake iPhone",
        "--device",
        "fake-iphone",
    ]);
    assert_eq!(duplicate.code, 2);
    assert!(duplicate.stderr.contains("different booted device"));
    assert!(world.events().is_empty());
    let files = [
        "one",
        "two",
        "three",
        "--device",
        "Fake iPhone",
        "--device",
        "FAKE-IPAD",
    ];
    let (ran, posts) = record(&world, &files, &[], |_| None);
    assert_eq!(ran.code, 0, "{} {}", ran.stdout, ran.stderr);
    let launches = |device| {
        world
            .backend
            .fake_session(device)
            .unwrap()
            .events()
            .into_iter()
            .filter_map(|event| match event {
                FakeEvent::Launch(bundle) => Some(bundle),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        launches("FAKE-IPHONE"),
        ["com.example.Notes", "com.apple.mobilesafari"]
    );
    assert_eq!(launches("FAKE-IPAD"), ["com.apple.Preferences"]);
    let start = |index| {
        &posts
            .iter()
            .find(|(path, _)| path.ends_with(&format!("/flows/{index}/start")))
            .unwrap()
            .1
    };
    assert_eq!(start(0)["sessionId"], start(2)["sessionId"]);
    assert_ne!(start(0)["sessionId"], start(1)["sessionId"]);
    holds.hold_for_person("FAKE-IPAD");
    let (ran, posts) = record(&world, &files, &[], |_| None);
    assert_eq!(ran.code, 2);
    assert_eq!(ran.json()["flows"][1]["problem"]["kind"], "environment");
    assert_eq!(ran.json()["flows"][2]["status"], "passed");
    assert_eq!(launches("FAKE-IPAD"), ["com.apple.Preferences"]);
    assert_eq!(posts.last().unwrap().1["status"], "aborted");
}

#[test]
fn comparison_reports_the_reached_prefix_with_failure_evidence_to_fleet() {
    let world = two_booted();
    for id in ["FAKE-IPHONE", "FAKE-IPAD"] {
        world.backend.fake_session(id).unwrap().set_ui_tree(
            UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
                UiElement::new("Button", Rect::new(20., 100., 150., 30.))
                    .label("Save")
                    .identifier("submit"),
            ]),
        );
    }
    for (step, evidence) in [
        ("tap: Savee", "suggestions"),
        (
            "tap: Save\n    expect: {appear: [{text: Success}]}",
            "expectations",
        ),
    ] {
        std::fs::write(
            world.folder().join("compare.yml"),
            format!(
                "steps:\n  - visible: Save\n  - visible: Save\n  - {step}\n  - visible: Done\n"
            ),
        )
        .unwrap();
        let (ran, posts) = record(
            &world,
            &[
                "compare.yml",
                "--each-device",
                "--device",
                "FAKE-IPHONE",
                "--device",
                "FAKE-IPAD",
                "--within",
                "0.001",
                "--share-selectors",
            ],
            &[],
            |_| None,
        );
        assert_eq!(ran.code, 1, "{}", ran.stderr);
        let results: Vec<_> = posts
            .iter()
            .filter(|(p, _)| p.ends_with("/flows/0") || p.ends_with("/flows/1"))
            .collect();
        assert_eq!(results.len(), 2);
        for (i, (_, body)) in results.iter().enumerate() {
            assert_eq!(ran.json()["flows"][i]["steps"][3]["status"], "not_reached");
            assert_eq!(body["failureKind"], "product");
            let rows = body["steps"].as_array().unwrap();
            assert_eq!(
                rows.iter()
                    .map(|row| row["status"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                ["passed", "passed", "failed"]
            );
            assert_eq!(rows[2]["index"], 2);
            assert!(!rows[2][evidence].as_array().unwrap().is_empty());
            if evidence == "suggestions" {
                assert_eq!(rows[2]["selectorPath"], "/steps/2/tap");
            }
        }
    }
}

#[test]
fn private_comparisons_and_single_device_exports_keep_recipients_private() {
    let world = two_booted();
    std::fs::write(
        world.folder().join("private.yml"),
        "steps: [{type: {secret: EXAMPLE_INPUT}}, {visible: Missing}, {button: home}]",
    )
    .unwrap();
    for compare in [false, true] {
        let mut args = vec![
            "private.yml",
            "--device",
            "FAKE-IPHONE",
            "--secret",
            "EXAMPLE_INPUT",
            "--within",
            "0.001",
            "--junit",
            "private.xml",
            "--summary",
            "summary.md",
        ];
        if compare {
            args.extend(["--each-device", "--device", "FAKE-IPAD"]);
        }
        let (ran, posts) = record(&world, &args, &[("EXAMPLE_INPUT", "private-value")], |_| {
            None
        });
        assert_eq!(ran.code, 1, "{}", ran.stderr);
        let junit = std::fs::read_to_string(world.folder().join("private.xml")).unwrap();
        let summary = std::fs::read_to_string(world.folder().join("summary.md")).unwrap();
        let mut exported = format!("{} {junit} {summary} {}", ran.stdout, json!(posts));
        for case in ran.json()["flows"].as_array().unwrap() {
            let folder = world.folder().join(case["artifacts"].as_str().unwrap());
            assert!(!folder.join("screen.png").exists());
            exported.push_str(&std::fs::read_to_string(folder.join("failure.json")).unwrap());
        }
        for value in [
            "private-value",
            "Fake iPhone",
            "Fake iPad",
            "FAKE-IPHONE",
            "FAKE-IPAD",
        ] {
            assert!(!exported.contains(value));
        }
        let report = ran.json();
        if compare {
            for i in 0..2 {
                let label = format!("Device {}", i + 1);
                assert_eq!(report["flows"][i]["device"], label);
                assert!(junit.contains(&label));
                assert_eq!(report["flows"][i]["steps"][2]["status"], "not_reached");
            }
        } else {
            assert!(report["flows"][0].get("device").is_none());
            assert!(junit.contains(r#"<testsuite name="tether""#));
        }
    }
}
