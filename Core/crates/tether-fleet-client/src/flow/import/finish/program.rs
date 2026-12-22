//! A program of the person's own that writes the missing steps. Each turn is one JSON line in
//! each direction: Tether writes `{"message": …}` (the first line also holds `version` and
//! `system`), and the program answers with one line in the form the system text describes.
use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use tether_core::goal::process::ModelProcess;
use tether_core::goal::{Conversation, ModelError, ModelSetup, ModelStarter, Piece};

/// The longest a program may take for one answer.
const ANSWER: Duration = Duration::from_secs(120);

pub(super) struct Lines(pub PathBuf);

struct Talking {
    process: ModelProcess,
    system: Option<String>,
    answered: bool,
}

#[async_trait]
impl ModelStarter for Lines {
    async fn start(&self, setup: &ModelSetup) -> Result<Box<dyn Conversation>, ModelError> {
        let process = ModelProcess::spawn(&self.0, &[], &setup.home).map_err(ModelError::Start)?;
        Ok(Box::new(Talking {
            process,
            system: Some(setup.system.clone()),
            answered: false,
        }))
    }
}

#[async_trait]
impl Conversation for Talking {
    async fn send(&mut self, text: &str) -> Result<(), ModelError> {
        let line = match self.system.take() {
            Some(system) => json!({"version":1,"system":system,"message":text}),
            None => json!({"message":text}),
        };
        self.answered = false;
        tokio::time::timeout(ANSWER, self.process.write_line(&line.to_string()))
            .await
            .map_err(|_| ModelError::TimedOut("The program does not read its input.".into()))?
            .map_err(ModelError::Turn)
    }

    async fn next(&mut self) -> Result<Piece, ModelError> {
        if self.answered {
            return Ok(Piece::End);
        }
        match tokio::time::timeout(ANSWER, self.process.read_line()).await {
            Ok(Ok(Some(line))) => {
                self.answered = true;
                Ok(Piece::Text(line))
            }
            Ok(Ok(None)) => Err(ModelError::Turn("The program ended.".into())),
            Ok(Err(error)) => Err(ModelError::Turn(error)),
            Err(_) => Err(ModelError::TimedOut("The program did not answer.".into())),
        }
    }
}
