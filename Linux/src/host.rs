//! The connection to Tether's host, the program that controls the simulators. It serves the same
//! tools to this window as to an agent, over the same socket.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tether_mcp::{AppIdentity, NO_LAUNCH_KEY};

pub type Answer<T> = Result<T, String>;

/// How long a host that was just started may take to listen.
const STARTUP: Duration = Duration::from_secs(10);
const GONE: &str = "The connection to Tether ended.";

/// Where the host listens, and what starts it when nobody does.
#[derive(Clone)]
pub struct Place {
    /// This build's identity, which the desktop knows the window by.
    pub application: String,
    pub socket: PathBuf,
    pub daemon: Option<PathBuf>,
    pub may_start: bool,
}

impl Place {
    /// The same places the `tether` command and `tether-mcp` use.
    pub fn from_environment() -> Self {
        let environment = |key: &str| std::env::var(key).ok().filter(|value| !value.is_empty());
        let executable = std::env::current_exe().unwrap_or_default();
        let identity = AppIdentity::for_helper(&executable, environment);
        Self {
            application: identity.bundle_identifier().to_owned(),
            socket: tether_mcp::socket_path(&identity, environment),
            daemon: tether_mcp::standalone_daemon(&executable, environment),
            may_start: environment(NO_LAUNCH_KEY).is_none(),
        }
    }

    /// Connects to a host that runs.
    pub fn connect(&self) -> Answer<Host> {
        let stream = UnixStream::connect(&self.socket).map_err(|_| GONE)?;
        Host::over(stream)
    }

    /// Connects, starting the host first when it does not run. It goes on running after the
    /// window closes, so that an agent keeps its connection.
    pub fn connect_or_start(&self) -> Answer<Host> {
        if let Ok(stream) = UnixStream::connect(&self.socket) {
            return Host::over(stream);
        }
        if !self.may_start {
            return Err("Start it with: tether serve".into());
        }
        let daemon = self.daemon.as_ref().ok_or_else(|| {
            format!(
                "{} is missing. Put it in the same folder as this window, or on your PATH.",
                tether_mcp::DAEMON_NAME
            )
        })?;
        tether_mcp::spawn_standalone_daemon(daemon, &self.socket)
            .map_err(|error| format!("It could not be started: {error}"))?;
        let began = Instant::now();
        while began.elapsed() < STARTUP {
            std::thread::sleep(Duration::from_millis(50));
            if let Ok(stream) = UnixStream::connect(&self.socket) {
                return Host::over(stream);
            }
        }
        Err("It did not start. Run tether serve in a terminal to see why.".into())
    }
}

/// One open connection. A request waits for its answer, so whoever must not wait uses another.
pub struct Host {
    input: BufReader<UnixStream>,
    output: UnixStream,
    next: u64,
}

/// What a tool answered: its picture, when it has one, and its text.
#[derive(Default)]
pub struct Said {
    pub picture: Option<String>,
    pub text: String,
}

/// Why a tool did not do what it was asked.
#[derive(Debug, PartialEq)]
pub enum Failure {
    /// The host said no. The connection still works.
    Refused(String),
    Gone,
}

impl From<Failure> for String {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Refused(why) => why,
            Failure::Gone => GONE.into(),
        }
    }
}

impl Host {
    fn over(output: UnixStream) -> Answer<Self> {
        let input = output.try_clone().map_err(|error| error.to_string())?;
        let mut host = Self {
            input: BufReader::new(input),
            output,
            next: 1,
        };
        host.request(
            "initialize",
            &json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "Tether", "version": env!("CARGO_PKG_VERSION")},
            }),
        )?;
        host.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        Ok(host)
    }

    fn send(&mut self, message: &Value) -> Result<(), Failure> {
        writeln!(self.output, "{message}").map_err(|_| Failure::Gone)
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Value, Failure> {
        let id = self.next;
        self.next += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        // Notifications may come before the answer.
        let mut answer = loop {
            let mut line = String::new();
            if !matches!(self.input.read_line(&mut line), Ok(count) if count > 0) {
                return Err(Failure::Gone);
            }
            let message: Value = serde_json::from_str(&line).map_err(|_| Failure::Gone)?;
            if message["id"] == id {
                break message;
            }
        };
        match answer["error"]["message"].as_str() {
            Some(why) => Err(Failure::Refused(why.into())),
            None => Ok(answer["result"].take()),
        }
    }

    pub fn call(&mut self, tool: &str, arguments: &Value) -> Result<Said, Failure> {
        let mut result =
            self.request("tools/call", &json!({"name": tool, "arguments": arguments}))?;
        let mut said = Said::default();
        for part in result["content"].as_array_mut().into_iter().flatten() {
            match (part["data"].take(), part["text"].take()) {
                (Value::String(data), _) => said.picture = Some(data),
                (_, Value::String(text)) if said.text.is_empty() => said.text = text,
                _ => {}
            }
        }
        if result["isError"] == true {
            return Err(Failure::Refused(said.text));
        }
        Ok(said)
    }

    /// Calls a tool that answers in JSON.
    pub fn json(&mut self, tool: &str, arguments: &Value) -> Result<Value, Failure> {
        let said = self.call(tool, arguments)?;
        serde_json::from_str(&said.text)
            .map_err(|_| Failure::Refused(format!("Tether's answer to {tool} is not JSON.")))
    }
}
