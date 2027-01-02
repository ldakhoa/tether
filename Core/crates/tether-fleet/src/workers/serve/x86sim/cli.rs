//! Creating and naming this worker's own phone through the launcher.
use std::os::unix::fs::FileExt;
use std::sync::atomic::Ordering;

use tether_core::model::DeviceResult;
use tether_x86sim::launcher::{path_text, refused};

use super::Simulator;

impl Simulator {
    pub(super) async fn run(&self, args: &[&str], seconds: u64) -> DeviceResult<Vec<u8>> {
        self.launcher.run(args, seconds, None).await
    }

    /// Runs `device create` and remembers a refusal that came before any folder was made.
    pub(super) async fn run_create(&self, args: &[&str], seconds: u64) -> DeviceResult<Vec<u8>> {
        let diagnostic = self.launcher.capture()?;
        let finished = self
            .launcher
            .finish(args, seconds, None, Some(&diagnostic))
            .await?;
        if !finished.status.success() {
            if finished.status.code() == Some(1)
                && finished.output.is_empty()
                && self.rejected_configuration(diagnostic)
            {
                self.create_rejected.store(true, Ordering::Release);
            }
            return Err(refused(args, finished.status));
        }
        Ok(finished.output)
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

    pub(super) async fn on_phone(&self, args: &[&str], seconds: u64) -> DeviceResult<Vec<u8>> {
        let path = self.owned_path()?;
        let mut command = vec!["--phone", path_text(path)?];
        command.extend_from_slice(args);
        self.launcher
            .run(&command, seconds, Some(&self.ended))
            .await
    }
}
