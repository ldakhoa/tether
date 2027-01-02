//! A comparison is local to one host lifetime. Never resolve a retry by display name.
use super::{Case, Flow};
use crate::{devices::Row, skill::digest, spec::Parsed};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::Path;

#[derive(Serialize, Deserialize)]
pub(super) struct Target {
    pub device_id: String,
    pub platform: String,
    pub source_sha256: String,
    /// Digest of the host lifetime and the selected row, never a machine identifier.
    binding: String,
    eligible: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    receipt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous: Option<String>,
}

pub(super) fn validate(p: &Parsed, mode: Option<&str>) -> Result<(), String> {
    if p.has("exact-devices") && !p.has("each-device") {
        return Err("use --exact-devices with --each-device".into());
    }
    let retry = p.value("rerun-failed").is_some();
    if retry != p.has("after-reset")
        || (retry
            && (mode != Some("run")
                || p.values("rerun-failed").len() != 1
                || p.positionals.len() != 2
                || p.values("device").len() != 1
                || p.value("hub").is_some()
                || p.value("record-hub").is_some()
                || p.has("each-device")))
    {
        return Err("use --rerun-failed failure.json --after-reset with one local flow and one exact --device ID".into());
    }
    if (retry || p.has("each-device")) && p.value("retries").is_some_and(|n| n != "0") {
        return Err(
            "comparisons never retry automatically. Reset the failed fixture before --rerun-failed"
                .into(),
        );
    }
    Ok(())
}

pub(super) fn prepare(
    p: &Parsed,
    flows: &[Flow],
    cases: &mut [Case],
    private: bool,
) -> Result<(), String> {
    let path = p.value("rerun-failed");
    if !p.has("each-device") && path.is_none() {
        return Ok(());
    }
    for (i, (flow, case)) in flows.iter().zip(cases).enumerate() {
        // Don't retain variables, secrets or implicit launch settings for replay.
        let eligible = !private
            && !flow.skip
            && flow.launch_defaults.is_none()
            && p.values("var").is_empty()
            && p.value("typing").is_none()
            && flow.clear_targets().next().is_none();
        case.compared = true;
        let slot = i % p.values("device").len();
        if private && path.is_none() {
            // Never store a private selection, even for a skipped flow or a setup error.
            case.device = Some(format!("Device {}", slot + 1));
            continue;
        }
        case.device = Some(p.values("device")[slot].clone());
        case.comparison = Some(if let Some(path) = path {
            let file = Path::new(path);
            let invalid = "Choose the original comparison's product failure, unchanged flow and exact device ID.";
            if !eligible
                || file.file_name().is_none_or(|name| name != "failure.json")
                || !file
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.len() <= 8 * 1024 * 1024)
            {
                return Err(invalid.into());
            }
            let report: Value = serde_json::from_slice(&fs::read(file).map_err(|_| invalid)?)
                .map_err(|_| invalid)?;
            let mut target: Target =
                serde_json::from_value(report["comparison"].clone()).map_err(|_| invalid)?;
            if report["status"] != "failed"
                || report["problem"]["kind"] != "product"
                || !target.eligible
                || target.binding.is_empty()
                || target.receipt.is_none()
                || target.previous.is_some()
                || target.source_sha256 != flow.source_sha256
                || target.device_id != p.values("device")[0]
                || report["file"] != flow.file
            {
                return Err(invalid.into());
            }
            target.previous = Some(path.into());
            case.original = Some(file.into());
            target
        } else {
            Target {
                device_id: String::new(),
                platform: String::new(),
                source_sha256: flow.source_sha256.clone(),
                binding: String::new(),
                eligible,
                receipt: None,
                previous: None,
            }
        });
    }
    Ok(())
}

pub(super) fn bind(
    case: &mut Case,
    row: &Row,
    session: &mut dyn crate::session::LocalSession,
) -> Result<(), String> {
    let Some(target) = case.comparison.as_mut() else {
        return Ok(());
    };
    let (host, registration) = session
        .instance()
        .zip(session.registration())
        .ok_or("Cannot verify this host and recipient. No steps ran.")?;
    let binding = digest(
        format!(
            "{host}:{registration}:{row:?}:{}:{}",
            case.source_sha256, case.file
        )
        .as_bytes(),
    );
    if case.original.is_some() {
        if target.binding != binding
            || row.id != target.device_id
            || row.platform != target.platform
        {
            return Err("Host or device changed since the comparison. No steps ran.".into());
        }
        // Consume before step one. A crash or a lost reply cannot turn into a second attempt.
        let claim = target
            .receipt
            .take()
            .ok_or("Missing the host's failure receipt.")?;
        session
            .receipt(&binding, Some(&claim))
            .ok_or("Cannot claim this failure for rerun. Check whether it already ran.")?;
        target.eligible = false;
    }
    target.device_id.clone_from(&row.id);
    target.platform.clone_from(&row.platform);
    target.binding = binding;
    Ok(())
}

impl Target {
    pub(super) fn issue(&mut self, issue: impl FnOnce(&str) -> Option<String>) {
        if self.eligible && self.previous.is_none() {
            self.receipt = issue(&self.binding);
            self.eligible = self.receipt.is_some();
        }
    }
}

#[derive(Serialize)]
pub(super) struct Difference<'a> {
    pub file: &'a str,
    pub step: usize,
    pub name: &'a str,
    devices: Vec<(&'a str, &'a str)>,
}

pub(super) fn differences<'a>(cases: &'a [Case], p: &Parsed) -> Vec<Difference<'a>> {
    if !p.has("each-device") {
        return vec![];
    }
    cases
        .chunks(p.values("device").len().max(1))
        .filter_map(|group| {
            let first = &group[0];
            let (index, step) = first.steps.iter().enumerate().find(|(i, step)| {
                group
                    .iter()
                    .any(|c| c.steps.get(*i).is_some_and(|s| s.status != step.status))
            })?;
            Some(Difference {
                file: &first.file,
                step: index + 1,
                name: &step.name,
                devices: group
                    .iter()
                    .filter_map(|c| Some((c.device.as_deref()?, c.steps.get(index)?.status)))
                    .collect(),
            })
        })
        .collect()
}
