//! The preferences tools: `get_user_defaults`, `set_user_default` and `delete_user_default`.
//!
//! They show and change what an installed app has saved in its `UserDefaults` on a simulator, to
//! put the app into a state a setting produces (a feature flag, a stored token, "seen the tour")
//! or to see its first-launch path. None of them asks the user first. They touch the preferences
//! of an app on a test device, the call is the same one the app itself makes, and each result says
//! what the value was before, so a change can be put back. They take the device's turn like the
//! other tools that change app state, so they never overlap with a launch.
//!
//! What an app does with an outside change is up to the app. A simulator app that reads a
//! preference each time it needs it sees the change about a second later; one that read it once at
//! launch keeps what it had until it is launched again. The descriptions and results say so.

use serde_json::{Map, Value, json};

use super::args::Args;
use super::catalog::Tool;
use super::{ToolFailure, ToolOutput};
use crate::device::DeviceSession;
use crate::model::{DeviceDescriptor, DeviceError};
use crate::user_defaults::*;

/// Output longer than this many characters lists each key with its kind instead of every value.
const FULL_OUTPUT_LIMIT: usize = 40_000;

/// With `format: "json"`, a value whose JSON is longer than this many bytes is summarised.
const JSON_VALUE_LIMIT: usize = 64 * 1024;
/// With `format: "json"`, the values given in full stay within this many bytes together; the ones
/// after that are summarised.
const JSON_VALUES_LIMIT: usize = 512 * 1024;
/// With `format: "json"`, preferences past this many bytes are only counted, so that the answer is
/// always whole JSON that a client with a limit of 1 MiB on a reply can take.
const JSON_ANSWER_LIMIT: usize = 768 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum UserDefaultsCall {
    Get {
        bundle_id: String,
        /// `None` reads the app's own domain and its app groups.
        domain: Option<String>,
        key: Option<String>,
        /// Answer in JSON only, for a program to read.
        json: bool,
    },
    Set {
        bundle_id: String,
        /// `None` is the app's own domain.
        domain: Option<String>,
        key: String,
        /// JSON as described in [`crate::user_defaults`], already checked.
        value: Value,
    },
    Delete {
        bundle_id: String,
        domain: Option<String>,
        key: String,
    },
}

// MARK: Catalog entries

impl Tool {
    pub fn is_user_defaults(self) -> bool {
        matches!(
            self,
            Self::GetUserDefaults | Self::SetUserDefault | Self::DeleteUserDefault
        )
    }
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::GetUserDefaults => "get_user_defaults",
        Tool::SetUserDefault => "set_user_default",
        Tool::DeleteUserDefault => "delete_user_default",
        other => unreachable!("{other:?} is not a preferences tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::GetUserDefaults => "Get app preferences",
        Tool::SetUserDefault => "Set app preference",
        Tool::DeleteUserDefault => "Delete app preference",
        other => unreachable!("{other:?} is not a preferences tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::GetUserDefaults => {
            "Read what an installed app has saved in its UserDefaults on a simulator: its own preferences and the app groups it shares preferences with, each key with its value and type (string, integer, real, bool, date, data, array, dictionary). Use it to check what a screen saved, or to see a flag before changing it. Give key to read one preference, and domain to read one domain only (the bundle id for the app's own, or an app group id). Dates read as {\"$date\": \"2024-05-06T07:08:09Z\"} and data as {\"$data\": \"<base64>\"}. This reads the saved files, so a value the running app has changed but not written yet may be missing. The app must be installed."
        }
        Tool::SetUserDefault => {
            "Save one preference of an installed app on a simulator, replacing whatever was under that key whatever its type, to put the app into a state: a feature flag, a stored token, an onboarding flag, a chosen language. value is any JSON: a string, a whole number (integer), a number with a fraction (real, such as 2.0), true or false, an array or an object. Pass type to be exact where JSON is ambiguous: \"date\" with an ISO 8601 string, \"data\" with base64 text, \"real\" for a whole-number value that must be a real. null cannot be saved; use delete_user_default. The result says what the value was before. The app may not notice the change: one that reads the preference each time sees it within a second or two, but one that reads it once at launch keeps its old value until launch_app with terminate_running starts it again, so relaunch it before checking. Writes the app's own domain unless domain names an app group."
        }
        Tool::DeleteUserDefault => {
            "Delete one preference of an installed app on a simulator, so the app finds it unset: to see its first-launch path or its default for a setting. The result says what the value was, so it can be put back with set_user_default, and says when the key was not set. A running app that read the preference earlier keeps its value until launch_app with terminate_running starts it again. Deletes from the app's own domain unless domain names an app group."
        }
        other => unreachable!("{other:?} is not a preferences tool"),
    }
}

fn device_property() -> Value {
    json!({"type": "string", "description": "Device id or name from list_devices. Optional when exactly one device is booted."})
}

fn bundle_property() -> Value {
    json!({"type": "string", "description": "Bundle identifier of the installed app, for example com.example.app. list_apps shows what is installed."})
}

fn domain_property(action: &str) -> Value {
    json!({"type": "string", "description": format!("The preferences domain to {action}: an app group identifier such as group.com.example.app. Leave it out for the app's own preferences. get_user_defaults lists the domains the app has.")})
}

pub fn input_schema(tool: Tool) -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert("device".into(), device_property());
    properties.insert("bundle_id".into(), bundle_property());
    let mut required = vec!["bundle_id"];
    match tool {
        Tool::GetUserDefaults => {
            properties.insert("domain".into(), domain_property("read"));
            properties.insert(
                "key".into(),
                json!({"type": "string", "description": "Read only this preference. Leave it out to read everything the app saved."}),
            );
            properties.insert(
                "format".into(),
                json!({"type": "string", "enum": FORMATS, "description": "\"text\" (the default) or \"json\" for a program: each preference with its key, type and value, a long value summarised instead (read it with key and \"text\")."}),
            );
        }
        Tool::SetUserDefault => {
            required.extend(["key", "value"]);
            properties.insert("domain".into(), domain_property("write to"));
            properties.insert(
                "key".into(),
                json!({"type": "string", "description": "The preference's key, exactly as the app spells it."}),
            );
            properties.insert(
                "value".into(),
                json!({"anyOf": [
                    {"type": "string"}, {"type": "number"}, {"type": "boolean"}, {"type": "object"},
                    {"type": "array", "items": {"anyOf": [
                        {"type": "string"}, {"type": "number"}, {"type": "boolean"}, {"type": "object"},
                        {"type": "array", "items": {"type": "string"}}
                    ]}}
                ], "description": "The new value: a string, a number, true or false, an array or an object. 42 saves an integer and 2.0 a real. For a date or data, give the text and set type. Dates and data inside an array or object are {\"$date\": \"2024-05-06T07:08:09Z\"} and {\"$data\": \"<base64>\"}."}),
            );
            properties.insert(
                "type".into(),
                json!({"type": "string", "description": "What kind of value to save, when the JSON alone does not say: \"date\" for an ISO 8601 string, \"data\" for base64 text, \"real\" for a number that must be a real, \"integer\" for a whole number given as a real. Optional; a value that already is this kind is saved as it is.", "enum": KIND_NAMES}),
            );
        }
        Tool::DeleteUserDefault => {
            required.push("key");
            properties.insert("domain".into(), domain_property("delete from"));
            properties.insert(
                "key".into(),
                json!({"type": "string", "description": "The preference's key, exactly as the app spells it."}),
            );
        }
        other => unreachable!("{other:?} is not a preferences tool"),
    }
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    schema.insert("required".into(), json!(required));
    schema
}

const FORMATS: [&str; 2] = ["text", "json"];

// MARK: Parsing

impl UserDefaultsCall {
    pub fn parse(tool: Tool, args: &Args) -> Result<Self, ToolFailure> {
        let bundle_id = args.required_string("bundle_id")?.trim().to_owned();
        let domain = args
            .string("domain")?
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty());
        Ok(match tool {
            Tool::GetUserDefaults => Self::Get {
                bundle_id,
                domain,
                key: args.non_empty("key")?,
                json: args.choice("format", &FORMATS)? == Some("json"),
            },
            Tool::SetUserDefault => Self::Set {
                bundle_id,
                domain,
                key: args.required_string("key")?,
                value: parse_value(args)?,
            },
            Tool::DeleteUserDefault => Self::Delete {
                bundle_id,
                domain,
                key: args.required_string("key")?,
            },
            other => unreachable!("{other:?} is not a preferences tool"),
        })
    }

    /// Whether the call saves a value under a key that looks like it holds a secret. The summary
    /// never shows a value, and the activity list shows no failure details for such a call, since
    /// a failure can repeat the value.
    pub fn carries_secret(&self) -> bool {
        matches!(self, Self::Set { key, .. } if looks_secret(key))
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        match self {
            Self::Get {
                bundle_id,
                key: Some(key),
                ..
            } => format!("Read {key} of {bundle_id}"),
            Self::Get { bundle_id, .. } => format!("Read the preferences of {bundle_id}"),
            Self::Set { bundle_id, key, .. } => format!("Save {key} in {bundle_id}"),
            Self::Delete { bundle_id, key, .. } => format!("Delete {key} from {bundle_id}"),
        }
    }
}

/// Words in a key that say its value is a secret. Leaning to match too much: a key that only
/// looks secret merely loses its failure details in the activity list.
const SECRET_WORDS: [&str; 14] = [
    "password",
    "passcode",
    "passwd",
    "pwd",
    "secret",
    "token",
    "apikey",
    "credential",
    "auth",
    "cookie",
    "private",
    "bearer",
    "signature",
    "otp",
];

/// Whether a preference key looks like it holds a secret ("authToken", "api_key", "user-password").
pub fn looks_secret(key: &str) -> bool {
    let squeezed: String = key
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    SECRET_WORDS.iter().any(|word| squeezed.contains(word))
}

/// `value` as the kind `type` names, then checked. Models send an array or an object as text,
/// and a number or a flag as text, so text is read as the kind asked for when it is one.
fn parse_value(args: &Args) -> Result<Value, ToolFailure> {
    let Some(given) = args.value("value") else {
        return Err(ToolFailure::Invalid(format!(
            "{}: \"value\" is required. null cannot be saved; use delete_user_default to remove a key.",
            args.tool
        )));
    };
    let kind = args.choice("type", &KIND_NAMES)?;
    let mut value = given.clone();
    if let (Some(kind), Value::String(text)) = (kind, given) {
        value = match kind {
            "array" | "dictionary" => serde_json::from_str::<Value>(text).map_err(|_| {
                args.invalid(
                    "value",
                    &format!("{} {kind} (JSON), not text that is not JSON", article(kind)),
                )
            })?,
            "bool" => match text.trim().to_ascii_lowercase().as_str() {
                "true" | "yes" => Value::Bool(true),
                "false" | "no" => Value::Bool(false),
                _ => return Err(args.invalid("value", "true or false")),
            },
            "integer" => text
                .trim()
                .parse::<i64>()
                .map(Into::into)
                .map_err(|_| args.invalid("value", "a whole number"))?,
            "real" => text
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .ok_or_else(|| args.invalid("value", "a number"))?,
            _ => value,
        };
    }
    if let Some(kind) = kind {
        value = coerce(value, kind).map_err(|problem| {
            ToolFailure::Invalid(format!(
                "{}: \"value\" does not fit \"type\": {problem}.",
                args.tool
            ))
        })?;
    }
    check_value(&value)
        .map_err(|problem| ToolFailure::Invalid(format!("{}: {problem}", args.tool)))?;
    Ok(value)
}

fn article(word: &str) -> &'static str {
    if word.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    }
}

// MARK: Running

fn device_failure(error: DeviceError, device: &DeviceDescriptor) -> ToolFailure {
    match error {
        DeviceError::Unsupported(_) => ToolFailure::Failed(format!(
            "An app's preferences can be read and changed on simulators only, and {} does not support it.",
            device.name
        )),
        other => ToolFailure::from(other),
    }
}

/// How the domain is named in a sentence.
fn domain_phrase(contents: &DomainContents) -> String {
    match contents.domain.kind {
        DomainKind::App => format!("the app's own preferences ({})", contents.domain.name),
        DomainKind::AppGroup => format!("the app group {}", contents.domain.name),
    }
}

const RELAUNCH_NOTE: &str = "A running app may not notice: one that reads this preference each time sees it within a second or two, but one that read it at launch keeps its old value until launch_app with terminate_running starts it again.";

pub async fn run(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    call: &UserDefaultsCall,
    executor: &super::exec::Executor<'_>,
) -> Result<ToolOutput, ToolFailure> {
    let fail = |error| device_failure(error, device);
    let name = &device.name;
    match call {
        UserDefaultsCall::Get {
            bundle_id,
            domain,
            key,
            json,
        } => {
            let mut contents = session
                .user_defaults(bundle_id, domain.as_deref())
                .await
                .map_err(fail)?;
            if let Some(key) = key {
                contents = contents.iter().map(|c| c.only(key)).collect();
                if !json && contents.iter().all(|c| c.entries.is_empty()) {
                    let looked = contents
                        .iter()
                        .map(|c| c.domain.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Ok(ToolOutput::text(format!(
                        "{bundle_id} on {name} has no preference \"{key}\" (looked in {looked}). Leave key out to see everything it saved."
                    )));
                }
            }
            Ok(ToolOutput::text(if *json {
                render_json(&contents)
            } else {
                render(bundle_id, name, &contents)
            }))
        }
        UserDefaultsCall::Set {
            bundle_id,
            domain,
            key,
            value,
        } => {
            // What it was, for the answer; the write does not depend on it.
            let before = previous(session, bundle_id, domain.as_deref(), key).await;
            executor.before_input(&device.id).await?;
            session
                .set_user_default(bundle_id, domain.as_deref(), key, value)
                .await
                .map_err(fail)?;
            executor
                .report
                .sent_once("Saved the app preference.".into());
            let where_ = before
                .as_ref()
                .map(|(contents, _)| domain_phrase(contents))
                .or_else(|| domain.as_ref().map(|d| format!("the app group {d}")))
                .unwrap_or_else(|| "the app's own preferences".into());
            let was = match before.and_then(|(_, value)| value) {
                Some(old) => format!("It was {} ({}).", brief(&old, 300), kind_of(&old)),
                None => "It was not set.".into(),
            };
            Ok(ToolOutput::text(format!(
                "Saved {key} = {} ({}) in {where_} of {bundle_id} on {name}. {was} {RELAUNCH_NOTE}",
                brief(value, 300),
                kind_of(value)
            )))
        }
        UserDefaultsCall::Delete {
            bundle_id,
            domain,
            key,
        } => {
            let before = previous(session, bundle_id, domain.as_deref(), key).await;
            executor.before_input(&device.id).await?;
            let existed = session
                .remove_user_default(bundle_id, domain.as_deref(), key)
                .await
                .map_err(fail)?;
            let where_ = before
                .as_ref()
                .map(|(contents, _)| domain_phrase(contents))
                .or_else(|| domain.as_ref().map(|d| format!("the app group {d}")))
                .unwrap_or_else(|| "the app's own preferences".into());
            if !existed {
                return Ok(ToolOutput::text(format!(
                    "{key} was not set in {where_} of {bundle_id} on {name}, so there was nothing to delete."
                )));
            }
            executor
                .report
                .sent_once("Deleted the app preference.".into());
            let was = match before.and_then(|(_, value)| value) {
                Some(old) => format!(
                    "It was {} ({}); set_user_default puts it back.",
                    brief(&old, 300),
                    kind_of(&old)
                ),
                None => String::new(),
            };
            Ok(ToolOutput::text(format!(
                "Deleted {key} from {where_} of {bundle_id} on {name}. {was} A running app that read it earlier keeps its value until launch_app with terminate_running starts it again."
            )))
        }
    }
}

/// The domain a change goes to and the value `key` has there now. Nothing when it cannot be
/// read: the change itself then reports why.
async fn previous(
    session: &dyn DeviceSession,
    bundle_id: &str,
    domain: Option<&str>,
    key: &str,
) -> Option<(DomainContents, Option<Value>)> {
    let all = session.user_defaults(bundle_id, domain).await.ok()?;
    let contents = all.into_iter().next()?;
    let value = contents.entries.get(key).cloned();
    Some((contents, value))
}

/// The answer to `get_user_defaults`: a sentence and the preferences as JSON, or, when there are
/// too many to read at once, each key with its kind.
fn render(bundle_id: &str, device: &str, contents: &[DomainContents]) -> String {
    let count: usize = contents.iter().map(|c| c.entries.len()).sum();
    let full = json!({"domains": contents.iter().map(|c| json!({
        "domain": c.domain.name,
        "kind": c.domain.kind.as_str(),
        "values": c.entries,
    })).collect::<Vec<_>>()});
    let text = serde_json::to_string_pretty(&full).unwrap_or_default();
    let header = format!(
        "{bundle_id} on {device} has {count} saved preference{} in {} domain{}.",
        if count == 1 { "" } else { "s" },
        contents.len(),
        if contents.len() == 1 { "" } else { "s" }
    );
    if text.chars().count() <= FULL_OUTPUT_LIMIT {
        return format!("{header}\n{text}");
    }
    let mut lines = vec![format!(
        "{header} That is too much to show at once, so each key is listed with its kind and the start of its value. Call again with key to read one in full."
    )];
    for c in contents {
        lines.push(format!("{} ({}):", c.domain.name, c.domain.kind.as_str()));
        for (key, value) in &c.entries {
            lines.push(format!("  {key} [{}] {}", kind_of(value), brief(value, 80)));
        }
    }
    lines.join("\n")
}

/// The answer in JSON: the domains with their preferences, and how many were left out when there
/// are more than an answer holds.
fn render_json(contents: &[DomainContents]) -> String {
    let mut values_used = 0;
    let mut used = 0;
    let mut left_out = 0;
    let mut domains = Vec::new();
    for c in contents {
        let mut entries = Vec::new();
        for (key, value) in &c.entries {
            let length = value.to_string().len();
            let fits = length <= JSON_VALUE_LIMIT && values_used + length <= JSON_VALUES_LIMIT;
            let entry = if fits {
                json!({"key": key, "type": kind_of(value), "value": exact(value)})
            } else {
                json!({"key": key, "type": kind_of(value), "omitted": true, "summary": brief(value, 120)})
            };
            let size = entry.to_string().len();
            if used + size > JSON_ANSWER_LIMIT {
                left_out += 1;
                continue;
            }
            used += size;
            if fits {
                values_used += length;
            }
            entries.push(entry);
        }
        domains.push(json!({
            "domain": c.domain.name,
            "kind": c.domain.kind.as_str(),
            "entries": entries,
        }));
    }
    json!({"domains": domains, "left_out": left_out}).to_string()
}

/// `value`, with a whole number too large for a double given as text so no reader rounds it.
fn exact(value: &Value) -> Value {
    const LARGEST: u64 = 1 << 53;
    let large = value.as_i64().is_some_and(|n| n.unsigned_abs() > LARGEST)
        || value.as_u64().is_some_and(|n| n > LARGEST);
    if large {
        Value::String(value.to_string())
    } else {
        value.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use crate::tools::call::{ParsedCall, ToolCall};

    fn parse(tool: &str, args: Value) -> Result<ToolCall, String> {
        ParsedCall::parse(
            Tool::from_name(tool).unwrap(),
            args.as_object().unwrap(),
            Path::new("/Users/test"),
        )
        .map(|parsed| parsed.call)
        .map_err(|e| e.to_string())
    }

    fn call(tool: &str, args: Value) -> Result<UserDefaultsCall, String> {
        match parse(tool, args)? {
            ToolCall::UserDefaults(call) => Ok(call),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_read_names_the_app_and_may_narrow_to_a_domain_and_a_key() {
        assert_eq!(
            call("get_user_defaults", json!({"bundle_id": " com.x "})).unwrap(),
            UserDefaultsCall::Get {
                bundle_id: "com.x".into(),
                domain: None,
                key: None,
                json: false
            }
        );
        assert_eq!(
            call(
                "get_user_defaults",
                json!({"bundle_id": "com.x", "domain": "group.x", "key": "flag", "format": "json"})
            )
            .unwrap(),
            UserDefaultsCall::Get {
                bundle_id: "com.x".into(),
                domain: Some("group.x".into()),
                key: Some("flag".into()),
                json: true
            }
        );
        assert!(
            call("get_user_defaults", json!({}))
                .unwrap_err()
                .contains("bundle_id")
        );
    }

    fn set_value(args: Value) -> Result<Value, String> {
        match call("set_user_default", args)? {
            UserDefaultsCall::Set { value, .. } => Ok(value),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_write_keeps_the_type_json_gives_the_value() {
        let with = |value: Value| json!({"bundle_id": "com.x", "key": "k", "value": value});
        assert_eq!(set_value(with(json!("text"))).unwrap(), json!("text"));
        assert_eq!(kind_of(&set_value(with(json!(2))).unwrap()), "integer");
        let real: Value =
            serde_json::from_str(r#"{"bundle_id":"com.x","key":"k","value":2.0}"#).unwrap();
        assert_eq!(kind_of(&set_value(real).unwrap()), "real");
        assert_eq!(set_value(with(json!(true))).unwrap(), json!(true));
        assert_eq!(
            set_value(with(json!({"a": [1, {"$data": "SGk="}]}))).unwrap(),
            json!({"a": [1, {"$data": "SGk="}]})
        );
    }

    #[test]
    fn a_type_settles_what_json_leaves_open() {
        let typed = |value: Value, kind: &str| {
            set_value(json!({"bundle_id": "com.x", "key": "k", "value": value, "type": kind}))
        };
        assert_eq!(
            typed(json!("2024-05-06T07:08:09Z"), "date").unwrap(),
            json!({"$date": "2024-05-06T07:08:09Z"})
        );
        assert_eq!(
            typed(json!("SGk="), "data").unwrap(),
            json!({"$data": "SGk="})
        );
        assert_eq!(kind_of(&typed(json!(3), "real").unwrap()), "real");
        // Text a model sent for a list, an object, a flag or a number.
        assert_eq!(typed(json!("[1, 2]"), "array").unwrap(), json!([1, 2]));
        assert_eq!(
            typed(json!("{\"a\": 1}"), "dictionary").unwrap(),
            json!({"a": 1})
        );
        assert_eq!(typed(json!("YES"), "bool").unwrap(), json!(true));
        assert_eq!(typed(json!(" 42 "), "integer").unwrap(), json!(42));
        assert_eq!(kind_of(&typed(json!("7"), "real").unwrap()), "real");
        // A date that is not one, text that is not JSON, a value of the wrong kind.
        assert!(
            typed(json!("yesterday"), "date")
                .unwrap_err()
                .contains("ISO 8601")
        );
        assert!(
            typed(json!("not json"), "array")
                .unwrap_err()
                .contains("JSON")
        );
        assert!(
            typed(json!(true), "integer")
                .unwrap_err()
                .contains("a bool, not an integer")
        );
        assert!(typed(json!(1), "colour").unwrap_err().contains("one of"));
    }

    #[test]
    fn null_and_a_missing_value_are_refused_with_the_way_out() {
        let missing = call(
            "set_user_default",
            json!({"bundle_id": "com.x", "key": "k"}),
        )
        .unwrap_err();
        assert!(missing.contains("delete_user_default"), "{missing}");
        let null = call(
            "set_user_default",
            json!({"bundle_id": "com.x", "key": "k", "value": null}),
        )
        .unwrap_err();
        assert!(null.contains("delete_user_default"), "{null}");
        let nested = call(
            "set_user_default",
            json!({"bundle_id": "com.x", "key": "k", "value": {"a": [null]}}),
        )
        .unwrap_err();
        assert!(nested.contains("\"a[0]\""), "{nested}");
        assert!(
            call(
                "set_user_default",
                json!({"bundle_id": "com.x", "value": 1})
            )
            .unwrap_err()
            .contains("key")
        );
        assert!(
            call("delete_user_default", json!({"bundle_id": "com.x"}))
                .unwrap_err()
                .contains("key")
        );
    }

    #[test]
    fn the_activity_lines_name_the_app_and_the_key() {
        let summary = |tool: &str, args: Value| parse(tool, args).unwrap().summary();
        assert_eq!(
            summary("get_user_defaults", json!({"bundle_id": "com.x"})),
            "Read the preferences of com.x"
        );
        assert_eq!(
            summary(
                "get_user_defaults",
                json!({"bundle_id": "com.x", "key": "flag"})
            ),
            "Read flag of com.x"
        );
        assert_eq!(
            summary(
                "set_user_default",
                json!({"bundle_id": "com.x", "key": "flag", "value": true})
            ),
            "Save flag in com.x"
        );
        assert_eq!(
            summary(
                "delete_user_default",
                json!({"bundle_id": "com.x", "key": "flag"})
            ),
            "Delete flag from com.x"
        );
    }

    #[test]
    fn a_long_answer_lists_keys_instead_of_every_value() {
        let mut entries = Map::new();
        for index in 0..400 {
            entries.insert(format!("key{index:03}"), json!("x".repeat(200)));
        }
        let contents = [DomainContents {
            domain: DefaultsDomain {
                name: "com.x".into(),
                kind: DomainKind::App,
            },
            entries,
        }];
        let text = render("com.x", "Phone", &contents);
        assert!(text.contains("400 saved preferences in 1 domain."));
        assert!(text.contains("Call again with key"));
        assert!(text.contains("key000 [string]"));
        assert!(text.chars().count() < 60_000);
        let small = render("com.x", "Phone", &[]);
        assert!(small.contains("0 saved preferences in 0 domains."));
    }

    fn domain_of(entries: Map<String, Value>) -> [DomainContents; 1] {
        [DomainContents {
            domain: DefaultsDomain {
                name: "com.x".into(),
                kind: DomainKind::App,
            },
            entries,
        }]
    }

    #[test]
    fn json_gives_each_preference_its_type_and_value() {
        let mut entries = Map::new();
        entries.insert("count".into(), json!(3));
        entries.insert("huge".into(), json!(9_007_199_254_740_993_i64));
        entries.insert("when".into(), json!({"$date": "2024-05-06T07:08:09Z"}));
        let answer: Value = serde_json::from_str(&render_json(&domain_of(entries))).unwrap();
        assert_eq!(answer["left_out"], 0);
        assert_eq!(answer["domains"][0]["kind"], "app");
        assert_eq!(
            answer["domains"][0]["entries"],
            json!([
                {"key": "count", "type": "integer", "value": 3},
                {"key": "huge", "type": "integer", "value": "9007199254740993"},
                {"key": "when", "type": "date", "value": {"$date": "2024-05-06T07:08:09Z"}},
            ])
        );
    }

    #[test]
    fn json_stays_whole_and_within_its_limit_whatever_the_app_saved() {
        // One value too long on its own, then more long values than an answer holds.
        let mut entries = Map::new();
        entries.insert("a".into(), json!("x".repeat(JSON_VALUE_LIMIT)));
        for index in 0..20 {
            entries.insert(format!("b{index:02}"), json!("y".repeat(60_000)));
        }
        let text = render_json(&domain_of(entries));
        assert!(text.len() < 1 << 20, "{}", text.len());
        let answer: Value = serde_json::from_str(&text).unwrap();
        let listed = answer["domains"][0]["entries"].as_array().unwrap();
        assert_eq!(listed.len(), 21);
        assert_eq!(listed[0]["omitted"], true);
        assert!(listed[0].get("value").is_none());
        assert!(listed[1].get("value").is_some());
        assert_eq!(listed[20]["omitted"], true);

        // Far more keys than an answer holds.
        let mut many = Map::new();
        for index in 0..20_000 {
            many.insert(format!("key{index:05}"), json!("z".repeat(100)));
        }
        let text = render_json(&domain_of(many));
        assert!(text.len() < 1 << 20, "{}", text.len());
        let answer: Value = serde_json::from_str(&text).unwrap();
        let listed = answer["domains"][0]["entries"].as_array().unwrap().len();
        assert_eq!(
            listed + answer["left_out"].as_u64().unwrap() as usize,
            20_000
        );
    }
}
