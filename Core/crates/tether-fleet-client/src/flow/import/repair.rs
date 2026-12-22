//! A trusted, explicitly selected local helper reviews gaps. It never receives
//! source text, paths, selectors, values, tokens or a device connection.
use super::super::{fleet::Signals, runner::supervise_at_interval};
use crate::spec::Parsed;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{Read, Seek, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub(super) struct Agent<'a> {
    program: &'a Path,
    deadline: Duration,
    stop: CancellationToken,
    _signals: Signals,
}

// No free-form text from the agent can land in reports or a runnable file.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Review {
    decisions: Vec<Decision>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    item: usize,
    action: Action,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Action {
    Manual,
    Capture,
    FieldValue,
    Stage,
}

impl<'a> Agent<'a> {
    pub fn parse(parsed: &'a Parsed) -> Result<Option<Self>, String> {
        let Some(program) = parsed.value("repair-agent") else {
            if parsed.has("yes") || parsed.value("agent-timeout").is_some() {
                return Err(
                    "Choose a repair agent before confirming it or setting its timeout.".into(),
                );
            }
            return Ok(None);
        };
        let program = Path::new(program);
        if parsed.values("repair-agent").len() != 1
            || !program.is_absolute()
            || !program.is_file()
            || !parsed.has("yes")
            || parsed.has("overwrite")
            || parsed.has("preview")
        {
            return Err("Use --repair-agent with one trusted absolute executable and --yes. Preview separately. Omit --overwrite.".into());
        }
        let seconds = parsed
            .value("agent-timeout")
            .map_or_else(|| crate::defaults::AGENT_SECONDS.to_string(), str::to_owned)
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=600).contains(n) && parsed.values("agent-timeout").len() <= 1)
            .ok_or("Use --agent-timeout once with 1 to 600 seconds.")?;
        let stop = CancellationToken::new();
        let signals = Signals::for_command(stop.clone())
            .map_err(|_| "Cannot monitor repair cancellation.")?;
        Ok(Some(Self {
            program,
            deadline: Duration::from_secs(seconds),
            stop,
            _signals: signals,
        }))
    }

    pub fn review(&self, report: &Value) -> Result<Value, String> {
        let gaps: Vec<_> = report["items"]
            .as_array()
            .ok_or("Missing import items.")?
            .iter()
            .enumerate()
            .filter(|(_, item)| item["kind"] == "gap")
            .map(|(index, item)| {
                json!({
                    "item": index + 1,
                    "line": item["origin"]["line"],
                    "reason": item["reason"]
                })
            })
            .collect();
        let mut request = json!({
            "version": 1,
            "format": report["source"]["format"],
            "assertions": report["assertions"],
            "gaps": gaps
        });
        let draft = super::stage::draft(report);
        if draft.is_some() {
            request["canStage"] = json!(true);
        }
        let folder = tempfile::tempdir().map_err(|_| "Cannot prepare a private repair folder.")?;
        let mut input = tempfile::tempfile().map_err(|_| "Cannot prepare the repair request.")?;
        writeln!(input, "{request}")
            .and_then(|_| input.rewind())
            .map_err(|_| "Cannot write the repair request.")?;
        let (read, write) = std::io::pipe().map_err(|_| "Cannot read the repair response.")?;
        const LIMIT: u64 = 512 * 1024;
        rustix::fs::fcntl_setfl(&read, rustix::fs::OFlags::NONBLOCK)
            .map_err(|_| "Cannot bound repair output.")?;
        let mut reader = read.take(LIMIT + 1);
        let mut data = Vec::new();
        let mut drain = || {
            match reader.read_to_end(&mut data) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => return Err("Cannot read repair response."),
            }
            if data.len() as u64 > LIMIT {
                return Err("Oversized repair response.");
            }
            Ok(())
        };
        let mut command = Command::new(self.program);
        command
            .env_clear()
            .current_dir(folder.path())
            .env("HOME", folder.path())
            .env("TMPDIR", folder.path())
            .env("PATH", "/usr/bin:/bin")
            .stdin(input)
            .stdout(write)
            .stderr(Stdio::null());
        // Pump on each poll. A helper writing more than one pipe buffer
        // should not spend a second of its deadline waiting for each drain.
        let mut launched = false;
        let code = supervise_at_interval(
            command,
            &self.stop,
            self.deadline,
            &mut launched,
            Duration::ZERO,
            |_| drain(),
        )
        .map_err(|error| format!("Repair agent: {error}"))?;
        if code != 0 {
            return Err("Repair agent failed. No suggestion saved for this source.".into());
        }
        drain()?;
        if self.stop.is_cancelled() {
            return Err("Repair cancelled.".into());
        }
        let review: Review = serde_json::from_slice(&data)
            .map_err(|_| "Invalid repair response. Use the documented decision format.")?;
        if review.decisions.len() != gaps.len()
            || review.decisions.iter().zip(&gaps).any(|(d, gap)| {
                gap["item"] != d.item
                    || (d.action == Action::FieldValue && gap["reason"] != "unsupported-assertion")
            })
        {
            return Err(
                "The repair agent must account for every gap in order, without dropping checks."
                    .into(),
            );
        }
        let mut answer = json!(review);
        if review.decisions.iter().any(|d| d.action == Action::Stage) {
            if review.decisions.iter().any(|d| d.action != Action::Stage) {
                return Err("Stage one whole test or review all gaps without staging.".into());
            }
            answer["draft"] = draft.ok_or("This source needs manual review. No draft saved.")?;
        }
        Ok(answer)
    }
}
