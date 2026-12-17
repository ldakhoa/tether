use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const LIMIT: usize = 64;
pub const BODY_LIMIT: usize = 64 * 1024;
pub const UNSUPPORTED: &str = "This device does not support accessibility hit testing.";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Frame {
    fn valid(self) -> bool {
        self.x.abs() <= 1e6
            && self.y.abs() <= 1e6
            && self.width > 0.0
            && self.width <= 1e6
            && self.height > 0.0
            && self.height <= 1e6
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    pub role: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub centre_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_role: Option<String>,
    pub frame: Frame,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub targets: Vec<Target>,
}

impl Query {
    pub fn valid(&self) -> bool {
        (1..=LIMIT).contains(&self.targets.len())
            && self.targets.iter().all(|target| {
                !target.role.trim().is_empty()
                    && target.role.len() <= 256
                    && target
                        .raw_role
                        .as_ref()
                        .is_none_or(|role| role.len() <= 256)
                    && target
                        .label
                        .as_ref()
                        .is_none_or(|label| label.len() <= 8192)
                    && target.identifier.as_ref().is_none_or(|id| id.len() <= 1024)
                    && (target
                        .label
                        .as_ref()
                        .is_some_and(|label| !label.trim().is_empty())
                        || target
                            .identifier
                            .as_ref()
                            .is_some_and(|id| !id.trim().is_empty()))
                    && target.frame.valid()
            })
    }
}

pub fn schema() -> Value {
    json!({
        "type":"array", "minItems":1, "maxItems":LIMIT,
        "description":"Instead of a tree, check touch points without sending input. Copy role, label or identifier and frame in display points from a snapshot. Returns results in order.",
        "items":{
            "type":"object", "additionalProperties":false, "required":["role","frame"],
            "anyOf":[{"required":["label"]},{"required":["identifier"]}],
            "properties":{
                "role":{"type":"string"},"rawRole":{"type":"string"},
                "centreOnly":{"type":"boolean","description":"Check only the centre of this element, without trying alternative points."},
                "label":{"type":"string"},"identifier":{"type":"string"},
                "frame":{"type":"object","additionalProperties":false,"required":["x","y","width","height"],
                    "properties":{"x":{"type":"number"},"y":{"type":"number"},
                        "width":{"type":"number","exclusiveMinimum":0},"height":{"type":"number","exclusiveMinimum":0}}}
            }
        }
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase", deny_unknown_fields)]
pub enum Outcome {
    Reachable {
        point: [f64; 2],
        #[serde(rename = "atCentre")]
        at_centre: bool,
        frame: Frame,
    },
    Occluded {
        #[serde(skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    Offscreen,
    Missing {
        candidates: usize,
    },
    Unknown {
        reason: String,
    },
}

impl Outcome {
    pub fn unknown(reason: &str) -> Self {
        Self::Unknown {
            reason: reason.into(),
        }
    }

    pub fn valid(&self) -> bool {
        match self {
            Self::Reachable {
                point: [horizontal, vertical],
                frame,
                ..
            } => {
                frame.valid()
                    && frame.x >= 0.0
                    && frame.y >= 0.0
                    && *horizontal >= frame.x
                    && *horizontal < frame.x + frame.width
                    && *vertical >= frame.y
                    && *vertical < frame.y + frame.height
            }
            Self::Occluded { by } => by.as_ref().is_none_or(|name| name.len() <= 512),
            Self::Unknown { reason } => !reason.is_empty() && reason.len() <= 512,
            Self::Missing { candidates } => *candidates <= 1_000_000,
            Self::Offscreen => true,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub results: Vec<Outcome>,
}
