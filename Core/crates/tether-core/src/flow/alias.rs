//! The step and option names people already use in flow files.
//!
//! A flow file may spell a step or an option the way Tether does (`tap`, `duration_ms`) or the way
//! other flow tools do (`tapOn`, `durationMs`). Both mean the same thing, so the parser turns the
//! second spelling into the first before anything else looks at the step. A file that gives both
//! spellings of one thing is refused, and what Tether writes keeps the native names.

use serde_json::{Map, Value, json};

/// Step names written in camel case, and the step each one stands for.
pub const STEP_ALIASES: &[(&str, &str)] = &[
    ("tapOn", "tap"),
    ("turnOn", "turn_on"),
    ("turnOff", "turn_off"),
    ("longPressOn", "long_press"),
    ("doubleTapOn", "double_tap"),
    ("assertVisible", "visible"),
    ("assertNotVisible", "absent"),
    ("inputText", "type"),
    ("pressKey", "key"),
    ("imeAction", "ime_action"),
    ("pressButton", "button"),
    ("openUrl", "open_url"),
    ("setOrientation", "rotate"),
    ("setPosture", "fold"),
    ("clearState", "clear_state"),
    ("launchApp", "launch"),
];

/// Every step name a file may use, native names first.
pub const STEPS: &[&str] = &[
    "tap",
    "double_tap",
    "long_press",
    "pinch",
    "swipe",
    "scroll",
    "turn_on",
    "turn_off",
    "visible",
    "absent",
    "field_value",
    "type",
    "key",
    "ime_action",
    "button",
    "back",
    "settle",
    "wait_for",
    "rotate",
    "fold",
    "network",
    "open_url",
    "terminate",
    "launch",
    "clear_state",
];

/// The native name of a step, or the name unchanged.
pub fn native_step(name: &str) -> &str {
    STEP_ALIASES
        .iter()
        .find(|(alias, _)| *alias == name)
        .map_or(name, |(_, native)| native)
}

/// The accepted word nearest to `word`, when one is near enough to be what was meant.
pub fn closest<'a>(word: &str, accepted: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let folded = fold(word);
    accepted
        .into_iter()
        .map(|candidate| {
            (
                super::selector::edit_distance(&folded, &fold(candidate)),
                candidate,
            )
        })
        .filter(|(edits, candidate)| *edits <= (candidate.len().max(word.len()) / 3).max(1))
        .min_by_key(|(edits, _)| *edits)
        .map(|(_, candidate)| candidate)
}

/// ` Did you mean x?` or nothing.
pub fn hint<'a>(word: &str, accepted: impl IntoIterator<Item = &'a str>) -> String {
    closest(word, accepted).map_or_else(String::new, |near| format!(" Did you mean {near}?"))
}

fn fold(text: &str) -> Vec<char> {
    text.chars()
        .filter(|letter| *letter != '_' && *letter != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

/// Moves `alias` to `native`, or says that the mapping gave both.
pub fn rename(map: &mut Map<String, Value>, alias: &str, native: &str) -> Result<(), String> {
    if let Some(value) = map.remove(alias) {
        if map.contains_key(native) {
            return Err(format!("give {native} or {alias}, not both"));
        }
        map.insert(native.to_owned(), value);
    }
    Ok(())
}

/// The word a step is given, whether written alone (`button: power`) or in its mapping field
/// (`button: {button: power}`).
fn word_mut<'a>(args: &'a mut Value, field: &str) -> Option<&'a mut String> {
    match args {
        Value::String(word) => Some(word),
        Value::Object(map) => match map.get_mut(field) {
            Some(Value::String(word)) => Some(word),
            _ => None,
        },
        _ => None,
    }
}

/// The key names other tools use, as Tether spells them.
fn key_name(name: &str) -> String {
    let lowered = name.to_ascii_lowercase();
    match lowered.strip_prefix("arrow") {
        Some(side @ ("up" | "down" | "left" | "right")) => side.to_owned(),
        _ => name.to_owned(),
    }
}

fn modifier(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "ctrl" => "control".into(),
        "alt" => "option".into(),
        "meta" | "cmd" => "command".into(),
        other => other.to_owned(),
    }
}

/// The step with its camel-case name and options turned into the native ones.
///
/// `name` is already native. Returns the step to run, which differs from the input only for
/// `button: back`, which is the `back` step.
pub fn options(name: &str, mut args: Value) -> Result<(String, Value), String> {
    match name {
        "tap" | "double_tap" | "long_press" | "pinch" => {
            if let Some(map) = args.as_object_mut() {
                rename(map, "on", "target")?;
                rename(map, "durationMs", "duration_ms")?;
            }
        }
        "swipe" => {
            if let Some(map) = args.as_object_mut() {
                rename(map, "durationMs", "duration_ms")?;
            }
        }
        "type" => {
            if let Some(map) = args.as_object_mut() {
                rename(map, "replace", "clear")?;
            }
        }
        "key" => match &mut args {
            Value::String(word) => *word = key_name(word),
            Value::Object(map) => {
                rename(map, "code", "key")?;
                if let Some(Value::String(word)) = map.get_mut("key") {
                    *word = key_name(word);
                }
                if let Some(Value::Array(held)) = map.get_mut("modifiers") {
                    for item in held {
                        if let Value::String(word) = item {
                            *word = modifier(word);
                        }
                    }
                }
            }
            _ => {}
        },
        "button" => {
            let alone = args.is_string() || args.as_object().is_some_and(|map| map.len() == 1);
            if let Some(word) = word_mut(&mut args, "button") {
                match word.to_ascii_lowercase().as_str() {
                    "back" if alone => return Ok(("back".into(), json!({}))),
                    "power" => *word = "lock".into(),
                    "recent_apps" => *word = "app_switcher".into(),
                    _ => {}
                }
            }
        }
        "rotate" => {
            if let Some(word) = word_mut(&mut args, "orientation")
                && word == "landscape"
            {
                *word = "landscape_left".into();
            }
        }
        "fold" => {
            if let Some(word) = word_mut(&mut args, "value") {
                match word.as_str() {
                    "folded" => *word = "closed".into(),
                    "unfolded" => *word = "open".into(),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    Ok((name.to_owned(), args))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_alias_names_a_native_step() {
        for (alias, native) in STEP_ALIASES {
            assert!(STEPS.contains(native), "{alias} -> {native}");
            assert!(!STEPS.contains(alias), "{alias} is also a native name");
        }
    }

    #[test]
    fn the_closest_name_is_offered_only_when_it_is_near() {
        assert_eq!(closest("taap", STEPS.iter().copied()), Some("tap"));
        assert_eq!(
            closest("longpress", STEPS.iter().copied()),
            Some("long_press")
        );
        assert_eq!(closest("zzzzzz", STEPS.iter().copied()), None);
        assert_eq!(
            hint("visble", STEPS.iter().copied()),
            " Did you mean visible?"
        );
    }

    #[test]
    fn both_spellings_of_one_option_are_refused() {
        let mut map = json!({"durationMs": 5, "duration_ms": 6});
        assert!(rename(map.as_object_mut().unwrap(), "durationMs", "duration_ms").is_err());
        let mut map = json!({"durationMs": 5});
        rename(map.as_object_mut().unwrap(), "durationMs", "duration_ms").unwrap();
        assert_eq!(map, json!({"duration_ms": 5}));
    }

    #[test]
    fn buttons_keys_and_postures_map_to_what_the_device_takes() {
        assert_eq!(options("button", json!("power")).unwrap().1, json!("lock"));
        assert_eq!(
            options("button", json!("recent_apps")).unwrap().1,
            json!("app_switcher")
        );
        assert_eq!(
            options("button", json!("back")).unwrap(),
            ("back".into(), json!({}))
        );
        assert_eq!(
            options("button", json!({"button": "back"})).unwrap(),
            ("back".into(), json!({}))
        );
        assert_eq!(
            options("button", json!({"button": "power"})).unwrap().1,
            json!({"button": "lock"})
        );
        assert_eq!(
            options("rotate", json!({"orientation": "landscape"}))
                .unwrap()
                .1,
            json!({"orientation": "landscape_left"})
        );
        assert_eq!(
            options("fold", json!({"value": "unfolded"})).unwrap().1,
            json!({"value": "open"})
        );
        assert_eq!(
            options("rotate", json!("landscape")).unwrap().1,
            json!("landscape_left")
        );
        assert_eq!(options("fold", json!("folded")).unwrap().1, json!("closed"));
        assert_eq!(
            options(
                "key",
                json!({"code":"ArrowLeft","modifiers":["shift","ctrl","meta"]})
            )
            .unwrap()
            .1,
            json!({"key":"left","modifiers":["shift","control","command"]})
        );
    }
}
