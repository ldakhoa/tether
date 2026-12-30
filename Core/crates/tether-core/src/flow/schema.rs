//! The JSON Schema of a step, built from the same names the parser accepts.
//!
//! `tether flow schema` prints it. Every step name in [`alias::STEPS`] needs an entry in
//! [`ENTRIES`], and every entry needs an example the real parser accepts; the tests fail when a
//! step is added to one and not the other. [`Step::parse`] refuses a name that is not in
//! [`alias::STEPS`], so a new step cannot work without being listed here.
//!
//! The schema closes every object, so an editor flags a misspelt option, and it allows `expect`
//! and `viewport` only beside the steps the parser allows them beside. [`conforms`] checks a value
//! against it for the tests, with the few keywords the schema uses.

use super::alias::STEP_ALIASES;
use crate::tools::Tool;
use serde_json::{Map, Value, json};

/// How a step may be written besides its mapping form.
#[derive(Clone, Copy, PartialEq)]
pub enum Form {
    /// Only a mapping, `name: value`.
    Mapping,
    /// A mapping, or the bare word (`back`).
    OrWord,
    /// Only the bare word (`ime_action`).
    Word,
}

pub struct Entry {
    pub name: &'static str,
    pub form: Form,
    /// What follows `name:`, as a JSON Schema.
    value: fn() -> Value,
    /// A step the parser accepts, as JSON, for the tests and for people reading the schema.
    pub example: &'static str,
}

fn selector_keys() -> Map<String, Value> {
    let Value::Object(keys) = json!({
        "id": {"type": "string", "description": "The accessibility identifier."},
        "label": {"type": "string"},
        "text": {"type": "string", "description": "Another spelling of label."},
        "role": {"type": "string"},
        "index": {"type": "integer", "minimum": 0},
        "exact": {"type": "boolean"},
        "within": {
            "type": "number", "minimum": 0.001, "maximum": 600,
            "description": "Seconds to wait, 0.001 to 600."
        },
        "timeout": {
            "type": "number", "minimum": 0.001, "maximum": 600,
            "description": "Another spelling of within."
        }
    }) else {
        unreachable!()
    };
    keys
}

/// One of these keys, at least, says which element is meant.
fn names_an_element(more: &[&str]) -> Value {
    ["id", "label", "text", "role"]
        .iter()
        .chain(more)
        .map(|key| json!({"required": [key]}))
        .collect()
}

/// Two spellings of one thing, which the parser refuses to have together.
const SELECTOR_SPELLINGS: [(&str, &str); 2] = [("label", "text"), ("within", "timeout")];

/// `schema`, a mapping, refusing both spellings of any of `pairs`.
fn one_spelling(mut schema: Value, pairs: &[(&str, &str)]) -> Value {
    let both: Vec<Value> = pairs
        .iter()
        .map(|(first, second)| json!({"required": [first, second]}))
        .collect();
    schema["not"] = json!({"anyOf": both});
    schema
}

fn selector_object() -> Value {
    one_spelling(
        json!({
            "type": "object", "additionalProperties": false, "properties": selector_keys(),
            "anyOf": names_an_element(&[])
        }),
        &SELECTOR_SPELLINGS,
    )
}

fn selector() -> Value {
    json!({
        "description": "A word is the visible label, or a mapping.",
        "oneOf": [{"type": "string"}, selector_object()]
    })
}

fn visible() -> Value {
    let mut object = selector_object();
    object["properties"]["checked"] = json!({
        "type": "boolean",
        "description": "Require one visible control with this checked state on two consecutive reads."
    });
    json!({"oneOf": [{"type": "string"}, object]})
}

fn place() -> Value {
    json!({
        "type": "array", "minItems": 2, "maxItems": 2,
        "items": {"type": "number", "minimum": 0, "maximum": 1}
    })
}

/// The touch tool a step name stands for.
fn touch_tool(name: &str) -> Option<Tool> {
    match name {
        "tap" => Some(Tool::Tap),
        "double_tap" => Some(Tool::DoubleTap),
        "long_press" => Some(Tool::LongPress),
        "pinch" => Some(Tool::Pinch),
        _ => None,
    }
}

/// The options a touch tool takes beside its target, with the camel-case spelling of each.
fn touch_options(tool: Tool) -> Map<String, Value> {
    let schema = tool.input_schema();
    let mut options = Map::new();
    for (name, shape) in [
        (
            "at",
            json!({
                "description": "Where inside the element, as fractions of its width and height. \
                                Default [0.5, 0.5].",
                "oneOf": [place()]
            }),
        ),
        (
            "duration_ms",
            json!({"type": "integer", "minimum": 1, "maximum": 60000}),
        ),
        (
            "scale",
            json!({"type": "number", "minimum": 0.1, "maximum": 10, "not":{"const":1}}),
        ),
    ] {
        if schema["properties"].get(name).is_some() {
            options.insert(name.into(), shape.clone());
            if name == "duration_ms" {
                options.insert("durationMs".into(), shape);
            }
        }
    }
    options
}

/// The keys that name an element, and `at` for a tool that takes it.
fn placed_selector(tool: Tool) -> Value {
    let mut properties = selector_keys();
    if let Some(at) = touch_options(tool).remove("at") {
        properties.insert("at".into(), at);
    }
    one_spelling(
        json!({
            "type": "object", "additionalProperties": false, "properties": properties,
            "anyOf": names_an_element(&[])
        }),
        &SELECTOR_SPELLINGS,
    )
}

/// The mapping of a touch step. `point` is the form whose target is a point `[x, y]`.
///
/// The options of a touch sit beside `target`; only `at` may sit beside a selector's own keys.
fn touch_object(tool: Tool, point: bool) -> Value {
    let target = if point {
        place()
    } else {
        json!({"oneOf": [{"type": "string"}, placed_selector(tool)]})
    };
    let mut properties = touch_options(tool);
    if point {
        // A point has no element to have a place inside.
        properties.remove("at");
    }
    properties.insert("target".into(), target.clone());
    properties.insert("on".into(), target);
    let beside_target = one_spelling(
        json!({
            "type": "object", "additionalProperties": false, "properties": properties,
            "anyOf": [{"required": ["target"]}, {"required": ["on"]}]
        }),
        &[("target", "on"), ("duration_ms", "durationMs")],
    );
    if tool == Tool::Pinch {
        // A pinch always needs a scale alongside its target.
        with(beside_target, "required", json!(["scale"]))
    } else if point {
        beside_target
    } else {
        json!({"oneOf": [placed_selector(tool), beside_target]})
    }
}

/// Keywords a step's schema keeps from a tool's own input schema.
const KEPT: [&str; 14] = [
    "type",
    "enum",
    "const",
    "items",
    "minimum",
    "maximum",
    "minItems",
    "maxItems",
    "minProperties",
    "properties",
    "oneOf",
    "anyOf",
    "additionalProperties",
    "description",
];

fn plain(schema: &Value) -> Value {
    match schema {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, _)| KEPT.contains(&key.as_str()) || key.as_str() == "required")
                .map(|(key, value)| {
                    let kept = match key.as_str() {
                        "properties" => Value::Object(
                            value
                                .as_object()
                                .into_iter()
                                .flatten()
                                .map(|(name, shape)| (name.clone(), plain(shape)))
                                .collect(),
                        ),
                        "enum" | "required" => value.clone(),
                        _ => plain(value),
                    };
                    (key.clone(), kept)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(plain).collect()),
        other => other.clone(),
    }
}

/// The arguments of a tool as a closed mapping, without the device the flow chose for itself.
/// `choices` adds spellings of a property's values that a flow also takes.
fn tool(tool: Tool, extra: Value, choices: &[(&str, &[&str])]) -> Value {
    let mut properties = tool
        .input_schema()
        .get("properties")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(name, shape)| (name.clone(), plain(shape)))
                .collect::<Map<_, _>>()
        })
        .unwrap_or_default();
    properties.remove("device");
    if let Some(extra) = extra.as_object() {
        properties.extend(extra.clone());
    }
    for (name, more) in choices {
        if let Some(list) = properties
            .get_mut(*name)
            .and_then(|shape| shape.get_mut("enum"))
            .and_then(Value::as_array_mut)
        {
            list.extend(more.iter().map(|word| json!(word)));
        }
    }
    json!({"type": "object", "additionalProperties": false, "properties": properties})
}

/// `schema` with one of the rules its mapping form has to meet.
fn with(mut schema: Value, keyword: &str, rule: Value) -> Value {
    schema[keyword] = rule;
    schema
}

fn word_or(tool_schema: Value) -> Value {
    json!({"oneOf": [{"type": "string"}, tool_schema]})
}

pub const ENTRIES: &[Entry] = &[
    Entry {
        name: "tap",
        form: Form::Mapping,
        value: || touch_object(Tool::Tap, false),
        example: r#"{"tap": {"label": "Save", "at": [0.9, 0.5]}}"#,
    },
    Entry {
        name: "double_tap",
        form: Form::Mapping,
        value: || touch_object(Tool::Tap, false),
        example: r#"{"double_tap": "Photo"}"#,
    },
    Entry {
        name: "long_press",
        form: Form::Mapping,
        value: || touch_object(Tool::Tap, false),
        example: r#"{"long_press": {"target": {"label": "Photo"}, "duration_ms": 1500}}"#,
    },
    Entry {
        name: "pinch",
        form: Form::Mapping,
        value: || touch_object(Tool::Tap, false),
        example: r#"{"pinch": {"target": {"label": "Map"}, "scale": 2}}"#,
    },
    Entry {
        name: "swipe",
        form: Form::Mapping,
        value: || {
            one_spelling(
                json!({
                    "type": "object",
                    "required": ["from", "to"],
                    "additionalProperties": false,
                    "properties": {
                        "from": place(), "to": place(),
                        "duration_ms": {"type": "integer", "minimum": 1, "maximum": 60000},
                        "durationMs": {"type": "integer", "minimum": 1, "maximum": 60000}
                    }
                }),
                &[("duration_ms", "durationMs")],
            )
        },
        example: r#"{"swipe": {"from": [0.5, 0.8], "to": [0.5, 0.2]}}"#,
    },
    Entry {
        name: "scroll",
        form: Form::OrWord,
        value: || word_or(tool(Tool::Scroll, json!({"until": selector()}), &[])),
        example: r#"{"scroll": {"direction": "down", "until": "Settings"}}"#,
    },
    Entry {
        name: "turn_on",
        form: Form::Mapping,
        value: selector,
        example: r#"{"turn_on": {"id": "notifications"}}"#,
    },
    Entry {
        name: "turn_off",
        form: Form::Mapping,
        value: selector,
        example: r#"{"turn_off": {"id": "notifications"}}"#,
    },
    Entry {
        name: "visible",
        form: Form::Mapping,
        value: visible,
        example: r#"{"visible": "Saved"}"#,
    },
    Entry {
        name: "absent",
        form: Form::Mapping,
        value: selector,
        example: r#"{"absent": {"label": "Spinner", "within": 5}}"#,
    },
    Entry {
        name: "field_value",
        form: Form::Mapping,
        value: || {
            one_spelling(
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "id": {"type": "string"},
                        "equals": {"type": "string"},
                        "contains": {"type": "string"},
                        "within": {"type": "number", "minimum": 0.001, "maximum": 600},
                        "timeout": {
                            "type": "number", "minimum": 0.001, "maximum": 600,
                            "description": "Another spelling of within."
                        }
                    },
                    "oneOf": [{"required": ["equals"]}, {"required": ["contains"]}]
                }),
                &[("within", "timeout")],
            )
        },
        example: r#"{"field_value": {"id": "amount", "equals": "12.00"}}"#,
    },
    Entry {
        name: "type",
        form: Form::Mapping,
        value: || {
            let typed = with(
                tool(
                    Tool::TypeText,
                    json!({
                        "secret": {"type": "string", "description": "The name of an environment variable read at run time."},
                        "replace": {"type": "boolean", "description": "Another spelling of clear."}
                    }),
                    &[],
                ),
                "oneOf",
                json!([{"required": ["text"]}, {"required": ["secret"]}]),
            );
            word_or(one_spelling(typed, &[("clear", "replace")]))
        },
        example: r#"{"type": "hello"}"#,
    },
    Entry {
        name: "key",
        form: Form::Mapping,
        value: || {
            word_or(one_spelling(
                tool(
                    Tool::PressKey,
                    json!({"code": {"type": "string", "description": "Another spelling of key."}}),
                    &[],
                ),
                &[("key", "code")],
            ))
        },
        example: r#"{"key": "enter"}"#,
    },
    Entry {
        name: "ime_action",
        form: Form::Word,
        value: || json!(false),
        example: r#""ime_action""#,
    },
    Entry {
        name: "button",
        form: Form::Mapping,
        value: || {
            word_or(tool(
                Tool::PressButton,
                json!({}),
                &[("button", &["power", "recent_apps", "back"])],
            ))
        },
        example: r#"{"button": "home"}"#,
    },
    Entry {
        name: "back",
        form: Form::OrWord,
        value: || tool(Tool::GoBack, json!({}), &[]),
        example: r#""back""#,
    },
    Entry {
        name: "settle",
        form: Form::OrWord,
        value: || tool(Tool::Settle, json!({}), &[]),
        example: r#""settle""#,
    },
    Entry {
        name: "wait_for",
        form: Form::Mapping,
        value: || word_or(tool(Tool::WaitFor, json!({}), &[])),
        example: r#"{"wait_for": "Done"}"#,
    },
    Entry {
        name: "rotate",
        form: Form::Mapping,
        value: || {
            word_or(with(
                tool(Tool::Rotate, json!({}), &[("orientation", &["landscape"])]),
                "required",
                json!(["orientation"]),
            ))
        },
        example: r#"{"rotate": "landscape_left"}"#,
    },
    Entry {
        name: "fold",
        form: Form::Mapping,
        value: || json!({"enum": ["open", "closed", "half_open", "folded", "unfolded"]}),
        example: r#"{"fold": "closed"}"#,
    },
    Entry {
        name: "network",
        form: Form::Mapping,
        value: || json!({"enum": ["offline", "online"]}),
        example: r#"{"network": "offline"}"#,
    },
    Entry {
        name: "open_url",
        form: Form::Mapping,
        value: || {
            word_or(with(
                tool(Tool::OpenUrl, json!({}), &[]),
                "required",
                json!(["url"]),
            ))
        },
        example: r#"{"open_url": "example://open"}"#,
    },
    Entry {
        name: "terminate",
        form: Form::Mapping,
        value: || word_or(tool(Tool::TerminateApp, json!({}), &[])),
        example: r#"{"terminate": "com.example.Notes"}"#,
    },
    Entry {
        name: "launch",
        form: Form::OrWord,
        value: || {
            word_or(one_spelling(
                tool(
                    Tool::LaunchApp,
                    json!({"env": {"type": "object", "description": "Another spelling of environment."}}),
                    &[],
                ),
                &[("environment", "env")],
            ))
        },
        example: r#"{"launch": {"bundle_id": "com.example.Notes", "wait_seconds": 60}}"#,
    },
    Entry {
        name: "clear_state",
        form: Form::OrWord,
        value: || json!({"type": "string", "description": "An exact app ID."}),
        example: r#"{"clear_state": "com.example.Notes"}"#,
    },
];

/// The entry of a native step name.
pub fn entry(name: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|entry| entry.name == name)
}

/// A step written under `spelling`, with what may sit beside it. `expect` belongs beside a touch;
/// `viewport` beside a point gesture, which is a swipe or a touch of a point.
fn variant(spelling: &str, value: Value, expect: bool, viewport: bool) -> Value {
    let mut properties = Map::from_iter([(spelling.to_owned(), value)]);
    if expect {
        properties.insert("expect".into(), json!({"$ref": "#/$defs/expect"}));
    }
    if viewport {
        properties.insert("viewport".into(), json!({"$ref": "#/$defs/viewport"}));
    }
    json!({
        "title": spelling,
        "type": "object",
        "required": [spelling],
        "additionalProperties": false,
        "properties": properties
    })
}

fn variants(entry: &Entry, spelling: &str) -> Vec<Value> {
    let mut found = Vec::new();
    if let Some(tool) = touch_tool(entry.name) {
        // A point has no element to ask the screen about, so only it may carry a viewport.
        if tool != Tool::Pinch {
            found.push(variant(spelling, place(), true, true));
        }
        found.push(variant(spelling, touch_object(tool, true), true, true));
        let element = touch_object(tool, false);
        let value = if tool == Tool::Pinch {
            element
        } else {
            word_or(element)
        };
        found.push(variant(spelling, value, true, false));
    } else if entry.form != Form::Word {
        found.push(variant(
            spelling,
            (entry.value)(),
            false,
            entry.name == "swipe",
        ));
    }
    if entry.form != Form::Mapping {
        found.push(json!({"title": spelling, "const": spelling}));
    }
    found
}

fn expected() -> Value {
    one_spelling(
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "id": {"type": "string"},
                "text": {"type": "string"},
                "ignore_numbers": {"type": "boolean"},
                "ignoreNumbers": {"type": "boolean"},
                "role": {"type": "string"},
                "checked": {"type": "boolean"},
                "selected": {"type": "boolean"}
            }
        }),
        &[("ignore_numbers", "ignoreNumbers")],
    )
}

/// The `$defs` and the `step` schema that a document's `steps` list refers to.
pub fn definitions() -> Map<String, Value> {
    let mut one_of = Vec::new();
    for entry in ENTRIES {
        one_of.extend(variants(entry, entry.name));
        for (alias, native) in STEP_ALIASES {
            if *native == entry.name {
                one_of.extend(variants(entry, alias));
            }
        }
    }
    let mut defs = Map::new();
    defs.insert("step".into(), json!({"oneOf": one_of}));
    let mut expect: Vec<Value> = ["visible", "absent", "assertVisible", "assertNotVisible"]
        .iter()
        .map(|name| {
            let value = if matches!(*name, "visible" | "assertVisible") {
                visible()
            } else {
                selector()
            };
            json!({
                "type": "object", "required": [name], "additionalProperties": false,
                "properties": {(*name): value}
            })
        })
        .collect();
    expect.push(json!({
        "type": "object", "minProperties": 1, "additionalProperties": false,
        "properties": {
            "appear": {"type": "array", "maxItems": 64, "items": expected()},
            "gone": {"type": "array", "maxItems": 64, "items": expected()}
        }
    }));
    defs.insert(
        "expect".into(),
        json!({
            "description": "What must appear or disappear after the step: one element that \
                            must be visible or absent, or lists of elements that appear or are \
                            gone.",
            "oneOf": expect
        }),
    );
    defs.insert(
        "viewport".into(),
        json!({
            "description": "[width, height] in points, or a mapping with width and height.",
            "oneOf": [
                {"type": "array", "minItems": 2, "maxItems": 2, "items": {"type": "number"}},
                {
                    "type": "object", "required": ["width", "height"],
                    "additionalProperties": false,
                    "properties": {"width": {"type": "number"}, "height": {"type": "number"}}
                }
            ]
        }),
    );
    defs
}

/// Whether `value` meets `schema`, where `root` holds the `$defs` a `$ref` names. Knows the
/// keywords this schema uses and no others; a keyword it does not know is not checked.
pub fn conforms(root: &Value, schema: &Value, value: &Value) -> Result<(), String> {
    let Value::Object(rules) = schema else {
        return match schema {
            Value::Bool(false) => Err("nothing is allowed here".into()),
            _ => Ok(()),
        };
    };
    if let Some(Value::String(path)) = rules.get("$ref") {
        let name = path
            .strip_prefix("#/$defs/")
            .ok_or("a reference this check cannot follow")?;
        let target = root["$defs"]
            .get(name)
            .ok_or_else(|| format!("no definition {name}"))?;
        return conforms(root, target, value);
    }
    if let Some(kind) = rules.get("type") {
        let kinds: Vec<&str> = match kind {
            Value::String(one) => vec![one],
            Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        let fits = |kind: &&str| match *kind {
            "string" => value.is_string(),
            "number" => value.is_number(),
            "integer" => value.is_i64() || value.is_u64(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            "object" => value.is_object(),
            "array" => value.is_array(),
            _ => false,
        };
        if !kinds.iter().any(fits) {
            return Err(format!("expected {}", kinds.join(" or ")));
        }
    }
    if let Some(expected) = rules.get("const")
        && expected != value
    {
        return Err(format!("expected {expected}"));
    }
    if let Some(Value::Array(choices)) = rules.get("enum")
        && !choices.contains(value)
    {
        return Err("not one of the allowed words".into());
    }
    if let Some(number) = value.as_f64() {
        if rules
            .get("minimum")
            .and_then(Value::as_f64)
            .is_some_and(|min| number < min)
        {
            return Err("below the minimum".into());
        }
        if rules
            .get("maximum")
            .and_then(Value::as_f64)
            .is_some_and(|max| number > max)
        {
            return Err("above the maximum".into());
        }
    }
    if let Some(Value::Array(options)) = rules.get("oneOf") {
        let fits = options
            .iter()
            .filter(|option| conforms(root, option, value).is_ok())
            .count();
        if fits != 1 {
            return Err(format!("fits {fits} of the forms, not exactly one"));
        }
    }
    if let Some(Value::Array(options)) = rules.get("anyOf")
        && !options
            .iter()
            .any(|option| conforms(root, option, value).is_ok())
    {
        return Err("fits none of the forms".into());
    }
    if let Some(refused) = rules.get("not")
        && conforms(root, refused, value).is_ok()
    {
        return Err("gives two things that exclude each other".into());
    }
    if let Value::Array(items) = value {
        let count = items.len() as u64;
        if rules
            .get("minItems")
            .and_then(Value::as_u64)
            .is_some_and(|min| count < min)
        {
            return Err("too few items".into());
        }
        if rules
            .get("maxItems")
            .and_then(Value::as_u64)
            .is_some_and(|max| count > max)
        {
            return Err("too many items".into());
        }
        if let Some(each) = rules.get("items") {
            for item in items {
                conforms(root, each, item)?;
            }
        }
    }
    if let Value::Object(fields) = value {
        if rules
            .get("minProperties")
            .and_then(Value::as_u64)
            .is_some_and(|min| (fields.len() as u64) < min)
        {
            return Err("too few keys".into());
        }
        if let Some(Value::Array(names)) = rules.get("required") {
            for name in names.iter().filter_map(Value::as_str) {
                if !fields.contains_key(name) {
                    return Err(format!("{name} is missing"));
                }
            }
        }
        let known = rules.get("properties").and_then(Value::as_object);
        for (name, field) in fields {
            match known.and_then(|known| known.get(name)) {
                Some(shape) => {
                    conforms(root, shape, field).map_err(|error| format!("{name}: {error}"))?;
                }
                None => match rules.get("additionalProperties") {
                    Some(Value::Bool(false)) => {
                        return Err(format!("{name} is not an option here"));
                    }
                    Some(shape @ Value::Object(_)) => conforms(root, shape, field)?,
                    _ => {}
                },
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::alias::STEPS;
    use crate::flow::format::Step;

    #[test]
    fn every_step_name_has_an_entry_and_every_entry_a_step_name() {
        for name in STEPS {
            assert!(entry(name).is_some(), "the step {name} has no schema entry");
        }
        for entry in ENTRIES {
            assert!(
                STEPS.contains(&entry.name),
                "{} is not a step name",
                entry.name
            );
        }
        assert_eq!(ENTRIES.len(), STEPS.len());
    }

    #[test]
    fn every_example_is_a_step_the_parser_accepts_under_its_own_name() {
        for entry in ENTRIES {
            let example: Value = serde_json::from_str(entry.example).unwrap();
            let step =
                Step::parse(example).unwrap_or_else(|error| panic!("{}: {error}", entry.name));
            assert_eq!(step.name, entry.name);
        }
    }

    #[test]
    fn the_parser_refuses_a_step_that_is_not_listed() {
        let error = Step::parse(json!({"teleport": "home"})).err().unwrap();
        assert!(error.contains("unknown action teleport"), "{error}");
    }

    fn root() -> Value {
        json!({"$defs": definitions()})
    }

    fn fits(step: &Value) -> Result<(), String> {
        conforms(&root(), &json!({"$ref": "#/$defs/step"}), step)
    }

    /// The example of an entry written with another spelling of its name.
    fn respelt(example: &Value, spelling: &str) -> Value {
        match example {
            Value::String(_) => json!(spelling),
            Value::Object(map) => {
                let (name, value) = map
                    .iter()
                    .find(|(key, _)| !matches!(key.as_str(), "expect" | "viewport"))
                    .unwrap();
                let mut copy = map.clone();
                copy.remove(name);
                copy.insert(spelling.to_owned(), value.clone());
                Value::Object(copy)
            }
            other => other.clone(),
        }
    }

    #[test]
    fn every_example_under_every_spelling_fits_the_schema_and_the_parser() {
        for entry in ENTRIES {
            let example: Value = serde_json::from_str(entry.example).unwrap();
            let spellings = std::iter::once(entry.name).chain(
                STEP_ALIASES
                    .iter()
                    .filter(|(_, native)| *native == entry.name)
                    .map(|(alias, _)| *alias),
            );
            for spelling in spellings {
                let step = respelt(&example, spelling);
                Step::parse(step.clone()).unwrap_or_else(|error| panic!("{step}: {error}"));
                fits(&step).unwrap_or_else(|error| panic!("{step}: {error}"));
            }
        }
    }

    #[test]
    fn what_the_parser_refuses_the_schema_refuses() {
        for step in [
            json!({"field_value": {"id": "amount"}}),
            json!({"tap": {}}),
            json!({"tap": {"at": [0.5, 0.5]}}),
            json!({"visible": {"index": 1}}),
            json!({"tap": "Save", "expect": {"visible": {}}}),
            json!({"visible": {"id": "x", "within": 700}}),
            json!({"type": {}}),
            json!({"type": {"text": "a", "secret": "B"}}),
            json!({"rotate": {}}),
            json!({"open_url": {}}),
            json!({"pinch": {"label": "Map", "scale": 2}}),
            json!({"long_press": {"label": "x", "duration_ms": 900}}),
            json!({"tap": {"target": [0.5, 0.5], "at": [0.1, 0.1]}}),
            json!({"tap": {"target": "a", "on": "b"}}),
            json!({"long_press": {"target": "a", "duration_ms": 9, "durationMs": 9}}),
            json!({"long_press": {"target": "a", "durationMs": 60001}}),
            json!({"pinch": "Map"}),
            json!({"pinch": [0.25, 0.5]}),
            json!({"pinch": {"target": [0.25, 0.5]}}),
            json!({"pinch": {"target": {"id": "map"}}}),
            json!({"pinch": {"on": "Map", "durationMs": 800}}),
            json!({"pinch": {"target": "a", "scale": "1.5"}}),
            json!({"pinch": {"target": "a", "scale": 1}}),
            json!({"pinch": {"target": "a", "scale": 10.1}}),
            json!({"visible": {"label": "a", "text": "b"}}),
            json!({"visible": {"id": "a", "within": 1, "timeout": 1}}),
            json!({"type": {"text": "a", "clear": true, "replace": true}}),
            json!({"key": {"key": "enter", "code": "enter"}}),
            json!({"tap": "a", "expect": {"appear": [{"text": "1", "ignore_numbers": true, "ignoreNumbers": true}]}}),
            json!({"field_value": {"equals": "1", "within": 1, "timeout": 1}}),
            json!({"tap": "Save", "expect": {"visible": "a", "assertVisible": "a"}}),
            json!({"tap": {"label": "x", "scale": 2}}),
            json!({"tap": {"label": "x", "duration_ms": 10}}),
            json!({"long_press": {"label": "x", "scale": 2}}),
            json!({"pinch": {"label": "x", "at": [0.5, 0.5]}}),
            json!({"tap": {"lable": "x"}}),
            json!({"tap": {"label": "x", "at": [2, 2]}}),
            json!({"tap": "Save", "viewport": [390, 844]}),
            json!({"tap": {"label": "Save"}, "viewport": {"width": 390, "height": 844}}),
            json!({"back": null}),
            json!({"back": {"x": 1}}),
            json!({"ime_action": null}),
            json!({"settle": "x"}),
            json!({"swipe": {"from": [0.1, 0.1], "to": [0.9, 0.9]}, "expect": {"visible": "Done"}}),
            json!({"swipe": {"from": [0, 0], "to": [2, 2]}}),
            json!({"launch": {"bundle_id": "com.example.Notes", "wait_secs": 2}}),
            json!({"scroll": {"directon": "down"}}),
            json!({"type": {"txt": "x"}}),
            json!({"visible": {"labl": "x"}}),
            json!({"visible": {"id": "sound", "checked": "false"}}),
            json!({"assertVisible": {"id": "sound", "checked": null}}),
            json!({"visible": {"checked": true}}),
            json!({"turnOn": {"checked": true}}),
            json!({"turn_off": {"id": "quiet", "checked": true}}),
            json!({"turnOff": [12, 13]}),
            json!({"turnOn": {"id": "quiet"}, "expect": {"visible": "Done"}}),
            json!({"absent": {"id": "sound", "checked": false}}),
            json!({"tap": {"id": "sound", "checked": true}}),
            json!({"scroll": {"until": {"id": "sound", "checked": true}}}),
            json!({"tap": "Save", "expect": {"visible": {"id": "sound", "checked": 1}}}),
            json!({"tap": "x", "expect": {"vissible": "x"}}),
            json!({"teleport": "home"}),
        ] {
            assert!(
                Step::parse(step.clone()).is_err(),
                "the parser takes {step}"
            );
            assert!(fits(&step).is_err(), "the schema takes {step}");
        }
    }

    #[test]
    fn what_the_parser_takes_beside_a_step_the_schema_takes() {
        for step in [
            json!({"tap": "Save", "expect": {"visible": "Saved"}}),
            json!({"visible": {"role": "button", "within": 600}}),
            json!({"visible": {"id": "sound", "checked": false}}),
            json!({"turnOn": {"role":"switch","index":1,"within":3}}),
            json!({"turnOff": {"id":"sound"}}),
            json!({"assertVisible": {"role": "switch", "index": 1, "checked": true}}),
            json!({"tap": "Save", "expect": {"assertVisible": {"id": "sound", "checked": true}}}),
            json!({"type": {"secret": "PASSWORD", "replace": true}}),
            json!({"tap": "Save", "expect": {"absent": {"label": "Spinner"}}}),
            json!({"tap": "Save", "expect": {"assertVisible": "Saved"}}),
            json!({"tap": "Save", "expect": {"assertNotVisible": "Spinner"}}),
            json!({"field_value": {"id": "amount", "contains": "12", "timeout": 2}}),
            json!({"tap": "Save", "expect": {"appear": [{"text": "Page 1/20", "ignoreNumbers": true}]}}),
            json!({"tap": [0.5, 0.5], "viewport": [390, 844]}),
            json!({"tap": {"target": [0.5, 0.5]}, "viewport": {"width": 390, "height": 844}}),
            json!({"swipe": {"from": [0.5, 0.8], "to": [0.5, 0.2]}, "viewport": [390, 844]}),
            json!({"button": "power"}),
            json!({"button": {"button": "recent_apps"}}),
            json!({"rotate": {"orientation": "landscape"}}),
            json!({"long_press": {"on": {"label": "Photo"}, "durationMs": 900, "at": [1, 1]}}),
            json!({"pinch": {"target": {"label": "Map"}, "scale": 2}}),
            json!({"pinch": {"on": [0.25, 0.5], "scale": 0.1, "durationMs": 60000}, "viewport": [390, 844]}),
            json!({"tap": {"label": "Map", "at": [0.2, 0.8]}}),
            json!({"tap": {"target": {"label": "Map", "at": [0.2, 0.8]}}}),
            json!("back"),
            json!({"back": {}}),
            json!("imeAction"),
        ] {
            Step::parse(step.clone()).unwrap_or_else(|error| panic!("{step}: {error}"));
            fits(&step).unwrap_or_else(|error| panic!("{step}: {error}"));
        }
    }

    #[test]
    fn the_checker_knows_each_keyword_the_schema_uses() {
        let schema = json!({
            "$defs": {"word": {"type": "string", "enum": ["a", "b"]}},
            "type": "object",
            "required": ["w"],
            "additionalProperties": false,
            "properties": {
                "w": {"$ref": "#/$defs/word"},
                "n": {"type": "integer", "minimum": 1, "maximum": 3},
                "l": {"type": "array", "minItems": 1, "maxItems": 2, "items": {"const": 1}},
                "o": {"oneOf": [{"type": "string"}, {"type": "number"}]},
                "x": {"type": "object", "not": {"required": ["a", "b"]}},
                "a": {"anyOf": [{"type": "string"}, {"type": "null"}]}
            }
        });
        let check = |value: Value| conforms(&schema, &schema, &value);
        assert!(check(json!({"w": "a", "n": 2, "l": [1], "o": 5, "a": null})).is_ok());
        for bad in [
            json!({}),
            json!({"w": "c"}),
            json!({"w": "a", "n": 0}),
            json!({"w": "a", "n": 4}),
            json!({"w": "a", "n": 1.5}),
            json!({"w": "a", "l": []}),
            json!({"w": "a", "l": [1, 1, 1]}),
            json!({"w": "a", "l": [2]}),
            json!({"w": "a", "o": null}),
            json!({"w": "a", "a": 3}),
            json!({"w": "a", "extra": 1}),
            json!({"w": "a", "x": {"a": 1, "b": 2}}),
        ] {
            assert!(check(bad.clone()).is_err(), "{bad}");
        }
    }
}
