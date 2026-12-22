//! `incoming_call`, `incoming_sms` and `system_action`'s `touch_fingerprint`: things that reach
//! an Android emulator from outside.
//!
//! All only act on the emulator, so none asks the person and a paired browser may use them.
//! What they take is bounded here: a number is a plain phone number and a message is short plain
//! text, because the emulator's console takes both as parts of one line.

use serde_json::{Map, Value, json};

use super::args::Args;
use super::{Tool, ToolFailure, ToolOutput};
use crate::device::DeviceSession;
use crate::model::EmulatorEvent;

/// The digits of the longest phone number accepted, as in the international numbering plan.
pub const MAX_NUMBER_DIGITS: usize = 15;
/// The longest message, in UTF-16 code units, which is how a text message counts characters.
pub const MAX_MESSAGE_LENGTH: usize = 500;

const CALL_ACTIONS: [&str; 2] = ["ring", "end"];

/// The one action of `system_action` that goes to the emulator rather than to its system.
pub const TOUCH_FINGERPRINT: &str = "touch_fingerprint";
/// The highest finger number `touch_fingerprint` takes; the first is 1.
pub const MAX_FINGER: i64 = 10;

/// Whether `number` is an optional "+" followed by 1 to 15 digits.
pub fn is_phone_number(number: &str) -> bool {
    let digits = number.strip_prefix('+').unwrap_or(number);
    (1..=MAX_NUMBER_DIGITS).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Whether `text` is 1 to 500 characters with no control characters other than newlines.
pub fn is_message_text(text: &str) -> bool {
    !text.is_empty()
        && text.encode_utf16().count() <= MAX_MESSAGE_LENGTH
        && text.chars().all(|c| c == '\n' || !c.is_control())
}

fn metadata(tool: Tool) -> (&'static str, &'static str, &'static str) {
    match tool {
        Tool::IncomingCall => (
            "incoming_call",
            "Incoming call",
            "Ring an Android emulator with a call from a made-up number, or end that call, to test how an app handles being interrupted by one. The device shows its own incoming call screen; nothing is dialled and no real phone is involved.",
        ),
        Tool::IncomingSms => (
            "incoming_sms",
            "Incoming SMS",
            "Deliver a text message from a made-up number to an Android emulator, to test one-time codes, notifications and message handling. It arrives in the device's messages like any other; no real phone is involved.",
        ),
        _ => unreachable!("{tool:?} is not an emulator event tool"),
    }
}

pub fn name(tool: Tool) -> &'static str {
    metadata(tool).0
}

pub fn title(tool: Tool) -> &'static str {
    metadata(tool).1
}

pub fn description(tool: Tool) -> &'static str {
    metadata(tool).2
}

pub fn input_schema(tool: Tool) -> Map<String, Value> {
    let mut properties = json!({
        "device": {"type": "string", "description": "Device id or name from list_devices. Optional when exactly one device is booted."},
        "number": {"type": "string", "description": "The number it comes from: an optional \"+\" and 1 to 15 digits, with no spaces or dashes, such as \"5550100\"."},
    });
    let required: &[&str] = match tool {
        Tool::IncomingCall => {
            properties["action"] = json!({"type": "string", "enum": CALL_ACTIONS, "description": "ring starts the call, which rings until it is answered, declined or ended; end ends it."});
            &["action", "number"]
        }
        _ => {
            properties["text"] = json!({"type": "string", "description": "The message: up to 500 characters (an emoji counts as two); newlines are kept."});
            &["number", "text"]
        }
    };
    Map::from_iter([
        ("type".into(), json!("object")),
        ("properties".into(), properties),
        ("required".into(), json!(required)),
    ])
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call(pub EmulatorEvent);

fn number(args: &Args) -> Result<String, ToolFailure> {
    let number = args.required_string("number")?;
    if !is_phone_number(&number) {
        return Err(args.invalid(
            "number",
            "an optional \"+\" and 1 to 15 digits, with no spaces or dashes",
        ));
    }
    Ok(number)
}

impl Call {
    /// `system_action` with `touch_fingerprint`.
    pub fn fingerprint(args: &Args) -> Result<Self, ToolFailure> {
        let finger = args
            .int("finger", 1, MAX_FINGER)?
            .unwrap_or(super::defaults::FINGER);
        Ok(Self(EmulatorEvent::FingerprintTouch {
            finger: finger as u8,
        }))
    }

    pub fn parse(tool: Tool, args: &Args) -> Result<Self, ToolFailure> {
        Ok(Self(match tool {
            Tool::IncomingCall => {
                let action = args
                    .choice("action", &CALL_ACTIONS)?
                    .ok_or_else(|| args.required_error("action"))?;
                let number = number(args)?;
                if action == "ring" {
                    EmulatorEvent::IncomingCall { number }
                } else {
                    EmulatorEvent::EndCall { number }
                }
            }
            Tool::IncomingSms => {
                let number = number(args)?;
                let text = args.required_string("text")?;
                if !is_message_text(&text) {
                    return Err(args.invalid(
                        "text",
                        "up to 500 characters (an emoji counts as two) with no control characters other than newlines",
                    ));
                }
                EmulatorEvent::IncomingSms { number, text }
            }
            _ => unreachable!("{tool:?} is not an emulator event tool"),
        }))
    }

    pub fn summary(&self) -> String {
        match &self.0 {
            EmulatorEvent::IncomingCall { number } => format!("Call from {number}"),
            EmulatorEvent::EndCall { number } => format!("End the call from {number}"),
            EmulatorEvent::IncomingSms { number, .. } => format!("SMS from {number}"),
            EmulatorEvent::FingerprintTouch { finger } => {
                format!("Touch the fingerprint sensor with finger {finger}")
            }
        }
    }

    pub async fn run(&self, session: &dyn DeviceSession) -> Result<ToolOutput, ToolFailure> {
        session.send_emulator_event(&self.0).await?;
        Ok(ToolOutput::text(match &self.0 {
            EmulatorEvent::IncomingCall { number } => format!(
                "A call from {number} is ringing. It rings until it is answered or declined on the device, or ended with incoming_call and action \"end\"."
            ),
            EmulatorEvent::EndCall { number } => {
                format!("Ended the call from {number}, if there was one.")
            }
            EmulatorEvent::IncomingSms { number, .. } => {
                format!("Delivered a text message from {number}.")
            }
            EmulatorEvent::FingerprintTouch { finger } => format!(
                "Touched the fingerprint sensor with finger {finger}. That only does something when the device has a screen lock and this finger is enrolled."
            ),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_a_plain_phone_number() {
        for number in ["1", "5550100", "+15550100", "123456789012345"] {
            assert!(is_phone_number(number), "{number}");
        }
        for number in [
            "",
            "+",
            "1234567890123456",
            "555-0100",
            "555 0100",
            "*100#",
            "55#50",
            "1+5550100",
            "++1",
            "5550100\nkill",
            "５５５",
        ] {
            assert!(!is_phone_number(number), "{number}");
        }
    }

    #[test]
    fn a_message_is_short_plain_text() {
        assert!(is_message_text(
            "Your code is 123456.\nIt expires soon. \\ ü 日本 😀"
        ));
        assert!(is_message_text(&"a".repeat(500)));
        assert!(is_message_text(&"😀".repeat(250)));
        for text in ["", "a\rb", "a\tb", "a\u{0}b", "a\u{1b}b"] {
            assert!(!is_message_text(text), "{text:?}");
        }
        assert!(!is_message_text(&"a".repeat(501)));
        assert!(!is_message_text(&"😀".repeat(251)));
    }
}
