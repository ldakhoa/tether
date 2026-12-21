//! Absolute sample times shared by finger paths and foldable hinge targets.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use super::args::Args;
use super::call::ParsedCall;
use super::exec::Executor;
use super::session::unless_cancelled;
use super::settings::posture_lines;
use super::{ToolFailure, ToolOutput};
use crate::device::{DeviceSession, pause_until};
use crate::model::{Capabilities, DeviceError, FoldRequest, HINGE_MAX_DEGREES};
use crate::ui::format;

pub(super) const MAX_MS: i64 = 60_000;
// A fold can wait for the guest to light another display. Bound the number of calls too.
const MAX_KEYFRAMES: usize = 32;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Frame<T> {
    pub at: Duration,
    pub value: T,
}

pub(super) fn time_schema() -> Value {
    json!({"type": "integer", "minimum": 0, "maximum": MAX_MS,
           "description": "Milliseconds from the start. Begin at zero and increase strictly."})
}

/// Validate the whole schedule before any input reaches the device.
pub(super) fn parse<T>(
    args: &Args,
    key: &str,
    limit: usize,
    mut read: impl FnMut(&Args) -> Result<T, ToolFailure>,
) -> Result<Vec<Frame<T>>, ToolFailure> {
    let items = args
        .object_array(key)?
        .ok_or_else(|| args.required_error(key))?;
    if !(2..=limit).contains(&items.len()) {
        return Err(args.invalid(key, &format!("an array of 2 to {limit} entries")));
    }
    let mut previous = None;
    let mut frames = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let label = format!("{}: {key}[{index}]", args.tool);
        let entry = Args::new(&label, item.as_object().expect("checked by object_array"));
        let ms = entry
            .int("at_ms", 0, MAX_MS)?
            .ok_or_else(|| entry.required_error("at_ms"))?;
        match previous {
            None if ms != 0 => return Err(entry.invalid("at_ms", "0 for the first entry")),
            Some(last) if ms <= last => {
                return Err(entry.invalid("at_ms", &format!("greater than {last}")));
            }
            _ => {}
        }
        previous = Some(ms);
        frames.push(Frame {
            at: Duration::from_millis(ms as u64),
            value: read(&entry)?,
        });
    }
    Ok(frames)
}

pub(super) fn keyframes_schema() -> Value {
    json!({
        "type": "array", "minItems": 2, "maxItems": MAX_KEYFRAMES,
        "description": "Hinge targets in order. Each at_ms is when to request the angle. Display switches can delay later targets.",
        "items": {
            "type": "object", "required": ["at_ms", "angle"],
            "properties": {
                "at_ms": time_schema(),
                "angle": {"type": "number", "minimum": 0, "maximum": HINGE_MAX_DEGREES, "description": "Degrees from closed (0) to flat (180)."}
            }
        }
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct FoldTimeline(Vec<Frame<f64>>);

impl FoldTimeline {
    pub(super) fn parse(args: &Args) -> Result<Self, ToolFailure> {
        parse(args, "keyframes", MAX_KEYFRAMES, |entry| {
            let angle = entry.required_number("angle")?;
            if !(0.0..=HINGE_MAX_DEGREES).contains(&angle) {
                return Err(entry.invalid("angle", "from 0 to 180 degrees"));
            }
            Ok(angle)
        })
        .map(Self)
    }

    pub(super) fn summary(&self) -> String {
        format!("Fold through {} hinge angles", self.0.len())
    }

    pub(super) async fn run(
        &self,
        session: &dyn DeviceSession,
        executor: &Executor<'_>,
        parsed: &ParsedCall,
    ) -> Result<ToolOutput, ToolFailure> {
        if !session.capabilities().contains(Capabilities::FOLDABLE) {
            return Err(ToolFailure::Failed(format!(
                "{} cannot fold.",
                session.device().name
            )));
        }
        let state = unless_cancelled(session.posture_state()).await??;
        if !state.angle_settable {
            return Err(ToolFailure::Failed(format!(
                "{} cannot set a hinge angle. {}",
                session.device().name,
                state
                    .unsupported_reason
                    .as_deref()
                    .unwrap_or("This timeline needs adjustable hinge angles.")
            )));
        }

        // The backend owns the hinge animation and any display switch. Never overlap two
        // requests, and never add the previous one's latency to the next scheduled offset.
        let device = session.device();
        executor.before_input(&device.id).await?;
        let start = Instant::now();
        for (index, frame) in self.0.iter().enumerate() {
            pause_until(start + frame.at).await?;
            // A hinge angle starts a separate operation. If control changed during the
            // wait, leave the hinge where the last completed request put it.
            if index > 0
                && let Some(output) = executor.before_more_input(&device.id, parsed).await?
            {
                return Ok(output);
            }
            let request = FoldRequest::HingeAngle(frame.value);
            match unless_cancelled(session.fold(request)).await? {
                Ok(()) => executor.report.sent_so_far(format!(
                    "Sent {} of {} hinge angles.",
                    index + 1,
                    self.0.len()
                )),
                Err(DeviceError::Cancelled) => return Err(ToolFailure::Cancelled),
                Err(error) => {
                    return Err(ToolFailure::Failed(format!(
                        "Fold stopped at keyframe {} of {} ({}° at {} ms). {error}",
                        index + 1,
                        self.0.len(),
                        format::number(frame.value),
                        frame.at.as_millis()
                    )));
                }
            }
        }
        let mut text = format!(
            "Set {} hinge angles in {} ms. The last target was {}°.",
            self.0.len(),
            start.elapsed().as_millis(),
            format::number(self.0.last().unwrap().value)
        );
        match unless_cancelled(session.posture_state()).await? {
            Ok(after) => {
                text.push('\n');
                text.push_str(&posture_lines(&after).join("\n"));
            }
            Err(DeviceError::Cancelled) => return Err(ToolFailure::Cancelled),
            Err(error) => text.push_str(&format!(" Could not read the final posture. {error}")),
        }
        Ok(ToolOutput::text(text))
    }
}
