use super::{HttpClient, Parsed, Run, metadata};
use crate::{devices::Row, flow::video::Clip};
use quick_xml::{Reader, XmlVersion, events::Event};
use rustix::fs::{Mode, OFlags, open};
use serde_json::{Value, json};
use std::{fs::File, io::Read};

const INVALID: &str = "Expected a complete UTF-8 JUnit report with 1 to 500 named test cases.";
const MAX_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug)]
struct Test {
    name: String,
    result: Value,
}

fn parse(xml: &str, messages: bool) -> Result<Vec<Test>, &'static str> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut stack = Vec::<String>::new();
    let mut tests = Vec::<Test>::new();
    let mut root = false;
    let mut suites = Vec::new();
    let mut outcomes = 0;
    loop {
        match reader.read_event().map_err(|_| INVALID)? {
            Event::Start(tag) => {
                let name = tag.local_name();
                let kind = name.as_ref();
                let parent = stack.last().map(String::as_str);
                if stack.len() >= 64 || kind.len() > 256 {
                    return Err(INVALID);
                }
                if parent.is_none() {
                    if root || !matches!(kind, "testsuites" | "testsuite") {
                        return Err(INVALID);
                    }
                    root = true;
                }
                let mut title = String::new();
                let mut class = String::new();
                let mut duration = 0;
                let mut message = None;
                let mut expected = [None; 4];
                for (index, attr) in tag.attributes().enumerate() {
                    if index >= 128 {
                        return Err(INVALID);
                    }
                    let attr = attr.map_err(|_| INVALID)?;
                    let value = attr
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|_| INVALID)?;
                    match (kind, attr.key.as_ref()) {
                        (
                            "testsuites" | "testsuite",
                            attr @ ("tests" | "failures" | "errors" | "skipped"),
                        ) => {
                            let slot = match attr {
                                "tests" => 0,
                                "failures" => 1,
                                "errors" => 2,
                                _ => 3,
                            };
                            expected[slot] = Some(value.parse::<usize>().map_err(|_| INVALID)?);
                        }
                        ("testcase", "status" | "result")
                            if !matches!(
                                value.as_ref(),
                                "run" | "completed" | "passed" | "success"
                            ) =>
                        {
                            return Err("Use JUnit child elements for failed and skipped tests.");
                        }
                        ("testcase", "name") => title = value.trim().to_owned(),
                        ("testcase", "classname") => class = value.trim().to_owned(),
                        ("testcase", "time") => {
                            let seconds = value.parse::<f64>().map_err(|_| INVALID)?;
                            if !(0.0..=9_007_199_254_740.0).contains(&seconds) {
                                return Err(INVALID);
                            }
                            duration = (seconds * 1000.0).round() as i64;
                        }
                        ("failure" | "error", "message")
                            if messages && !value.trim().is_empty() =>
                        {
                            message = Some(value.chars().take(4000).collect::<String>());
                        }
                        _ => {}
                    }
                }
                match kind {
                    "testsuites" | "testsuite"
                        if !matches!(parent, None | Some("testsuite" | "testsuites")) =>
                    {
                        return Err(INVALID);
                    }
                    "testsuites" | "testsuite" => suites.push((tests.len(), expected)),
                    "testcase" => {
                        if parent != Some("testsuite") || title.is_empty() || tests.len() == 500 {
                            return Err(INVALID);
                        }
                        let name = if class.is_empty() {
                            title
                        } else {
                            format!("{class} · {title}")
                        };
                        if name.len() > 500 || name.chars().any(char::is_control) {
                            return Err(INVALID);
                        }
                        outcomes = 0;
                        tests.push(Test {
                            name,
                            result: json!({"status":"passed","durationMs":duration,"steps":[]}),
                        });
                    }
                    "failure" | "error" | "skipped" => {
                        if parent != Some("testcase") {
                            return Err(INVALID);
                        }
                        let result = &mut tests.last_mut().ok_or(INVALID)?.result;
                        if outcomes > 0 && (kind == "skipped" || result["status"] == "skipped") {
                            return Err(INVALID);
                        }
                        outcomes += 1;
                        if kind == "skipped" {
                            result["status"] = json!("skipped");
                            result["skipReason"] = json!("Skipped by test runner");
                        } else if outcomes == 1
                            || (kind == "failure" && result["failureKind"] == "environment")
                        {
                            result["status"] = json!("failed");
                            result["failureKind"] = json!(if kind == "failure" {
                                "product"
                            } else {
                                "environment"
                            });
                            result["failureMessage"] = json!(
                                message
                                    .as_deref()
                                    .unwrap_or("See the original JUnit report.")
                            );
                        }
                    }
                    "rerunFailure" | "rerunError" | "flakyFailure" | "flakyError" => {
                        return Err("JUnit retry details are unsupported.");
                    }
                    _ => {}
                }
                stack.push(kind.to_owned());
            }
            Event::End(_) => {
                if matches!(
                    stack.pop().ok_or(INVALID)?.as_str(),
                    "testsuite" | "testsuites"
                ) {
                    let (start, expected) = suites.pop().ok_or(INVALID)?;
                    let cases = &tests[start..];
                    let count = |kind: &str| {
                        cases
                            .iter()
                            .filter(|test| test.result["failureKind"] == kind)
                            .count()
                    };
                    let actual = [
                        cases.len(),
                        count("product"),
                        count("environment"),
                        cases
                            .iter()
                            .filter(|case| case.result["status"] == "skipped")
                            .count(),
                    ];
                    if expected
                        .into_iter()
                        .zip(actual)
                        .any(|(want, got)| want.is_some_and(|n| n != got))
                    {
                        return Err("JUnit suite totals do not match the reported cases.");
                    }
                }
            }
            Event::DocType(_) => return Err(INVALID),
            Event::Text(text) if stack.is_empty() && !text.as_ref().trim().is_empty() => {
                return Err(INVALID);
            }
            Event::GeneralRef(_) | Event::CData(_) if stack.is_empty() => return Err(INVALID),
            Event::Eof if stack.is_empty() && !tests.is_empty() => return Ok(tests),
            Event::Eof => return Err(INVALID),
            _ => {}
        }
    }
}

/// Publish a finished report without opening a device or forwarding captured output.
pub fn import_junit(client: HttpClient, parsed: &Parsed, path: &str) -> Result<Value, String> {
    let tests = read(path, parsed.has("share-messages"))?;
    let mut body = metadata(parsed)?;
    body["flows"] = list(&tests);
    let run = Run::create(client, body, false).map_err(|(_, message)| message)?;
    publish(run, tests, None)
}

fn list(tests: &[Test]) -> Value {
    (tests.iter())
        .map(|test| json!({"name":test.name,"result":test.result}))
        .collect()
}

fn read(path: &str, messages: bool) -> Result<Vec<Test>, String> {
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let error = "Use a readable regular JUnit XML file up to 16 MiB.";
    let file = File::from(open(path, flags, Mode::empty()).map_err(|_| error)?);
    if !file.metadata().map_err(|_| error)?.is_file() {
        return Err(error.into());
    }
    let mut xml = String::new();
    if file
        .take(MAX_BYTES + 1)
        .read_to_string(&mut xml)
        .map_err(|_| error)? as u64
        > MAX_BYTES
    {
        return Err(error.into());
    }
    Ok(parse(&xml, messages)?)
}

pub(in crate::flow) struct Active(Run);

/// Reserve one report after proving locality, before boot or installation.
/// The command remains pending until its final device proof and Watch setup.
pub(in crate::flow) struct Preparation {
    request: Option<(HttpClient, Value)>,
    pending: Option<Run>,
    /// The device keeps nothing, so there is no run.
    unrecorded: bool,
}

impl Preparation {
    pub(in crate::flow) fn new(client: HttpClient, mut body: Value, junit: bool) -> Self {
        body["flows"] = json!([{"name":"External command"}]);
        if junit {
            body["deferredCases"] = json!(true);
        }
        Self {
            request: Some((client, body)),
            pending: None,
            unrecorded: false,
        }
    }

    /// For a command nothing of which reaches the hub.
    pub(in crate::flow) fn unrecorded() -> Self {
        Self {
            request: None,
            pending: None,
            unrecorded: true,
        }
    }

    pub(in crate::flow) fn reserve(&mut self) -> Result<(), &'static str> {
        if self.unrecorded {
            return Ok(());
        }
        if let Some((client, body)) = self.request.take() {
            let run = Run::create(client, body, false).map_err(|(_, error)| {
                diagnostic!("Report failed: {error}");
                "Cannot create the Fleet run. The command did not start."
            })?;
            diagnostic!("Preparing Fleet run {}", run.id);
            self.pending = Some(run);
        }
        self.pending
            .as_ref()
            .map(|_| ())
            .ok_or("Missing Fleet run.")
    }

    /// `code` is the status the program itself ends with.
    pub(in crate::flow) fn abort_pending(&mut self, code: i32, reason: &'static str) {
        if let Some(run) = self.pending.take() {
            let message =
                format!("{reason} The command did not start. Device cleanup is unconfirmed.");
            let result = run.post("finish", json!({
                "status":"aborted","exitCode":code,"failureKind":"environment","errorMessage":message
            }));
            diagnostic!("Fleet run {}: {message}", run.id);
            if result.is_err() {
                diagnostic!(
                    "Run closure was not confirmed. Check Runs after the reporting deadline."
                );
            }
        }
    }

    /// The run, once the hub knows its device; None for a command without one.
    pub(in crate::flow) fn begin(
        &mut self,
        row: &Row,
        watch: Option<&str>,
    ) -> Result<Option<Active>, String> {
        if self.unrecorded {
            return Ok(None);
        }
        // A failed device or start acknowledgement still leaves a pending
        // command. Keep the handle so abort_pending can close it after release.
        let run = self.pending.as_ref().ok_or("Missing Fleet run.")?;
        let mut device = json!({"sessionId":format!("{}-0",run.id),"deviceId":row.id,"platform":row.platform,"cold":row.is_shut_down()});
        if super::label(&row.name) && row.name.len() <= 200 {
            device["deviceName"] = json!(row.name);
        }
        if let Some(id) = watch {
            device["watchId"] = json!(id);
        }
        run.post("device", device.clone())?;
        run.post("flows/0/start", device)?;
        let run = self.pending.take().ok_or("Missing Fleet run.")?;
        diagnostic!("Started Fleet run {}", run.id);
        Ok(Some(Active(run)))
    }
}

pub(in crate::flow) struct CommandResult<'a> {
    pub signals: &'a crate::flow::fleet::Signals,
    pub row: &'a Row,
    pub code: i32,
    pub duration: u64,
    pub interruption: Option<String>,
    pub video: Option<Clip>,
}

impl CommandResult<'_> {
    fn guard(&self) -> super::UploadGuard {
        super::UploadGuard {
            run: self.signals.stop.clone(),
            ..Default::default()
        }
    }

    // A missing acknowledgement changes a successful command into a
    // reporting error. Keep a child failure or interruption as it was.
    pub(super) fn abort_code(&self) -> i32 {
        self.signals
            .code()
            .unwrap_or(if self.code == 0 { 2 } else { self.code })
    }
}

pub(in crate::flow) fn publish_command(
    Active(mut run): Active,
    parsed: &Parsed,
    mut command: CommandResult<'_>,
) -> Result<Value, String> {
    let guard = command.guard();
    if guard.stopped() && command.interruption.is_none() {
        command.interruption = Some("Run cancelled.".into());
    }
    let cases = if let Some(path) = parsed
        .value("junit")
        .filter(|_| command.interruption.is_none())
    {
        match read(path, parsed.has("share-messages")) {
            Ok(cases) => Some(cases),
            Err(message) => {
                diagnostic!("Cannot publish test cases: {message}");
                command.interruption = Some("External suite report unavailable.".into());
                None
            }
        }
    } else {
        None
    };
    let listed = cases.is_some();
    let mut tests = cases.unwrap_or_else(|| {
        let mut result = json!({"status":"passed","durationMs":command.duration,"steps":[]});
        if command.interruption.is_some() || command.code != 0 {
            result["status"] = json!("failed");
            result["failureKind"] = json!(if command.interruption.is_some() {
                "environment"
            } else {
                "product"
            });
            result["failureMessage"] = json!(if let Some(reason) = &command.interruption {
                reason.to_owned()
            } else {
                format!("Command exited with status {}.", command.code)
            });
        }
        vec![Test {
            name: "External command".into(),
            result,
        }]
    });
    add_device(&run, &mut tests, &command);
    if listed {
        run.cases(list(&tests), &guard)
            .map_err(|error| run.abort(&error, Some(&command)))?;
    }
    publish(run, tests, Some(command))
}

/// The case that owns the video of the whole command. Retention is based on it, so that a failing
/// suite is kept as long as a failure.
fn clip_index(tests: &[Test]) -> Option<usize> {
    let first = |status: &str| {
        tests
            .iter()
            .position(|test| test.result["status"] == status)
    };
    first("failed").or_else(|| first("passed"))
}

/// Adds what the results say of the command's device and its video.
fn add_device(run: &Run, tests: &mut [Test], command: &CommandResult<'_>) {
    let clip = clip_index(tests)
        .filter(|_| command.video.is_some() && !command.signals.stop.is_cancelled());
    for (index, test) in tests.iter_mut().enumerate() {
        let result = &mut test.result;
        result["platform"] = json!(command.row.platform);
        if super::label(&command.row.name) && command.row.name.len() <= 200 {
            result["deviceName"] = json!(command.row.name);
        }
        run.device(result, command.row);
        if clip == Some(index) {
            result["videoPending"] = json!(true);
            result["suiteRecording"] = json!(true);
        }
    }
}

fn publish(
    run: Run,
    tests: Vec<Test>,
    mut command: Option<CommandResult<'_>>,
) -> Result<Value, String> {
    let count = |status: &str| {
        (tests.iter())
            .filter(|test| test.result["status"] == status)
            .count()
    };
    let (failed, skipped) = (count("failed"), count("skipped"));
    if !run.results_stored {
        // Older hubs need the results separately. They may include test names
        // and shared messages. A synthetic interruption has no suite evidence
        // and can still report why the command stopped.
        let guard = command
            .as_ref()
            .filter(|cmd| cmd.interruption.is_none())
            .map(CommandResult::guard);
        for (index, test) in tests.iter().enumerate() {
            if guard.as_ref().is_some_and(super::UploadGuard::stopped) {
                break;
            }
            if let Err(error) = run.result_until(index, test.result.clone(), guard.as_ref()) {
                return Err(run.abort(&format!("case {}: {error}", index + 1), command.as_ref()));
            }
        }
    }
    let (status, exit) = if let Some(cmd) = command.as_mut() {
        let guard = cmd.guard();
        if let (Some(index), Some(video)) = (clip_index(&tests), cmd.video.take())
            && !guard.stopped()
            && let Err(error) = video.publish(&run.client, &run.id, index, &guard)
            && !guard.stopped()
        {
            diagnostic!(
                "Video upload failed for run {}. {}",
                run.id,
                crate::flow::video::warning(error)
            );
        }
        // A signal can arrive after release, during a result acknowledgement or transfer.
        if let Some(code) = cmd.signals.code() {
            ("aborted", code)
        } else if cmd.interruption.is_some() || skipped == tests.len() {
            ("aborted", cmd.abort_code())
        } else if cmd.code != 0 || failed > 0 {
            ("failed", cmd.code)
        } else {
            ("passed", 0)
        }
    } else if failed > 0 {
        ("failed", 1)
    } else if skipped == tests.len() {
        ("aborted", 2)
    } else {
        ("passed", 0)
    };
    let mut finish = json!({"status":status,"exitCode":exit});
    if let Some(reason) = command.as_ref().and_then(|cmd| cmd.interruption.as_ref()) {
        finish["errorMessage"] = json!(reason);
    }
    run.post("finish", finish)
        .map_err(|error| format!("Could not finish run {}: {error}", run.id))?;
    Ok(json!({"id":run.id,"status":status,"total":tests.len(),"failed":failed,"skipped":skipped}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_cases_keep_order_and_duplicate_names_without_captured_logs() {
        let xml = r#"<testsuites tests="4" failures="1" errors="1"><testsuite>
          <testcase classname="Ü" name="A &amp; B" time="0.0126"/>
          <testcase name="a"><skipped/></testcase>
          <testcase name="a"><error message="sensitive">private</error></testcase>
          <testsuite><testcase name="b"><failure message="not &lt;equal&gt;">private</failure>
          <system-out>private</system-out></testcase></testsuite></testsuite></testsuites>"#;
        let cases = parse(xml, false).unwrap();
        assert_eq!(cases[0].name, "Ü · A & B");
        assert_eq!(cases[0].result["durationMs"], 13);
        assert_eq!(cases[1].result["status"], "skipped");
        assert_eq!(cases[2].result["failureKind"], "environment");
        assert_eq!(cases[3].result["failureKind"], "product");
        assert!(!format!("{cases:?}").contains("sensitive"));
        let shared = parse(xml, true).unwrap();
        assert_eq!(shared[3].result["failureMessage"], "not <equal>");
        assert!(!format!("{shared:?}").contains("private"));
    }

    #[test]
    fn invalid_reports_never_become_successful_runs() {
        for item in [
            "<testcase/>",
            "<testcase name='a' time='-1'/>",
            "<testcase name='a' time='NaN'/>",
            "<testcase name='a' name='b'/>",
            "<testcase name='a'><skipped/><error/></testcase>",
            "<failure/>",
            "<testcase name='a'><flakyFailure/></testcase>",
            "<testcase name='a'>",
        ] {
            assert!(
                parse(
                    &format!("<testsuite><testcase name='ok'/>{item}</testsuite>"),
                    false
                )
                .is_err()
            );
        }
        for xml in [
            "<testsuite/>",
            "<testsuite skipped='1'><testcase name='a'/></testsuite>",
            "<testsuite><testcase name='a' status='failed'/></testsuite>",
            "<testsuite failures='1'><testcase name='ok'/></testsuite>",
            "<testsuite><testcase name='a'/>",
            "<!DOCTYPE testsuite><testsuite><testcase name='a'/></testsuite>",
            "<testsuite><testcase name='a'/></testsuite><testsuite/>",
        ] {
            assert!(parse(xml, false).is_err());
        }
    }

    #[test]
    fn case_limit_is_inclusive() {
        for n in [500, 501] {
            let cases = "<testcase name='ok'/>".repeat(n);
            assert_eq!(
                parse(&format!("<testsuite>{cases}</testsuite>"), false).is_ok(),
                n == 500
            );
        }
    }
}
