//! What a client sends.

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{Code, MAX_FINGERS, MAX_TYPED};
use crate::agent::Request;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Begin,
    Move,
    End,
}

/// What one finger does. `x` and `y` are parts of the picture's width and height.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Touch {
    pub finger: u8,
    pub phase: Phase,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Input {
    Touch {
        touches: Vec<Touch>,
    },
    Key {
        key: String,
    },
    Text {
        text: String,
    },
    Button {
        button: String,
    },
    Scroll {
        direction: String,
        #[serde(default)]
        distance: Option<f64>,
    },
    Orientation {
        orientation: String,
    },
    /// Not input for the device: asks for a key picture.
    Keyframe {},
}

/// A message in its place: to be done, or refused without a look at the device.
#[derive(Debug, PartialEq)]
pub(super) enum Given {
    Do { seq: u64, input: Input },
    Refuse { seq: Option<u64>, code: Code },
}

impl Given {
    /// Read a message. `last` is the largest sequence number so far.
    pub(super) fn read(text: &[u8], last: &mut Option<u64>) -> Self {
        let refuse = |seq, code| Self::Refuse { seq, code };
        let Ok(Value::Object(mut fields)) = serde_json::from_slice(text) else {
            return refuse(None, Code::InvalidRequest);
        };
        let Some(seq) = fields.remove("seq").and_then(|seq| seq.as_u64()) else {
            return refuse(None, Code::InvalidRequest);
        };
        if last.is_some_and(|last| seq <= last) {
            return refuse(Some(seq), Code::OldSequence);
        }
        *last = Some(seq);
        match serde_json::from_value::<Input>(Value::Object(fields)) {
            Ok(input) if input.is_valid() => Self::Do { seq, input },
            _ => refuse(Some(seq), Code::InvalidRequest),
        }
    }
}

impl Input {
    fn is_valid(&self) -> bool {
        match self {
            Self::Touch { touches } => {
                let fingers: BTreeSet<_> = touches.iter().map(|touch| touch.finger).collect();
                (1..=MAX_FINGERS).contains(&touches.len())
                    && fingers.len() == touches.len()
                    && touches.iter().all(|touch| {
                        usize::from(touch.finger) < MAX_FINGERS
                            && (0.0..=1.0).contains(&touch.x)
                            && (0.0..=1.0).contains(&touch.y)
                    })
            }
            Self::Text { text } => (1..=MAX_TYPED).contains(&text.chars().count()),
            Self::Scroll { distance, .. } => {
                distance.is_none_or(|distance| distance > 0.0 && distance <= 1.0)
            }
            Self::Key { .. }
            | Self::Button { .. }
            | Self::Orientation { .. }
            | Self::Keyframe {} => true,
        }
    }

    /// The fingers of a message that only moves them. A later one replaces it when both wait.
    pub(super) fn moves(&self) -> Option<BTreeSet<u8>> {
        let Self::Touch { touches } = self else {
            return None;
        };
        touches
            .iter()
            .map(|touch| (touch.phase == Phase::Move).then_some(touch.finger))
            .collect()
    }

    /// The hold's tool that does this in one step, so that a key that went down is up again when
    /// it ends. None for a touch.
    pub(super) fn request(self) -> Option<Request> {
        let (tool, arguments) = match self {
            Self::Touch { .. } | Self::Keyframe {} => return None,
            Self::Key { key } => ("press_key", json!({ "key": key })),
            Self::Text { text } => ("type_text", json!({ "text": text })),
            Self::Button { button } if button == "back" => ("go_back", json!({})),
            Self::Button { button } => ("press_button", json!({ "button": button })),
            Self::Scroll {
                direction,
                distance,
            } => {
                let mut arguments = Map::from_iter([("direction".into(), json!(direction))]);
                if let Some(distance) = distance {
                    arguments.insert("distance".into(), json!(distance));
                }
                ("scroll", Value::Object(arguments))
            }
            Self::Orientation { orientation } => ("rotate", json!({ "orientation": orientation })),
        };
        let Value::Object(arguments) = arguments else {
            return None;
        };
        Some(Request {
            tool: tool.into(),
            arguments,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str, last: &mut Option<u64>) -> Given {
        Given::read(text.as_bytes(), last)
    }

    #[test]
    fn a_message_is_checked_before_it_reaches_the_device() {
        let mut last = None;
        let begin =
            r#"{"type":"touch","seq":7,"touches":[{"finger":0,"phase":"begin","x":0.5,"y":1}]}"#;
        assert!(matches!(read(begin, &mut last), Given::Do { seq: 7, .. }));
        // The same number again, and an older one.
        for seq in [7, 6] {
            let text = format!(r#"{{"type":"keyframe","seq":{seq}}}"#);
            let refused = Given::Refuse {
                seq: Some(seq),
                code: Code::OldSequence,
            };
            assert_eq!(read(&text, &mut last), refused);
        }
        for (at, message) in [
            r#""type":"touch","touches":[]"#,
            r#""type":"touch","touches":[{"finger":5,"phase":"begin","x":0,"y":0}]"#,
            r#""type":"touch","touches":[{"finger":0,"phase":"begin","x":1.01,"y":0}]"#,
            r#""type":"touch","touches":[{"finger":0,"phase":"begin","x":0,"y":0},{"finger":0,"phase":"end","x":0,"y":0}]"#,
            r#""type":"text","text":"""#,
            r#""type":"scroll","direction":"up","distance":0"#,
            r#""type":"key","key":"a","device":"other""#,
            r#""type":"open_url","url":"https://example.com""#,
        ]
        .into_iter()
        .enumerate()
        {
            let seq = 10 + at as u64;
            let refused = Given::Refuse {
                seq: Some(seq),
                code: Code::InvalidRequest,
            };
            let text = format!(r#"{{"seq":{seq},{message}}}"#);
            assert_eq!(read(&text, &mut last), refused, "{message}");
        }
        for text in ["", "[]", "7", r#"{"type":"keyframe"}"#, r#"{"seq":-1}"#] {
            let refused = Given::Refuse {
                seq: None,
                code: Code::InvalidRequest,
            };
            assert_eq!(read(text, &mut last), refused, "{text}");
        }
    }

    #[test]
    fn android_back_has_its_own_action() {
        let request = Input::Button {
            button: "back".into(),
        }
        .request()
        .unwrap();
        assert_eq!(request.tool, "go_back");
        assert!(request.arguments.is_empty());
        assert!(request.operation().is_some());
    }

    #[test]
    fn every_step_is_a_tool_the_hold_has() {
        for input in [
            Input::Key {
                key: "return".into(),
            },
            Input::Text { text: "a".into() },
            Input::Button {
                button: "home".into(),
            },
            Input::Scroll {
                direction: "down".into(),
                distance: Some(0.5),
            },
            Input::Orientation {
                orientation: "landscape_left".into(),
            },
        ] {
            assert!(input.request().unwrap().operation().is_some());
        }
    }
}
