//! Runs the launcher the operator installed. Every command about one phone names its folder, even
//! when just one phone exists.
use std::fs::File;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use serde::Deserialize;
use tether_core::device::current_cancellation;
use tether_core::model::{DeviceError, DeviceResult};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::failure;

const MAX_OUTPUT: u64 = 8 * 1024 * 1024;

/// How a command ended that ran to its end.
pub struct Finished {
    pub status: ExitStatus,
    pub output: Vec<u8>,
}

/// An installed launcher and a private folder for what its commands print.
#[derive(Debug, Clone)]
pub struct Launcher {
    program: PathBuf,
    scratch: PathBuf,
}

impl Launcher {
    pub fn new(program: PathBuf, scratch: PathBuf) -> Self {
        Self { program, scratch }
    }

    pub fn scratch(&self) -> &Path {
        &self.scratch
    }

    pub fn capture(&self) -> DeviceResult<File> {
        tempfile::tempfile_in(&self.scratch)
            .map_err(|_| failure("Cannot create private simulator output."))
    }

    /// Runs one command and returns what it printed; a failed one is an error. `ended` stops it
    /// when the phone is no longer the caller's to use.
    pub async fn run(
        &self,
        args: &[&str],
        seconds: u64,
        ended: Option<&CancellationToken>,
    ) -> DeviceResult<Vec<u8>> {
        let finished = self.finish(args, seconds, ended, None).await?;
        if !finished.status.success() {
            return Err(refused(args, finished.status));
        }
        Ok(finished.output)
    }

    /// Like [`Self::run`], but a command that failed is an answer too, and `errors` gets what it
    /// wrote to standard error.
    pub async fn finish(
        &self,
        args: &[&str],
        seconds: u64,
        ended: Option<&CancellationToken>,
        errors: Option<&File>,
    ) -> DeviceResult<Finished> {
        let (status, mut output) = self
            .execute(args, seconds, ended, errors, Stdio::null())
            .await?;
        let mut bytes = Vec::new();
        output
            .rewind()
            .and_then(|()| output.take(MAX_OUTPUT + 1).read_to_end(&mut bytes))
            .map_err(|_| unreadable())?;
        if bytes.len() as u64 > MAX_OUTPUT {
            return Err(failure("Simulator output exceeded the limit."));
        }
        Ok(Finished {
            status,
            output: bytes,
        })
    }

    /// Runs one command with `input` as its standard input and returns how it ended and the file
    /// with what it printed.
    pub(crate) async fn execute(
        &self,
        args: &[&str],
        seconds: u64,
        ended: Option<&CancellationToken>,
        errors: Option<&File>,
        input: Stdio,
    ) -> DeviceResult<(ExitStatus, File)> {
        let output = self.capture()?;
        let mut command = Command::new(&self.program);
        // Never pass hub credentials, device overrides or an agent's environment through.
        command.env_clear();
        for key in [
            "HOME",
            "PATH",
            "USER",
            "LANG",
            "XDG_RUNTIME_DIR",
            "XDG_DATA_HOME",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "TMPDIR",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command
            .args(args)
            .stdin(input)
            .stderr(match errors {
                Some(file) => Stdio::from(
                    file.try_clone()
                        .map_err(|_| failure("Cannot capture simulator error."))?,
                ),
                None => Stdio::null(),
            })
            .stdout(
                output
                    .try_clone()
                    .map_err(|_| failure("Cannot capture simulator output."))?,
            )
            .kill_on_drop(true);
        let cancellation = current_cancellation().unwrap_or_default();
        let ended = async {
            match ended {
                Some(token) => token.cancelled().await,
                None => std::future::pending().await,
            }
        };
        let status = tokio::select! {
            biased;
            () = ended => return Err(DeviceError::Cancelled),
            () = cancellation.cancelled() => return Err(DeviceError::Cancelled),
            result = tokio::time::timeout(Duration::from_secs(seconds), command.status()) =>
                result.map_err(|_| DeviceError::TimedOut(format!("x86sim {}", operation(args))))?
                .map_err(|_| failure("Could not run the configured x86sim executable."))?,
        };
        Ok((status, output))
    }

    /// The phones the launcher lists.
    pub async fn inventory(&self) -> DeviceResult<Vec<Listed>> {
        let bytes = self.run(&["device", "list", "--json"], 20, None).await?;
        let inventory: Inventory =
            serde_json::from_slice(&bytes).map_err(|_| failure("Invalid simulator inventory."))?;
        if inventory.schema != 1 {
            return Err(failure("Unsupported simulator inventory version."));
        }
        Ok(inventory.phones)
    }
}

pub(crate) fn unreadable() -> DeviceError {
    failure("Could not read simulator output.")
}

/// The error for a command that ended without success.
pub fn refused(args: &[&str], status: ExitStatus) -> DeviceError {
    DeviceError::OperationFailed(format!("x86sim {} failed ({status}).", operation(args)))
}

fn operation<'a>(args: &[&'a str]) -> &'a str {
    if args[0] == "--phone" {
        args[2]
    } else {
        args[1]
    }
}

#[derive(Deserialize)]
struct Inventory {
    schema: u32,
    phones: Vec<Listed>,
}

/// One phone of the inventory.
#[derive(Debug, Clone, Deserialize)]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub kind: String,
    pub model: String,
    pub os: String,
    pub state: String,
    pub hung: bool,
    #[serde(default)]
    pub paused: bool,
    pub responsive: Option<bool>,
    pub input: Option<String>,
}

impl Listed {
    /// Running, and not stuck as far as the launcher can tell.
    pub fn is_alive(&self) -> bool {
        self.state == "running" && !self.hung && !self.paused && self.responsive != Some(false)
    }

    /// Alive, and taking input.
    pub fn is_ready(&self) -> bool {
        self.is_alive() && self.input.as_deref().is_none_or(|input| input == "ready")
    }
}

pub fn path_text(path: &Path) -> DeviceResult<&str> {
    path.to_str()
        .ok_or_else(|| failure("Simulator paths must be UTF-8."))
}
