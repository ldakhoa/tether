//! `holds`, `release`, `settings`, `token` and `device` on the hub's own computer. They ask the
//! running hub over its local socket, as its own user, and print what `tether-fleet admin` prints
//! from another computer.

use std::io::Write;
use std::path::Path;

use bytes::Bytes;
use http::Method;
use tether_hub_link::administration::{Command, Side, Step, Verb};

use crate::command::{STATE_DIR_VARIABLE, Settings};
use crate::status::{self, AskError};

/// Why a command did not do what it should.
#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    /// Whether it has to be written differently, such as with `--yes`.
    pub usage: bool,
    pub message: String,
}

impl Failure {
    fn new(message: impl Into<String>) -> Self {
        Self {
            usage: false,
            message: message.into(),
        }
    }
}

/// Whether these words are a command of this module.
pub fn begins(words: &[impl AsRef<str>]) -> bool {
    (words.first())
        .is_some_and(|word| tether_hub_link::administration::begins(word.as_ref(), Side::Near))
}

/// Reads the words, options included.
pub fn parse(words: &[impl AsRef<str>]) -> Result<Command, String> {
    Command::parse(words, Side::Near)
}

/// Runs a command against the hub of the state folder and prints the outcome.
pub async fn run(
    command: &Command,
    settings: &Settings,
    json: bool,
    out: &mut impl Write,
) -> Result<(), Failure> {
    let Some(folder) = &settings.state_dir else {
        return Err(Failure::new(format!(
            "Give the hub's state folder with --state-dir or {STATE_DIR_VARIABLE}."
        )));
    };
    let mut session = command.session(json);
    loop {
        let call = session.call();
        let method = match call.verb {
            Verb::Get => Method::GET,
            Verb::Post => Method::POST,
            Verb::Put => Method::PUT,
        };
        let body = (call.body.as_ref())
            .map(|body| Bytes::from(body.to_string()))
            .unwrap_or_default();
        let (status, answer) = match status::request(folder, method, &call.near(), body).await {
            Ok(answered) => answered,
            Err(AskError::Failed(_)) if session.may_ask_again() => {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                continue;
            }
            Err(error) => return Err(unanswered(error, folder, command.changes())),
        };
        match session.answered(status.as_u16(), answer) {
            Step::Wait(time) => tokio::time::sleep(time).await,
            Step::Done { output, complete } => {
                (out.write_all(output.as_bytes()).and_then(|()| out.flush()))
                    .map_err(|error| Failure::new(error.to_string()))?;
                return if complete {
                    Ok(())
                } else {
                    Err(Failure::new("Not every device is known to be free."))
                };
            }
            Step::Refused { message, usage } => return Err(Failure { usage, message }),
        }
    }
}

fn unanswered(error: AskError, folder: &Path, changes: bool) -> Failure {
    let folder = folder.display();
    Failure::new(match error {
        AskError::NotRunning(why) => format!(
            "No hub is running with the state folder {folder} ({why}). This command asks the running hub."
        ),
        AskError::Failed(why) if changes => format!(
            "The hub with the state folder {folder} did not answer: {why}. The change may have been made; look before you try again."
        ),
        AskError::Failed(why) => {
            format!("The hub with the state folder {folder} did not answer: {why}.")
        }
    })
}
