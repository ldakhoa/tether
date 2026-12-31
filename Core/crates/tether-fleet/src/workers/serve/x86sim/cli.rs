//! Only the operator selects the executable. Every guest command names the directory
//! returned by create, even when just one device happens to be running.
use std::io::{Read, Seek};
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tether_core::device::current_cancellation;
use tether_core::model::{DeviceError, DeviceResult};
use tokio::process::Command;

use super::{Simulator, failure};

const MAX_OUTPUT: u64 = 8 * 1024 * 1024;

impl Simulator {
    pub(super) async fn run(&self, args: &[&str], seconds: u64) -> DeviceResult<Vec<u8>> {
        let capture = || {
            tempfile::tempfile_in(&self.state)
                .map_err(|_| failure("Cannot create private simulator output."))
        };
        let mut output = capture()?;
        let diagnostic = args
            .starts_with(&["device", "create"])
            .then(capture)
            .transpose()?;
        let mut command = Command::new(&self.config.program);
        #[cfg(test)]
        if let Some(script) = &self.config.fixture {
            command.arg("python3").arg(script);
        }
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
            .stdin(Stdio::null())
            .stderr(match &diagnostic {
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
        let operation = if args[0] == "--phone" {
            args[2]
        } else {
            args[1]
        };
        let status = tokio::select! {
            biased;
            () = self.ended.cancelled(), if args[0] == "--phone" => return Err(DeviceError::Cancelled),
            () = cancellation.cancelled() => return Err(DeviceError::Cancelled),
            result = tokio::time::timeout(Duration::from_secs(seconds), command.status()) =>
                result.map_err(|_| DeviceError::TimedOut(format!("x86sim {operation}")))?
                .map_err(|_| failure("Could not run the configured x86sim executable."))?,
        };
        if !status.success() {
            if let Some(file) = diagnostic
                && status.code() == Some(1)
                && output.metadata().is_ok_and(|m| m.len() == 0)
                && self.rejected_configuration(file)
            {
                self.create_rejected.store(true, Ordering::Release);
            }
            return Err(DeviceError::OperationFailed(format!(
                "x86sim {operation} failed ({status})."
            )));
        }
        let mut bytes = Vec::new();
        output
            .rewind()
            .and_then(|()| output.take(MAX_OUTPUT + 1).read_to_end(&mut bytes))
            .map_err(|_| failure("Could not read simulator output."))?;
        if bytes.len() as u64 > MAX_OUTPUT {
            return Err(failure("Simulator output exceeded the limit."));
        }
        Ok(bytes)
    }

    /// A half-created folder has no sim.env yet and can be absent from the inventory.
    /// Only recognize the launcher's model and runtime checks before it creates a folder.
    /// Never expose the diagnostic: other errors can contain paths on this machine.
    fn rejected_configuration(&self, file: std::fs::File) -> bool {
        let Ok(len @ 1..=16384) = file.metadata().map(|m| m.len()) else {
            return false;
        };
        let mut bytes = vec![0; len as usize];
        if file.read_exact_at(&mut bytes, 0).is_err() {
            return false;
        }
        let Some(reason) = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|s| s.strip_prefix("device create: "))
            .and_then(|s| s.strip_suffix('\n'))
            .filter(|s| !s.contains(['\n', '\r']))
        else {
            return false;
        };
        let model = &self.config.model;
        reason.starts_with("--model one of: ")
            || (reason.starts_with(&format!(
                "{model} needs a iOS runtime that supports it in runtimes/"
            )) && reason.ends_with("(x86sim runtime list ios, then fetch BUILD)"))
            || self.config.os.as_deref().is_some_and(|os| {
                reason.starts_with("--ios one of: ")
                    || (reason.starts_with(&format!("iOS {os} ("))
                        && reason.contains(&format!(") does not support {model} ("))
                        && reason.contains("; --ios one of: "))
            })
    }

    pub(super) async fn phone(&self, args: &[&str], seconds: u64) -> DeviceResult<Vec<u8>> {
        let path = self.owned_path()?;
        let mut command = vec!["--phone", path_text(path)?];
        command.extend_from_slice(args);
        self.run(&command, seconds).await
    }
}

pub(super) fn path_text(path: &Path) -> DeviceResult<&str> {
    path.to_str()
        .ok_or_else(|| failure("Simulator paths must be UTF-8."))
}
