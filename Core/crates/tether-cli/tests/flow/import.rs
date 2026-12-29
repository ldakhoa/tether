use super::*;
use std::fs;
use std::os::unix::fs::symlink;

const IMPORT: &[&str] = &["flow", "import", "--from", "maestro"];
const OUTPUT: &str = ".tether/flows/main.yaml";
const REPORT: &str = ".tether/import/main.report.json";

struct Suite(PathBuf);

impl Suite {
    fn new() -> Self {
        Self(
            tether_scratch::socket_path("import")
                .parent()
                .unwrap()
                .to_owned(),
        )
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
fn a_positive_check_never_hides_an_unsupported_negative_in_any_format() {
    for (format, file, source) in [
        (
            "maestro",
            "main.yml",
            "- assertVisible: {id: home, checked: false}\n- assertNotVisible: {id: error}",
        ),
        (
            "appium",
            "main.py",
            "assert driver.find_element(AppiumBy.ID, 'home').is_displayed()\nassert not driver.find_element(AppiumBy.ID, 'error').is_displayed()",
        ),
        (
            "espresso",
            "main.kt",
            "onView(withId(R.id.home)).check(matches(isDisplayed()))\nonView(withId(R.id.error)).check(doesNotExist())",
        ),
        (
            "xcuitest",
            "main.swift",
            "XCTAssertTrue(app.buttons[\"home\"].exists)\nXCTAssertFalse(app.buttons[\"error\"].exists)",
        ),
    ] {
        let suite = Suite::new();
        suite.write(file, source);
        let summary = suite.review(format, &[file, "--json"], 1).json();
        assert_eq!(summary["complete"], false);
        let report = suite.report();
        let counts = &report["assertions"];
        assert_eq!(counts["source"], 2, "{report}");
        let maestro = format == "maestro";
        assert_eq!(counts["converted"], usize::from(maestro));
        if !maestro {
            assert_eq!(counts["candidates"], 1);
        }
        let items = report["items"].as_array().unwrap();
        let expected = items
            .iter()
            .find(|item| item["step"]["visible"]["id"] == "home")
            .unwrap();
        assert_eq!(expected["origin"], json!({"file":file,"line":1}));
        if maestro {
            assert_eq!(expected["step"]["visible"]["checked"], false);
        }
        assert!(
            items.iter().any(|item| item["kind"] == "gap"
                && item["origin"]["line"] == 2
                && item["command"]
                    == if maestro {
                        "assertNotVisible"
                    } else {
                        "assertion"
                    }),
            "{report}"
        );
        assert!(!suite.0.join(OUTPUT).exists());
        assert!(report.get("draft").is_none());
    }
}

#[test]
fn a_swift_case_has_a_draft_only_with_a_single_launch_and_a_complete_check() {
    let case = r#"// A plain UI test
import XCTest

@MainActor
final class HomeTests: XCTestCase {
    let app = XCUIApplication()
    override func setUpWithError() throws {
        continueAfterFailure = false
        app.launch()
    }

    func testHome() {
        app.buttons["next"].doubleTap()
        XCTAssertTrue(app.staticTexts["home"].exists)
    }
}
"#;
    let suite = Suite::new();
    suite.write("main.swift", case);
    let preview = suite.review("xcuitest", &["main.swift", "--preview"], 1);
    assert!(preview.stdout.contains("draft available for review"));
    assert!(!suite.0.join(".tether").exists());
    for action in ["written", "unchanged"] {
        let run = suite.review("xcuitest", &["main.swift", "--resume", "--json"], 1);
        assert_eq!(run.json()["flows"][0]["action"], action);
        assert_eq!(run.json()["flows"][0]["hasDraft"], true);
        let report = suite.report();
        assert_eq!(report["complete"], false);
        assert_eq!(report["assertions"]["converted"], 0);
        assert_eq!(report["draft"]["platform"], "ios");
        assert_eq!(
            report["draft"]["steps"],
            json!(["launch",{"double_tap":{"id":"next"}},{"visible":{"id":"home"}}])
        );
        assert!(!suite.0.join(OUTPUT).exists());
    }
    // An empty sibling used to invalidate the entire file. It still has
    // no draft, while the complete method gets its own reviewed proposal.
    let split = Suite::new();
    split.write(
        "main.swift",
        &case.replace("app.launch()", "app.launch()\n}\nfunc testTwo() {"),
    );
    let result = split
        .review("xcuitest", &["main.swift", "--json"], 1)
        .json();
    assert!(!split.0.join(REPORT).exists());
    assert_eq!(result["flows"][0]["test"], "HomeTests.testTwo");
    assert!(result["flows"][0].get("hasDraft").is_none());
    assert_eq!(result["flows"][1]["test"], "HomeTests.testHome");
    assert_eq!(result["flows"][1]["hasDraft"], true);

    for (from, to) in [
        ("app.launch()", ""),
        ("app.launch()", "app.launch()\napp.launch()"),
        (
            "app.launch()",
            "app.launchArguments = [\"PrivateMarker\"]\napp.launch()",
        ),
        (
            "let app = XCUIApplication()",
            "let app = XCUIApplication(bundleIdentifier: bundle)",
        ),
        (
            "let app = XCUIApplication()",
            "let app = XCUIApplication(bundleIdentifier: \"invalid\")",
        ),
        ("let app = XCUIApplication()", ""),
        ("func testHome()", "func helper()"),
        ("continueAfterFailure = false", "configureApp()"),
        ("continueAfterFailure = false", "if ready { app.launch() }"),
        ("app.launch()", "app.launch()\n/* hidden */"),
        ("app.launch()", "app.launch()\n// comment\rprepare()"),
        (
            "app.launch()",
            "app.launch()\napp.textFields[\"name\"].typeText(\"PrivateMarker\")",
        ),
        ("XCTAssertTrue(app.staticTexts[\"home\"].exists)", ""),
        ("XCTAssertTrue", "XCTAssertFalse"),
        (".exists", ".waitForExistence(timeout: budget)"),
        (".exists", ".waitForExistence(timeout: 601)"),
        (".exists", ".waitForExistence(timeout: 0)"),
        (".exists", ".waitForExistence(timeout: .5)"),
        (".exists", ".waitForExistence(timeout: 1.)"),
        (
            ".exists",
            ".waitForExistence(timeout: 3), \"PrivateMarker\"",
        ),
        ("doubleTap()", "press(forDuration: 0.0001)"),
        ("doubleTap()", "press(forDuration: 0.9999)"),
        ("doubleTap()", "press(forDuration: 60.001)"),
        ("doubleTap()", "press(forDuration: budget)"),
        ("doubleTap()", "tap(); configureApp()"),
        ("doubleTap()", "tap()\nXCTAssertEqual(value, 1)"),
        ("doubleTap()", "tap()\nif needWait {"),
    ] {
        suite.write("main.swift", &case.replace(from, to));
        suite.review("xcuitest", &["main.swift", "--overwrite"], 1);
        let report = suite.report();
        assert!(report.get("draft").is_none(), "{from} -> {to}: {report}");
        assert!(!report.to_string().contains("PrivateMarker"));
        assert!(!suite.0.join(OUTPUT).exists());
    }
}

const SWIFT_SUITE: &str = r#"import XCTest
@MainActor
final class HomeTests: XCTestCase {
    let app = XCUIApplication()
    override func setUpWithError() throws {
        continueAfterFailure = false
        app.launch()
        app.buttons["start"].tap()
    }
    func testOpen() {
        app.cells["note"].press(forDuration: 1.25)
        XCTAssertTrue(app.staticTexts["home"].exists)
        app.buttons["next"].doubleTap()
        XCTAssertTrue(app.buttons["done"].waitForExistence(timeout: 2))
    }
    @MainActor
    func testManual() {
        prepare()
        if ready {
            app.secureTextFields["key"].typeText("PrivateMarker")
            XCTAssertFalse(app.staticTexts["title"].exists)
        }
        for _ in 0...1 {
            app.buttons["retry"].tap()
        }
    }
    private func prepare() {
        XCTAssertFalse(app.buttons["expired"].exists)
    }
}
class OtherTests: XCTestCase {
    func testOpen() throws {
        let app = XCUIApplication(bundleIdentifier: "com.example.Notes")
        app.launch()
        XCTAssertTrue(app.buttons["open"].exists)
    }
}
"#;

#[test]
fn swift_reports_keep_shared_setup_and_separate_each_class_and_method() {
    let suite = Suite::new();
    suite.write("main.swift", SWIFT_SUITE);
    let run = |args: &[&str], code| {
        suite
            .review(
                "xcuitest",
                &[&["main.swift", "--json"], args].concat(),
                code,
            )
            .json()
    };
    let preview = run(&["--preview"], 1);
    assert_eq!(preview["complete"], false);
    assert!(!suite.0.join(".tether").exists());
    let tests = [
        "HomeTests.testOpen",
        "HomeTests.testManual",
        "OtherTests.testOpen",
    ];
    assert_eq!(preview["flows"].as_array().unwrap().len(), 3);
    for (index, test) in tests.iter().enumerate() {
        let row = &preview["flows"][index];
        assert_eq!(row["test"], *test);
        assert_eq!(row["hasDraft"] == true, index != 1);
        assert!(row["flow"].is_null() && row["report"].is_null());
    }
    let batch = || run(&["--resume", "--limit", "1"], 1);
    let path = |test: &str| format!(".tether/import/main.{test}.report.json");
    for current in 0..3 {
        let result = batch();
        for (index, test) in tests.iter().enumerate() {
            let row = &result["flows"][index];
            let action = match index.cmp(&current) {
                std::cmp::Ordering::Less => "unchanged",
                std::cmp::Ordering::Equal => "written",
                std::cmp::Ordering::Greater => "deferred",
            };
            assert_eq!(row["action"], action);
            assert_eq!(row["report"], json!((index <= current).then(|| path(test))));
            assert_eq!(suite.0.join(path(test)).exists(), index <= current);
        }
    }
    let reports = tests.map(|test| {
        let saved = suite.read(&path(test));
        assert!(!saved.contains("PrivateMarker"));
        let report: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(report["source"]["files"], json!(["main.swift"]));
        assert_eq!(report["source"]["test"], test);
        assert_eq!(report["complete"], false);
        assert_eq!(report["assertions"]["converted"], 0);
        report
    });
    let [home, manual, other] = &reports;
    assert_eq!(home["source"]["revisions"], other["source"]["revisions"]);
    assert_eq!(home["testLines"], json!([10]));
    assert_eq!(home["assertions"]["source"], 2);
    assert_eq!(
        home["draft"]["steps"],
        json!([
            "launch", {"tap":{"id":"start"}},
            {"long_press":{"target":{"id":"note"},"duration_ms":1250}},
            {"visible":{"id":"home"}}, {"double_tap":{"id":"next"}},
            {"visible":{"id":"done","within":2.0}}
        ])
    );
    assert_eq!(other["testLines"], json!([32]));
    assert_eq!(other["assertions"]["source"], 1);
    assert_eq!(
        other["draft"]["steps"],
        json!([
            {"launch":{"bundle_id":"com.example.Notes"}}, {"visible":{"id":"open"}}
        ])
    );
    assert_eq!(manual["testLines"], json!([17]));
    assert_eq!(manual["assertions"]["source"], 2);
    assert!(manual.get("draft").is_none());
    for (line, reason) in [
        (18, "unsupported-call"),
        (19, "conditional"),
        (20, "private-input"),
        (21, "unsupported-assertion"),
        (23, "loop"),
        (28, "unsupported-assertion"),
    ] {
        assert!(
            manual["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["origin"]["line"] == line
                    && item["reason"] == reason
                    && item["detail"].as_str().is_some_and(|d| !d.is_empty())),
            "{line} {manual}"
        );
    }
    assert!(!suite.0.join(".tether/flows").exists());
    // A missing checkpoint in the middle spends the budget on that test alone.
    fs::remove_file(suite.0.join(path(tests[1]))).unwrap();
    let recovered = batch();
    assert_eq!(recovered["flows"][0]["action"], "unchanged");
    assert_eq!(recovered["flows"][1]["action"], "written");
    assert_eq!(recovered["flows"][2]["action"], "unchanged");
    assert_eq!(
        serde_json::from_str::<Value>(&suite.read(&path(tests[1]))).unwrap(),
        *manual
    );
    let unchanged = suite.read(&path(tests[0]));
    suite.write("main.swift", &SWIFT_SUITE.replace("retry", "again"));
    run(&["--resume"], 2);
    assert_eq!(suite.read(&path(tests[0])), unchanged);
    run(&["--overwrite"], 1);
    assert_ne!(suite.read(&path(tests[0])), unchanged);
    suite.write(&path(tests[2]), "edited by hand");
    for option in ["--resume", "--overwrite"] {
        run(&[option], 2);
        assert_eq!(suite.read(&path(tests[2])), "edited by hand");
    }
}

#[test]
fn a_shared_setup_gap_blocks_only_the_tests_using_it() {
    let suite = Suite::new();
    suite.write(
        "main.swift",
        &SWIFT_SUITE.replace("continueAfterFailure = false", "prepare()"),
    );
    let result = suite
        .review("xcuitest", &["main.swift", "--json"], 1)
        .json();
    for i in 0..2 {
        let row = &result["flows"][i];
        assert!(row.get("hasDraft").is_none());
        let saved = suite.read(row["report"].as_str().unwrap());
        let report: Value = serde_json::from_str(&saved).unwrap();
        assert!(
            report["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["origin"]["line"] == 6 && item["reason"] == "unsupported-call")
        );
    }
    assert_eq!(result["flows"][2]["hasDraft"], true);
}

#[test]
fn swift_name_collisions_and_too_many_methods_fail_before_any_output() {
    let suite = Suite::new();
    let rejected = |args: &[&str]| {
        let run = suite.review("xcuitest", args, 2);
        assert!(!suite.0.join(".tether").exists());
        format!("{}{}", run.stdout, run.stderr)
    };
    suite.write("main.swift", &SWIFT_SUITE.replace("testManual", "testOPEN"));
    assert!(rejected(&["main.swift", "--preview"]).contains("collision"));
    assert!(rejected(&["main.swift", "--overwrite"]).contains("collision"));
    suite.write("main.swift", SWIFT_SUITE);
    suite.write("main.HomeTests.testOpen.swift", "func testFixture() {}");
    assert!(rejected(&[".", "--resume", "--limit", "1"]).contains("collision"));
    let tests: String = (0..501)
        .map(|n| format!("func testCase{n}() {{\n}}\n"))
        .collect();
    suite.write(
        "many.swift",
        &format!("import XCTest\nclass Cases: XCTestCase {{\n{tests}}}"),
    );
    assert!(rejected(&["many.swift", "--limit", "1"]).contains("500"));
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

#[test]
fn migration_flags_assertions_even_when_a_statement_also_types_private_input() {
    for (format, file, source) in [
        (
            "xcuitest",
            "main.swift",
            r#"app.textFields["amount"].typeText("PrivateMarker"); XCTAssertEqual(total, 12)"#,
        ),
        (
            "espresso",
            "main.kt",
            r#"onView(withId(R.id.pay)).perform(replaceText("PrivateMarker")).check(matches(isDisplayed()))"#,
        ),
        (
            "appium",
            "main.py",
            r#"driver.send_keys("PrivateMarker"); assert total == 12"#,
        ),
    ] {
        let suite = Suite::new();
        suite.write(file, source);
        suite.review(format, &[file, "--json"], 1);
        let report = suite.report();
        assert!(!report.to_string().contains("PrivateMarker"));
        assert_eq!(report["assertions"]["source"], 1, "{format}");
        assert_eq!(report["assertions"]["converted"], 0);
        for reason in ["private-input", "unsupported-assertion"] {
            assert!(
                report["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| item["reason"] == reason && item["origin"]["line"] == 1)
            );
        }
        assert!(!suite.0.join(OUTPUT).exists());
    }
}

#[test]
fn import_preview_and_bounded_resume_preserve_the_source_and_output_pair() {
    let s = Suite::new();
    let source = "appId: org.example.demo\n---\n- runFlow: nested/part.yaml\n";
    let part = "appId: org.example.demo\n---\n- assertVisible: Home\n";
    s.write("inputs/a.yaml", source);
    s.write("inputs/nested/part.yaml", part);
    s.write("inputs/b.yaml", part);
    let output = ".tether/flows/a.yaml";
    let report = ".tether/import/a.report.json";
    let summary = |args: &[&str], code| -> Value {
        serde_json::from_str(&s.import(args, code).stdout).unwrap()
    };
    let preview = summary(&["inputs", "--preview", "--json"], 0);
    assert_eq!(preview["flows"][0]["action"], "preview");
    assert_eq!(preview["flows"][0]["assertions"]["source"], 1);
    assert!(preview["flows"][0]["flow"].is_null());
    assert!(!s.0.join(".tether").exists());
    let batch = || summary(&["inputs", "--resume", "--limit", "1", "--json"], 1);
    let first = batch();
    assert_eq!(first["flows"][0]["action"], "written");
    assert_eq!(first["flows"][1]["action"], "deferred");
    assert!(!s.0.join(".tether/flows/b.yaml").exists());
    let original = s.read(output);
    let before = s.read(report);
    s.write(
        "inputs/nested/part.yaml",
        &format!("{part}# source revision changed\n"),
    );
    s.import(&["inputs", "--resume"], 2);
    assert!(!s.0.join(".tether/flows/b.yaml").exists());
    s.write("inputs/nested/part.yaml", part);
    let next = summary(&["inputs", "--resume", "--limit", "1", "--json"], 0);
    assert_eq!(next["flows"][0]["action"], "unchanged");
    assert_eq!(next["flows"][1]["action"], "written");
    assert_eq!(s.read(report), before);
    s.write(output, &format!("{original}# local edit\n"));
    s.import(&["inputs", "--resume"], 2);
    assert!(s.read(output).ends_with("# local edit\n"));
    for bad in [
        vec!["inputs", "--limit", "0"],
        vec!["inputs", "--limit", "501"],
        vec!["inputs", "--resume", "--overwrite"],
        vec!["inputs", "--limit", "2", "--overwrite"],
        vec!["inputs", "--preview", "--limit", "2"],
    ] {
        s.import(&bad, 2);
    }
}

#[test]
fn resuming_a_code_report_never_claims_replay_or_writes_yaml() {
    let s = Suite::new();
    s.write(
        "main.py",
        "driver.send_keys('PRIVATEINPUT')\nassert driver.ready\n",
    );
    for action in ["written", "unchanged"] {
        let result = s.review("appium", &["main.py", "--resume", "--json"], 1);
        let data: Value = serde_json::from_str(&result.stdout).unwrap();
        assert_eq!(data["flows"][0]["action"], action);
        assert_eq!(data["complete"], false);
        assert!(!s.read(REPORT).contains("PRIVATEINPUT"));
        assert!(!s.0.join(OUTPUT).exists());
    }
    s.write(
        "main.py",
        "driver.send_keys('CHANGED')\nassert driver.ready\n",
    );
    s.review("appium", &["main.py", "--resume"], 2);
}

#[test]
fn a_repair_can_stage_one_reviewable_test_but_cannot_omit_a_statement() {
    use std::os::unix::fs::PermissionsExt;
    for (format, path, body, expected) in [
        (
            "xcuitest",
            "main.swift",
            "func testHome() {\napp.buttons[\"next\"].tap()\nXCTAssertTrue(app.staticTexts[\"home\"].exists)\n}",
            true,
        ),
        (
            "espresso",
            "main.kt",
            "@Test fun home() {\nonView(withId(R.id.next)).perform(click())\nonView(withId(R.id.home)).check(matches(isDisplayed()))\n}",
            true,
        ),
        (
            "appium",
            "main.py",
            "def test_home():\n    driver.find_element(AppiumBy.ID, 'next').click()\n    assert driver.find_element(AppiumBy.ID, 'home').is_displayed()",
            true,
        ),
        (
            "appium",
            "main.py",
            "driver.back()\nassert driver.find_element(AppiumBy.ID, 'home').is_displayed()\nassert driver.balance == 12",
            false,
        ),
        (
            "appium",
            "main.py",
            "def test_home():\n    driver.back()\nassert driver.find_element(AppiumBy.ID, 'home').is_displayed()",
            false,
        ),
        (
            "espresso",
            "main.kt",
            "if (ready) {\nonView(withId(R.id.home)).check(matches(isDisplayed()))\n}",
            false,
        ),
        (
            "xcuitest",
            "main.swift",
            "func testA() {\napp.buttons[\"next\"].tap()\n}\nfunc testB() {\nXCTAssertTrue(app.staticTexts[\"home\"].exists)\n}",
            false,
        ),
        (
            "appium",
            "main.py",
            "driver.send_keys('private-input-value')\nassert driver.find_element(AppiumBy.ID, 'home').is_displayed()",
            false,
        ),
        ("appium", "main.py", "driver.back()", false),
    ] {
        let suite = Suite::new();
        suite.write(path, body);
        let exe = suite.0.join("review");
        let tail = if format == "appium" {
            ""
        } else {
            r#",{"item":5,"action":"stage"}"#
        };
        let decisions = format!(
            r#"{{"decisions":[{{"item":1,"action":"stage"}},{{"item":2,"action":"stage"}}{tail}]}}"#
        );
        suite.write(
            "review",
            &format!(
                r#"#!/bin/sh
IFS= read -r line
case "$line" in *home*|*next*|*private-input-value*|*main.*) exit 3 ;; esac
echo '{decisions}'
"#
            ),
        );
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let args = [
            path,
            "--repair-agent",
            exe.to_str().unwrap(),
            "--yes",
            "--resume",
        ];
        suite.review(format, &args, if expected { 1 } else { 2 });
        assert!(!suite.0.join(OUTPUT).exists());
        if expected {
            let report = suite.report();
            assert_eq!(report["complete"], false);
            assert_eq!(report["assertions"]["converted"], 0);
            assert_eq!(
                report["repair"]["draft"]["steps"],
                json!(["launch", {"tap":{"id":"next"}}, {"visible":{"id":"home"}}])
            );
            suite.write("review", "#!/bin/sh\nexit 1\n");
            suite.review(format, &args, 1);
            assert_eq!(suite.report(), report);
        } else {
            assert!(!suite.0.join(REPORT).exists());
        }
    }
}

#[test]
fn local_repair_requires_consent_and_preserves_every_gap_on_resume() {
    use std::os::unix::fs::PermissionsExt;
    let suite = Suite::new();
    suite.write("main.py", "assert driver.secret == 'must-never-leave'\n");
    let exe = suite.0.join("review");
    let script = exe.to_str().unwrap();
    suite.write(
        "review",
        r#"#!/bin/sh
set -eu
test -z "${TETHER_HUB_API_TOKEN:-}"
IFS= read -r line
case "$line" in *must-never-leave*|*main.py*|*driver.secret*) exit 3 ;; esac
case "$line" in *unsupported-assertion*) ;; *) exit 4 ;; esac
echo '{"decisions":[{"item":1,"action":"manual"},{"item":2,"action":"field_value"}]}'
"#,
    );
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
    let options = [
        "main.py",
        "--repair-agent",
        script,
        "--yes",
        "--resume",
        "--limit",
        "1",
        "--agent-timeout",
        "5",
    ];
    suite.review("appium", &options[..3], 2);
    assert!(!suite.0.join(REPORT).exists());
    let result = suite.review("appium", &options, 1);
    assert!(!result.stdout.contains("must-never-leave"));
    assert_eq!(
        suite.report()["repair"]["decisions"][1]["action"],
        "field_value"
    );
    assert_eq!(suite.report()["assertions"]["converted"], 0);
    assert_eq!(suite.report()["complete"], false);
    assert!(!suite.0.join(OUTPUT).exists());
    let before = suite.read(REPORT);
    suite.write("review", "#!/bin/sh\nexit 45\n");
    suite.review("appium", &options, 1);
    assert_eq!(suite.read(REPORT), before);
    suite.write("main.py", "assert driver.secret == 'changed'\n");
    suite.review("appium", &options, 2);
    assert_eq!(suite.read(REPORT), before);
}

#[test]
fn assistant_cannot_omit_a_gap_or_publish_its_own_text() {
    use std::os::unix::fs::PermissionsExt;
    let suite = Suite::new();
    suite.write("main.py", "assert driver.secret == 'hidden'\n");
    let exe = suite.0.join("review");
    let options = [
        "main.py",
        "--repair-agent",
        exe.to_str().unwrap(),
        "--yes",
        "--agent-timeout",
        "1",
    ];
    for script in [
        r#"echo '{"decisions":[{"item":1,"action":"manual"}]}'"#,
        r#"echo '{"decisions":[{"item":1,"action":"manual"},{"item":2,"action":"drop"}]}'"#,
        r#"echo '{"decisions":[{"item":1,"action":"manual"},{"item":2,"action":"capture","value":"hidden"}]}'"#,
        r#"echo hidden >&2; exit 1"#,
        "exec /bin/sleep 15",
    ] {
        suite.write("review", &format!("#!/bin/sh\n{script}\n"));
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let start = std::time::Instant::now();
        let result = suite.review("appium", &options, 2);
        assert!(start.elapsed().as_secs() < 8);
        assert!(!result.stderr.contains("hidden") && !result.stdout.contains("hidden"));
        assert!(!suite.0.join(REPORT).exists() && !suite.0.join(OUTPUT).exists());
    }
}

#[test]
fn interrupted_agent_batch_preserves_completed_reviews() {
    use std::os::unix::fs::PermissionsExt;
    let suite = Suite::new();
    suite.write("main.py", "assert driver.secret == 'hidden'\n");
    suite.write("next.py", "\nassert driver.secret == 'hidden'\n");
    let exe = suite.0.join("review");
    let options = [
        "main.py",
        "next.py",
        "--repair-agent",
        exe.to_str().unwrap(),
        "--yes",
        "--resume",
        "--limit",
        "2",
        "--agent-timeout",
        "8",
    ];
    let decision =
        r#"echo '{"decisions":[{"item":1,"action":"manual"},{"item":2,"action":"capture"}]}'"#;
    suite.write(
        "review",
        &format!(
            r#"#!/bin/sh
IFS= read -r line
case "$line" in
    *'"line":2'*) /bin/dd if=/dev/zero bs=1024 count=513 ;;
    *) {decision} ;;
esac
"#
        ),
    );
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
    let result = suite.review("appium", &options, 2);
    assert!(
        result.stderr.contains("Oversized repair response"),
        "{}",
        result.stderr
    );
    let before = suite.read(REPORT);
    let next = ".tether/import/next.report.json";
    assert!(!suite.0.join(next).exists());
    suite.write("review", &format!("#!/bin/sh\n{decision}\n"));
    suite.review("appium", &options, 1);
    assert_eq!(suite.read(REPORT), before);
    assert!(suite.read(next).contains("capture"));
}
