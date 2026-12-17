use super::{condition::Condition, selector::Selector};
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
    #[serde(default = "swipe_duration")]
    pub duration_ms: u64,
}

fn swipe_duration() -> u64 {
    300
}

fn single(value: Value) -> Result<(String, Value), String> {
    match value {
        Value::Object(map) if map.len() == 1 => Ok(map.into_iter().next().unwrap()),
        _ => Err("expected a mapping with one action".into()),
    }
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
            return Err(format!("{}: unexpected option {key}", tool.name()));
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
        let viewport = value
            .as_object_mut()
            .and_then(|map| map.remove("viewport"))
            .map(|value| decode(value).and_then(validate_viewport))
            .transpose()?;
        let expect = value
            .as_object_mut()
            .and_then(|map| map.remove("expect"))
            .map(Condition::expect)
            .transpose()?;
        let (name, mut args) = match value {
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
        let action = match name.as_str() {
            "visible" | "absent" => Action::Assert(Condition::selector(&name, args)?),
            "tap" | "double_tap" | "long_press" | "pinch" => {
                let tool = Tool::from_name(&name).unwrap();
                let (target, options, nested) =
                    match args.as_object_mut().and_then(|map| map.remove("target")) {
                        Some(target) => (target, args, true),
                        None => (args, json!({}), false),
                    };
                let target = if target.is_array() {
                    Target::Point(point(decode(target)?)?)
                } else {
                    Target::Element(Selector::parse(target)?)
                };
                let mut probe = options.clone();
                if probe
                    .as_object()
                    .unwrap()
                    .keys()
                    .any(|key| !matches!(key.as_str(), "duration_ms" | "scale"))
                {
                    return Err("use target, duration_ms or scale for a touch".into());
                }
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
