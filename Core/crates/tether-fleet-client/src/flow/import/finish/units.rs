//! What is worked out in one go: a flow with gaps, or one test of a source file.
use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use serde_json::{Value, json};

use super::super::{FORMAT, Outcome, files};

/// The most source text given to a model at once.
pub(super) const MAX_SOURCE: usize = 128 * 1024;

const CHECKS: [&str; 4] = [
    "assertVisible",
    "assertNotVisible",
    "assertTrue",
    "extendedWaitUntil",
];

pub(super) struct Unit {
    /// The test's name, or empty for a whole file.
    pub test: String,
    /// The first and last source line of the test. `None` for a whole file.
    pub lines: Option<(usize, usize)>,
    /// All source text, the main file first. Line numbers run on through the files.
    pub source: String,
    files: Vec<(PathBuf, usize)>,
    pub assertions: BTreeSet<usize>,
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
    for file in &outcome.files {
        // A subflow that is missing is a gap of the report. Its place stays, without text.
        let text = match files::read(file) {
            Some(text) => text,
            None if starts.is_empty() => return None,
            None => String::new(),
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
    let mut assertions = BTreeSet::new();
    let mut converted = Vec::new();
    let mut starts_clean = false;
    let yaml = outcome.report["source"]["format"] == FORMAT;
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
        if checks {
            assertions.insert(line);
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
                assertions.insert(index + 1);
            }
        }
    }
    let unit = |test: String, lines, flow: PathBuf, candidate, assertions| Unit {
        test,
        lines,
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
    let tests = (!yaml).then(|| tests(&outcome.report, &source, &outcome.paths.source));
    if let Some(tests) = tests.flatten()
        && tests.len() > 1
        // A check in a helper belongs to no single test. The file is then one unit, so that
        // somebody answers for it.
        && assertions.iter().all(|line| {
            tests
                .iter()
                .any(|(_, first, last)| (first..=last).contains(&line))
        })
    {
        let stem = outcome.paths.flow.file_stem()?.to_str()?;
        return tests
            .into_iter()
            .map(|(name, first, last)| {
                let own = assertions.range(first..=last).copied().collect();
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

/// The brackets of each line outside strings and comments: the lowest depth reached in the line
/// and the depth at its end. `None` when the file does not end where it began.
fn depths(source: &str) -> Option<Vec<(bool, i32)>> {
    let mut result = Vec::new();
    let mut depth = 0;
    let mut opened = false;
    let mut comment = 0;
    let mut quote: Option<&str> = None;
    let mut rest = source;
    while let Some(character) = rest.chars().next() {
        let width = character.len_utf8();
        if character == '\n' {
            result.push((opened, depth));
            opened = false;
            if quote.is_some_and(|end| end.len() == 1 && end != "`") {
                // A plain string does not run over lines. This is not a string after all.
                return None;
            }
            rest = &rest[width..];
            continue;
        }
        if let Some(end) = quote {
            if character == '\\' {
                let after = rest[width..].chars().next().filter(|c| *c != '\n');
                rest = &rest[width + after.map_or(0, char::len_utf8)..];
            } else if let Some(after) = rest.strip_prefix(end) {
                quote = None;
                rest = after;
            } else {
                rest = &rest[width..];
            }
            continue;
        }
        if let Some(after) = rest.strip_prefix("/*") {
            comment += 1;
            rest = after;
            continue;
        }
        if comment > 0 {
            if let Some(after) = rest.strip_prefix("*/") {
                comment -= 1;
                rest = after;
            } else {
                rest = &rest[width..];
            }
            continue;
        }
        if rest.starts_with("//") {
            rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
            continue;
        }
        if let Some(start) = ["\"\"\"", "\"", "'", "`"]
            .into_iter()
            .find(|start| rest.starts_with(start))
        {
            quote = Some(start);
            rest = &rest[start.len()..];
            continue;
        }
        match character {
            '{' => {
                depth += 1;
                opened = true;
            }
            '}' => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return None;
        }
        rest = &rest[width..];
    }
    result.push((opened, depth));
    (depth == 0 && comment == 0 && quote.is_none()).then_some(result)
}

/// The line on which the first block opened at or after `first` closes again.
fn ending(depths: &[(bool, i32)], first: usize) -> Option<usize> {
    let outside = if first == 1 { 0 } else { depths[first - 2].1 };
    let start = (first..=depths.len())
        .take(8)
        .find(|line| depths[line - 1].0)?;
    (start..=depths.len()).find(|line| depths[line - 1].1 <= outside)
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
