//! `flow import --finish-with` through the command, with a program that answers from a file.
use std::os::unix::fs::PermissionsExt;

use super::*;

const PYTHON: &str = "def test_home(driver):\n    driver.find_element(AppiumBy.ID, open_id).click()\n    assert driver.find_element(AppiumBy.ID, 'home').is_displayed()\n";
const DONE: &str = r#"{"done":true}"#;

fn element(id: &str) -> Value {
    json!({"ref":format!("@{id}"),"identifier":id,"label":id,"role":"Button","enabled":true,"center":{"x":100,"y":200}})
}

fn hub() -> Hub {
    let mut hub = Hub::default();
    hub.build["uploaded_at"] = json!(1_700_000_000);
    hub.build["binary"] = json!({"version_name":"1.0","build_number":"42"});
    hub.devices[0]["revision"] = json!("R".repeat(43));
    hub.devices[0]["capabilities"] = json!(["agents_only", "single_use"]);
    hub.elements = vec![element("open"), element("home")];
    hub
}

/// Give each CLI process fresh device state at the original hub address.
fn same_hub(world: &World) -> impl Fn() -> Hub {
    let listener = Hub::listen(world);
    move || Hub {
        listener: Some(listener.clone()),
        ..hub()
    }
}

/// The program: one line of `answers` for each line it reads.
fn agent(world: &World, answers: &[&str]) -> String {
    let folder = world.folder().canonicalize().unwrap();
    let folder = folder.display();
    file(world, "answers", &(answers.join("\n") + "\n"));
    file(
        world,
        "agent",
        &format!(
            "#!/bin/sh\necho $$ >> '{folder}/starts'\nn=0\nwhile IFS= read -r line; do\n  n=$((n+1))\n  printf '%s\\n' \"$line\" >> '{folder}/heard'\n  sed -n \"${{n}}p\" '{folder}/answers'\ndone\n"
        ),
    );
    let path = world.folder().join("agent");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path.to_str().unwrap().to_owned()
}

fn read(world: &World, name: &str) -> String {
    std::fs::read_to_string(world.folder().join(name)).unwrap_or_default()
}

fn starts(world: &World) -> usize {
    read(world, "starts").lines().count()
}

fn finish(
    hub: Hub,
    world: &World,
    format: &str,
    source: &str,
    agent: &str,
    more: &[&str],
    env: &[(&str, &str)],
) -> (Ran, Trace) {
    let mut args = vec![
        source,
        "--from",
        format,
        "--finish-with",
        agent,
        "--build",
        "7",
        "--within",
        "2",
    ];
    args.extend_from_slice(more);
    hub.command(world, "import", &args, env)
}

#[test]
fn every_source_format_becomes_a_flow_whose_replayed_bytes_are_published() {
    for (format, source, text, line, platform) in [
        (
            "maestro",
            "main.yaml",
            "appId: com.example.Notes\n---\n- launchApp\n- tapOn: {id: open}\n- assertVisible: {id: home, timeout: 1000}\n- takeScreenshot: old\n",
            5,
            "ios",
        ),
        ("appium", "main.py", PYTHON, 3, "ios"),
        (
            "espresso",
            "main.kt",
            "@Test fun home() {\n  onView(withText(openText)).perform(click())\n  onView(withId(R.id.home)).check(matches(isDisplayed()))\n}\n",
            3,
            "android",
        ),
        (
            "xcuitest",
            "main.swift",
            "func testHome() {\n  app.buttons[openName].tap()\n  XCTAssertTrue(app.staticTexts[\"home\"].exists)\n}\n",
            3,
            "ios",
        ),
    ] {
        let world = allow();
        let hub = same_hub(&world);
        file(&world, source, text);
        let mut check = json!({"visible":{"id":"home"}});
        if format == "maestro" {
            check["visible"]["within"] = json!(1.0);
        }
        let mut answer = check.clone();
        if format == "maestro" {
            answer["visible"]["within"] = json!(1);
        }
        let cover = json!({"step":answer,"covers":[line]}).to_string();
        let program = agent(&world, &[r#"{"step":{"tap":{"id":"open"}}}"#, &cover, DONE]);
        let device = || {
            let mut hub = hub();
            if platform == "android" {
                hub.build["platform"] = json!("android");
                hub.devices[0]["kind"] = json!("emulator");
                hub.devices[0]["platform"] = json!("Android");
            }
            hub
        };
        let (ran, trace) = finish(device(), &world, format, source, &program, &["--yes"], &[]);
        assert_eq!(
            ran.code, 0,
            "{format}: {} {} {trace:?}",
            ran.stdout, ran.stderr
        );
        let result = ran.json();
        let unit = &result["units"][0];
        assert_eq!(unit["state"], "finished", "{format}: {result}");
        assert_eq!(unit["flow"], ".tether/flows/main.yaml");
        assert_eq!(unit["covered"], json!([line]));
        assert_eq!(
            unit["assertionLines"],
            json!({"source":1,"covered":1,"manual":0,"dropped":0,"pending":0})
        );
        assert_eq!(unit["turns"], 3);
        assert_eq!(result["complete"], true);
        let flow = read(&world, ".tether/flows/main.yaml");
        assert!(flow.contains("app_id: \"com.example.Notes\""), "{flow}");
        assert!(flow.ends_with(&format!(
            "steps:\n  - \"launch\"\n  - {{\"tap\":{{\"id\":\"open\"}}}}\n  - {check}\n"
        )));
        assert!(
            !world
                .folder()
                .join(".tether/import/main.candidate.yaml")
                .exists()
        );
        // Once to work it out and once to replay it, each released.
        let count = |name: &str| {
            trace
                .actions()
                .iter()
                .filter(|action| action.ends_with(name))
                .count()
        };
        assert_eq!((count(":hold"), count(":disconnect_device")), (2, 2));
        assert_eq!(count(":launch_app"), 2);
        assert_eq!(starts(&world), 1);
        // The same command has nothing left to do.
        let (again, trace) = finish(device(), &world, format, source, &program, &[], &[]);
        assert_eq!(again.code, 0, "{} {}", again.stdout, again.stderr);
        assert_eq!(again.json()["units"][0]["state"], "finished");
        assert!(trace.actions().is_empty());
        assert_eq!(starts(&world), 1);
        // A changed source starts over, and its flow is replaced.
        file(&world, source, &format!("{text}\n"));
        let (changed, _) = finish(device(), &world, format, source, &program, &["--yes"], &[]);
        assert_eq!(changed.code, 0, "{} {}", changed.stdout, changed.stderr);
        assert_eq!(starts(&world), 2);
    }
}

#[test]
fn a_passing_visible_step_cannot_certify_an_unrelated_or_unknown_source_check() {
    for (format, file_name, source, line, remaining) in [
        (
            "maestro",
            "main.yml",
            "appId: com.example.Notes\n---\n- launchApp\n- tapOn: {id: open}\n- assertTrue: ${ready}\n",
            5,
            "manual",
        ),
        (
            "maestro",
            "main.yml",
            "- assertNotVisible: {id: home}",
            1,
            "manual",
        ),
        (
            "maestro",
            "main.yml",
            "- assertVisible: {id: home, checked: false, timeout: 1000}\n- takeScreenshot: old",
            1,
            "pending",
        ),
        (
            "appium",
            "main.py",
            "def test_home(driver):\n    assert driver.find_element(AppiumBy.ID, 'open').is_displayed()",
            2,
            "pending",
        ),
        (
            "appium",
            "main.py",
            "def test_home(driver):\n    assert driver.find_element(AppiumBy.ID, home_id).is_displayed()",
            2,
            "manual",
        ),
        (
            "espresso",
            "main.kt",
            "@Test fun home() {\n  onView(withText(homeText)).check(matches(isDisplayed()))\n}",
            2,
            "manual",
        ),
        (
            "xcuitest",
            "main.swift",
            "func testHome() {\n  XCTAssertTrue(app.staticTexts[homeName].exists)\n}",
            2,
            "manual",
        ),
    ] {
        let world = allow();
        file(&world, file_name, source);
        let mut device = hub();
        if format == "espresso" {
            device.build["platform"] = json!("android");
            device.devices[0]["kind"] = json!("emulator");
            device.devices[0]["platform"] = json!("Android");
        }
        let cover = json!({"step":{"visible":{"id":"home"}},"covers":[line]}).to_string();
        let program = agent(&world, &[&cover, DONE, r#"{"stop":"review"}"#]);
        let (ran, trace) = finish(device, &world, format, file_name, &program, &["--yes"], &[]);
        assert_eq!(ran.code, 1, "{source}: {} {}", ran.stdout, ran.stderr);
        let result = ran.json();
        assert_eq!(result["units"][0]["state"], "stopped", "{result}");
        assert_eq!(result["units"][0]["covered"], json!([]));
        let counts = &result["units"][0]["assertionLines"];
        assert_eq!(counts["covered"], 0);
        assert_eq!(counts["source"], 1);
        assert_eq!(counts[remaining], 1, "{source}: {counts}");
        assert_eq!(result["complete"], false);
        assert!(!world.folder().join(".tether/flows/main.yaml").exists());
        assert_eq!(
            trace
                .actions()
                .iter()
                .filter(|a| a.ends_with(":hold"))
                .count(),
            1
        );
    }
}

#[test]
fn branching_or_unavailable_work_never_starts_the_helper() {
    for (source, code, state) in [
        (
            "def test_home():\n    if active:\n        assert driver.find_element(AppiumBy.ID, 'home').is_displayed()",
            1,
            "stopped",
        ),
        (PYTHON, 10, "deferred"),
    ] {
        let world = allow();
        file(&world, "main.py", source);
        let mut device = hub();
        if state == "deferred" {
            device.devices.clear();
        }
        let program = agent(&world, &[DONE]);
        let (ran, trace) = finish(
            device,
            &world,
            "appium",
            "main.py",
            &program,
            &["--yes"],
            &[],
        );
        assert_eq!(ran.code, code, "{} {}", ran.stdout, ran.stderr);
        assert_eq!(ran.json()["units"][0]["state"], state);
        assert_eq!(starts(&world), 0);
        assert!(trace.actions().is_empty());
        assert!(!world.folder().join(".tether/flows/main.yaml").exists());
    }
}

#[test]
fn a_checked_import_needs_the_same_state_and_source_for_promotion() {
    const SOURCE: &str = "appId: com.example.Notes\n---\n- launchApp\n- extendedWaitUntil: {visible: {id: sound, checked: false}, timeout: 800}\n";
    const FLOW: &str = ".tether/flows/main.yaml";
    const VERIFIED: &str = ".tether/verified/main.yaml";
    for (scenario, code) in [
        ("match", 0),
        ("opposite", 1),
        ("missing", 2),
        ("weakened", 2),
        ("removed", 2),
    ] {
        let world = allow();
        file(&world, "main.yml", SOURCE);
        let imported = world.tether(&["flow", "import", "--from", "maestro", "main.yml", "--json"]);
        assert_eq!(imported.code, 0, "{}", imported.stdout);
        assert_eq!(
            imported.json()["flows"][0]["assertions"],
            json!({"source":1,"converted":1})
        );
        let original = read(&world, FLOW);
        assert!(original.contains(r#""checked":false"#) && original.contains(r#""within":0.8"#));
        let mut hub = hub();
        let mut item = element("sound");
        item["role"] = json!("Switch");
        if scenario != "missing" {
            item["checked"] = json!(scenario == "opposite");
        }
        hub.elements = vec![item];
        if scenario == "weakened" {
            file(&world, FLOW, &original.replace(r#""checked":false,"#, ""));
        }
        if scenario == "removed" {
            file(
                &world,
                "main.yml",
                SOURCE.split("- extendedWaitUntil").next().unwrap(),
            );
        }
        let (ran, trace) = hub.run(
            &world,
            &[
                FLOW,
                "--promote-import",
                "main.yml",
                "--build",
                "7",
                "--capabilities",
                "single_use",
                "--parallel",
                "1",
            ],
            &[],
        );
        assert_eq!(ran.code, code, "{scenario}: {} {}", ran.stdout, ran.stderr);
        assert!(!trace.actions().contains(&"A:tap"));
        if scenario == "match" {
            assert_eq!(read(&world, VERIFIED), original);
            assert_eq!(trace.actions().last(), Some(&"A:disconnect_device"));
        } else {
            assert!(!world.folder().join(VERIFIED).exists());
            if matches!(scenario, "weakened" | "removed") {
                assert!(trace.actions().is_empty());
            }
        }
    }
}

#[test]
fn a_stopped_unit_resumes_with_its_source_and_job_limit() {
    const SOURCE: &str = "def test_first():\n    assert driver.find_element(AppiumBy.ID, 'home').is_displayed()\ndef test_second():\n    assert driver.find_element(AppiumBy.ID, 'open').is_displayed()\n";
    let world = allow();
    let hub = same_hub(&world);
    file(&world, "main.py", SOURCE);
    let run = |answers: &[&str]| {
        let program = agent(&world, answers);
        finish(
            hub(),
            &world,
            "appium",
            "main.py",
            &program,
            &["--yes", "--minutes", "2", "--limit", "1"],
            &[],
        )
    };
    let (stopped, _) = run(&[r#"{"stop":"needs review"}"#]);
    assert_eq!(stopped.code, 1, "{}", stopped.stdout);
    assert_eq!(stopped.json()["units"][0]["state"], "stopped");
    assert_eq!(stopped.json()["units"][1]["state"], "deferred");
    for unit in stopped.json()["units"].as_array().unwrap() {
        let next = unit["next"].as_str().unwrap();
        let words: Vec<_> = next.split_ascii_whitespace().collect();
        for expected in [["flow", "import"], ["--minutes", "2"], ["--limit", "1"]] {
            assert!(words.windows(2).any(|pair| pair == expected), "{next}");
        }
        assert!(!words.contains(&"--yes"));
        assert!(!words.contains(&"--accept-dropped"));
        assert_eq!(
            unit["assertionLines"],
            json!({"source":1,"covered":0,"manual":0,"dropped":0,"pending":1})
        );
    }
    let report: Value =
        serde_json::from_str(&read(&world, ".tether/import/main.report.json")).unwrap();
    assert_eq!(
        report["source"]["revisions"][0],
        tether_fleet_client::skill::digest(SOURCE.as_bytes())
    );
    assert_eq!(report["finish"]["units"][0]["state"], "stopped");
    let (first, _) = run(&[r#"{"step":{"visible":{"id":"home"}},"covers":[2]}"#, DONE]);
    assert_eq!(first.code, 1, "{}", first.stdout);
    assert_eq!(first.json()["units"][0]["covered"], json!([2]));
    assert_eq!(first.json()["units"][1]["state"], "deferred");
    let saved = read(&world, ".tether/flows/main.test_first.yaml");
    let (done, trace) = run(&[r#"{"step":{"visible":{"id":"open"}},"covers":[4]}"#, DONE]);
    assert_eq!(done.code, 0, "{}", done.stdout);
    assert_eq!(done.json()["units"][0]["test"], "test_first");
    assert_eq!(done.json()["units"][1]["covered"], json!([4]));
    for unit in done.json()["units"].as_array().unwrap() {
        let next = unit["next"].as_str().unwrap();
        assert!(next.contains(" flow run "), "{next}");
        assert!(!next.contains(" --minutes"));
        assert!(!next.contains(" --limit"));
    }
    assert_eq!(read(&world, ".tether/flows/main.test_first.yaml"), saved);
    assert!(saved.contains("home"));
    assert_eq!(
        trace
            .actions()
            .iter()
            .filter(|a| a.ends_with(":hold"))
            .count(),
        2
    );
    assert_eq!(starts(&world), 3);
}

#[test]
fn a_missing_secret_is_typed_by_a_later_run_without_the_agent_and_reaches_nobody() {
    let world = allow();
    let hub = same_hub(&world);
    file(
        &world,
        "main.py",
        &format!("{PYTHON}    field.send_keys(os.environ[\"PASSWORD\"])\n"),
    );
    let program = agent(
        &world,
        &[
            r#"{"step":{"visible":{"id":"home"}},"covers":[3]}"#,
            r#"{"step":{"type":{"secret":"PASSWORD"}}}"#,
            DONE,
        ],
    );
    let run = |more: &[&str], env: &[(&str, &str)]| {
        finish(hub(), &world, "appium", "main.py", &program, more, env)
    };
    let (ran, trace) = run(&["--yes"], &[]);
    assert_eq!(ran.code, 1, "{} {}", ran.stdout, ran.stderr);
    let unit = ran.json()["units"][0].clone();
    assert_eq!(unit["state"], "captured", "{unit}");
    assert_eq!(unit["secret"], "PASSWORD");
    assert!(unit["next"].as_str().unwrap().contains("--secret PASSWORD"));
    assert!(!world.folder().join(".tether/flows/main.yaml").exists());
    assert!(!trace.actions().contains(&"A:type_text"));

    let value = "correct horse";
    let (ran, trace) = run(&["--secret", "PASSWORD"], &[("PASSWORD", value)]);
    assert_eq!(ran.code, 0, "{} {}", ran.stdout, ran.stderr);
    assert_eq!(trace.payload("A:type_text")["text"], value);
    assert_eq!(starts(&world), 1);
    for text in [
        ran.stdout,
        ran.stderr,
        read(&world, "heard"),
        read(&world, ".tether/import/main.report.json"),
        read(&world, ".tether/flows/main.yaml"),
    ] {
        assert!(!text.contains(value));
    }
}

#[test]
fn only_a_passed_replay_of_an_unchanged_source_is_published() {
    for (scenario, state) in [
        ("failed-replay", "failed"),
        ("unconfirmed-release", "captured"),
        ("changed-source", "captured"),
    ] {
        let world = allow();
        file(&world, "main.py", PYTHON);
        let program = agent(
            &world,
            &[r#"{"step":{"visible":{"id":"home"}},"covers":[3]}"#, DONE],
        );
        let mut hub = hub();
        match scenario {
            "failed-replay" => hub.elements_in_holds = 1,
            "unconfirmed-release" => hub.close = "disconnect_device",
            _ => hub.edit_on_release = Some(world.folder().join("main.py")),
        }
        let (ran, _) = finish(hub, &world, "appium", "main.py", &program, &["--yes"], &[]);
        assert_eq!(ran.code, 1, "{scenario}: {} {}", ran.stdout, ran.stderr);
        let unit = ran.json()["units"][0].clone();
        assert_eq!(unit["state"], state, "{scenario}: {unit}");
        if state == "failed" {
            assert_eq!(unit["failedStep"], json!({"number":2,"name":"visible"}));
        }
        assert!(!world.folder().join(".tether/flows/main.yaml").exists());
        assert!(
            world
                .folder()
                .join(".tether/import/main.candidate.yaml")
                .exists()
        );
    }
}

#[test]
fn editing_a_saved_candidate_during_replay_preserves_the_edit() {
    const REPORT: &str = ".tether/import/main.report.json";
    const CANDIDATE: &str = ".tether/import/main.candidate.yaml";
    let world = allow();
    let hub = same_hub(&world);
    file(&world, "main.py", PYTHON);
    let program = agent(
        &world,
        &[r#"{"step":{"visible":{"id":"home"}},"covers":[3]}"#, DONE],
    );
    let run =
        |device, args: &[&str]| finish(device, &world, "appium", "main.py", &program, args, &[]);
    let mut first = hub();
    first.close = "disconnect_device";
    let (captured, _) = run(first, &["--yes"]);
    assert_eq!(captured.code, 1, "{} {}", captured.stdout, captured.stderr);
    assert_eq!(captured.json()["units"][0]["state"], "captured");
    let saved = read(&world, REPORT);
    let original = read(&world, CANDIDATE);
    assert!(original.contains("home"));

    let mut replay = hub();
    replay.edit_on_release = Some(world.folder().join(CANDIDATE));
    let (refused, trace) = run(replay, &[]);
    assert_eq!(refused.code, 2, "{} {}", refused.stdout, refused.stderr);
    assert_eq!(trace.actions().last(), Some(&"A:disconnect_device"));
    assert_eq!(read(&world, CANDIDATE), "# changed during replay");
    assert_eq!(read(&world, REPORT), saved);
    assert!(!world.folder().join(".tether/flows/main.yaml").exists());

    let (again, trace) = run(hub(), &[]);
    assert_eq!(again.code, 2);
    assert!(trace.actions().is_empty());
    assert_eq!(read(&world, CANDIDATE), "# changed during replay");
    file(&world, CANDIDATE, &original);
    let (restored, _) = run(hub(), &[]);
    assert_eq!(restored.code, 0, "{} {}", restored.stdout, restored.stderr);
    assert_eq!(read(&world, ".tether/flows/main.yaml"), original);
    assert!(!world.folder().join(CANDIDATE).exists());
    assert_eq!(starts(&world), 1);
}

#[test]
fn dropped_assertions_wait_for_a_person_and_then_pass_the_same_replay() {
    let world = allow();
    let hub = same_hub(&world);
    file(
        &world,
        "main.py",
        &format!("{PYTHON}    assert total == 3\n"),
    );
    let program = agent(
        &world,
        &[
            r#"{"step":{"visible":{"id":"home"}},"covers":[3]}"#,
            r#"{"drop":4,"reason":"not on the screen"}"#,
            DONE,
        ],
    );
    let run = |more: &[&str]| finish(hub(), &world, "appium", "main.py", &program, more, &[]);
    let (ran, trace) = run(&["--yes", "--accept-dropped"]);
    assert_eq!(ran.code, 1, "{} {}", ran.stdout, ran.stderr);
    let unit = ran.json()["units"][0].clone();
    assert_eq!(unit["state"], "dropped", "{unit}");
    assert_eq!(unit["dropped"], json!([4]));
    assert_eq!(
        unit["assertionLines"],
        json!({"source":2,"covered":1,"manual":0,"dropped":1,"pending":0})
    );
    assert!(!ran.stdout.contains("not on the screen"));
    assert!(!read(&world, ".tether/import/main.report.json").contains("not on the screen"));
    assert_eq!(
        trace
            .actions()
            .iter()
            .filter(|action| **action == "A:hold")
            .count(),
        1
    );
    let (ran, trace) = run(&[]);
    assert_eq!(ran.code, 1);
    assert!(trace.actions().is_empty());
    let kept = ran.json();
    let next = kept["units"][0]["next"].as_str().unwrap();
    assert!(next.contains(" --accept-dropped"));
    assert!(!next.contains(" --yes"));
    assert!(!next.contains(" --minutes"));
    assert!(!next.contains(" --limit"));
    let candidate = read(&world, ".tether/import/main.candidate.yaml");
    let (ran, _) = run(&["--accept-dropped"]);
    assert_eq!(ran.code, 0, "{} {}", ran.stdout, ran.stderr);
    assert_eq!(ran.json()["units"][0]["dropped"], json!([4]));
    assert_eq!(read(&world, ".tether/flows/main.yaml"), candidate);
    assert_eq!(starts(&world), 1);
}

#[test]
fn an_interrupt_during_a_step_releases_the_device_and_ends_the_program() {
    let world = allow();
    file(&world, "main.py", PYTHON);
    let program = agent(&world, &[r#"{"step":{"type":"hello"}}"#, DONE]);
    let hub = Hub {
        interrupt: Some(("type_text", libc::SIGINT, false)),
        ..hub()
    };
    let (ran, trace) = finish(hub, &world, "appium", "main.py", &program, &["--yes"], &[]);
    assert_eq!(ran.code, 130, "{} {}", ran.stdout, ran.stderr);
    assert_eq!(trace.actions().last(), Some(&"A:closed"));
    let pid: libc::pid_t = read(&world, "starts").trim().parse().unwrap();
    let until = Instant::now() + Duration::from_secs(60);
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(Instant::now() < until, "the program still runs");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !world
            .folder()
            .join(".tether/import/main.candidate.yaml")
            .exists()
    );
}

#[test]
fn finishing_swift_tests_keeps_each_prompt_and_checkpoint_with_its_method() {
    let world = allow();
    let hub = same_hub(&world);
    file(
        &world,
        "Notes.swift",
        r#"import XCTest
class Notes: XCTestCase {
    let app: XCUIApplication = .init(bundleIdentifier: "com.example.Notes")
    override func setUp() {
        app.launch()
    }
    func testFirst() {
        XCTAssertTrue(app.buttons["home"].exists)
    }
    func testSecond() {
        XCTAssertTrue(app.buttons["open"].exists)
    }
}
"#,
    );
    let run = |id, line| {
        let step = json!({"step":{"visible":{"id":id}},"covers":[line]}).to_string();
        let program = agent(&world, &[&step, DONE]);
        finish(
            hub(),
            &world,
            "xcuitest",
            "Notes.swift",
            &program,
            &["--yes", "--limit", "1"],
            &[],
        )
    };
    let (first, _) = run("home", 8);
    assert_eq!(first.code, 1, "{} {}", first.stdout, first.stderr);
    assert_eq!(first.json()["units"][0]["covered"], json!([8]));
    assert_eq!(first.json()["units"][0]["test"], "Notes.testFirst");
    assert_eq!(first.json()["units"][1]["state"], "deferred");
    let result = first.json();
    let deferred = result["units"][1]["next"].as_str().unwrap();
    assert!(deferred.contains(" --limit 1"));
    assert!(!deferred.contains(" --yes"));
    for unit in result["units"].as_array().unwrap() {
        let report: Value =
            serde_json::from_str(&read(&world, unit["report"].as_str().unwrap())).unwrap();
        assert_eq!(
            report["draft"]["steps"][0],
            json!({"launch":{"bundle_id":"com.example.Notes"}})
        );
    }
    let heard = read(&world, "heard");
    assert!(heard.contains("app.launch()") && heard.contains("testFirst"));
    assert!(!heard.contains("testSecond"));
    let (second, _) = run("open", 11);
    assert_eq!(second.code, 0, "{} {}", second.stdout, second.stderr);
    assert_eq!(second.json()["units"][1]["covered"], json!([11]));
    assert_eq!(starts(&world), 2);
    let first_flow = ".tether/flows/Notes.Notes.testFirst.yaml";
    assert!(read(&world, first_flow).contains("home"));
    assert!(read(&world, ".tether/flows/Notes.Notes.testSecond.yaml").contains("open"));
    file(&world, first_flow, "manual edit");
    let (refused, trace) = run("open", 11);
    assert_eq!(refused.code, 2);
    assert_eq!(read(&world, first_flow), "manual edit");
    assert_eq!(starts(&world), 2);
    assert!(trace.actions().is_empty());
}

#[test]
fn a_swift_case_naming_another_app_never_starts_the_agent_or_books_a_device() {
    let world = allow();
    file(
        &world,
        "Home.swift",
        r#"import XCTest
final class HomeTests: XCTestCase {
    func testHome() {
        let app = XCUIApplication(bundleIdentifier: "com.example.Other")
        app.launch()
        XCTAssertTrue(app.staticTexts["home"].exists)
    }
}
"#,
    );
    let program = agent(&world, &[DONE]);
    let (ran, trace) = finish(
        hub(),
        &world,
        "xcuitest",
        "Home.swift",
        &program,
        &["--yes"],
        &[],
    );
    assert_eq!(ran.code, 2, "{} {}", ran.stdout, ran.stderr);
    assert!(ran.stdout.contains("different app") || ran.stderr.contains("different app"));
    assert!(trace.actions().is_empty());
    assert_eq!(starts(&world), 0);

    // A missing draft must not hide an explicit target in another method.
    file(
        &world,
        "Home.swift",
        r#"import XCTest
final class HomeTests: XCTestCase {
    func testHome() {
        let app = XCUIApplication()
        app.launch()
        XCTAssertTrue(app.staticTexts["home"].exists)
    }
    func testOther() {
        let app = XCUIApplication(bundleIdentifier: "com.example.Other")
        app.launch()
        configureAccount()
        XCTAssertTrue(app.staticTexts["home"].exists)
    }
}
"#,
    );
    let (ran, trace) = finish(
        hub(),
        &world,
        "xcuitest",
        "Home.swift",
        &program,
        &["--yes"],
        &[],
    );
    assert_eq!(ran.code, 2, "{} {}", ran.stdout, ran.stderr);
    assert!(ran.stdout.contains("different app") || ran.stderr.contains("different app"));
    assert!(trace.actions().is_empty());
    assert_eq!(starts(&world), 0);
}

#[test]
fn nothing_is_booked_or_started_without_consent_or_with_options_that_do_not_fit() {
    let world = allow();
    file(&world, "main.py", PYTHON);
    let program = agent(&world, &[DONE]);
    for more in [
        &[][..],
        &["--yes", "--preview"],
        &["--yes", "--overwrite"],
        &["--yes", "--agent-timeout", "5"],
        &["--yes", "--minutes", "0"],
        &["--yes", "--minutes", "61"],
        &["--yes", "--limit", "0"],
        &["--yes", "--limit", "501"],
        &["--yes", "--session", "x"],
        &["--yes", "--no-install"],
        &["--yes", "--retries", "1"],
        &["--yes", "--secret", "NOT_SET_ANYWHERE"],
    ] {
        let (ran, trace) = finish(hub(), &world, "appium", "main.py", &program, more, &[]);
        assert_eq!(ran.code, 2, "{more:?}: {} {}", ran.stdout, ran.stderr);
        assert!(trace.actions().is_empty(), "{more:?}");
        assert_eq!(starts(&world), 0);
    }
    let ran = world.tether(&[
        "flow",
        "import",
        "main.py",
        "--from",
        "appium",
        "--minutes",
        "5",
    ]);
    assert_eq!(ran.code, 2);
}

#[test]
fn an_assisted_swift_suite_cannot_finish_a_disabled_or_unchecked_method() {
    let world = allow();
    file(
        &world,
        "Home.swift",
        r#"import XCTest
final class Home: XCTestCase {
    let app = XCUIApplication()
    override func setUp() {
        app.launch()
        XCTAssertTrue(app.buttons["home"].exists)
    }
    func testUnchecked() {
        app.buttons["open"].tap()
    }
    func testSkipped() throws {
        throw XCTSkip("Disabled")
        XCTAssertTrue(app.buttons["home"].exists)
    }
    func testSkipIf() throws {
        try XCTSkipIf(true)
        XCTAssertTrue(app.buttons["home"].exists)
    }
    func testExcluded() {
        #if false
        XCTAssertTrue(app.buttons["home"].exists)
        #endif
    }
    func testNegative() {
        XCTAssertFalse(app.buttons["open"].exists) /* still active */
    }
    func testReturned() {
        return
        XCTAssertTrue(app.buttons["home"].exists)
    }
    func testExpectedFailure() {
        XCTExpectFailure("Known issue")
        XCTAssertTrue(app.buttons["home"].exists)
    }
}
"#,
    );
    let program = agent(
        &world,
        &[r#"{"step":{"visible":{"id":"home"}},"covers":[6]}"#, DONE],
    );
    let (ran, trace) = finish(
        hub(),
        &world,
        "xcuitest",
        "Home.swift",
        &program,
        &["--yes"],
        &[],
    );
    assert_eq!(ran.code, 1, "{} {}", ran.stdout, ran.stderr);
    let result = ran.json();
    assert_eq!(result["complete"], false);
    let units = result["units"].as_array().unwrap();
    assert_eq!(units.len(), 7);
    for unit in units {
        assert_eq!(unit["state"], "stopped", "{unit}");
        assert!(unit["flow"].is_null());
        assert_eq!(unit["covered"], json!([]));
        let lines = if unit["test"] == "Home.testUnchecked" {
            1
        } else {
            2
        };
        assert_eq!(unit["assertionLines"]["manual"], lines, "{unit}");
    }
    assert_eq!(starts(&world), 0);
    assert!(trace.actions().is_empty());
}

#[test]
fn assisted_swift_refuses_a_literal_other_app_despite_comments_or_visibility() {
    for declaration in [
        r#"let app = XCUIApplication(bundleIdentifier: "com.example.Other") // foreground"#,
        r#"private let app = XCUIApplication(bundleIdentifier: "com.example.Other")"#,
        r#"var app: XCUIApplication!
    override func setUp() { app = .init(bundleIdentifier: "com.example.Other") }"#,
        r#"var app = XCUIApplication()
    override func setUp() { app = .init(
        bundleIdentifier: "com.example.Other") }"#,
    ] {
        let world = allow();
        file(
            &world,
            "Home.swift",
            &format!(
                "import XCTest\nfinal class Home: XCTestCase {{\n    {declaration}\n    func testHome() {{\n        app.launch()\n        XCTAssertTrue(app.buttons[\"home\"].exists)\n    }}\n}}\n"
            ),
        );
        let program = agent(
            &world,
            &[r#"{"step":{"visible":{"id":"home"}},"covers":[6]}"#, DONE],
        );
        let (ran, trace) = finish(
            hub(),
            &world,
            "xcuitest",
            "Home.swift",
            &program,
            &["--yes"],
            &[],
        );
        assert_eq!(ran.code, 2, "{declaration}: {} {}", ran.stdout, ran.stderr);
        assert_eq!(starts(&world), 0);
        assert!(trace.actions().is_empty());
        assert!(!world.folder().join(".tether/flows/Home.yaml").exists());
    }
}

#[test]
fn a_saved_success_for_a_different_app_cannot_finish_this_selection() {
    let world = allow();
    let hub = same_hub(&world);
    file(&world, "main.py", PYTHON);
    let program = agent(
        &world,
        &[r#"{"step":{"visible":{"id":"home"}},"covers":[3]}"#, DONE],
    );
    let run = |device| {
        finish(
            device,
            &world,
            "appium",
            "main.py",
            &program,
            &["--yes"],
            &[],
        )
    };
    let (first, _) = run(hub());
    assert_eq!(first.code, 0, "{} {}", first.stdout, first.stderr);
    let flow = read(&world, ".tether/flows/main.yaml");
    let report = read(&world, ".tether/import/main.report.json");
    for (field, value) in [("bundle_id", "com.example.Other"), ("platform", "android")] {
        let mut other = hub();
        other.build[field] = json!(value);
        let (ran, trace) = run(other);
        assert_eq!(ran.code, 2, "{field}: {} {}", ran.stdout, ran.stderr);
        assert!(trace.actions().is_empty());
        assert_eq!(starts(&world), 1);
        assert_eq!(read(&world, ".tether/flows/main.yaml"), flow);
        assert_eq!(read(&world, ".tether/import/main.report.json"), report);
    }
    let (same, trace) = run(hub());
    assert_eq!(same.code, 0, "{} {}", same.stdout, same.stderr);
    assert!(trace.actions().is_empty());
    assert_eq!(starts(&world), 1);
}

#[test]
fn a_saved_candidate_and_success_require_the_original_hub_and_upload() {
    const REPORT_PATH: &str = ".tether/import/main.report.json";
    const CANDIDATE: &str = ".tether/import/main.candidate.yaml";
    const FLOW: &str = ".tether/flows/main.yaml";
    let world = allow();
    let original = same_hub(&world);
    file(&world, "main.py", PYTHON);
    let program = agent(
        &world,
        &[r#"{"step":{"visible":{"id":"home"}},"covers":[3]}"#, DONE],
    );
    let run = |device| {
        finish(
            device,
            &world,
            "appium",
            "main.py",
            &program,
            &["--yes"],
            &[],
        )
    };
    let mut first = original();
    first.close = "disconnect_device";
    let (captured, _) = run(first);
    assert_eq!(captured.code, 1, "{} {}", captured.stdout, captured.stderr);
    assert_eq!(captured.json()["units"][0]["state"], "captured");
    let yaml = read(&world, CANDIDATE);
    assert!(yaml.contains("home"));
    for path in [CANDIDATE, FLOW] {
        let saved = read(&world, REPORT_PATH);
        for private in ["127.0.0.1", "http://", CONTROL, REPORT] {
            assert!(!saved.contains(private));
        }
        for case in [
            "hub",
            "bytes",
            "uploaded_at",
            "version",
            "number",
            "missing",
        ] {
            let mut other = original();
            match case {
                "hub" => other = hub(), // Same build metadata, different origin.
                "bytes" => other.build["bytes"] = json!(513),
                "uploaded_at" => other.build["uploaded_at"] = json!(1_700_000_001),
                "version" => other.build["binary"]["version_name"] = json!("1.1"),
                "number" => other.build["binary"]["build_number"] = json!("43"),
                _ => other.build["binary"] = Value::Null,
            }
            let (refused, trace) = run(other);
            assert_eq!(
                refused.code, 2,
                "{path} {case}: {} {}",
                refused.stdout, refused.stderr
            );
            assert!(refused.stderr.contains("--out"));
            assert!(trace.actions().is_empty());
            assert_eq!(read(&world, REPORT_PATH), saved);
            assert_eq!(read(&world, path), yaml);
            assert_eq!(starts(&world), 1);
        }
        let mut reviewed = original();
        reviewed.build["version_name"] = json!("Review copy");
        reviewed.build["build_number"] = json!("A");
        reviewed.build["status_label"] = json!("In Progress");
        let (same, trace) = run(reviewed);
        assert_eq!(same.code, 0, "{} {}", same.stdout, same.stderr);
        assert_eq!(trace.actions().is_empty(), path == FLOW);
        assert_eq!(read(&world, FLOW), yaml);
        assert_eq!(starts(&world), 1);
    }
}

#[test]
fn a_saved_replay_can_replace_a_flow_converted_before_the_source_had_gaps() {
    const FLOW: &str = ".tether/flows/main.yaml";
    const REPORT: &str = ".tether/import/main.report.json";
    const CANDIDATE: &str = ".tether/import/main.candidate.yaml";
    let world = allow();
    let original = same_hub(&world);
    let source = "appId: com.example.Notes\n---\n- launchApp\n- tapOn: {id: open}\n- assertVisible: {id: home, timeout: 1000}\n";
    file(&world, "main.yml", source);
    let imported = world.tether(&["flow", "import", "--from", "maestro", "main.yml", "--json"]);
    assert_eq!(imported.code, 0, "{} {}", imported.stdout, imported.stderr);
    let prior = read(&world, FLOW);
    assert!(prior.contains("home"));

    file(
        &world,
        "main.yml",
        &format!("{source}- takeScreenshot: old\n"),
    );
    let program = agent(
        &world,
        &[
            r#"{"step":{"tap":{"id":"open"}}}"#,
            r#"{"step":{"visible":{"id":"home","within":1}},"covers":[5]}"#,
            DONE,
        ],
    );
    let run = |device| {
        finish(
            device,
            &world,
            "maestro",
            "main.yml",
            &program,
            &["--yes"],
            &[],
        )
    };
    let mut interrupted = original();
    interrupted.close = "disconnect_device";
    let (captured, _) = run(interrupted);
    assert_eq!(captured.code, 1, "{} {}", captured.stdout, captured.stderr);
    assert_eq!(captured.json()["units"][0]["state"], "captured");
    let candidate = read(&world, CANDIDATE);
    assert!(candidate.contains("home"));
    assert_eq!(read(&world, FLOW), prior);
    let saved = read(&world, REPORT);
    assert_eq!(
        serde_json::from_str::<Value>(&saved).unwrap()["output"]["retained"],
        true
    );

    // An ordinary resume must still warn about stale output.
    let offline = world.tether(&[
        "flow", "import", "--from", "maestro", "main.yml", "--resume",
    ]);
    assert_eq!(offline.code, 2, "{} {}", offline.stdout, offline.stderr);
    assert_eq!(read(&world, REPORT), saved);
    let (refused, trace) = run(hub());
    assert_eq!(refused.code, 2);
    assert!(refused.stderr.contains("--out"));
    assert!(trace.actions().is_empty());
    assert_eq!(read(&world, REPORT), saved);
    assert_eq!(read(&world, FLOW), prior);
    assert_eq!(read(&world, CANDIDATE), candidate);
    assert_eq!(starts(&world), 1);

    let (replayed, trace) = run(original());
    assert_eq!(replayed.code, 0, "{} {}", replayed.stdout, replayed.stderr);
    assert_eq!(replayed.json()["units"][0]["state"], "finished");
    assert_eq!(
        trace
            .actions()
            .iter()
            .filter(|a| a.ends_with(":hold"))
            .count(),
        1
    );
    assert_eq!(read(&world, FLOW), candidate);
    assert!(!world.folder().join(CANDIDATE).exists());
    let published = read(&world, REPORT);

    let (again, trace) = run(original());
    assert_eq!(again.code, 0, "{} {}", again.stdout, again.stderr);
    assert_eq!(again.json()["units"][0]["state"], "finished");
    assert!(trace.actions().is_empty());
    assert_eq!(read(&world, REPORT), published);
    assert_eq!(read(&world, FLOW), candidate);
    assert_eq!(starts(&world), 1);

    // The finish and upload still match, but an earlier converter gave a different scan.
    let mut older: Value = serde_json::from_str(&published).unwrap();
    older.as_object_mut().unwrap().remove("checksum");
    older["items"][0]["detail"] = json!("Earlier instructions");
    older["checksum"] = json!(tether_fleet_client::skill::digest(
        older.to_string().as_bytes()
    ));
    let older = serde_json::to_string_pretty(&older).unwrap();
    file(&world, REPORT, &older);
    let (refused, trace) = run(original());
    assert_eq!(refused.code, 2);
    assert!(refused.stderr.contains("The import report changed"));
    assert!(trace.actions().is_empty());
    assert_eq!(read(&world, REPORT), older);
    assert_eq!(read(&world, FLOW), candidate);
    assert_eq!(starts(&world), 1);
}

#[test]
fn resuming_an_older_or_changed_report_preserves_the_saved_files() {
    const REPORT_PATH: &str = ".tether/import/main.report.json";
    const FLOW_PATH: &str = ".tether/flows/main.yaml";
    const CANDIDATE: &str = ".tether/import/main.candidate.yaml";
    let world = allow();
    let hub = same_hub(&world);
    file(&world, "main.py", PYTHON);
    let program = agent(
        &world,
        &[r#"{"step":{"visible":{"id":"home"}},"covers":[3]}"#, DONE],
    );
    let (missing, trace) = hub().command(
        &world,
        "import",
        &[
            "main.py",
            "--from",
            "appium",
            "--finish-with",
            &program,
            "--yes",
        ],
        &[],
    );
    assert_eq!(missing.code, 2);
    assert!(missing.stderr.contains("--build"));
    assert!(trace.actions().is_empty());
    assert_eq!(starts(&world), 0);
    assert!(!world.folder().join(REPORT_PATH).exists());
    let run = || {
        finish(
            hub(),
            &world,
            "appium",
            "main.py",
            &program,
            &["--yes"],
            &[],
        )
    };
    let (first, _) = run();
    assert_eq!(first.code, 0, "{} {}", first.stdout, first.stderr);
    let original: Value = serde_json::from_str(&read(&world, REPORT_PATH)).unwrap();
    let flow = read(&world, FLOW_PATH);
    let target = &original["finish"]["units"][0]["target"];
    assert_eq!(target["app"], "com.example.Notes");
    assert_eq!(target["platform"], "ios");
    assert_eq!(target["build"], 7);
    assert_eq!(target["upload"].as_str().unwrap().len(), 64);
    for case in [
        "legacy", "new-scan", "upload", "build", "yaml", "captured", "dropped",
    ] {
        let mut report = original.clone();
        report.as_object_mut().unwrap().remove("checksum");
        let mut yaml = flow.clone();
        match case {
            "legacy" | "new-scan" | "captured" | "dropped" => {
                if matches!(case, "captured" | "dropped") {
                    report["finish"]["units"][0]["state"] = json!(case);
                    report["finish"]["written"][CANDIDATE] =
                        json!(tether_fleet_client::skill::digest(yaml.as_bytes()));
                    file(&world, CANDIDATE, &yaml);
                }
                report["finish"]["units"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("target");
                if case == "new-scan" {
                    report["items"][0]["detail"] = json!("Earlier review instructions");
                }
            }
            "upload" => {
                report["finish"]["units"][0]["target"]
                    .as_object_mut()
                    .unwrap()
                    .remove("upload");
            }
            "build" => report["finish"]["units"][0]["target"]["build"] = json!(8),
            _ => {
                yaml = flow.replace("com.example.Notes", "com.example.Other");
                report["finish"]["written"][FLOW_PATH] =
                    json!(tether_fleet_client::skill::digest(yaml.as_bytes()));
            }
        }
        // Model a valid earlier writer, including the exact bytes it recorded.
        report["checksum"] = json!(tether_fleet_client::skill::digest(
            report.to_string().as_bytes()
        ));
        let saved = serde_json::to_string_pretty(&report).unwrap();
        file(&world, REPORT_PATH, &saved);
        file(&world, FLOW_PATH, &yaml);
        let (refused, trace) = run();
        assert_eq!(
            refused.code, 2,
            "{case}: {} {}",
            refused.stdout, refused.stderr
        );
        assert!(
            refused.stderr.contains("--out"),
            "{case}: {}",
            refused.stderr
        );
        assert!(trace.actions().is_empty());
        assert_eq!(starts(&world), 1);
        assert_eq!(read(&world, REPORT_PATH), saved);
        assert_eq!(read(&world, FLOW_PATH), yaml);
        if matches!(case, "captured" | "dropped") {
            assert_eq!(read(&world, CANDIDATE), yaml);
        }
    }
}
