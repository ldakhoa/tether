//! Codex's driver: `codex app-server`, JSON-RPC over lines, one thread for the whole goal.
//!
//! Set-up: `initialize`, then `initialized`, then `config/read` to learn the MCP servers the
//! person configured, then `thread/start` with every one of them turned off (`mcp_servers.<name>.
//! enabled = false`: starting the program with an empty server table does not stop them), an
//! ephemeral thread, no approvals and a read-only sandbox. The program itself starts with its
//! shell, web search, apps, plugins, hooks and other tools disabled. Should a server start for
//! the thread anyway, the driver stops before anything is sent.
//!
//! A turn is `turn/start`; its text comes as `item/agentMessage/delta` and it ends with
//! `turn/completed`. Requests from the program (approvals and the like) are refused: the model
//! has nothing to run.

use std::path::Path;

use serde_json::{Value, json};

use super::model::{Event, ModelSetup, Protocol, Reaction, json_line};

/// Features that give the model something to run, turned off at start.
const DISABLED_FEATURES: [&str; 15] = [
    "shell_tool",
    "unified_exec",
    "apps",
    "browser_use",
    "browser_use_external",
    "in_app_browser",
    "computer_use",
    "image_generation",
    "multi_agent",
    "plugins",
    "hooks",
    "tool_suggest",
    "goals",
    "sleep_tool",
    "skill_search",
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Stage {
    Initializing,
    ReadingConfig,
    StartingThread,
    Ready { thread: String },
}

pub struct CodexProtocol {
    model: String,
    effort: Option<String>,
    system: String,
    /// The empty folder the program runs in, given to `start`.
    folder: String,
    stage: Stage,
    next_id: u64,
    /// The id of the request that set up the stage, or of the current turn's `turn/start`.
    waiting_for: u64,
    /// The message item being written, to put a line break between messages.
    item: Option<String>,
    said: bool,
}

impl CodexProtocol {
    pub fn new(setup: &ModelSetup) -> Self {
        Self {
            model: setup.model.clone(),
            effort: setup.effort.clone(),
            system: setup.system.clone(),
            folder: ".".into(),
            stage: Stage::Initializing,
            next_id: 1,
            waiting_for: 0,
            item: None,
            said: false,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> String {
        let id = self.next_id;
        self.next_id += 1;
        self.waiting_for = id;
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
    }

    fn thread(&self) -> Option<&str> {
        match &self.stage {
            Stage::Ready { thread } => Some(thread),
            _ => None,
        }
    }

    /// The answer to a response to one of this driver's requests.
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
                Stage::ReadingConfig => "config/read",
                Stage::StartingThread => "thread/start",
                Stage::Ready { .. } => "turn/start",
            };
            return Reaction::failed(format!("{what} was refused: {text}"));
        }
        let result = message.get("result").cloned().unwrap_or(Value::Null);
        match self.stage.clone() {
            Stage::Initializing => {
                self.stage = Stage::ReadingConfig;
                let initialized = json!({"jsonrpc": "2.0", "method": "initialized"}).to_string();
                let read = self.request("config/read", json!({"cwd": self.folder}));
                Reaction {
                    write: vec![initialized, read],
                    events: Vec::new(),
                }
            }
            Stage::ReadingConfig => {
                let servers: Vec<String> = result
                    .pointer("/config/mcp_servers")
                    .and_then(Value::as_object)
                    .map(|servers| servers.keys().cloned().collect())
                    .unwrap_or_default();
                let mut config = serde_json::Map::new();
                for name in servers {
                    config.insert(format!("mcp_servers.{name}.enabled"), json!(false));
                }
                self.stage = Stage::StartingThread;
                let start = self.request(
                    "thread/start",
                    json!({
                        "model": self.model,
                        "cwd": self.folder,
                        "ephemeral": true,
                        "baseInstructions": self.system,
                        "approvalPolicy": "never",
                        "sandbox": "read-only",
                        "config": config,
                    }),
                );
                Reaction::write(start)
            }
            Stage::StartingThread => {
                let Some(thread) = result.pointer("/thread/id").and_then(Value::as_str) else {
                    return Reaction::failed("thread/start returned no thread id");
                };
                self.stage = Stage::Ready {
                    thread: thread.to_owned(),
                };
                Reaction::event(Event::Ready)
            }
            // `turn/start` answers at once; the turn ends with `turn/completed`.
            Stage::Ready { .. } => Reaction::default(),
        }
    }

    fn notification(&mut self, method: &str, params: &Value) -> Reaction {
        let ours = |params: &Value| {
            let thread = params.get("threadId").and_then(Value::as_str);
            thread.is_none() || thread == self.thread()
        };
        match method {
            "mcpServer/startupStatus/updated" => Reaction::failed(format!(
                "it started an MCP server ({}) for the goal's model, which must have none; nothing was sent to it",
                params
                    .get("name")
                    .or_else(|| params.get("serverName"))
                    .and_then(Value::as_str)
                    .unwrap_or("unnamed")
            )),
            "item/agentMessage/delta" if ours(params) => {
                let delta = params.get("delta").and_then(Value::as_str).unwrap_or("");
                let item = params
                    .get("itemId")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let mut text = String::new();
                if self.said && item.is_some() && item != self.item {
                    text.push('\n');
                }
                self.item = item;
                text.push_str(delta);
                if text.is_empty() {
                    return Reaction::default();
                }
                self.said = true;
                Reaction::event(Event::Text(text))
            }
            "turn/completed" if ours(params) => {
                let status = params
                    .pointer("/turn/status")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                match status {
                    "completed" => Reaction::event(Event::End),
                    other => {
                        let why = params
                            .pointer("/turn/error/message")
                            .and_then(Value::as_str)
                            .unwrap_or("no reason given");
                        Reaction::failed(format!("the model's turn ended {other}: {why}"))
                    }
                }
            }
            "error" if ours(params) => {
                if params.get("willRetry").and_then(Value::as_bool) == Some(true) {
                    return Reaction::default();
                }
                let why = params
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("no reason given");
                Reaction::failed(format!("the model's turn failed: {why}"))
            }
            _ => Reaction::default(),
        }
    }
}

impl Protocol for CodexProtocol {
    fn arguments(&self) -> Vec<String> {
        let mut arguments: Vec<String> = vec![
            "app-server".into(),
            "-c".into(),
            "web_search=\"disabled\"".into(),
            "-c".into(),
            "approval_policy=\"never\"".into(),
            "-c".into(),
            "sandbox_mode=\"read-only\"".into(),
            // The person's AGENTS.md files are instructions for coding, not for this model.
            "-c".into(),
            "project_doc_max_bytes=0".into(),
        ];
        for feature in DISABLED_FEATURES {
            arguments.push("--disable".into());
            arguments.push(feature.into());
        }
        arguments
    }

    fn start(&mut self, folder: &Path) -> Reaction {
        self.folder = folder.display().to_string();
        let initialize = self.request(
            "initialize",
            json!({"clientInfo": {"name": "tether", "title": "Tether", "version": env!("CARGO_PKG_VERSION")}}),
        );
        Reaction::write(initialize)
    }

    fn send(&mut self, text: &str) -> Vec<String> {
        self.item = None;
        self.said = false;
        let thread = self.thread().unwrap_or_default().to_owned();
        let mut params = json!({
            "threadId": thread,
            "input": [{"type": "text", "text": text}],
        });
        if let Some(effort) = &self.effort {
            params["effort"] = json!(effort);
        }
        vec![self.request("turn/start", params)]
    }

    fn read(&mut self, line: &str) -> Reaction {
        let message = match json_line(line) {
            Ok(message) => message,
            Err(error) => return Reaction::failed(error),
        };
        let id = message.get("id");
        let method = message.get("method").and_then(Value::as_str);
        match (id, method) {
            // A request from the program: nothing here answers one.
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
            (None, Some(method)) => {
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                self.notification(method, &params)
            }
            (None, None) => Reaction::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::ModelSource;
    use super::super::model::tests::{feed, setup, text_of};
    use super::*;

    /// The start of a session as Codex 0.171 writes it, shortened and with made-up ids and paths.
    const INITIALIZED: &str = r#"{"id":1,"result":{"userAgent":"tether/0.171.0 (Mac OS 27.2.1; arm64)","codexHome":"/Users/someone/.codex","platformFamily":"unix","platformOs":"macos"}}"#;
    const REMOTE_STATUS: &str = r#"{"method":"remoteControl/status/changed","params":{"status":"disabled","serverName":"example.com","installationId":"00000000-0000-0000-0000-00000000A001","environmentId":null},"emittedAtMs":1797596254938}"#;
    const CONFIG: &str = r#"{"id":2,"result":{"config":{"model":"gpt-default","approval_policy":"never","sandbox_mode":"read-only","web_search":"disabled","mcp_servers":{"tether":{"command":"/Users/someone/bin/tether-mcp"},"node_repl":{"command":"node"}}}}}"#;
    const THREAD: &str = r#"{"id":3,"result":{"thread":{"id":"00000000-0000-0000-0000-00000000A002","environments":[{"environmentId":"local","cwd":"/private/tmp/tether-goal-0"}]}}}"#;
    const THREAD_STARTED: &str = r#"{"method":"thread/started","params":{"thread":{"id":"00000000-0000-0000-0000-00000000A002"}}}"#;
    const ACCOUNT: &str = r#"{"method":"account/updated","params":{"authMode":"chatgpt","reason":"workspaceRoutingReady"},"emittedAtMs":1797596256101}"#;

    fn started() -> CodexProtocol {
        let mut protocol = CodexProtocol::new(&setup(ModelSource::Codex));
        protocol.start(Path::new("/private/tmp/tether-goal-0"));
        let reaction = feed(
            &mut protocol,
            &[
                INITIALIZED,
                REMOTE_STATUS,
                CONFIG,
                THREAD,
                THREAD_STARTED,
                ACCOUNT,
            ],
        );
        assert_eq!(reaction.events, vec![Event::Ready]);
        protocol
    }

    #[test]
    fn set_up_reads_the_config_and_starts_a_thread_with_every_server_off() {
        let mut protocol = CodexProtocol::new(&setup(ModelSource::Codex));
        let first = protocol.start(Path::new("/private/tmp/tether-goal-0"));
        let initialize: Value = serde_json::from_str(&first.write[0]).unwrap();
        assert_eq!(initialize["method"], "initialize");
        assert_eq!(initialize["id"], 1);
        let after_initialize = protocol.read(INITIALIZED);
        assert_eq!(after_initialize.write.len(), 2);
        assert_eq!(
            after_initialize.write[0],
            r#"{"jsonrpc":"2.0","method":"initialized"}"#
        );
        let read: Value = serde_json::from_str(&after_initialize.write[1]).unwrap();
        assert_eq!(read["method"], "config/read");
        assert!(protocol.read(REMOTE_STATUS).write.is_empty());
        let after_config = protocol.read(CONFIG);
        let start: Value = serde_json::from_str(&after_config.write[0]).unwrap();
        assert_eq!(start["method"], "thread/start");
        assert_eq!(start["params"]["model"], "gpt-6.1-terra");
        assert_eq!(start["params"]["ephemeral"], true);
        assert_eq!(start["params"]["approvalPolicy"], "never");
        assert_eq!(start["params"]["sandbox"], "read-only");
        assert_eq!(
            start["params"]["baseInstructions"],
            "You write device commands."
        );
        assert_eq!(
            start["params"]["config"],
            json!({"mcp_servers.tether.enabled": false, "mcp_servers.node_repl.enabled": false})
        );
        assert_eq!(protocol.read(THREAD).events, vec![Event::Ready]);
    }

    #[test]
    fn the_program_starts_with_its_tools_off() {
        let arguments = CodexProtocol::new(&setup(ModelSource::Codex)).arguments();
        assert_eq!(arguments[0], "app-server");
        for disabled in ["shell_tool", "apps", "plugins", "hooks", "computer_use"] {
            assert!(
                arguments
                    .windows(2)
                    .any(|pair| pair[0] == "--disable" && pair[1] == disabled),
                "{disabled}"
            );
        }
        assert!(arguments.iter().any(|a| a == "web_search=\"disabled\""));
        assert!(arguments.iter().any(|a| a == "project_doc_max_bytes=0"));
    }

    #[test]
    fn a_turn_streams_its_message_and_ends_when_completed() {
        let mut protocol = started();
        let sent: Value = serde_json::from_str(&protocol.send("Goal: sign in")[0]).unwrap();
        assert_eq!(sent["method"], "turn/start");
        assert_eq!(
            sent["params"]["threadId"],
            "00000000-0000-0000-0000-00000000A002"
        );
        assert_eq!(sent["params"]["effort"], "medium");
        assert_eq!(sent["params"]["input"][0]["text"], "Goal: sign in");
        let id = sent["id"].as_u64().unwrap();
        let reaction = feed(
            &mut protocol,
            &[
                &format!(
                    r#"{{"id":{id},"result":{{"turn":{{"id":"turn-1","status":"inProgress","items":[]}}}}}}"#
                ),
                r#"{"method":"turn/started","params":{"threadId":"00000000-0000-0000-0000-00000000A002","turn":{"id":"turn-1","status":"inProgress","items":[]}}}"#,
                r#"{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"00000000-0000-0000-0000-00000000A002","turnId":"turn-1","itemId":"r1","delta":"Thinking"}}"#,
                r#"{"method":"item/agentMessage/delta","params":{"threadId":"00000000-0000-0000-0000-00000000A002","turnId":"turn-1","itemId":"m1","delta":"tap \"Sign"}}"#,
                r#"{"method":"item/agentMessage/delta","params":{"threadId":"00000000-0000-0000-0000-00000000A002","turnId":"turn-1","itemId":"m1","delta":" In\""}}"#,
                r#"{"method":"item/agentMessage/delta","params":{"threadId":"00000000-0000-0000-0000-00000000A002","turnId":"turn-1","itemId":"m2","delta":"back"}}"#,
                r#"{"method":"turn/completed","params":{"threadId":"00000000-0000-0000-0000-00000000A002","turn":{"id":"turn-1","status":"completed","items":[]}}}"#,
            ],
        );
        assert_eq!(text_of(&reaction.events), "tap \"Sign In\"\nback");
        assert_eq!(reaction.events.last(), Some(&Event::End));
    }

    #[test]
    fn a_failed_turn_a_final_error_and_a_started_server_stop_the_goal() {
        let mut protocol = started();
        protocol.send("Goal");
        let failed = protocol.read(r#"{"method":"turn/completed","params":{"threadId":"00000000-0000-0000-0000-00000000A002","turn":{"id":"turn-1","status":"failed","items":[],"error":{"message":"You've hit your usage limit."}}}}"#);
        assert_eq!(
            failed.events,
            vec![Event::Failed(
                "the model's turn ended failed: You've hit your usage limit.".into()
            )]
        );
        let retrying = protocol.read(r#"{"method":"error","params":{"threadId":"00000000-0000-0000-0000-00000000A002","turnId":"turn-1","willRetry":true,"error":{"message":"stream disconnected"}}}"#);
        assert!(retrying.events.is_empty());
        let final_error = protocol.read(r#"{"method":"error","params":{"threadId":"00000000-0000-0000-0000-00000000A002","turnId":"turn-1","willRetry":false,"error":{"message":"model not found"}}}"#);
        assert_eq!(
            final_error.events,
            vec![Event::Failed(
                "the model's turn failed: model not found".into()
            )]
        );
        let server = protocol.read(r#"{"method":"mcpServer/startupStatus/updated","params":{"name":"tether","status":"starting"}}"#);
        assert!(
            matches!(&server.events[..], [Event::Failed(m)] if m.starts_with("it started an MCP server (tether)"))
        );
    }

    #[test]
    fn a_request_from_the_program_is_refused_and_a_refused_request_ends_set_up() {
        let mut protocol = started();
        let request = protocol.read(r#"{"id":"approval-1","method":"item/commandExecution/requestApproval","params":{"threadId":"00000000-0000-0000-0000-00000000A002"}}"#);
        let answer: Value = serde_json::from_str(&request.write[0]).unwrap();
        assert_eq!(answer["id"], "approval-1");
        assert_eq!(answer["error"]["code"], -32601);

        let mut fresh = CodexProtocol::new(&setup(ModelSource::Codex));
        fresh.start(Path::new("/private/tmp/tether-goal-0"));
        fresh.read(INITIALIZED);
        fresh.read(CONFIG);
        let refused =
            fresh.read(r#"{"id":3,"error":{"code":-32600,"message":"unknown model gpt-x"}}"#);
        assert_eq!(
            refused.events,
            vec![Event::Failed(
                "thread/start was refused: unknown model gpt-x".into()
            )]
        );
    }
}
