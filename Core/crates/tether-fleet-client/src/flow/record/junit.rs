use super::{HttpClient, Parsed, Run, metadata};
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
    let mut body = metadata(parsed)?;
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
    let tests = parse(&xml, parsed.has("share-messages"))?;
    body["flows"] = tests.iter().map(|test| json!({"name":test.name})).collect();
    let run = Run::create(client, body, false)?;
    let mut failed = 0;
    let mut skipped = 0usize;
    for (index, test) in tests.iter().enumerate() {
        if test.result["status"] == "failed" {
            failed += 1;
        }
        if test.result["status"] == "skipped" {
            skipped += 1;
        }
        if let Err(error) = run.result(index, test.result.clone()) {
            let abort = run.post(
                "finish",
                json!({"status":"aborted","exitCode":2,"failureKind":"environment"}),
            );
            let state = if abort.is_ok() {
                "aborted"
            } else {
                "could not be closed"
            };
            return Err(format!(
                "Run {} {state} at case {}: {error}",
                run.id,
                index + 1
            ));
        }
    }
    let (status, exit) = if failed > 0 {
        ("failed", 1)
    } else if skipped == tests.len() {
        ("aborted", 2)
    } else {
        ("passed", 0)
    };
    run.post("finish", json!({"status":status,"exitCode":exit}))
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
