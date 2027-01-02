//! What is worked out in one go: a flow with gaps, or one test of a source file.
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use serde_json::{Value, json};

use super::super::{FORMAT, Outcome, files, scope};
use scope::{depths, ending};

/// The most source text given to a model at once.
pub(super) const MAX_SOURCE: usize = 128 * 1024;

const CHECKS: [&str; 4] = [
    "assertVisible",
    "assertNotVisible",
    "assertTrue",
    "extendedWaitUntil",
];

/// A source line and its literal checking step. A gap has no step that an agent
/// can claim to have verified on its own.
pub(super) type Assertions = BTreeMap<usize, Option<Value>>;

/// A program may write the converter's 1.0 second deadline as the JSON integer 1.
pub(super) fn normalize_timeout(step: &mut Value) {
    if let Some(timeout) = step.pointer_mut("/visible/within")
        && let Some(seconds) = timeout.as_f64()
    {
        *timeout = json!(seconds);
    }
}

pub(super) struct Unit {
    /// The test's name, or empty for a whole file.
    pub test: String,
    /// The first and last source line of the test. `None` for a whole file.
    pub lines: Option<(usize, usize)>,
    /// All source text, the main file first. Line numbers run on through the files.
    pub source: String,
    files: Vec<(PathBuf, usize)>,
    pub assertions: Assertions,
    pub manual: bool,
    pub converted: Vec<(usize, Value)>,
    /// The original clears the app's data before it starts.
    pub starts_clean: bool,
    pub flow: PathBuf,
    pub candidate: PathBuf,
}

impl Unit {
    /// A source line as people know it: its number in the main file, else with the file's name.
    pub fn place(&self, line: usize) -> Value {
        let (index, (file, before)) = self
            .files
            .iter()
            .enumerate()
            .rev()
            .find(|(_, (_, before))| line > *before)
            .unwrap_or((0, &self.files[0]));
        if index == 0 {
            json!(line)
        } else {
            json!(format!("{}:{}", file.display(), line - before))
        }
    }

    pub fn places<'a>(&self, lines: impl IntoIterator<Item = &'a usize>) -> Vec<Value> {
        lines.into_iter().map(|line| self.place(*line)).collect()
    }
}

/// The units of one source. `None` when a file cannot be read any more.
pub(super) fn units(outcome: &Outcome) -> Option<Vec<Unit>> {
    let mut source = String::new();
    let mut lines = 0;
    let mut starts = Vec::new();
    for (index, file) in outcome.files.iter().enumerate() {
        let read = files::read(file);
        let revision = read.as_deref().map(|text| files::checksum(text.as_bytes()));
        if outcome.report["source"]["revisions"][index] != json!(revision) {
            return None;
        }
        // A subflow that is missing is a gap of the report. Its place stays, without text.
        let text = match read {
            Some(text) => text,
            None if starts.is_empty() => return None,
            None => String::new(),
        };
        let text = if outcome.report["source"]["test"].is_string() {
            scope::selected(&text, &outcome.report)?
        } else {
            text
        };
        starts.push((file.clone(), lines));
        lines += text.lines().count();
        source.push_str(&text);
        if !text.is_empty() && !text.ends_with('\n') {
            source.push('\n');
        }
    }
    let number = |item: &Value| {
        let line = item["origin"]["line"].as_u64()? as usize;
        let file = item["origin"]["file"].as_str()?;
        let (_, before) = starts
            .iter()
            .find(|(path, _)| path.to_str() == Some(file))?;
        Some(before + line)
    };
    let items = outcome.report["items"].as_array()?;
    let mut assertions = Assertions::new();
    let mut manual = Vec::new();
    let mut converted = Vec::new();
    let mut starts_clean = false;
    let yaml = outcome.report["source"]["format"] == FORMAT;
    let swift = outcome.report["source"]["format"] == "xcuitest";
    for item in items {
        let step = &item["step"];
        let checks = ["visible", "absent", "field_value"]
            .iter()
            .any(|name| step.get(name).is_some())
            || item["kind"] == "gap"
                && item["command"]
                    .as_str()
                    .is_some_and(|name| name == "assertion" || CHECKS.contains(&name));
        let Some(line) = number(item) else { continue };
        if checks && assertions.insert(line, item.get("step").cloned()).is_some() {
            // A single line cannot identify two checks, including a repeated subflow.
            manual.push(line);
        }
        if matches!(
            item["reason"].as_str(),
            Some("conditional" | "loop" | "unreadable")
        ) || (swift && item["command"] == "block")
        {
            manual.push(line);
        }
        if yaml && item["kind"] == "step" {
            starts_clean |= step == "clear_state" || step.get("clear_state").is_some();
            converted.push((line, step.clone()));
        }
    }
    if yaml {
        // The converter gives a condition or a loop as one gap. The checks inside it count too.
        for (index, line) in source.lines().enumerate() {
            let command = line.trim_start().trim_start_matches("- ").trim_start();
            if CHECKS.iter().any(|name| {
                command
                    .strip_prefix(name)
                    .is_some_and(|rest| rest.trim_start().starts_with(':'))
            }) {
                assertions.entry(index + 1).or_insert(None);
            }
        }
    }
    let original = &outcome.report["source"];
    let tests = (!yaml && !original["test"].is_string())
        .then(|| tests(&outcome.report, &source, &outcome.paths.source))
        .flatten();
    // A shared setup check cannot certify a method with no check of its own.
    // For a single test the importer keeps the original, unsuffixed output path.
    let unchecked = if !swift {
        false
    } else if original["test"].is_string() {
        let first = original["line"].as_u64()? as usize;
        let last = original["endLine"].as_u64()? as usize;
        assertions.range(first..=last).next().is_none()
    } else {
        match tests.as_deref() {
            Some([(_, first, last)]) => assertions.range(*first..=*last).next().is_none(),
            Some([]) => assertions.is_empty(),
            _ => true,
        }
    };
    let incomplete = unchecked
        || outcome.report["assertions"]["source"]
            .as_u64()
            .is_some_and(|n| n > assertions.len() as u64);
    let unit =
        |test: String, lines: Option<(usize, usize)>, flow: PathBuf, candidate, assertions| Unit {
            test,
            lines,
            manual: incomplete
                || manual.iter().any(|line| {
                    lines.is_none_or(|(first, last)| {
                        outcome.report["source"]["test"].is_string()
                            || (first..=last).contains(line)
                    })
                }),
            source: source.clone(),
            files: starts.clone(),
            assertions,
            converted: converted.clone(),
            starts_clean,
            flow,
            candidate,
        };
    let candidate = |suffix: &str| {
        let name = outcome.paths.report.file_name()?.to_str()?;
        let stem = name.strip_suffix(".report.json")?;
        Some(
            outcome
                .paths
                .report
                .with_file_name(format!("{stem}{suffix}.candidate.yaml")),
        )
    };
    if let Some(test) = original["test"].as_str() {
        return Some(vec![unit(
            test.to_owned(),
            Some((
                original["line"].as_u64()? as usize,
                original["endLine"].as_u64()? as usize,
            )),
            outcome.paths.flow.clone(),
            candidate("")?,
            assertions,
        )]);
    }
    if let Some(tests) = tests
        && !swift
        && tests.len() > 1
        // A check in a helper belongs to no single test. The file is then one unit, so that
        // somebody answers for it.
        && assertions.keys().chain(&manual).all(|line| {
            tests
                .iter()
                .any(|(_, first, last)| (first..=last).contains(&line))
        })
    {
        let stem = outcome.paths.flow.file_stem()?.to_str()?;
        return tests
            .into_iter()
            .map(|(name, first, last)| {
                let own = assertions
                    .range(first..=last)
                    .map(|(&line, step)| (line, step.clone()))
                    .collect();
                let flow = outcome
                    .paths
                    .flow
                    .with_file_name(format!("{stem}.{name}.yaml"));
                let candidate = candidate(&format!(".{name}"))?;
                Some(unit(name, Some((first, last)), flow, candidate, own))
            })
            .collect();
    }
    Some(vec![unit(
        String::new(),
        None,
        outcome.paths.flow.clone(),
        candidate("")?,
        assertions,
    )])
}

/// The tests of a source file with their first and last line, when every one of them has a plain
/// name and an end that is certain.
pub(super) fn tests(
    report: &Value,
    source: &str,
    path: &std::path::Path,
) -> Option<Vec<(String, usize, usize)>> {
    let python = path.extension().is_some_and(|extension| extension == "py");
    let depths = if python { None } else { Some(depths(source)?) };
    let lines: Vec<_> = source.lines().collect();
    let mut found: Vec<(String, usize, usize)> = Vec::new();
    let mut seen = HashSet::new();
    for first in report["testLines"].as_array()? {
        let first = first.as_u64()? as usize;
        // `@Test` above `func testLogin` names one test twice.
        if found.last().is_some_and(|(_, _, last)| first <= *last) {
            if lines
                .get(found.last()?.1 - 1)?
                .trim_start()
                .starts_with('@')
            {
                continue;
            }
            return None;
        }
        let name = name(&lines[first - 1..])?;
        let last = match &depths {
            Some(depths) => ending(depths, first)?,
            None => indented(&lines, first)?,
        };
        if !seen.insert(name.to_lowercase()) {
            return None;
        }
        found.push((name, first, last));
    }
    Some(found)
}

/// A test's name as a part of a file name.
fn name(lines: &[&str]) -> Option<String> {
    for line in lines.iter().take(8) {
        let line = line.trim();
        for start in ["it(", "test("] {
            if let Some(rest) = line.strip_prefix(start) {
                let quote = rest.chars().next().filter(|c| "'\"`".contains(*c))?;
                let title = rest[1..].split(quote).next()?;
                let mut name = String::new();
                for character in title.chars() {
                    if character.is_ascii_alphanumeric() || character == '_' {
                        name.push(character);
                    } else if !name.is_empty() && !name.ends_with('-') {
                        name.push('-');
                    }
                }
                let name = name.trim_end_matches('-');
                return (1..=80).contains(&name.len()).then(|| name.to_owned());
            }
        }
        // `@Test fun opensNotes()`: the annotation may share the line.
        for start in ["func ", "def ", "fun ", "void "] {
            let Some(at) = line.find(start) else { continue };
            if at > 0 && !line[..at].ends_with([' ', ')']) {
                continue;
            }
            let rest = &line[at + start.len()..];
            let name = rest.split('(').next()?.trim();
            return ((1..=80).contains(&name.len())
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'))
            .then(|| name.to_owned());
        }
    }
    None
}

/// The last line of a Python function, by its indentation.
fn indented(lines: &[&str], first: usize) -> Option<usize> {
    let indent = |line: &str| line.len() - line.trim_start().len();
    let outside = indent(lines[first - 1]);
    let mut last = first;
    for (index, line) in lines.iter().enumerate().skip(first) {
        let text = line.trim();
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        // The end of a long parameter list stands where the function does.
        if indent(line) <= outside && !text.starts_with(')') {
            break;
        }
        last = index + 1;
    }
    (last > first).then_some(last)
}

/// Whether two units would be written to the same file.
pub(super) fn collide<'a>(mut units: impl Iterator<Item = &'a Unit>) -> bool {
    let mut seen = HashSet::new();
    units.any(|unit| !seen.insert(unit.flow.to_string_lossy().to_lowercase()))
}
