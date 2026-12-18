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
//! A reply that stops being commands stops running there; the model is told which line was not
//! one. `done` is taken only alone in a reply, so the answer always rests on a screen the model
//! has seen; `handoff` is taken anywhere. The goal ends on `done`, `handoff`, the reply limit, a
//! declined approval, two replies in a row with nothing to run, a model that fails, or a cancelled
//! call (which stops the model's program at once).

use std::sync::Arc;
use std::time::Instant;

use super::super::step_text::{self, Command, Line};
use super::super::{Content, ToolFailure, ToolOutput};
use super::step_runner::{Finished, Flow, StepRun};
use super::{ToolSession, unless_cancelled};
use crate::goal::model::ProgramStarter;
use crate::goal::{Conversation, ModelSetup, ModelStarter, Piece, prompt};
use crate::model::{DeviceDescriptor, UiElement};

/// How a goal ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Status {
    Done(String),
    Handoff(String),
    StepLimit,
    Failed(String),
    Declined,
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
    /// The model failed partway; what ran is in `finished`.
    model_error: Option<String>,
}

/// The state of one reply while it is written and run.
struct ReplyRun<'a> {
    run: StepRun<'a>,
    /// Lines of the reply read so far.
    number: usize,
    /// Commands read so far.
    commands: usize,
    /// Fills waiting for the next line.
    held: Vec<Line>,
    not_run: Vec<Line>,
    /// Nothing more of this reply runs.
    stopped: bool,
    ending: Option<Ending>,
    note: Option<String>,
}

impl<'a> ReplyRun<'a> {
    fn new(run: StepRun<'a>) -> Self {
        Self {
            run,
            number: 0,
            commands: 0,
            held: Vec::new(),
            not_run: Vec::new(),
            stopped: false,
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
        if self.run.run(&group).await? == Flow::Stopped {
            self.stopped = true;
            if self.run.lines_run() == before {
                self.not_run.extend(group);
            }
        }
        Ok(())
    }

    /// Stops the reply where it is: what waits does not run.
    fn stop_here(&mut self) {
        self.stopped = true;
        let held = std::mem::take(&mut self.held);
        self.not_run.extend(held);
    }
}

impl ToolSession {
    /// Drives `device` toward `goal` with a model of the calling agent: see the module comment.
    pub(super) async fn run_goal(
        &self,
        goal: &str,
        app: Option<&str>,
        max_steps: usize,
        device: Option<&DeviceDescriptor>,
    ) -> Result<ToolOutput, ToolFailure> {
        let device =
            device.ok_or_else(|| ToolFailure::Invalid("run_goal needs a device.".into()))?;
        let source = self.goal_source().map_err(ToolFailure::Failed)?;
        let setup = ModelSetup {
            source: source.source,
            program: source.program.clone().unwrap_or_default(),
            model: source.model.clone(),
            effort: source.effort.clone(),
            system: prompt::system(),
            home: self.host.goals.home(),
        };
        let model_name = match &setup.effort {
            Some(effort) => format!("{} {} ({effort})", source.source.title(), setup.model),
            None => format!("{} {}", source.source.title(), setup.model),
        };
        let starter: Arc<dyn ModelStarter> = self
            .host
            .goals
            .starter()
            .unwrap_or_else(|| Arc::new(ProgramStarter));
        let _turn = unless_cancelled(self.host.locks.lock(&device.id)).await?;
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
                    run.run(&launch).await?;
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
        let mut screen = opening.screen.clone();
        let mut last = opening;
        let mut idle = 0;
        let status = loop {
            if log.replies == max_steps {
                break Status::StepLimit;
            }
            log.replies += 1;
            if let Err(error) = unless_cancelled(conversation.send(&message)).await? {
                break Status::ModelError(error.to_string());
            }
            let turn = self
                .goal_turn(conversation.as_mut(), device, screen.take())
                .await?;
            log.add(&format!("Reply {}", log.replies), &turn.finished.report);
            log.commands += turn.ran;
            let Turn {
                finished,
                ending,
                note,
                ran,
                model_error,
            } = turn;
            let declined = finished.declined;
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
            idle = if ran == 0 { idle + 1 } else { 0 };
            if idle == 2 {
                break Status::Failed(
                    "The model wrote nothing that could run twice in a row.".into(),
                );
            }
        };
        drop(conversation);
        Ok(log.output(status, &last, &model_name, started))
    }

    /// Sends nothing: reads one reply as it is written and runs it from `screen`.
    async fn goal_turn(
        &self,
        conversation: &mut dyn Conversation,
        device: &DeviceDescriptor,
        screen: Option<UiElement>,
    ) -> Result<Turn, ToolFailure> {
        let mut reply = ReplyRun::new(StepRun::from_screen(self, device, screen));
        let mut buffer = String::new();
        let mut model_error = None;
        loop {
            let piece = match unless_cancelled(conversation.next()).await? {
                Ok(piece) => piece,
                Err(error) => {
                    model_error = Some(error.to_string());
                    reply.stop_here();
                    break;
                }
            };
            match piece {
                Piece::Text(text) => {
                    buffer.push_str(&text);
                    while let Some(end) = buffer.find('\n') {
                        let line: String = buffer.drain(..=end).collect();
                        reply.line(&line).await?;
                    }
                }
                Piece::End => {
                    if !buffer.trim().is_empty() {
                        let line = std::mem::take(&mut buffer);
                        reply.line(&line).await?;
                    }
                    break;
                }
            }
        }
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
        text.push_str("\nThe screen now:\n");
        text.push_str(&last.screen_text);
        let summary = match &status {
            Status::Done(_) => format!("Goal done in {} {replies}", self.replies),
            Status::Handoff(_) => "Goal handed to a person".to_owned(),
            Status::StepLimit => "Goal not finished".to_owned(),
            Status::Failed(_) => "Goal failed".to_owned(),
            Status::Declined => "Goal declined".to_owned(),
            Status::ModelError(_) => "Goal's model failed".to_owned(),
        };
        ToolOutput {
            content: vec![Content::Text(text)],
            summary: Some(summary),
            is_error: !matches!(status, Status::Done(_) | Status::Handoff(_)),
        }
    }
}
