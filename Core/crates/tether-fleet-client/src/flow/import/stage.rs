//! A helper may ask for a proposal. Only the local importer picks operations.
//! Verify every statement against the original file, including its test boundary.
use super::{MAX_STEPS, files};
use serde_json::{Value, json};
use std::path::Path;

fn declaration(line: &str, ext: &str) -> bool {
    let (prefix, suffix) = match ext {
        "py" => ("def test_", "():"),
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
    let mut checks = 0;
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
        let step = &item["step"];
        if step.get("visible").is_some() {
            checks += 1;
        }
        steps.push(step.clone());
    }
    if items.next().is_some()
        || (wrapped && ext != "py" && !closed)
        || steps.len() > MAX_STEPS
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
