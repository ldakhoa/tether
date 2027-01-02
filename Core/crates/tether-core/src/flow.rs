pub mod alias;
pub mod browser;
mod condition;
pub mod format;
pub mod schema;
mod search;
pub mod selector;
mod switch;

use crate::orientation::DeviceOrientation;
use crate::tools::{Tool, navigation::orientation_name, reach};
use condition::Condition;
use format::{Action, Step, Target};
use selector::{Selector, Snapshot};
use serde::Serialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const AUTO_REPLACEMENT_REFUSED: &str = "The simulator sandbox blocks automatic typing for this text. The field was not cleared. Use keys for US keyboard input.";
const PASTE_UNCHANGED: &str =
    "The focused field did not change after Paste. Check the field before trying again.";
const TYPING_UNCHANGED: &str =
    "The focused field did not change after typing. Check the field before trying again.";
const TYPING_UNFOCUSED: &str =
    "No field in the page took the typed text. Tap the field before typing into it.";
const DIRECT_FOCUS: &str = "Focus a field in an app enabled for direct typing on this Mac.";
const DIRECT_UNSUPPORTED: &str = "Direct typing requires a native text field or text view.";
const DIRECT_UNAVAILABLE: &str =
    "Launch the app through Tether and focus an editable field for direct typing.";
const DIRECT_HELPER_UNAVAILABLE: &str =
    "Tether could not connect to the app's typing helper. Launch the app through Tether.";
const DIRECT_SANDBOX: &str =
    "Direct typing is unavailable in the simulator sandbox. Use keys for US keyboard input.";
// A standalone client can talk to a host that still clears the field first.
const LEGACY_DIRECT_HELPER_UNAVAILABLE: &str = "Tether could not connect to the app's typing helper. Launch the app through Tether. If you used clear with auto or fill, the field may already be empty.";
const LEGACY_DIRECT_SANDBOX: &str = "Direct typing is unavailable in the simulator sandbox. Use keys for US keyboard input. If you used clear with auto or fill, the field may already be empty.";
const DIRECT_UNKNOWN: &str =
    "Direct typing was not confirmed. Check the field before trying again.";

const DIRECT_NOT_LISTED: &str = "Direct typing needs the app under test in front, listed by this Mac's operator in TETHER_SIMULATOR_TEXT_APPS. Nothing was typed.";
const DIRECT_ELSEWHERE: &str =
    "This device does not support direct typing outside an iOS or iPadOS simulator.";
pub(crate) const KEYS_US_ONLY: &str =
    "Typing with keys enters US keyboard characters only. Use auto typing for this text.";
pub(crate) const KEYS_US_ONLY_SANDBOX: &str = "Typing with keys enters US keyboard characters only. The simulator sandbox blocks direct typing. If no apps are enabled for direct typing on this Mac, try auto without clear to paste.";

pub fn paste_warning(tool: &str, message: &str) -> Option<&'static str> {
    match (tool, message) {
        ("type_text", AUTO_REPLACEMENT_REFUSED) => Some(AUTO_REPLACEMENT_REFUSED),
        ("type_text", PASTE_UNCHANGED) => Some(PASTE_UNCHANGED),
        ("type_text", TYPING_UNCHANGED) => Some(TYPING_UNCHANGED),
        ("type_text", TYPING_UNFOCUSED) => Some(TYPING_UNFOCUSED),
        ("type_text", DIRECT_FOCUS) => Some(DIRECT_FOCUS),
        ("type_text", DIRECT_UNSUPPORTED) => Some(DIRECT_UNSUPPORTED),
        ("type_text", DIRECT_UNAVAILABLE) => Some(DIRECT_UNAVAILABLE),
        ("type_text", DIRECT_HELPER_UNAVAILABLE) => Some(DIRECT_HELPER_UNAVAILABLE),
        ("type_text", LEGACY_DIRECT_HELPER_UNAVAILABLE) => Some(LEGACY_DIRECT_HELPER_UNAVAILABLE),
        ("type_text", DIRECT_SANDBOX) => Some(DIRECT_SANDBOX),
        ("type_text", LEGACY_DIRECT_SANDBOX) => Some(LEGACY_DIRECT_SANDBOX),
        ("type_text", DIRECT_UNKNOWN) => Some(DIRECT_UNKNOWN),
        ("type_text", DIRECT_NOT_LISTED) => Some(DIRECT_NOT_LISTED),
        ("type_text", DIRECT_ELSEWHERE) => Some(DIRECT_ELSEWHERE),
        ("type_text", KEYS_US_ONLY) => Some(KEYS_US_ONLY),
        ("type_text", KEYS_US_ONLY_SANDBOX) => Some(KEYS_US_ONLY_SANDBOX),
        _ => None,
    }
}

#[derive(Serialize)]
pub struct Problem {
    pub kind: &'static str,
    #[serde(skip)]
    pub before_touch: bool,
    pub message: String,
    pub suggestions: Vec<Value>,
    /// The element each of `suggestions` picks: its id, label and role, as far as a report may name
    /// them. For a report that shares selectors.
    #[serde(skip)]
    pub elements: Vec<Value>,
    #[serde(skip)]
    unmet_indices: Vec<usize>,
}

impl Problem {
    pub fn environment(message: impl Into<String>) -> Self {
        Self {
            kind: "environment",
            before_touch: false,
            message: message.into(),
            suggestions: Vec::new(),
            elements: Vec::new(),
            unmet_indices: Vec::new(),
        }
    }

    pub fn product(message: impl Into<String>) -> Self {
        Self {
            kind: "product",
            ..Self::environment(message)
        }
    }

    pub fn before_touch(reason: &'static str) -> Self {
        Self {
            before_touch: true,
            ..Self::product(reason)
        }
    }
}

#[derive(Default, Serialize)]
pub struct Evidence {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub expectations: Vec<Value>,
    /// What the flow file asks for in each of `expectations`, or null. For a report that shares
    /// selectors; filled by the caller that knows the file.
    #[serde(skip)]
    pub expected: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reach: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_change: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<&'static str>,
    /// Line ranges of the flow file (first and last, from 1) to delete so that the failed checks
    /// no longer apply. Filled by the caller that knows the file, never by the runner.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remove_lines: Vec<[usize; 2]>,
}

pub trait Driver {
    const CAN_BATCH: bool = false;
    fn send(&mut self, tool: Tool, args: Value) -> Result<String, Problem>;
    fn cancelled(&self) -> bool;
    fn secret(&self, _name: &str) -> Option<&str> {
        None
    }
    fn before_read(&mut self) {}
    fn touched(&mut self, _snapshot: &Snapshot, _point: &Value) {}
    fn scrolled(&mut self, _args: &Value) {}
    /// Takes the device off the network, or brings it back, and returns once the device was read
    /// back in that state.
    fn network(&mut self, _offline: bool) -> Result<(), Problem> {
        Err(Problem::environment(NETWORK_UNSUPPORTED))
    }
}

/// A `network` step where nothing can take the device offline and prove it.
pub const NETWORK_UNSUPPORTED: &str = "This device cannot be taken offline by a flow.";

pub struct Runner<'a, Control> {
    pub driver: &'a mut Control,
    pub within: Duration,
    pub private: bool,
}

impl<Control: Driver> Runner<'_, Control> {
    fn call(&mut self, tool: Tool, args: Value) -> Result<String, Problem> {
        if self.driver.cancelled() {
            return Err(Problem::environment("Replay cancelled."));
        }
        self.driver.send(tool, args)
    }

    fn snapshot(&mut self) -> Result<Snapshot, Problem> {
        self.driver.before_read();
        let result = self.call(Tool::DescribeUi, json!({"refs":true, "format":"json"}))?;
        let snapshot: Snapshot = serde_json::from_str(&result).map_err(|_| {
            Problem::environment("expected an accessibility snapshot with element refs")
        })?;
        if snapshot.screen.width <= 0.0 || snapshot.screen.height <= 0.0 {
            return Err(Problem::environment("invalid screen dimensions"));
        }
        Ok(snapshot)
    }

    fn wait_until(&self, until: Instant) -> Result<(), Problem> {
        loop {
            if self.driver.cancelled() {
                return Err(Problem::environment("Replay cancelled."));
            }
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(());
            }
            std::thread::sleep(remaining.min(Duration::from_millis(50)));
        }
    }

    fn still_screen(&mut self) -> Result<Snapshot, Problem> {
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut previous = self.snapshot()?;
        while Instant::now() < deadline {
            self.wait_until((Instant::now() + Duration::from_millis(150)).min(deadline))?;
            if Instant::now() >= deadline {
                break;
            }
            let current = self.snapshot()?;
            if current.same_layout(&previous) {
                return Ok(current);
            }
            previous = current;
        }
        Ok(previous)
    }

    pub fn perform(
        &mut self,
        step: &Step,
        viewport: Option<[f64; 2]>,
        evidence: &mut Evidence,
    ) -> Result<(), Problem> {
        match &step.action {
            Action::Call { tool, args, secret } => {
                let mut args = args.clone();
                if let Some(name) = secret {
                    args["text"] = json!(
                        self.driver
                            .secret(name)
                            .ok_or_else(|| Problem::environment("Missing private input."))?
                    );
                }
                if matches!(tool, Tool::WaitFor | Tool::Rotate) && args["timeout_ms"].is_null() {
                    args["timeout_ms"] = json!(self.within.as_millis());
                }
                if *tool == Tool::Rotate {
                    let requested = args["orientation"]
                        .as_str()
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    let reply = self.call(*tool, args)?;
                    if !rotation_confirmed(&requested, &reply) {
                        return Err(Problem::environment(
                            "The host did not confirm the requested orientation. Check the app and host version before replaying.",
                        ));
                    }
                } else if *tool == Tool::TypeText {
                    let reply = self.call(*tool, args).inspect_err(|problem| {
                        evidence.message = paste_warning(tool.name(), &problem.message);
                    })?;
                    // The tool only warns about this, since an agent can look. A flow cannot.
                    if reply.contains(crate::tools::exec::UNFOCUSED_PAGE) {
                        evidence.message = Some(TYPING_UNFOCUSED);
                        return Err(Problem::environment(TYPING_UNFOCUSED));
                    }
                } else {
                    self.call(*tool, args)?;
                }
            }
            Action::Assert(condition) => self.wait(condition, None)?,
            Action::SetChecked(state) => self.set_checked(state, evidence)?,
            Action::Network { offline } => {
                if self.driver.cancelled() {
                    return Err(Problem::environment("Replay cancelled."));
                }
                self.driver.network(*offline)?;
            }
            Action::Touch {
                tool, target, args, ..
            } => {
                let deadline = Instant::now()
                    + match target {
                        Target::Element(selector) => selector.timeout(self.within),
                        Target::Point(_) => Duration::ZERO,
                    };
                // If the expected control is already present, keep its identity
                // across the touch as well as between subsequent observations.
                let mut expected_control = None;
                loop {
                    let mut args = args.clone();
                    let snapshot = match target {
                        Target::Point(point) => {
                            let snapshot = self.still_screen()?;
                            let [horizontal, vertical] = screen_point(&snapshot, viewport, *point)?;
                            args["x"] = json!(horizontal);
                            args["y"] = json!(vertical);
                            snapshot
                        }
                        Target::Element(selector) => {
                            self.resolve(selector, *tool, &mut args, deadline)?
                        }
                    };
                    if let Some(condition) = &step.expect {
                        match condition.check_control(&snapshot, &mut expected_control) {
                            Ok(()) => {
                                if !self.private {
                                    evidence.expectations = condition.failure_positions(None);
                                }
                                evidence.effect = Some("failed");
                                evidence.message =
                                    Some("The expected change was already true before the touch.");
                                return Err(condition.already_true(self.private));
                            }
                            Err(problem) if problem.kind == "product" => (),
                            Err(problem) => return Err(problem),
                        }
                    }
                    let mut location = args.clone();
                    let result = match self.call(*tool, args) {
                        Err(problem) if problem.before_touch && retry(deadline) => continue,
                        other => other?,
                    };
                    let receipt = reach::receipt(&result);
                    if let Some(record) = &receipt
                        && record["point"].is_array()
                    {
                        location = json!({"x":record["point"][0], "y":record["point"][1]});
                    }
                    self.driver.touched(&snapshot, &location);
                    evidence.reach = Some(match target {
                        Target::Point(_) => "delivered",
                        Target::Element(_) if receipt.is_some() => "verified",
                        Target::Element(_) => "unchecked",
                    });
                    break;
                }
                if let Some(condition) = &step.expect {
                    if let Err(problem) = self.wait(condition, expected_control) {
                        if problem.kind == "product" {
                            if !self.private {
                                evidence.expectations =
                                    condition.failure_positions(Some(&problem.unmet_indices));
                            }
                            evidence.effect = Some("failed");
                            evidence.message =
                                Some("The expected screen change did not occur in time.");
                        }
                        return Err(problem);
                    }
                    evidence.effect = Some("confirmed");
                }
            }
            Action::Swipe(swipe) => {
                let snapshot = self.still_screen()?;
                let [from_x, from_y] = screen_point(&snapshot, viewport, swipe.from)?;
                let [to_x, to_y] = screen_point(&snapshot, viewport, swipe.to)?;
                self.call(Tool::Swipe, json!({"from_x":from_x,"from_y":from_y,"to_x":to_x,"to_y":to_y,"duration_ms":swipe.duration_ms}))?;
                evidence.reach = Some("delivered");
            }
            Action::Scroll { args, until: None } => {
                self.still_screen()?;
                self.call(Tool::Scroll, args.clone())?;
                self.driver.scrolled(args);
                evidence.reach = Some("delivered");
            }
            Action::Scroll {
                args,
                until: Some(selector),
            } => self.scroll_until(args, selector, evidence)?,
        }
        Ok(())
    }

    fn wait(
        &mut self,
        condition: &Condition,
        mut first: Option<selector::Control>,
    ) -> Result<(), Problem> {
        let deadline = Instant::now() + condition.timeout(self.within);
        if let Condition::Checked(state) = condition {
            // A switch can briefly show its default before the app restores it.
            // Require two consecutive matches a poll apart, within this same wait.
            let mut matched = false;
            loop {
                let snapshot = self.snapshot()?;
                let item = state.read(&snapshot, &mut first)?;
                let result = state.test(item);
                if result.is_ok() && matched && Instant::now() <= deadline {
                    return Ok(());
                }
                matched = result.is_ok();
                if !retry(deadline) {
                    result?;
                    return Err(Problem::product(
                        "The checked state did not settle in time.",
                    ));
                }
            }
        }
        loop {
            let snapshot = self.snapshot()?;
            if matches!(condition, Condition::FieldValue(_))
                && snapshot.elements.iter().any(|item| {
                    item.focused
                        && (item.secure == Some(true)
                            || crate::ui::role_key(&item.role) == "securetextfield")
                })
            {
                return Err(Problem::environment("Cannot inspect a secure field."));
            }
            match condition.check(&snapshot) {
                Err(_) if retry(deadline) => continue,
                result => return result,
            }
        }
    }

    fn resolve(
        &mut self,
        selector: &Selector,
        tool: Tool,
        args: &mut Value,
        deadline: Instant,
    ) -> Result<Snapshot, Problem> {
        loop {
            let snapshot = self.snapshot()?;
            let matched = selector.matches(&snapshot);
            let reason = match matched.as_slice() {
                [element] if element.enabled => {
                    if tool == Tool::Pinch && !snapshot.pinch_ref {
                        args["x"] = json!(element.center.horizontal);
                        args["y"] = json!(element.center.vertical);
                    } else {
                        args["ref"] = json!(element.reference);
                    }
                    return Ok(snapshot);
                }
                [] | [_] if retry(deadline) => continue,
                [] => "no visible element matched".to_owned(),
                [_] => return Err(Problem::product("the matching element is disabled")),
                many if self.private => {
                    format!("{} elements matched; narrow the selector", many.len())
                }
                many => format!(
                    "{} elements matched; narrow the selector. They are: {}",
                    many.len(),
                    Selector::candidates(many)
                ),
            };
            let mut problem = Problem::product(reason);
            if !self.private {
                (problem.suggestions, problem.elements) =
                    selector.repairs(&snapshot).into_iter().unzip();
            }
            return Err(problem);
        }
    }
}

fn rotation_confirmed(requested: &str, reply: &str) -> bool {
    let Ok(report) = serde_json::from_str::<Value>(reply) else {
        return false;
    };
    let Some(before) = DeviceOrientation::ALL
        .into_iter()
        .find(|side| report["before"] == orientation_name(*side))
    else {
        return false;
    };
    let wanted = match requested {
        "left" => orientation_name(before.rotated_left()),
        "right" => orientation_name(before.rotated_right()),
        other => other,
    };
    report["orientation"] == wanted
}

fn retry(deadline: Instant) -> bool {
    retry_with(deadline, Instant::now, std::thread::sleep)
}

fn retry_with(deadline: Instant, now: impl Fn() -> Instant, sleep: impl FnOnce(Duration)) -> bool {
    let remaining = deadline.saturating_duration_since(now());
    if remaining.is_zero() {
        return false;
    }
    sleep(remaining.min(Duration::from_millis(200)));
    now() < deadline
}

fn screen_point(
    snapshot: &Snapshot,
    viewport: Option<[f64; 2]>,
    point: [f64; 2],
) -> Result<[f64; 2], Problem> {
    let size = [snapshot.screen.width, snapshot.screen.height];
    if viewport.is_some_and(|expected| expected != size) {
        return Err(Problem::environment(format!(
            "viewport mismatch: the screen is {} by {} points",
            size[0], size[1]
        )));
    }
    Ok([point[0] * size[0], point[1] * size[1]])
}
