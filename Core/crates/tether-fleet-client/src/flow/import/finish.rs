//! `flow import --finish-with`: the person's own agent writes the steps an import could not
//! convert. Tether books the device, runs each step, and publishes a flow only after its exact
//! bytes passed on another device.
mod program;
mod prompt;
mod talk;
#[cfg(test)]
mod tests;
mod units;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::future::Future;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tether_core::goal::model::ProgramStarter;
use tether_core::goal::{Goals, ModelSetup, ModelSource, ModelStarter};
use tokio_util::sync::CancellationToken;

use super::{Outcome, files, import};
use crate::flow::fleet::{Fleet, Signals};
use crate::flow::record::Recording;
use crate::flow::report::Case;
use crate::flow::runner::{self, Held, Waited};
use crate::flow::{Bindings, Flow, Step};
use crate::problem::Problem;
use crate::session::exit;
use crate::spec::Parsed;
use talk::{End, Ran, Stage, Task};
use units::Unit;

/// The options of `flow run` that choose and hold a device. They go to its code as given.
pub(in crate::flow) const BOOKING: &[&str] = &[
    "hub",
    crate::token::OPTION.long,
    "build",
    "device",
    "parallel",
    "queue-seconds",
    "admission-timeout",
    "service-tier",
    "keep",
    "strict-tier",
    "allow-clear-state",
    "secret",
    "within",
    "timeout",
    "typing",
    crate::flow::KIND.long,
    crate::flow::MODEL.long,
    crate::flow::MIN_OS.long,
    crate::flow::MAX_OS.long,
    crate::flow::CAPABILITIES.long,
    crate::flow::TAG.long,
    crate::flow::META.long,
];

const DISPOSABLE: &str = "single_use";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Finished,
    Captured,
    Failed,
    Dropped,
    Stopped,
    TimedOut,
    ModelError,
    /// Not worked on in this run. Never saved.
    Deferred,
}

const REVIEW_TARGET: &str = "The saved import does not establish the same hub, app, platform and build. Review the earlier output and import in a new folder with --out.";
const SOURCE_CHANGED: &str = "The source changed during the run. Nothing was published.";
const CANDIDATE_CHANGED: &str = "The candidate flow changed. Nothing was published.";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Target {
    app: String,
    platform: String,
    build: i64,
    // Older reports can still be read, but cannot identify a saved upload.
    #[serde(default)]
    upload: String,
}

impl Target {
    fn selected(fleet: &Fleet) -> Result<Self, &'static str> {
        let build = fleet.build.as_ref().ok_or("Missing build.")?;
        Ok(Self {
            app: build.bundle.clone(),
            platform: fleet
                .build_platform()
                .ok_or("Missing build platform.")?
                .to_owned(),
            build: build.id,
            upload: build.upload.clone(),
        })
    }

    fn recheck(&self, fleet: &Fleet) -> Result<(), &'static str> {
        if Self::selected(fleet)? != *self {
            return Err(
                "The selected build changed. Review the hub, app and platform before continuing.",
            );
        }
        Ok(())
    }
}

/// What the report keeps about one unit. It holds no text of the source, the screen or the model.
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    test: String,
    state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<Target>,
    reason: String,
    steps: usize,
    covered: Vec<Value>,
    dropped: Vec<Value>,
    turns: usize,
    minutes: f64,
    /// The private variable whose value was missing.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    secret: Option<String>,
    /// The step the replay failed at, from 1, and its action.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    failed_step: Option<(usize, String)>,
}

impl Record {
    fn new(unit: &Unit, state: State, reason: &str) -> Self {
        Self {
            test: unit.test.clone(),
            state,
            target: None,
            reason: reason.into(),
            steps: 0,
            covered: Vec::new(),
            dropped: Vec::new(),
            turns: 0,
            minutes: 0.0,
            secret: None,
            failed_step: None,
        }
    }
}

/// The `finish` object of a report.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Ledger {
    /// The checksums of the files written for this source, by path.
    written: BTreeMap<String, String>,
    units: Vec<Record>,
}

impl Ledger {
    fn of(report: &Value) -> Result<Self, String> {
        let Some(saved) = report.get("finish") else {
            return Ok(Self::default());
        };
        serde_json::from_value(saved.clone()).map_err(|_| REVIEW_TARGET.into())
    }

    fn put(&mut self, record: &Record) {
        self.units.retain(|unit| unit.test != record.test);
        self.units.push(record.clone());
        self.units.sort_by(|one, two| one.test.cmp(&two.test));
    }
}

/// Whether the file at `path` with this checksum was written by an earlier finished unit.
pub(super) fn wrote(finish: &Value, path: &Path, checksum: Option<&str>) -> bool {
    path.to_str()
        .and_then(|path| finish["written"][path].as_str())
        .is_some_and(|known| Some(known) == checksum)
}

/// A changed source starts over. What was written for it stays known, so that it can be replaced.
pub(super) fn started_over(finish: &Value) -> Value {
    json!({"written":finish["written"],"units":[]})
}

enum Model {
    Known(ModelSource),
    Program(PathBuf),
}

struct Options<'a> {
    parsed: &'a Parsed,
    model: Model,
    limit: Duration,
    units: usize,
    booking: Parsed,
    secrets: Bindings,
    within: Duration,
    typing: Option<&'static str>,
    token: Option<&'a str>,
}

impl<'a> Options<'a> {
    fn parse(parsed: &'a Parsed, token: Option<&'a str>) -> Result<Self, String> {
        let word = parsed.value("finish-with").unwrap_or_default();
        if parsed.values("finish-with").len() != 1
            || ["repair-agent", "agent-timeout"]
                .iter()
                .any(|name| parsed.value(name).is_some())
            || parsed.has("preview")
            || parsed.has("overwrite")
        {
            return Err("Use --finish-with once, without --repair-agent, --agent-timeout, --preview or --overwrite.".into());
        }
        let model = match ModelSource::named(word) {
            Some(source) => Model::Known(source),
            None if Path::new(word).is_absolute() && Path::new(word).is_file() => {
                Model::Program(word.into())
            }
            None => {
                return Err("--finish-with needs claude-code, codex, antigravity or the absolute path of a program.".into());
            }
        };
        let minutes = parsed
            .value("minutes")
            .map_or_else(
                || crate::defaults::FINISH_MINUTES.to_string(),
                str::to_owned,
            )
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=60).contains(n) && parsed.values("minutes").len() <= 1)
            .ok_or("Use --minutes once with 1 to 60.")?;
        if parsed.value("hub").is_none() || parsed.value("build").is_none() {
            return Err("--finish-with needs --hub and --build.".into());
        }
        let booking = parsed.handed_on(vec!["run".into(), "import".into()], BOOKING);
        let (_, within) = crate::flow::options(&booking)?;
        let mut secrets = Bindings::new();
        for name in parsed.values("secret") {
            let value = std::env::var(name)
                .ok()
                .filter(|text| !text.is_empty())
                .ok_or_else(|| format!("missing or empty environment variable {name}"))?;
            secrets.insert(name.clone(), value);
        }
        Ok(Self {
            parsed,
            model,
            limit: Duration::from_secs(minutes * 60),
            units: parsed
                .value("limit")
                .and_then(|text| text.parse().ok())
                .unwrap_or(usize::MAX),
            booking,
            secrets,
            within,
            typing: match parsed.value("typing") {
                Some("direct") => Some("direct"),
                Some("keys") => Some("keys"),
                _ => None,
            },
            token,
        })
    }

    fn fleet(&self, booking: &Parsed, stop: &CancellationToken) -> Result<Fleet, Problem> {
        let mut fleet =
            Fleet::prepare(booking, self.token, None)?.ok_or("Missing Fleet configuration.")?;
        fleet.stop = stop.clone();
        Ok(fleet)
    }

    /// The model's program with the starter that talks to it.
    fn program(&self) -> Result<Program, String> {
        let goals = Goals::default();
        let home = goals.home();
        match &self.model {
            Model::Known(source) => {
                let status = goals.status(*source);
                let path = status.program.ok_or_else(|| {
                    status
                        .problem
                        .unwrap_or_else(|| format!("{} was not found.", source.title()))
                })?;
                Ok(Program {
                    title: source.title().into(),
                    starter: Arc::new(ProgramStarter),
                    setup: ModelSetup {
                        source: *source,
                        program: path,
                        model: status.model,
                        effort: status.effort,
                        system: prompt::system(&crate::flow::schema::schema()),
                        home,
                    },
                })
            }
            Model::Program(path) => Ok(Program {
                title: "the vendor of the model it uses".into(),
                starter: Arc::new(program::Lines(path.clone())),
                setup: ModelSetup {
                    // This starter reads the system text and the home folder only.
                    source: ModelSource::ClaudeCode,
                    program: path.clone(),
                    model: String::new(),
                    effort: None,
                    system: prompt::system(&crate::flow::schema::schema()),
                    home,
                },
            }),
        }
    }

    /// A command of this program with the same booking options.
    fn command(&self, words: &[&str], more: &[&str]) -> String {
        let mut command: Vec<String> = [crate::command_name()]
            .iter()
            .chain(words)
            .map(|word| quoted(word))
            .collect();
        for name in BOOKING {
            for value in self.booking.values(name) {
                command.extend([format!("--{name}"), quoted(value)]);
            }
            if self.booking.has(name) {
                command.push(format!("--{name}"));
            }
        }
        command.extend(more.iter().map(|word| quoted(word)));
        command.join(" ")
    }
}

fn quoted(word: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_./:=,@%+".contains(&byte);
    if !word.is_empty() && word.bytes().all(plain) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

struct Program {
    /// Who gets the text: the agent's name, for the question before the start.
    title: String,
    starter: Arc<dyn ModelStarter>,
    setup: ModelSetup,
}

struct OnDevice<'held, 'run>(&'held mut Held<'run>);

impl Stage for OnDevice<'_, '_> {
    fn run(&mut self, flow: &Flow) -> Ran {
        let case = self.0.run(flow);
        match case.problem {
            None => Ran::Passed,
            Some(_) if self.0.lost() => Ran::Lost,
            Some(problem) if problem.kind == "product" || problem.before_touch => {
                Ran::Failed(problem.message)
            }
            Some(_) => Ran::Unknown,
        }
    }

    fn screen(&mut self) -> Option<String> {
        self.0.screen()
    }

    fn wait<Output>(
        &mut self,
        deadline: Instant,
        future: impl Future<Output = Output>,
    ) -> Waited<Output> {
        self.0.wait(deadline, future)
    }
}

enum Plan {
    /// Nothing to do: the record says what came of it.
    Keep(Record),
    /// The steps are there. Replay them without a model.
    Replay(Record),
    Model,
}

struct Job {
    outcome: usize,
    unit: Unit,
    plan: Plan,
}

struct Row {
    job: usize,
    record: Record,
    /// The exit status of a cause that has one of its own.
    exit: Option<i32>,
}

/// Return the checksum from this read so the writer can require those same bytes.
fn known(
    ledger: &Ledger,
    report: &Value,
    unit: &Unit,
    path: &Path,
) -> Result<(bool, Option<String>), String> {
    let Some(data) = files::existing(path)? else {
        return Ok((false, None));
    };
    let checksum = files::checksum(&data);
    let written = path
        .to_str()
        .and_then(|path| ledger.written.get(path))
        .is_some_and(|known| *known == checksum);
    // An unedited flow of the same source from before it had gaps.
    let imported = unit.test.is_empty()
        && report["output"]["path"] == json!(path)
        && report["output"]["sha256"] == json!(checksum);
    if written || imported {
        Ok((written, Some(checksum)))
    } else {
        Err(format!(
            "{} was not written by this import, or was edited. Keep it elsewhere, then run the command again.",
            path.display()
        ))
    }
}

fn keeps_assertions(unit: &Unit, record: &Record, mut doc: Value) -> bool {
    let Some(steps) = doc.get_mut("steps").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut counts = HashMap::new();
    for mut step in steps.drain(..) {
        units::normalize_timeout(&mut step);
        *counts.entry(step).or_insert(0usize) += 1;
    }
    unit.assertions.iter().all(|(&line, expected)| {
        let place = unit.place(line);
        if record.dropped.contains(&place) {
            return !record.covered.contains(&place);
        }
        let Some(step) = expected else {
            return false;
        };
        let Some(remaining) = counts.get_mut(step) else {
            return false;
        };
        if *remaining == 0 || !record.covered.contains(&place) {
            return false;
        }
        *remaining -= 1;
        true
    })
}

fn plan(unit: &Unit, report: &Value, accept: bool, target: &Target) -> Result<Plan, String> {
    let ledger = Ledger::of(report)?;
    let (published, _) = known(&ledger, report, unit, &unit.flow)?;
    let (candidate, _) = known(&ledger, report, unit, &unit.candidate)?;
    if unit.manual {
        return Ok(Plan::Keep(Record::new(
            unit,
            State::Stopped,
            "Review skipped or conditional steps, loops and unresolved lines. Give each test its own check before finishing it.",
        )));
    }
    let record = ledger
        .units
        .into_iter()
        .find(|record| record.test == unit.test);
    // A report from an older converter may have accepted a different step as
    // covering this line. Recheck saved bytes before trusting that checkpoint.
    if let Some(saved) = &record {
        let path = match saved.state {
            State::Finished => Some((&unit.flow, published)),
            State::Captured | State::Dropped => Some((&unit.candidate, candidate)),
            _ => None,
        };
        if let Some((path, written)) = path {
            if !written || saved.target.as_ref() != Some(target) {
                return Err(REVIEW_TARGET.into());
            }
            let data = files::existing(path)?.ok_or("The saved flow is gone.")?;
            let doc: Value = serde_yaml_ng::from_slice(&data).map_err(|_| REVIEW_TARGET)?;
            if doc["app_id"] != target.app {
                return Err(REVIEW_TARGET.into());
            }
            if !keeps_assertions(unit, saved, doc) {
                return Err("The saved flow does not preserve its source checks. Review it and import in a new folder.".into());
            }
        }
    }
    Ok(match record {
        Some(record) if record.state == State::Finished && published => Plan::Keep(record),
        Some(record) if record.state == State::Captured && candidate => Plan::Replay(record),
        Some(record) if record.state == State::Dropped && candidate => {
            if accept {
                Plan::Replay(record)
            } else {
                Plan::Keep(record)
            }
        }
        _ if unit.source.len() > units::MAX_SOURCE => Plan::Keep(Record::new(
            unit,
            State::Stopped,
            "The source is larger than 128 KiB. Split it, then import the parts.",
        )),
        _ => Plan::Model,
    })
}

pub(super) fn run(parsed: &Parsed, as_json: bool, token: Option<&str>) -> i32 {
    match finish(parsed, as_json, token) {
        Ok(code) => code,
        Err(problem) => problem.report(crate::command_name(), as_json),
    }
}

fn finish(parsed: &Parsed, as_json: bool, token: Option<&str>) -> Result<i32, Problem> {
    let options = Options::parse(parsed, token)?;
    let stop = CancellationToken::new();
    // Refuses wrong options and an unusable build before anything is written or asked.
    let fleet = options.fleet(&options.booking, &stop)?;
    let target = Target::selected(&fleet)?;
    let app = target.app.as_str();
    match (parsed.value("from"), target.platform.as_str()) {
        (Some("xcuitest"), "android") | (Some("espresso"), "ios") => {
            return Err("The build is for another platform than these tests.".into());
        }
        _ => {}
    }
    let mut outcomes = import(parsed)?;
    let mut jobs = Vec::new();
    for (index, outcome) in outcomes.iter().enumerate() {
        if outcome.report["complete"] == true {
            continue;
        }
        let units = units::units(outcome).ok_or_else(|| {
            format!(
                "Cannot read {} as a source.",
                outcome.paths.source.display()
            )
        })?;
        if outcome.report["draft"]["steps"][0]["launch"]["bundle_id"]
            .as_str()
            .is_some_and(|bundle| bundle != app)
            || outcome.report["source"]["format"] == "xcuitest"
                && units
                    .iter()
                    .any(|unit| super::code::swift_app_mismatch(&unit.source, app))
        {
            return Err(
                "The selected build is for a different app than this test launches.".into(),
            );
        }
        for unit in units {
            let plan = plan(
                &unit,
                &outcome.report,
                parsed.has("accept-dropped"),
                &target,
            )?;
            jobs.push(Job {
                outcome: index,
                unit,
                plan,
            });
        }
    }
    if units::collide(jobs.iter().map(|job| &job.unit)) {
        return Err("Two tests would write the same flow file. Import them separately.".into());
    }
    let mut left = options.units;
    for job in &mut jobs {
        if !matches!(job.plan, Plan::Model) {
            continue;
        }
        if job.unit.starts_clean && !options.booking.has("allow-clear-state") {
            return Err(format!(
                "{} clears the app's data. Add --allow-clear-state.",
                outcomes[job.outcome].paths.source.display()
            )
            .into());
        }
        if left == 0 {
            job.plan = Plan::Keep(Record::new(
                &job.unit,
                State::Deferred,
                "Left for a later run by --limit.",
            ));
        } else {
            left -= 1;
        }
    }
    let asked: Vec<_> = jobs
        .iter()
        .filter(|job| matches!(job.plan, Plan::Model))
        .collect();
    let program = if asked.is_empty() {
        None
    } else {
        let program = options.program()?;
        confirm(&options, &program, &asked, &outcomes, app)?;
        Some(program)
    };
    let signals =
        Signals::for_command(stop.clone()).map_err(|_| "Cannot listen for termination.")?;
    let mut work = Work {
        options: &options,
        stop: &stop,
        target: &target,
        ended: None,
    };
    let mut rows = Vec::new();
    for (index, job) in jobs.iter().enumerate() {
        let outcome = &mut outcomes[job.outcome];
        let (record, exit) = match (&job.plan, &program) {
            (Plan::Keep(record), _) => (record.clone(), None),
            _ if stop.is_cancelled() || work.ended.is_some() => (
                Record::new(&job.unit, State::Deferred, "Not started in this run."),
                work.ended,
            ),
            _ if !unchanged(outcome) => (
                Record::new(&job.unit, State::Deferred, SOURCE_CHANGED),
                None,
            ),
            (Plan::Replay(record), _) => work.replay(&job.unit, outcome, record.clone())?,
            (Plan::Model, Some(program)) => work.capture(&job.unit, outcome, program)?,
            (Plan::Model, None) => return Err("Missing model.".into()),
        };
        if !as_json {
            report(&options, outcome, &job.unit, &record);
        }
        rows.push(Row {
            job: index,
            record,
            exit,
        });
    }
    let code = signals.code().unwrap_or_else(|| status(&rows));
    if as_json {
        let units: Vec<_> = rows
            .iter()
            .map(|row| {
                let job = &jobs[row.job];
                entry(&options, &outcomes[job.outcome], &job.unit, &row.record)
            })
            .collect();
        println!(
            "{}",
            json!({"complete":code == exit::OK,"units":units,"converted":converted(&outcomes),"exit_code":code})
        );
    } else {
        for flow in converted(&outcomes) {
            println!("{}: converted without a gap", flow.display());
        }
    }
    Ok(code)
}

fn converted(outcomes: &[Outcome]) -> Vec<&Path> {
    outcomes
        .iter()
        .filter(|outcome| outcome.report["complete"] == true)
        .map(|outcome| outcome.paths.flow.as_path())
        .collect()
}

/// 0 when every unit is finished. When all the others share one cause that has a status of its
/// own, that status; else 1.
fn status(rows: &[Row]) -> i32 {
    let mut open = rows
        .iter()
        .filter(|row| row.record.state != State::Finished)
        .map(|row| row.exit);
    match open.next() {
        None => exit::OK,
        Some(first) => first
            .filter(|_| open.all(|other| other == first))
            .unwrap_or(exit::FAILED),
    }
}

/// Says what will go where, and asks. Nothing was booked and no program started before this.
fn confirm(
    options: &Options<'_>,
    program: &Program,
    jobs: &[&Job],
    outcomes: &[Outcome],
    app: &str,
) -> Result<(), String> {
    if options.parsed.has("yes") {
        return Ok(());
    }
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        return Err("--finish-with needs --yes when there is no terminal to ask on. It sends the test's source and the screen's text to the vendor of the chosen agent.".into());
    }
    let mut text = String::from("To finish with the agent, one at a time:\n");
    for job in jobs {
        text.push_str(&format!("  {}\n", label(&outcomes[job.outcome], &job.unit)));
    }
    let mut pool: Vec<String> = Vec::new();
    for name in BOOKING {
        if matches!(
            *name,
            "hub" | "build" | "secret" | "within" | "timeout" | "typing"
        ) || *name == crate::token::OPTION.long
        {
            continue;
        }
        pool.extend(
            options
                .booking
                .values(name)
                .iter()
                .map(|value| format!("{name} {value}")),
        );
        if options.booking.has(name) {
            pool.push((*name).to_owned());
        }
    }
    text.push_str(&format!(
        "Devices: {}. Each flow is replayed on another device with {DISPOSABLE}.\n",
        if pool.is_empty() {
            "the one flow run would choose".to_owned()
        } else {
            pool.join(", ")
        }
    ));
    text.push_str(&format!(
        "Build: {} ({app})\nAgent: {}\n",
        options.booking.value("build").unwrap_or_default(),
        program.setup.program.display()
    ));
    text.push_str(&format!(
        "The test's source and the text on the screen go to {}, under your own plan and its terms.\nContinue? [y/N] ",
        program.title
    ));
    let mut out = std::io::stderr();
    let mut answer = String::new();
    out.write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .and_then(|()| std::io::stdin().read_line(&mut answer))
        .map_err(|_| "Cannot ask on this terminal. Use --yes.")?;
    if matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
        Ok(())
    } else {
        Err("Not confirmed. No device was booked and the agent was not started.".into())
    }
}

fn label(outcome: &Outcome, unit: &Unit) -> String {
    let source = outcome.paths.source.display();
    match unit.lines {
        Some((first, last)) => format!("{source} {} (lines {first} to {last})", unit.test),
        None => source.to_string(),
    }
}

struct Work<'a> {
    options: &'a Options<'a>,
    stop: &'a CancellationToken,
    target: &'a Target,
    /// The status of a cause that also stops every later unit: no device, no hub, no access.
    ended: Option<i32>,
}

type Outcomes = Result<(Record, Option<i32>), Problem>;

impl Work<'_> {
    /// Keeps the record in the report, with what was written for the unit.
    fn save(
        &self,
        outcome: &mut Outcome,
        record: &Record,
        written: Option<(&Path, &str)>,
    ) -> Result<(), String> {
        let mut ledger = Ledger::of(&outcome.report)?;
        ledger.put(record);
        if let Some((path, checksum)) = written
            && let Some(path) = path.to_str()
        {
            ledger.written.insert(path.into(), checksum.into());
        }
        files::set_finish(&outcome.paths.report, &mut outcome.report, json!(ledger))
    }

    /// Writes a flow or a candidate over what this import wrote there before, or nothing else.
    fn write(
        &self,
        outcome: &mut Outcome,
        unit: &Unit,
        record: &Record,
        path: &Path,
        yaml: &str,
    ) -> Result<(), String> {
        let (_, before) = known(&Ledger::of(&outcome.report)?, &outcome.report, unit, path)?;
        self.save(
            outcome,
            record,
            Some((path, &files::checksum(yaml.as_bytes()))),
        )?;
        files::save_finished(path, yaml, before)
    }

    fn capture(&mut self, unit: &Unit, outcome: &mut Outcome, program: &Program) -> Outcomes {
        let clear = self.options.booking.has("allow-clear-state");
        let name = if unit.test.is_empty() {
            unit.flow
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("import")
        } else {
            &unit.test
        };
        let head = format!(
            "version: 1\nname: {}\napp_id: {}\nsteps:\n",
            json!(name),
            json!(self.target.app)
        );
        let opening = if unit.starts_clean {
            vec![json!("clear_state"), json!("launch")]
        } else {
            vec![json!("launch")]
        };
        let clean = if clear {
            vec![json!("clear_state"), json!("launch")]
        } else {
            vec![json!({"launch":{"bundle_id":self.target.app,"terminate_running":true}})]
        };
        let secrets: Vec<_> = self.options.secrets.keys().map(String::as_str).collect();
        let first = prompt::First {
            format: self.options.parsed.value("from").unwrap_or_default(),
            app: &self.target.app,
            platform: &self.target.platform,
            source: &unit.source,
            part: unit
                .lines
                .map(|(first, last)| (unit.test.as_str(), first, last)),
            assertions: &unit.assertions,
            converted: &unit.converted,
            opening: &opening,
            secrets: &secrets,
        }
        .text();
        let start = Instant::now();
        let booked = (|| {
            let mut fleet = self.options.fleet(&self.options.booking, self.stop)?;
            self.target.recheck(&fleet)?;
            let flow = Flow::parse("unit", &talk::yaml(&head, &clean), &Bindings::new())?;
            fleet.validate(&flow, &self.options.secrets)?;
            runner::with_device(
                &fleet,
                self.options.within,
                self.options.typing,
                &self.options.secrets,
                clear,
                |held| {
                    let task = Task {
                        app: &self.target.app,
                        head: &head,
                        opening: &opening,
                        clean: &clean,
                        assertions: &unit.assertions,
                        source: &unit.source,
                        first,
                        secrets: &self.options.secrets,
                        deadline: Instant::now() + self.options.limit,
                    };
                    talk::talk(
                        &task,
                        program.starter.as_ref(),
                        &program.setup,
                        &mut OnDevice(held),
                    )
                },
            )
        })();
        let (result, released) = match booked {
            Ok(done) => done,
            Err(_) if self.stop.is_cancelled() => {
                return Ok((
                    Record::new(
                        unit,
                        State::Deferred,
                        "Interrupted before a device was ready.",
                    ),
                    None,
                ));
            }
            Err(problem) => {
                diagnostic!("{}", problem.message());
                let status = problem.exit_status();
                self.ended = Some(status);
                return Ok((
                    Record::new(unit, State::Deferred, "No device could be prepared for it."),
                    Some(status),
                ));
            }
        };
        if !released && !self.stop.is_cancelled() {
            diagnostic!("The Mac did not confirm the release of the device this was written on.");
        }
        let complete = matches!(result.end, End::Done | End::NeedsSecret(_));
        let end = if self.stop.is_cancelled() && !complete {
            &End::Interrupted
        } else {
            &result.end
        };
        let (state, reason, secret) = verdict(end, !result.dropped.is_empty());
        let mut record = Record {
            target: Some(self.target.clone()),
            steps: result.steps.len(),
            covered: unit.places(&result.covered),
            dropped: unit.places(&result.dropped),
            turns: result.turns,
            minutes: minutes(start),
            secret,
            ..Record::new(unit, state, reason)
        };
        if state == State::Deferred {
            return Ok((record, None));
        }
        if !matches!(state, State::Captured | State::Dropped) {
            self.save(outcome, &record, None)?;
            return Ok((record, None));
        }
        let yaml = talk::yaml(&head, &result.steps);
        self.write(outcome, unit, &record, &unit.candidate, &yaml)?;
        if state == State::Dropped || record.secret.is_some() {
            return Ok((record, None));
        }
        record.minutes = 0.0;
        let (mut record, exit) = self.replay(unit, outcome, record)?;
        record.minutes = minutes(start);
        self.save(outcome, &record, None)?;
        Ok((record, exit))
    }

    /// Runs the candidate's exact bytes on a newly booked disposable device, and publishes them
    /// when they pass and the source is still the one they were written for.
    fn replay(&mut self, unit: &Unit, outcome: &mut Outcome, record: Record) -> Outcomes {
        let start = Instant::now();
        let mut record = record;
        record.failed_step = None;
        let data = files::existing(&unit.candidate)?.ok_or("The candidate flow is gone.")?;
        let checksum = files::checksum(&data);
        if !wrote(
            &outcome.report["finish"],
            &unit.candidate,
            Some(checksum.as_str()),
        ) {
            return Err(CANDIDATE_CHANGED.into());
        }
        let yaml = String::from_utf8(data).map_err(|_| "The candidate flow changed.")?;
        // The source may have changed while the agent was working, or while
        // the replay was running. Check it on both sides of that booking.
        let replay = if unchanged(outcome) {
            self.passes(unit, &yaml, &mut record)
        } else {
            Err(Replay::NotRun(SOURCE_CHANGED, None))
        };
        let (state, reason, exit) = match replay {
            Ok(()) if !unchanged(outcome) => (record.state, SOURCE_CHANGED, None),
            Ok(()) if files::existing(&unit.candidate)?.as_deref() != Some(yaml.as_bytes()) => {
                return Err(CANDIDATE_CHANGED.into());
            }
            Ok(()) => (State::Finished, "", None),
            Err(Replay::Failed) => (State::Failed, "The replay failed.", None),
            Err(Replay::NotRun(reason, exit)) => (record.state, reason, exit),
        };
        record.minutes += minutes(start);
        record.reason = reason.into();
        if state == State::Finished {
            let resting = record.state;
            record.state = state;
            record.secret = None;
            if let Err(error) = self.write(outcome, unit, &record, &unit.flow, &yaml) {
                record.state = resting;
                self.save(outcome, &record, None)?;
                return Err(error.into());
            }
            // An edit while saving the report or flow still belongs to the person.
            let _ = files::discard_candidate(&unit.candidate, yaml.as_bytes());
        } else {
            record.state = state;
            self.save(outcome, &record, None)?;
        }
        Ok((record, exit))
    }

    fn passes(&self, unit: &Unit, yaml: &str, record: &mut Record) -> Result<(), Replay> {
        const DEVICE: &str = "The replay did not run to its end. Run the command again to repeat it without the agent.";
        let not_run = |problem: Problem| {
            diagnostic!("{}", problem.message());
            Replay::NotRun(DEVICE, Some(problem.exit_status()))
        };
        let mut booking = self
            .options
            .booking
            .handed_on(self.options.booking.positionals.clone(), BOOKING);
        let asked = booking.value("capabilities").unwrap_or_default().to_owned();
        if !asked.split(',').any(|name| name.trim() == DISPOSABLE) {
            let all = if asked.is_empty() {
                DISPOSABLE.to_owned()
            } else {
                format!("{asked},{DISPOSABLE}")
            };
            booking.set_value("capabilities", all);
        }
        let mut fleet = self.options.fleet(&booking, self.stop).map_err(not_run)?;
        self.target
            .recheck(&fleet)
            .map_err(|reason| Replay::NotRun(reason, Some(exit::USAGE)))?;
        let path = unit.flow.to_string_lossy();
        let flow = Flow::parse_observed(&path, yaml, &Bindings::new(), fleet.bundle(), |_| {})
            .map_err(|error| not_run(error.into()))?;
        if let Some(name) = flow
            .steps
            .iter()
            .filter_map(Step::secret)
            .find(|name| !self.options.secrets.contains_key(*name))
        {
            record.secret = Some(name.to_owned());
            return Err(Replay::NotRun(NO_SECRET, None));
        }
        record.secret = None;
        if fleet.skip(0, &flow) {
            return Err(Replay::NotRun(
                "The flow was written for another app than this build's.",
                Some(exit::USAGE),
            ));
        }
        fleet
            .validate(&flow, &self.options.secrets)
            .map_err(|error| not_run(error.into()))?;
        let mut cases = [Case::new(&flow)];
        let mut recording = Recording::default();
        let run = runner::Options {
            retries: 0,
            within: self.options.within,
            private: true,
            typing: self.options.typing,
            secrets: &self.options.secrets,
            artifacts: Path::new(crate::defaults::ARTIFACTS_FOLDER),
            devices: &[],
            each_device: false,
            exact_devices: false,
            stop: None,
        };
        runner::run_fleet(
            std::slice::from_ref(&flow),
            &mut cases,
            run,
            fleet,
            &mut recording,
        );
        let [case] = &cases;
        match &case.problem {
            _ if self.stop.is_cancelled() => Err(Replay::NotRun(DEVICE, None)),
            None if case.status == "passed" && !recording.release_unconfirmed => Ok(()),
            None => Err(Replay::NotRun(
                "The replay passed, but the Mac did not confirm the device's release.",
                None,
            )),
            Some(problem) if problem.kind == "product" => {
                record.failed_step = case
                    .steps
                    .last()
                    .map(|step| (case.steps.len(), step.name.clone()));
                Err(Replay::Failed)
            }
            // Before the first step the sentence is a refusal of the booking, with its status.
            Some(problem) if case.steps.is_empty() => {
                Err(not_run(runner::refused_as(&problem.message)))
            }
            Some(_) => Err(Replay::NotRun(DEVICE, None)),
        }
    }
}

const NO_SECRET: &str = "A private value is missing.";

enum Replay {
    Failed,
    NotRun(&'static str, Option<i32>),
}

fn minutes(start: Instant) -> f64 {
    (start.elapsed().as_secs_f64() / 6.0).round() / 10.0
}

/// Whether every source file still has the text the report was made from.
fn unchanged(outcome: &Outcome) -> bool {
    let revisions = outcome.report["source"]["revisions"].as_array();
    revisions.is_some_and(|revisions| {
        revisions.len() == outcome.files.len()
            && outcome.files.iter().zip(revisions).all(|(file, known)| {
                let now = files::read(file).map(|text| files::checksum(text.as_bytes()));
                json!(now) == *known
            })
    })
}

fn verdict(end: &End, dropped: bool) -> (State, &'static str, Option<String>) {
    let complete = if dropped {
        State::Dropped
    } else {
        State::Captured
    };
    match end {
        End::Done if dropped => (
            complete,
            "Assertions were dropped. Read them in the source, then accept them with --accept-dropped.",
            None,
        ),
        End::Done => (complete, "", None),
        End::NeedsSecret(name) => (complete, NO_SECRET, Some(name.clone())),
        End::StoppedForSecret(name) => (State::Stopped, NO_SECRET, Some(name.clone())),
        End::Asked => (
            State::Stopped,
            "The agent says that only a person can go on.",
            None,
        ),
        End::Turns => (State::Stopped, "The agent used all 120 turns.", None),
        End::Unknown => (
            State::Stopped,
            "It stayed unknown whether an action reached the device.",
            None,
        ),
        End::TimedOut => (State::TimedOut, "The time for this test is used up.", None),
        End::Model => (
            State::ModelError,
            "The agent ended, did not answer, or did not answer in the expected form.",
            None,
        ),
        End::Device => (
            State::Stopped,
            "The app could not be opened, or the device was lost.",
            None,
        ),
        End::Interrupted => (State::Deferred, "Interrupted.", None),
    }
}

/// The command that brings this unit further, when there is one.
fn next(options: &Options<'_>, unit: &Unit, record: &Record) -> Option<String> {
    if record.state == State::Finished {
        return Some(options.command(&["flow", "run", unit.flow.to_str()?], &[]));
    }
    if unit.manual || unit.source.len() > units::MAX_SOURCE {
        return None;
    }
    let secret = record.secret.as_deref().map(|name| ["--secret", name]);
    let mut more: Vec<&str> = secret.iter().flatten().copied().collect();
    if let Some(out) = options.parsed.value("out") {
        more.extend(["--out", out]);
    }
    if let Some(minutes) = options.parsed.value("minutes") {
        more.extend(["--minutes", minutes]);
    }
    if let Some(limit) = options.parsed.value("limit") {
        more.extend(["--limit", limit]);
    }
    for pair in options.parsed.values("env") {
        more.extend(["--env", pair]);
    }
    if record.state == State::Dropped {
        more.push("--accept-dropped");
    }
    // The same inputs again: the place of a flow follows from all of them.
    let mut words = vec!["flow", "import"];
    words.extend(options.parsed.positionals[1..].iter().map(String::as_str));
    words.extend([
        "--from",
        options.parsed.value("from")?,
        "--finish-with",
        options.parsed.value("finish-with")?,
    ]);
    Some(options.command(&words, &more))
}

/// The finish protocol identifies distinct source lines. An offline import
/// may count the same line more than once when it expands a repeated block.
#[derive(Default, Serialize)]
struct AssertionLines {
    source: usize,
    covered: usize,
    manual: usize,
    dropped: usize,
    pending: usize,
}

fn assertion_lines(unit: &Unit, record: &Record) -> AssertionLines {
    let mut counts = AssertionLines {
        source: unit.assertions.len(),
        ..AssertionLines::default()
    };
    for (&line, step) in &unit.assertions {
        let place = unit.place(line);
        if record.dropped.contains(&place) {
            counts.dropped += 1;
        } else if unit.manual || step.is_none() {
            counts.manual += 1;
        } else if record.covered.contains(&place) {
            counts.covered += 1;
        } else {
            counts.pending += 1;
        }
    }
    counts
}

fn entry(options: &Options<'_>, outcome: &Outcome, unit: &Unit, record: &Record) -> Value {
    let candidate = matches!(
        record.state,
        State::Captured | State::Dropped | State::Failed
    );
    json!({
        "source": outcome.paths.source,
        "test": (!unit.test.is_empty()).then_some(&unit.test),
        "state": record.state,
        "reason": (!record.reason.is_empty()).then_some(&record.reason),
        "flow": (record.state == State::Finished).then_some(&unit.flow),
        "candidate": candidate.then_some(&unit.candidate),
        "report": outcome.paths.report,
        "steps": record.steps,
        "covered": record.covered,
        "dropped": record.dropped,
        "assertionLines": assertion_lines(unit,record),
        "failedStep": record.failed_step.as_ref().map(|(number, name)| json!({"number":number,"name":name})),
        "secret": record.secret,
        "turns": record.turns,
        "minutes": record.minutes,
        "next": next(options, unit, record),
    })
}

fn report(options: &Options<'_>, outcome: &Outcome, unit: &Unit, record: &Record) {
    let state = json!(record.state);
    let state = state.as_str().unwrap_or_default().replace('_', " ");
    println!("{}: {state}", label(outcome, unit));
    if record.state == State::Finished {
        println!("  flow: {}", unit.flow.display());
    }
    if !record.reason.is_empty() {
        println!("  {}", record.reason);
    }
    if let Some((number, name)) = &record.failed_step {
        println!("  failed at step {number} ({name})");
    }
    let counts = assertion_lines(unit, record);
    println!(
        "  {} source assertion lines, {} covered, {} manual, {} dropped, {} pending",
        counts.source, counts.covered, counts.manual, counts.dropped, counts.pending
    );
    if record.turns > 0 {
        println!(
            "  {} steps, {} turns, {} minutes",
            record.steps, record.turns, record.minutes
        );
    }
    let lines: BTreeSet<String> = record
        .dropped
        .iter()
        .map(|line| match line {
            Value::String(place) => place.clone(),
            line => format!("{}:{line}", outcome.paths.source.display()),
        })
        .collect();
    for line in lines {
        println!("  dropped assertion: {line}");
    }
    if let Some(command) = next(options, unit, record) {
        println!("  next: {command}");
    }
}
