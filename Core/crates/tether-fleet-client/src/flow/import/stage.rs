//! Only the local importer picks the operations of a proposal.
//! Verify every statement against the original file, including its test boundary.
use super::{MAX_STEPS, files, scope};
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

/// A literal bundle constrains even a test that needs manual steps.
pub(super) fn swift_bundle(arguments: &str) -> Option<&str> {
    let app = arguments
        .strip_prefix("bundleIdentifier")?
        .trim_start()
        .strip_prefix(':')?
        .trim()
        .strip_prefix('"')?
        .strip_suffix('"')?;
    super::exact_app_id(app).then_some(app)
}

fn application(line: &str) -> Option<Value> {
    let constructor = if let Some(value) = line.strip_prefix("let app: XCUIApplication = ") {
        value
            .strip_prefix(".init")
            .or_else(|| value.strip_prefix("XCUIApplication"))?
    } else {
        line.strip_prefix("let app = XCUIApplication")?
    };
    let arguments = constructor.strip_prefix('(')?.strip_suffix(')')?.trim();
    if arguments.is_empty() {
        return Some(json!("launch"));
    }
    swift_bundle(arguments).map(|app| json!({"launch":{"bundle_id":app}}))
}

/// Recognize the entire selected case, one declaration or statement per line.
/// Include every fixture and body statement, and require exactly one launch.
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
    scope::class_name(class)?;
    let mut candidates = report["items"]
        .as_array()?
        .iter()
        .filter(|item| item["kind"] == "candidate");
    let mut next_step = |line| {
        let candidate = candidates.next()?;
        (candidate["origin"]["line"] == line).then(|| candidate["step"].clone())
    };
    let mut steps = Vec::new();
    let property = lines.next_if(|(_, line)| application(line).is_some());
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
        if launched {
            while let Some((line, _)) = lines.next_if(|(_, line)| *line != "}") {
                steps.push(next_step(line)?);
            }
        }
        lines.next_if(|(_, line)| *line == "}")?;
    }
    lines.next_if(|(_, line)| *line == "@MainActor");
    let (_, method) = lines.next()?;
    if !declaration(
        method.strip_prefix("@MainActor ").unwrap_or(method),
        "swift",
    ) {
        return None;
    }
    let (_, app) = property.or_else(|| lines.next())?;
    let launch = application(app)?;
    if !launched {
        lines.next_if(|(_, line)| *line == "app.launch()")?;
    }
    let body = steps.len();
    while let Some((line, _)) = lines.next_if(|(_, line)| *line != "}") {
        steps.push(next_step(line)?);
    }
    if !steps[body..]
        .iter()
        .any(|step| step.get("visible").is_some())
    {
        return None;
    }
    steps.insert(0, launch);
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
    if ext == "swift" && report["source"]["test"].is_string() {
        return swift_case(&scope::selected(&text, report)?, report);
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
