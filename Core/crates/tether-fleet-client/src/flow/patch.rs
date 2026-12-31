use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use tether_core::flow::format::{Action, Target};

use super::{Bindings, Flow, OPTIONS, Parsed, import::step_range};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replacement {
    op: String,
    path: String,
    #[serde(deserialize_with = "tether_hub_link::selector_patch::deserialize_value")]
    value: Value,
    // Only an absent revision denotes an old patch. An explicit null is invalid.
    #[serde(default, rename = "sourceSha256", deserialize_with = "revision")]
    source_sha256: Option<String>,
}

fn revision<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<Option<String>, D::Error> {
    String::deserialize(reader).map(Some)
}

pub(super) fn validate(parsed: &Parsed) -> Result<(), String> {
    if parsed.positionals.len() != 2
        || parsed.positionals[0] != "check"
        || !parsed.rest.is_empty()
        || parsed.values("selector-patch").len() + parsed.values("edit-expect").len() != 1
        || parsed.values("write-copy").len() != 1
    {
        return Err(
            "use flow check <one file> with either --selector-patch or --edit-expect and --write-copy <new.yaml>"
                .into(),
        );
    }
    for option in OPTIONS {
        if !matches!(
            option.long,
            "selector-patch" | "edit-expect" | "write-copy" | "var"
        ) && (parsed.has(option.long) || parsed.value(option.long).is_some())
        {
            return Err(format!(
                "--{} cannot be used with --write-copy",
                option.long
            ));
        }
    }
    Ok(())
}

fn read(path: &str, limit: u64) -> Result<String, String> {
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_string(&mut text))
        .map_err(|error| format!("cannot read {path}: {error}"))?;
    if text.len() as u64 > limit {
        return Err(format!("{path} exceeds {limit} bytes"));
    }
    Ok(text)
}

pub(super) fn save(parsed: &Parsed, variables: &Bindings) -> Result<Flow, String> {
    let original = read(&parsed.positionals[1], 1_048_576)?;
    let output = parsed.value("write-copy").unwrap();
    let (flow, copy) = if let Some(edit) = parsed.value("edit-expect") {
        edit_expect(original, edit, output, variables)?
    } else {
        let patch = read(parsed.value("selector-patch").unwrap(), 8192)?;
        replace(original, &patch, output, variables)?
    };
    let parent = Path::new(output)
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    file.write_all(copy.as_bytes())
        .map_err(|error| error.to_string())?;
    file.persist_noclobber(output)
        .map_err(|error| format!("cannot create {output}: {}", error.error))?;
    Ok(flow)
}

fn document(source: &str) -> Result<Value, String> {
    let yaml: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(source).map_err(|_| "invalid flow YAML")?;
    serde_json::to_value(yaml).map_err(|_| "invalid flow document".into())
}

fn edit_expect(
    mut source: String,
    edit: &str,
    output: &str,
    variables: &Bindings,
) -> Result<(Flow, String), String> {
    let invalid = "use --edit-expect STEP:appear|gone:ENTRY:remove|ignore-numbers with positions starting at 1";
    let mut parts = edit.split(':');
    let position = |part: Option<&str>| {
        let raw = part.ok_or(invalid)?;
        let number = raw.parse::<usize>().map_err(|_| invalid)?;
        if raw != number.to_string() {
            return Err(invalid);
        }
        number.checked_sub(1).ok_or(invalid)
    };
    let index = position(parts.next())?;
    let group = parts
        .next()
        .filter(|name| matches!(*name, "appear" | "gone"))
        .ok_or(invalid)?;
    let entry = position(parts.next())?;
    let operation = parts.next().ok_or(invalid)?;
    if parts.next().is_some() {
        return Err(invalid.into());
    }
    let original = Flow::parse(output, &source, variables)?;
    let missing = "no matching touch expectation in this flow";
    let step = original.steps.get(index).ok_or(missing)?;
    if !matches!(step.action, Action::Touch { .. }) || step.expect.is_none() {
        return Err(missing.into());
    }
    let mut expected = document(&source)?;
    let step = &mut expected["steps"][index];
    let checks = step["expect"].as_object_mut().ok_or(missing)?;
    let entries = checks
        .get_mut(group)
        .and_then(Value::as_array_mut)
        .ok_or(missing)?;
    let item = entries.get_mut(entry).ok_or(missing)?;
    match operation {
        "remove" => {
            entries.remove(entry);
            if entries.is_empty() {
                checks.remove(group);
            }
        }
        "ignore-numbers" => {
            // Parsing the original already ruled out both spellings together.
            let key = if item.get("ignoreNumbers").is_some() {
                "ignoreNumbers"
            } else {
                "ignore_numbers"
            };
            if item[key] == true || !item["text"].is_string() {
                return Err("choose an exact text check containing a number".into());
            }
            item[key] = Value::Bool(true);
        }
        _ => return Err(invalid.into()),
    }
    let empty = checks
        .values()
        .all(|value| value.as_array().is_some_and(Vec::is_empty));
    let replacement = if empty {
        step.as_object_mut().ok_or(missing)?.remove("expect");
        step.to_string()
    } else {
        step["expect"].to_string()
    };
    let unsupported = "cannot isolate this expectation in the YAML source; edit it manually";
    let range =
        step_range(&source, index, (!empty).then_some("expect"), false).ok_or(unsupported)?;
    source.replace_range(range, &replacement);
    if source.len() > 1_048_576 || document(&source).as_ref() != Ok(&expected) {
        return Err(unsupported.into());
    }
    Ok((Flow::parse(output, &source, variables)?, source))
}

/// Compare numeric values because browsers serialize 1.0 as 1.
/// Restore their source representations so this cannot count as a selector edit.
fn keep_options(original: &Value, replacement: &mut Value) -> Result<(), String> {
    for key in ["within", "timeout", "at"] {
        let equal = match (original.get(key), replacement.get(key)) {
            (None, None) => continue,
            (Some(Value::Number(a)), Some(Value::Number(b))) => a.as_f64() == b.as_f64(),
            (Some(Value::Array(a)), Some(Value::Array(b))) => {
                a.iter().map(Value::as_f64).eq(b.iter().map(Value::as_f64))
            }
            _ => false,
        };
        if !equal {
            return Err("selector patch would change the wait or touch position".into());
        }
        replacement[key] = original[key].clone();
    }
    Ok(())
}

fn replace(
    mut source: String,
    patch: &str,
    output: &str,
    variables: &Bindings,
) -> Result<(Flow, String), String> {
    let [mut edit]: [Replacement; 1] =
        serde_json::from_str(patch).map_err(|_| "expected one selector replacement")?;
    let invalid = "the patch must replace one existing touch selector";
    // Serde also decodes a struct from a positional array. JSON Patch requires
    // a named object even when those positional values would otherwise match.
    if edit.op != "replace"
        || !patch
            .trim_start()
            .strip_prefix('[')
            .is_some_and(|items| items.trim_start().starts_with('{'))
    {
        return Err(invalid.into());
    }
    let index = edit
        .path
        .strip_prefix("/steps/")
        .and_then(|tail| tail.split('/').next()?.parse::<usize>().ok())
        .ok_or(invalid)?;
    let original = Flow::parse(output, &source, variables)?;
    if let Some(expected) = &edit.source_sha256
        && expected != &original.source_sha256
    {
        return Err(
            "selector patch does not match this file revision. Use the original flow file.".into(),
        );
    }
    let step = original.steps.get(index).ok_or(invalid)?;
    let Action::Touch {
        target: Target::Element(before),
        nested,
        ..
    } = &step.action
    else {
        return Err(invalid.into());
    };
    let written = original.selector_sources[index].as_ref().ok_or(invalid)?;
    if edit.path != written.path(index)
        || !tether_hub_link::selector_patch::valid(
            &step.name,
            index,
            &edit.path,
            &edit.value,
            edit.source_sha256.is_some(),
        )
    {
        return Err(invalid.into());
    }
    let mut expected = document(&source)?;
    let target = expected.pointer_mut(&edit.path).ok_or(invalid)?;
    keep_options(target, &mut edit.value)?;
    if *target == edit.value {
        return Err("selector already matches the patch".into());
    }
    *target = edit.value;
    let unsupported = "cannot isolate this selector in the YAML source; edit the selector manually";
    let range = step_range(&source, index, Some(&written.action), *nested).ok_or(unsupported)?;
    source.replace_range(range, &target.to_string());
    if source.len() > 1_048_576 || document(&source).as_ref() != Ok(&expected) {
        return Err(unsupported.into());
    }
    let flow = Flow::parse(output, &source, variables)?;
    let Action::Touch {
        target: Target::Element(after),
        ..
    } = &flow.steps[index].action
    else {
        return Err(invalid.into());
    };
    if before.timeout(Duration::ZERO) != after.timeout(Duration::ZERO) {
        return Err("selector patch would change the wait deadline".into());
    }
    if edit.source_sha256.is_none() {
        diagnostic!(
            "This selector patch has no file revision. Check the original flow and review the target before using the copy."
        );
    }
    Ok((flow, source))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn expectation_edits_keep_the_written_number_options() {
        let source = json!({"steps":[{"tap":"Save","expect":{
            "appear":[{"text":"Count 1","ignoreNumbers":true},
                      {"text":"Page ２","ignoreNumbers":false,"selected":true}],
            "gone":[{"text":"Cart 1","ignore_numbers":true}]
        }}]});
        let edit = |file: &Value, operation: &str| {
            edit_expect(
                file.to_string(),
                &format!("1:appear:2:{operation}"),
                "copy",
                &Bindings::new(),
            )
        };
        let (_, relaxed) = edit(&source, "ignore-numbers").unwrap();
        let mut expected = source.clone();
        expected["steps"][0]["expect"]["appear"][1]["ignoreNumbers"] = json!(true);
        assert_eq!(document(&relaxed).unwrap(), expected);
        assert!(edit(&expected, "ignore-numbers").is_err());

        let (_, removed) = edit(&source, "remove").unwrap();
        expected["steps"][0]["expect"]["appear"] = json!([{"text":"Count 1","ignoreNumbers":true}]);
        assert_eq!(document(&removed).unwrap(), expected);
        assert!(edit(&expected, "remove").is_err());

        for invalid in [
            json!({"text":"Page ２","ignoreNumbers":false,"ignore_numbers":false}),
            json!({"text":"Page ２","ignoreNumbers":"false"}),
            json!({"text":"Page ２","ignoreNumbers":null}),
        ] {
            let mut broken = source.clone();
            broken["steps"][0]["expect"]["appear"][1] = invalid;
            for op in ["remove", "ignore-numbers"] {
                assert!(edit(&broken, op).is_err(), "{broken}");
            }
        }
        let mut duplicate = source;
        duplicate["steps"][0]["expect"]["appear"][1] = json!({"text":"Count 2"});
        assert!(edit(&duplicate, "ignore-numbers").is_err());
    }

    #[test]
    fn keeps_source_around_the_replaced_selector() {
        let patch =
            json!([{"op":"replace","path":"/steps/0/tap","value":{"id":"save"}}]).to_string();
        for target in [
            "Save",
            "'Save'",
            "\"Save\"",
            "{label: Save}",
            "\r\n      label: Save",
            "{ label: 'Lưu', role: button }",
            "'It''s #1'",
            r##""Tap \"#1\"""##,
            "\r\n      label: 'A # B'",
        ] {
            let source = format!(
                "# Tùy chọn 🦀\r\nsteps:\r\n  - tap: {target} # Button\r\n    expect: {{visible: Saved}}\r\n"
            );
            let (_, result) = replace(source.clone(), &patch, "copy", &Bindings::new())
                .unwrap_or_else(|error| panic!("{target:?}: {error}"));
            assert_eq!(
                result,
                source.replacen(target.trim_start(), r#"{"id":"save"}"#, 1)
            );
        }
    }

    #[test]
    fn selector_patch_requires_one_unambiguous_object() {
        let source = "steps: [{tap: Old}]";
        for patch in [
            r#"[["replace","/steps/0/tap",{"id":"save"}]]"#,
            r#"[{"op":"replace","path":"/steps/0/tap","value":["save"]}]"#,
            r#"[{"op":"add","\u006fp":"replace","path":"/steps/0/tap","value":{"id":"save"}}]"#,
            r#"[{"op":"replace","path":"/steps/0/tap","value":{"id":"first"},"val\u0075e":{"id":"save"}}]"#,
            r#"[{"op":"replace","path":"/steps/0/tap","value":{"id":"\ud800"}}]"#,
        ] {
            assert!(
                replace(source.into(), patch, "copy", &Bindings::new()).is_err(),
                "{patch}"
            );
        }
    }

    #[test]
    fn selector_patch_refuses_duplicate_fields_even_when_escaped() {
        let source = "steps: [{tap: {id: old, at: [0, 1]}}]";
        let digest = crate::skill::digest(source.as_bytes());
        let apply = |value: &str| {
            let patch = format!(
                r#"[{{"op":"replace","path":"/steps/0/tap","sourceSha256":"{digest}","value":{value}}}]"#
            );
            replace(source.into(), &patch, "copy", &Bindings::new())
        };
        let (_, copy) = apply(r#"{"\u0069d":"save","at":[0,1]}"#).unwrap();
        assert_eq!(
            document(&copy).unwrap()["steps"][0]["tap"],
            json!({"id":"save","at":[0,1]})
        );
        for value in [
            r#"{"id":"first","id":"save","at":[0,1]}"#,
            r#"{"id":"save","\u0069d":"save","at":[0,1]}"#,
            r#"{"id":"save","at":[1,0],"a\u0074":[0,1]}"#,
        ] {
            assert!(apply(value).is_err(), "{value}");
        }
    }

    #[test]
    fn selector_patch_round_trips_the_exact_position_and_wait() {
        // An offset measured at pixel 25 of 27 needs all its digits.
        let fraction = 25.0_f64 / 27.0;
        let source =
            format!("steps: [{{tapOn: {{id: old, at: [{fraction}, 1], timeout: {fraction}}}}}]");
        let vars = Bindings::new();
        let flow = Flow::parse("original", &source, &vars).unwrap();
        let Action::Touch { args, .. } = &flow.steps[0].action else {
            panic!("expected a tap");
        };
        let written = flow.selector_sources[0].as_ref().unwrap();
        let mut value = json!({"id":"save","within":fraction});
        written.keep_options(&mut value, args);
        let apply = |target: &Value| {
            let patch = json!([{
                "op":"replace", "path":written.path(0), "value":target,
                "sourceSha256":flow.source_sha256
            }]);
            replace(source.clone(), &patch.to_string(), "copy", &vars)
        };
        let (_, copy) = apply(&value).unwrap();
        assert_eq!(document(&copy).unwrap()["steps"][0]["tapOn"], value);
        for path in ["/at/0", "/timeout"] {
            let mut changed = value.clone();
            *changed.pointer_mut(path).unwrap() = json!(fraction.next_up());
            assert!(apply(&changed).is_err(), "{path}");
        }
    }

    #[test]
    fn selector_patch_never_changes_the_touch_place_or_exact_wait() {
        let apply = |source: &str, path: &str, value: Value| {
            let patch = json!([{
                "op":"replace","path":path,"value":value,
                "sourceSha256":crate::skill::digest(source.as_bytes())
            }]);
            replace(
                source.to_owned(),
                &patch.to_string(),
                "copy",
                &Bindings::new(),
            )
        };
        for (action, path, target, value) in [
            (
                "tap",
                "tap",
                "{label: Old, at: [0, 1]}",
                json!({"id":"save","at":[0,1]}),
            ),
            (
                "doubleTapOn",
                "doubleTapOn/target",
                "{target: {text: Old, timeout: 2, at: [0.2, 1]}}",
                json!({"id":"save","timeout":2,"at":[0.2,1]}),
            ),
            (
                "longPressOn",
                "longPressOn/on",
                "{on: {label: Old, within: 1}, durationMs: 900, at: [0, 1]}",
                json!({"id":"save","within":1}),
            ),
        ] {
            let source = format!(
                "steps: [{{{action}: {target}, expect: {{appear: [{{id: next, checked: true}}]}}}}] # keep\r\n"
            );
            let path = format!("/steps/0/{path}");
            let (_, copy) = apply(&source, &path, value.clone()).unwrap();
            let mut expected = document(&source).unwrap();
            *expected.pointer_mut(&path).unwrap() = value;
            assert_eq!(document(&copy).unwrap(), expected);
            assert!(copy.ends_with(" # keep\r\n"));
        }
        for (source, path, value) in [
            (
                "{tap: {label: Old, at: [0, 1]}}",
                "tap",
                json!({"id":"save"}),
            ),
            (
                "{tap: {target: {label: Old, at: [0, 1]}}}",
                "tap/target",
                json!({"id":"save"}),
            ),
            (
                "{tap: {label: Old, at: [0, 1]}}",
                "tap",
                json!({"id":"save","at":[1,0]}),
            ),
            ("{tap: Old}", "tap", json!({"id":"save","at":[0,1]})),
            (
                "{tap: {label: Old, within: 2}}",
                "tap",
                json!({"id":"save","within":2.0001}),
            ),
            (
                "{tap: {text: Old, timeout: 2}}",
                "tap",
                json!({"id":"save"}),
            ),
            (
                "{tap: {target: Old, on: Other}}",
                "tap/target",
                json!({"id":"save"}),
            ),
            ("{tapOn: Old}", "tap", json!({"id":"save"})),
            ("{tap: Old}", "tap", json!({"id":"save","checked":false})),
        ] {
            assert!(
                apply(
                    &format!("steps: [{source}]"),
                    &format!("/steps/0/{path}"),
                    value
                )
                .is_err(),
                "{source}"
            );
        }
    }

    #[test]
    fn a_revision_matches_only_the_exact_source_bytes() {
        let source = "steps: [{tap: Save}, {visible: Saved}]\r\n";
        let digest = crate::skill::digest(source.as_bytes());
        let patch = json!([{"op":"replace","path":"/steps/0/tap","value":{"id":"save"},"sourceSha256":digest}]);
        let apply = |text: &str, patch: &Value| {
            replace(text.into(), &patch.to_string(), "copy", &Bindings::new())
        };
        let (_, copy) = apply(source, &patch).unwrap();
        assert_eq!(copy, source.replacen("Save", r#"{"id":"save"}"#, 1));
        for other in [
            format!("\u{feff}{source}"),
            source.replace("\r\n", "\n"),
            source.replace("Saved", "Done"),
            source.replace(", {visible: Saved}", ""),
            source.replacen("Save", "Delete", 1),
        ] {
            assert!(apply(&other, &patch).is_err(), "{other:?}");
        }
        for malformed in [
            Value::Null,
            json!(false),
            json!(""),
            json!(digest.to_uppercase()),
            json!("a".repeat(63)),
        ] {
            let mut invalid = patch.clone();
            invalid[0]["sourceSha256"] = malformed;
            assert!(apply(source, &invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn rejects_changed_paths_deadlines_variables_and_non_selectors() {
        for (source, path, value) in [
            ("steps: [{tap: Save}]", "/steps/1/tap", json!({"id":"save"})),
            (
                "steps: [{visible: Save}]",
                "/steps/0/visible",
                json!({"id":"save"}),
            ),
            (
                "steps: [{tap: [5, 6]}]",
                "/steps/0/tap",
                json!({"id":"save"}),
            ),
            (
                "steps: [{tap: {target: Save}}]",
                "/steps/0/tap",
                json!({"id":"save"}),
            ),
            (
                "steps: [{tap: {label: Save, within: 5}}]",
                "/steps/0/tap",
                json!({"id":"save"}),
            ),
            (
                "steps: [{tap: Save}]",
                "/steps/0/tap",
                json!({"label":"${USER}", "exact":true}),
            ),
            (
                "steps: [{tap: Save}]",
                "/steps/0/tap",
                json!({"id":"save","index":1}),
            ),
            (
                "steps: [{tap: Save}]",
                "/steps/0/tap",
                json!({"id":"save","role":null}),
            ),
            (
                "steps: [{tap: &old Save}, {tap: *old}]",
                "/steps/0/tap",
                json!({"id":"save"}),
            ),
        ] {
            let edit = json!({"op":"replace","path":path,"value":value});
            for patch in [json!([edit]), json!([edit, edit])] {
                assert!(
                    replace(source.into(), &patch.to_string(), "copy", &Bindings::new()).is_err(),
                    "{source}: {patch}"
                );
            }
        }
    }
}
