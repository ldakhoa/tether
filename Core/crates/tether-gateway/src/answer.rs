//! The replies of the protocol.

use serde_json::{Value, json};

/// Why a command failed, in the words the tool knows (`code`) and in a sentence.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
    pub hint: Option<String>,
    /// Whether the action reached the device, `no` or `unknown`. The tool repeats an action by
    /// itself only after a `no`.
    dispatched: &'static str,
}

impl Refusal {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
            dispatched: "no",
        }
    }

    /// The action was sent, and it may have changed the device.
    pub fn after_sending(mut self) -> Self {
        self.dispatched = "unknown";
        self
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// The answer to the call `id`.
    pub fn reply(&self, id: &Value) -> Value {
        let mut data = json!({
            "code": self.code,
            "message": self.message,
            "details": {"dispatched": self.dispatched},
        });
        if let Some(hint) = &self.hint {
            data["hint"] = json!(hint);
        }
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": -32000, "message": self.message, "data": data},
        })
    }
}

pub fn done(id: &Value, data: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": {"ok": true, "data": data}})
}
