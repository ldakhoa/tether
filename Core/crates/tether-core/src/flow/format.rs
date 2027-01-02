use super::{alias, condition::Condition, selector::Selector};
use crate::tools::{Tool, call::ParsedCall};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

pub fn duration(seconds: f64) -> Result<Duration, String> {
    let millis = (seconds * 1000.0).round();
    if !(1.0..=600_000.0).contains(&millis) {
        return Err("within must be between 0.001 and 600 seconds".into());
    }
    Ok(Duration::from_millis(millis as u64))
}

pub fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || !name.bytes().enumerate().all(|(index, byte)| {
            byte.is_ascii_alphabetic() || byte == b'_' || (index > 0 && byte.is_ascii_digit())
        })
    {
        return Err("variable and secret names must be letters, digits or underscores, not starting with a digit".into());
    }
    Ok(())
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}

/// A screen size written as `[width, height]` or as `{width, height}`.
pub fn parse_viewport(value: Value) -> Result<[f64; 2], String> {
    let size: [f64; 2] = match value {
        Value::Object(map) => {
            if let Some(extra) = map
                .keys()
                .find(|key| !matches!(key.as_str(), "width" | "height"))
            {
                return Err(format!(
                    "viewport has no {extra}; write [width, height] or {{width, height}}"
                ));
            }
            let side = |name: &str| {
                map.get(name)
                    .and_then(Value::as_f64)
                    .ok_or_else(|| format!("viewport needs a numeric {name}"))
            };
            [side("width")?, side("height")?]
        }
        other => decode(other)
            .map_err(|_| "viewport is [width, height] or {width, height}".to_owned())?,
    };
    validate_viewport(size)
}

pub fn validate_viewport(size: [f64; 2]) -> Result<[f64; 2], String> {
    if size.iter().all(|value| value.is_finite() && *value > 0.0) {
        Ok(size)
    } else {
        Err("viewport needs a positive width and height".into())
    }
}

pub struct Step {
    pub name: String,
    pub action: Action,
    pub expect: Option<Condition>,
    pub viewport: Option<[f64; 2]>,
}

pub enum Action {
    Call {
        tool: Tool,
        args: Value,
        secret: Option<String>,
    },
    Touch {
        tool: Tool,
        target: Target,
        args: Value,
        nested: bool,
    },
    Swipe(Swipe),
    Scroll {
        args: Value,
        until: Option<Selector>,
    },
    Assert(Condition),
    SetChecked(super::condition::Checked),
    /// Take the device off the network, or bring it back. It has no tool of its own: only a runner
    /// that checked the device first, reads each change back and undoes it at the end takes it.
    Network {
        offline: bool,
    },
}

pub enum Target {
    Point([f64; 2]),
    Element(Selector),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Swipe {
    pub from: [f64; 2],
    pub to: [f64; 2],
    #[serde(default = "swipe_duration", alias = "durationMs")]
    pub duration_ms: u64,
}

fn swipe_duration() -> u64 {
    300
}

/// What a step looks like, for the message that follows a step of the wrong shape.
pub const STEP_SHAPE: &str = "A step is a word (back) or a mapping with one action (tap: Save), and may carry expect or viewport beside it.";

fn single(value: Value) -> Result<(String, Value), String> {
    match value {
        Value::Object(map) if map.len() == 1 => Ok(map.into_iter().next().unwrap()),
        Value::Object(map) if map.is_empty() => Err(format!("a step is empty. {STEP_SHAPE}")),
        Value::Object(map) => {
            let names: Vec<_> = map.keys().map(String::as_str).collect();
            Err(format!(
                "a step has one action but this one has {}: {}. Put each action in its own step. {STEP_SHAPE}",
                map.len(),
                names.join(", ")
            ))
        }
        _ => Err(format!("a step is not a word or a mapping. {STEP_SHAPE}")),
    }
}

/// Spells the action of a step the native way. Returns an error when both spellings are given.
fn native_action(value: &mut Value) -> Result<(), String> {
    match value {
        Value::String(word) => {
            let native = alias::native_step(word);
            if native != word {
                *word = native.to_owned();
            }
        }
        Value::Object(map) => {
            let actions: Vec<String> = map
                .keys()
                .filter(|key| !matches!(key.as_str(), "expect" | "viewport"))
                .cloned()
                .collect();
            for key in actions {
                let native = alias::native_step(&key);
                if native != key {
                    if map.contains_key(native) {
                        return Err(format!("give {native} or {key}, not both"));
                    }
                    let action = map.remove(&key).unwrap();
                    map.insert(native.to_owned(), action);
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn point(value: [f64; 2]) -> Result<[f64; 2], String> {
    if value
        .iter()
        .all(|coordinate| (0.0..=1.0).contains(coordinate))
    {
        Ok(value)
    } else {
        Err("point coordinates must be fractions from 0 to 1".into())
    }
}

/// Checks the arguments of a `launch_app` step with the rules a flow's own launch is held to.
pub fn validate_launch(args: &Value) -> Result<(), String> {
    validate(Tool::LaunchApp, args)
}

fn validate(tool: Tool, args: &Value) -> Result<(), String> {
    let map = args.as_object().ok_or("expected tool arguments")?;
    if tool == Tool::LaunchApp
        && let Some(environment) = args["environment"].as_object()
    {
        for name in environment.keys() {
            validate_name(name)?;
            if matches!(
                name.as_str(),
                "HOME" | "PATH" | "TMPDIR" | "CFFIXED_USER_HOME"
            ) || ["DYLD_", "LD_", "TETHER_", "SIMULATOR_"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
            {
                return Err(format!(
                    "launch cannot set the reserved environment variable {name}"
                ));
            }
        }
    }
    let schema = tool.input_schema();
    for key in map.keys() {
        if key == "device" || schema["properties"].get(key).is_none() {
            let known = schema["properties"]
                .as_object()
                .into_iter()
                .flat_map(|map| {
                    map.keys()
                        .map(String::as_str)
                        .filter(|name| *name != "device")
                });
            return Err(format!(
                "{}: unexpected option {key}.{}",
                tool.name(),
                alias::hint(key, known)
            ));
        }
    }
    ParsedCall::parse(tool, map, Path::new(".")).map_err(|error| error.to_string())?;
    Ok(())
}

impl Step {
    pub fn secret(&self) -> Option<&str> {
        match &self.action {
            Action::Call { secret, .. } => secret.as_deref(),
            _ => None,
        }
    }

    pub fn parse(mut value: Value) -> Result<Self, String> {
        native_action(&mut value)?;
        let viewport = value
            .as_object_mut()
            .and_then(|map| map.remove("viewport"))
            .map(parse_viewport)
            .transpose()?;
        let expect = value
            .as_object_mut()
            .and_then(|map| map.remove("expect"))
            .map(Condition::expect)
            .transpose()?;
        let (name, args) = match value {
            Value::String(word) if word == "ime_action" => (word, json!({"key":"ime_action"})),
            Value::String(word) if matches!(word.as_str(), "back" | "settle" | "scroll") => {
                (word, json!({}))
            }
            other => {
                let (name, args) = single(other)?;
                if name == "ime_action" {
                    return Err("ime_action is a standalone step without arguments".into());
                }
                (name, args)
            }
        };
        let (name, mut args) = alias::options(&name, args)?;
        if !alias::STEPS.contains(&name.as_str()) {
            return Err(format!(
                "unknown action {name}.{}",
                alias::hint(
                    &name,
                    alias::STEPS
                        .iter()
                        .copied()
                        .chain(alias::STEP_ALIASES.iter().map(|(alias, _)| *alias))
                )
            ));
        }
        let action = match name.as_str() {
            "turn_on" | "turn_off" => Action::SetChecked(super::condition::Checked {
                selector: Selector::parse(args)?,
                expected: name == "turn_on",
            }),
            "field_value" => Action::Assert(Condition::field_value(args)?),
            "visible" | "absent" => Action::Assert(Condition::selector(&name, args)?),
            "network" => Action::Network {
                offline: match args.as_str() {
                    Some("offline") => true,
                    Some("online") => false,
                    _ => return Err("network is offline or online".into()),
                },
            },
            "tap" | "double_tap" | "long_press" | "pinch" => {
                let tool = Tool::from_name(&name).unwrap();
                let (mut target, mut options, nested) =
                    match args.as_object_mut().and_then(|map| map.remove("target")) {
                        Some(target) => (target, args, true),
                        None => (args, json!({}), false),
                    };
                // `at` may sit beside the selector's own keys or beside a `target`.
                if let Some(at) = target.as_object_mut().and_then(|map| map.remove("at")) {
                    if options.get("at").is_some() {
                        return Err("give at once".into());
                    }
                    options["at"] = at;
                }
                let target = if target.is_array() {
                    Target::Point(point(decode(target)?)?)
                } else {
                    Target::Element(Selector::parse(target)?)
                };
                if let Some(at) = options.get("at") {
                    if matches!(target, Target::Point(_)) {
                        return Err("at is a place inside an element; a point has none".into());
                    }
                    if tool == Tool::Pinch {
                        return Err("pinch works about the center of an element; at is for tap, double_tap and long_press".into());
                    }
                    let place: [f64; 2] = decode(at.clone())
                        .map_err(|_| "at is [x, y], fractions of the element from 0 to 1")?;
                    point(place)
                        .map_err(|_| "at is [x, y], fractions of the element from 0 to 1")?;
                }
                // Direct tool calls may coerce strings and decimal numbers. A
                // recorded step must mean the same thing in every replay path.
                if let Some(duration) = options.get("duration_ms")
                    && !matches!(duration.as_u64(), Some(1..=60_000))
                {
                    return Err("duration_ms must be an integer from 1 to 60000".into());
                }
                if let Some(scale) = options.get("scale")
                    && !scale.is_number()
                {
                    return Err("a pinch scale must be a number".into());
                }
                let mut probe = options.clone();
                if probe
                    .as_object()
                    .unwrap()
                    .keys()
                    .any(|key| !matches!(key.as_str(), "duration_ms" | "scale" | "at"))
                {
                    return Err("use target, at, duration_ms or scale for a touch".into());
                }
                probe.as_object_mut().unwrap().remove("at");
                probe["x"] = json!(0);
                probe["y"] = json!(0);
                validate(tool, &probe)?;
                if probe["scale"].as_f64() == Some(1.0) {
                    return Err("a pinch scale of 1 does not zoom".into());
                }
                Action::Touch {
                    tool,
                    target,
                    args: options,
                    nested,
                }
            }
            "swipe" => {
                let swipe: Swipe = decode(args)?;
                point(swipe.from)?;
                point(swipe.to)?;
                if !(1..=60_000).contains(&swipe.duration_ms) {
                    return Err("duration_ms must be between 1 and 60000".into());
                }
                Action::Swipe(swipe)
            }
            "scroll" => {
                if args.is_string() {
                    args = json!({"direction": args});
                }
                if let Some(options) = args.as_object_mut() {
                    options.entry("direction").or_insert(json!("down"));
                }
                let until = args
                    .as_object_mut()
                    .and_then(|map| map.remove("until"))
                    .map(Selector::parse)
                    .transpose()?;
                validate(Tool::Scroll, &args)?;
                if until.is_some() && args.get("stop_before_lift").is_some() {
                    return Err("scroll with until chooses when to stop before lifting".into());
                }
                if until.is_some() && args.get("distance").is_none() {
                    args["distance"] = json!(0.4);
                }
                Action::Scroll { args, until }
            }
            other => {
                let (tool, field) = match other {
                    "launch" => (Tool::LaunchApp, "bundle_id"),
                    "clear_state" if args.is_string() => (Tool::ClearAppData, "bundle_id"),
                    "clear_state" => return Err("clear_state needs an exact app ID".into()),
                    "terminate" => (Tool::TerminateApp, "bundle_id"),
                    "open_url" => (Tool::OpenUrl, "url"),
                    "type" => (Tool::TypeText, "text"),
                    "key" | "ime_action" => (Tool::PressKey, "key"),
                    "button" => (Tool::PressButton, "button"),
                    "rotate" => (Tool::Rotate, "orientation"),
                    "fold" => {
                        args = json!({"setting": "posture", "value": args});
                        (Tool::SetDeviceSetting, "value")
                    }
                    "back" => (Tool::GoBack, ""),
                    "settle" => (Tool::Settle, ""),
                    "wait_for" => (Tool::WaitFor, "label"),
                    _ => return Err(format!("unknown action {other}")),
                };
                if args.is_string() && !field.is_empty() {
                    args = json!({(field): args});
                }
                let mut secret = None;
                if tool == Tool::TypeText
                    && let Some(key) = args.as_object_mut().and_then(|map| map.remove("secret"))
                {
                    let key = key
                        .as_str()
                        .ok_or("secret must be an environment variable name")?;
                    validate_name(key)?;
                    if args.get("text").is_some() {
                        return Err("give either secret or text".into());
                    }
                    secret = Some(key.to_owned());
                    args["text"] = json!("");
                }
                validate(tool, &args)?;
                Action::Call { tool, args, secret }
            }
        };
        if expect.is_some() && !matches!(action, Action::Touch { .. }) {
            return Err("expect belongs beside a touch step".into());
        }
        if viewport.is_some()
            && !matches!(
                action,
                Action::Swipe(_)
                    | Action::Touch {
                        target: Target::Point(_),
                        ..
                    }
            )
        {
            return Err("a step viewport belongs beside a point gesture".into());
        }
        Ok(Self {
            name,
            action,
            expect,
            viewport,
        })
    }
}
