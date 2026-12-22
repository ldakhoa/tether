//! The launch settings a file lists per app, with the rules both readers hold them to: a flow
//! run's `launch-defaults.yaml` and a hub's `launch-defaults.json`. Both map an app identifier to
//! `arguments`, `environment` and `environment_from`.
//!
//! The rules are those of a `launch_app` call on a Mac. This crate cannot depend on the Mac's
//! tools, so they are written out here; a test in the Fleet client, which has both, compares
//! the two.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::agent::exact_app_id;

/// The largest file that is read.
pub const MAX_FILE: u64 = 64 * 1024;
/// The most apps one file lists.
pub const MAX_APPS: usize = 64;
/// The most environment variables one app gets.
pub const MAX_VARIABLES: usize = 32;
/// The bytes the named arguments of one launch may take.
const MAX_ARGUMENT_BYTES: usize = 64 * 1024;

/// How the sentence a hub adds to the answer of a launch begins, so that a client can tell that
/// the hub's defaults applied to it.
pub const NOTE: &str = "Launch defaults from the hub";

/// The line of a launch's answer in which the hub names what it added, or says that it added
/// nothing.
pub fn note_in(answer: &str) -> Option<&str> {
    answer.lines().find(|line| line.starts_with(NOTE))
}

/// Whether that line says that the app got variables of the hub. Its first sentence names them
/// after the word `variables` and a space. The name of a launch argument is followed by a comma, a
/// semicolon or a period, so an argument called `variables` does not count.
pub fn names_variables(note: &str) -> bool {
    (note.split(". ").next()).is_some_and(|names| names.contains("variables "))
}

/// What one app gets.
#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub arguments: Map<String, Value>,
    pub environment: Map<String, Value>,
    /// The app's variable name, and the name of the reader's variable its value comes from.
    pub environment_from: Vec<(String, String)>,
}

/// `environment_from` as a file writes it: a list of names the app and the reader share, or a
/// mapping from the app's name to the reader's name.
#[derive(Deserialize)]
#[serde(untagged)]
enum Sources {
    Same(Vec<String>),
    Renamed(BTreeMap<String, String>),
}

/// The sentence for a file of the wrong shape. It says where, never what was there: a value may
/// be a secret.
pub fn shape(at: &str, example: &str) -> String {
    format!(
        "{at}. The file maps an app identifier to arguments, environment and environment_from, \
         for example: {example}"
    )
}

/// Reads the apps of a file that was parsed to `listed`, and checks them. `example` shows the
/// reader's format in a refusal. `reserved` says why a variable of the reader must never be given
/// to an app, as the end of a sentence that starts with its name. No refusal repeats a value.
pub fn parse(
    listed: Value,
    example: &str,
    reserved: impl Fn(&str) -> Option<&'static str>,
) -> Result<BTreeMap<String, App>, String> {
    let Value::Object(listed) = listed else {
        return Err(shape("not a mapping", example));
    };
    if listed.len() > MAX_APPS {
        return Err(format!("the file lists more than {MAX_APPS} apps"));
    }
    let mut apps = BTreeMap::new();
    for (id, fields) in listed {
        let Value::Object(fields) = fields else {
            return Err(shape(&format!("{id} needs a mapping"), example));
        };
        let mut arguments = Map::new();
        let mut environment = Map::new();
        let mut sources = Sources::Same(Vec::new());
        for (field, value) in fields {
            let wrong = || shape(&format!("{id}: {field} has the wrong shape"), example);
            match (field.as_str(), value) {
                ("arguments", Value::Object(map)) => arguments = map,
                ("environment", Value::Object(map)) => environment = map,
                ("environment_from", value) => {
                    sources = serde_json::from_value(value).map_err(|_| wrong())?;
                }
                ("arguments" | "environment", _) => return Err(wrong()),
                _ => {
                    return Err(shape(&format!("{id}: unknown setting {field}"), example));
                }
            }
        }
        let environment_from: Vec<(String, String)> = match sources {
            Sources::Same(names) => names.into_iter().map(|name| (name.clone(), name)).collect(),
            Sources::Renamed(map) => map.into_iter().collect(),
        };
        if environment.len() + environment_from.len() > MAX_VARIABLES {
            return Err(format!(
                "{id}: at most {MAX_VARIABLES} environment variables"
            ));
        }
        for (name, source) in &environment_from {
            if environment.contains_key(name) {
                return Err(format!(
                    "{id}: give {name} in environment or in environment_from, not both"
                ));
            }
            variable_name(source).map_err(|error| format!("{id}: {error}"))?;
            if let Some(reason) = reserved(source) {
                return Err(format!("{id}: {source} {reason}"));
            }
        }
        if !exact_app_id(&id) {
            return Err("each key needs an exact bundle ID or package name".into());
        }
        let names = (environment.keys()).chain(environment_from.iter().map(|(name, _)| name));
        for name in names {
            app_variable(name).map_err(|error| format!("{id}: {error}"))?;
        }
        let plain = |value: &Value| match value {
            Value::String(text) => !text.contains('\0'),
            Value::Number(_) | Value::Bool(_) => true,
            _ => false,
        };
        if !environment.values().all(plain) {
            return Err(format!(
                "{id}: environment takes text, numbers, true or false"
            ));
        }
        if !arguments_fit(&arguments) {
            return Err(format!(
                "{id}: arguments takes named strings, integers, booleans or nonempty string \
                 lists, with keys without leading dashes"
            ));
        }
        apps.insert(
            id,
            App {
                arguments,
                environment,
                environment_from,
            },
        );
    }
    Ok(apps)
}

fn variable_name(name: &str) -> Result<(), &'static str> {
    let fits = !name.is_empty()
        && name.bytes().enumerate().all(|(index, byte)| {
            byte.is_ascii_alphabetic() || byte == b'_' || (index > 0 && byte.is_ascii_digit())
        });
    if fits {
        Ok(())
    } else {
        Err(
            "variable and secret names must be letters, digits or underscores, not starting with a digit",
        )
    }
}

/// A name a launch may set in the app.
fn app_variable(name: &str) -> Result<(), String> {
    variable_name(name)?;
    if matches!(name, "HOME" | "PATH" | "TMPDIR" | "CFFIXED_USER_HOME")
        || ["DYLD_", "LD_", "TETHER_", "SIMULATOR_"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
    {
        return Err(format!(
            "launch cannot set the reserved environment variable {name}"
        ));
    }
    Ok(())
}

/// Whether named launch arguments are ones a Mac takes: it sends each as `-name value` on an
/// iPhone or iPad simulator and as an intent extra on Android.
fn arguments_fit(fields: &Map<String, Value>) -> bool {
    let mut size = 0;
    fields.iter().all(|(key, value)| {
        let named = !key.is_empty()
            && !key.starts_with('-')
            && key.len() <= 256
            && (key.bytes()).all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte));
        let length = match value {
            Value::String(text) if !text.contains('\0') => Some(text.len()),
            Value::Bool(_) => Some(value.to_string().len()),
            Value::Number(number) => number.as_i64().map(|number| number.to_string().len()),
            Value::Array(items) if !items.is_empty() => list_length(items),
            _ => None,
        };
        let Some(length) = length.filter(|_| named) else {
            return false;
        };
        size += key.len() + length + 16;
        size <= MAX_ARGUMENT_BYTES
    })
}

/// The longer of the two forms a list of texts is sent in, or nothing for a list a Mac refuses.
fn list_length(items: &[Value]) -> Option<usize> {
    let (mut android, mut apple) = (0, 1);
    for item in items {
        let text = item
            .as_str()
            .filter(|text| !text.contains('\0') && !text.is_empty() && !text.ends_with('\\'))?;
        android += text.len() + text.matches(',').count() + 1;
        let bare =
            (text.bytes()).all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte));
        apple += if bare {
            text.len()
        } else {
            item.to_string().len()
        } + 1;
    }
    Some(usize::max(android - 1, apple))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(listed: Value) -> Result<BTreeMap<String, App>, String> {
        parse(listed, "{}", |name| {
            name.starts_with("KEPT_").then_some("is kept back")
        })
    }

    #[test]
    fn reads_the_three_settings_and_both_forms_of_environment_from() {
        let apps = read(json!({
            "com.example.notes": {
                "arguments": {"mode": "demo", "retries": 2, "flags": ["a", "b,c"], "on": true},
                "environment": {"APP_REGION": "eu", "APP_PORT": 8080},
                "environment_from": ["APP_TOKEN"],
            },
            "com.example.other": {"environment_from": {"APP_TOKEN": "STAGING_TOKEN"}},
        }))
        .unwrap();
        assert_eq!(
            apps["com.example.notes"].environment_from,
            [("APP_TOKEN".into(), "APP_TOKEN".into())]
        );
        assert_eq!(
            apps["com.example.other"].environment_from,
            [("APP_TOKEN".into(), "STAGING_TOKEN".into())]
        );
        assert_eq!(apps["com.example.notes"].arguments["retries"], 2);
        assert!(read(json!({})).unwrap().is_empty());
    }

    #[test]
    fn refuses_what_a_launch_refuses_and_never_repeats_a_value() {
        let secret = "made-up-secret-value";
        for (listed, wants) in [
            (json!([secret]), "maps an app identifier"),
            (json!({"com.example.a": secret}), "needs a mapping"),
            (
                json!({"com.example.a": {"environment": secret}}),
                "wrong shape",
            ),
            (
                json!({"com.example.a": {"environment_from": {"APP_A": [secret]}}}),
                "wrong shape",
            ),
            (
                json!({"com.example.a": {"colour": secret}}),
                "unknown setting",
            ),
            (json!({"not an app": {}}), "exact bundle ID"),
            (
                json!({"com.example.a": {"environment": {"HOME": secret}}}),
                "reserved",
            ),
            (
                json!({"com.example.a": {"environment": {"TETHER_HUB_TOKEN": secret}}}),
                "reserved",
            ),
            (
                json!({"com.example.a": {"environment": {"APP A": secret}}}),
                "names must be",
            ),
            (
                json!({"com.example.a": {"environment": {"APP_A": [secret]}}}),
                "environment takes",
            ),
            (
                json!({"com.example.a": {"environment": {"APP_A": "a\0b"}}}),
                "environment takes",
            ),
            (
                json!({"com.example.a": {"environment_from": {"APP_A": "KEPT_A"}}}),
                "is kept back",
            ),
            (
                json!({"com.example.a": {"environment": {"APP_A": secret},
                    "environment_from": ["APP_A"]}}),
                "not both",
            ),
            (
                json!({"com.example.a": {"arguments": {"-mode": secret}}}),
                "arguments takes",
            ),
            (
                json!({"com.example.a": {"arguments": {"list": []}}}),
                "arguments takes",
            ),
            (
                json!({"com.example.a": {"arguments": {"ratio": 1.5}}}),
                "arguments takes",
            ),
        ] {
            let error = read(listed.clone()).unwrap_err();
            assert!(error.contains(wants), "{listed}: {error}");
            assert!(!error.contains(secret), "{error}");
        }
    }

    #[test]
    fn a_note_tells_variables_from_arguments_and_from_variables_a_device_went_without() {
        let answer = format!("Launched com.example.a.\n{NOTE}: arguments mode; variables APP_A.");
        let note = note_in(&answer).unwrap();
        assert!(note.starts_with(NOTE) && names_variables(note));
        assert!(names_variables(&format!(
            "{NOTE} were part of this launch: variables APP_A, APP_B."
        )));
        for note in [
            format!("{NOTE}: arguments mode."),
            format!("{NOTE}: arguments variables, mode."),
            format!("{NOTE}: arguments mode, variables."),
            format!("{NOTE} were left out: this Mac is too old to take them."),
            format!(
                "{NOTE}: none added. com.example.a started without APP_A: launch variables work \
                 on an iOS simulator only."
            ),
            format!(
                "{NOTE}: arguments mode. com.example.a started without APP_A: launch variables \
                 work on an iOS simulator only."
            ),
        ] {
            assert!(!names_variables(&note), "{note}");
        }
        assert_eq!(note_in("Launched com.example.a."), None);
    }

    #[test]
    fn a_file_has_a_limit_of_apps_and_of_variables_for_each() {
        let apps: Map<String, Value> = (0..=MAX_APPS)
            .map(|index| (format!("com.example.a{index}"), json!({})))
            .collect();
        assert!(read(Value::Object(apps)).unwrap_err().contains("64 apps"));
        let names: Map<String, Value> = (0..=MAX_VARIABLES)
            .map(|index| (format!("APP_V{index}"), json!("x")))
            .collect();
        let error = read(json!({"com.example.a": {"environment": names}})).unwrap_err();
        assert!(error.contains("at most 32"), "{error}");
    }
}
