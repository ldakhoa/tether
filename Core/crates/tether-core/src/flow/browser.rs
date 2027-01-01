use super::format::{Action, Step, Target};
use super::{Driver, Evidence, Problem, Runner};
use crate::device::with_cancellation;
use crate::device_holds::DeviceHolds;
use crate::host::AgentClient;
use crate::tools::{Tool, ToolFailure, ToolHost, ToolOutput, ToolSession, reach};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Check,
    Match,
    Verify,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    mode: Mode,
    step: Value,
    input: Option<String>,
    registration: Option<String>,
}

struct Replay {
    mode: Mode,
    step: Step,
    input: Option<String>,
    registration: Option<String>,
}

fn invalid() -> ToolFailure {
    ToolFailure::Invalid("This step cannot be replayed in the browser.".into())
}

fn parse(arguments: &str) -> Result<Replay, ToolFailure> {
    if arguments.len() > 64 * 1024 {
        return Err(invalid());
    }
    let Request {
        mode,
        step,
        input,
        registration,
    } = serde_json::from_str(arguments).map_err(|_| invalid())?;
    if step.to_string().contains("${") {
        return Err(invalid());
    }
    let parsed = Step::parse(step.clone()).map_err(|_| invalid())?;
    let max_wait = Duration::from_secs(10);
    if parsed
        .expect
        .as_ref()
        .is_some_and(|condition| condition.timeout(max_wait) > max_wait)
    {
        return Err(invalid());
    }
    let value = &step[&parsed.name];
    let allowed = match &parsed.action {
        Action::Call { tool, secret, .. } => match tool {
            Tool::GoBack | Tool::Settle => step.is_string(),
            Tool::PressKey => step == "ime_action",
            Tool::PressButton | Tool::Rotate | Tool::SetDeviceSetting => value.is_string(),
            Tool::ClearAppData => parsed.name == "clear_state" && parsed.viewport.is_none(),
            Tool::LaunchApp => value.as_str().is_some_and(|name| {
                !name.is_empty()
                    && name.len() <= 255
                    && name.bytes().enumerate().all(|(index, byte)| {
                        byte.is_ascii_alphanumeric()
                            || byte == b'_'
                            || (index > 0 && matches!(byte, b'.' | b'-'))
                    })
            }),
            Tool::TypeText => {
                secret.is_some()
                    && value.as_object().is_some_and(|fields| {
                        fields.len() == 1 || (fields.len() == 2 && value["clear"] == true)
                    })
            }
            _ => false,
        },
        Action::Touch {
            tool, target, args, ..
        } => {
            matches!(tool, Tool::Tap | Tool::LongPress | Tool::Pinch)
                && match target {
                    Target::Point(_) => parsed.viewport.is_some(),
                    Target::Element(selector) => selector.timeout(max_wait) <= max_wait,
                }
                && args
                    .get("duration_ms")
                    .is_none_or(|ms| matches!(ms.as_u64(), Some(1..=30_000)))
        }
        Action::Swipe(swipe) => parsed.viewport.is_some() && swipe.duration_ms <= 30_000,
        Action::Assert(condition) => condition.timeout(max_wait) <= max_wait,
        Action::SetChecked(state) => state.selector.timeout(max_wait) <= max_wait,
        // The page replays one step at a time, so nothing would bring the device back online.
        Action::Network { .. } => false,
        Action::Scroll { until, .. } => {
            let target = &value["until"];
            parsed.viewport.is_none()
                && parsed.expect.is_none()
                && value.as_object().is_some_and(|fields| fields.len() == 2)
                && matches!(value["direction"].as_str(), Some("up" | "down"))
                && target.as_object().is_some_and(|fields| fields.len() == 2)
                && target["id"].is_string()
                && target["within"].is_number()
                && until
                    .as_ref()
                    .is_some_and(|selector| selector.timeout(Duration::MAX) <= max_wait)
        }
    };
    if !allowed
        || (parsed.secret().is_some() && mode != Mode::Check) != input.is_some()
        || input
            .as_ref()
            .is_some_and(|text| text.is_empty() || text.contains('\0'))
    {
        return Err(invalid());
    }
    Ok(Replay {
        mode,
        step: parsed,
        input,
        registration,
    })
}

struct Lease {
    host: Arc<ToolHost>,
    device: String,
    registration: Option<String>,
    cancel: CancellationToken,
    permitted: Box<dyn Fn() -> bool + Send + Sync>,
}

impl Lease {
    fn active(&self) -> bool {
        !self.cancel.is_cancelled() && (self.permitted)()
    }
}

#[async_trait]
impl DeviceHolds for Lease {
    async fn agent_call(&self, device_id: &str) -> Result<(), String> {
        if device_id == self.device
            && self.active()
            && (self.registration.is_none()
                || self.host.registry.device_registration(device_id).await == self.registration)
            && self
                .host
                .registry
                .exact_virtual_device(device_id)
                .await
                .is_some_and(|device| device.is_booted())
            && self.active()
        {
            Ok(())
        } else {
            Err("Replay requires control of a running simulator or emulator.".into())
        }
    }

    async fn release(&self, _: &str) -> bool {
        false
    }

    async fn begin_start(&self, _: &str) -> Result<Option<String>, String> {
        Err("Replay cannot start a device.".into())
    }
}

struct Browser {
    session: ToolSession,
    lease: Arc<Lease>,
    input: Option<String>,
}

impl Driver for Browser {
    fn cancelled(&self) -> bool {
        !self.lease.active()
    }

    fn secret(&self, _: &str) -> Option<&str> {
        self.input.as_deref()
    }

    fn send(&mut self, tool: Tool, mut args: Value) -> Result<String, Problem> {
        if !matches!(
            tool,
            Tool::DescribeUi
                | Tool::Tap
                | Tool::LongPress
                | Tool::Swipe
                | Tool::Scroll
                | Tool::Pinch
                | Tool::LaunchApp
                | Tool::ClearAppData
                | Tool::GoBack
                | Tool::Settle
                | Tool::TypeText
                | Tool::PressKey
                | Tool::PressButton
                | Tool::Rotate
                | Tool::SetDeviceSetting
        ) || args.get("device").is_some()
        {
            return Err(Problem::environment("Unsupported replay action."));
        }
        args["device"] = json!(self.lease.device);
        let token = self.lease.cancel.clone();
        // spawn_blocking doesn't inherit the page's task-local recipient.
        let call = self.session.call(tool.name(), args.as_object().unwrap());
        let result = tokio::runtime::Handle::current().block_on(with_cancellation(token, async {
            match &self.lease.registration {
                Some(registration) => {
                    crate::device::with_registration(&self.lease.device, registration, call).await
                }
                None => call.await,
            }
        }));
        if tool == Tool::ClearAppData {
            return match result {
                Ok(output) if !output.is_error => Ok(output.joined_text()),
                Err(ToolFailure::Denied(_)) => Err(Problem::environment(
                    "Clearing app data was not authorized.",
                )),
                _ => Err(Problem::environment(
                    "Could not clear app data. Check the installed test app and approval on the Mac.",
                )),
            };
        }
        let message = match result {
            Ok(output) if !output.is_error => return Ok(output.joined_text()),
            Ok(output) => output.joined_text(),
            Err(error) => error.to_string(),
        };
        if let Some(reason) = super::paste_warning(tool.name(), &message) {
            return Err(Problem::environment(reason));
        }
        if matches!(tool, Tool::Tap | Tool::LongPress | Tool::Pinch)
            && let Some(reason) = reach::target_refusal(&message, args["ref"].as_str())
        {
            return Err(Problem::before_touch(reason));
        }
        Err(Problem::environment(
            "The device could not perform this step.",
        ))
    }
}

pub async fn replay(
    host: Arc<ToolHost>,
    client: AgentClient,
    device: String,
    arguments: String,
    cancel: CancellationToken,
    permitted: impl Fn() -> bool + Send + Sync + 'static,
) -> Result<ToolOutput, ToolFailure> {
    let Replay {
        mode,
        step,
        input,
        mut registration,
    } = parse(&arguments)?;
    if let Some((id, pinned)) = crate::device::recipient() {
        if id != device || registration.as_ref().is_some_and(|value| value != &pinned) {
            return Err(invalid());
        }
        registration = Some(pinned);
    }
    let timeout_seconds = if mode != Mode::Check && step.name == "clear_state" {
        175
    } else {
        55
    };
    drop(arguments);
    let lease = Arc::new(Lease {
        host: host.clone(),
        device: device.clone(),
        registration,
        cancel: cancel.clone(),
        permitted: Box::new(permitted),
    });
    let guard = cancel.clone().drop_guard();
    let work = async move {
        lease
            .agent_call(&device)
            .await
            .map_err(ToolFailure::Denied)?;
        if mode == Mode::Check {
            return Ok(ToolOutput::text(json!({"status":"ready"}).to_string()));
        }
        // What the step reads is the browser's person's, never an agent's.
        let session = ToolSession::new(host, client).pin_device_for_person(device, lease.clone());
        tokio::task::spawn_blocking(move || {
            let mut browser = Browser {session, lease, input};
            let mut evidence = Evidence::default();
            let start = Instant::now();
            let result = Runner { driver: &mut browser, within: Duration::from_secs(10), private: true }
                .perform(&step, step.viewport, &mut evidence);
            if browser.cancelled() { return Err(ToolFailure::Cancelled); }
            let mut report = json!({"status":"passed", "elapsed_ms":start.elapsed().as_millis(), "evidence": evidence});
            if let Err(problem) = result {
                report["status"] = json!("failed");
                report["kind"] = json!(problem.kind);
                if step.name == "type" {
                    match problem.message.as_str() {
                        super::AUTO_REPLACEMENT_REFUSED => report["reason"] = json!("typing-replacement-refused"),
                        super::PASTE_UNCHANGED => report["reason"] = json!("paste-unchanged"),
                        super::TYPING_UNCHANGED => report["reason"] = json!("typing-unchanged"),
                        super::TYPING_UNFOCUSED => report["reason"] = json!("typing-unfocused"),
                        super::DIRECT_FOCUS => report["reason"] = json!("typing-focus"),
                        super::DIRECT_UNSUPPORTED => report["reason"] = json!("typing-unsupported"),
                        super::DIRECT_UNAVAILABLE => report["reason"] = json!("typing-unavailable"),
                        super::DIRECT_HELPER_UNAVAILABLE => report["reason"] = json!("typing-helper-unavailable"),
                        super::DIRECT_SANDBOX => report["reason"] = json!("typing-sandbox"),
                        super::DIRECT_UNKNOWN => report["reason"] = json!("typing-unknown"),
                        _ => {}
                    }
                }
                report["message"] = json!(problem.message);
                if mode == Mode::Verify && !problem.unmet_indices.is_empty() {
                    report["unmet_indices"] = json!(problem.unmet_indices);
                }
            }
            Ok(ToolOutput::text(report.to_string()))
        }).await.map_err(|_| ToolFailure::Failed("Replay stopped unexpectedly.".into()))?
    };
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(ToolFailure::Cancelled),
        result = tokio::time::timeout(Duration::from_secs(timeout_seconds), work) =>
            result.unwrap_or_else(|_| Err(ToolFailure::Failed("Replay timed out.".into()))),
    };
    drop(guard);
    result
}
