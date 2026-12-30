use std::collections::HashSet;

use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Value, json};
use tether_core::flow::format::{Action, Target};
use tether_core::flow::selector::Snapshot;
use tether_core::model::HidKey;
use tether_core::tools::{Tool, call::exact_app_id};
use tether_hub_link::agent::Request;
use tokio_util::sync::CancellationToken;

use super::{Bindings, Exchange, FleetPolicy, Source, reviewed_steps, run_connected};

mod effects;
#[cfg(test)]
mod evidence;
pub(crate) mod screen;
#[cfg(test)]
mod tests;
mod verify;
pub(crate) use verify::{Selection, WatchPass};

const FULL: &str =
    "Capture is full. Verify a shorter range or start another capture before acting.";
const TYPE: &str = "While a capture is open, use type_text after tapping a field. Character keys and flows that type are disabled. No steps ran.";
const MAX_STEPS: usize = 500;
const MAX_BYTES: usize = 4 * super::MAX_SOURCE;
type Private = HashSet<String>;

fn sensitive(text: &str, private: &Private) -> bool {
    private
        .iter()
        .any(|secret| !secret.is_empty() && text.contains(secret))
}

fn contains_private(value: &Value, private: &Private) -> bool {
    match value {
        Value::String(text) => sensitive(text, private),
        Value::Array(items) => items.iter().any(|item| contains_private(item, private)),
        Value::Object(fields) => fields.values().any(|item| contains_private(item, private)),
        _ => false,
    }
}

fn allowed_key(name: &str) -> bool {
    name == "ime_action"
        || HidKey::NAMED_KEYS
            .iter()
            .any(|(key, code)| *code != HidKey::SPACE && name.eq_ignore_ascii_case(key))
}

fn response(data: Value) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(data.to_string())])
}

#[derive(Clone)]
pub(crate) struct CapturedStep {
    action: String,
    value: Value,
    build: Option<i64>,
    omitted_args: bool,
    secure_tap: bool,
    input: Option<String>,
    clear: bool,
    password: bool,
    withheld: bool,
    block: Option<usize>,
    failed: bool,
    review: bool,
    candidates: Vec<Value>,
    before: bool,
    more: bool,
}

impl CapturedStep {
    fn new(action: &str, value: Value) -> Self {
        Self {
            action: action.to_owned(),
            value,
            build: None,
            omitted_args: false,
            secure_tap: false,
            input: None,
            clear: false,
            password: false,
            withheld: false,
            block: None,
            failed: false,
            review: false,
            candidates: Vec::new(),
            before: false,
            more: false,
        }
    }

    fn bytes(&self) -> usize {
        self.value.to_string().len() + self.input.as_ref().map_or(0, String::len)
    }

    fn candidate(&self, number: usize, private: &Private) -> Option<&Value> {
        self.candidates
            .get(number.checked_sub(1)?)
            .filter(|value| !contains_private(value, private))
    }

    fn secret(&self, private: &Private) -> Option<&str> {
        self.input
            .as_deref()
            .filter(|value| sensitive(value, private))
    }
}

#[derive(Clone, Default)]
pub(crate) struct Capture {
    pub(crate) session: String,
    pub(crate) reset_build: Option<i64>,
    steps: Vec<CapturedStep>,
    private: Private,
    bytes: usize,
    attempts: usize,
    failures: HashSet<usize>,
    windows: effects::Windows,
}

impl Capture {
    pub(crate) fn new(session: String) -> Self {
        Self {
            session,
            ..Self::default()
        }
    }

    pub(crate) fn list(&self, from: usize, limit: usize) -> CallToolResult {
        let steps: Vec<_> = self
            .steps
            .iter()
            .enumerate()
            .skip(from - 1)
            .take(limit)
            .map(|(index, step)| {
                let candidates: Vec<_> = (1..=step.candidates.len())
                    .filter_map(|number| {
                        let selector = step.candidate(number, &self.private)?;
                        Some(json!({"number":number,"selector":selector,"before":step.before}))
                    })
                    .collect();
                let mut description =
                    json!({"step":index+1,"action":step.action,"candidates":candidates});
                if step.more {
                    description["candidatesLimited"] = json!(true);
                }
                if step.failed && step.block.is_some() {
                    description["failedBlock"] = json!(true);
                } else if step.failed {
                    description["unconfirmed"] = json!(true);
                }
                if step.review {
                    description["review"] = json!(true);
                }
                if step.block.is_some() {
                    description["source"] = json!("run_flow");
                }
                if step.input.is_some() {
                    description["secret"] = json!(step.secret(&self.private).is_some());
                    if step.clear {
                        description["clear"] = json!(true);
                    }
                }
                if step.omitted_args {
                    description["note"] = json!("Launch arguments are not exported.");
                }
                if let Some(build) = step.build {
                    description["buildId"] = json!(build);
                }
                if step.value.get("viewport").is_some() {
                    description["target"] = json!("coordinates");
                } else if matches!(
                    step.action.as_str(),
                    "tap" | "long_press" | "pinch" | "double_tap" | "turn_on" | "turn_off"
                ) {
                    description["target"] = json!("selector");
                    if let Some(at) = step.value[&step.action].get("at") {
                        description["at"] = at.clone();
                    }
                }
                description
            })
            .collect();
        let next = from + steps.len();
        let mut data = json!({"sessionId":self.session,"count":self.steps.len(),"steps":steps});
        if next <= self.steps.len() {
            data["nextFrom"] = json!(next);
        }
        response(data)
    }

    pub(crate) fn records(tool: &str) -> bool {
        matches!(
            tool,
            "launch_app" | "tap" | "swipe" | "type_text" | "press_key" | "press_button"
        )
    }

    pub(crate) fn prepare(
        &self,
        request: &Request,
        before: Option<&Snapshot>,
        bundle: Option<&str>,
    ) -> Result<CapturedStep, &'static str> {
        let args = &request.arguments;
        let step = match request.tool.as_str() {
            "launch_app" => {
                if self.reset_build.is_some() && request.build_id() != self.reset_build {
                    return Err("Launch the build used for this clean capture with buildId. No app was launched.");
                }
                let app = bundle.or_else(|| args.get("bundle_id")?.as_str()).filter(|app| exact_app_id(app))
                    .ok_or("Cannot identify the build's app. Check the build and hub version before capturing.")?;
                let mut step = CapturedStep::new("launch", json!({"launch":app}));
                step.build = request.build_id();
                step
            }
            "tap" | "swipe" => before.and_then(|tree| screen::gesture(request, tree, &self.private))
                .ok_or("Cannot capture this gesture. Refresh the UI tree and check the target. No input sent.")?,
            "type_text" => {
                let text = args.get("text").and_then(Value::as_str).filter(|text| !text.is_empty()).ok_or(TYPE)?;
                let mut step = CapturedStep::new("type", Value::Null);
                step.clear = args.get("clear") == Some(&Value::Bool(true));
                let secure = screen::field(before);
                step.password = secure == Some(true) || (secure.is_none() && self.steps.last().is_some_and(|last| last.secure_tap));
                step.withheld = secure != Some(false) || text.contains(['\t', '\r', '\n']) || text.contains("${");
                step.input = Some(text.into());
                step
            }
            "press_key" if args.get("key").and_then(Value::as_str) == Some("ime_action") => {
                CapturedStep::new("ime_action", json!("ime_action"))
            }
            "press_key" => {
                let key = args.get("key").and_then(Value::as_str).filter(|name| allowed_key(name)).ok_or(TYPE)?;
                CapturedStep::new("key", json!({"key":key}))
            }
            "press_button" => CapturedStep::new("button", json!({"button":args["button"]})),
            _ => return Err("This operation cannot be captured."),
        };
        if self.steps.len() >= MAX_STEPS || self.bytes + step.bytes() > MAX_BYTES {
            return Err(FULL);
        }
        Ok(step)
    }

    // The connection can be lost while dispatching a press or reading
    // its result. Keep its place in the recording through either await.
    pub(crate) fn stage_press(&mut self, step: &CapturedStep) {
        let mut staged = step.clone();
        staged.failed = true;
        staged.review = true;
        self.record(staged, None, None);
    }

    pub(crate) fn delivered_press(&mut self) {
        self.steps.last_mut().expect("staged press").failed = false;
    }

    pub(crate) fn finish_press(&mut self, step: &mut CapturedStep, observed: bool) {
        let previous = self.steps.pop().expect("staged press");
        self.bytes -= previous.bytes();
        if !observed || self.bytes + step.bytes() > MAX_BYTES {
            *step = previous;
        }
    }

    pub(crate) fn record(
        &mut self,
        mut step: CapturedStep,
        before: Option<&Snapshot>,
        after: Option<&Snapshot>,
    ) {
        if step.withheld
            && let Some(value) = &step.input
        {
            self.private.insert(value.clone());
        }
        self.bytes += step.bytes();
        if let Some(tree) = after {
            screen::effects(&mut step, before, tree, &self.private);
            self.keep_choices(&mut step, 0);
        }
        self.steps.push(step);
    }

    fn keep_choices(&mut self, step: &mut CapturedStep, reserved: usize) {
        let mut used = self.bytes + reserved;
        let count = step
            .candidates
            .iter()
            .take_while(|value| {
                let size = value.to_string().len();
                if used + size > MAX_BYTES {
                    return false;
                }
                used += size;
                true
            })
            .count();
        step.more |= count < step.candidates.len();
        step.candidates.truncate(count);
        self.bytes = used - reserved;
    }

    pub(crate) fn run_flow(
        &mut self,
        source: Source,
        cancel: &CancellationToken,
        watch: Option<usize>,
        mut policy: FleetPolicy,
        call: &mut Exchange<'_>,
    ) -> Result<CallToolResult, String> {
        let mut written = Vec::new();
        let mut bytes = 0;
        let mut flow = reviewed_steps(source, |value| {
            if written.len() + self.steps.len() < MAX_STEPS && self.bytes + bytes <= MAX_BYTES {
                bytes += value.to_string().len();
                written.push(value.clone());
            }
        })?;
        if flow.steps.len() != written.len() || self.bytes + bytes > MAX_BYTES {
            return Err(FULL.into());
        }
        let mut block = Vec::new();
        let mut launch = None;
        for (parsed, value) in flow.steps.iter().zip(written) {
            let mut step = CapturedStep::new(&parsed.name, value);
            step.block = Some(self.steps.len());
            step.failed = true;
            match &parsed.action {
                Action::Call {
                    tool: Tool::LaunchApp | Tool::ClearAppData,
                    ..
                } if self.reset_build.is_some() && policy.build_id != self.reset_build => {
                    return Err(
                        "Specify the same buildId as the clean capture. No steps ran.".into(),
                    );
                }
                Action::Call {
                    tool: Tool::TypeText,
                    ..
                } => return Err(TYPE.into()),
                Action::Call {
                    tool: Tool::PressKey,
                    args,
                    ..
                } if !args["key"].as_str().is_some_and(allowed_key) => return Err(TYPE.into()),
                Action::Call {
                    tool: Tool::LaunchApp,
                    args,
                    ..
                } => {
                    if args.get("environment").is_some() {
                        return Err(
                            "End capture before launching with app variables. No steps ran.".into(),
                        );
                    }
                    let app = args["bundle_id"].as_str().ok_or("Invalid launch.")?;
                    if policy.build_id.is_some()
                        && launch.replace(app).is_some_and(|previous| previous != app)
                    {
                        return Err("Cannot capture launches of different apps with one build. No steps ran.".into());
                    }
                    step.value = json!({"launch":app});
                    step.omitted_args = args.get("arguments").is_some();
                    step.build = policy.build_id;
                }
                Action::Call {
                    tool: Tool::ClearAppData,
                    args,
                    ..
                } => step.value = json!({"clear_state":args["bundle_id"]}),
                Action::Swipe(_)
                | Action::Touch {
                    target: Target::Point(_),
                    ..
                } => {
                    step.value["viewport"] = json!(parsed.viewport.or(flow.viewport));
                }
                _ => {}
            }
            if contains_private(&step.value, &self.private) {
                return Err("A written step contains private input. No steps ran.".into());
            }
            block.push(step);
        }
        if let Some(app) = launch.map(str::to_owned) {
            flow.app_id = Some(app);
            policy.require_installation = policy.build_id.is_some();
        }
        let reserved: usize = block.iter().map(CapturedStep::bytes).sum();
        if self.bytes + reserved + block.len() * 48 > MAX_BYTES {
            return Err(FULL.into());
        }
        let mut before = None;
        let case = run_connected(
            &flow,
            &Bindings::new(),
            cancel,
            watch,
            policy,
            call,
            |index, outcome, call| {
                let step = &mut block[index];
                if outcome.is_none() {
                    before = snapshot(call);
                    if step.value.get("viewport").is_some_and(Value::is_null) {
                        let size = before.as_ref().map(screen::viewport).ok_or_else(|| {
                            super::super::Problem::environment("Cannot capture the screen size.")
                        })?;
                        step.value["viewport"] = json!(size);
                    }
                } else if outcome == Some(true) {
                    step.failed = false;
                    if let Some(after) = snapshot(call) {
                        screen::effects(step, before.as_ref(), &after, &self.private);
                        self.keep_choices(step, reserved + flow.steps.len() * 48);
                    }
                }
                Ok(())
            },
        )?;
        self.bytes += block.iter().map(CapturedStep::bytes).sum::<usize>();
        self.steps.extend(block);
        Ok(super::result(case))
    }
}

fn snapshot(call: &mut Exchange<'_>) -> Option<Snapshot> {
    screen::parse(&call(screen::read()).ok()?)
}
