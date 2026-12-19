//! A conversation with a model: one per goal, kept for the whole goal so each turn sends only
//! what is new.
//!
//! [`ModelStarter`] starts one, [`Conversation`] carries its turns. The real starter,
//! [`ProgramStarter`], runs the calling agent's program through [`ModelProcess`] and leaves the
//! program's own line protocol to a driver ([`Protocol`]): a state machine that is handed each
//! line the program writes and answers with the lines to write back and what happened, so the
//! drivers are tested against recorded output without starting anything.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;

use super::ModelSource;
use super::process::ModelProcess;

/// What a goal's model runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSetup {
    pub source: ModelSource,
    pub program: PathBuf,
    pub model: String,
    pub effort: Option<String>,
    /// The system prompt, sent once.
    pub system: String,
    /// The person's home folder, where the program keeps its login.
    pub home: PathBuf,
}

/// Why a model could not answer. Nothing is sent to the model again after one: the goal ends.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ModelError {
    /// The program could not be started, or did not set up a conversation.
    #[error("{0}")]
    Start(String),
    /// A turn failed: the program reported an error, stopped, or wrote what its driver does not
    /// understand.
    #[error("{0}")]
    Turn(String),
    /// The program wrote nothing for too long.
    #[error("{0}")]
    TimedOut(String),
}

/// A piece of the model's reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    /// More of the reply's text, as it is written.
    Text(String),
    /// The reply is complete.
    End,
}

#[async_trait]
pub trait ModelStarter: Send + Sync {
    async fn start(&self, setup: &ModelSetup) -> Result<Box<dyn Conversation>, ModelError>;
}

#[async_trait]
pub trait Conversation: Send {
    /// Sends the next user turn. The reply comes through [`Conversation::next`].
    async fn send(&mut self, text: &str) -> Result<(), ModelError>;
    /// The next piece of the reply to the last turn sent.
    async fn next(&mut self) -> Result<Piece, ModelError>;
}

/// What a driver makes of a line from its program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The conversation is set up; turns can be sent.
    Ready,
    Text(String),
    /// The reply to the last turn is complete.
    End,
    /// The conversation cannot go on, and why.
    Failed(String),
}

/// A driver's answer to a line: lines to write back to the program, and what happened.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reaction {
    pub write: Vec<String>,
    pub events: Vec<Event>,
}

impl Reaction {
    pub fn event(event: Event) -> Self {
        Self {
            write: Vec::new(),
            events: vec![event],
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::event(Event::Failed(message.into()))
    }

    pub fn write(line: String) -> Self {
        Self {
            write: vec![line],
            events: Vec::new(),
        }
    }
}

/// One program's line protocol.
pub trait Protocol: Send {
    /// The program's arguments.
    fn arguments(&self) -> Vec<String>;
    /// What to write once the program has started in the empty `folder`; [`Event::Ready`] among
    /// the events when no handshake is needed.
    fn start(&mut self, folder: &Path) -> Reaction;
    /// The lines that send one user turn.
    fn send(&mut self, text: &str) -> Vec<String>;
    /// Handles one line the program wrote.
    fn read(&mut self, line: &str) -> Reaction;
}

/// The longest a program may take to set up a conversation.
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// The longest a program may write nothing while it answers.
const QUIET_TIMEOUT: Duration = Duration::from_secs(120);

/// Starts the calling agent's own program.
pub struct ProgramStarter;

#[async_trait]
impl ModelStarter for ProgramStarter {
    async fn start(&self, setup: &ModelSetup) -> Result<Box<dyn Conversation>, ModelError> {
        let protocol: Box<dyn Protocol> = match setup.source {
            ModelSource::ClaudeCode => Box::new(super::claude::ClaudeProtocol::new(setup)),
            ModelSource::Codex => Box::new(super::codex::CodexProtocol::new(setup)),
            ModelSource::Antigravity => {
                Box::new(super::antigravity::AntigravityProtocol::new(setup))
            }
        };
        let conversation = ProgramConversation::start(setup, protocol).await?;
        Ok(Box::new(conversation))
    }
}

/// A conversation with a program over its driver.
pub struct ProgramConversation {
    title: &'static str,
    process: ModelProcess,
    protocol: Box<dyn Protocol>,
    pending: VecDeque<Event>,
}

impl ProgramConversation {
    async fn start(
        setup: &ModelSetup,
        mut protocol: Box<dyn Protocol>,
    ) -> Result<Self, ModelError> {
        let title = setup.source.title();
        let process = ModelProcess::spawn(&setup.program, &protocol.arguments(), &setup.home)
            .map_err(|error| ModelError::Start(format!("{title}: {error}")))?;
        let start = protocol.start(process.folder());
        let mut conversation = Self {
            title,
            process,
            protocol,
            pending: VecDeque::new(),
        };
        conversation
            .apply(start)
            .await
            .map_err(|error| ModelError::Start(error.to_string()))?;
        let ready = async {
            loop {
                match conversation.event().await? {
                    Event::Ready => return Ok(()),
                    Event::Failed(message) => {
                        return Err(ModelError::Start(format!("{title}: {message}")));
                    }
                    // Nothing has been asked yet.
                    Event::Text(_) | Event::End => {}
                }
            }
        };
        match tokio::time::timeout(START_TIMEOUT, ready).await {
            Ok(Ok(())) => Ok(conversation),
            Ok(Err(error)) => Err(match error {
                ModelError::Start(_) => error,
                other => ModelError::Start(other.to_string()),
            }),
            Err(_) => Err(ModelError::Start(format!(
                "{title} did not set up a conversation within {} seconds.",
                START_TIMEOUT.as_secs()
            ))),
        }
    }

    async fn apply(&mut self, reaction: Reaction) -> Result<(), ModelError> {
        for line in reaction.write {
            self.process
                .write_line(&line)
                .await
                .map_err(|error| ModelError::Turn(format!("{}: {error}", self.title)))?;
        }
        self.pending.extend(reaction.events);
        Ok(())
    }

    /// The next event, reading lines until the driver makes one.
    async fn event(&mut self) -> Result<Event, ModelError> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                return Ok(event);
            }
            let line = match self.process.read_line().await {
                Ok(Some(line)) => line,
                Ok(None) => {
                    let why = self.process.ended().await;
                    return Err(ModelError::Turn(format!("{}: {why}", self.title)));
                }
                Err(error) => return Err(ModelError::Turn(format!("{}: {error}", self.title))),
            };
            if line.trim().is_empty() {
                continue;
            }
            let reaction = self.protocol.read(&line);
            self.apply(reaction).await?;
        }
    }
}

#[async_trait]
impl Conversation for ProgramConversation {
    async fn send(&mut self, text: &str) -> Result<(), ModelError> {
        let lines = self.protocol.send(text);
        self.apply(Reaction {
            write: lines,
            events: Vec::new(),
        })
        .await
    }

    async fn next(&mut self) -> Result<Piece, ModelError> {
        loop {
            let event = match tokio::time::timeout(QUIET_TIMEOUT, self.event()).await {
                Ok(event) => event?,
                Err(_) => {
                    return Err(ModelError::TimedOut(format!(
                        "{} wrote nothing for {} seconds.",
                        self.title,
                        QUIET_TIMEOUT.as_secs()
                    )));
                }
            };
            match event {
                Event::Text(text) => return Ok(Piece::Text(text)),
                Event::End => return Ok(Piece::End),
                Event::Failed(message) => {
                    return Err(ModelError::Turn(format!("{}: {message}", self.title)));
                }
                Event::Ready => {}
            }
        }
    }
}

/// Reads a JSON line, or says why it is not one.
pub(crate) fn json_line(line: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(line).map_err(|_| {
        let shown: String = line.chars().take(200).collect();
        format!("it wrote a line that is not JSON: {shown}")
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A starter that never starts anything.
    pub struct NoModel;

    #[async_trait]
    impl ModelStarter for NoModel {
        async fn start(&self, _setup: &ModelSetup) -> Result<Box<dyn Conversation>, ModelError> {
            Err(ModelError::Start("no model".into()))
        }
    }

    /// Feeds `lines` to `protocol` and gathers what it writes and reports.
    pub fn feed(protocol: &mut dyn Protocol, lines: &[&str]) -> Reaction {
        let mut all = Reaction::default();
        for line in lines {
            let reaction = protocol.read(line);
            all.write.extend(reaction.write);
            all.events.extend(reaction.events);
        }
        all
    }

    /// The text events joined, and the other events in order.
    pub fn text_of(events: &[Event]) -> String {
        events
            .iter()
            .filter_map(|event| match event {
                Event::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn setup(source: ModelSource) -> ModelSetup {
        ModelSetup {
            source,
            program: PathBuf::from("/Users/someone/.local/bin/program"),
            model: source.defaults().model.to_owned(),
            effort: source.defaults().effort.map(str::to_owned),
            system: "You write device commands.".into(),
            home: PathBuf::from("/Users/someone"),
        }
    }

    /// A conversation over a shell script that speaks a made-up protocol: it ends each reply
    /// with a line "END".
    struct EchoProtocol;

    impl Protocol for EchoProtocol {
        fn arguments(&self) -> Vec<String> {
            vec![
                "-c".into(),
                "echo READY; while read line; do echo \"you said $line\"; echo END; done".into(),
            ]
        }
        fn start(&mut self, _folder: &Path) -> Reaction {
            Reaction::default()
        }
        fn send(&mut self, text: &str) -> Vec<String> {
            vec![text.to_owned()]
        }
        fn read(&mut self, line: &str) -> Reaction {
            match line {
                "READY" => Reaction::event(Event::Ready),
                "END" => Reaction::event(Event::End),
                text => Reaction::event(Event::Text(text.to_owned())),
            }
        }
    }

    #[tokio::test]
    async fn a_program_conversation_waits_for_ready_then_carries_turns() {
        let mut setup = setup(ModelSource::ClaudeCode);
        setup.program = PathBuf::from("/bin/sh");
        setup.home = std::env::temp_dir();
        let mut conversation = ProgramConversation::start(&setup, Box::new(EchoProtocol))
            .await
            .unwrap();
        for word in ["one", "two"] {
            conversation.send(word).await.unwrap();
            assert_eq!(
                conversation.next().await.unwrap(),
                Piece::Text(format!("you said {word}"))
            );
            assert_eq!(conversation.next().await.unwrap(), Piece::End);
        }
    }

    #[tokio::test]
    async fn a_program_that_stops_mid_turn_ends_the_conversation_with_why() {
        struct Quits;
        impl Protocol for Quits {
            fn arguments(&self) -> Vec<String> {
                vec![
                    "-c".into(),
                    "echo READY; read line; echo 'usage limit reached' >&2; exit 1".into(),
                ]
            }
            fn start(&mut self, _folder: &Path) -> Reaction {
                Reaction::default()
            }
            fn send(&mut self, text: &str) -> Vec<String> {
                vec![text.to_owned()]
            }
            fn read(&mut self, line: &str) -> Reaction {
                match line {
                    "READY" => Reaction::event(Event::Ready),
                    _ => Reaction::default(),
                }
            }
        }
        let mut setup = setup(ModelSource::Codex);
        setup.program = PathBuf::from("/bin/sh");
        setup.home = std::env::temp_dir();
        let mut conversation = ProgramConversation::start(&setup, Box::new(Quits))
            .await
            .unwrap();
        conversation.send("go").await.unwrap();
        let error = conversation.next().await.unwrap_err();
        let message = error.to_string();
        assert!(message.starts_with("Codex: it stopped"), "{message}");
        assert!(message.contains("usage limit reached"), "{message}");
    }

    #[tokio::test]
    async fn a_program_that_cannot_start_says_so() {
        let mut setup = setup(ModelSource::Antigravity);
        setup.program = PathBuf::from("/nonexistent/antigravity");
        let error = ProgramConversation::start(&setup, Box::new(EchoProtocol))
            .await
            .err()
            .unwrap();
        assert!(
            matches!(&error, ModelError::Start(m) if m.starts_with("Antigravity: could not start /nonexistent/antigravity")),
            "{error}"
        );
    }
}
