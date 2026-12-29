use super::{Converter, Failure, MAX_STEPS, Outcome, Paths, files, scope};
use serde_json::{Value, json};

const REVIEW: Failure = Failure(
    "needs-replay",
    "Review setup, test boundaries and assertions. Verify each test separately with flow capture before saving YAML.",
);
const UNKNOWN: Failure = Failure(
    "unsupported-code",
    "Review this statement locally, including any setup, conditions and helper calls.",
);
const INPUT: Failure = Failure(
    "private-input",
    "Input omitted. Use synthetic data and mark private fields during capture.",
);
const CHECK: Failure = Failure(
    "unsupported-assertion",
    "Recreate this check explicitly. Do not replace a value or state assertion with visibility.",
);

fn identifier<'source>(text: &'source str, prefix: &str) -> Option<&'source str> {
    let first = text.as_bytes().first()?;
    if !matches!(first, b'\'' | b'"') || text.len() < 3 || text.as_bytes().last() != Some(first) {
        return None;
    }
    let id = text[1..text.len() - 1].strip_prefix(prefix)?;
    ((1..=255).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-/".contains(&byte)))
    .then_some(id)
}

fn seconds(literal: &str) -> Option<f64> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let whole = match literal.split_once('.') {
        Some((whole, decimal)) if digits(decimal) => whole,
        _ => literal,
    };
    if !digits(whole) {
        return None;
    }
    let seconds: f64 = literal.parse().ok()?;
    (0.001..=600.0).contains(&seconds).then_some(seconds)
}

fn apple(line: &str) -> Option<Value> {
    let mut within = None;
    let mut press = None;
    let (query, action) = if let Some(assertion) = line
        .strip_prefix("XCTAssertTrue(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        if let Some(query) = assertion.strip_suffix(".exists") {
            (query, "visible")
        } else {
            let (query, timeout) = assertion
                .strip_suffix(')')?
                .split_once(".waitForExistence(timeout:")?;
            within = Some(seconds(timeout.trim())?);
            (query, "visible")
        }
    } else if let Some((query, duration)) =
        line.strip_suffix(')')?.split_once(".press(forDuration:")
    {
        let literal = duration.trim();
        let seconds = seconds(literal)?;
        if seconds > 60.0
            || literal
                .split_once('.')
                .is_some_and(|(_, part)| part.trim_end_matches('0').len() > 3)
        {
            return None;
        }
        press = Some((seconds * 1000.0).round() as u64);
        (query, "long_press")
    } else if let Some(query) = line.strip_suffix(".doubleTap()") {
        (query, "double_tap")
    } else {
        (line.strip_suffix(".tap()")?, "tap")
    };
    let (kind, literal) = query
        .strip_prefix("app.")?
        .strip_suffix(']')?
        .split_once('[')?;
    if !matches!(
        kind,
        "buttons"
            | "staticTexts"
            | "textFields"
            | "secureTextFields"
            | "switches"
            | "cells"
            | "otherElements"
    ) {
        return None;
    }
    if !literal.starts_with('"') {
        return None;
    }
    let mut selector = json!({"id":identifier(literal, "")?});
    if let Some(seconds) = within {
        selector["within"] = json!(seconds);
    }
    if let Some(ms) = press {
        selector = json!({"target":selector, "duration_ms":ms});
    }
    Some(json!({(action):selector}))
}

fn espresso(line: &str) -> Option<Value> {
    if line == "pressBack()" {
        return Some(json!("back"));
    }
    let (id, operation) = line
        .strip_prefix("onView(withId(R.id.")?
        .split_once(")).")?;
    if id.is_empty()
        || id.len() > 255
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return None;
    }
    let action = match operation {
        "perform(click())" => "tap",
        "perform(doubleClick())" => "double_tap",
        "check(matches(isDisplayed()))" => "visible",
        _ => return None,
    };
    Some(json!({(action):{"id":id}}))
}

fn appium(line: &str) -> Option<Value> {
    if matches!(line, "driver.back()" | "driver.navigate().back()") {
        return Some(json!("back"));
    }
    let (query, action) = if let Some(query) = line
        .strip_prefix("assert ")
        .and_then(|rest| rest.strip_suffix(".is_displayed()"))
    {
        (query, "visible")
    } else {
        (
            line.strip_prefix("await ")
                .unwrap_or(line)
                .strip_suffix(".click()")?,
            "tap",
        )
    };
    let id = if let Some(literal) = query
        .strip_prefix("driver.$(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        identifier(literal.trim(), "id=")?
    } else if let Some(literal) = query
        .strip_prefix("driver.find_element(AppiumBy.ID,")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        identifier(literal.trim(), "")?
    } else {
        let locator = query
            .strip_prefix("driver.findElement(")?
            .strip_suffix("))")?;
        identifier(
            locator
                .strip_prefix("AppiumBy.id(")
                .or_else(|| locator.strip_prefix("By.id("))?
                .trim(),
            "",
        )?
    };
    Some(json!({(action):{"id":id}}))
}

#[derive(Default)]
struct Blocks {
    depth: usize,
    quote: Option<&'static str>,
}

impl Blocks {
    fn skip(&mut self, mut text: &str, python: bool) -> bool {
        let mut block = self.depth > 0 || self.quote.is_some();
        while !text.is_empty() {
            if let Some(end) = self.quote {
                let Some((before, rest)) = text.split_once(end) else {
                    return true;
                };
                if before
                    .bytes()
                    .rev()
                    .take_while(|byte| *byte == b'\\')
                    .count()
                    % 2
                    == 1
                {
                    text = rest;
                    continue;
                }
                self.quote = None;
                text = rest;
            } else if !python && text.starts_with("/*") {
                block = true;
                self.depth += 1;
                text = &text[2..];
            } else if self.depth > 0 {
                if let Some(rest) = text.strip_prefix("*/") {
                    self.depth -= 1;
                    text = rest;
                } else {
                    text = &text[text.chars().next().unwrap().len_utf8()..];
                }
            } else if text.starts_with(if python { "#" } else { "//" }) {
                break;
            } else if let Some(start) = ["\"\"\"", "'''", "`"]
                .into_iter()
                .find(|start| text.starts_with(start))
            {
                block = true;
                self.quote = Some(start);
                text = &text[start.len()..];
            } else if let Some(quote @ ('\'' | '"')) = text.chars().next() {
                let mut chars = text[1..].chars();
                while let Some(character) = chars.next() {
                    if character == quote {
                        break;
                    }
                    if character == '\\' {
                        chars.next();
                    }
                }
                text = chars.as_str();
            } else {
                text = &text[text.chars().next().unwrap().len_utf8()..];
            }
        }
        block
    }
}

/// A helper or unsupported check can prevent a draft. Still honor the
/// explicit app before an agent gets the source or a device.
pub(super) fn swift_app_mismatch(source: &str, selected: &str) -> bool {
    let mut blocks = Blocks::default();
    source.lines().any(|raw| {
        let line = raw.trim().trim_end_matches(';').trim_end();
        !blocks.skip(line, false)
            && super::stage::swift_bundle(line).is_some_and(|id| id != selected)
    })
}

/// Preserve the full file revision for each test. Only its own lines and
/// the members shared by its class take part in the conversion.
pub(super) fn review(
    paths: Paths,
    format: &str,
    mut add: impl FnMut(Outcome) -> Result<(), String>,
) -> Result<(), String> {
    let source = files::read(&paths.source);
    let revision = source
        .as_deref()
        .map(|text| files::checksum(text.as_bytes()));
    if format == "xcuitest"
        && let Some(text) = source.as_deref()
        && !text.contains('\0')
        && let Some(suite) = scope::swift(text)
        && suite.tests.len() > 1
    {
        if suite.tests.len() > 500 {
            return Err("Import at most 500 flows at once.".into());
        }
        for test in &suite.tests {
            let selected = test.source(text, &suite);
            let mut outcome = scan(
                paths.method(&test.name)?,
                format,
                Some(&selected),
                revision.as_deref(),
            );
            let source = &mut outcome.report["source"];
            source["test"] = json!(test.name);
            source["line"] = json!(test.first);
            source["endLine"] = json!(test.last);
            add(outcome)?;
        }
        return Ok(());
    }
    add(scan(paths, format, source.as_deref(), revision.as_deref()))
}

fn swift_gap(statement: &str) -> Option<(&'static str, Failure)> {
    match statement
        .split(|c: char| c.is_whitespace() || c == '(')
        .next()?
    {
        "if" | "guard" | "switch" | "else" => Some((
            "branch",
            Failure(
                "conditional",
                "Review each branch separately and capture the intended path.",
            ),
        )),
        "for" | "while" | "repeat" => Some((
            "loop",
            Failure(
                "loop",
                "Check how many times this loop runs and recreate each required action.",
            ),
        )),
        _ if statement.ends_with(')')
            && !statement.contains('=')
            && statement != "app.launch()" =>
        {
            Some((
                "call",
                Failure(
                    "unsupported-call",
                    "Inspect this call locally and recreate its actions and checks before replay.",
                ),
            ))
        }
        _ => None,
    }
}

fn scan(paths: Paths, format: &str, source: Option<&str>, revision: Option<&str>) -> Outcome {
    let mut converter = Converter::default();
    converter.stack.push(paths.source.clone());
    converter.gap("suite", 1, REVIEW, "");
    let mut tests = Vec::new();
    let mut checks = 0;
    let mut blocks = Blocks::default();
    let python = paths
        .source
        .extension()
        .is_some_and(|extension| extension == "py");
    if source.is_none_or(|text| text.trim().is_empty() || text.contains('\0')) {
        converter.gap(
            "source",
            1,
            Failure(
                "unreadable",
                "Expected a nonempty UTF-8 source file of at most 1 MiB.",
            ),
            "",
        );
    } else if let Some(text) = source {
        for (offset, raw) in text.lines().enumerate() {
            if converter.stopped {
                break;
            }
            let line = offset + 1;
            let statement = raw.trim().trim_end_matches(';').trim_end();
            if statement.is_empty() {
                continue;
            }
            let inside = blocks.depth > 0 || blocks.quote.is_some();
            if blocks.skip(statement, python) {
                if inside && (blocks.depth > 0 || blocks.quote.is_some()) {
                    continue;
                }
                converter.gap("block", line, UNKNOWN, "");
                continue;
            }
            if statement.starts_with(if python { "#" } else { "//" }) {
                continue;
            }
            if statement.starts_with("func test")
                || statement.starts_with("@MainActor func test")
                || statement.starts_with("def test_")
                || statement.starts_with("@Test")
                || statement.starts_with("it(")
                || statement.starts_with("test(")
            {
                tests.push(line);
            }
            let step = match format {
                "xcuitest" => apple(statement),
                "espresso" => espresso(statement),
                "appium" => appium(statement),
                _ => None,
            };
            if let Some(step) = step {
                if converter.steps >= MAX_STEPS {
                    converter.stop(line);
                    break;
                }
                if step.get("visible").is_some() {
                    checks += 1;
                    converter.assertions += 1;
                }
                converter.steps += 1;
                converter.push(json!({"kind":"candidate", "step":step,"origin":converter.origin(line),
                    "detail":"Verify the target, platform ID and semantics on the device before replay."}));
            } else {
                // Input and assertions can share a line or a fluent chain.
                // Report both obligations without including the source text.
                let input = [
                    "typeText(",
                    "replaceText(",
                    "sendKeys(",
                    "send_keys(",
                    "setValue(",
                ]
                .iter()
                .any(|name| statement.contains(name));
                let assertion = [
                    "XCTAssert",
                    "assert",
                    ".check(",
                    "expect(",
                    "#expect(",
                    "XCTFail(",
                ]
                .iter()
                .any(|name| statement.contains(name));
                if input {
                    converter.gap("input", line, INPUT, "");
                }
                if assertion {
                    converter.assertions += 1;
                    converter.gap("assertion", line, CHECK, "");
                }
                if format == "xcuitest"
                    && let Some((command, failure)) = swift_gap(statement)
                    && (command != "call" || (!input && !assertion))
                {
                    converter.gap(command, line, failure, "");
                } else if !input && !assertion {
                    converter.gap("statement", line, UNKNOWN, "");
                }
            }
        }
    }
    if converter.stopped {
        tests.clear();
        checks = 0;
    }
    let files = vec![paths.source.clone()];
    let mut report = json!({"version":1,"source":{"format":format,"files":files,"revisions":[revision]},"complete":false,
        "testLines":tests,"assertions":{"source":converter.assertions,"converted":0,"candidates":checks,"estimated":true},"items":converter.items});
    if format == "xcuitest"
        && !converter.stopped
        && let Some(text) = source
        && let Some(draft) = super::stage::swift_case(text, &report)
    {
        report["draft"] = draft;
    }
    Outcome {
        paths,
        files,
        report,
        yaml: None,
        retained: false,
        action: super::Action::Preview,
    }
}
