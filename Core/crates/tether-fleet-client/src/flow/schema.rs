//! `tether flow schema`: the JSON Schema of a flow file.
//!
//! The steps come from the parser's own table in `tether_core::flow::schema`. The tests check
//! that the file's top-level keys are the ones the parser reads.

use serde_json::{Value, json};
use tether_core::flow::schema::definitions;

/// The top-level keys of a flow file, with how each is written.
fn properties() -> Value {
    json!({
        "version": {"const": 1, "description": "The only version. Optional."},
        "name": {"type": "string"},
        "app_id": {"type": "string", "description": "An exact bundle ID or package name."},
        "appId": {"type": "string", "description": "Another spelling of app_id."},
        "tags": {"type": "array", "items": {"type": "string"}},
        "variables": {
            "type": "object",
            "description": "Names to use as ${NAME} in steps.",
            "additionalProperties": {"type": "string"}
        },
        "viewport": {"$ref": "#/$defs/viewport"},
        "steps": {
            "type": "array", "minItems": 1, "maxItems": super::format::MAX_STEPS,
            "items": {"$ref": "#/$defs/step"}
        }
    })
}

pub(super) fn schema() -> Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "Tether flow",
        "description": "A flow is a list of steps. Each step is a word (back) or a mapping with \
                        one action (tap: Save). Give one spelling of a name, not both.",
        "type": "object",
        "required": ["steps"],
        "additionalProperties": false,
        "properties": properties(),
        "$defs": definitions()
    })
}

/// Prints the schema. Returns the exit code.
pub(super) fn print() -> i32 {
    match serde_json::to_string_pretty(&schema()) {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(_) => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{Bindings, Flow};
    use tether_core::flow::schema::{ENTRIES, conforms};

    #[test]
    fn every_top_level_key_of_the_schema_is_read_by_the_parser_and_no_other_is() {
        let keys: Vec<String> = properties().as_object().unwrap().keys().cloned().collect();
        assert!(keys.len() >= 8);
        for key in &keys {
            let value = match key.as_str() {
                "version" => "1",
                "tags" => "[a]",
                "variables" => "{A: b}",
                "viewport" => "[390, 844]",
                "steps" => "[back]",
                _ => "com.example.Notes",
            };
            let source = if key == "steps" {
                "steps: [back]".to_owned()
            } else {
                format!("{key}: {value}\nsteps: [back]")
            };
            Flow::parse("test", &source, &Bindings::new())
                .unwrap_or_else(|error| panic!("{key}: {error}"));
        }
        let error = Flow::parse("test", "colour: red\nsteps: [back]", &Bindings::new())
            .err()
            .unwrap();
        assert!(error.contains("colour"), "{error}");
    }

    #[test]
    fn every_example_step_is_a_valid_flow_and_listed_in_the_schema() {
        let text = schema().to_string();
        let document = schema();
        for entry in ENTRIES {
            assert!(
                text.contains(&format!("\"required\":[\"{}\"]", entry.name))
                    || text.contains(&format!("\"const\":\"{}\"", entry.name))
            );
            let source = format!("app_id: com.example.Notes\nsteps: [{}]", entry.example);
            Flow::parse("test", &source, &Bindings::new())
                .unwrap_or_else(|error| panic!("{}: {error}", entry.name));
            let flow: Value = serde_yaml_ng::from_str(&source).unwrap();
            conforms(&document, &document, &flow)
                .unwrap_or_else(|error| panic!("{}: {error}", entry.name));
        }
    }

    #[test]
    fn the_schema_refuses_a_document_the_parser_refuses() {
        let document = schema();
        for source in [
            "steps: []",
            "colour: red\nsteps: [back]",
            "steps: [{tap: {lable: Save}}]",
            "steps: [{tap: Save, expect: {vissible: x}}]",
            "app_id: 5\nsteps: [back]",
            "viewport: [1]\nsteps: [back]",
            "steps: back",
            "app_id: a.b\nsteps: [{launch: {env: {QA_A: b}, environment: {QA_A: b}}}]",
        ] {
            let flow: Value = serde_yaml_ng::from_str(source).unwrap();
            assert!(conforms(&document, &document, &flow).is_err(), "{source}");
            assert!(
                Flow::parse("test", source, &Bindings::new()).is_err(),
                "{source}"
            );
        }
    }
}
