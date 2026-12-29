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
            if item["ignore_numbers"] == true || !item["text"].is_string() {
                return Err("choose an exact text check containing a number".into());
            }
            item["ignore_numbers"] = Value::Bool(true);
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

fn suggested(value: &Value) -> bool {
    let Some(fields) = value.as_object() else {
        return false;
    };
    matches!(
        (
            fields.contains_key("id"),
            fields.contains_key("label"),
            fields.get("exact")
        ),
        (true, false, None) | (false, true, Some(Value::Bool(true)))
    ) && fields.iter().all(|(key, field)| match key.as_str() {
        "id" | "label" | "role" => field.as_str().is_some_and(|text| {
            text.len() <= 128
                && !text.contains("${")
                && !text.chars().any(char::is_control)
                && !text.contains(['\u{2028}', '\u{2029}', '\u{fffe}', '\u{ffff}'])
        }),
        "within" => field.is_number(),
        "exact" => true,
        _ => false,
    })
}

fn replace(
    mut source: String,
    patch: &str,
    output: &str,
    variables: &Bindings,
) -> Result<(Flow, String), String> {
    let [edit]: [Replacement; 1] =
        serde_json::from_str(patch).map_err(|_| "expected one selector replacement")?;
    let invalid = "the patch must replace one existing touch selector";
    if edit.op != "replace" || !suggested(&edit.value) {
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
    let suffix = if *nested { "/target" } else { "" };
    if edit.path != format!("/steps/{index}/{}{suffix}", step.name) {
        return Err(invalid.into());
    }
    let mut expected = document(&source)?;
    let target = expected.pointer_mut(&edit.path).ok_or(invalid)?;
    if *target == edit.value {
        return Err("selector already matches the patch".into());
    }
    *target = edit.value;
    let unsupported = "cannot isolate this selector in the YAML source; edit the selector manually";
    let range = step_range(&source, index, Some(&step.name), *nested).ok_or(unsupported)?;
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
