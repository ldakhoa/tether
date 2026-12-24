//! `unlock_device`: what the tool takes, and what it says before it runs.
//!
//! A passcode is never an argument. A person types it at the device's mirror, in the terminal
//! `tether serve` runs in or in the caller's own terminal ([`crate::terminal`]), or it is the copy
//! this Mac saved, which the tool uses without reading it out. The flow itself is in
//! `session/unlock.rs`, because it asks people.

use serde_json::{Map, Value, json};

use super::ToolFailure;
use super::args::Args;
use crate::host::RememberPasscode;

pub(super) const TITLE: &str = "Unlock device";

pub(super) const DESCRIPTION: &str = "Unlock a real iPhone or iPad. action unlock (default) uses the passcode saved on this Mac (the person approves, or uses Touch ID) and otherwise asks the person to unlock it and waits; it also answers a passcode prompt of an unlocked device. status says whether it is locked and whether a passcode is saved. forget removes the saved passcode, after approval. enter is for a person running the tether command: it asks for the passcode in that terminal, hidden, and remember saves it. Passcodes are never passed to a tool: do not ask for one or send one.";

const ACTIONS: [&str; 4] = ["unlock", "enter", "status", "forget"];
const REMEMBER: [&str; 2] = ["touch_id", "without_touch_id"];
const FIELDS: [&str; 3] = ["device", "action", "remember"];

/// What the call does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnlockCall {
    /// The saved passcode, or the person.
    Unlock,
    /// A passcode typed in the caller's terminal, saved as it says once the device is unlocked.
    Enter(RememberPasscode),
    Status,
    Forget,
}

impl UnlockCall {
    pub(super) fn parse(args: &Args) -> Result<Self, ToolFailure> {
        args.required_string("device")?;
        let action = args.choice("action", &ACTIONS)?.unwrap_or("unlock");
        let remember = args.choice("remember", &REMEMBER)?;
        if remember.is_some() && action != "enter" {
            return Err(ToolFailure::Invalid(
                "unlock_device: \"remember\" goes with action \"enter\".".into(),
            ));
        }
        Ok(match action {
            "enter" => Self::Enter(match remember {
                Some("touch_id") => RememberPasscode::TouchId,
                Some(_) => RememberPasscode::WithoutTouchId,
                None => RememberPasscode::No,
            }),
            "status" => Self::Status,
            "forget" => Self::Forget,
            _ => Self::Unlock,
        })
    }

    pub(super) fn summary(self) -> &'static str {
        match self {
            Self::Unlock => "Unlock device",
            Self::Enter(_) => "Unlock device with a passcode typed in the caller's terminal",
            Self::Status => "Check whether the device is locked",
            Self::Forget => "Forget the saved passcode",
        }
    }
}

/// Refuses every argument but the tool's own, before anything else looks at them. The answer
/// names neither the argument nor its value: either may be the passcode, and the text goes to the
/// agent and the activity list.
pub(super) fn refuse_other_arguments(values: &Map<String, Value>) -> Result<(), ToolFailure> {
    if values.keys().all(|key| FIELDS.contains(&key.as_str())) {
        return Ok(());
    }
    Err(ToolFailure::Invalid(
        "unlock_device takes only device, action and remember. Passcodes are never passed to a tool: a person types one at the Mac, or in a terminal with `tether unlock --enter`. Nothing was done.".into(),
    ))
}

pub(super) fn schema() -> Map<String, Value> {
    let schema = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "device": {"type": "string", "description": "Device id or name."},
            "action": {
                "type": "string",
                "enum": ACTIONS,
                "description": "\"unlock\" (default), \"status\", \"forget\", or \"enter\" (only for a person at the tether command's terminal).",
            },
            "remember": {
                "type": "string",
                "enum": REMEMBER,
                "description": "With \"enter\": save the passcode on this Mac once it unlocked the device, opened by Touch ID or without it.",
            },
        },
        "required": ["device"],
    });
    match schema {
        Value::Object(schema) => schema,
        _ => unreachable!("an object literal"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::Tool;
    use crate::tools::call::{ParsedCall, ToolCall};

    fn parse(arguments: Value) -> Result<UnlockCall, String> {
        ParsedCall::parse(
            Tool::UnlockDevice,
            arguments.as_object().unwrap(),
            std::path::Path::new("/Users/someone"),
        )
        .map(|parsed| match parsed.call {
            ToolCall::Unlock(call) => call,
            other => panic!("{other:?}"),
        })
        .map_err(|failure| failure.to_string())
    }

    #[test]
    fn the_actions_and_remember_are_read() {
        for (arguments, call) in [
            (json!({"device": "A"}), UnlockCall::Unlock),
            (
                json!({"device": "A", "action": "unlock"}),
                UnlockCall::Unlock,
            ),
            (
                json!({"device": "A", "action": "status"}),
                UnlockCall::Status,
            ),
            (
                json!({"device": "A", "action": "forget"}),
                UnlockCall::Forget,
            ),
            (
                json!({"device": "A", "action": "enter"}),
                UnlockCall::Enter(RememberPasscode::No),
            ),
            (
                json!({"device": "A", "action": "enter", "remember": "touch_id"}),
                UnlockCall::Enter(RememberPasscode::TouchId),
            ),
            (
                json!({"device": "A", "action": "enter", "remember": "without_touch_id"}),
                UnlockCall::Enter(RememberPasscode::WithoutTouchId),
            ),
        ] {
            assert_eq!(parse(arguments.clone()), Ok(call), "{arguments}");
        }
        assert!(parse(json!({})).unwrap_err().contains("\"device\""));
        assert!(
            parse(json!({"device": "A", "remember": "touch_id"}))
                .unwrap_err()
                .contains("action \"enter\"")
        );
    }

    #[test]
    fn any_other_argument_is_refused_without_repeating_it() {
        for arguments in [
            json!({"device": "A", "passcode": "482913"}),
            json!({"device": "A", "code": 482913}),
            json!({"device": "A", "action": "enter", "Passcode": "482913"}),
            // The digits as the argument's name.
            json!({"device": "A", "482913": true}),
            json!({"device": "A", "passcode": null}),
            // Refused as an unknown argument, before the action is looked at.
            json!({"passcode": "482913", "action": "482913"}),
        ] {
            let message = parse(arguments.clone()).unwrap_err();
            assert!(
                message.contains("Passcodes are never passed to a tool"),
                "{message}"
            );
            assert!(!message.contains("482913"), "{message}");
        }
        for arguments in [
            json!({"device": "A", "action": "482913"}),
            json!({"device": "A", "action": "enter", "remember": "482913"}),
        ] {
            assert!(!parse(arguments).unwrap_err().contains("482913"));
        }
    }
}
