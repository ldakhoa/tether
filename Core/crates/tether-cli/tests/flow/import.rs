use super::*;
use std::fs;
use std::os::unix::fs::symlink;

const IMPORT: &[&str] = &["flow", "import", "--from", "maestro"];
const OUTPUT: &str = ".tether/flows/main.yaml";
const REPORT: &str = ".tether/import/main.report.json";

struct Suite(PathBuf);

impl Suite {
    fn new() -> Self {
        Self(scratch_socket_path("import").parent().unwrap().to_owned())
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.0.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.0.join(file)).unwrap_or_else(|err| panic!("{file}: {err}"))
    }

    fn report(&self) -> Value {
        serde_json::from_str(&self.read(REPORT)).unwrap()
    }

    fn import(&self, args: &[&str], code: i32) -> Ran {
        self.review("maestro", args, code)
    }

    fn review(&self, format: &str, args: &[&str], code: i32) -> Ran {
        let result = run(
            &self.0.join("offline.sock"),
            &[&["flow", "import", "--from", format][..], args].concat(),
            &[],
        );
        assert_eq!(
            result.code, code,
            "{args:?}: {} {}",
            result.stdout, result.stderr
        );
        result
    }
}

impl Drop for Suite {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn source_reports_suggest_native_steps_but_never_claim_replay() {
    for (format, file, source, expected) in [
        (
            "xcuitest",
            "main.swift",
            "func testLogin() {\napp.buttons[\"login\"].doubleTap()\nXCTAssertTrue(app.staticTexts[\"home\"].exists)\n}",
            json!([{"double_tap":{"id":"login"}},{"visible":{"id":"home"}}]),
        ),
        (
            "espresso",
            "main.kt",
            "@Test fun login() {\nonView(withId(R.id.login)).perform(click())\nonView(withId(R.id.home)).check(matches(isDisplayed()))\npressBack()\n}",
            json!([{"tap":{"id":"login"}},{"visible":{"id":"home"}},"back"]),
        ),
        (
            "appium",
            "main.py",
            "def test_login():\n    driver.find_element(AppiumBy.ID, 'login').click()\n    assert driver.find_element(AppiumBy.ID, 'home').is_displayed()",
            json!([{"tap":{"id":"login"}},{"visible":{"id":"home"}}]),
        ),
        (
            "appium",
            "main.java",
            "@Test\ndriver.findElement(By.id(\"pkg:id/login\")).click();\ndriver.navigate().back();",
            json!([{"tap":{"id":"pkg:id/login"}},"back"]),
        ),
        (
            "appium",
            "main.ts",
            "it('login', async () => {\nawait driver.$('id=login').click();\n});",
            json!([{"tap":{"id":"login"}}]),
        ),
    ] {
        let suite = Suite::new();
        suite.write(file, source);
        let summary = suite.review(format, &[file, "--json"], 1).json();
        assert_eq!(summary["complete"], false);
        assert!(summary["flows"][0]["flow"].is_null());
        assert!(!suite.0.join(OUTPUT).exists());
        let report = suite.report();
        assert_eq!(report["source"]["format"], format);
        assert_eq!(report["testLines"], json!([1]));
        assert_eq!(report["items"][0]["reason"], "needs-replay");
        assert_eq!(report["assertions"]["converted"], 0);
        let steps: Vec<_> = report["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["kind"] == "candidate")
            .map(|item| &item["step"])
            .collect();
        assert_eq!(json!(steps), expected, "{report}");
        suite.write(
            "draft.yaml",
            &json!({"version":1,"steps":steps}).to_string(),
        );
        let checked = run(
            &suite.0.join("offline.sock"),
            &["flow", "check", "draft.yaml"],
            &[],
        );
        assert_eq!(checked.code, 0, "{} {}", checked.stdout, checked.stderr);
    }
}

#[test]
fn code_review_omits_inputs_dynamic_expressions_and_block_contents() {
    let suite = Suite::new();
    suite.write(
        "main.swift",
        r#"func testPrivateMarker() {
/* tiếng Việt /* nested */
app.buttons["PrivateMarker"].tap()
*/
let dữLiệu = """
app.buttons["PrivateMarker"].tap()
"""
app.textFields["name"].typeText("PrivateMarker")
XCTAssertEqual(app.staticTexts["user"].value, "PrivateMarker")
app.buttons["PrivateMarker" + suffix].tap()
app.buttons["PrivateMarker"].tap(); other()
}
func testNext() {
app.buttons["submit"].tap()
}"#,
    );
    let result = suite.review("xcuitest", &["main.swift", "--json"], 1);
    for output in [result.stdout, result.stderr, suite.read(REPORT)] {
        assert!(!output.contains("PrivateMarker"));
    }
    let report = suite.report();
    assert_eq!(report["testLines"], json!([1, 13]));
    assert_eq!(
        report["assertions"],
        json!({"converted":0,"source":1,"candidates":0,"estimated":true})
    );
    let items = report["items"].as_array().unwrap();
    for (line, reason) in [(8, "private-input"), (9, "unsupported-assertion")] {
        assert!(
            items
                .iter()
                .any(|item| item["origin"]["line"] == line && item["reason"] == reason)
        );
    }
    assert_eq!(
        items
            .iter()
            .filter(|item| item["kind"] == "candidate")
            .map(|item| &item["origin"]["line"])
            .collect::<Vec<_>>(),
        vec![&json!(14)]
    );
}

#[test]
fn code_review_is_offline_and_refuses_ambiguous_or_unsafe_inputs() {
    let suite = Suite::new();
    suite.write("main.py", "open('executed', 'w').close()\n# not executed\n");
    suite.review("appium", &["main.py", "--env", "KEY=value"], 2);
    suite.review("espresso", &["main.py"], 2);
    symlink("main.py", suite.0.join("link.py")).unwrap();
    suite.review("appium", &["link.py"], 2);
    suite.review("appium", &["main.py"], 1);
    assert!(!suite.0.join("executed").exists());
    for bytes in [vec![0xff], vec![0], vec![b'a'; 1024 * 1024 + 1]] {
        fs::write(suite.0.join("main.py"), bytes).unwrap();
        suite.review("appium", &["main.py", "--overwrite"], 1);
        assert_eq!(suite.report()["items"][1]["reason"], "unreadable");
    }
    let suite = Suite::new();
    suite.write("src/main.kt", "pressBack()");
    suite.write("src/main.java", "pressBack();");
    suite.review("espresso", &["src"], 2);
    suite.review("espresso", &["src/main.java"], 1);
    let before = suite.read(REPORT);
    suite.review("appium", &["src/main.java", "--overwrite"], 2);
    assert_eq!(before, suite.read(REPORT));
}

#[test]
fn imports_offline_then_replays_only_after_approval_and_explicit_secret_permission() {
    let world = allow();
    let phone = world.backend.fake_session("FAKE-IPHONE").unwrap();
    phone.set_ui_tree(
        UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(vec![
            UiElement::new("Button", Rect::new(20., 100., 150., 30.))
                .label("Continue")
                .identifier("login"),
        ]),
    );
    fs::write(
        world.folder().join("main.yml"),
        r#"appId: com.example.Notes
name: Sign in
tags: [smoke]
env: {PASSWORD: not-a-runtime-password}
---
- launchApp: {clearState: true, arguments: {debug: true, languages: [en], port: 123}}
- assertVisible: Continue
- tapOn: {id: login}
- inputText: '${PASSWORD}'
"#,
    )
    .unwrap();
    let imported = run(
        &world.folder().join("missing.sock"),
        &[IMPORT, &["main.yml", "--json"]].concat(),
        &[],
    );
    assert_eq!(imported.code, 0, "{} {}", imported.stdout, imported.stderr);
    assert_eq!(imported.json()["flows"][0]["flow"], OUTPUT);
    for path in [REPORT, OUTPUT] {
        assert!(
            !fs::read_to_string(world.folder().join(path))
                .unwrap()
                .contains("not-a-runtime-password")
        );
    }
    assert_eq!(world.tether(&["flow", "check", OUTPUT]).code, 0);
    let args = [
        "flow",
        "run",
        OUTPUT,
        "--device",
        "FAKE-IPHONE",
        "--include-tags",
        "smoke",
        "--json",
    ];
    assert_eq!(world.tether(&args).code, 2);
    assert!(world.events().is_empty());
    let args = [&args[..], &["--secret", "PASSWORD"]].concat();
    let result = run(&world.socket, &args, &[("PASSWORD", "runtime-only-value")]);
    assert_eq!(result.code, 0, "{} {}", result.stdout, result.stderr);
    assert_eq!(
        result.json()["flows"][0]["steps"].as_array().unwrap().len(),
        5
    );
    assert!(!result.stdout.contains("runtime-only-value"));
    assert_eq!(
        world.events()[0],
        FakeEvent::ClearAppData("com.example.Notes".into())
    );
    assert_eq!(
        world.events()[1],
        FakeEvent::Launch("com.example.Notes".into())
    );
    assert_eq!(phone.touches().len(), 2);
    let denied = World::start(ApprovalDecision::Deny);
    fs::copy(
        world.folder().join(OUTPUT),
        denied.folder().join("test.yaml"),
    )
    .unwrap();
    let result = run(
        &denied.socket,
        &[
            "flow",
            "run",
            "test.yaml",
            "--device",
            "FAKE-IPHONE",
            "--secret",
            "PASSWORD",
        ],
        &[("PASSWORD", "runtime-only-value")],
    );
    assert_eq!(result.code, 2);
    assert!(denied.events().is_empty());
}

#[test]
fn nested_scopes_keep_origins_ownership_and_public_defaults() {
    let suite = Suite::new();
    suite.write(
        "flows/main.yaml",
        r#"appId: com.example.Notes
name: 'Login: ✓'
env:
  TITLE: 'Welcome'
  GREETING: "${OTHER || 'Hello'}"
  PASSWORD: hidden-sentinel
---
- runFlow:
    file: shared/child.yml
    env: {ALIAS: '${PASSWORD}', TITLE: '${GREETING} ${TITLE}'}
- assertVisible: '${TITLE}'
- inputText: '${UNSET}'
- inputText: '${CLI}'
"#,
    );
    suite.write("flows/shared/child.yml", "name: Ignored\ntags: [skip]\n---\n- repeat:\n    times: 2\n    commands:\n      - runFlow: ../leaf/body.yml\n");
    suite.write(
        "flows/leaf/body.yml",
        "- inputText: '${ALIAS}'\n- assertVisible: '${TITLE}'\n",
    );
    suite.write("flows/config.yaml", "not: [a flow");
    let ran = suite.import(
        &[
            "flows",
            "--env",
            "TITLE=ignored",
            "--env",
            "CLI=other-sentinel",
            "--json",
        ],
        0,
    );
    let report = suite.report();
    assert_eq!(
        report["source"]["files"],
        json!([
            "flows/main.yaml",
            "flows/shared/child.yml",
            "flows/leaf/body.yml"
        ])
    );
    assert_eq!(report["assertions"], json!({"source":3,"converted":3}));
    let items = &report["items"];
    assert_eq!(items[0]["kind"], "removed");
    assert_eq!(items[2]["step"], json!({"type":{"secret":"PASSWORD"}}));
    assert_eq!(items[3]["step"]["visible"]["label"], "Hello Welcome");
    assert_eq!(
        items[3]["origin"],
        json!({"file":"flows/leaf/body.yml","line":2,"via":[{"file":"flows/main.yaml","line":8},{"file":"flows/shared/child.yml","line":7}]})
    );
    assert_eq!(items[6]["step"]["visible"]["label"], "Welcome");
    assert_eq!(items[7]["step"]["type"]["secret"], "UNSET");
    assert_eq!(items[8]["step"]["type"]["secret"], "CLI");
    for text in [
        ran.stdout,
        ran.stderr,
        suite.read(OUTPUT),
        suite.read(REPORT),
    ] {
        assert!(!text.contains("sentinel"));
    }
}

#[test]
fn gaps_keep_assertion_counts_even_inside_hooks_and_conditional_calls() {
    let suite = Suite::new();
    suite.write(
        "main.yaml",
        r#"onFlowStart:
  - assertVisible: Loading
---
- assertVisible: A
- runFlow: {when: {visible: A}, file: child.yml}
- repeat:
    times: 3
    commands:
      - assertNotVisible: B
      - assertVisible: A
- repeat: {while: {visible: A}, commands: [{assertTrue: 'hidden-sentinel'}]}
- inputText: '${PASSWORD}'
- takeScreenshot: home
"#,
    );
    suite.write("child.yml", "- assertVisible: A\n- assertVisible: B");
    let output = suite.import(&["main.yaml", "--env", "PASSWORD=hidden-sentinel"], 1);
    let report = suite.report();
    assert_eq!(report["assertions"], json!({"source":11,"converted":4}));
    assert!(!report.to_string().contains("sentinel"));
    assert!(!suite.0.join(OUTPUT).exists());
    for command in [
        "onFlowStart",
        "runFlow",
        "repeat",
        "assertNotVisible",
        "inputText",
        "takeScreenshot",
    ] {
        assert!(output.stdout.contains(command));
    }
    assert!(
        report["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["command"] == "inputText" && item["reason"] == "unresolved-variable")
    );
    assert_eq!(
        report["items"].as_array().unwrap().last().unwrap()["text"],
        "- takeScreenshot: home"
    );
}

#[test]
fn refuses_mixed_secret_uses_directly_and_through_composed_variables() {
    for commands in [
        "- assertVisible: '${PASSWORD}'\n- inputText: '${PASSWORD}'",
        "- inputText: '${PASSWORD}'\n- tapOn: '${LABEL}'",
        "- assertVisible: '${PASSWORD}'\n- inputText: '${LABEL}'",
        "- inputText: '${PASSWORD}'\n- runFlow: {env: {PASSWORD: second-sentinel}, commands: [{inputText: '${PASSWORD}'}]}",
        "- inputText: 'prefix ${PASSWORD}'",
        "- assertVisible: '${LABEL}'\n- inputText: 'prefix ${PASSWORD}'",
        "- tapOn: '${PASSWORD}'\n- inputText: {text: '${PASSWORD}', optional: true}",
        "- assertVisible: '${PASSWORD}'\n- runFlow: {when: {visible: Save}, commands: [{inputText: {text: '${PASSWORD}'}}]}",
        "- runScript: {file: secret.js, env: {PASSWORD: hidden-sentinel}}",
        "- evalScript: hidden-sentinel",
    ] {
        let suite = Suite::new();
        suite.write(
            "main.yml",
            &format!(
                "env: {{PASSWORD: hidden-sentinel, LABEL: 'public ${{PASSWORD}}'}}\n---\n{commands}"
            ),
        );
        let result = suite.import(&["main.yml", "--json"], 1);
        for text in [result.stdout, result.stderr, suite.read(REPORT)] {
            assert!(!text.contains("sentinel"), "{commands}");
        }
        assert!(!suite.0.join(OUTPUT).exists());
    }
}

#[test]
fn overwrite_only_updates_unedited_pairs_and_warns_when_stale() {
    let suite = Suite::new();
    suite.write("main.yml", "- swipe: {start: '23%, 17%', end: '90%,2%'}");
    suite.import(&["main.yml"], 0);
    let good = suite.read(OUTPUT);
    suite.write("main.yml", "- hideKeyboard");
    suite.import(&["main.yml"], 2);
    let result = suite.import(&["main.yml", "--overwrite"], 1);
    assert!(result.stderr.contains("flow run"));
    assert_eq!(suite.read(OUTPUT), good);
    assert_eq!(suite.report()["output"]["retained"], true);
    suite.write("main.yml", "- back");
    suite.import(&["main.yml", "--overwrite"], 0);
    assert_ne!(suite.read(OUTPUT), good);
    let report = suite.read(REPORT);
    suite.write(REPORT, &format!("{report}\n"));
    suite.import(&["main.yml", "--overwrite"], 2);
    suite.write(REPORT, &report);
    suite.write(OUTPUT, "steps: [scroll]");
    suite.write("another.yml", "- back");
    suite.import(&["another.yml", "main.yml", "--overwrite"], 2);
    assert!(!suite.0.join(".tether/flows/another.yaml").exists());
    assert_eq!(suite.read(OUTPUT), "steps: [scroll]");
    assert_eq!(suite.read(REPORT), report);
}

#[test]
fn input_paths_collisions_and_unsafe_modes_fail_before_any_writes() {
    let suite = Suite::new();
    suite.write("one/main.yaml", "- back");
    suite.write("one/main.yml", "- scroll");
    suite.write("one/config.yaml", "- hideKeyboard");
    suite.write("two/main.yml", "- scroll");
    for args in [
        vec!["one"],
        vec!["one/main.yml", "one/main.yml"],
        vec!["one/main.yaml", "--out", "one"],
        vec!["one/main.yml", "--out", "../unsafe"],
        vec!["one/main.yml", "--out", ".tether/import/subdir"],
        vec!["one/main.yml", "--from", "maestro"],
        vec!["one/main.yml", "--secret", "PASS"],
        vec!["one/main.yml", "--device", "a"],
        vec!["missing.yml"],
        vec!["one/main.yaml", "--env", "=value"],
        vec!["one/main.yml", "--out", "folder", "--out", "another"],
    ] {
        suite.import(&args, 2);
    }
    assert!(!suite.0.join(".tether").exists());
    let absolute = suite.0.join("one/main.yaml");
    suite.import(&[absolute.to_str().unwrap(), "two", "--out", "e2e"], 0);
    for folder in ["one", "two"] {
        assert!(suite.0.join(format!("e2e/{folder}/main.yaml")).is_file());
        assert!(
            suite
                .0
                .join(format!(".tether/import/e2e/{folder}/main.report.json"))
                .is_file()
        );
    }
}

#[test]
fn linked_sources_outputs_and_subflow_collisions_are_not_followed() {
    let suite = Suite::new();
    suite.write("main.yml", "- runFlow: link/child.yml");
    suite.write("sub/child.yml", "- back");
    symlink("sub", suite.0.join("link")).unwrap();
    suite.import(&["main.yml"], 1);
    assert!(!suite.0.join(OUTPUT).exists());
    suite.write("main.yml", "- runFlow: .tether/flows/main.yaml");
    suite.write(OUTPUT, "- back");
    suite.import(&["main.yml", "--overwrite"], 2);
    assert_eq!(suite.read(OUTPUT), "- back");
    suite.write("main.yml", "- back");
    suite.import(&["main.yml", "--out", "link"], 2);
    assert!(!suite.0.join("sub/main.yaml").exists());
    symlink(".", suite.0.join("root-alias")).unwrap();
    let linked = suite.0.join("root-alias");
    suite.import(&["main.yml", "--out", linked.to_str().unwrap()], 2);
    assert!(!suite.0.join("main.yaml").exists());
}

#[test]
fn malformed_yaml_cycles_unreadable_files_and_oversized_inputs_get_only_reports() {
    for source in [
        "",
        "- tapOn: [",
        "- tapOn: {text: A, text: B}",
        "- &step back\n- *step",
        "- !custom back",
        "- back\n---\n- scroll",
        "- runFlow: main.yml",
        "- runFlow: missing.yml",
        "- runFlow: ../outside.yml",
        "- runFlow: '${FILE}'",
        &format!("- back\n#{}", "x".repeat(1_048_576)),
    ] {
        let suite = Suite::new();
        suite.write("main.yml", source);
        suite.import(&["main.yml"], 1);
        assert_eq!(suite.report()["complete"], false);
        assert!(!suite.0.join(OUTPUT).exists());
    }
}

#[test]
fn ten_thousand_steps_round_trip_but_one_extra_never_publishes() {
    let suite = Suite::new();
    for (extra, code) in [("- back", 1), ("", 0)] {
        suite.write(
            "main.yml",
            &format!("- repeat: {{times: 100, commands: [{{eraseText: 100}}]}}\n{extra}"),
        );
        suite.import(&["main.yml", "--overwrite"], code);
        assert_eq!(suite.0.join(OUTPUT).exists(), code == 0);
    }
    assert_eq!(suite.report()["items"].as_array().unwrap().len(), 10_000);
    assert_eq!(
        run(&suite.0.join("offline"), &["flow", "check", OUTPUT], &[]).code,
        0
    );
}
