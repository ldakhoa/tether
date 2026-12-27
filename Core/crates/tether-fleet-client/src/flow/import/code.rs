use super::{Converter, Failure, MAX_STEPS, Outcome, Paths, files};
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

fn apple(line: &str) -> Option<Value> {
    let mut within = None;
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
            let literal = timeout.trim();
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            let whole = match literal.split_once('.') {
                Some((whole, decimal)) if digits(decimal) => whole,
                _ => literal,
            };
            if !digits(whole) {
                return None;
            }
            let seconds: f64 = literal.parse().ok()?;
            if !(0.001..=600.0).contains(&seconds) {
                return None;
            }
            within = Some(seconds);
            (query, "visible")
        }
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

pub(super) fn review(paths: Paths, format: &str) -> Outcome {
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
    let source = files::read(&paths.source);
    let revision = source
        .as_deref()
        .map(|text| files::checksum(text.as_bytes()));
    if source
        .as_ref()
        .is_none_or(|text| text.trim().is_empty() || text.contains('\0'))
    {
        converter.gap(
            "source",
            1,
            Failure(
                "unreadable",
                "Expected a nonempty UTF-8 source file of at most 1 MiB.",
            ),
            "",
        );
    } else if let Some(text) = &source {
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
                if !input && !assertion {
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
        && let Some(draft) = super::stage::swift_case(&text, &report)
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
