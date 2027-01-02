//! A connection to Tether: connect (starting the app unless told not to), initialize, read the
//! tool list, then call tools.

use std::time::Duration;

use serde_json::{Map, Value, json};
use tether_mcp::Context;

use crate::client::{Client, RpcError};
use crate::remote_connect::{self, RemoteUrl};

use tether_fleet_client::session::{Connector, LocalSession, Mode, Registrations};
pub use tether_fleet_client::session::{Failure, exit};

pub(crate) fn flow_connector(mut options: Options) -> Connector {
    options.verbose = false;
    std::sync::Arc::new(move |mode| {
        let mut options = options.clone();
        options.no_launch |= mode != Mode::First;
        let session = match mode {
            Mode::Replay => Session::open_replay(&options),
            _ => Session::open(&options),
        }?;
        Ok(Box::new(session))
    })
}

impl LocalSession for Session {
    fn registrations(&mut self) -> Result<Registrations, Failure> {
        let mut response = self.local(tether_core::server::REGISTRATIONS_METHOD, json!({}))?;
        serde_json::from_value(response["devices"].take()).map_err(|_| {
            Failure::new(
                exit::REFUSED,
                "Cannot verify the local device registrations.",
            )
        })
    }

    fn pin(&mut self, id: &str, expected: &str) -> Result<(), Failure> {
        // The bundled client inherits only HOME and this optional restriction
        // from the Mac canvas. A replacement during client startup cannot opt in.
        let canvas_matches = std::env::var_os("TETHER_CANVAS_REGISTRATIONS").is_none_or(|value| {
            value
                .to_str()
                .and_then(|json| serde_json::from_str::<Registrations>(json).ok())
                .is_some_and(|rows| rows.get(id).map(String::as_str) == Some(expected))
        });
        if !canvas_matches
            || expected.is_empty()
            || self.recipient.is_some()
            || self.registrations()?.get(id).map(String::as_str) != Some(expected)
        {
            return Err(Failure::new(
                exit::REFUSED,
                "Recipient changed. Check the devices before continuing.",
            ));
        }
        self.recipient = Some((id.to_owned(), expected.to_owned()));
        Ok(())
    }

    fn receipt(&mut self, binding: &str, claim: Option<&str>) -> Option<String> {
        self.recipient.as_ref()?;
        let response = self
            .local(
                tether_core::server::RECEIPT_METHOD,
                json!({"binding":binding, "claim":claim}),
            )
            .ok()?;
        let value = response["receipt"].as_str()?;
        (!value.is_empty() && claim.is_none_or(|expected| expected == value))
            .then(|| value.to_owned())
    }

    fn registration(&self) -> Option<&str> {
        self.recipient.as_ref().map(|(_, token)| token.as_str())
    }

    fn instance(&self) -> Option<&str> {
        self.server_info["_meta"]["dev.tether/host"].as_str()
    }

    fn require(&self, name: &str) -> Result<(), Failure> {
        self.require(name).map(|_| ())
    }

    fn call(&mut self, name: &str, arguments: Map<String, Value>) -> Result<Value, Failure> {
        let exact = self.instance().is_some() && arguments.contains_key("device");
        self.announced_call(name, arguments, exact)
    }

    fn hang_up_handle(&self) -> Option<std::os::unix::net::UnixStream> {
        self.hang_up_handle()
    }
}

pub const PROTOCOL_VERSION: &str = "2025-06-18";

pub struct Session {
    client: Client,
    recipient: Option<(String, String)>,
    pub server_info: Value,
    pub tools: Vec<Value>,
    pub timeout: Duration,
}

#[derive(Clone)]
pub struct Options {
    /// `--socket`: the socket to use instead of `TETHER_MCP_SOCKET` or Tether's own.
    pub socket: Option<std::path::PathBuf>,
    pub url: Option<String>,
    pub auth_token: Option<String>,
    pub no_launch: bool,
    pub timeout: Duration,
    pub verbose: bool,
    /// The agent whose model `run_goal` uses for this command, by its key (`claude-code`, `codex`,
    /// `antigravity`): `--agent`, `TETHER_AGENT`, or Claude Code when the command runs inside it.
    pub agent: Option<String>,
}

/// The context to connect with: the environment's socket and open command, `--no-launch`, and a
/// line on stderr when it starts the app.
pub fn context(options: &Options) -> Context {
    let mut context = Context::live();
    if let Some(socket) = &options.socket {
        context.socket_path = socket.clone();
        // The state file sits next to the socket, so read the one beside this socket.
        let state_socket = socket.clone();
        context.host_state = Box::new(move || tether_core::statefile::host_state(&state_socket));
        let note_socket = socket.clone();
        context.local_use_off =
            Box::new(move || tether_core::statefile::local_use_off(&note_socket));
    }
    if options.no_launch {
        context.launch_disabled = true;
    }
    context.startup = Duration::from_secs(20);
    let launch = std::mem::replace(&mut context.launch, Box::new(|_, _| Ok(())));
    context.launch = Box::new(move |executable, socket| {
        launch(executable, socket)?;
        eprintln!("Tether is not running; starting it…");
        Ok(())
    });
    context
}

/// Why nothing answers: a Mac that lends its devices away refuses, everything else is out of
/// reach.
pub(crate) fn unreachable(message: String) -> Failure {
    let status = if tether_mcp::failure::is_local_use_off(&message) {
        exit::REFUSED
    } else {
        exit::UNREACHABLE
    };
    Failure::new(status, message)
}

fn failure_of(error: RpcError, what: &str, timeout: Duration) -> Failure {
    match error {
        RpcError::Server { code, message } => {
            // -32602 is "invalid params": the call itself was wrong.
            let exit = if code == -32602 {
                exit::USAGE
            } else {
                exit::FAILED
            };
            Failure::new(exit, message)
        }
        RpcError::TimedOut => Failure::new(
            exit::FAILED,
            format!(
                "Tether did not answer {what} within {} seconds; gave up. Raise --timeout to wait longer.",
                timeout.as_secs()
            ),
        ),
        RpcError::Closed => Failure::new(
            exit::UNREACHABLE,
            "Tether closed the connection (did it quit?).",
        ),
        RpcError::Io(message) => Failure::new(
            exit::UNREACHABLE,
            format!("Connection to Tether failed: {message}."),
        ),
        RpcError::Unreachable(sentence) => Failure::new(exit::UNREACHABLE, sentence),
        RpcError::Protocol(message) => Failure::new(
            exit::FAILED,
            format!("Tether sent something unexpected: {message}."),
        ),
    }
}

impl Session {
    pub fn open(options: &Options) -> Result<Self, Failure> {
        if let Some(url) = remote_connect::target(options)? {
            return Self::open_remote(url, options);
        }
        Self::open_local(options)
    }

    pub fn open_remote(url: RemoteUrl, options: &Options) -> Result<Self, Failure> {
        Self::start_client(Self::remote_client(url, options)?, options)
    }

    fn remote_client(url: RemoteUrl, options: &Options) -> Result<Client, Failure> {
        let token = remote_connect::token(options.auth_token.as_deref()).ok_or_else(|| {
            Failure::new(
                exit::USAGE,
                "Set TETHER_AUTH_TOKEN or pass --auth-token for the remote connection.",
            )
        })?;
        let authorization = remote_connect::authorization(&token)?;
        Client::remote(url, authorization, options.verbose)
            .map_err(|error| failure_of(error, "the handshake", options.timeout))
    }

    pub fn open_local(options: &Options) -> Result<Self, Failure> {
        let context = context(options);
        let stream = tether_mcp::connect(&context).map_err(unreachable)?;
        Self::start(stream, options)
    }

    /// Only the host can resolve a selector and retain a registration across
    /// tools, including through an HTTP bridge. Never write it to the script.
    pub(crate) fn open_script(options: &Options, device: Option<&str>) -> Result<Self, Failure> {
        let client = match remote_connect::target(options)? {
            Some(url) => Self::remote_client(url, options)?,
            None => Self::local_client(
                tether_mcp::connect(&context(options)).map_err(unreachable)?,
                options,
            ),
        };
        let mut params = initialize_params(client.can_ask(), options.agent.as_deref());
        params["capabilities"]["experimental"][tether_core::server::connection::SCRIPT_RECIPIENT] =
            json!({"device": device});
        Self::initialize(client, options.timeout, params)
    }

    pub(crate) fn open_replay(options: &Options) -> Result<Self, Failure> {
        let stream = tether_mcp::connect(&context(options)).map_err(unreachable)?;
        let mut params = initialize_params(false, options.agent.as_deref());
        params["capabilities"]["experimental"][tether_core::device_holds::RELEASE_ON_CLOSE] =
            json!({});
        Self::initialize(Client::new(stream, false), options.timeout, params)
    }

    /// Opens a connection whose questions from Tether go to `asker`, on a socket; over a remote
    /// address Tether asks on its own side.
    pub fn open_asking(
        options: &Options,
        asker: Box<dyn crate::terminal::Asker>,
    ) -> Result<Self, Failure> {
        if let Some(url) = remote_connect::target(options)? {
            return Self::open_remote(url, options);
        }
        let stream = tether_mcp::connect(&context(options)).map_err(unreachable)?;
        let mut client = Client::new(stream, options.verbose);
        client.set_asker(asker);
        Self::start_client(client, options)
    }

    pub fn start(
        stream: std::os::unix::net::UnixStream,
        options: &Options,
    ) -> Result<Self, Failure> {
        Self::start_client(Self::local_client(stream, options), options)
    }

    fn local_client(stream: std::os::unix::net::UnixStream, options: &Options) -> Client {
        let mut client = Client::new(stream, options.verbose);
        if crate::terminal::available() {
            client.set_asker(Box::new(crate::terminal::Tty));
        }
        client
    }

    fn start_client(client: Client, options: &Options) -> Result<Self, Failure> {
        let params = initialize_params(client.can_ask(), options.agent.as_deref());
        Self::initialize(client, options.timeout, params)
    }

    fn initialize(mut client: Client, timeout: Duration, params: Value) -> Result<Self, Failure> {
        let server_info = client
            .request("initialize", params, timeout)
            .map_err(|e| failure_of(e, "the handshake", timeout))?;
        if let Some(version) = server_info.get("protocolVersion").and_then(Value::as_str) {
            client.set_protocol(version);
        }
        client
            .notify("notifications/initialized", json!({}), timeout)
            .map_err(|e| failure_of(e, "the handshake", timeout))?;
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = match &cursor {
                Some(cursor) => json!({"cursor": cursor}),
                None => json!({}),
            };
            let page = client
                .request("tools/list", params, timeout)
                .map_err(|e| failure_of(e, "the tool list", timeout))?;
            if let Some(items) = page.get("tools").and_then(Value::as_array) {
                tools.extend(items.iter().cloned());
            }
            match page.get("nextCursor").and_then(Value::as_str) {
                Some(next) if !next.is_empty() => cursor = Some(next.to_owned()),
                _ => break,
            }
        }
        Ok(Self {
            client,
            recipient: None,
            server_info,
            tools,
            timeout,
        })
    }

    pub fn is_remote(&self) -> bool {
        self.client.is_remote()
    }

    /// See [`Client::hang_up_handle`].
    pub fn hang_up_handle(&self) -> Option<std::os::unix::net::UnixStream> {
        self.client.hang_up_handle()
    }

    pub fn tool(&self, name: &str) -> Option<&Value> {
        self.tools
            .iter()
            .find(|t| t.get("name").and_then(Value::as_str) == Some(name))
    }

    /// The tool, or the failure that says which tool this Tether lacks.
    pub fn require(&self, name: &str) -> Result<&Value, Failure> {
        self.tool(name).ok_or_else(|| {
            Failure::new(
                exit::MISSING_TOOL,
                format!(
                    "This Tether does not offer the tool \"{name}\". It may be older than this command, or the feature behind it is off. `tether tools` lists what it offers."
                ),
            )
        })
    }

    /// How much runs on the Mac; none from a host that does not say.
    pub fn capacity(&mut self) -> Option<Value> {
        let method = tether_core::server::CAPACITY_METHOD;
        self.client.request(method, json!({}), self.timeout).ok()
    }

    /// Calls a method that only the Mac's own socket answers
    /// ([`tether_core::server::LOCAL_METHODS`]).
    pub fn local(&mut self, method: &str, params: Value) -> Result<Value, Failure> {
        let timeout = self.timeout;
        self.client
            .request(method, params, timeout)
            .map_err(|error| match error {
                RpcError::Server { code: -32601, .. } => Failure::new(
                    exit::MISSING_TOOL,
                    "This Tether cannot do that: it is older than this command, or it is reached over HTTP. Run the command on the Mac itself, with a Tether of the same version.",
                ),
                error => failure_of(error, method, timeout),
            })
    }

    /// Calls a tool and returns its result as received (`content`, maybe `isError`).
    pub fn call(&mut self, name: &str, arguments: Map<String, Value>) -> Result<Value, Failure> {
        self.announced_call(name, arguments, false)
    }

    fn announced_call(
        &mut self,
        name: &str,
        arguments: Map<String, Value>,
        exact: bool,
    ) -> Result<Value, Failure> {
        if name == "request_user" {
            eprintln!("Waiting for the person…");
        }
        if name == "unlock_device" && matches!(unlock_action(&arguments), None | Some("unlock")) {
            eprintln!("Unlocking; if a person has to do it, this waits for them…");
        }
        // The server says when it asks someone, so a call it refuses, or answers without a
        // question, prints only its answer.
        self.client.announces_questions = true;
        let result = self.tool_request(name, arguments, exact);
        self.client.announces_questions = false;
        result
    }

    /// [`Session::call`] without the line it prints while a question is asked, for a view that
    /// owns the terminal and shows the question itself.
    pub fn call_quietly(
        &mut self,
        name: &str,
        arguments: Map<String, Value>,
    ) -> Result<Value, Failure> {
        self.tool_request(name, arguments, false)
    }

    fn tool_request(
        &mut self,
        name: &str,
        arguments: Map<String, Value>,
        exact: bool,
    ) -> Result<Value, Failure> {
        if name == "unlock_device"
            && unlock_action(&arguments) == Some("enter")
            && self.client.is_remote()
        {
            return Err(Failure::new(
                exit::NOBODY_HERE,
                "A passcode is never sent over a URL. Enter it on the Mac that has the device, with `tether unlock --enter` or in Tether's window, or in the browser page.",
            ));
        }
        let timeout = self.timeout;
        let mut params = json!({"name": name, "arguments": arguments});
        if exact {
            params["_meta"] = json!({"dev.tether/exactDevice":true});
            if let Some((id, token)) = &self.recipient {
                if params["arguments"]["device"].as_str() != Some(id.as_str()) {
                    return Err(Failure::new(
                        exit::REFUSED,
                        "The selected recipient changed.",
                    ));
                }
                params["_meta"]["dev.tether/registration"] = json!(token);
            }
        }
        self.client
            .request("tools/call", params, timeout)
            .map_err(|e| failure_of(e, &format!("the call to {name}"), timeout))
    }
}

fn unlock_action(arguments: &Map<String, Value>) -> Option<&str> {
    arguments.get("action").and_then(Value::as_str)
}

/// The agent whose model `run_goal` should use: `--agent`, else `TETHER_AGENT`, else Claude Code
/// when the command runs inside it (Claude Code sets `CLAUDECODE=1` for the commands it runs).
/// Codex and Antigravity are named with `--agent` or `TETHER_AGENT`.
pub fn agent(
    chosen: Option<&str>,
    environment: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<String>, String> {
    let (named, from) = match (chosen, environment("TETHER_AGENT")) {
        (Some(chosen), _) => (chosen.to_owned(), "--agent"),
        (None, Some(set)) if !set.trim().is_empty() => (set, "TETHER_AGENT"),
        _ if environment("CLAUDECODE").as_deref() == Some("1") => {
            return Ok(Some(
                tether_core::goal::ModelSource::ClaudeCode.word().to_owned(),
            ));
        }
        _ => return Ok(None),
    };
    match tether_core::goal::ModelSource::named(&named) {
        Some(source) => Ok(Some(source.word().to_owned())),
        None => Err(format!(
            "{from} must be claude-code, codex or antigravity, not \"{named}\""
        )),
    }
}

/// The `initialize` request's params. With a person at this command's terminal it declares
/// [`tether_core::terminal::CAPABILITY`], so a Tether with nobody else to ask asks here. With an
/// agent named it declares [`tether_core::goal::AGENT_CAPABILITY`], so `run_goal` uses that agent's
/// model.
pub fn initialize_params(terminal: bool, agent: Option<&str>) -> Value {
    let mut experimental = serde_json::Map::new();
    if terminal {
        experimental.insert(tether_core::terminal::CAPABILITY.into(), json!({}));
    }
    if let Some(agent) = agent {
        experimental.insert(
            tether_core::goal::AGENT_CAPABILITY.into(),
            json!({"source": agent}),
        );
    }
    let capabilities = if experimental.is_empty() {
        json!({})
    } else {
        json!({"experimental": experimental})
    };
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": capabilities,
        "clientInfo": {"name": "tether-cli", "version": env!("CARGO_PKG_VERSION")},
    })
}

/// Whether the schema of `tool` lists an argument called `name`.
pub fn has_property(tool: &Value, name: &str) -> bool {
    tool.pointer("/inputSchema/properties")
        .and_then(Value::as_object)
        .is_some_and(|p| p.contains_key(name))
}

/// Types `raw` by the schema property `key` of `tool`: text stays text for a text argument;
/// numbers, booleans, arrays and objects are read as JSON. Without a schema entry, JSON when it
/// parses, else text.
pub fn typed_value(tool: &Value, key: &str, raw: &str) -> Result<Value, String> {
    let declared = tool
        .pointer(&format!("/inputSchema/properties/{key}/type"))
        .map(|t| match t {
            Value::Array(types) => types.iter().filter_map(Value::as_str).collect::<Vec<_>>(),
            Value::String(single) => vec![single.as_str()],
            _ => Vec::new(),
        })
        .unwrap_or_default();
    if declared.contains(&"string") {
        return Ok(json!(raw));
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(value) => Ok(value),
        Err(_) if declared.is_empty() => Ok(json!(raw)),
        Err(_) => Err(format!(
            "{key}={raw}: the tool wants {} here",
            declared.join(" or ")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_for_run_goal_is_chosen_then_set_then_the_one_running_the_command() {
        let environment = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            }
        };
        let none = environment(&[]);
        let inside_claude = environment(&[("CLAUDECODE", "1")]);
        let set = environment(&[("CLAUDECODE", "1"), ("TETHER_AGENT", "Antigravity")]);
        assert_eq!(agent(None, &none), Ok(None));
        assert_eq!(agent(None, &inside_claude), Ok(Some("claude-code".into())));
        assert_eq!(agent(None, &set), Ok(Some("antigravity".into())));
        assert_eq!(agent(Some("codex"), &set), Ok(Some("codex".into())));
        assert_eq!(
            agent(Some("claude_code"), &none),
            Ok(Some("claude-code".into()))
        );
        assert!(
            agent(Some("cursor"), &none)
                .unwrap_err()
                .starts_with("--agent must be")
        );
        let wrong = environment(&[("TETHER_AGENT", "cursor")]);
        assert!(
            agent(None, &wrong)
                .unwrap_err()
                .starts_with("TETHER_AGENT must be")
        );
    }

    fn tap_tool() -> Value {
        json!({"name": "tap", "inputSchema": {"type": "object", "properties": {
            "label": {"type": "string"}, "x": {"type": "number"}, "path": {"type": "array"},
            "either": {"type": ["boolean", "string"]},
        }}})
    }

    #[test]
    fn values_follow_the_schema() {
        let tool = tap_tool();
        assert_eq!(typed_value(&tool, "label", "123").unwrap(), json!("123"));
        assert_eq!(typed_value(&tool, "x", "12.5").unwrap(), json!(12.5));
        assert_eq!(
            typed_value(&tool, "path", "[{\"x\":1,\"y\":2}]").unwrap(),
            json!([{"x": 1, "y": 2}])
        );
        assert_eq!(typed_value(&tool, "either", "true").unwrap(), json!("true"));
        assert!(typed_value(&tool, "x", "left").is_err());
        // Unknown to the schema: JSON if it parses.
        assert_eq!(typed_value(&tool, "other", "7").unwrap(), json!(7));
        assert_eq!(
            typed_value(&tool, "other", "seven").unwrap(),
            json!("seven")
        );
        assert!(has_property(&tool, "label"));
        assert!(!has_property(&tool, "device"));
    }
}
