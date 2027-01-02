use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use super::format::Flow;
use super::record::Recording;
use crate::remote_connect::RemoteUrl;
use crate::spec::Parsed;
use crate::{render, session::exit};

pub use tether_core::flow::{Evidence, Problem};

#[derive(Serialize)]
pub(super) struct StepResult {
    pub name: String,
    pub duration_ms: u128,
    pub status: &'static str,
    #[serde(flatten)]
    pub evidence: Evidence,
    /// What the hub added to the step's launch, by name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Serialize)]
pub(super) struct Attempt {
    pub outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    screenshot_missed: Option<&'static str>,
    pub duration_ms: u128,
    pub steps: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    artifacts: Option<PathBuf>,
}

#[derive(Serialize)]
pub struct Case {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) comparison: Option<super::comparison::Target>,
    /// Private comparisons have a timeline and an ordinal but no recipient receipt.
    #[serde(skip)]
    pub(super) compared: bool,
    #[serde(skip)]
    pub(super) original: Option<PathBuf>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) attempts: Vec<Attempt>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    flaky: bool,
    pub(super) file: String,
    name: String,
    pub status: &'static str,
    pub duration_ms: u128,
    #[serde(skip)]
    pub skip_reason: &'static str,
    #[serde(skip)]
    pub(super) video_pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) screenshot_missed: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// Only for a local flow check. No device action has run yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) assertions: Option<usize>,
    pub(super) steps: Vec<StepResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<Problem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) selector_path: Option<String>,
    #[serde(skip)]
    pub(super) source_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    artifacts: Option<PathBuf>,
}

impl Case {
    pub fn new(flow: &Flow) -> Self {
        Self {
            name: flow.name.clone(),
            source_sha256: flow.source_sha256.clone(),
            status: if flow.skip { "skipped" } else { "checked" },
            ..Self::skipped(&flow.file)
        }
    }

    pub fn skipped(path: &str) -> Self {
        Self {
            comparison: None,
            compared: false,
            original: None,
            attempts: Vec::new(),
            flaky: false,
            file: path.into(),
            name: path.into(),
            status: "skipped",
            skip_reason: "tag-filter",
            video_pending: false,
            screenshot_missed: None,
            device: None,
            duration_ms: 0,
            assertions: None,
            steps: Vec::new(),
            problem: None,
            selector_path: None,
            source_sha256: String::new(),
            artifacts: None,
        }
    }

    fn attempt(&self) -> Attempt {
        Attempt {
            screenshot_missed: self.screenshot_missed,
            outcome: self
                .problem
                .as_ref()
                .map_or(self.status, |problem| problem.kind),
            duration_ms: self.duration_ms,
            steps: self.steps.len(),
            artifacts: self.artifacts.clone(),
        }
    }

    pub(super) fn last_outcome(&self) -> &'static str {
        self.attempts.last().map_or_else(
            || {
                self.problem
                    .as_ref()
                    .map_or(self.status, |problem| problem.kind)
            },
            |attempt| attempt.outcome,
        )
    }

    pub(super) fn add_retry(&mut self, retry: &Self) {
        if self.attempts.is_empty() {
            self.attempts.push(self.attempt());
        }
        self.duration_ms += retry.duration_ms;
        self.flaky = retry.status == "passed";
        self.attempts.push(retry.attempt());
    }

    pub fn record(&mut self, name: &str, duration: Duration, passed: bool, evidence: Evidence) {
        self.steps.push(StepResult {
            name: name.into(),
            duration_ms: duration.as_millis(),
            status: if passed { "passed" } else { "failed" },
            evidence,
            note: None,
        });
    }

    /// Adds `note` to the step recorded last.
    pub fn note_step(&mut self, note: String) {
        if let Some(step) = self.steps.last_mut() {
            step.note = Some(note);
        }
    }

    /// What went wrong after the last step. A flow that failed before keeps its own reason and
    /// gets a note.
    pub(super) fn fail_after(&mut self, problem: Problem) {
        if self.problem.is_some() {
            self.note_step(problem.message);
        } else {
            self.status = "failed";
            self.problem = Some(problem);
        }
    }

    /// A flow can stop between steps. Only an actual failure has a step number.
    pub(super) fn failed_step(&self) -> Option<(usize, &StepResult)> {
        self.steps
            .iter()
            .enumerate()
            .find(|(_, step)| step.status == "failed")
            .map(|(index, step)| (index + 1, step))
    }

    pub fn fail(&mut self, mut problem: Problem) {
        self.status = "failed";
        if let Some((number, step)) = self.failed_step() {
            problem.message = format!("step {number} ({}): {}", step.name, problem.message);
        }
        self.problem = Some(problem);
    }

    /// Comparison timelines include the rest of the file for local display. The hub
    /// needs the actual last step to attach expectations and selector suggestions.
    pub(super) fn reached_steps(&self) -> &[StepResult] {
        let count = self
            .steps
            .iter()
            .take_while(|step| step.status != "not_reached")
            .count();
        &self.steps[..count]
    }

    pub(super) fn complete_steps(&mut self, flow: &Flow) {
        if self.compared {
            for step in &flow.steps[self.steps.len()..] {
                self.steps.push(StepResult {
                    name: step.name.clone(),
                    duration_ms: 0,
                    status: if flow.skip { "skipped" } else { "not_reached" },
                    evidence: Evidence::default(),
                    note: None,
                });
            }
        }
    }

    pub fn save_failure(&mut self, root: &Path, index: usize, screenshot: Option<&Value>) {
        let folder = root.join(format!(
            "failure-{}-{}-{}",
            chrono::Utc::now().timestamp_millis(),
            std::process::id(),
            index + 1
        ));
        let created = fs::create_dir_all(root)
            .and_then(|()| fs::DirBuilder::new().mode(0o700).create(&folder));
        if let Err(error) = created {
            diagnostic!("could not create {}: {error}", folder.display());
            return;
        }
        if let Some(result) = screenshot {
            let path = folder.join("screen.png");
            if let Err(error) = render::save_images(result, "screenshot", path.to_str()) {
                diagnostic!("{error}");
            }
        }
        self.artifacts = Some(folder.clone());
        if let (Some(path), Some(problem)) = (&self.selector_path, &self.problem) {
            for (number, selector) in problem.suggestions.iter().enumerate() {
                let patch = json!([{"op":"replace","path":path,"value":selector,"sourceSha256":self.source_sha256}]);
                let file = folder.join(format!("selector-{}.patch.json", number + 1));
                if let Err(error) = fs::write(file, serde_json::to_vec_pretty(&patch).unwrap()) {
                    diagnostic!("could not save selector patch: {error}");
                }
            }
        }
        if let Err(error) = fs::write(
            folder.join("failure.json"),
            serde_json::to_vec_pretty(&self).unwrap(),
        ) {
            diagnostic!("could not save failure details: {error}");
        }
    }
}

/// Adds to each failed check in `evidence` its line in the flow file, and beside it what the file
/// asks for there. When whole lines can be deleted, adds the ranges whose removal accepts what the
/// app does now.
pub(super) fn locate_failed_checks(evidence: &mut Evidence, lines: &super::import::ExpectLines) {
    let mut failed = Vec::new();
    evidence.expected = vec![Value::Null; evidence.expectations.len()];
    for (item, expected) in (evidence.expectations.iter_mut()).zip(&mut evidence.expected) {
        let (Some(group), Some(entry)) = (
            item["group"].as_str().map(str::to_owned),
            item["entry"].as_u64().map(|entry| entry as usize),
        ) else {
            continue;
        };
        if let Some(line) = lines.line(&group, entry) {
            item["line"] = json!(line);
        }
        if let Some(asked) = lines.expected(&group, entry) {
            *expected = asked.clone();
        }
        failed.push((group, entry));
    }
    let failed: Vec<(&str, usize)> = failed
        .iter()
        .map(|(group, entry)| (group.as_str(), *entry))
        .collect();
    if let Some(ranges) = lines.removal(&failed) {
        evidence.remove_lines = ranges;
    }
}

/// How the line ranges read in a message: `12, 14-15`.
pub(super) fn line_ranges(ranges: &[[usize; 2]]) -> String {
    ranges
        .iter()
        .map(|[first, last]| {
            if first == last {
                first.to_string()
            } else {
                format!("{first}-{last}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn escape(text: &str) -> String {
    text.chars().filter(|letter| matches!(letter, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}'))
        .collect::<String>().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// Why a run that began without variables of the hub ends when a launch gets one.
pub(super) const HUB_VARIABLES: &str = "The hub added variables to an app's launch after this run began, and the app may show their values. The run ends here and shares nothing more. Start it again: it is then private from its first step.";

pub(super) const RELEASE_WARNING: &str =
    "Fleet device release was not confirmed. Check the Mac before reusing the device.";

fn junit(
    cases: &[Case],
    failures: usize,
    errors: usize,
    skipped: usize,
    unconfirmed: bool,
) -> String {
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    if unconfirmed || cases.iter().any(|case| case.device.is_some()) {
        let errors = errors + usize::from(unconfirmed);
        xml.push_str(&format!("<testsuites tests=\"{}\" failures=\"{failures}\" errors=\"{errors}\" skipped=\"{skipped}\">\n", cases.len() + usize::from(unconfirmed)));
        let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();
        for case in cases {
            groups
                .entry(case.device.as_deref().unwrap_or("Unassigned"))
                .or_default()
                .push(case);
        }
        for (name, group) in groups {
            suite(&mut xml, name, &group);
        }
        if unconfirmed {
            let mut release = Case::skipped("Fleet device release");
            release.fail(Problem::environment(RELEASE_WARNING));
            suite(&mut xml, "Fleet cleanup", &[&release]);
        }
        xml.push_str("</testsuites>\n");
    } else {
        suite(&mut xml, "tether", &cases.iter().collect::<Vec<_>>());
    }
    xml
}

fn suite(xml: &mut String, name: &str, cases: &[&Case]) {
    let failures = cases
        .iter()
        .filter(|case| {
            case.problem
                .as_ref()
                .is_some_and(|error| error.kind == "product")
        })
        .count();
    let errors = cases
        .iter()
        .filter(|case| {
            case.problem
                .as_ref()
                .is_some_and(|error| error.kind == "environment")
        })
        .count();
    let skipped = cases.iter().filter(|case| case.status == "skipped").count();
    xml.push_str(&format!("<testsuite name=\"{}\" tests=\"{}\" failures=\"{failures}\" errors=\"{errors}\" skipped=\"{skipped}\">\n", escape(name), cases.len()));
    for case in cases {
        let time = case.duration_ms as f64 / 1000.0;
        xml.push_str(&format!(
            "  <testcase name=\"{}\" classname=\"{}\" time=\"{time:.3}\">",
            escape(&case.name),
            escape(&case.file)
        ));
        if case.status == "skipped" {
            xml.push_str("<skipped/>");
        } else if let Some(problem) = &case.problem {
            let tag = if problem.kind == "product" {
                "failure"
            } else {
                "error"
            };
            xml.push_str(&format!(
                "<{tag} type=\"{}\" message=\"{}\"/>",
                if case.flaky { "flaky" } else { problem.kind },
                escape(&problem.message)
            ));
        }
        if !case.attempts.is_empty() {
            xml.push_str("<system-out>");
            for (index, attempt) in case.attempts.iter().enumerate() {
                xml.push_str(&format!(
                    "Attempt {}: {} ({} steps, {} ms)\n",
                    index + 1,
                    attempt.outcome,
                    attempt.steps,
                    attempt.duration_ms
                ));
            }
            xml.push_str("</system-out>");
        }
        xml.push_str("</testcase>\n");
    }
    xml.push_str("</testsuite>\n");
}

fn dashboard_origin(raw: &str) -> Result<String, String> {
    let origin = RemoteUrl::origin(raw, "--dashboard-origin")?;
    if !origin.tls() {
        return Err("--dashboard-origin requires HTTPS".into());
    }
    Ok(origin.url())
}

fn same_output(left: &Path, right: &Path) -> bool {
    if let (Ok(first), Ok(second)) = (left.metadata(), right.metadata()) {
        return first.dev() == second.dev() && first.ino() == second.ino();
    }
    let resolve = |path: &Path| {
        let parent = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        parent
            .canonicalize()
            .ok()
            .map(|dir| dir.join(path.file_name().unwrap_or_default()))
    };
    left == right || resolve(left).is_some_and(|file| Some(file) == resolve(right))
}

pub(super) fn validate_summary(parsed: &Parsed) -> Result<(), String> {
    for flag in ["summary", "dashboard-origin"] {
        if parsed.values(flag).len() > 1 {
            return Err(format!("pass --{flag} only once"));
        }
    }
    if let Some(raw) = parsed.value("dashboard-origin") {
        if parsed.value("summary").is_none() {
            return Err("--dashboard-origin requires --summary".into());
        }
        dashboard_origin(raw)?;
    }
    if let Some(path) = parsed.value("summary") {
        if parsed.positionals.first().is_none_or(|mode| mode != "run") {
            return Err("--summary requires flow run".into());
        }
        if path.is_empty()
            || parsed
                .value("junit")
                .is_some_and(|xml| same_output(Path::new(xml), Path::new(path)))
        {
            return Err("--summary needs a file separate from --junit".into());
        }
    }
    Ok(())
}

fn failure_url(run: &str, index: usize, case: &Case) -> Option<String> {
    if case.status != "failed" {
        return None;
    }
    let step = case
        .failed_step()
        .map(|(number, _)| format!("&step={number}"))
        .unwrap_or_default();
    Some(format!("{run}&case={}{step}#runs", index + 1))
}

/// The run's result as the summary's heading says it.
pub(super) fn outcome(code: i32) -> &'static str {
    match code {
        exit::OK => "Passed",
        exit::FAILED => "Product failure",
        130 | 143 => "Cancelled",
        _ => "Environment or reporting problem",
    }
}

fn markdown(
    cases: &[Case],
    code: i32,
    id: Option<&str>,
    run: Option<&str>,
    reporting: Option<(super::record::Reporting, bool)>,
) -> String {
    let outcome = outcome(code);
    let mut text = format!("\n## Fleet flow run · {outcome}\n\n");
    if let Some((reporting, automatic)) =
        reporting.filter(|(reporting, _)| *reporting != super::record::Reporting::Recorded)
    {
        text.push_str(&format!("> {}\n\n", reporting.sentence(automatic)));
    }
    if let Some(id) = id {
        if let Some(run) = run {
            text.push_str(&format!("[Open run]({run}#runs) · "));
        }
        text.push_str(&format!("Run `{id}`\n\n"));
    }
    text.push_str("| Flow | Result | Steps | Time |\n| ---: | :--- | ---: | ---: |\n");
    for (index, case) in cases.iter().enumerate() {
        let result = match (
            case.status,
            case.problem.as_ref().map(|problem| problem.kind),
        ) {
            ("passed", _) => "Passed",
            ("skipped", _) => "Skipped",
            ("failed", _) if case.flaky => "Flaky",
            ("failed", Some("product")) => "Product failure",
            ("failed", _) => "Environment problem",
            _ => "Not run",
        };
        let result = if case.attempts.is_empty() {
            result.to_owned()
        } else {
            format!("{result} ({} attempts)", case.attempts.len())
        };
        let result = if let Some(url) = run.and_then(|run| failure_url(run, index, case)) {
            format!("[{result}]({url})")
        } else {
            result
        };
        text.push_str(&format!(
            "| {} | {result} | {} | {} ms |\n",
            index + 1,
            case.reached_steps().len(),
            case.duration_ms
        ));
    }
    text.push('\n');
    text
}

pub fn finish(cases: &[Case], as_json: bool, parsed: &Parsed, recording: Recording) -> i32 {
    finish_run(cases, as_json, parsed, recording, None)
}

pub(super) fn finish_run(
    cases: &[Case],
    as_json: bool,
    parsed: &Parsed,
    recording: Recording,
    promotion: Option<super::import::Promotion>,
) -> i32 {
    let count = |kind| {
        cases
            .iter()
            .filter_map(|case| case.problem.as_ref())
            .filter(|problem| problem.kind == kind)
            .count()
    };
    let failures = count("product");
    let errors = count("environment");
    let skipped = cases.iter().filter(|case| case.status == "skipped").count();
    let unconfirmed = recording.release_unconfirmed;
    if unconfirmed {
        diagnostic!("{RELEASE_WARNING}");
    }
    let mut code = if failures > 0 {
        exit::FAILED
    } else if unconfirmed || errors > 0 || cases.len() == skipped {
        exit::USAGE
    } else {
        exit::OK
    };
    if let Some(path) = parsed.value("junit")
        && let Err(error) = fs::write(path, junit(cases, failures, errors, skipped, unconfirmed))
    {
        diagnostic!("could not write {path}: {error}");
        if code == exit::OK {
            code = exit::USAGE;
        }
    }
    let id = recording.run_id().map(str::to_owned);
    let automatic = recording.automatic();
    let (mut code, reporting) = recording.finish(code);
    let run = parsed
        .value("dashboard-origin")
        .and_then(|raw| dashboard_origin(raw).ok())
        .zip(id.as_deref())
        .map(|(origin, id)| format!("{origin}/?run={id}"));
    if let Some(path) = parsed.value("summary") {
        let mut text = markdown(
            cases,
            code,
            id.as_deref(),
            run.as_deref(),
            reporting.map(|reporting| (reporting, automatic)),
        );
        if unconfirmed {
            text.push_str(&format!("{RELEASE_WARNING}\n\n"));
        }
        if let Err(error) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)
            .and_then(|mut file| file.write_all(text.as_bytes()))
        {
            diagnostic!("could not append flow summary: {error}");
            if code == exit::OK {
                code = exit::USAGE;
            }
        }
    }
    let mut promoted = None;
    if code == exit::OK
        && let Some(promotion) = promotion
    {
        match promotion.save() {
            Ok(path) => {
                if !as_json {
                    println!("Saved verified copy to {}", path.display());
                }
                promoted = Some(path);
            }
            Err(error) => {
                diagnostic!("replay passed but promotion failed: {error}");
                code = exit::USAGE;
            }
        }
    }
    let divergences = super::comparison::differences(cases, parsed);
    if as_json {
        let mut report = json!({"flows":cases, "exit_code":code});
        if parsed.has("each-device") {
            report["divergences"] = json!(divergences);
        }
        if let Some(path) = promoted {
            report["promoted"] = json!(path);
        }
        if unconfirmed {
            report["release_unconfirmed"] = json!(true);
        }
        if let Some(id) = id {
            report["run_id"] = json!(id);
        }
        if let Some(reporting) = reporting {
            report["reporting"] = json!(reporting.code());
        }
        if let Some(run) = run {
            report["run_url"] = json!(format!("{run}#runs"));
            if let Some(url) = cases
                .iter()
                .enumerate()
                .find_map(|(index, case)| failure_url(&run, index, case))
            {
                report["first_failure_url"] = json!(url);
            }
        }
        render::print_json(&report);
    } else {
        for difference in divergences {
            println!(
                "{} first differs at step {} ({})",
                difference.file, difference.step, difference.name
            );
        }
        for case in cases {
            if let Some(device) = &case.device {
                print!("[{device}] ");
            }
            println!(
                "{}: {}",
                if case.flaky { "flaky" } else { case.status },
                case.name
            );
            if case.compared {
                for (i, step) in case.steps.iter().enumerate() {
                    println!(
                        "  {}. {} — {} ({} ms)",
                        i + 1,
                        step.name,
                        step.status,
                        step.duration_ms
                    );
                }
            }
            for (index, attempt) in case.attempts.iter().enumerate() {
                eprintln!(
                    "  Attempt {}: {} ({} ms)",
                    index + 1,
                    attempt.outcome,
                    attempt.duration_ms
                );
                if index > 0
                    && let Some(folder) = &attempt.artifacts
                {
                    eprintln!("  Artifacts: {}", folder.display());
                }
            }
            let unchecked = case
                .steps
                .iter()
                .filter(|step| step.evidence.reach == Some("unchecked"))
                .count();
            if unchecked > 0 {
                eprintln!(
                    "  Touches without a verified target: {unchecked}. Check the expected screen change."
                );
            }
            if let Some(problem) = &case.problem {
                eprintln!("  {}: {}: {}", case.file, problem.kind, problem.message);
                if let Some(path) = &case.selector_path {
                    eprintln!("  Replace {path} with one reviewed selector:");
                }
                for selector in &problem.suggestions {
                    eprintln!("  Suggested selector: {selector}");
                }
                if let Some((_, step)) = case.failed_step() {
                    let mut seen = 0;
                    for item in &step.evidence.expectations {
                        if let (Some(group), Some(entry), Some(line)) = (
                            item["group"].as_str(),
                            item["entry"].as_u64(),
                            item["line"].as_u64(),
                        ) {
                            if seen < 10 {
                                eprintln!(
                                    "  Unmet check: {} line {line} ({group} #{entry})",
                                    case.file
                                );
                            }
                            seen += 1;
                        }
                    }
                    if seen > 10 {
                        eprintln!("  and {} more unmet checks", seen - 10);
                    }
                    if !step.evidence.remove_lines.is_empty() {
                        eprintln!(
                            "  To accept what the app does now, remove lines {} of {}.",
                            line_ranges(&step.evidence.remove_lines),
                            case.file
                        );
                    }
                }
            }
            if let Some(folder) = &case.artifacts {
                eprintln!("  Artifacts: {}", folder.display());
            }
        }
    }
    code
}
