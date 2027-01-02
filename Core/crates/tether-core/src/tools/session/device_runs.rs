//! `run_on_devices`: text commands on several devices at the same time, each run a `run_steps`
//! call of its own. It keeps that tool's approvals, holds, page checks and activity entries, and
//! a device that stops or fails never ends the runs on the others.

use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::task::Poll;

use serde_json::{Map, json};

use super::super::call::DeviceRun;
use super::super::{Content, Tool, ToolFailure, ToolOutput};
use super::ToolSession;
use crate::model::DeviceDescriptor;

type Run<'a> = Pin<Box<dyn Future<Output = Result<ToolOutput, ToolFailure>> + Send + 'a>>;

/// Waits for every run and returns their results in the order given. The runs share this task,
/// so they also share its cancellation.
async fn all(mut runs: Vec<Run<'_>>) -> Vec<Result<ToolOutput, ToolFailure>> {
    let mut results: Vec<_> = runs.iter().map(|_| None).collect();
    poll_fn(|cx| {
        for (run, result) in runs.iter_mut().zip(&mut results) {
            if result.is_none()
                && let Poll::Ready(output) = run.as_mut().poll(cx)
            {
                *result = Some(output);
            }
        }
        if results.iter().all(Option::is_some) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    results.into_iter().flatten().collect()
}

impl ToolSession {
    /// The booted devices the runs name, in order. Refused as a whole before anything is sent
    /// when one is missing, shut down or named twice.
    async fn run_targets(&self, runs: &[DeviceRun]) -> Result<Vec<DeviceDescriptor>, ToolFailure> {
        let mut targets: Vec<DeviceDescriptor> = Vec::new();
        for run in runs {
            if run.device.trim().is_empty() {
                return Err(ToolFailure::Invalid(
                    "Name each device explicitly. Nothing was done.".into(),
                ));
            }
            let device = self
                .host
                .registry
                .resolve(Some(&run.device))
                .await
                .map_err(|error| ToolFailure::Failed(format!("{error} Nothing was done.")))?;
            if self.host.registry.exact_device(&device.id).await.as_ref() != Some(&device) {
                return Err(ToolFailure::Failed(
                    "Device changed or has a conflicting ID. Nothing was done.".into(),
                ));
            }
            if !device.is_booted() {
                return Err(ToolFailure::Failed(format!(
                    "{} is not booted. Start it with boot_device, then call again. Nothing was done.",
                    device.name
                )));
            }
            if targets.iter().any(|other| other.id == device.id) {
                return Err(ToolFailure::Invalid(format!(
                    "run_on_devices: {} is named twice. Give each device once. Nothing was done.",
                    device.name
                )));
            }
            targets.push(device);
        }
        Ok(targets)
    }

    /// Boxed with its type written out: every run is a [`ToolSession::call`], which is what
    /// started this one, and a future cannot hold itself.
    pub(super) fn run_on_devices<'a>(&'a self, runs: &'a [DeviceRun]) -> Run<'a> {
        Box::pin(self.run_each(runs))
    }

    async fn run_each(&self, runs: &[DeviceRun]) -> Result<ToolOutput, ToolFailure> {
        let registry = &self.host.registry;
        let mut initial = registry.device_registrations().await?;
        let targets = self.run_targets(runs).await?;
        let mut registrations = Vec::with_capacity(targets.len());
        for device in &targets {
            let Some(token) = initial.remove(&device.id) else {
                return Err(ToolFailure::Failed(
                    "Cannot verify this device. Nothing was done.".into(),
                ));
            };
            if registry.device_registration(&device.id).await.as_ref() != Some(&token) {
                return Err(ToolFailure::Failed(
                    "Device changed. Nothing was done.".into(),
                ));
            }
            registrations.push(token);
        }
        let arguments: Vec<Map<_, _>> = runs
            .iter()
            .zip(&targets)
            .map(|(run, device)| {
                Map::from_iter([
                    ("device".into(), json!(device.id)),
                    ("commands".into(), json!(run.commands)),
                ])
            })
            .collect();
        let calls = arguments
            .iter()
            .zip(targets.iter().zip(&registrations))
            .map(|(arguments, (device, token))| {
                let call = self.call_with_target(Tool::RunSteps.name(), arguments, true);
                Box::pin(crate::device::with_registration(&device.id, token, call)) as Run<'_>
            })
            .collect();
        let results = all(calls).await;

        let mut overview = Vec::new();
        let mut content = Vec::new();
        let mut failed = 0;
        for (device, result) in targets.iter().zip(results) {
            let (summary, body, error) = match result {
                Ok(output) => {
                    let summary = output.summary.clone().unwrap_or_else(|| "Finished".into());
                    (summary, output.joined_text(), output.is_error)
                }
                Err(ToolFailure::Cancelled) => return Err(ToolFailure::Cancelled),
                Err(ToolFailure::Denied(message)) => ("Declined".into(), message, true),
                Err(failure) => ("Failed".into(), failure.to_string(), true),
            };
            failed += usize::from(error);
            overview.push(format!("{} ({}): {summary}", device.name, device.id));
            content.push(Content::Text(format!(
                "== {} ({}), {} {}\n{body}",
                device.name,
                device.id,
                device.platform.as_str(),
                device.os_version
            )));
        }
        content.insert(0, Content::Text(overview.join("\n")));
        let total = targets.len();
        Ok(ToolOutput {
            content,
            summary: Some(if failed == 0 {
                format!("Ran on {total} devices")
            } else {
                format!("Failed on {failed} of {total} devices")
            }),
            is_error: failed > 0,
        })
    }
}
