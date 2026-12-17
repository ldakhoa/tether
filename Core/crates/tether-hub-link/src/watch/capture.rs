use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{Action, Activity, Status};
use crate::agent::{ACTIVITY, Request};

pub const ENABLED: &str = "capture-v1";
const YAML_LIMIT: usize = 32 * 1024;

#[cfg(test)]
mod tests;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verification {
    pub flow: usize,
    pub attempt: usize,
    pub refined: bool,
    pub steps: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    Unavailable {},
    Failed {
        step: usize,
    },
    Passed {
        #[serde(skip_serializing_if = "Option::is_none")]
        yaml: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        oversized: bool,
    },
}

impl Outcome {
    pub fn passed(source: Option<&str>) -> Self {
        let oversized = source.is_some_and(|yaml| json!(yaml).to_string().len() > YAML_LIMIT);
        Self::Passed {
            yaml: source.filter(|_| !oversized).map(str::to_owned),
            oversized,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "capture", rename_all = "snake_case", deny_unknown_fields)]
pub enum Marker {
    Enable { exports: bool },
    Verify { verification: Verification },
    Result { flow: usize, result: Outcome },
}

impl Marker {
    pub fn request(self) -> Request {
        let Value::Object(arguments) = json!(self) else {
            unreachable!()
        };
        Request {
            tool: ACTIVITY.into(),
            arguments,
        }
    }
}

#[derive(Default)]
pub struct Session {
    exports: Option<bool>,
    last_flow: usize,
    active: Option<Replay>,
    original: Option<Replay>,
}

struct Replay {
    verification: Verification,
    passed: usize,
    running: Option<Action>,
    failed: bool,
}

impl Replay {
    fn step(&mut self, activity: Activity) -> Option<Value> {
        if self.failed
            || activity.direct
            || activity.flow as usize != self.verification.flow
            || activity.step as usize != self.passed + 1
            || self.passed >= self.verification.steps
            || (self.passed == 0 && activity.action != Action::ClearState)
            || self
                .running
                .as_ref()
                .is_some_and(|action| *action != activity.action)
        {
            return None;
        }
        let mut event = json!(activity);
        match activity.status {
            Status::Running => self.running = Some(activity.action),
            _ if self.running.is_none() => return None,
            Status::Passed => {
                self.running = None;
                self.passed += 1;
            }
            Status::Failed => self.failed = true,
        }
        event["verification"] = json!(self.verification);
        Some(event)
    }

    fn accepts(&self, result: &Outcome, exports: bool) -> bool {
        match result {
            Outcome::Unavailable {} => self.passed == 0 && self.running.is_none(),
            Outcome::Failed { step } => self.failed && *step == self.passed + 1,
            Outcome::Passed { yaml, oversized } => {
                self.passed == self.verification.steps
                    && (!oversized || (exports && yaml.is_none()))
                    && yaml.as_ref().is_none_or(|text| {
                        exports
                            && json!(text).to_string().len() <= YAML_LIMIT
                            && text.starts_with(&format!(
                                "# MCP capture verified on try {} (",
                                self.verification.attempt
                            ))
                    })
            }
        }
    }
}

pub enum Update {
    Enabled,
    Broadcast(Value),
}

impl Session {
    pub fn accept(&mut self, mut fields: Map<String, Value>) -> Option<Update> {
        if !fields.contains_key("capture") {
            let test = fields.remove("test");
            let activity = Activity::parse(&Value::Object(fields).to_string())?;
            let event = if let Some(group) = test {
                if self.exports.is_none()
                    || self.active.is_some()
                    || !(1..=u32::MAX as u64).contains(&group.as_u64()?)
                {
                    return None;
                }
                let mut event = json!(activity);
                event["test"] = group;
                event
            } else if let Some(replay) = &mut self.active {
                replay.step(activity)?
            } else {
                json!(activity)
            };
            return Some(Update::Broadcast(event));
        }
        let marker = serde_json::from_value(Value::Object(fields)).ok()?;
        match marker {
            Marker::Enable { exports } if self.exports.is_none() => {
                self.exports = Some(exports);
                Some(Update::Enabled)
            }
            Marker::Verify { verification } => {
                let exports = self.exports?;
                if verification.flow <= self.last_flow
                    || verification.flow > u32::MAX as usize
                    || !(1..=u32::MAX as usize).contains(&verification.attempt)
                    || !(2..=u32::MAX as usize).contains(&verification.steps)
                    || verification.name.as_ref().is_some_and(|name| {
                        !exports
                            || name.len() > 128
                            || name.trim().is_empty()
                            || name.chars().any(char::is_control)
                    })
                {
                    return None;
                }
                if let Some(first) = &self.active {
                    if !verification.refined
                        || first.verification.refined
                        || first.passed != first.verification.steps
                        || first.verification.attempt != verification.attempt
                        || first.verification.name != verification.name
                    {
                        return None;
                    }
                    self.original = self.active.take();
                } else if verification.refined {
                    return None;
                }
                self.last_flow = verification.flow;
                let event = json!({"verification":verification});
                self.active = Some(Replay {
                    verification,
                    passed: 0,
                    running: None,
                    failed: false,
                });
                Some(Update::Broadcast(event))
            }
            Marker::Result { flow, result } => {
                let slot = if self.original.is_some() {
                    &mut self.original
                } else {
                    &mut self.active
                };
                let replay = slot.as_ref()?;
                if replay.verification.flow != flow || !replay.accepts(&result, self.exports?) {
                    return None;
                }
                let event = json!({"verification":replay.verification, "result":result});
                *slot = None;
                Some(Update::Broadcast(event))
            }
            _ => None,
        }
    }
}
