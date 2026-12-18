//! Antigravity's driver: `antigravity acp`, the Agent Client Protocol (JSON-RPC over lines), one
//! session for the whole goal.
//!
//! Set-up: `initialize` with no client capabilities (so the agent cannot read or write files
//! through Tether, nor use a terminal), `session/new` in the empty folder with no MCP servers,
//! then `session/set_model`, after checking the session offers that model. ACP has no system
//! prompt, so it goes ahead of the first turn's text.
//!
//! A turn is `session/prompt`; its text comes as `agent_message_chunk` updates and it ends with
//! the prompt's response. The model has nothing to use: a permission request is answered with
//! a refusal, any other request with an error, and a tool call ends the goal.

use std::path::Path;

use serde_json::{Value, json};

use super::model::{Event, ModelSetup, Protocol, Reaction, json_line};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Stage {
    Initializing,
    CreatingSession,
    SettingModel { session: String },
    Ready { session: String },
}

pub struct AntigravityProtocol {
    model: String,
    /// The system prompt, until the first turn carries it.
    system: Option<String>,
    folder: String,
    stage: Stage,
    next_id: u64,
    waiting_for: u64,
    /// The message being written, to put a line break between messages.
    message: Option<String>,
    said: bool,
}

impl AntigravityProtocol {
    pub fn new(setup: &ModelSetup) -> Self {
        Self {
            model: setup.model.clone(),
            system: Some(setup.system.clone()),
            folder: String::new(),
            stage: Stage::Initializing,
            next_id: 1,
            waiting_for: 0,
            message: None,
            said: false,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> String {
        let id = self.next_id;
        self.next_id += 1;
        self.waiting_for = id;
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
    }

    fn session(&self) -> Option<&str> {
        match &self.stage {
            Stage::SettingModel { session } | Stage::Ready { session } => Some(session),
            _ => None,
        }
    }

    fn response(&mut self, id: u64, message: &Value) -> Reaction {
        if id != self.waiting_for {
            return Reaction::default();
        }
        if let Some(error) = message.get("error") {
            let text = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("an error with no message");
            let what = match self.stage {
                Stage::Initializing => "initialize",
                Stage::CreatingSession => "session/new",
                Stage::SettingModel { .. } => "session/set_model",
                Stage::Ready { .. } => "session/prompt",
            };
            return Reaction::failed(format!("{what} was refused: {text}"));
        }
        let result = message.get("result").cloned().unwrap_or(Value::Null);
        match self.stage.clone() {
            Stage::Initializing => {
                self.stage = Stage::CreatingSession;
                let folder = self.folder.clone();
                Reaction::write(
                    self.request("session/new", json!({"cwd": folder, "mcpServers": []})),
                )
            }
            Stage::CreatingSession => {
                let Some(session) = result.get("sessionId").and_then(Value::as_str) else {
                    return Reaction::failed("session/new returned no session id");
                };
                let offered: Vec<&str> = result
                    .pointer("/models/availableModels")
                    .and_then(Value::as_array)
                    .map(|models| {
                        models
                            .iter()
                            .filter_map(|model| model.get("modelId").and_then(Value::as_str))
                            .collect()
                    })
                    .unwrap_or_default();
                if !offered.is_empty() && !offered.contains(&self.model.as_str()) {
                    return Reaction::failed(format!(
                        "it does not offer the model {}; it offers {}",
                        self.model,
                        offered.join(", ")
                    ));
                }
                self.stage = Stage::SettingModel {
                    session: session.to_owned(),
                };
                let model = self.model.clone();
                Reaction::write(self.request(
                    "session/set_model",
                    json!({"sessionId": session, "modelId": model}),
                ))
            }
            Stage::SettingModel { session } => {
                self.stage = Stage::Ready { session };
                Reaction::event(Event::Ready)
            }
            Stage::Ready { .. } => {
                let reason = result
                    .get("stopReason")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if reason == "end_turn" {
                    Reaction::event(Event::End)
                } else {
                    Reaction::failed(format!(
                        "the model's turn stopped early ({})",
                        if reason.is_empty() {
                            "no reason given"
                        } else {
                            reason
                        }
                    ))
                }
            }
        }
    }

    fn update(&mut self, params: &Value) -> Reaction {
        let session = params.get("sessionId").and_then(Value::as_str);
        if session.is_some() && session != self.session() {
            return Reaction::default();
        }
        let Some(update) = params.get("update") else {
            return Reaction::default();
        };
        match update.get("sessionUpdate").and_then(Value::as_str) {
            Some("agent_message_chunk") => {
                let Some(text) = update.pointer("/content/text").and_then(Value::as_str) else {
                    return Reaction::default();
                };
                let message = update
                    .get("messageId")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let mut chunk = String::new();
                if self.said && message.is_some() && message != self.message {
                    chunk.push('\n');
                }
                self.message = message;
                chunk.push_str(text);
                if chunk.is_empty() {
                    return Reaction::default();
                }
                self.said = true;
                Reaction::event(Event::Text(chunk))
            }
            Some("tool_call") => {
                let title = update
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("untitled");
                let cancel = self.session().map(|session| {
                    json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": session}})
                        .to_string()
                });
                Reaction {
                    write: cancel.into_iter().collect(),
                    events: vec![Event::Failed(format!(
                        "the model began a tool call ({title}), which a goal's model must not make"
                    ))],
                }
            }
            _ => Reaction::default(),
        }
    }
}

impl Protocol for AntigravityProtocol {
    fn arguments(&self) -> Vec<String> {
        vec!["acp".into()]
    }

    fn start(&mut self, folder: &Path) -> Reaction {
        self.folder = folder.display().to_string();
        Reaction::write(self.request(
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": {}}),
        ))
    }

    fn send(&mut self, text: &str) -> Vec<String> {
        self.message = None;
        self.said = false;
        let text = match self.system.take() {
            Some(system) => format!("{system}\n\n---\n\n{text}"),
            None => text.to_owned(),
        };
        let session = self.session().unwrap_or_default().to_owned();
        vec![self.request(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]}),
        )]
    }

    fn read(&mut self, line: &str) -> Reaction {
        let message = match json_line(line) {
            Ok(message) => message,
            Err(error) => return Reaction::failed(error),
        };
        let id = message.get("id");
        let method = message.get("method").and_then(Value::as_str);
        match (id, method) {
            (Some(id), Some("session/request_permission")) => {
                // Refuse once, by the option the agent offers for that, or cancel.
                let reject = message
                    .pointer("/params/options")
                    .and_then(Value::as_array)
                    .and_then(|options| {
                        options.iter().find(|option| {
                            option
                                .get("kind")
                                .and_then(Value::as_str)
                                .is_some_and(|kind| kind.starts_with("reject"))
                        })
                    })
                    .and_then(|option| option.get("optionId").cloned());
                let outcome = match reject {
                    Some(option) => json!({"outcome": "selected", "optionId": option}),
                    None => json!({"outcome": "cancelled"}),
                };
                Reaction::write(
                    json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}})
                        .to_string(),
                )
            }
            (Some(id), Some(method)) => Reaction::write(
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {"code": -32601, "message": format!("{method} is not available to this client")},
                })
                .to_string(),
            ),
            (Some(id), None) => match id.as_u64() {
                Some(id) => self.response(id, &message),
                None => Reaction::default(),
            },
            (None, Some("session/update")) => {
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                self.update(&params)
            }
            _ => Reaction::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::ModelSource;
    use super::super::model::tests::{feed, setup, text_of};
    use super::*;

    /// A session as Antigravity 1.6 writes it, shortened and with made-up ids.
    const INITIALIZED: &str = r#"{"jsonrpc":"2.0","result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true,"audio":true,"embeddedContext":true}},"authMethods":[]},"id":1}"#;
    const SESSION: &str = r#"{"jsonrpc":"2.0","result":{"sessionId":"00000000-0000-0000-0000-00000000A001","models":{"availableModels":[{"modelId":"gemini-4-neon-high","name":"Gemini 4 Neon (High)"},{"modelId":"gemini-4-hydrogen-low","name":"Gemini 4 Hydrogen (Low)"}],"currentModelId":"gemini-4-neon-high"}},"id":2}"#;
    const MODEL_SET: &str = r#"{"jsonrpc":"2.0","result":{},"id":3}"#;
    const CONFIG_UPDATE: &str = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"00000000-0000-0000-0000-00000000A001","update":{"sessionUpdate":"config_option_update","configOptions":[]}}}"#;
    const COMMANDS: &str = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"00000000-0000-0000-0000-00000000A001","update":{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"goal","description":"Run until the specified goal is completely finished."}]}}}"#;
    const USAGE: &str = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"00000000-0000-0000-0000-00000000A001","update":{"sessionUpdate":"usage_update","used":0,"size":1048576}}}"#;
    const TITLE: &str = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"00000000-0000-0000-0000-00000000A001","update":{"sessionUpdate":"session_info_update","title":"Writing Device Commands"}}}"#;

    fn chunk(text: &str, message: &str) -> String {
        json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "00000000-0000-0000-0000-00000000A001", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}, "messageId": message}}}).to_string()
    }

    fn started() -> AntigravityProtocol {
        let mut protocol = AntigravityProtocol::new(&setup(ModelSource::Antigravity));
        protocol.start(Path::new("/private/tmp/tether-goal-0"));
        let reaction = feed(&mut protocol, &[INITIALIZED, SESSION, MODEL_SET]);
        assert_eq!(reaction.events, vec![Event::Ready]);
        protocol
    }

    #[test]
    fn set_up_opens_a_session_in_the_empty_folder_with_no_servers_and_sets_the_model() {
        let mut protocol = AntigravityProtocol::new(&setup(ModelSource::Antigravity));
        assert_eq!(protocol.arguments(), vec!["acp"]);
        let first = protocol.start(Path::new("/private/tmp/tether-goal-0"));
        assert_eq!(
            first.write,
            vec![
                r#"{"id":1,"jsonrpc":"2.0","method":"initialize","params":{"clientCapabilities":{},"protocolVersion":1}}"#
            ]
        );
        let new: Value = serde_json::from_str(&protocol.read(INITIALIZED).write[0]).unwrap();
        assert_eq!(new["method"], "session/new");
        assert_eq!(
            new["params"],
            json!({"cwd": "/private/tmp/tether-goal-0", "mcpServers": []})
        );
        let set: Value = serde_json::from_str(&protocol.read(SESSION).write[0]).unwrap();
        assert_eq!(set["method"], "session/set_model");
        assert_eq!(
            set["params"],
            json!({"sessionId": "00000000-0000-0000-0000-00000000A001", "modelId": "gemini-4-hydrogen-low"})
        );
        assert_eq!(protocol.read(MODEL_SET).events, vec![Event::Ready]);
    }

    #[test]
    fn a_model_the_session_does_not_offer_is_named_with_the_ones_it_does() {
        let mut goal = setup(ModelSource::Antigravity);
        goal.model = "gemini-9".into();
        let mut protocol = AntigravityProtocol::new(&goal);
        protocol.start(Path::new("/private/tmp/tether-goal-0"));
        let reaction = feed(&mut protocol, &[INITIALIZED, SESSION]);
        assert_eq!(
            reaction.events,
            vec![Event::Failed(
                "it does not offer the model gemini-9; it offers gemini-4-neon-high, gemini-4-hydrogen-low".into()
            )]
        );
    }

    #[test]
    fn the_first_turn_carries_the_system_prompt_and_each_turn_ends_with_its_response() {
        let mut protocol = started();
        let first: Value = serde_json::from_str(&protocol.send("Goal: sign in")[0]).unwrap();
        assert_eq!(first["method"], "session/prompt");
        assert_eq!(
            first["params"]["prompt"][0]["text"],
            "You write device commands.\n\n---\n\nGoal: sign in"
        );
        let id = first["id"].as_u64().unwrap();
        let reaction = feed(
            &mut protocol,
            &[
                CONFIG_UPDATE,
                COMMANDS,
                USAGE,
                TITLE,
                &chunk("tap \"Sign", "step-1"),
                &chunk(" In\"", "step-1"),
                &chunk("back", "step-2"),
                &format!(
                    r#"{{"jsonrpc":"2.0","result":{{"stopReason":"end_turn","usage":{{"inputTokens":12117,"outputTokens":37}}}},"id":{id}}}"#
                ),
            ],
        );
        assert_eq!(text_of(&reaction.events), "tap \"Sign In\"\nback");
        assert_eq!(reaction.events.last(), Some(&Event::End));
        let second: Value = serde_json::from_str(&protocol.send("Result")[0]).unwrap();
        assert_eq!(second["params"]["prompt"][0]["text"], "Result");
        let stopped = protocol.read(&format!(
            r#"{{"jsonrpc":"2.0","result":{{"stopReason":"max_tokens"}},"id":{}}}"#,
            second["id"]
        ));
        assert_eq!(
            stopped.events,
            vec![Event::Failed(
                "the model's turn stopped early (max_tokens)".into()
            )]
        );
    }

    #[test]
    fn permission_is_refused_other_requests_fail_and_a_tool_call_ends_the_goal() {
        let mut protocol = started();
        protocol.send("Goal");
        let permission = protocol.read(r#"{"jsonrpc":"2.0","id":7,"method":"session/request_permission","params":{"sessionId":"00000000-0000-0000-0000-00000000A001","options":[{"optionId":"allow","kind":"allow_once","name":"Allow"},{"optionId":"no","kind":"reject_once","name":"Reject"}],"toolCall":{"toolCallId":"t1"}}}"#);
        assert_eq!(
            permission.write,
            vec![
                r#"{"id":7,"jsonrpc":"2.0","result":{"outcome":{"optionId":"no","outcome":"selected"}}}"#
            ]
        );
        let read = protocol.read(r#"{"jsonrpc":"2.0","id":8,"method":"fs/read_text_file","params":{"path":"/etc/hosts"}}"#);
        let error: Value = serde_json::from_str(&read.write[0]).unwrap();
        assert_eq!(error["error"]["code"], -32601);
        let tool = protocol.read(r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"00000000-0000-0000-0000-00000000A001","update":{"sessionUpdate":"tool_call","toolCallId":"t2","title":"Read file","status":"pending"}}}"#);
        assert_eq!(
            tool.write,
            vec![
                r#"{"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"00000000-0000-0000-0000-00000000A001"}}"#
            ]
        );
        assert_eq!(
            tool.events,
            vec![Event::Failed(
                "the model began a tool call (Read file), which a goal's model must not make"
                    .into()
            )]
        );
    }
}
