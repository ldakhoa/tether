use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use rmcp::model::CallToolResult;
use serde::Deserialize;
use serde_json::{Value, json};
use tether_core::flow::format::validate_name;
use tether_core::tools::call::exact_app_id;
use tether_hub_link::watch::capture::{Marker, Outcome, Verification};
use tokio_util::sync::CancellationToken;

use super::super::{
    Bindings, Exchange, FleetPolicy, Flow, MAX_SOURCE, disposable_build, run_connected,
};
use super::{Capture, contains_private, effects, screen, sensitive, snapshot};
use tether_core::flow::Problem;

/// What the two replays reset, written at the top of the flow so a reader of the file knows what
/// it assumes.
const RESET_HEADER: &str = "# Reset before each replay: the app's data, and the emulator's airplane mode or the simulator's\n# keyboard language. Not reset: other apps and settings, permissions and the iOS keychain.\n";
const RESET: &str = "Before app approval, replay turns off Android emulator airplane mode or forgets the simulator’s last keyboard language for the next launch on iOS and iPadOS. Only the selected app's data is cleared with Mac approval. Other settings, other apps and the iOS keychain are not reset.";

/// The same for a verification that asked for a new device each time.
const NEW_DEVICE_HEADER: &str = "# Reset before each replay: a new device. Each one was a disposable device of the same pool that\n# nobody had used, with this build installed. A replay by run_flow or flow run without --reset device\n# clears the app's data only.\n";
const NEW_DEVICE: &str = "With reset device, each replay runs on another disposable device of the same pool, which nobody has used: the build is installed on it after Mac approval, and the app's data is cleared before its first launch. The device held before is let go only once the new one is ready. The apps, accounts and settings of a baseline are part of every device made from it.";

/// The longest a verification looks for a free device before each replay.
const LONGEST_WAIT_SECONDS: u64 = 120;

/// Puts another device with this build of the app in the place of the held one. The held one stays
/// when it fails, with the reason for the person.
pub(crate) type Renew<'call> = dyn FnMut(i64, &str) -> Result<(), String> + 'call;

/// What a verification resets before each replay.
#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Reset {
    /// The app's data on the held device.
    #[default]
    App,
    /// Everything: each replay gets a new disposable device.
    Device,
}

#[derive(Clone, Copy)]
pub(crate) struct WatchPass {
    pub flow: usize,
    pub exports: Option<bool>,
}

impl WatchPass {
    fn start(
        self,
        call: &mut Exchange<'_>,
        flow: &Flow,
        attempt: usize,
        refined: bool,
    ) -> Result<(), &'static str> {
        if let Some(exports) = self.exports {
            let verification = Verification {
                flow: self.flow,
                attempt,
                refined,
                steps: flow.steps.len(),
                name: exports.then(|| flow.name.clone()),
            };
            call(Marker::Verify { verification }.request())?;
        }
        Ok(())
    }

    fn finish(self, call: &mut Exchange<'_>, result: Outcome) {
        if self.exports.is_some() {
            let _ = call(
                Marker::Result {
                    flow: self.flow,
                    result,
                }
                .request(),
            );
        }
    }

    fn passed(self, call: &mut Exchange<'_>, yaml: Option<&str>) {
        self.finish(
            call,
            Outcome::passed(yaml.filter(|_| self.exports == Some(true))),
        );
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct Selection {
    reset: Reset,
    #[serde(rename = "waitSeconds")]
    wait: Option<u64>,
    name: Option<String>,
    from: Option<usize>,
    to: Option<usize>,
    drop: Vec<usize>,
    expect: Vec<Expectation>,
    secrets: Vec<Secret>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expectation {
    step: usize,
    candidate: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Secret {
    step: usize,
    name: String,
}

impl Selection {
    pub(crate) fn bounded(&self) -> bool {
        [self.drop.len(), self.expect.len(), self.secrets.len()]
            .into_iter()
            .all(|count| count <= super::MAX_STEPS)
            && self.wait.is_none_or(|seconds| {
                seconds <= LONGEST_WAIT_SECONDS && self.reset == Reset::Device
            })
    }

    /// How long to look for a free device before each replay, when each gets a new one.
    pub(crate) fn new_device(&self) -> Option<Duration> {
        (self.reset == Reset::Device).then(|| Duration::from_secs(self.wait.unwrap_or_default()))
    }
}

struct Recipe {
    build: i64,
    document: Value,
    origins: Vec<usize>,
    anchors: HashSet<usize>,
    presses: HashSet<usize>,
    viewport: Option<Value>,
    secrets: Bindings,
    notes: Vec<String>,
}

fn refused(code: &str, step: Option<usize>) -> Value {
    json!({"verified":false,"refused":[{"code":code,"step":step}]})
}

fn failed(reason: &str) -> Value {
    json!({"verified":false,"reason":reason,"resetNote":RESET})
}

fn note(notes: &mut Vec<String>, title: &str, numbers: &[usize]) {
    if !numbers.is_empty() {
        let list = numbers
            .iter()
            .map(|number| format!("#{number}"))
            .collect::<Vec<_>>()
            .join(", ");
        notes.push(format!("{title}: {list}"));
    }
}

impl Capture {
    fn select(&self, selection: Selection) -> Result<Recipe, Value> {
        let total = self.steps.len();
        let from = selection.from.unwrap_or(1);
        let to = selection.to.unwrap_or(total);
        if total == 0 {
            return Err(refused("nothing-done", None));
        }
        if from == 0 || from > to || to > total {
            return Err(refused("bad-range", None));
        }
        let name = selection.name.as_deref().unwrap_or("captured-flow");
        if name.trim().is_empty()
            || name.len() > 128
            || name.chars().any(char::is_control)
            || sensitive(name, &self.private)
        {
            return Err(refused("bad-name", None));
        }
        let drop: HashSet<_> = selection.drop.into_iter().collect();
        if let Some(number) = drop.iter().find(|number| !(1..=total).contains(*number)) {
            return Err(refused("out-of-range", Some(*number)));
        }
        let keep = |number: usize| (from..=to).contains(&number) && !drop.contains(&number);
        let mut choices = BTreeMap::<usize, Vec<&Value>>::new();
        let mut expected = false;
        for expectation in selection.expect {
            let number = expectation.step;
            if !(1..=total).contains(&number) {
                return Err(refused("out-of-range", Some(number)));
            }
            let step = &self.steps[number - 1];
            if !keep(number) || contains_private(&step.value, &self.private) {
                return Err(refused("no-candidate", Some(number)));
            }
            let candidate = step
                .candidate(expectation.candidate, &self.private)
                .ok_or_else(|| refused("no-candidate", Some(number)))?;
            let list = choices.entry(number).or_default();
            if !list.contains(&candidate) {
                list.push(candidate);
            }
            expected |= !step.before;
        }
        let mut labels = BTreeMap::new();
        let mut bindings = Bindings::new();
        for secret in selection.secrets {
            let number = secret.step;
            let value = number
                .checked_sub(1)
                .and_then(|index| self.steps.get(index))
                .and_then(|step| step.secret(&self.private))
                .filter(|_| keep(number))
                .ok_or_else(|| refused("not-secret", Some(number)))?;
            if validate_name(&secret.name).is_err()
                || secret.name.len() > 128
                || sensitive(&secret.name, &self.private)
            {
                return Err(refused("bad-secret-name", Some(number)));
            }
            if labels
                .insert(number, secret.name.clone())
                .is_some_and(|name| name != secret.name)
                || bindings
                    .insert(secret.name, value.to_owned())
                    .is_some_and(|old| old != value)
            {
                return Err(refused("secret-name-taken", Some(number)));
            }
        }
        let mut omitted = Vec::new();
        let mut dropped = Vec::new();
        let mut previously_failed = Vec::new();
        let mut concealed = Vec::new();
        let mut private_targets = Vec::new();
        let mut selected = Vec::new();
        for (index, step) in self.steps.iter().enumerate() {
            let number = index + 1;
            if !(from..=to).contains(&number) {
                omitted.push(number);
            } else if drop.contains(&number) {
                dropped.push(number);
                if self.failures.contains(&number) {
                    previously_failed.push(number);
                }
            } else if step.failed {
                let code = if step.block.is_some() {
                    "failed-block"
                } else {
                    "unconfirmed-input"
                };
                return Err(refused(code, Some(number)));
            } else if contains_private(&step.value, &self.private) {
                concealed.push(number);
            } else {
                selected.push((number, step));
            }
        }
        let launched = selected
            .iter()
            .find(|(_, step)| step.build.is_some())
            .copied()
            .or_else(|| {
                self.steps
                    .iter()
                    .take(from - 1)
                    .enumerate()
                    .rev()
                    .find(|(_, step)| !step.failed && step.build.is_some())
                    .map(|(index, step)| (index + 1, step))
            });
        let Some((launch_number, launch)) = launched else {
            return Err(failed(
                "Launch a library build with buildId while capturing. Installing alone is not a launch.",
            ));
        };
        let Some(app) = launch.value["launch"]
            .as_str()
            .filter(|app| exact_app_id(app) && !sensitive(app, &self.private))
        else {
            return Err(failed("Cannot identify the app for this build."));
        };
        let mut steps = vec![json!("clear_state"), json!("launch")];
        let mut origins = vec![launch_number, launch_number];
        let mut notes = Vec::new();
        let mut anchors = HashSet::new();
        let mut presses = HashSet::new();
        let mut blocks = HashSet::new();
        let mut viewport = None;
        let mut first_launch = true;
        let mut performed = false;
        for (number, step) in selected {
            if let Some(block) = step.block {
                blocks.insert(block);
            }
            if step.withheld && step.input.is_none() {
                private_targets.push(number);
            }
            if step.build.is_some() && step.build != launch.build {
                return Err(refused("different-build", Some(number)));
            }
            if matches!(step.action.as_str(), "launch" | "clear_state")
                && step.value[&step.action] != app
            {
                return Err(refused("different-app", Some(number)));
            }
            let skip = first_launch
                && (step.action == "launch"
                    || (step.action == "clear_state" && !choices.contains_key(&number)));
            if step.action != "clear_state" {
                first_launch = false;
            }
            if !skip {
                if step.review && step.value.get("viewport").is_none() {
                    notes.push(format!("Review #{number}. The original press was kept."));
                }
                if let Some(size) = step.value.get("viewport") {
                    viewport.get_or_insert_with(|| size.clone());
                    if step.block.is_none() {
                        notes.push(format!("Fragile: #{number} uses screen coordinates."));
                    }
                } else if step.block.is_none()
                    && !step.review
                    && matches!(step.action.as_str(), "tap" | "long_press")
                {
                    anchors.insert(steps.len());
                }
                let mut value = if let Some(text) = step.secret(&self.private) {
                    let label = labels.get(&number).cloned().unwrap_or_else(|| {
                        let prefix = if step.password { "PASSWORD" } else { "SECRET" };
                        let mut name = prefix.to_owned();
                        let mut suffix = 2;
                        while bindings.get(&name).is_some_and(|value| value != text) {
                            name = format!("{prefix}_{suffix}");
                            suffix += 1;
                        }
                        name
                    });
                    if sensitive(&label, &self.private) {
                        return Err(refused("bad-secret-name", Some(number)));
                    }
                    bindings.insert(label.clone(), text.to_owned());
                    json!({"type":{"secret":label}})
                } else if let Some(text) = &step.input {
                    json!({"type":text})
                } else {
                    step.value.clone()
                };
                if step.clear {
                    if value["type"].is_string() {
                        value["type"] = json!({"text":value["type"]});
                    }
                    value["type"]["clear"] = json!(true);
                }
                // For a newly observed effect, require a transition during replay.
                // Keep every additional check and any hand-written expectation.
                if !step.before
                    && matches!(
                        step.action.as_str(),
                        "tap" | "double_tap" | "long_press" | "pinch"
                    )
                    && value.get("expect").is_none()
                    && let Some(checks) = choices.get_mut(&number)
                    && !checks.is_empty()
                {
                    value["expect"] = json!({"visible":checks.remove(0)});
                }
                performed |= !matches!(step.action.as_str(), "launch" | "clear_state");
                expected |= step.value.get("expect").is_some()
                    || matches!(step.action.as_str(), "visible" | "absent" | "field_value");
                if !step.review
                    && matches!(step.action.as_str(), "tap" | "long_press")
                    && value.get("expect").is_none()
                {
                    presses.insert(steps.len());
                }
                steps.push(value);
                origins.push(number);
            }
            if let Some(checks) = choices.get(&number) {
                for selector in checks {
                    steps.push(json!({"visible":selector}));
                    origins.push(number);
                    performed = true;
                }
            }
        }
        if !performed {
            return Err(refused("nothing-done", None));
        }
        note(
            &mut notes,
            &format!("Outside the range {from}-{to}"),
            &omitted,
        );
        note(&mut notes, "Dropped by the agent", &dropped);
        note(
            &mut notes,
            "dropped-after-verify-failure",
            &previously_failed,
        );
        note(
            &mut notes,
            "Excluded because the step contained private input",
            &concealed,
        );
        note(
            &mut notes,
            "Private element name withheld",
            &private_targets,
        );
        if !blocks.is_empty() {
            notes.push(format!("Agent-written run_flow blocks: {}.", blocks.len()));
        }
        if !expected {
            notes.push("Warning: no expectation demonstrates a change on screen.".into());
        }
        if dropped.len() >= 3 || dropped.len() * 2 >= total {
            notes.push(format!(
                "Warning: {} of {total} steps dropped.",
                dropped.len()
            ));
        }
        Ok(Recipe {
            build: launch.build.unwrap(),
            document: json!({"name":name,"appId":app,"steps":steps}),
            origins,
            anchors,
            presses,
            viewport,
            secrets: bindings,
            notes,
        })
    }

    pub(crate) fn verify(
        &mut self,
        selection: Selection,
        cancel: &CancellationToken,
        watch: impl FnMut() -> Option<WatchPass>,
        call: &mut Exchange<'_>,
    ) -> CallToolResult {
        super::response(self.verify_on(selection, cancel, watch, None, call))
    }

    /// [`Self::verify`], with each replay on the device that `renew` puts in place of the held
    /// one.
    pub(crate) fn verify_on(
        &mut self,
        selection: Selection,
        cancel: &CancellationToken,
        watch: impl FnMut() -> Option<WatchPass>,
        renew: Option<&mut Renew<'_>>,
        call: &mut Exchange<'_>,
    ) -> Value {
        let new_device = renew.is_some();
        let mut data = self.replay_twice(selection, cancel, watch, renew, call);
        if new_device && data["resetNote"].is_string() {
            data["reset"] = json!("device");
            data["resetNote"] = json!(NEW_DEVICE);
        }
        data
    }

    fn replay_twice(
        &mut self,
        selection: Selection,
        cancel: &CancellationToken,
        mut watch: impl FnMut() -> Option<WatchPass>,
        mut renew: Option<&mut Renew<'_>>,
        call: &mut Exchange<'_>,
    ) -> Value {
        let mut recipe = match self.select(selection) {
            Ok(recipe) => recipe,
            Err(reason) => return reason,
        };
        if let Some(size) = &recipe.viewport
            && snapshot(call).map(|tree| screen::viewport(&tree))
                != serde_json::from_value::<[f64; 2]>(size.clone()).ok()
        {
            return failed("Viewport mismatch or unknown screen size. No reset attempted.");
        }
        self.attempts += 1;
        let mut improved = recipe.document.clone();
        let mut observed = BTreeMap::new();
        let mut original: Option<WatchPass> = None;
        for pass in 0..2 {
            let header = format!(
                "# MCP capture verified on try {} ({} recorded steps).\n{}",
                self.attempts,
                self.steps.len(),
                if renew.is_some() {
                    NEW_DEVICE_HEADER
                } else {
                    RESET_HEADER
                }
            );
            let comments = recipe
                .notes
                .iter()
                .map(|note| format!("# {note}\n"))
                .collect::<String>();
            let prepare = || {
                let body = serde_yaml_ng::to_string(&recipe.document)
                    .map_err(|_| "Cannot serialize these steps.")?;
                let yaml = format!("{header}{comments}{body}");
                if yaml.len() > MAX_SOURCE {
                    return Err("Flow exceeds 1 MiB. Choose a smaller range.");
                }
                let flow = Flow::parse("capture.yaml", &yaml, &Bindings::new()).map_err(
                    |_| "Invalid captured step. Choose a shorter range or repeat the action.",
                )?;
                Ok((flow, yaml))
            };
            let (flow, yaml) = match prepare() {
                Ok(prepared) => prepared,
                Err(message) => {
                    if let Some(first) = original {
                        first.passed(call, None);
                    }
                    return failed(message);
                }
            };
            if let Some(renew) = renew.as_deref_mut() {
                let app = flow.app_id.as_deref().unwrap_or_default();
                if let Err(reason) = renew(recipe.build, app) {
                    return failed(&reason);
                }
            }
            // A draft may be resumed on another hold. Recheck the new
            // target before both passes of a clean capture.
            if let Some(build) = self.reset_build
                && (build != recipe.build
                    || !matches!(disposable_build(build, cancel, call), Ok(app) if Some(&app) == flow.app_id.as_ref()))
            {
                if let Some(first) = original {
                    first.passed(call, None);
                }
                return failed(
                    "Cannot confirm the disposable target and original build for this pass. No reset attempted for this pass.",
                );
            }
            let policy = FleetPolicy {
                build_id: Some(recipe.build),
                clear_state: true,
                require_installation: true,
            };
            let live = watch();
            if let Some(group) = live
                && group.start(call, &flow, self.attempts, pass > 0).is_err()
            {
                return failed("Watch connection lost. No reset attempted for this replay.");
            }
            let mut before = None;
            let mut unavailable = None;
            let result = run_connected(
                &flow,
                &recipe.secrets,
                cancel,
                live.map(|group| group.flow),
                policy,
                call,
                |index, outcome, call| {
                    let infer = recipe.presses.contains(&index);
                    let anchor = pass == 0 && recipe.anchors.contains(&index);
                    if outcome.is_none() && (infer || anchor) {
                        let Some(tree) = snapshot(call) else {
                            unavailable = Some(index);
                            return Err(Problem::environment(
                                "Cannot read the held device before the touch.",
                            ));
                        };
                        if anchor
                            && let Some(replacement) = screen::reanchor(
                                &recipe.document["steps"][index],
                                &tree,
                                &self.private,
                            )
                        {
                            improved["steps"][index] = replacement;
                        }
                        if infer {
                            before = Some(effects::before(&tree, &self.private));
                        }
                    } else if outcome == Some(true)
                        && let Some(initial) = before.take()
                    {
                        let changes =
                            effects::observe(initial, call, cancel, &self.private, self.windows)?;
                        if pass == 0 {
                            if !changes.is_null() {
                                improved["steps"][index]["expect"] = changes.clone();
                            }
                            observed.insert(index, changes);
                        } else if observed.get(&index) != Some(&changes) {
                            return Err(Problem::product(
                                "The effect of the touch changed on the second replay.",
                            ));
                        }
                    }
                    Ok(())
                },
            );
            if let Some(first) = original {
                // Watch retains the original progress but receives no YAML
                // until the independently reset confirmation also succeeds.
                first.passed(call, None);
            }
            let case = match result {
                Ok(case) => case,
                Err(reason) => {
                    if let Some(group) = live {
                        group.finish(call, Outcome::Unavailable {});
                    }
                    return failed(&reason);
                }
            };
            if let Some(problem) = case.problem {
                let index = unavailable.unwrap_or_else(|| case.steps.len().saturating_sub(1));
                if let Some(group) = live {
                    if unavailable.is_some() {
                        group.finish(call, Outcome::Unavailable {});
                    } else {
                        group.finish(call, Outcome::Failed { step: index + 1 });
                    }
                }
                let number = recipe.origins[index];
                self.failures.insert(number);
                let reason = if index == 0 {
                    "App reset failed. Check Mac approval and the installed app."
                } else if case
                    .steps
                    .get(index)
                    .is_some_and(|step| step.evidence.state_change == Some("uncertain"))
                {
                    "The switch may have been pressed. Check its state before trying again."
                } else if problem.kind == "product" {
                    "The target or expected screen state did not match."
                } else {
                    "Device operation failed. Check the hold, approval and device state."
                };
                let mut data = failed(reason);
                data["step"] = json!(number);
                data["flowStep"] = json!(index + 1);
                return data;
            }
            if pass == 1 {
                if let Some(group) = live {
                    group.passed(call, Some(&yaml));
                }
                return json!({"verified":true,"yaml":yaml,"resetNote":RESET});
            }
            original = live;
            if observed.values().any(|change| !change.is_null()) {
                recipe.notes.retain(|note| {
                    note != "Warning: no expectation demonstrates a change on screen."
                });
            }
            recipe.document = improved.clone();
        }
        failed("Verification incomplete.")
    }
}
