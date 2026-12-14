use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use super::format::Flow;
use super::record::Recording;
use crate::{render, session::exit};

pub use tether_core::flow::{Evidence, Problem};

#[derive(Serialize)]
pub(super) struct StepResult {
    pub name: String,
    pub duration_ms: u128,
    pub status: &'static str,
    #[serde(flatten)]
    pub evidence: Evidence,
}

#[derive(Serialize)]
pub struct Case {
    file: String,
    name: String,
    pub status: &'static str,
    pub duration_ms: u128,
    #[serde(skip)]
    pub skip_reason: &'static str,
    #[serde(skip)]
    pub(super) video_pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    pub(super) steps: Vec<StepResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<Problem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    artifacts: Option<PathBuf>,
}

impl Case {
    pub fn new(flow: &Flow) -> Self {
        Self {
            name: flow.name.clone(),
            status: if flow.skip { "skipped" } else { "checked" },
            ..Self::skipped(&flow.file)
        }
    }

    pub fn skipped(path: &str) -> Self {
        Self {
            file: path.into(),
            name: path.into(),
            status: "skipped",
            skip_reason: "tag-filter",
            video_pending: false,
            device: None,
            duration_ms: 0,
            steps: Vec::new(),
            problem: None,
            artifacts: None,
        }
    }

    pub fn record(&mut self, name: &str, duration: Duration, passed: bool, evidence: Evidence) {
        self.steps.push(StepResult {
            name: name.into(),
            duration_ms: duration.as_millis(),
            status: if passed { "passed" } else { "failed" },
            evidence,
        });
    }

    pub fn fail(&mut self, mut problem: Problem) {
        self.status = "failed";
        if let Some(last) = self.steps.last() {
            problem.message = format!(
                "step {} ({}): {}",
                self.steps.len(),
                last.name,
                problem.message
            );
        }
        self.problem = Some(problem);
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
        if let Err(error) = fs::write(
            folder.join("failure.json"),
            serde_json::to_vec_pretty(&self).unwrap(),
        ) {
            diagnostic!("could not save failure details: {error}");
        }
    }
}

fn escape(text: &str) -> String {
    text.chars().filter(|letter| matches!(letter, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}'))
        .collect::<String>().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

fn junit(cases: &[Case], failures: usize, errors: usize, skipped: usize) -> String {
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    if cases.iter().any(|case| case.device.is_some()) {
        xml.push_str(&format!("<testsuites tests=\"{}\" failures=\"{failures}\" errors=\"{errors}\" skipped=\"{skipped}\">\n", cases.len()));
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
                problem.kind,
                escape(&problem.message)
            ));
        }
        xml.push_str("</testcase>\n");
    }
    xml.push_str("</testsuite>\n");
}

pub fn finish(cases: &[Case], as_json: bool, path: Option<&str>, recording: Recording) -> i32 {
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
    let mut code = if failures > 0 {
        exit::FAILED
    } else if errors > 0 || cases.len() == skipped {
        exit::USAGE
    } else {
        exit::OK
    };
    if let Some(path) = path
        && let Err(error) = fs::write(path, junit(cases, failures, errors, skipped))
    {
        diagnostic!("could not write {path}: {error}");
        if code == exit::OK {
            code = exit::USAGE;
        }
    }
    let code = recording.finish(code);
    if as_json {
        render::print_json(&json!({"flows":cases, "exit_code":code}));
    } else {
        for case in cases {
            if let Some(device) = &case.device {
                print!("[{device}] ");
            }
            println!("{}: {}", case.status, case.name);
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
                for selector in &problem.suggestions {
                    eprintln!("  Suggested selector: {selector}");
                }
            }
            if let Some(folder) = &case.artifacts {
                eprintln!("  Artifacts: {}", folder.display());
            }
        }
    }
    code
}
