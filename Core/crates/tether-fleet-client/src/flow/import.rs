mod code;
mod commands;
mod files;
mod finish;
mod promote;
mod repair;
mod scope;
mod stage;
pub(super) use finish::BOOKING;
pub(super) use promote::Promotion;
#[cfg(test)]
mod tests;
mod variables;
mod yaml;
pub(super) use yaml::{ExpectLines, expect_lines, step_lines, step_range};

use super::{Bindings, Flow, Step, format::MAX_STEPS};
use crate::spec::Parsed;
use files::Paths;
pub(super) use files::save_draft;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use tether_core::tools::call::exact_app_id;
use variables::{Environment, Usage};
use yaml::{Document, Node};

const FORMAT: &str = "maestro";
const LIMIT: Failure = Failure(
    "unsupported-option",
    "The expanded flow exceeds the step, nesting or size limit.",
);
const UNREADABLE: Failure = Failure(
    "unreadable",
    "Expected a readable local YAML flow without aliases, tags or duplicate keys.",
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Failure(&'static str, &'static str);
type Result<Type> = std::result::Result<Type, Failure>;

struct Outcome {
    paths: Paths,
    files: Vec<PathBuf>,
    report: Value,
    yaml: Option<String>,
    retained: bool,
    action: Action,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Action {
    Preview,
    Deferred,
    Unchanged,
    Written,
}

fn import(parsed: &Parsed) -> std::result::Result<Vec<Outcome>, String> {
    let format = parsed.value("from").unwrap_or_default();
    let finishing = parsed.value("finish-with").is_some();
    if parsed.values("from").len() != 1
        || !matches!(format, FORMAT | "xcuitest" | "espresso" | "appium")
    {
        return Err("Specify --from once: maestro, xcuitest, espresso or appium.".into());
    }
    if format != FORMAT && parsed.value("env").is_some() {
        return Err("Code migration does not evaluate variables. Omit --env.".into());
    }
    if parsed.values("out").len() > 1 || (parsed.value("device").is_some() && !finishing) {
        return Err("Import is offline. Specify at most one --out and no device.".into());
    }
    let resume = parsed.has("resume");
    let preview = parsed.has("preview");
    let overwrite = parsed.has("overwrite");
    if (preview && overwrite)
        || ((preview || overwrite) && (resume || parsed.value("limit").is_some()))
    {
        return Err("Use --preview or --overwrite separately from --resume and --limit.".into());
    }
    let limit = match parsed.value("limit") {
        None if parsed.value("repair-agent").is_some() => 1,
        None => 500,
        Some(raw) => raw
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=500).contains(n) && parsed.values("limit").len() == 1)
            .ok_or("Specify --limit once from 1 to 500.")?,
    };
    let repair = if finishing {
        None
    } else {
        repair::Agent::parse(parsed)?
    };
    let env = Environment::cli(parsed.values("env"))?;
    let paths = files::discover(&parsed.positionals[1..], parsed.value("out"), format)?;
    let mut outcomes = convert(paths, format, &env)?;
    if !preview {
        let mode = match (finishing, resume, overwrite) {
            (true, ..) => files::Writing::Finish,
            (_, true, _) => files::Writing::Resume,
            (_, _, true) => files::Writing::Overwrite,
            _ => files::Writing::New,
        };
        // With --finish-with, --limit counts the tests given to the agent.
        let limit = if finishing { outcomes.len() } else { limit };
        files::publish(&mut outcomes, mode, limit, repair.as_ref())?;
    }
    Ok(outcomes)
}

/// Expansion is bounded across all sources, before writing or starting a helper.
fn convert(
    paths: Vec<Paths>,
    format: &str,
    env: &Environment,
) -> std::result::Result<Vec<Outcome>, String> {
    let mut outcomes = Vec::new();
    let mut bytes = 0;
    let mut add = |outcome: Outcome| {
        if outcomes.len() == 500 {
            return Err("Import at most 500 flows at once.".into());
        }
        bytes += outcome.report.to_string().len() + outcome.yaml.as_ref().map_or(0, String::len);
        if bytes > 32 * 1024 * 1024 {
            return Err("Import output exceeds 32 MiB. Import fewer files at once.".into());
        }
        outcomes.push(outcome);
        Ok(())
    };
    for paths in paths {
        if format == FORMAT {
            add(Converter::default().convert(paths, env))?;
        } else {
            code::review(paths, format, &mut add)?;
        }
    }
    files::check_outputs(&outcomes)?;
    Ok(outcomes)
}

pub(super) fn run(parsed: &Parsed, as_json: bool, token: Option<&str>) -> i32 {
    if parsed.value("finish-with").is_some() {
        return finish::run(parsed, as_json, token);
    }
    let outcomes = match import(parsed) {
        Ok(outcomes) => outcomes,
        Err(error) => {
            if as_json {
                println!("{}", json!({"error":error}));
            } else {
                eprintln!("{error}");
            }
            return 2;
        }
    };
    let mut summaries = Vec::new();
    let mut failed = false;
    for outcome in outcomes {
        let paths = outcome.paths;
        let complete = outcome.report["complete"] == true && outcome.action != Action::Deferred;
        let available = matches!(outcome.action, Action::Written | Action::Unchanged);
        let draft = outcome.report.get("draft").is_some() && outcome.action != Action::Deferred;
        failed |= !complete;
        let mut gaps = Vec::new();
        for item in outcome.report["items"].as_array().unwrap() {
            if item["kind"] == "gap" {
                let command = item["command"].as_str().unwrap();
                if !gaps.contains(&command) {
                    gaps.push(command);
                }
            }
        }
        let warning = outcome.retained.then_some(
            "The old flow file remains in place. flow run still replays that older version.",
        );
        let source = &outcome.report["source"];
        let test = source["test"].as_str();
        if as_json {
            let mut summary = json!({"source":paths.source,"flow":(complete && available).then_some(paths.flow),"report":available.then_some(paths.report),
                "action":outcome.action,"assertions":outcome.report["assertions"],
                "complete":complete,"gaps":gaps,"warning":warning});
            if let Some(test) = test {
                summary["test"] = json!(test);
                summary["line"] = source["line"].clone();
                summary["endLine"] = source["endLine"].clone();
            }
            if draft {
                summary["hasDraft"] = json!(true);
            }
            summaries.push(summary);
        } else {
            let mut label = paths.source.display().to_string();
            if let Some(test) = test {
                label.push_str(&format!(":{} {test}", source["line"]));
            }
            if outcome.action == Action::Deferred {
                println!("{label}: deferred by --limit");
                continue;
            }
            if outcome.action == Action::Preview {
                let result = if complete {
                    "convertible".to_owned()
                } else if draft {
                    "draft available for review".to_owned()
                } else {
                    format!("gaps: {}", gaps.join(", "))
                };
                println!(
                    "{label}: preview, {result} (source assertions {}, converted {})",
                    outcome.report["assertions"]["source"],
                    outcome.report["assertions"]["converted"]
                );
                continue;
            }
            let result = if complete {
                paths.flow.display().to_string()
            } else if draft {
                "review draft.steps before replay".to_owned()
            } else {
                format!("gaps: {}", gaps.join(", "))
            };
            println!(
                "{label}: {}{result} (report: {})",
                if outcome.action == Action::Unchanged {
                    "unchanged, "
                } else {
                    ""
                },
                paths.report.display()
            );
            if let Some(warning) = warning {
                eprintln!("{}: {warning}", paths.flow.display());
            }
        }
    }
    if as_json {
        println!("{}", json!({"complete":!failed,"flows":summaries}));
    }
    i32::from(failed)
}

#[derive(Default)]
struct Converter {
    documents: HashMap<PathBuf, Rc<Document>>,
    revisions: Vec<Option<String>>,
    files: Vec<PathBuf>,
    stack: Vec<PathBuf>,
    via: Vec<Value>,
    items: Vec<Value>,
    usage: Usage,
    app: Option<String>,
    name: Option<String>,
    tags: Vec<String>,
    assertions: usize,
    converted: usize,
    steps: usize,
    visits: usize,
    visited_bytes: usize,
    bytes: usize,
    source_bytes: usize,
    gaps: bool,
    stopped: bool,
}

impl Converter {
    fn convert(mut self, paths: Paths, env: &Environment) -> Outcome {
        self.file(&paths.source, env.clone(), false);
        self.stack.push(paths.source.clone());
        if self.usage.conflict() && !self.stopped {
            self.items.clear();
            self.converted = 0;
            self.gap(
                "env",
                1,
                Failure(
                    "unresolved-variable",
                    "A private input is also used as public data. Separate those variables.",
                ),
                "",
            );
        }
        if self.steps == 0 && !self.gaps {
            self.gap("flow", 1, UNREADABLE, "");
        }
        let mut yaml = None;
        if !self.gaps {
            let mut output = String::from("version: 1\n");
            if let Some(name) = &self.name {
                output.push_str(&format!("name: {}\n", json!(name)));
            }
            if let Some(app) = &self.app {
                output.push_str(&format!("app_id: {}\n", json!(app)));
            }
            if !self.tags.is_empty() {
                output.push_str(&format!("tags: {}\n", json!(self.tags)));
            }
            output.push_str("steps:\n");
            for item in &self.items {
                if item["kind"] == "step" {
                    output.push_str(&format!("  - {}\n", item["step"]));
                }
            }
            if Flow::parse("import", &output, &Bindings::new()).is_ok() {
                yaml = Some(output);
            } else {
                self.gap(
                    "flow",
                    1,
                    Failure(
                        "unsupported-option",
                        "The result is not a valid native flow of at most 1 MiB.",
                    ),
                    "",
                );
            }
        }
        if self.gaps {
            for item in &mut self.items {
                if item["step"]["type"]["secret"].is_string() {
                    *item = json!({"kind":"gap","command":"inputText","reason":"unresolved-variable","text":"- inputText: …",
                        "detail":"Resolve private input separately when repairing this incomplete flow.","origin":item["origin"]});
                }
            }
        }
        let report = json!({"version":1,"source":{"format":FORMAT,"files":self.files,"revisions":self.revisions},"complete":!self.gaps,
            "assertions":{"source":self.assertions,"converted":self.converted},"items":self.items});
        Outcome {
            paths,
            files: self.files,
            report,
            yaml,
            retained: false,
            action: Action::Preview,
        }
    }

    fn origin(&self, line: usize) -> Value {
        let mut origin = json!({"file":self.stack.last(),"line":line});
        if !self.via.is_empty() {
            origin["via"] = json!(self.via);
        }
        origin
    }

    fn push(&mut self, item: Value) {
        if self.stopped {
            return;
        }
        self.bytes += item.to_string().len();
        if self.bytes > 8 * 1024 * 1024 || self.items.len() >= 40_000 {
            self.stop(1);
        } else {
            self.items.push(item);
        }
    }

    fn stop(&mut self, line: usize) {
        if self.stopped {
            return;
        }
        self.gaps = true;
        self.stopped = true;
        self.items.clear();
        self.converted = 0;
        self.items.push(json!({"kind":"gap","command":"flow","reason":LIMIT.0,"detail":LIMIT.1,"text":"","origin":self.origin(line)}));
    }

    fn gap(&mut self, name: &str, line: usize, failure: Failure, text: &str) {
        self.gaps = true;
        self.push(json!({"kind":"gap","command":safe_name(name),"reason":failure.0,"detail":failure.1,"text":text,"origin":self.origin(line)}));
    }

    fn removed(&mut self, name: &str, line: usize) {
        self.push(json!({"kind":"removed","command":safe_name(name),"reason":"implicit",
            "detail":"The native flow uses its own waits, defaults and top-level metadata.","origin":self.origin(line)}));
    }

    fn file(&mut self, path: &Path, mut env: Environment, counting: bool) {
        let recursive = self.stack.iter().any(|active| active == path);
        self.stack.push(path.to_owned());
        if recursive || self.stack.len() > 16 || self.files.len() >= 256 {
            self.gap(
                "runFlow",
                1,
                Failure(
                    "unreadable",
                    "Recursive or excessively nested source files.",
                ),
                "",
            );
        } else {
            match self.document(path) {
                Ok(doc) => {
                    for (key, value) in &doc.config {
                        self.visited_bytes += value.size + key.len();
                        if self.visited_bytes > 32 * 1024 * 1024 {
                            self.stop(value.line);
                            break;
                        }
                        if key == "env"
                            && let Err(error) = env.extend(value.value())
                        {
                            self.gap(key, value.line, error, "env: …");
                        }
                    }
                    for (key, value) in &doc.config {
                        if self.stopped {
                            break;
                        }
                        if let Err(error) = self.header(key, value, &env, counting) {
                            self.gap(key, value.line, error, &format!("{}: …", safe_name(key)));
                        }
                    }
                    self.walk(&doc.commands, &env, counting, 0);
                }
                Err(line) => self.gap("flow", line, UNREADABLE, ""),
            }
        }
        self.stack.pop();
    }

    fn document(&mut self, path: &Path) -> std::result::Result<Rc<Document>, usize> {
        if let Some(doc) = self.documents.get(path) {
            return Ok(doc.clone());
        }
        self.files.push(path.to_owned());
        let source = files::read(path);
        self.revisions.push(
            source
                .as_deref()
                .map(|text| files::checksum(text.as_bytes())),
        );
        let source = source.ok_or(1usize)?;
        self.source_bytes += source.len();
        if self.source_bytes > 8 * 1024 * 1024 {
            return Err(1);
        }
        let doc = Rc::new(Document::parse(&source)?);
        self.documents.insert(path.to_owned(), doc.clone());
        Ok(doc)
    }

    fn header(
        &mut self,
        name: &str,
        value: &Node,
        env: &Environment,
        counting: bool,
    ) -> Result<()> {
        let root = self.stack.len() == 1;
        match name {
            "onFlowStart" | "onFlowComplete" => {
                if let Some(body) = value.list() {
                    self.walk(body, env, true, 0);
                }
                if !counting {
                    return Err(commands::CONDITIONAL);
                }
            }
            "env" => (),
            _ if counting => (),
            "url" => return Err(Failure("no-step", "Web flows are not supported.")),
            "appId" => {
                let app = env.expand(value.text().ok_or(UNREADABLE)?, &mut self.usage)?;
                if !exact_app_id(&app) || !root && self.app.as_ref() != Some(&app) {
                    return Err(commands::APP);
                }
                if root {
                    self.app = Some(app);
                }
            }
            "name" if root => {
                self.name = Some(env.expand(value.text().ok_or(UNREADABLE)?, &mut self.usage)?)
            }
            "tags" if root => {
                for tag in value.list().ok_or(UNREADABLE)? {
                    self.tags
                        .push(env.expand(tag.text().ok_or(UNREADABLE)?, &mut self.usage)?);
                }
            }
            _ => self.removed(name, value.line),
        }
        Ok(())
    }
}

fn safe_name(name: &str) -> &str {
    if name.len() <= 80
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        name
    } else {
        "command"
    }
}
