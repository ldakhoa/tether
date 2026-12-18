//! Claude Code's driver: `claude -p` with JSON lines in and out (`--input-format stream-json
//! --output-format stream-json`), one process for the whole goal, one user line per turn.
//!
//! The program runs with no tools (`--tools ""`), no MCP servers (`--strict-mcp-config` and an
//! empty `--mcp-config`), none of the person's settings files (`--setting-sources ""`), no slash
//! commands, no saved session, and `--safe-mode`, which leaves out the person's memory files and
//! hooks. Its first line after a turn is sent (`system`/`init`) lists its tools and servers, and
//! the driver refuses to go on unless both are empty.

use std::path::Path;

use serde_json::{Value, json};

use super::model::{Event, ModelSetup, Protocol, Reaction, json_line};

pub struct ClaudeProtocol {
    arguments: Vec<String>,
    /// Whether this turn's text has come as it was written (`stream_event` deltas), so the whole
    /// message that follows is not sent again.
    streamed: bool,
    /// Whether anything of this turn's text has come.
    said: bool,
    /// The text block being written, to put a line break between blocks.
    block: Option<u64>,
}

impl ClaudeProtocol {
    pub fn new(setup: &ModelSetup) -> Self {
        let mut arguments: Vec<String> = [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            "--verbose",
            "--tools",
            "",
            "--setting-sources",
            "",
            "--strict-mcp-config",
            "--mcp-config",
            "{\"mcpServers\":{}}",
            "--disable-slash-commands",
            "--no-session-persistence",
            "--safe-mode",
            "--model",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        arguments.push(setup.model.clone());
        if let Some(effort) = &setup.effort {
            arguments.push("--effort".into());
            arguments.push(effort.clone());
        }
        arguments.push("--system-prompt".into());
        arguments.push(setup.system.clone());
        Self {
            arguments,
            streamed: false,
            said: false,
            block: None,
        }
    }

    fn text(&mut self, text: &str) -> Reaction {
        if text.is_empty() {
            return Reaction::default();
        }
        self.said = true;
        Reaction::event(Event::Text(text.to_owned()))
    }
}

impl Protocol for ClaudeProtocol {
    fn arguments(&self) -> Vec<String> {
        self.arguments.clone()
    }

    /// Nothing to set up: the program reads its first turn from the start.
    fn start(&mut self, _folder: &Path) -> Reaction {
        Reaction::event(Event::Ready)
    }

    fn send(&mut self, text: &str) -> Vec<String> {
        self.streamed = false;
        self.said = false;
        self.block = None;
        vec![json!({"type": "user", "message": {"role": "user", "content": text}}).to_string()]
    }

    fn read(&mut self, line: &str) -> Reaction {
        let message = match json_line(line) {
            Ok(message) => message,
            Err(error) => return Reaction::failed(error),
        };
        let kind = message.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "system" if message.get("subtype").and_then(Value::as_str) == Some("init") => {
                let listed = |key: &str| {
                    message
                        .get(key)
                        .and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .map(|item| match item {
                                    Value::String(name) => name.clone(),
                                    other => other
                                        .get("name")
                                        .and_then(Value::as_str)
                                        .unwrap_or("?")
                                        .to_owned(),
                                })
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default()
                };
                let tools = listed("tools");
                let servers = listed("mcp_servers");
                if !tools.is_empty() || !servers.is_empty() {
                    return Reaction::failed(format!(
                        "it started with tools ({}) or MCP servers ({}), which a goal's model must not have; nothing was sent to it",
                        tools.join(", "),
                        servers.join(", ")
                    ));
                }
                Reaction::default()
            }
            "stream_event" => {
                let Some(event) = message.get("event") else {
                    return Reaction::default();
                };
                match event.get("type").and_then(Value::as_str) {
                    Some("content_block_start") => {
                        let is_text = event.pointer("/content_block/type").and_then(Value::as_str)
                            == Some("text");
                        let index = event.get("index").and_then(Value::as_u64);
                        if is_text && self.said && index != self.block {
                            self.block = index;
                            return self.text("\n");
                        }
                        if is_text {
                            self.block = index;
                        }
                        Reaction::default()
                    }
                    Some("content_block_delta") => {
                        if event.pointer("/delta/type").and_then(Value::as_str)
                            != Some("text_delta")
                        {
                            return Reaction::default();
                        }
                        self.streamed = true;
                        let text = event
                            .pointer("/delta/text")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned();
                        self.text(&text)
                    }
                    _ => Reaction::default(),
                }
            }
            // The whole message: only used when the text did not come as it was written.
            "assistant" if !self.streamed => {
                let text = message
                    .pointer("/message/content")
                    .and_then(Value::as_array)
                    .map(|blocks| {
                        blocks
                            .iter()
                            .filter(|block| {
                                block.get("type").and_then(Value::as_str) == Some("text")
                            })
                            .filter_map(|block| block.get("text").and_then(Value::as_str))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default();
                let separated = if self.said && !text.is_empty() {
                    format!("\n{text}")
                } else {
                    text
                };
                self.text(&separated)
            }
            "result" => {
                let failed = message.get("is_error").and_then(Value::as_bool) == Some(true)
                    || message.get("subtype").and_then(Value::as_str) != Some("success");
                let result = message.get("result").and_then(Value::as_str).unwrap_or("");
                if failed {
                    let subtype = message
                        .get("subtype")
                        .and_then(Value::as_str)
                        .unwrap_or("error");
                    let errors = message
                        .get("errors")
                        .and_then(Value::as_array)
                        .map(|errors| {
                            errors
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join("; ")
                        })
                        .unwrap_or_default();
                    let why = [result, errors.as_str()]
                        .into_iter()
                        .find(|text| !text.trim().is_empty())
                        .unwrap_or(subtype);
                    return Reaction::failed(format!("the model's turn failed ({subtype}): {why}"));
                }
                let mut reaction = if self.said {
                    Reaction::default()
                } else {
                    self.text(result)
                };
                reaction.events.push(Event::End);
                reaction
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

    /// Two turns as Claude Code 2.1 writes them, shortened and with made-up ids.
    const INIT: &str = r#"{"type":"system","subtype":"init","cwd":"/private/tmp/tether-goal-0","session_id":"00000000-0000-0000-0000-00000000A001","tools":[],"mcp_servers":[],"model":"claude-haiku","permissionMode":"default","slash_commands":[],"apiKeySource":"none","output_style":"default","skills":[]}"#;
    const STATUS: &str = r#"{"type":"system","subtype":"status","status":"requesting","session_id":"00000000-0000-0000-0000-00000000A001"}"#;
    const MESSAGE_START: &str = r#"{"type":"stream_event","event":{"type":"message_start","message":{"model":"claude-haiku","id":"msg_1","type":"message","role":"assistant","content":[]}},"session_id":"00000000-0000-0000-0000-00000000A001"}"#;
    const BLOCK_START: &str = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}},"session_id":"00000000-0000-0000-0000-00000000A001"}"#;
    const DELTA_1: &str = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"tap \"Sign"}},"session_id":"00000000-0000-0000-0000-00000000A001"}"#;
    const DELTA_2: &str = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":" In\"\nback"}},"session_id":"00000000-0000-0000-0000-00000000A001"}"#;
    const ASSISTANT: &str = r#"{"type":"assistant","message":{"model":"claude-haiku","id":"msg_1","type":"message","role":"assistant","content":[{"type":"text","text":"tap \"Sign In\"\nback"}]},"session_id":"00000000-0000-0000-0000-00000000A001"}"#;
    const BLOCK_STOP: &str = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0},"session_id":"00000000-0000-0000-0000-00000000A001"}"#;
    const MESSAGE_STOP: &str = r#"{"type":"stream_event","event":{"type":"message_stop"},"session_id":"00000000-0000-0000-0000-00000000A001"}"#;
    const RATE_LIMIT: &str = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","rateLimitType":"seven_day"},"session_id":"00000000-0000-0000-0000-00000000A001"}"#;
    const RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":943,"num_turns":1,"result":"tap \"Sign In\"\nback","stop_reason":"end_turn","session_id":"00000000-0000-0000-0000-00000000A001"}"#;

    #[test]
    fn the_program_runs_with_no_tools_servers_or_settings_on_the_chosen_model() {
        let protocol = ClaudeProtocol::new(&setup(ModelSource::ClaudeCode));
        let arguments = protocol.arguments();
        let after = |flag: &str| {
            let index = arguments.iter().position(|a| a == flag).unwrap();
            arguments[index + 1].clone()
        };
        assert_eq!(after("--tools"), "");
        assert_eq!(after("--setting-sources"), "");
        assert_eq!(after("--mcp-config"), "{\"mcpServers\":{}}");
        assert_eq!(after("--model"), "haiku");
        assert_eq!(after("--effort"), "medium");
        assert_eq!(after("--system-prompt"), "You write device commands.");
        for flag in [
            "--strict-mcp-config",
            "--safe-mode",
            "--no-session-persistence",
            "--disable-slash-commands",
        ] {
            assert!(arguments.iter().any(|a| a == flag), "{flag}");
        }
    }

    #[test]
    fn a_streamed_turn_gives_its_text_once_then_ends() {
        let mut protocol = ClaudeProtocol::new(&setup(ModelSource::ClaudeCode));
        assert_eq!(protocol.start(Path::new("/tmp")).events, vec![Event::Ready]);
        let sent = protocol.send("Goal: sign in");
        assert_eq!(
            sent,
            vec![r#"{"message":{"content":"Goal: sign in","role":"user"},"type":"user"}"#]
        );
        let reaction = feed(
            &mut protocol,
            &[
                INIT,
                STATUS,
                MESSAGE_START,
                BLOCK_START,
                DELTA_1,
                DELTA_2,
                ASSISTANT,
                BLOCK_STOP,
                MESSAGE_STOP,
                RATE_LIMIT,
                RESULT,
            ],
        );
        assert!(reaction.write.is_empty());
        assert_eq!(text_of(&reaction.events), "tap \"Sign In\"\nback");
        assert_eq!(reaction.events.last(), Some(&Event::End));
        // The next turn starts afresh.
        protocol.send("next");
        let second = feed(&mut protocol, &[INIT, ASSISTANT, RESULT]);
        assert_eq!(text_of(&second.events), "tap \"Sign In\"\nback");
    }

    #[test]
    fn a_turn_without_partial_messages_uses_the_result() {
        let mut protocol = ClaudeProtocol::new(&setup(ModelSource::ClaudeCode));
        protocol.send("Goal");
        let reaction = feed(&mut protocol, &[INIT, RESULT]);
        assert_eq!(text_of(&reaction.events), "tap \"Sign In\"\nback");
        assert_eq!(reaction.events.last(), Some(&Event::End));
    }

    #[test]
    fn tools_or_servers_at_start_stop_the_goal() {
        let mut protocol = ClaudeProtocol::new(&setup(ModelSource::ClaudeCode));
        let with_tools = INIT.replace(
            r#""tools":[],"mcp_servers":[]"#,
            r#""tools":["Bash"],"mcp_servers":[{"name":"tether","status":"connected"}]"#,
        );
        let reaction = protocol.read(&with_tools);
        assert_eq!(
            reaction.events,
            vec![Event::Failed(
                "it started with tools (Bash) or MCP servers (tether), which a goal's model must not have; nothing was sent to it".into()
            )]
        );
    }

    #[test]
    fn a_failed_turn_and_a_line_that_is_not_json_say_why() {
        let mut protocol = ClaudeProtocol::new(&setup(ModelSource::ClaudeCode));
        let failed = protocol.read(
            r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login"}"#,
        );
        assert_eq!(
            failed.events,
            vec![Event::Failed(
                "the model's turn failed (success): Not logged in · Please run /login".into()
            )]
        );
        let limit = protocol
            .read(r#"{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["model not found"]}"#);
        assert_eq!(
            limit.events,
            vec![Event::Failed(
                "the model's turn failed (error_during_execution): model not found".into()
            )]
        );
        let garbage = protocol.read("Update available!");
        assert_eq!(
            garbage.events,
            vec![Event::Failed(
                "it wrote a line that is not JSON: Update available!".into()
            )]
        );
    }
}
