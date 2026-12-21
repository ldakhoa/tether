//! `run_goal`: the loop between a model and the device (see [`crate::goal`]).
//!
//! The device's turn is held for the whole goal. The model is started while the app launches
//! (or the screen is read), then each turn sends it what the last commands said and the screen
//! now, and runs its reply as it is written: each complete line is read as a command of
//! [`step_text`](super::super::step_text) and handed to a [`StepRun`] that starts on the screen
//! the model was shown, so approvals, the activity feed, the page guard and the rule that nothing
//! is sent twice are exactly those of `run_steps`. A `fill` waits for the next line, so
//! consecutive fills go out as one call.
//!
//! A `wait` for an element to appear runs only when the goal or a screen the model was given has
//! what it names: a model that waits for what it guesses the next screen holds would spend the
//! whole timeout on it, so the reply stops there and the model gets the screen instead.
//!
//! A goal that ends with `done` also returns the commands that ran as one text for `run_steps`
//! (see [`Script`]), so the same steps can be done again without the model; `save` writes that
//! text to a `.steps` file only its owner can read, since it holds whatever the commands typed
//! (see [`save_privately`]).
//!
//! A reply that stops being commands stops running there; the model is told which line was not
//! one. `done` is taken only alone in a reply, so the answer always rests on a screen the model
//! has seen; `handoff` is taken anywhere. The goal ends on `done`, `handoff`, the reply limit, a
//! declined approval, two replies in a row with nothing to run, a model that fails, a device that
//! is no longer the agents', or a cancelled call (which stops the model's program at once).
//!
//! On a Mac that keeps one person per device, a person may take the device from the agents while
//! the goal runs. Its holder is asked again before every command, and after the screen each turn
//! sends the model was read (both by the [`StepRun`]); once it refuses, the goal ends with status
//! `taken` and the holder's sentence, nothing more is sent to the device or the model, and no
//! screen is returned. A reply that said `done` ends so too when the device was taken before its
//! screen was read.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use super::super::step_text::{self, Command, Line, Target};
use super::super::{Content, ToolFailure, ToolOutput};
use super::step_runner::{Finished, Flow, StepRun};
use super::{SCREEN_NOT_SHOWN, ToolSession, no_longer_held_alone, unless_cancelled};
use crate::device::{current_cancellation, with_cancellation};
use crate::goal::model::ProgramStarter;
use crate::goal::{Conversation, ModelSetup, ModelStarter, Piece, prompt};
use crate::model::{DeviceDescriptor, UiElement};
use crate::ui::{fold, format};

/// How a goal ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Status {
    Done(String),
    Handoff(String),
    StepLimit,
    Failed(String),
    Declined,
    /// The device's holder refused the agents, with this sentence: a person took the device.
    Taken(String),
    ModelError(String),
}

impl Status {
    fn word(&self) -> &'static str {
        match self {
            Self::Done(_) => "done",
            Self::Handoff(_) => "handoff",
            Self::StepLimit => "step_limit",
            Self::Failed(_) => "failed",
            Self::Declined => "declined",
            Self::Taken(_) => "taken",
            Self::ModelError(_) => "model_error",
        }
    }
}

/// How the model ended its reply, when it did.
enum Ending {
    Done(String),
    Handoff(String),
}

/// One reply of the model, run.
struct Turn {
    finished: Finished,
    ending: Option<Ending>,
    /// What to tell the model about its reply, ahead of the result.
    note: Option<String>,
    /// How many commands ran.
    ran: usize,
    /// The reply stopped at a `wait` for what the model was never shown.
    guessed: bool,
    /// The model failed partway; what ran is in `finished`.
    model_error: Option<String>,
}

/// What the model has been given to read: the goal as written, and every screen folded as
/// `wait_for` compares text. A `wait` may name only what is here. What the commands reported is
/// left out: it repeats the model's own words, guesses included.
struct Shown {
    goal: String,
    screens: String,
}

impl Shown {
    fn new(goal: &str) -> Self {
        Self {
            goal: goal.to_owned(),
            screens: String::new(),
        }
    }

    fn add_screen(&mut self, screen: &str) {
        self.screens.push_str(&fold(screen));
        self.screens.push('\n');
    }

    /// `text` as a screen writes it, in its quotes: folded, on one line, cut where a screen cuts
    /// a long string.
    fn quoted(text: &str) -> String {
        format::q(&fold(text))
    }

    /// Whether a screen had `text` as the whole of a label, value or identifier.
    fn has_whole(&self, text: &str) -> bool {
        self.screens.contains(&Self::quoted(text))
    }

    /// Whether a screen had `text` anywhere in a label, value or identifier.
    fn has_part(&self, text: &str) -> bool {
        let quoted = Self::quoted(text);
        let inner = quoted
            .trim_start_matches('"')
            .trim_end_matches('"')
            .trim_end_matches('…');
        self.screens.contains(inner)
    }

    /// Whether the goal has `text`, in the same letters: a goal names what a screen shows as
    /// the screen writes it, and a word of the goal in other letters is the model's guess.
    fn named(&self, text: &str) -> bool {
        self.goal.contains(text)
    }

    /// What a `wait` for an element to appear names that the model was never shown, in the words
    /// the model is told. It is judged as `wait_for` looks: an identifier whole; a label whole
    /// when the wait also names a value, and as part of one otherwise. The value itself may be
    /// part of anything shown, since a control's new value is often one the model has only seen
    /// elsewhere. A ref can only come from a screen, and a wait for an element to go costs
    /// nothing when the element was never there.
    fn guess_in(&self, command: &Command) -> Option<String> {
        let Command::Wait {
            target,
            value,
            gone: false,
        } = command
        else {
            return None;
        };
        match target {
            Target::Identifier(identifier)
                if !self.named(identifier)
                    && !self
                        .screens
                        .contains(&format!("id={}", Self::quoted(identifier))) =>
            {
                return Some(format!(
                    "an element with the identifier {}",
                    step_text::quote(identifier)
                ));
            }
            Target::Label(label) if value.is_some() => {
                if !self.named(label) && !self.has_whole(label) {
                    return Some(format!(
                        "an element whose label is {}",
                        step_text::quote(label)
                    ));
                }
            }
            Target::Label(label) if !self.named(label) && !self.has_part(label) => {
                return Some(format!("the text {}", step_text::quote(label)));
            }
            _ => {}
        }
        match value {
            Some(value) if !self.named(value) && !self.has_part(value) => {
                Some(format!("the text {}", step_text::quote(value)))
            }
            _ => None,
        }
    }
}

/// The commands a goal ran, gathered run by run into one text `run_steps` can be given. A run of
/// `run_steps` stops before a command that follows one that left its page, unless that command
/// is a `wait` for something of the new page; the model's replies were separate runs, each
/// written for the page before it, so where a reply began on a page the reply before had just
/// opened, a `wait` is written first: for an element only the new page has, or failing that for
/// the element the reply's first command acts on (a `launch` or a `back` acts on none).
struct Script {
    /// `None` once a command cannot be written for another run: it named an element by a ref
    /// that no identifier or label stands for, or began a page with nothing to wait for.
    lines: Option<Vec<String>>,
    /// Set while the last command that ran left its page: what to wait for on the new one.
    arrival: Option<Option<Target>>,
}

impl Script {
    fn new() -> Self {
        Self {
            lines: Some(Vec::new()),
            arrival: None,
        }
    }

    /// Adds what one run did.
    fn add(&mut self, finished: &Finished) {
        let Some(ran) = &finished.replay else {
            self.lines = None;
            return;
        };
        let Some(first) = ran.first() else {
            return;
        };
        // The one command a run carries on with after another left its page. A `launch` or a
        // `back` is not one, though it opens a page of its own, so it gets a `wait` as well.
        let carries_on = matches!(first, Command::Wait { gone: false, .. });
        let mut wait = None;
        if let Some(landmark) = self.arrival.take()
            && !carries_on
        {
            let Some(target) = landmark.or_else(|| first.acts_on().cloned()) else {
                self.lines = None;
                return;
            };
            wait = Some(Command::Wait {
                target,
                value: None,
                gone: false,
            });
        }
        if let Some(lines) = &mut self.lines {
            lines.extend(wait.iter().chain(ran).map(Command::to_string));
        }
        self.arrival = finished.left_page.clone();
    }
}

/// The state of one reply while it is written and run.
struct ReplyRun<'a> {
    run: StepRun<'a>,
    shown: &'a Shown,
    /// Lines of the reply read so far.
    number: usize,
    /// Commands read so far.
    commands: usize,
    /// Fills waiting for the next line.
    held: Vec<Line>,
    not_run: Vec<Line>,
    /// Nothing more of this reply runs.
    stopped: bool,
    /// The reply stopped at a `wait` for what the model was never shown.
    guessed: bool,
    ending: Option<Ending>,
    note: Option<String>,
}

impl<'a> ReplyRun<'a> {
    fn new(run: StepRun<'a>, shown: &'a Shown) -> Self {
        Self {
            run,
            shown,
            number: 0,
            commands: 0,
            held: Vec::new(),
            not_run: Vec::new(),
            stopped: false,
            guessed: false,
            ending: None,
            note: None,
        }
    }

    /// Reads and, unless the reply has stopped, runs one complete line.
    async fn line(&mut self, raw: &str) -> Result<(), ToolFailure> {
        self.number += 1;
        let number = self.number;
        let parsed = step_text::parse_line(raw);
        if self.stopped {
            if let Ok(Some(command)) = parsed
                && !matches!(command, Command::Done(_) | Command::Handoff(_))
            {
                self.not_run.push(Line { number, command });
            }
            return Ok(());
        }
        match parsed {
            Ok(None) => Ok(()),
            Err(reason) => {
                self.stop_here();
                let shown: String = raw.trim().chars().take(80).collect();
                self.note = Some(format!(
                    "Line {number} of your reply ({}) {reason}; it and the lines after it did not run. Reply with commands only.",
                    step_text::quote(&shown)
                ));
                Ok(())
            }
            Ok(Some(Command::Handoff(why))) => {
                self.flush().await?;
                self.stopped = true;
                self.ending = Some(Ending::Handoff(why));
                Ok(())
            }
            Ok(Some(Command::Done(answer))) => {
                if self.commands == 0 {
                    self.stopped = true;
                    self.ending = Some(Ending::Done(answer));
                } else {
                    self.flush().await?;
                    self.stopped = true;
                    self.note = Some(
                        "done came after other commands, so it was not taken: write done alone, once the screen you were given shows the goal complete. Check the screen below.".into(),
                    );
                }
                Ok(())
            }
            Ok(Some(command)) => {
                self.commands += 1;
                let line = Line { number, command };
                if matches!(line.command, Command::Fill(..)) {
                    self.held.push(line);
                    return Ok(());
                }
                self.flush().await?;
                if !self.stopped
                    && let Some(unseen) = self.shown.guess_in(&line.command)
                {
                    return self.refuse_guess(line, &unseen).await;
                }
                self.group(vec![line]).await
            }
        }
    }

    /// Runs the fills that were waiting.
    async fn flush(&mut self) -> Result<(), ToolFailure> {
        let held = std::mem::take(&mut self.held);
        self.group(held).await
    }

    async fn group(&mut self, group: Vec<Line>) -> Result<(), ToolFailure> {
        if group.is_empty() {
            return Ok(());
        }
        if self.stopped {
            self.not_run.extend(group);
            return Ok(());
        }
        let before = self.run.lines_run();
        if self.run.run(&group, None).await? == Flow::Stopped {
            self.stopped = true;
            if self.run.lines_run() == before {
                self.not_run.extend(group);
            }
        }
        Ok(())
    }

    /// Stops the reply before a `wait` for `unseen`, which the model was never shown, and leaves
    /// the model the screen at rest.
    async fn refuse_guess(&mut self, line: Line, unseen: &str) -> Result<(), ToolFailure> {
        if self.run.lines_run() == 0 {
            self.run.look().await?;
        }
        self.run.hold(
            &line,
            format!(
                "neither the goal nor a screen you were given has {unseen}, so the wait could only run out of time. Wait only for what you have seen; the screen below is the device now"
            ),
        );
        self.stopped = true;
        self.guessed = true;
        self.not_run.push(line);
        Ok(())
    }

    /// Stops the reply where it is: what waits does not run.
    fn stop_here(&mut self) {
        self.stopped = true;
        let held = std::mem::take(&mut self.held);
        self.not_run.extend(held);
    }
}

fn check_budget(deadline: tokio::time::Instant) -> Result<(), ToolFailure> {
    if tokio::time::Instant::now() >= deadline
        || current_cancellation().is_some_and(|t| t.is_cancelled())
    {
        return Err(ToolFailure::Cancelled);
    }
    Ok(())
}

impl ToolSession {
    /// Drives `device` toward `goal` with a model of the calling agent: see the module comment.
    pub(super) async fn run_goal(
        &self,
        goal: &str,
        app: Option<&str>,
        max_steps: usize,
        save: Option<&Path>,
        device: Option<&DeviceDescriptor>,
        context: &super::CallContext<'_>,
    ) -> Result<ToolOutput, ToolFailure> {
        let device =
            device.ok_or_else(|| ToolFailure::Invalid("run_goal needs a device.".into()))?;
        let _turn = unless_cancelled(self.host.locks.lock(&device.id)).await?;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(600);
        let parent = current_cancellation().unwrap_or_default();
        let stop = parent.child_token();
        let work = with_cancellation(
            stop.clone(),
            context.drive_goal(goal, app, max_steps, save, device, deadline),
        );
        tokio::pin!(work);
        // Dropping a device operation can abandon a gesture mid-touch.
        // Signal normal cancellation and keep the device turn until it settles.
        tokio::select! {
            biased;
            _ = tokio::time::sleep_until(deadline) => {
                stop.cancel();
                let _ = work.await;
            }
            result = &mut work => {
                if tokio::time::Instant::now() < deadline {
                    return result;
                }
            }
        }
        if parent.is_cancelled() {
            return Err(ToolFailure::Cancelled);
        }
        Err(ToolFailure::Failed(
            "Status: timeout\nThe goal reached its ten-minute limit. An action may have been sent. \
             Check the device before continuing. Do not repeat uncertain input.".into(),
        ))
    }
}

impl super::CallContext<'_> {
    async fn drive_goal(
        &self,
        goal: &str,
        app: Option<&str>,
        max_steps: usize,
        save: Option<&Path>,
        device: &DeviceDescriptor,
        deadline: tokio::time::Instant,
    ) -> Result<ToolOutput, ToolFailure> {
        // Refused before the model writes a reply; `save_privately` checks again when it writes.
        if let Some(path) = save
            && let Err(why) = check_save(path)
        {
            return Err(ToolFailure::Invalid(format!(
                "run_goal: cannot save to {}: {why}. Nothing was done.",
                path.display()
            )));
        }
        let source = self.session.goal_source().map_err(ToolFailure::Failed)?;
        let setup = ModelSetup {
            source: source.source,
            program: source.program.clone().unwrap_or_default(),
            model: source.model.clone(),
            effort: source.effort.clone(),
            system: prompt::system(),
            home: self.session.host.goals.home(),
        };
        let model_name = match &setup.effort {
            Some(effort) => format!("{} {} ({effort})", source.source.title(), setup.model),
            None => format!("{} {}", source.source.title(), setup.model),
        };
        let starter: Arc<dyn ModelStarter> = self
            .session
            .host
            .goals
            .starter()
            .unwrap_or_else(|| Arc::new(ProgramStarter));
        check_budget(deadline)?;
        let started = Instant::now();
        let mut log = GoalLog::default();

        // The model starts while the app launches or the screen is read.
        let opening = async {
            let mut run = StepRun::from_screen(self, device, None);
            match app {
                Some(app) => {
                    let launch = [Line {
                        number: 1,
                        command: Command::Launch(app.to_owned()),
                    }];
                    run.run(&launch, None).await?;
                }
                None => run.look().await?,
            }
            run.conclude(&[]).await
        };
        let (conversation, opening) =
            tokio::join!(unless_cancelled(starter.start(&setup)), opening);
        let opening = opening?;
        let conversation = conversation?;
        log.add("Before the model", &opening.report);
        if let Some(sentence) = &opening.refused {
            let status = Status::Taken(sentence.clone());
            return Ok(log.output(status, &opening, &model_name, started));
        }
        // The opening screen may have finished long before the model started. Check
        // again before sending it or including it in a startup failure.
        if let Err(sentence) = self.check(Some(device)).await? {
            return Ok(log.output(Status::Taken(sentence), &opening, &model_name, started));
        }
        if opening.declined {
            return Ok(log.output(Status::Declined, &opening, &model_name, started));
        }
        if opening.failed {
            let why = opening
                .report
                .last()
                .cloned()
                .unwrap_or_else(|| "The app did not launch.".into());
            return Ok(log.output(Status::Failed(why), &opening, &model_name, started));
        }
        let mut conversation = match conversation {
            Ok(conversation) => conversation,
            Err(error) => {
                return Ok(log.output(
                    Status::ModelError(error.to_string()),
                    &opening,
                    &model_name,
                    started,
                ));
            }
        };
        let opening_words = match app {
            Some(_) => format!(
                "Tether launched the app first: {}",
                opening.report.join(" ")
            ),
            None => "This is the screen the device shows.".to_owned(),
        };
        let mut message = prompt::first_turn(goal, &opening_words, &opening.screen_text);
        let mut shown = Shown::new(goal);
        shown.add_screen(&opening.screen_text);
        let mut script = Script::new();
        script.add(&opening);
        let mut screen = opening.screen.clone();
        let mut last = opening;
        let mut idle = 0;
        let status = loop {
            check_budget(deadline)?;
            if log.replies == max_steps {
                break Status::StepLimit;
            }
            log.replies += 1;
            if let Err(error) = unless_cancelled(conversation.send(&message)).await? {
                // A failed send can also have waited since the last screen check.
                if let Err(sentence) = self.check(Some(device)).await? {
                    break Status::Taken(sentence);
                }
                break Status::ModelError(error.to_string());
            }
            let turn = self
                .goal_turn(
                    conversation.as_mut(),
                    device,
                    screen.take(),
                    &shown,
                    deadline,
                )
                .await?;
            log.add(&format!("Reply {}", log.replies), &turn.finished.report);
            log.commands += turn.ran;
            let Turn {
                finished,
                ending,
                note,
                ran,
                guessed,
                model_error,
            } = turn;
            let declined = finished.declined;
            if let Some(sentence) = finished.refused.clone() {
                last = finished;
                break Status::Taken(sentence);
            }
            shown.add_screen(&finished.screen_text);
            script.add(&finished);
            message = prompt::next_turn(note.as_deref(), &finished.text);
            screen = finished.screen.clone();
            last = finished;
            if let Some(error) = model_error {
                break Status::ModelError(error);
            }
            if declined {
                break Status::Declined;
            }
            match ending {
                Some(Ending::Done(answer)) => break Status::Done(answer),
                Some(Ending::Handoff(why)) => break Status::Handoff(why),
                None => {}
            }
            // A reply stopped at a guessed wait gave the model a screen to go on from.
            idle = if ran == 0 && !guessed { idle + 1 } else { 0 };
            if idle == 2 {
                break Status::Failed(
                    "The model wrote nothing that could run twice in a row.".into(),
                );
            }
        };
        drop(conversation);
        check_budget(deadline)?;
        log.repeat(matches!(status, Status::Done(_)).then_some(script), save);
        Ok(log.output(status, &last, &model_name, started))
    }

    /// Sends nothing: reads one reply as it is written and runs it from `screen`.
    async fn goal_turn(
        &self,
        conversation: &mut dyn Conversation,
        device: &DeviceDescriptor,
        screen: Option<UiElement>,
        shown: &Shown,
        deadline: tokio::time::Instant,
    ) -> Result<Turn, ToolFailure> {
        let mut reply = ReplyRun::new(StepRun::from_screen(self, device, screen), shown);
        let mut buffer = String::new();
        let mut model_error = None;
        loop {
            // An always-ready stream need not yield to the outer timer.
            check_budget(deadline)?;
            let piece = match unless_cancelled(conversation.next()).await? {
                Ok(piece) => piece,
                Err(error) => {
                    model_error = Some(error.to_string());
                    reply.stop_here();
                    break;
                }
            };
            check_budget(deadline)?;
            match piece {
                Piece::Text(text) => {
                    buffer.push_str(&text);
                    while let Some(end) = buffer.find('\n') {
                        let line: String = buffer.drain(..=end).collect();
                        check_budget(deadline)?;
                        reply.line(&line).await?;
                    }
                }
                Piece::End => {
                    if !buffer.trim().is_empty() {
                        let line = std::mem::take(&mut buffer);
                        check_budget(deadline)?;
                        reply.line(&line).await?;
                    }
                    break;
                }
            }
        }
        check_budget(deadline)?;
        if !reply.stopped {
            reply.flush().await?;
        }
        if reply.commands == 0 && reply.ending.is_none() && reply.note.is_none() {
            reply.note = Some(
                "Your reply held no command. Reply with commands, or with done or handoff alone."
                    .into(),
            );
        }
        let ran = reply.run.lines_run();
        let guessed = reply.guessed;
        let ReplyRun {
            run,
            not_run,
            ending,
            note,
            ..
        } = reply;
        let finished = run.conclude(&not_run).await?;
        Ok(Turn {
            finished,
            ending,
            note,
            ran,
            guessed,
            model_error,
        })
    }
}

/// What the result reports besides the screen.
#[derive(Default)]
struct GoalLog {
    replies: usize,
    commands: usize,
    lines: Vec<String>,
}

impl GoalLog {
    fn add(&mut self, heading: &str, report: &[String]) {
        if report.is_empty() {
            return;
        }
        self.lines.push(format!("{heading}:"));
        self.lines.extend(report.iter().cloned());
    }

    /// Adds the commands to do the goal again with, and writes them to `save` when it is given.
    /// `script` is `None` for a goal that did not end with `done`: what it ran reached nothing
    /// worth repeating.
    fn repeat(&mut self, script: Option<Script>, save: Option<&Path>) {
        let unsaved =
            |why: &str| save.map(|path| format!("Nothing was saved to {}: {why}.", path.display()));
        let lines = match script.map(|script| script.lines) {
            None => {
                self.lines.extend(unsaved("the goal did not end with done"));
                return;
            }
            Some(None) => {
                self.lines.push(
                    "These commands cannot be given to run_steps to do the goal again: one named its element only by a ref, or began a page that has nothing to wait for by name.".into(),
                );
                self.lines
                    .extend(unsaved("the commands cannot be run again as they are"));
                return;
            }
            Some(Some(lines)) => lines,
        };
        if lines.is_empty() {
            self.lines.extend(unsaved("no command ran"));
            return;
        }
        let text = lines.join("\n");
        if !self.lines.is_empty() {
            self.lines.push(String::new());
        }
        if let Some(path) = save {
            self.lines
                .push(match save_privately(path, &format!("{text}\n")) {
                    Ok(()) => format!(
                        "Saved the commands below to {}. Only its owner can read the file: it holds whatever the commands typed.",
                        path.display()
                    ),
                    Err(error) => format!(
                        "Could not save the commands below to {}: {error}.",
                        path.display()
                    ),
                });
        }
        // Last, so the commands end where the log does.
        self.lines.push(
            "To do this again without the model, give run_steps these commands (the run stops where a screen differs from this time):".into(),
        );
        self.lines.push(text);
    }

    fn output(&self, status: Status, last: &Finished, model: &str, started: Instant) -> ToolOutput {
        let seconds = started.elapsed().as_secs_f64();
        let mut text = format!("Status: {}\n", status.word());
        match &status {
            Status::Done(answer) => text.push_str(&format!("Answer: {answer}\n")),
            Status::Handoff(why) => text.push_str(&format!("A person is needed: {why}\n")),
            Status::StepLimit => text.push_str(&format!(
                "The model wrote {} replies, the most this call allowed, without finishing.\n",
                self.replies
            )),
            Status::Failed(why) => text.push_str(&format!("Why: {why}\n")),
            Status::Declined => text.push_str(
                "The person declined a command's approval, so the goal stopped. Do not retry it without asking.\n",
            ),
            Status::Taken(sentence) => text.push_str(&format!(
                "Why: {} Nothing more was sent to the device or the model.\n",
                no_longer_held_alone(sentence)
            )),
            Status::ModelError(why) => text.push_str(&format!(
                "The model stopped: {why}\nWhat ran is below; nothing was sent again. Carry on yourself from this screen.\n"
            )),
        }
        let replies = if self.replies == 1 {
            "reply"
        } else {
            "replies"
        };
        let commands = if self.commands == 1 {
            "command"
        } else {
            "commands"
        };
        text.push_str(&format!(
            "Model: {model}. {} {replies}, {} {commands} run, {seconds:.1} s.\n",
            self.replies, self.commands
        ));
        if !self.lines.is_empty() {
            text.push('\n');
            text.push_str(&self.lines.join("\n"));
            text.push('\n');
        }
        if let Some(stop) = &last.stop {
            text.push_str(&format!("{stop}\n"));
        }
        if matches!(status, Status::Taken(_)) {
            text.push('\n');
            text.push_str(SCREEN_NOT_SHOWN);
        } else {
            text.push_str("\nThe screen now:\n");
            text.push_str(&last.screen_text);
        }
        let summary = match &status {
            Status::Done(_) => format!("Goal done in {} {replies}", self.replies),
            Status::Handoff(_) => "Goal handed to a person".to_owned(),
            Status::StepLimit => "Goal not finished".to_owned(),
            Status::Failed(_) => "Goal failed".to_owned(),
            Status::Declined => "Goal declined".to_owned(),
            Status::Taken(_) => format!("Goal stopped: {}", super::NO_LONGER_HELD),
            Status::ModelError(_) => "Goal's model failed".to_owned(),
        };
        ToolOutput {
            content: vec![Content::Text(text)],
            summary: Some(summary),
            is_error: !matches!(status, Status::Done(_) | Status::Handoff(_)),
        }
    }
}

/// Why an existing file is not taken for `save`.
const NOT_PRIVATE: &str = "use a private regular file you own (mode 0600)";

/// Whether a file is one `save` may replace: a regular file of this user's alone, with no other
/// name and no permission for anyone else.
fn is_private(metadata: &std::fs::Metadata) -> bool {
    // SAFETY: geteuid takes no arguments and has no preconditions.
    metadata.is_file()
        && metadata.nlink() == 1
        && metadata.uid() == unsafe { libc::geteuid() }
        && metadata.mode() & 0o077 == 0
}

/// Refuses a `save` path whose file exists and could not be replaced, before the goal starts.
/// A missing file is fine. Only a hint: [`save_privately`] checks the file it opens.
fn check_save(path: &Path) -> Result<(), &'static str> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if !is_private(&metadata) => Err(NOT_PRIVATE),
        _ => Ok(()),
    }
}

/// Writes `text` to `path` so that only its owner can read it: the commands of a goal hold
/// whatever they typed, passwords included. Missing folders are made, and a new file is created
/// with mode 0600. An existing file is opened without following a symbolic link and replaced only
/// when [`is_private`]; anything else is left as it was.
fn save_privately(path: &Path, text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => existing_private(path)?,
        Err(error) => return Err(error),
    };
    file.write_all(text.as_bytes())
}

/// Opens the file already at `path` for replacing, if it is private, and empties it.
fn existing_private(path: &Path) -> io::Result<File> {
    // O_NOFOLLOW refuses a symbolic link; O_NONBLOCK keeps a named pipe from blocking the open.
    let file = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| match error.raw_os_error() {
            Some(libc::ELOOP | libc::ENXIO | libc::EISDIR) => io::Error::other(NOT_PRIVATE),
            _ => error,
        })?;
    if !is_private(&file.metadata()?) {
        return Err(io::Error::other(NOT_PRIVATE));
    }
    file.set_len(0)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    /// An empty folder of this test's own; the test removes it.
    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("tether-goal-save-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path).unwrap().mode() & 0o777
    }

    #[test]
    fn a_new_file_is_made_with_its_folders_and_only_its_owner_can_read_it() {
        let folder = scratch("new");
        let file = folder.join("flows/pay.steps");
        save_privately(&file, "tap \"Next\"\n").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "tap \"Next\"\n");
        assert_eq!(mode(&file), 0o600);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_private_file_is_replaced() {
        let folder = scratch("private");
        let file = folder.join("pay.steps");
        std::fs::write(&file, "an older and longer text\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(check_save(&file), Ok(()));
        save_privately(&file, "back\n").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "back\n");
        assert_eq!(mode(&file), 0o600);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_file_others_can_read_is_left_as_it_was() {
        let folder = scratch("shared");
        let file = folder.join("pay.steps");
        std::fs::write(&file, "kept\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(check_save(&file), Err(NOT_PRIVATE));
        let error = save_privately(&file, "secret\n").unwrap_err();
        assert_eq!(error.to_string(), NOT_PRIVATE);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "kept\n");
        assert_eq!(mode(&file), 0o644);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_symbolic_link_is_not_followed() {
        let folder = scratch("link");
        let target = folder.join("target.steps");
        std::fs::write(&target, "kept\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = folder.join("pay.steps");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(check_save(&link), Err(NOT_PRIVATE));
        let error = save_privately(&link, "secret\n").unwrap_err();
        assert_eq!(error.to_string(), NOT_PRIVATE);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "kept\n");
        // A link to nowhere is not followed either: nothing is made where it points.
        let nowhere = folder.join("nowhere.steps");
        let dangling = folder.join("dangling.steps");
        std::os::unix::fs::symlink(&nowhere, &dangling).unwrap();
        assert!(save_privately(&dangling, "secret\n").is_err());
        assert!(!nowhere.exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_file_with_a_second_name_is_left_as_it_was() {
        let folder = scratch("hard-link");
        let file = folder.join("pay.steps");
        std::fs::write(&file, "kept\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::hard_link(&file, folder.join("other.steps")).unwrap();
        assert_eq!(
            save_privately(&file, "secret\n").unwrap_err().to_string(),
            NOT_PRIVATE
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "kept\n");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
