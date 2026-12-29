//! The conversation in which a model writes the missing steps of one unit. Tether runs every
//! step itself: the model has no tools, and what it writes counts only after the flow parser and
//! the device accepted it.
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::time::Instant;

use serde::Deserialize;
use serde_json::{Value, json};
use tether_core::flow::selector::Snapshot;
use tether_core::goal::{Conversation, ModelError, ModelSetup, ModelStarter, Piece};
use tether_core::tools::Tool;
use tether_core::ui::role_key;

use super::prompt::lines;
use crate::flow::format::{Action, Flow, Step};
use crate::flow::runner::Waited;
use crate::flow::{Bindings, replay};

pub(super) const MAX_TURNS: usize = 120;
const MAX_RESTARTS: usize = 3;
const MAX_ANSWER: usize = 64 * 1024;
const MAX_LINES: usize = 20;
const MAX_SCREEN: usize = 32 * 1024;
/// Room for what a step's result says, so that a long parser message cannot grow a turn.
const MAX_RESULT: usize = 2 * 1024;

const FORMS: &str = "Not accepted, and nothing ran. Answer with JSON objects only, one per line, each with one of step, undo, restart, drop, done or stop.";

/// What running one or more steps came to.
pub(super) enum Ran {
    Passed,
    /// The device answered: the step did not do what it says.
    Failed(String),
    /// The step may or may not have reached the device.
    Unknown,
    Lost,
}

/// The device a unit is worked out on.
pub(super) trait Stage {
    fn run(&mut self, flow: &Flow) -> Ran;
    fn screen(&mut self) -> Option<String>;
    fn wait<Output>(
        &mut self,
        deadline: Instant,
        future: impl Future<Output = Output>,
    ) -> Waited<Output>;
}

pub(super) struct Task<'a> {
    pub app: &'a str,
    /// The flow file up to and with `steps:`.
    pub head: &'a str,
    /// The first steps of the flow. The model cannot change them.
    pub opening: &'a [Value],
    /// The steps that open the app afresh on the held device.
    pub clean: &'a [Value],
    pub assertions: &'a super::units::Assertions,
    pub source: &'a str,
    pub first: String,
    /// The values Tether may type, by name.
    pub secrets: &'a Bindings,
    pub deadline: Instant,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum End {
    Done,
    /// Everything is there but a value nobody passed.
    NeedsSecret(String),
    /// The model cannot go on without this value.
    StoppedForSecret(String),
    /// The model asks for a person.
    Asked,
    Turns,
    /// An action's outcome stayed unknown and no restart was left.
    Unknown,
    TimedOut,
    Model,
    /// The app could not be opened, or the hold ended.
    Device,
    Interrupted,
}

struct Taken {
    value: Value,
    covers: BTreeSet<usize>,
    asserts: bool,
}

pub(super) struct Result {
    pub end: End,
    pub steps: Vec<Value>,
    pub covered: BTreeSet<usize>,
    pub dropped: BTreeSet<usize>,
    pub turns: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    step: Option<Value>,
    #[serde(default)]
    covers: Vec<usize>,
    undo: Option<bool>,
    restart: Option<bool>,
    drop: Option<usize>,
    reason: Option<String>,
    done: Option<bool>,
    stop: Option<String>,
}

enum Asked {
    Step(Value, Vec<usize>),
    Undo,
    Restart,
    Drop(usize),
    Done,
    Stop,
}

impl Line {
    fn asked(self) -> Option<Asked> {
        let covers = !self.covers.is_empty();
        let reason = self.reason.is_some();
        let asked = match self {
            Line {
                step: Some(step),
                undo: None,
                restart: None,
                drop: None,
                done: None,
                stop: None,
                covers,
                ..
            } => (!reason).then_some(Asked::Step(step, covers)),
            Line {
                step: None,
                undo: Some(true),
                restart: None,
                drop: None,
                done: None,
                stop: None,
                ..
            } => (!reason).then_some(Asked::Undo),
            Line {
                step: None,
                undo: None,
                restart: Some(true),
                drop: None,
                done: None,
                stop: None,
                ..
            } => (!reason).then_some(Asked::Restart),
            Line {
                step: None,
                undo: None,
                restart: None,
                drop: Some(line),
                done: None,
                stop: None,
                reason,
                ..
            } => reason
                .filter(|text| !text.trim().is_empty())
                .map(|_| Asked::Drop(line)),
            Line {
                step: None,
                undo: None,
                restart: None,
                drop: None,
                done: Some(true),
                stop: None,
                ..
            } => (!reason).then_some(Asked::Done),
            Line {
                step: None,
                undo: None,
                restart: None,
                drop: None,
                done: None,
                stop: Some(_),
                ..
            } => (!reason).then_some(Asked::Stop),
            _ => None,
        }?;
        (!covers || matches!(asked, Asked::Step(..))).then_some(asked)
    }
}

/// The whole answer, or nothing when any part of it is not one of the forms.
fn read(answer: &str) -> Option<Vec<Asked>> {
    let plain: String = answer
        .lines()
        .filter(|line| !line.trim_start().starts_with("```"))
        .flat_map(|line| [line, "\n"])
        .collect();
    let asked = serde_json::Deserializer::from_str(&plain)
        .into_iter::<Line>()
        .take(MAX_LINES + 1)
        .map(|line| line.ok()?.asked())
        .collect::<Option<Vec<_>>>()?;
    (1..=MAX_LINES).contains(&asked.len()).then_some(asked)
}

async fn answer(
    conversation: &mut dyn Conversation,
    message: &str,
) -> std::result::Result<Option<String>, ModelError> {
    conversation.send(message).await?;
    let mut text = String::new();
    let mut whole = true;
    loop {
        match conversation.next().await? {
            Piece::Text(more) if whole && text.len() + more.len() <= MAX_ANSWER => {
                text.push_str(&more);
            }
            Piece::Text(_) => whole = false,
            Piece::End => return Ok(whole.then_some(text)),
        }
    }
}

/// Replaces every known private value by its name, the longest first.
pub(super) fn redact(text: &str, secrets: &Bindings) -> String {
    let mut known = BTreeMap::new();
    for (name, value) in secrets.iter().filter(|(_, value)| !value.is_empty()) {
        known.insert(value.clone(), name);
        // The same value as it reads inside a JSON string.
        let quoted = json!(value).to_string();
        known.insert(quoted[1..quoted.len() - 1].to_owned(), name);
    }
    let mut known: Vec<_> = known.into_iter().collect();
    known.sort_by_key(|(value, _)| std::cmp::Reverse(value.len()));
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    'text: while let Some(character) = rest.chars().next() {
        for (value, name) in &known {
            if let Some(after) = rest.strip_prefix(value.as_str()) {
                output.push_str(&format!("[secret {name}]"));
                rest = after;
                continue 'text;
            }
        }
        output.push(character);
        rest = &rest[character.len_utf8()..];
    }
    output
}

/// The screen for the model: one element per line, without private values.
pub(super) fn screen_text(tree: Option<&str>, secrets: &Bindings) -> String {
    const UNREADABLE: &str = "The screen cannot be read now.";
    let Some(tree) = tree.filter(|text| serde_json::from_str::<Snapshot>(text).is_ok()) else {
        return UNREADABLE.into();
    };
    let Ok(mut tree) = serde_json::from_str::<Value>(tree) else {
        return UNREADABLE.into();
    };
    let mut text = format!("Screen {}, elements:\n", tree["screen"]);
    let Some(elements) = tree["elements"].as_array_mut() else {
        return UNREADABLE.into();
    };
    for element in elements {
        let role = role_key(element["role"].as_str().unwrap_or_default());
        if element["secure"] == true || matches!(role.as_str(), "securetextfield" | "password") {
            element["value"] = json!("[hidden]");
        }
        let line = redact(&element.to_string(), secrets);
        if text.len() + line.len() > MAX_SCREEN {
            text.push_str("More elements were left out here. Scroll to reach what is missing.\n");
            break;
        }
        text.push_str(&line);
        text.push('\n');
    }
    text
}

/// The flow file of `steps`: the bytes that run, are replayed and are published.
pub(super) fn yaml<'a>(head: &str, steps: impl IntoIterator<Item = &'a Value>) -> String {
    let mut text = head.to_owned();
    for step in steps {
        text.push_str(&format!("  - {step}\n"));
    }
    text
}

fn asserts(step: &Step) -> bool {
    matches!(step.action, Action::Assert(_)) || step.expect.is_some()
}

/// What may not stand beside an app ID or an address, or the source names a longer one.
const ADDRESS: &str = "-._@:%";
/// The same for a variable's name.
const VARIABLE: &str = "_";

/// Whether `source` has `word` as a whole, not as a part of something longer.
fn names(source: &str, word: &str, joined: &str) -> bool {
    let part = |character: char| character.is_alphanumeric() || joined.contains(character);
    !word.is_empty()
        && source.match_indices(word).any(|(start, _)| {
            !source[..start].ends_with(part) && !source[start + word.len()..].starts_with(part)
        })
}

/// Why a step may not run on this device, when it leaves the app under test.
fn leaves(step: &Step, app: &str, source: &str) -> Option<&'static str> {
    let Action::Call { tool, args, .. } = &step.action else {
        return None;
    };
    match tool {
        Tool::ClearAppData => {
            Some("clear_state is not yours to write. Use {\"restart\": true} for a clean app.")
        }
        Tool::LaunchApp if args["bundle_id"] != app => {
            Some("Only the app under test may be opened.")
        }
        Tool::TerminateApp
            if args["bundle_id"]
                .as_str()
                .is_none_or(|other| other != app && !names(source, other, ADDRESS)) =>
        {
            Some("The test does not name that app.")
        }
        Tool::OpenUrl => {
            let url = args["url"].as_str().unwrap_or_default();
            let target = match url.split_once("://") {
                Some((scheme, rest)) => {
                    let host = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
                    format!("{scheme}://{host}")
                }
                None => url.to_owned(),
            };
            (!names(source, &target, ADDRESS))
                .then_some("The test does not name the host of that link.")
        }
        _ => None,
    }
}

struct Talk<'a, S> {
    task: &'a Task<'a>,
    stage: &'a mut S,
    taken: Vec<Taken>,
    dropped: BTreeSet<usize>,
    restarts: usize,
    /// The value the last step needs and nobody passed.
    missing: Option<String>,
    /// The last action may or may not have happened: nothing may follow it on this device.
    unknown: bool,
}

enum Next {
    /// Go on with the next line of the answer.
    On(String),
    /// Leave the rest of the answer out: it was written for another state.
    Halt(String),
    End(End),
}

impl<S: Stage> Talk<'_, S> {
    fn covered(&self) -> BTreeSet<usize> {
        self.taken
            .iter()
            .filter(|step| step.asserts)
            .flat_map(|step| step.covers.iter().copied())
            .collect()
    }

    fn open(&mut self) -> std::result::Result<(), End> {
        let text = yaml(self.task.head, self.task.clean);
        let flow = Flow::parse("unit", &text, &Bindings::new()).map_err(|_| End::Device)?;
        match self.stage.run(&flow) {
            Ran::Passed => Ok(()),
            _ => Err(End::Device),
        }
    }

    fn act(&mut self, asked: Asked) -> Next {
        if self.unknown && !matches!(asked, Asked::Restart | Asked::Stop) {
            return if self.restarts == MAX_RESTARTS {
                Next::End(End::Unknown)
            } else {
                Next::Halt("Not run. The last action may or may not have reached the device. Answer {\"restart\": true}.".into())
            };
        }
        match asked {
            Asked::Step(value, covers) => self.step(value, covers),
            Asked::Undo => {
                if self.taken.pop().is_none() {
                    return Next::Halt("There is no step of yours to undo.".into());
                }
                self.missing = None;
                Next::On("The last step is out of the flow. The device was not rolled back.".into())
            }
            Asked::Restart if self.restarts == MAX_RESTARTS => {
                if self.unknown {
                    Next::End(End::Unknown)
                } else {
                    Next::Halt("No restart is left. Go on from here, or stop.".into())
                }
            }
            Asked::Restart => {
                self.restarts += 1;
                self.taken.clear();
                self.missing = None;
                self.unknown = false;
                match self.open() {
                    Ok(()) => Next::Halt("The app was opened again. Your steps are gone and the flow has only its opening steps.".into()),
                    Err(end) => Next::End(end),
                }
            }
            Asked::Drop(line) => {
                if !self.task.assertions.contains_key(&line) {
                    return Next::Halt(format!("Line {line} is not one of the assertion lines."));
                }
                self.dropped.insert(line);
                Next::On(format!("Assertion line {line} is dropped."))
            }
            Asked::Done => self.done(),
            Asked::Stop => Next::End(match self.missing.take() {
                Some(name) => End::StoppedForSecret(name),
                None => End::Asked,
            }),
        }
    }

    fn done(&mut self) -> Next {
        let covered = self.covered();
        let open: Vec<_> = self
            .task
            .assertions
            .keys()
            .copied()
            .filter(|line| !covered.contains(line) && !self.dropped.contains(line))
            .collect();
        let complete = open.is_empty() && self.taken.iter().any(|step| step.asserts);
        match (complete, self.missing.take()) {
            (true, None) => Next::End(End::Done),
            (true, Some(name)) => Next::End(End::NeedsSecret(name)),
            (false, Some(name)) => Next::End(End::StoppedForSecret(name)),
            (false, None) if open.is_empty() => Next::Halt(
                "Not done: the flow checks nothing yet. Add visible, absent, field_value or a touch with expect.".into(),
            ),
            (false, None) => Next::Halt(format!(
                "Not done: assertion lines {} are neither covered by a checking step nor dropped.",
                lines(&open)
            )),
        }
    }

    fn step(&mut self, mut value: Value, covers: Vec<usize>) -> Next {
        super::units::normalize_timeout(&mut value);
        if let Some(name) = self.missing.take() {
            // Whatever comes next depends on text that was never typed.
            return Next::End(End::StoppedForSecret(name));
        }
        let refused = |why: &str| Next::Halt(format!("Not accepted, and it did not run. {why}"));
        let task = self.task;
        let written = value.to_string();
        if redact(&written, task.secrets) != written {
            return refused("The step holds a private value. Write its name as a secret.");
        }
        let steps = task
            .opening
            .iter()
            .chain(self.taken.iter().map(|step| &step.value))
            .chain([&value]);
        let mut flow = match Flow::parse("unit", &yaml(task.head, steps), &Bindings::new()) {
            Ok(flow) => flow,
            Err(error) => return refused(&short(&error)),
        };
        let Some(step) = flow.steps.pop() else {
            return refused("");
        };
        if let Some(why) = leaves(&step, task.app, task.source) {
            return refused(why);
        }
        let checks = asserts(&step);
        let covers: BTreeSet<_> = covers
            .into_iter()
            .filter(|line| task.assertions.contains_key(line))
            .collect();
        if !checks && !covers.is_empty() {
            return refused(
                "This step checks nothing, so it cannot cover an assertion line. Use visible, absent, field_value or a touch with expect.",
            );
        }
        if covers.len() > 1 {
            return refused("Each source assertion needs its own checking step.");
        }
        if let Some(line) = covers.first() {
            match &task.assertions[line] {
                None => {
                    return refused(
                        "This source assertion has no known equivalent. Stop for review or report the dropped line.",
                    );
                }
                Some(expected) if *expected != value => {
                    return refused(
                        "Keep the exact checking step for this line, including the selector, state and deadline.",
                    );
                }
                Some(_) => {}
            }
        }
        let missing = step
            .secret()
            .filter(|name| !task.secrets.contains_key(*name))
            .map(str::to_owned);
        if let Some(name) = &missing
            && !names(task.source, name, VARIABLE)
        {
            return refused("The test has no private variable with that name.");
        }
        let name = step.name.clone();
        flow.steps.clear();
        flow.expect_lines.clear();
        flow.steps.push(step);
        let taken = Taken {
            value,
            covers,
            asserts: checks,
        };
        if let Some(missing) = missing {
            self.missing = Some(missing);
            self.taken.push(taken);
            return Next::Halt("The step is in the flow, but nothing was typed: the person did not pass this value. If nothing else is missing, answer {\"done\": true}. Otherwise answer {\"stop\": \"value missing\"}.".into());
        }
        if let Err(why) = replay::validate_fleet(&flow, task.secrets) {
            return refused(&why);
        }
        match self.stage.run(&flow) {
            Ran::Passed => {
                self.taken.push(taken);
                Next::On(format!("{name}: passed, and in the flow."))
            }
            Ran::Failed(why) => Next::Halt(format!(
                "{name}: failed, and not in the flow. {}",
                short(&why)
            )),
            Ran::Unknown if checks && flow.steps[0].expect.is_none() => Next::Halt(format!(
                "{name}: the device gave no answer. The step is not in the flow."
            )),
            Ran::Unknown => {
                self.unknown = true;
                if self.restarts == MAX_RESTARTS {
                    return Next::End(End::Unknown);
                }
                Next::Halt(format!(
                    "{name}: it is not known whether this reached the device. The step is not in the flow and will not be repeated. Answer {{\"restart\": true}}."
                ))
            }
            Ran::Lost => Next::End(End::Device),
        }
    }
}

fn short(text: &str) -> String {
    let mut end = text.len().min(MAX_RESULT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// Works out one unit on `stage`. The conversation ends with this function, whatever happens.
pub(super) fn talk(
    task: &Task<'_>,
    starter: &dyn ModelStarter,
    setup: &ModelSetup,
    stage: &mut impl Stage,
) -> Result {
    let mut talk = Talk {
        task,
        stage,
        taken: Vec::new(),
        dropped: BTreeSet::new(),
        restarts: 0,
        missing: None,
        unknown: false,
    };
    let mut turns = 0;
    let end = turn(&mut talk, starter, setup, &mut turns);
    let covered = talk.covered();
    Result {
        end,
        steps: task
            .opening
            .iter()
            .cloned()
            .chain(talk.taken.into_iter().map(|step| step.value))
            .collect(),
        dropped: talk.dropped.difference(&covered).copied().collect(),
        covered,
        turns,
    }
}

fn turn<S: Stage>(
    talk: &mut Talk<'_, S>,
    starter: &dyn ModelStarter,
    setup: &ModelSetup,
    turns: &mut usize,
) -> End {
    let task = talk.task;
    if let Err(end) = talk.open() {
        return end;
    }
    let mut conversation = match talk.stage.wait(task.deadline, starter.start(setup)) {
        Waited::Ready(Ok(conversation)) => conversation,
        Waited::Ready(Err(_)) => return End::Model,
        Waited::Late => return End::TimedOut,
        Waited::Stopped => return End::Interrupted,
        Waited::Lost => return End::Device,
    };
    let mut message = redact(&task.first, task.secrets);
    let mut wrong = 0;
    while *turns < MAX_TURNS {
        if Instant::now() >= task.deadline {
            return End::TimedOut;
        }
        message.push_str(&screen_text(talk.stage.screen().as_deref(), task.secrets));
        *turns += 1;
        let said = match talk
            .stage
            .wait(task.deadline, answer(conversation.as_mut(), &message))
        {
            Waited::Ready(Ok(said)) => said,
            Waited::Ready(Err(_)) => return End::Model,
            Waited::Late => return End::TimedOut,
            Waited::Stopped => return End::Interrupted,
            Waited::Lost => return End::Device,
        };
        let Some(asked) = said.as_deref().and_then(read) else {
            wrong += 1;
            if wrong == 2 {
                return End::Model;
            }
            message = format!("{FORMS}\n");
            continue;
        };
        wrong = 0;
        let mut results = String::new();
        for one in asked {
            if Instant::now() >= task.deadline {
                return End::TimedOut;
            }
            let (text, halt) = match talk.act(one) {
                Next::On(text) => (text, false),
                Next::Halt(text) => (text, true),
                Next::End(end) => return end,
            };
            results.push_str(&text);
            results.push('\n');
            if halt {
                break;
            }
        }
        message = redact(&results, task.secrets);
    }
    End::Turns
}
