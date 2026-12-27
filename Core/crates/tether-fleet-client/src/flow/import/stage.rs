//! Only the local importer picks the operations of a proposal.
//! Verify every statement against the original file, including its test boundary.
use super::{MAX_STEPS, files};
use serde_json::{Value, json};
use std::path::Path;

fn declaration(line: &str, ext: &str) -> bool {
    let (prefix, suffix) = match ext {
        "py" => ("def test_", "():"),
        "swift" if line.ends_with(" throws {") => ("func test", "() throws {"),
        "swift" => ("func test", "() {"),
        "kt" => ("@Test fun ", "() {"),
        "java" => ("@Test public void ", "() {"),
        _ => return false,
    };
    line.strip_prefix(prefix)
        .and_then(|rest| rest.strip_suffix(suffix))
        .is_some_and(|name| {
            !name.is_empty()
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && (!matches!(ext, "kt" | "java") || !name.as_bytes()[0].is_ascii_digit())
        })
}

/// A complete test class can name its app without opening an Xcode project. Keep an explicit
/// bundle on the launch step so the flow parser refuses a build for a different app.
fn application(line: &str) -> Option<Value> {
    if line == "let app = XCUIApplication()" {
        return Some(json!("launch"));
    }
    let app = line
        .strip_prefix("let app = XCUIApplication(bundleIdentifier:")?
        .strip_suffix(')')?
        .trim()
        .strip_prefix('"')?
        .strip_suffix('"')?;
    super::exact_app_id(app).then(|| json!({"launch":{"bundle_id":app}}))
}

/// Recognize the whole file, one declaration or statement per line. Never extract a test
/// from a larger suite or ignore a fixture, a helper or a second launch.
pub(super) fn swift_case(text: &str, report: &Value) -> Option<Value> {
    // A bare carriage return may end a line comment in Swift before Rust sees a newline.
    if text.lines().any(|line| line.contains('\r')) {
        return None;
    }
    let mut lines = text
        .lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line.trim()))
        .filter(|(_, line)| !line.is_empty() && !line.starts_with("//"))
        .peekable();
    lines.next_if(|(_, line)| *line == "import XCTest")?;
    lines.next_if(|(_, line)| *line == "@MainActor");
    let (_, class) = lines.next()?;
    let name = class
        .strip_prefix("final ")
        .unwrap_or(class)
        .strip_prefix("class ")?
        .strip_suffix(": XCTestCase {")?;
    if !name.starts_with(|c: char| c.is_ascii_alphabetic())
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return None;
    }
    let property = lines.next_if(|(_, line)| line.starts_with("let app = "));
    let mut launched = false;
    if lines
        .next_if(|(_, line)| {
            matches!(
                *line,
                "override func setUp() {" | "override func setUpWithError() throws {"
            )
        })
        .is_some()
    {
        lines.next_if(|(_, line)| *line == "continueAfterFailure = false");
        launched =
            property.is_some() && lines.next_if(|(_, line)| *line == "app.launch()").is_some();
        lines.next_if(|(_, line)| *line == "}")?;
    }
    lines.next_if(|(_, line)| *line == "@MainActor");
    let (_, method) = lines.next()?;
    if !declaration(method, "swift") {
        return None;
    }
    let (_, app) = property.or_else(|| lines.next())?;
    let launch = application(app)?;
    if !launched {
        lines.next_if(|(_, line)| *line == "app.launch()")?;
    }
    let mut candidates = report["items"]
        .as_array()?
        .iter()
        .filter(|item| item["kind"] == "candidate");
    let mut steps = vec![launch];
    while let Some((line, _)) = lines.next_if(|(_, line)| *line != "}") {
        let candidate = candidates.next()?;
        if candidate["origin"]["line"] != line {
            return None;
        }
        steps.push(candidate["step"].clone());
    }
    lines.next_if(|(_, line)| *line == "}")?;
    lines.next_if(|(_, line)| *line == "}")?;
    if lines.next().is_some() || candidates.next().is_some() {
        return None;
    }
    proposal(report, Some("ios"), steps)
}

fn proposal(report: &Value, platform: Option<&str>, steps: Vec<Value>) -> Option<Value> {
    let checks = steps
        .iter()
        .filter(|step| step.get("visible").is_some())
        .count();
    if steps.len() > MAX_STEPS
        || checks == 0
        || report["assertions"]["source"] != checks
        || report["assertions"]["candidates"] != checks
    {
        return None;
    }
    Some(json!({
        "platform":platform,
        "steps":steps,
        "review":"Check setup, each selector ID and every assertion against the original. The first step launches the selected build. A visible check requires the element to be visible, including for an existence query."
    }))
}

pub(super) fn draft(report: &Value) -> Option<Value> {
    let platform = match report["source"]["format"].as_str()? {
        "appium" => None,
        "espresso" => Some("android"),
        "xcuitest" => Some("ios"),
        _ => return None,
    };
    let path = Path::new(report["source"]["files"][0].as_str()?);
    let ext = path.extension()?.to_str()?;
    let text = files::read(path)?;
    if report["source"]["revisions"][0] != files::checksum(text.as_bytes()) {
        return None;
    }
    if ext == "swift" && report.get("draft").is_some() {
        return swift_case(&text, report);
    }
    // Only accept one complete, straight-line body. Never infer an action
    // from a comment, a helper call, an assertion gap or a second test.
    let mut items = report["items"].as_array()?.iter();
    if items.next()?["reason"] != "needs-replay" {
        return None;
    }
    let mut lines = text
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .peekable();
    let (first_index, first) = *lines.peek()?;
    let wrapped = declaration(first.trim(), ext);
    let mut indent = None;
    let mut closed = false;
    let mut steps = vec![json!("launch")];
    for (index, line) in lines {
        if closed {
            return None;
        }
        let item = items.next()?;
        if item["origin"]["line"] != index + 1 {
            return None;
        }
        if item["kind"] != "candidate" {
            if !wrapped || item["command"] != "statement" || item["reason"] != "unsupported-code" {
                return None;
            }
            if index == first_index {
                if ext == "py" && first.starts_with(char::is_whitespace) {
                    return None;
                }
            } else if ext != "py" && line.trim() == "}" {
                closed = true;
            } else {
                return None;
            }
            continue;
        }
        if ext == "py" {
            let spaces = line.len() - line.trim_start_matches(' ').len();
            if line[spaces..].starts_with(char::is_whitespace)
                || (spaces > 0) != wrapped
                || spaces != *indent.get_or_insert(spaces)
            {
                return None;
            }
        }
        steps.push(item["step"].clone());
    }
    if items.next().is_some() || (wrapped && ext != "py" && !closed) {
        return None;
    }
    proposal(report, platform, steps)
}
