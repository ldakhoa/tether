//! Runs the commands of [`step_text`](super::super::step_text) on one device: `run_steps` hands
//! it a whole text, and a caller that receives commands one at a time (as a model writes them)
//! can hand it each group as it is complete. Every command becomes a call of its tool through
//! [`ToolSession::run_unless_taken`], so it asks approval, shows in the activity feed and keeps that
//! tool's rules exactly as when an agent calls the tool itself.
//!
//! The commands are a plan written against the screen the writer last saw, so the run stops,
//! as a normal result rather than an error:
//!
//! - before any command that follows one that left the device on a different page (see
//!   [`page_change`]). Three commands say themselves that a new page follows, so the one after
//!   them instead runs only when its element is on the screen they returned: `launch`, `back`,
//!   and `wait <target>`, which names what the next page must show and so also runs right
//!   after a command that left the page;
//! - before a `tap` or `fill` (other than the first command) whose element is not on the
//!   current screen, or is disabled.
//!
//! A command that fails stops the run with its error, and nothing is sent again.
//!
//! On a Mac that keeps one person per device, the device's holder is asked again before every
//! command, as the call itself asked before the run began: a person may take the device from the
//! agents with Take Control while a run goes on. It is also asked before the run reads the screen
//! of its own accord (to start, or after a failed command), and once more after the last read, so
//! the screen goes back only when it was read while the device was still the agents'. Once the
//! holder refuses, the run stops there with the holder's sentence, nothing more is sent, and the
//! screen is not read for the agents again.
//!
//! A run that a `wait`, a `launch` or a `back` carries across pages may come to a page and leave
//! it again. Its caller never saw that page, so the result tells what it showed when the run left
//! it, before the screen the run ends on. The page the run starts on is the one its commands
//! were written from, and is not told again.

use std::sync::Mutex;

use serde_json::{Map, Value, json};

use super::super::call::ParsedCall;
use super::super::exec::CallReport;
use super::super::step_text::{AlertAnswer, Command, Line, Target};
use super::super::{Content, Tool, ToolFailure, ToolOutput, look, navigation, steps};
use super::{
    NO_LONGER_HELD, SCREEN_NOT_SHOWN, ToolSession, locked, no_longer_held, no_longer_held_alone,
    without_receipt,
};
use crate::activity::ActivityRecorder;
use crate::ax_refs::{self, Page, SnapshotFilter, page_change};
use crate::model::{DeviceDescriptor, UiElement};
use crate::ui::{self, ElementQuery};

/// The commands in the groups they run in: consecutive `fill` lines become one `fill` call
/// with a field each; every other command runs on its own. A caller that streams commands
/// should hold a `fill` until the next command, or the end, shows whether more fields follow.
pub(crate) fn groups(lines: &[Line]) -> Vec<&[Line]> {
    let mut groups = Vec::new();
    let mut start = 0;
    for index in 1..=lines.len() {
        let joins = index < lines.len()
            && matches!(lines[index].command, Command::Fill(..))
            && matches!(lines[index - 1].command, Command::Fill(..));
        if !joins {
            groups.push(&lines[start..index]);
            start = index;
        }
    }
    groups
}

/// Whether the run may go on after a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flow {
    Continue,
    Stopped,
}

/// One run of commands on one device. The caller holds the device's turn throughout.
/// Why a run stopped.
struct Stop {
    /// The line in the result.
    line: String,
    /// The activity feed's summary of the run, which never repeats a command (a `fill` may hold
    /// a password).
    summary: String,
    failed: bool,
}

pub(crate) struct StepRun<'a> {
    context: &'a super::CallContext<'a>,
    device: &'a DeviceDescriptor,
    /// The screen the next command acts on: the one the last command left, or before the first,
    /// the screen read when the run began. `None` before the only command of a run, which has
    /// no use for it.
    screen: Option<UiElement>,
    /// The same screen in the text form of `describe_ui` with refs, once a command has run.
    screen_text: Option<String>,
    /// How many groups have run, and how many lines they held, failed ones included.
    ran: usize,
    lines_run: usize,
    /// Why the last command's screen is a different page from the one it acted on.
    moved: Option<(usize, String)>,
    report: Vec<String>,
    /// Set when the run stopped: the stop line, and whether a command failed.
    stop: Option<Stop>,
    /// Set when the person declined a command's approval.
    declined: bool,
    /// The sentence the device's holder refused the run with: a person took the device.
    refused: Option<String>,
    /// The commands that ran, as another run can be given them: a ref, which names an element
    /// of one snapshot only, is written as that element's identifier or label. `None` once a
    /// command named an element by a ref that nothing else can stand for.
    replay: Option<Vec<Command>>,
    /// Whether the last command that ran left its page, and then an element of the page it
    /// opened that the page before did not have, when one can be named: what a `wait` before
    /// the next command would name.
    left_page: Option<Option<Target>>,
    /// The report line of the last command that ran, as it reads without anything the command
    /// read, and where it is in `report`: kept until the device's holder next lets the run go
    /// on. If the holder refuses instead, a person may have had the device while the command
    /// waited or read, and the line is put in its place (see [`StepRun::stop_refused`]).
    unread: Option<(usize, String)>,
    /// Whether the run has left the page it started on.
    arrived: bool,
    /// The pages the run came to and left: the line that left each, and what it showed then.
    passed: Vec<(usize, String)>,
}

/// A finished run, in parts, for a caller that reports it in its own words (`run_goal`).
pub(crate) struct Finished {
    /// What `run_steps` returns: a line per command, the stop line, the screen.
    pub text: String,
    pub summary: String,
    /// A command failed.
    pub failed: bool,
    /// The person declined a command's approval.
    pub declined: bool,
    /// The sentence the device's holder refused the run with: the device is no longer the
    /// agents', and [`Finished::screen`] is `None`.
    pub refused: Option<String>,
    /// A line per command that ran.
    pub report: Vec<String>,
    /// Why the run stopped, when it did.
    pub stop: Option<String>,
    /// The screen now, as a tree and as text with refs.
    pub screen: Option<UiElement>,
    pub screen_text: String,
    /// The commands that ran, written so that another run can be given them (a ref as the
    /// identifier or label of its element), or `None` when one of them cannot be.
    pub replay: Option<Vec<Command>>,
    /// Set when the last command that ran left its page: an element only the new page has, to
    /// wait for before the commands of that page, when one can be named.
    pub left_page: Option<Option<Target>>,
    /// The pages the run came to and left: the line that left each, and what it showed then,
    /// without refs.
    pub passed: Vec<(usize, String)>,
}

impl Finished {
    /// What `run_steps` returns: [`Finished::text`], with the pages the run came to and left
    /// told between the commands and the screen it ends on.
    fn text_with_pages(&self) -> String {
        if self.passed.is_empty() {
            return self.text.clone();
        }
        let mut text = self.report.join("\n");
        if let Some(stop) = &self.stop {
            text.push_str(&format!("\n{stop}"));
        }
        for (line, page) in &self.passed {
            text.push_str(&format!(
                "\n\nPage left by line {line}, as it was then (no refs: it is gone):\n{page}"
            ));
        }
        text.push_str("\n\n");
        text.push_str(&self.screen_text);
        text.trim_start().to_owned()
    }
}

impl<'a> StepRun<'a> {
    /// Starts a run of `groups` (see [`groups`]). The screen is read now, not taken from what
    /// the agent was last shown: another client, a person or a relaunch may have moved the
    /// device since, and the first command would be blamed for a page change it did not make.
    /// The first command's page change only matters to a command after it, and only a `wait`
    /// looks a ref up before it runs, so a run of one other command skips the read.
    pub(super) async fn begin(
        context: &'a super::CallContext<'a>,
        device: &'a DeviceDescriptor,
        groups: &[&[Line]],
    ) -> Result<Self, ToolFailure> {
        let waits_for_a_ref = groups.first().is_some_and(|group| {
            group.iter().any(|line| {
                matches!(
                    &line.command,
                    Command::Wait {
                        target: Target::Ref(_),
                        ..
                    }
                )
            })
        });
        let screen = if groups.len() > 1 || waits_for_a_ref {
            // The device's turn may have been long in coming: ask its holder before reading.
            if let Err(sentence) = context.check(Some(device)).await? {
                let mut run = Self::from_screen(context, device, None);
                run.stop_refused(groups.first().and_then(|group| group.first()), sentence);
                return Ok(run);
            }
            let session = steps::live_session(&context.session.host, device).await?;
            Some(steps::read(session.as_ref()).await?)
        } else {
            None
        };
        Ok(Self::from_screen(context, device, screen))
    }

    /// Starts a run on `screen`, the screen whoever wrote the commands was shown, read while
    /// the caller held the device's turn: `run_goal` shows its model the screen a run left and
    /// runs the model's next commands from it.
    pub(super) fn from_screen(
        context: &'a super::CallContext<'a>,
        device: &'a DeviceDescriptor,
        screen: Option<UiElement>,
    ) -> Self {
        Self {
            context,
            device,
            screen,
            screen_text: None,
            ran: 0,
            lines_run: 0,
            moved: None,
            report: Vec::new(),
            stop: None,
            declined: false,
            refused: None,
            replay: Some(Vec::new()),
            left_page: None,
            unread: None,
            arrived: false,
            passed: Vec::new(),
        }
    }

    /// Asks the device's holder again (see [`super::CallContext::check`]). An answer that
    /// lets the run go on shows that the last command's outcome was read while the device was
    /// the agents'.
    async fn ask(&mut self) -> Result<Result<(), String>, ToolFailure> {
        let answer = self.context.check(Some(self.device)).await?;
        if answer.is_ok() {
            self.unread = None;
        }
        Ok(answer)
    }

    /// Reads the screen at rest now, for a run that starts on what the device shows.
    pub(crate) async fn look(&mut self) -> Result<(), ToolFailure> {
        if let Err(sentence) = self.ask().await? {
            self.stop_refused(None, sentence);
            return Ok(());
        }
        if let Some((tree, text)) = self.read_screen(true).await? {
            self.screen = Some(tree);
            self.screen_text = Some(text);
        }
        Ok(())
    }

    /// Runs one group from [`groups`], unless the run has stopped or the group no longer fits
    /// the screen.
    /// When the script is already known, name the next unsent line even if the read
    /// at the end of this group is the first place a change of holder is reported.
    pub(crate) async fn run(
        &mut self,
        group: &[Line],
        next: Option<&Line>,
    ) -> Result<Flow, ToolFailure> {
        let Some(first) = group.first() else {
            return Ok(Flow::Continue);
        };
        if self.stop.is_some() {
            return Ok(Flow::Stopped);
        }
        // Asked before the checks below, which judge the screen the last command left: once a
        // person has the device, what is on it is not the agents' to be told.
        if let Err(sentence) = self.ask().await? {
            return Ok(self.stop_refused(Some(first), sentence));
        }
        if let Some((after, why)) = self.moved.take()
            && !names_the_next_page(&first.command)
        {
            return Ok(self.stop_before(
                first,
                format!("line {after} left the page these commands were written for: {why}"),
            ));
        }
        if self.ran > 0 {
            for line in group {
                if let Some(target) = line.command.acts_on()
                    && let Err(why) = self.check_target(target)
                {
                    return Ok(self.stop_before(line, why));
                }
            }
        }
        // Written now: the refs are those of the screen the commands act on.
        let portable: Option<Vec<Command>> = group
            .iter()
            .map(|line| self.portable(&line.command))
            .collect();
        let numbers = span(group);
        // Typed text is repeated only for a field known to take no secret. A group of fills is
        // one call, with a field for each line.
        let written = |report: Option<&CallReport>| {
            let lines = group.iter().enumerate().map(|(field, line)| {
                if report.is_some_and(|report| report.may_repeat_text(field)) {
                    line.command.to_string()
                } else {
                    line.command.without_typed_text()
                }
            });
            lines.collect::<Vec<_>>().join("; ")
        };
        self.lines_run += group.len();
        let parsed = match self.call_for(group) {
            Ok(parsed) => parsed,
            Err(ToolFailure::Cancelled) => return Err(ToolFailure::Cancelled),
            // Arguments the tool refuses, or a ref `wait` cannot name: a failure of this command,
            // reported with the ones that ran before it.
            Err(failure) => {
                return self
                    .fail(&numbers, &written(None), failure.to_string(), None)
                    .await;
            }
        };
        let mut recorder = ActivityRecorder::new(
            self.context.session.host.observer.clone(),
            self.context.session.client(),
            parsed.tool.name(),
        );
        recorder.begin(parsed.call.summary(), Some(self.device.id.clone()));
        let context = super::CallContext::new(self.context.session, self.context.work);
        let (result, late) = {
            let recorder = Mutex::new(&mut recorder);
            let progress = |line: String| locked(&recorder).progress(line);
            let note = |line: String| locked(&recorder).note(line);
            timed_command(self.context.session.run_unless_taken(
                &parsed,
                Some(self.device),
                true,
                &progress,
                &note,
                &context,
            ))
            .await
        };
        // What the command said is kept back if the holder refuses next, as a batch step's is:
        // when it waited or read the screen after its action, and when it took long enough for
        // a person to have taken the device meanwhile (see `exec::ASK_BEFORE_A_LATE_SCREEN`).
        let waits = matches!(first.command, Command::Wait { .. });
        let result = match result {
            Ok(Err(sentence)) => {
                // Refused after approval or targeting, before any input.
                self.lines_run -= group.len();
                recorder.finish(
                    crate::host::ActivityOutcome::Failed(format!("Stopped: {NO_LONGER_HELD}")),
                    None,
                );
                return Ok(self.stop_refused(Some(first), sentence));
            }
            Ok(Ok(output)) => Ok(output),
            Err(failure) => Err(failure),
        };
        self.ran += 1;
        let report = &context.report;
        let written = written(Some(report));
        let action = report.action();
        let action = action.as_deref().map(without_receipt);
        if let Some(sentence) = report.withheld.get() {
            recorder.finish(
                crate::host::ActivityOutcome::Failed(format!("Stopped: {NO_LONGER_HELD}")),
                None,
            );
            self.report.push(unread_line(&numbers, &written, action));
            return Ok(self.stop_refused(next, sentence.clone()));
        }
        let output = match result {
            Ok(output) => output,
            Err(ToolFailure::Cancelled) => {
                ToolSession::finish_failure(&mut recorder, ToolFailure::Cancelled, false);
                return Err(ToolFailure::Cancelled);
            }
            Err(failure) => {
                let message = failure.to_string();
                let declined = matches!(failure, ToolFailure::Denied(_));
                self.declined |= declined;
                ToolSession::finish_failure(
                    &mut recorder,
                    failure,
                    parsed.call.carries_typed_text(),
                );
                // A declined command never reached the device, and one its holder refused
                // partway read nothing after. Any other may have read it, if it waited, failed
                // in the read after its action, or took long enough.
                let read = waits || action.is_some() || late;
                let unread = (read && !declined && !report.refused())
                    .then(|| unread_line(&numbers, &written, action));
                return self.fail(&numbers, &written, message, unread).await;
            }
        };
        let said = what_it_said(&output);
        let read = waits || parsed.observation.is_some() || late;
        let unread = read.then(|| unread_line(&numbers, &written, action));
        if output.is_error {
            recorder.finish(
                crate::host::ActivityOutcome::Failed(
                    output.summary.clone().unwrap_or_else(|| "Failed".into()),
                ),
                output.summary.clone(),
            );
            return self.fail(&numbers, &written, said, unread).await;
        }
        recorder.finish(
            crate::host::ActivityOutcome::Succeeded,
            output.summary.clone(),
        );
        self.report.push(format!("{numbers}. {written}: {said}"));
        self.unread = unread.map(|unread| (self.report.len() - 1, unread));
        // The action's own read of the screen, when it returned one; a read here otherwise.
        let published = ax_refs::lock(
            &self.context.session.host.ax_refs,
            self.context.session.ref_owner(),
        )
        .get(&self.device.id)
        .and_then(|state| state.latest_screen().map(|(t, s)| (t.clone(), s)));
        let fresh = parsed.observation.is_some() || matches!(first.command, Command::Wait { .. });
        let (tree, text) = match published {
            Some(screen) if fresh => screen,
            _ => match self.read_screen(true).await? {
                Some(screen) => screen,
                None => return Ok(Flow::Stopped),
            },
        };
        let last = group.last().expect("a group has a line").number;
        let change = self.screen.as_ref().and_then(|before| {
            let scrolled = matches!(first.command, Command::Scroll { .. });
            let page = |tree| Page {
                tree,
                keyboard_top: navigation::keyboard_top(tree),
            };
            page_change(page(before), page(&tree), scrolled)
        });
        if change.is_some() {
            // The caller wrote the commands from the first page; a later one it never saw.
            if self.arrived
                && let Some(before) = &self.screen
            {
                self.passed.push((last, ax_refs::page_text(before)));
            }
            self.arrived = true;
        }
        // A `launch`, a `back` and a `wait` say themselves that another page follows.
        if !matches!(first.command, Command::Launch(_) | Command::Back)
            && !names_the_next_page(&first.command)
        {
            self.moved = change.map(|why| (last, why));
        }
        self.left_page = match (&self.moved, &self.screen) {
            (Some(_), Some(before)) => Some(landmark(&tree, before)),
            _ => None,
        };
        self.replay = match (self.replay.take(), portable) {
            (Some(mut replay), Some(commands)) => {
                replay.extend(commands);
                Some(replay)
            }
            _ => None,
        };
        self.screen = Some(tree);
        self.screen_text = Some(text);
        Ok(Flow::Continue)
    }

    /// Stops the run before `line` for a reason of the caller's: nothing after it runs, and the
    /// result says why.
    pub(crate) fn hold(&mut self, line: &Line, why: String) {
        if self.refused.is_none() {
            self.stop_before(line, why);
        }
    }

    /// How many of the lines handed over ran, the failed one included; they come first.
    pub(crate) fn lines_run(&self) -> usize {
        self.lines_run
    }

    /// The result of the run: a line per command that ran, the stop line if it stopped, what
    /// each page the run came to and left showed, and the screen now. `not_run` are the commands the caller did not hand over because the run
    /// stopped.
    pub(crate) async fn finish(self, not_run: &[Line]) -> Result<ToolOutput, ToolFailure> {
        let finished = self.conclude(not_run).await?;
        Ok(ToolOutput {
            content: vec![Content::Text(finished.text_with_pages())],
            summary: Some(finished.summary),
            is_error: finished.failed,
        })
    }

    /// The run's result in parts: see [`StepRun::finish`].
    pub(crate) async fn conclude(mut self, not_run: &[Line]) -> Result<Finished, ToolFailure> {
        // A reply with no command may need one final read. Check before starting it, then
        // again before publishing it, while a refusal can still change the run's status.
        if self.refused.is_none()
            && let Err(sentence) = self.ask().await?
        {
            self.stop_refused(None, sentence);
        }
        if self.refused.is_none()
            && self.screen_text.is_none()
            && let Some((tree, text)) = self.read_screen(false).await?
        {
            self.screen = Some(tree);
            self.screen_text = Some(text);
        }
        let mut text = self.report.join("\n");
        let mut stop_line = None;
        let (summary, is_error) = match &self.stop {
            Some(Stop {
                line,
                summary,
                failed,
            }) => {
                let mut line = line.clone();
                if let Some(first) = not_run.first() {
                    let count = not_run.len();
                    let commands = if count == 1 { "command" } else { "commands" };
                    line.push_str(&format!(
                        " The remaining {count} {commands}, from line {}, did not run.",
                        first.number
                    ));
                }
                text.push_str(&format!("\n{line}"));
                stop_line = Some(line);
                (summary.clone(), *failed)
            }
            None => {
                let count = self.lines_run;
                let noun = if count == 1 { "command" } else { "commands" };
                (format!("Ran {count} {noun}"), false)
            }
        };
        let screen_text = if self.refused.is_some() {
            self.screen = None;
            SCREEN_NOT_SHOWN.to_owned()
        } else {
            self.screen_text.expect("the final screen was read")
        };
        text.push_str("\n\n");
        text.push_str(&screen_text);
        Ok(Finished {
            text: text.trim_start().to_owned(),
            summary,
            failed: is_error,
            declined: self.declined,
            refused: self.refused,
            report: self.report,
            stop: stop_line,
            screen: self.screen,
            screen_text,
            replay: self.replay,
            left_page: self.left_page,
            passed: self.passed,
        })
    }

    fn stop_before(&mut self, line: &Line, why: String) -> Flow {
        self.stop = Some(Stop {
            line: format!(
                "Stopped before line {} ({}): {why}.",
                line.number,
                line.command.without_typed_text()
            ),
            summary: format!("Stopped before line {}", line.number),
            failed: false,
        });
        Flow::Stopped
    }

    /// Stops the run because the device's holder refused it with `sentence`: before `line`, or,
    /// without one, after the last command. A stop already made keeps its line, since it came
    /// first, with the refusal after it, and the run now ends in an error. The last command's
    /// line loses what the command read (see `unread`), and nothing is said of the page it left.
    fn stop_refused(&mut self, line: Option<&Line>, sentence: String) -> Flow {
        if let Some((index, unread)) = self.unread.take() {
            self.report[index] = unread;
            self.left_page = None;
        }
        if let Some(stop) = &mut self.stop {
            stop.line = format!("{} {}", stop.line, no_longer_held_alone(&sentence));
            stop.summary = format!("{}; {NO_LONGER_HELD}", stop.summary);
            stop.failed = true;
        } else {
            let (at, summary) = match line {
                Some(line) => (
                    format!(
                        "Stopped before line {} ({})",
                        line.number,
                        line.command.without_typed_text()
                    ),
                    format!("Stopped before line {}: {NO_LONGER_HELD}", line.number),
                ),
                None => ("Stopped".to_owned(), format!("Stopped: {NO_LONGER_HELD}")),
            };
            self.stop = Some(Stop {
                line: format!("{at}: {}", no_longer_held(&sentence)),
                summary,
                failed: true,
            });
        }
        self.refused = Some(sentence);
        Flow::Stopped
    }

    /// Records a failed command and reads the screen it left. `unread` is the command's line
    /// without what it read, for a command that reached the device (see `StepRun::unread`).
    async fn fail(
        &mut self,
        numbers: &str,
        written: &str,
        message: String,
        unread: Option<String>,
    ) -> Result<Flow, ToolFailure> {
        let message = message.trim().replace('\n', " ");
        self.report
            .push(format!("{numbers}. {written}: failed. {message}"));
        let line = numbers.split('–').next().unwrap_or(numbers);
        let failed = Stop {
            line: format!("Stopped at line {line}: it failed, and nothing was sent again."),
            summary: format!("Failed at line {line}"),
            failed: true,
        };
        // That it failed is how it ended: said only once the holder lets the run go on, when
        // the failure may come from a read.
        let mut failed = Some(failed);
        match unread {
            Some(unread) => self.unread = Some((self.report.len() - 1, unread)),
            None => self.stop = failed.take(),
        }
        // The command may have failed because a person took the device (its holder refused it
        // after an approval, say): ask before reading the screen for the agents.
        if let Err(sentence) = self.ask().await? {
            return Ok(self.stop_refused(None, sentence));
        }
        if failed.is_some() {
            self.stop = failed;
        }
        match self.read_screen(true).await {
            Ok(None) => {}
            Ok(Some((tree, text))) => {
                self.screen = Some(tree);
                self.screen_text = Some(text);
            }
            Err(ToolFailure::Cancelled) => return Err(ToolFailure::Cancelled),
            Err(error) => self.screen_text = Some(format!("The screen could not be read: {error}")),
        }
        Ok(Flow::Stopped)
    }

    /// Reads the screen and gives it fresh refs, once it is at rest when `rest` is set.
    /// A refusal ends the run before the tree enters its owner's diff baseline.
    async fn read_screen(
        &mut self,
        rest: bool,
    ) -> Result<Option<(UiElement, String)>, ToolFailure> {
        let began = tokio::time::Instant::now();
        let read = async {
            let host = &self.context.session.host;
            let session = steps::live_session(host, self.device).await?;
            let used = host.person_input.count(session.as_ref());
            let mut tree = steps::read(session.as_ref()).await?;
            if rest {
                tree = look::at_rest(session.as_ref(), tree).await?;
            }
            Ok((tree, used))
        }
        .await;
        if !matches!(read, Err(ToolFailure::Cancelled))
            && (!rest || began.elapsed() >= super::exec::ASK_BEFORE_A_LATE_SCREEN)
            && let Err(sentence) = self.ask().await?
        {
            self.stop_refused(None, sentence);
            return Ok(None);
        }
        let (tree, used) = read?;
        self.context.session.note_look(&self.device.id, used);
        let snapshot = ax_refs::lock(
            &self.context.session.host.ax_refs,
            self.context.session.ref_owner(),
        )
        .snapshot(&self.device.id, tree.clone(), SnapshotFilter::default());
        Ok(Some((tree, snapshot.text())))
    }

    /// Whether `target` is on the current screen and enabled. Before any screen is known there
    /// is nothing to check it against, and the command's own tool looks for it.
    fn check_target(&self, target: &Target) -> Result<(), String> {
        let Some(screen) = &self.screen else {
            return Ok(());
        };
        let found: Vec<&UiElement> = match target {
            Target::Ref(reference) => {
                let mut refs = ax_refs::lock(
                    &self.context.session.host.ax_refs,
                    self.context.session.ref_owner(),
                );
                refs.get(&self.device.id)
                    .and_then(|state| state.locate(state.check(reference).ok()?, screen))
                    .into_iter()
                    .collect()
            }
            Target::Identifier(identifier) => {
                ui::matches(&ElementQuery::Identifier(identifier.clone()), screen)
            }
            Target::Label(label) => ui::matches(&ElementQuery::Label(label.clone()), screen),
        };
        let shown: Vec<&UiElement> = found
            .into_iter()
            .filter(|e| screen.frame.contains(e.center()))
            .collect();
        if shown.is_empty() {
            return Err(format!("{target} is not on the current screen"));
        }
        if shown.iter().all(|e| !e.is_enabled) {
            return Err(format!("{target} is disabled"));
        }
        Ok(())
    }

    /// The tool call a group stands for, as an agent would have written it, with the screen
    /// returned so the run can judge the next command.
    fn call_for(&self, group: &[Line]) -> Result<ParsedCall, ToolFailure> {
        let first = &group[0].command;
        let mut arguments = Map::new();
        let mut set = |key: &str, value: Value| {
            arguments.insert(key.to_owned(), value);
        };
        let tool = match first {
            Command::Tap(target) => {
                let (key, value) = target_field(target);
                set(key, json!(value));
                Tool::Tap
            }
            Command::Fill(..) => {
                let fields: Vec<Value> = group
                    .iter()
                    .filter_map(|line| match &line.command {
                        Command::Fill(target, text) => {
                            let (key, value) = target_field(target);
                            Some(json!({key: value, "text": text}))
                        }
                        _ => None,
                    })
                    .collect();
                set("fields", Value::Array(fields));
                Tool::Fill
            }
            Command::Type(text) => {
                set("text", json!(text));
                Tool::TypeText
            }
            Command::Back => Tool::GoBack,
            Command::HideKeyboard => Tool::HideKeyboard,
            Command::Scroll { direction, until } => {
                set("direction", json!(direction.name()));
                if let Some(target) = until {
                    let (key, value) = target_field(target);
                    set("until", json!({key: value}));
                }
                Tool::Scroll
            }
            Command::Wait {
                target,
                value: holds,
                gone,
            } => {
                let (key, value) = match target {
                    Target::Ref(reference) => self.ref_as_query(reference)?,
                    other => {
                        let (key, value) = target_field(other);
                        (key, value.to_owned())
                    }
                };
                set(key, json!(value));
                if let Some(holds) = holds {
                    set("value", json!(holds));
                }
                set("gone", json!(gone));
                Tool::WaitFor
            }
            Command::Alert(answer) => {
                set(
                    "action",
                    json!(match answer {
                        AlertAnswer::Accept => "accept",
                        AlertAnswer::Dismiss => "dismiss",
                        AlertAnswer::Button(label) => label.as_str(),
                    }),
                );
                Tool::HandleAlert
            }
            Command::Launch(app) => {
                let key = if super::super::call::exact_app_id(app) {
                    "bundle_id"
                } else {
                    "name"
                };
                set(key, json!(app));
                Tool::LaunchApp
            }
            Command::Done(_) | Command::Handoff(_) => {
                return Err(ToolFailure::Invalid(format!(
                    "{} ends a goal; it is not a command for the device.",
                    first.verb()
                )));
            }
        };
        if tool.supports_observation() || tool == Tool::WaitFor {
            set("return_ui", json!(true));
            set("format", json!("json"));
        }
        ParsedCall::parse(tool, &arguments, &self.context.session.host.paths.home)
    }

    /// `command` as a later run can be given it: a ref becomes the identifier, or failing that
    /// the label, that names the same element alone on the current screen.
    fn portable(&self, command: &Command) -> Option<Command> {
        let lasting = |target: &Target| match target {
            Target::Ref(reference) => self.ref_as_target(reference),
            other => Some(other.clone()),
        };
        Some(match command {
            Command::Tap(target) => Command::Tap(lasting(target)?),
            Command::Fill(target, text) => Command::Fill(lasting(target)?, text.clone()),
            Command::Scroll {
                direction,
                until: Some(target),
            } => Command::Scroll {
                direction: *direction,
                until: Some(lasting(target)?),
            },
            Command::Wait {
                target,
                value,
                gone,
            } => Command::Wait {
                target: lasting(target)?,
                value: value.clone(),
                gone: *gone,
            },
            other => other.clone(),
        })
    }

    fn ref_as_target(&self, reference: &str) -> Option<Target> {
        let screen = self.screen.as_ref()?;
        let mut refs = ax_refs::lock(
            &self.context.session.host.ax_refs,
            self.context.session.ref_owner(),
        );
        let state = refs.get(&self.device.id)?;
        let element = state.locate(state.check(reference).ok()?, screen)?;
        name_alone(element, screen)
    }

    /// `wait_for` takes no ref: the identifier, or failing that the label, of the element the
    /// ref names on the current screen.
    fn ref_as_query(&self, reference: &str) -> Result<(&'static str, String), ToolFailure> {
        let mut refs = ax_refs::lock(
            &self.context.session.host.ax_refs,
            self.context.session.ref_owner(),
        );
        let element = refs.get(&self.device.id).and_then(|state| {
            let id = state.check(reference).ok()?;
            state.locate(id, self.screen.as_ref()?)
        });
        let named = element.and_then(|element| {
            let text = |value: &Option<String>| value.clone().filter(|v| !v.is_empty());
            text(&element.identifier)
                .map(|identifier| ("identifier", identifier))
                .or_else(|| text(&element.label).map(|label| ("label", label)))
        });
        named.ok_or_else(|| {
            ToolFailure::Failed(format!(
                "{reference} names no element with an identifier or label on the current screen; wait for a #identifier or a \"label\" instead."
            ))
        })
    }
}

/// Whether `command` is a `wait` for an element to appear. It names something the page the
/// writer expects next must show, so it runs even when the command before it left the page, and
/// the page it ends on is the one the commands after it were written for: a `tap` or `fill` there
/// still runs only when its element is on that screen.
fn names_the_next_page(command: &Command) -> bool {
    matches!(command, Command::Wait { gone: false, .. })
}

/// The elements `target` names in `screen`. A ref names an element of one snapshot, so none
/// here.
fn named<'a>(target: &Target, screen: &'a UiElement) -> Vec<&'a UiElement> {
    match target {
        Target::Identifier(identifier) => {
            ui::matches(&ElementQuery::Identifier(identifier.clone()), screen)
        }
        Target::Label(label) => ui::matches(&ElementQuery::Label(label.clone()), screen),
        Target::Ref(_) => Vec::new(),
    }
}

/// Whether `target` names one element in view on `screen` and no other, and is read back as
/// itself when written in a command (an identifier with a space in it is not).
fn names_one(target: &Target, screen: &UiElement) -> bool {
    let in_view = named(target, screen)
        .into_iter()
        .filter(|found| screen.frame.contains(found.center()))
        .count();
    let command = Command::Tap(target.clone());
    in_view == 1 && super::super::step_text::parse_line(&command.to_string()) == Ok(Some(command))
}

fn text_of(value: &Option<String>) -> Option<String> {
    value.clone().filter(|text| !text.trim().is_empty())
}

/// The identifier, or failing that the label, that names `element` and nothing else in view on
/// `screen`.
fn name_alone(element: &UiElement, screen: &UiElement) -> Option<Target> {
    let fits = |target: &Target| names_one(target, screen);
    text_of(&element.identifier)
        .map(Target::Identifier)
        .filter(&fits)
        .or_else(|| text_of(&element.label).map(Target::Label).filter(&fits))
}

/// The most characters of a title that [`landmark`] takes for a page's name.
const LONGEST_TITLE: usize = 40;

/// What names the page `screen` is and that `before`, the page left for it, did not have: its
/// title (of at most [`LONGEST_TITLE`] characters), failing that an element in view with an identifier, failing that a button or heading
/// in view whose label holds no digit (a label with one is more often data than a name).
fn landmark(screen: &UiElement, before: &UiElement) -> Option<Target> {
    let fits = |target: &Target| names_one(target, screen) && named(target, before).is_empty();
    // The shortest first: a heading a paragraph long is text, and changes sooner than a name.
    let mut titles = ax_refs::new_titles(before, screen);
    titles.retain(|title| title.chars().count() <= LONGEST_TITLE);
    titles.sort_by_key(|title| title.chars().count());
    let title = titles.into_iter().map(Target::Label).find(&fits);
    if title.is_some() {
        return title;
    }
    let in_view: Vec<&UiElement> = screen
        .flattened()
        .into_iter()
        .filter(|element| screen.frame.contains(element.center()))
        .collect();
    let identifier = in_view
        .iter()
        .filter_map(|element| text_of(&element.identifier))
        .map(Target::Identifier)
        .find(&fits);
    identifier.or_else(|| {
        in_view
            .iter()
            .filter(|element| matches!(ui::role_key(&element.role).as_str(), "button" | "heading"))
            .filter_map(|element| text_of(&element.label))
            .filter(|label| !label.chars().any(|c| c.is_ascii_digit()))
            .map(Target::Label)
            .find(&fits)
    })
}

fn target_field(target: &Target) -> (&'static str, &str) {
    match target {
        Target::Identifier(identifier) => ("identifier", identifier),
        Target::Ref(reference) => ("ref", reference),
        Target::Label(label) => ("label", label),
    }
}

/// "3" for one line, "3–4" for a group of several.
fn span(group: &[Line]) -> String {
    match (group.first(), group.last()) {
        (Some(first), Some(last)) if first.number != last.number => {
            format!("{}–{}", first.number, last.number)
        }
        (Some(first), _) => first.number.to_string(),
        _ => String::new(),
    }
}

/// What a tool said it did, without the screen it returned: the `action` and `wait_for` of a
/// JSON result, or its text.
fn what_it_said(output: &ToolOutput) -> String {
    let text = output.joined_text();
    if let Ok(Value::Object(result)) = serde_json::from_str::<Value>(&text) {
        let said: Vec<&str> = ["action", "wait_for", "stopped"]
            .iter()
            .filter_map(|key| result.get(*key).and_then(Value::as_str))
            .map(without_receipt)
            .collect();
        if !said.is_empty() {
            return said.join(" ").replace('\n', " ");
        }
    }
    without_receipt(&text).replace('\n', " ")
}

/// A command's line in the report once the device's holder refused the run before what the
/// command read could go back: the action it sent, when it says one, and nothing of how it
/// ended. The same for a command that failed as for one that did not.
fn unread_line(numbers: &str, written: &str, action: Option<&str>) -> String {
    match action {
        Some(action) => format!(
            "{numbers}. {written}: {} How it ended is not shown.",
            action.trim().replace('\n', " ")
        ),
        None => format!("{numbers}. {written}: how it ended is not shown."),
    }
}

/// Include the approval wait and all hold renewals in a command's late-result window.
pub(super) async fn timed_command<T>(command: impl Future<Output = T>) -> (T, bool) {
    let began = tokio::time::Instant::now();
    let result = command.await;
    (
        result,
        began.elapsed() >= super::exec::ASK_BEFORE_A_LATE_SCREEN,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_line_leaves_out_the_receipt_of_a_verified_touch() {
        let tapped =
            "{\"point\":[201.0,469.3],\"reach\":\"verified\"}\nTapped \"Next\" at (201, 469.3).";
        let said = "Tapped \"Next\" at (201, 469.3).";
        assert_eq!(what_it_said(&ToolOutput::text(tapped)), said);
        let with_screen = json!({"action": tapped, "ui": {"elements": []}}).to_string();
        assert_eq!(what_it_said(&ToolOutput::text(with_screen)), said);
        // Text that only looks like one stays.
        assert_eq!(
            what_it_said(&ToolOutput::text("{\"point\":[1,2]}\nTapped.")),
            "{\"point\":[1,2]} Tapped."
        );
    }
}
