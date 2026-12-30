use std::collections::VecDeque;
use std::sync::Mutex;

use async_trait::async_trait;
use tether_core::goal::{Conversation, ModelError, Piece};

use super::talk::{Result as Talked, screen_text, talk};
use super::*;

const APP: &str = "com.example.Notes";
const SOURCE: &str = "driver.get(\"https://example.com/start\")\nassert title == 'Home'\nfield.send_keys(PASSWORD)\n";
const COVER: &str = r#"{"step":{"visible":{"id":"home"}},"covers":[2]}"#;
const DONE: &str = r#"{"done":true}"#;
const RESTART: &str = r#"{"restart":true}"#;

struct Script {
    answers: Mutex<Option<VecDeque<String>>>,
    heard: Arc<Mutex<Vec<String>>>,
}

struct Scripted {
    answers: VecDeque<String>,
    heard: Arc<Mutex<Vec<String>>>,
    said: bool,
}

#[async_trait]
impl ModelStarter for Script {
    async fn start(&self, _: &ModelSetup) -> Result<Box<dyn Conversation>, ModelError> {
        Ok(Box::new(Scripted {
            answers: self.answers.lock().unwrap().take().expect("one start"),
            heard: self.heard.clone(),
            said: false,
        }))
    }
}

#[async_trait]
impl Conversation for Scripted {
    async fn send(&mut self, text: &str) -> Result<(), ModelError> {
        self.heard.lock().unwrap().push(text.into());
        self.said = false;
        Ok(())
    }

    async fn next(&mut self) -> Result<Piece, ModelError> {
        if self.said {
            return Ok(Piece::End);
        }
        self.said = true;
        match self.answers.pop_front().as_deref() {
            Some("silent") => std::future::pending().await,
            Some(text) => Ok(Piece::Text(text.into())),
            None => Err(ModelError::Turn("ended".into())),
        }
    }
}

struct Bench {
    runtime: tokio::runtime::Runtime,
    /// What each step of the model comes to; passed when none is left.
    results: VecDeque<Ran>,
    ran: Vec<String>,
    opened: usize,
    screen: String,
}

impl Stage for Bench {
    fn run(&mut self, flow: &Flow) -> Ran {
        let names: Vec<_> = flow.steps.iter().map(|step| step.name.as_str()).collect();
        if names == ["clear_state", "launch"] {
            self.opened += 1;
            return Ran::Passed;
        }
        self.ran.push(names.join(","));
        self.results.pop_front().unwrap_or(Ran::Passed)
    }

    fn screen(&mut self) -> Option<String> {
        Some(self.screen.clone())
    }

    fn wait<Output>(
        &mut self,
        deadline: Instant,
        future: impl Future<Output = Output>,
    ) -> Waited<Output> {
        self.runtime.block_on(async {
            tokio::time::timeout_at(deadline.into(), future)
                .await
                .map_or(Waited::Late, Waited::Ready)
        })
    }
}

struct Told {
    result: Talked,
    heard: Vec<String>,
    ran: Vec<String>,
    opened: usize,
}

fn tell(answers: &[&str], results: Vec<Ran>, secrets: &Bindings, limit: Duration) -> Told {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let starter = Script {
        answers: Mutex::new(Some(answers.iter().map(|text| (*text).into()).collect())),
        heard: heard.clone(),
    };
    let mut bench = Bench {
        runtime: tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
        results: results.into(),
        ran: Vec::new(),
        opened: 0,
        screen: json!({"screen":{"width":320,"height":480},"elements":[
            {"ref":"@1","role":"SecureTextField","identifier":"password","value":"typed value","secure":true,"enabled":true,"center":{"x":1,"y":1}},
            {"ref":"@2","role":"Text","label":"Hello \"hunter2\"","enabled":true,"center":{"x":1,"y":1}},
        ]})
        .to_string(),
    };
    let setup = ModelSetup {
        source: ModelSource::ClaudeCode,
        program: "/unused".into(),
        model: String::new(),
        effort: None,
        system: String::new(),
        home: "/unused".into(),
    };
    let task = Task {
        app: APP,
        head: "app_id: com.example.Notes\nsteps:\n",
        opening: &[json!("launch")],
        clean: &[json!("clear_state"), json!("launch")],
        assertions: &BTreeMap::from([(2, Some(json!({"visible":{"id":"home"}})))]),
        source: SOURCE,
        first: format!("{SOURCE}\nthe value hunter2\n"),
        secrets,
        deadline: Instant::now() + limit,
    };
    let result = talk(&task, &starter, &setup, &mut bench);
    Told {
        result,
        heard: heard.lock().unwrap().clone(),
        ran: bench.ran,
        opened: bench.opened,
    }
}

fn plain(answers: &[&str], results: Vec<Ran>) -> Told {
    tell(answers, results, &Bindings::new(), Duration::from_secs(60))
}

#[test]
fn a_step_that_is_refused_never_runs_and_says_why() {
    for (answer, why) in [
        (r#"{"step":{"tapp":{"id":"home"}}}"#, "Not accepted"),
        (
            r#"{"step":{"launch":"com.example.Other"}}"#,
            "does not match app_id",
        ),
        (
            r#"{"step":{"terminate":"com.example.Other"}}"#,
            "does not name that app",
        ),
        (r#"{"step":"clear_state"}"#, "not yours to write"),
        (
            r#"{"step":{"open_url":"https://example.net/start"}}"#,
            "does not name the host",
        ),
        (
            r#"{"step":{"open_url":"https://example.com.example.net/"}}"#,
            "does not name the host",
        ),
        (
            r#"{"step":{"tap":{"id":"home"}},"covers":[2]}"#,
            "checks nothing",
        ),
        (
            r#"{"step":{"type":{"secret":"OTHER"}}}"#,
            "no private variable",
        ),
        (DONE, "assertion lines 2"),
        (r#"{"drop":1,"reason":"x"}"#, "not one of the assertion"),
        (r#"{"undo":true}"#, "no step of yours"),
        (r#"{"drop":2}"#, "Not accepted"),
        (r#"{"step":"back","done":true}"#, "Not accepted"),
        ("I would tap the button.", "Not accepted"),
    ] {
        let told = plain(&[answer, COVER, DONE], Vec::new());
        assert_eq!(told.result.end, End::Done, "{answer}");
        assert_eq!(told.ran, ["visible"], "{answer}");
        assert!(told.heard[1].contains(why), "{answer}: {}", told.heard[1]);
    }
}

#[test]
fn the_flow_holds_what_passed_and_covers_count_on_checks_only() {
    let told = plain(
        &[
            "{\"step\":{\"open_url\":\"https://example.com/other\"}}\n{\"step\":{\"tap\":{\"id\":\"a\"}},\"covers\":[1]}",
            r#"{"step":{"tap":{"id":"b"}}}"#,
            r#"{"step":"back"}"#,
            r#"{"undo":true}"#,
            COVER,
            DONE,
        ],
        vec![
            Ran::Passed,
            Ran::Passed,
            Ran::Failed("no such element".into()),
        ],
    );
    assert_eq!(told.result.end, End::Done);
    assert_eq!(told.result.covered, BTreeSet::from([2]));
    assert_eq!(told.result.turns, 6);
    assert_eq!(
        json!(told.result.steps),
        json!([
            "launch",
            {"open_url":"https://example.com/other"},
            {"tap":{"id":"a"}},
            {"visible":{"id":"home"}}
        ])
    );
    assert!(told.heard[2].contains("no such element"));
}

#[test]
fn an_unknown_outcome_allows_only_a_restart_and_there_are_three() {
    let tap = r#"{"step":{"tap":{"id":"a"}}}"#;
    let told = plain(&[tap, tap, RESTART, COVER, DONE], vec![Ran::Unknown]);
    assert_eq!(told.result.end, End::Done);
    assert_eq!(told.ran, ["tap", "visible"]);
    assert_eq!(told.opened, 2);

    let told = plain(
        &[RESTART, RESTART, RESTART, RESTART, COVER, DONE],
        Vec::new(),
    );
    assert!(told.heard[4].contains("No restart is left"));
    assert_eq!((told.result.end, told.opened), (End::Done, 4));

    let told = plain(&[RESTART, RESTART, RESTART, tap], vec![Ran::Unknown]);
    assert_eq!(told.result.end, End::Unknown);
}

#[test]
fn a_model_that_does_not_answer_as_asked_ends_the_unit() {
    let long = format!("{}{COVER}", " ".repeat(70 * 1024));
    for answers in [
        &["prose", "more prose"][..],
        &[&long, "prose"],
        // The program ended.
        &[],
    ] {
        assert_eq!(plain(answers, Vec::new()).result.end, End::Model);
    }
    let told = tell(
        &["silent"],
        Vec::new(),
        &Bindings::new(),
        Duration::from_millis(200),
    );
    assert_eq!(told.result.end, End::TimedOut);
    let back = vec![r#"{"undo":true}"#; talk::MAX_TURNS + 1];
    let told = plain(&back, Vec::new());
    assert_eq!(
        (told.result.end, told.result.turns),
        (End::Turns, talk::MAX_TURNS)
    );
    assert_eq!(
        plain(&[r#"{"stop":"needs an account"}"#], Vec::new())
            .result
            .end,
        End::Asked
    );
}

#[test]
fn a_missing_secret_ends_the_unit_unless_it_was_the_last_thing() {
    let secret = r#"{"step":{"type":{"secret":"PASSWORD"}}}"#;
    let told = plain(&[COVER, secret, DONE], Vec::new());
    assert_eq!(told.result.end, End::NeedsSecret("PASSWORD".into()));
    assert_eq!(told.result.steps.len(), 3);
    assert_eq!(told.ran, ["visible"]);
    let told = plain(&[secret, COVER], Vec::new());
    assert_eq!(told.result.end, End::StoppedForSecret("PASSWORD".into()));
}

#[test]
fn private_values_never_reach_the_model() {
    let secrets = Bindings::from([("PASSWORD".into(), "hunter2".into())]);
    let told = tell(
        &[
            r#"{"step":{"type":"hunter2"}}"#,
            r#"{"step":{"type":{"secret":"PASSWORD"}}}"#,
            COVER,
            DONE,
        ],
        Vec::new(),
        &secrets,
        Duration::from_secs(60),
    );
    assert_eq!(told.result.end, End::Done);
    assert_eq!(told.ran, ["type", "visible"]);
    for text in &told.heard {
        assert!(!text.contains("hunter2") && !text.contains("typed value"));
        assert!(text.contains("[secret PASSWORD]") && text.contains("[hidden]"));
    }
}

#[test]
fn a_large_screen_is_cut_and_an_unreadable_one_is_not_sent() {
    let elements: Vec<_> = (0..2_000)
        .map(|number| json!({"ref":format!("@{number}"),"role":"Text","label":"row","enabled":true,"center":{"x":1,"y":1}}))
        .collect();
    let tree = json!({"screen":{"width":320,"height":480},"elements":elements}).to_string();
    let text = screen_text(Some(&tree), &Bindings::new());
    assert!(text.len() < 33 * 1024 && text.contains("left out"));
    let text = screen_text(Some("private text"), &Bindings::new());
    assert!(!text.contains("private text"));
}

/// The tests of `source`, whose first lines are at `starts`.
fn split(name: &str, source: &str, starts: &[usize]) -> Option<Vec<(String, usize, usize)>> {
    units::tests(&json!({"testLines":starts}), source, Path::new(name))
}

fn test(name: &str, first: usize, last: usize) -> (String, usize, usize) {
    (name.into(), first, last)
}

#[test]
fn tests_are_split_only_where_their_ends_are_certain() {
    let python = "class TestNotes:\n    def test_one(self,\n        driver\n    ):\n        assert a\n\n        # note\n        assert b\n    def test_two(self):\n        assert c\n";
    assert_eq!(
        split("notes.py", python, &[2, 9]),
        Some(vec![test("test_one", 2, 8), test("test_two", 9, 10)])
    );
    let swift = "class NotesTests {\n  func testOne() {\n    tap(\"}\") // }\n    /* } */\n  }\n  func testTwo()\n  {\n    check()\n  }\n}\n";
    assert_eq!(
        split("Notes.swift", swift, &[2, 6]),
        Some(vec![test("testOne", 2, 5), test("testTwo", 6, 9)])
    );
    // The annotation and the function name one test.
    let kotlin = "@Test\nfun one() {\n  check()\n}\n@Test fun two() {\n  check()\n}\n";
    assert_eq!(
        split("Notes.kt", kotlin, &[1, 5]),
        Some(vec![test("one", 1, 4), test("two", 5, 7)])
    );
    let script =
        "it('opens a note', async () => {\n  check()\n})\nit('Opens A Note', () => {\n})\n";
    assert_eq!(
        split("notes.js", script, &[1]),
        Some(vec![test("opens-a-note", 1, 3)])
    );
    // Two tests that would share a file name, a block that never closes, a string that does not end.
    assert_eq!(split("notes.js", script, &[1, 4]), None);
    assert_eq!(split("a.swift", "func testOne() {\n", &[1]), None);
    assert_eq!(split("a.swift", "func testOne() { \"\n}\n", &[1]), None);
}

/// A shell script that can be started.
fn executable(folder: &Path, script: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = folder.join("agent");
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path
}

#[test]
fn a_program_reads_and_writes_one_line_per_turn_and_its_end_is_an_error() {
    let folder = tempfile::tempdir().unwrap();
    let heard = folder.path().join("heard");
    let path = executable(
        folder.path(),
        &format!(
            "IFS= read -r one\nprintf '%s\\n' \"$one\" > '{}'\necho '{DONE}'\nIFS= read -r two",
            heard.display()
        ),
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let setup = ModelSetup {
            source: ModelSource::ClaudeCode,
            program: path.clone(),
            model: String::new(),
            effort: None,
            system: "rules".into(),
            home: folder.path().join("home"),
        };
        let mut conversation = program::Lines(path).start(&setup).await.unwrap();
        conversation.send("line one\nline two").await.unwrap();
        assert!(matches!(conversation.next().await, Ok(Piece::Text(text)) if text.trim() == DONE));
        assert!(matches!(conversation.next().await, Ok(Piece::End)));
        // Writing may still work while the program ends. Reading then says so.
        let ended = match conversation.send("more").await {
            Ok(()) => conversation.next().await.is_err(),
            Err(_) => true,
        };
        assert!(ended);
    });
    let heard: Value = serde_json::from_str(&std::fs::read_to_string(heard).unwrap()).unwrap();
    assert_eq!(
        heard,
        json!({"version":1,"system":"rules","message":"line one\nline two"})
    );
}

#[test]
fn swift_initializers_bind_only_executable_app_selections() {
    use super::super::code::swift_app_mismatch;
    let matching = r#"
        // let app = XCUIApplication(bundleIdentifier: "com.example.Other")
        /* XCUIApplication(bundleIdentifier: "com.example.Other") */
        let note = "XCUIApplication(bundleIdentifier: \"com.example.Other\")"
        let defaultApp = XCUIApplication()
        let defaultViaInit = XCUIApplication.init()
        var typed: XCUIApplication!
        typed = .init()
        typed = .init(bundleIdentifier: "com.example.Notes")
        typed = .init(
            bundleIdentifier: "com.example.Notes")
        unrelated = .init(other: "something")
        // typed = .init(bundleIdentifier: "com.example.Other")
        let notes: XCUIApplication = .init(bundleIdentifier: "com.example.Notes")
        let again: XCUIApplication = XCUIApplication()
        launch(app: XCUIApplication(bundleIdentifier: "com.example.Notes"))
        let explicit = XCUIApplication . init (bundleIdentifier: "com.example.Notes")
        private let app = XCUIApplication(bundleIdentifier: "com.example.Notes") // selected
    "#;
    assert!(!swift_app_mismatch(matching, APP));
    for other in [
        r#"let other = XCUIApplication ( bundleIdentifier : "com.example.Other" )"#,
        r#"let app = XCUIApplication(bundleIdentifier: "com.example.Other") /* active */"#,
        r#"let app = XCUIApplication.init(bundleIdentifier: "com.example.Other")"#,
        r#"typed = .init(bundleIdentifier: "com.example.Other")"#,
        r#"typed = .init(
            bundleIdentifier: "com.example.Other")"#,
        "typed = .init(bundleIdentifier: unknown)",
        r#"let app: XCUIApplication = .init(bundleIdentifier: "com.example.Other")"#,
        r#"launch(app: XCUIApplication(bundleIdentifier: "com.example.Other"))"#,
        r#"let app: XCUIApplication = XCUIApplicationAlias(bundleIdentifier: "com.example.Other")"#,
        r#"let app = XCUIApplication . init (bundleIdentifier: "com.example.Other")"#,
        r#"let app = XCUIApplication /* annotated */ (bundleIdentifier: "com.example.Other")"#,
        r#"let app = XCUIApplication.init /* annotated */ (bundleIdentifier: "com.example.Other")"#,
        r#"let app = XCUIApplication
            .init(bundleIdentifier: "com.example.Other")"#,
        "let app = XCUIApplication(bundleIdentifier: unknown)",
        "let app = XCUIApplication(\n    bundleIdentifier: other)",
    ] {
        assert!(
            swift_app_mismatch(&format!("{matching}\n{other}"), APP),
            "{other}"
        );
    }
}

#[test]
fn a_disabled_swift_method_does_not_block_an_independent_sibling() {
    let temp = tempfile::tempdir_in(".").unwrap();
    let base = Path::new(temp.path().file_name().unwrap());
    let paths = files::Paths {
        source: base.join("Notes.swift"),
        flow: base.join("Notes.yaml"),
        report: base.join("Notes.report.json"),
    };
    std::fs::write(
        &paths.source,
        r#"import XCTest
class Notes: XCTestCase {
    let app = XCUIApplication()
    override func setUp() {
        app.launch()
        XCTAssertTrue(app.buttons["home"].exists)
    }
    func testIgnored() {
        /* disabled */ if ready {
            XCTAssertTrue(app.buttons["missing"].exists)
        }
    }
    func testVisible() {
        // try XCTSkipIf(true)
        XCTAssertTrue(app.buttons["open"].exists)
    }
}
"#,
    )
    .unwrap();
    let mut cases = Vec::new();
    super::super::code::review(paths, "xcuitest", |outcome| {
        let mut units = units::units(&outcome).unwrap();
        assert_eq!(units.len(), 1);
        cases.push((units.pop().unwrap(), outcome.report["draft"].is_object()));
        Ok(())
    })
    .unwrap();
    let [(ignored, false), (visible, true)] = cases.as_slice() else {
        panic!("expected one stopped method and one draft");
    };
    assert!(ignored.manual);
    assert!(!visible.manual);
    assert_eq!(visible.test, "Notes.testVisible");
    assert_eq!(
        visible.assertions.keys().copied().collect::<Vec<_>>(),
        [6, 15]
    );
    assert!(!visible.source.contains("missing"));
}

#[test]
fn swift_checks_must_be_executable_and_have_distinct_origins() {
    let temp = tempfile::tempdir_in(".").unwrap();
    let base = Path::new(temp.path().file_name().unwrap());
    let paths = files::Paths {
        source: base.join("Notes.swift"),
        flow: base.join("Notes.yaml"),
        report: base.join("Notes.report.json"),
    };
    std::fs::write(
        &paths.source,
        r#"import XCTest
class Notes: XCTestCase {
    let app = XCUIApplication()
    func testExample() {
        let sample = "XCTAssertTrue(value)"
    }
    func testComment() {
        app.launch() // XCTAssertTrue(value)
    }
    func testCombined() {
        XCTAssertTrue(first); XCTAssertTrue(second)
    }
    func testReal() {
        XCTAssertEqual(label, "XCTAssertEqual(a, b)") // XCTAssertTrue(false)
    }
    func testUnwrap() throws {
        _ = try XCTUnwrap(result)
    }
}
"#,
    )
    .unwrap();
    let mut cases = Vec::new();
    super::super::code::review(paths, "xcuitest", |outcome| {
        let mut units = units::units(&outcome).unwrap();
        assert_eq!(units.len(), 1);
        let unit = units.pop().unwrap();
        cases.push((
            unit.test,
            unit.manual,
            outcome.report["assertions"]["source"].as_u64().unwrap(),
        ));
        Ok(())
    })
    .unwrap();
    assert_eq!(
        cases,
        [
            ("Notes.testExample".to_owned(), true, 0),
            ("Notes.testComment".to_owned(), true, 0),
            ("Notes.testCombined".to_owned(), true, 2),
            ("Notes.testReal".to_owned(), false, 1),
            ("Notes.testUnwrap".to_owned(), false, 1),
        ]
    );
}

#[test]
fn swift_extended_strings_cannot_create_or_conceal_source_checks() {
    let temp = tempfile::tempdir_in(".").unwrap();
    let base = Path::new(temp.path().file_name().unwrap());
    for (statement, expected) in [
        (r#"_ = "Current selection \(provider.current())""#, 0),
        (r###"_ = #"tag " XCTAssertTrue(false) " text"#"###, 0),
        (
            r###"_ = ##"tag " // "##; XCTAssertFalse(app.buttons["error"].exists)"###,
            1,
        ),
        (
            r###"_ = #"tag " /* "#; XCTAssertFalse(app.buttons["error"].exists)"###,
            1,
        ),
    ] {
        let paths = files::Paths {
            source: base.join("Notes.swift"),
            flow: base.join("Notes.yaml"),
            report: base.join("Notes.report.json"),
        };
        std::fs::write(
            &paths.source,
            format!(
                r#"import XCTest
class Notes: XCTestCase {{
    let app = XCUIApplication()
    func testExample() {{
        app.launch()
        XCTAssertTrue(app.buttons["home"].exists)
        {statement}
    }}
}}
"#
            ),
        )
        .unwrap();
        let mut seen = 0;
        super::super::code::review(paths, "xcuitest", |outcome| {
            let units = units::units(&outcome).unwrap();
            assert_eq!(units.len(), 1);
            assert!(units[0].manual, "{statement}");
            assert_eq!(
                outcome.report["assertions"]["source"],
                1 + expected,
                "{statement}"
            );
            seen += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, 1);
    }
}
