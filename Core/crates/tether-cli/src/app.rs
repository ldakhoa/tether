//! `tether app` and `tether mcp`: open and quit Tether, switch its MCP server, and connect
//! agents to it. None of them goes through the MCP socket, so they work while the server is
//! off; only `tether app open` ever starts the app.
//!
//! - The server switch is Tether's own preference (`MCPServerEnabled`, the switch in Settings ▸
//!   MCP). `tether mcp on|off` writes it with `defaults`; a running Tether watches it and follows,
//!   and one that is not running reads it at launch. No second listener is needed.
//! - `tether app quit` posts a distributed notification addressed to the process id in the
//!   server's state file; Tether answers it as Quit Tether does. It needs no Automation
//!   permission, and it reaches exactly the copy that owns the socket.
//! - `tether mcp setup` runs the commands Settings ▸ Agents runs, and `tether mcp config` prints
//!   the JSON entry other clients take.
//!
//! Everything that touches the Mac goes through `Machine`, so tests use fakes.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tether_core::statefile::{ServerState, ServerSwitch, read_state};
use tether_mcp::{
    AppIdentity, DETACHED_ARGUMENT, HEADLESS_ARGUMENT, LAUNCHED_BY_AGENT_ARGUMENT,
    OPEN_COMMAND_KEY, SOCKET_ENVIRONMENT_KEY,
};

use crate::session::{self, Options, exit};

/// Tether's preference for the server switch, in its defaults domain.
pub const SERVER_ENABLED_KEY: &str = "MCPServerEnabled";
/// The executable inside the app, independent of the registered server name.
pub const HELPER_NAME: &str = "tether-mcp";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppVerb {
    /// `headless`: no window, Dock icon or menu bar item, and no terminal; events go to the log.
    Open {
        hidden: bool,
        headless: bool,
    },
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupAgent {
    Claude,
    Codex,
}

impl SetupAgent {
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }

    fn display_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpVerb {
    Status,
    On,
    Off,
    /// `headless`: the helper starts Tether headless when it is not running.
    Setup {
        agent: SetupAgent,
        print: bool,
        headless: bool,
    },
    Config,
}

/// What a command printed and how it ended.
#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    pub code: i32,
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
}

impl Outcome {
    fn ok(lines: impl IntoIterator<Item = String>) -> Self {
        Self {
            code: exit::OK,
            stdout: lines.into_iter().collect(),
            stderr: Vec::new(),
        }
    }

    fn failed(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            stdout: Vec::new(),
            stderr: vec![format!("tether: {}", message.into())],
        }
    }

    pub fn print(&self) -> i32 {
        for line in &self.stdout {
            println!("{line}");
        }
        for line in &self.stderr {
            eprintln!("{line}");
        }
        self.code
    }
}

/// How a program run went.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ran {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs a program (found on PATH unless the path is absolute) with arguments, never a shell.
pub type Runner = Box<dyn FnMut(&str, &[String]) -> Result<Ran, String>>;

/// The Mac, as these commands see it.
pub struct Machine {
    /// The build these commands start, switch and quit: the app this tool is inside, or
    /// `TETHER_BUNDLE_ID`, or the release.
    pub identity: AppIdentity,
    pub socket: PathBuf,
    /// The `tether` executable, to find the app bundle and `tether-mcp` around it.
    pub executable: PathBuf,
    /// The server's state file, when the process that wrote it is still running.
    pub state: Box<dyn Fn() -> Option<ServerState>>,
    pub run: Runner,
    /// Posts the quit request to a process id.
    pub post_quit: Box<dyn Fn(i32) -> Result<(), String>>,
    /// `/usr/bin/open`, or `TETHER_MCP_OPEN_COMMAND`.
    pub open_command: String,
    /// The home folder, for the headless log's path.
    pub home: PathBuf,
    /// How long to wait for Tether to start, quit, or switch its server.
    pub wait: Duration,
    pub poll: Duration,
}

impl Machine {
    pub fn live(options: &Options) -> Self {
        let context = session::context(options);
        let socket = context.socket_path.clone();
        let state_socket = socket.clone();
        let identity = AppIdentity::for_helper(&context.executable, |key| std::env::var(key).ok());
        let quit_request = identity.quit_request();
        Self {
            identity,
            socket,
            executable: context.executable,
            state: Box::new(move || {
                read_state(&state_socket).filter(ServerState::process_is_alive)
            }),
            run: Box::new(run_program),
            post_quit: Box::new(move |pid| post_quit_request(&quit_request, pid)),
            open_command: std::env::var(OPEN_COMMAND_KEY)
                .ok()
                .filter(|c| !c.is_empty())
                .unwrap_or_else(|| "/usr/bin/open".into()),
            home: std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from),
            wait: options.timeout.min(Duration::from_secs(30)),
            poll: Duration::from_millis(100),
        }
    }

    /// Polls until `done` holds or the wait runs out.
    fn wait_until(&self, mut done: impl FnMut(&Self) -> bool) -> bool {
        let deadline = Instant::now() + self.wait;
        loop {
            if done(self) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(self.poll);
        }
    }
}

fn run_program(program: &str, arguments: &[String]) -> Result<Ran, String> {
    let output = std::process::Command::new(program)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!("`{program}` was not found on PATH")
            } else {
                format!("could not run {program}: {e}")
            }
        })?;
    Ok(Ran {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

// MARK: Where things are

/// The `.app` around the `tether` executable: `Tether.app/Contents/Helpers/tether`, or
/// `Contents/MacOS` for the helper.
pub fn app_bundle(executable: &Path) -> Option<PathBuf> {
    let resolved = std::fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    let folder = resolved.parent()?;
    let contents = folder.parent()?;
    let bundle = contents.parent()?;
    let folder_name = folder.file_name()?;
    let fits = (folder_name == "Helpers" || folder_name == "MacOS")
        && contents.file_name()? == "Contents"
        && bundle.extension().is_some_and(|e| e == "app");
    fits.then(|| bundle.to_path_buf())
}

/// The stdio helper agents start: inside the app bundle, or next to this executable in a
/// development build.
pub fn helper_path(executable: &Path) -> Option<PathBuf> {
    if let Some(bundle) = app_bundle(executable) {
        let helper = bundle.join("Contents/MacOS").join(HELPER_NAME);
        return helper.exists().then_some(helper);
    }
    let resolved = std::fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    let sibling = resolved.parent()?.join(HELPER_NAME);
    sibling.exists().then_some(sibling)
}

fn no_helper() -> Outcome {
    Outcome::failed(
        exit::FAILED,
        format!(
            "could not find {HELPER_NAME}; run the tether command inside Tether.app (Settings ▸ Agents ▸ Command-Line Tool installs it)."
        ),
    )
}

// MARK: tether app

/// Arguments for `open`: in the background, without a window when `hidden`.
pub fn open_arguments(executable: &Path, identity: &AppIdentity, hidden: bool) -> Vec<String> {
    let mut arguments: Vec<String> = vec!["-g".into()];
    if hidden {
        arguments.push("-j".into());
    }
    match app_bundle(executable) {
        Some(bundle) => arguments.push(bundle.to_string_lossy().trim_end_matches('/').to_owned()),
        None => arguments.extend(["-b".into(), identity.bundle_identifier().into()]),
    }
    if hidden {
        // Tether then starts without its window when its server is on, as it does for agents.
        arguments.extend(["--args".into(), LAUNCHED_BY_AGENT_ARGUMENT.into()]);
    }
    arguments
}

/// Arguments for `open` that start Tether headless with no terminal: a new copy (the state file
/// said none serves this socket), listening on `socket`.
pub fn headless_open_arguments(
    executable: &Path,
    identity: &AppIdentity,
    socket: &Path,
) -> Vec<String> {
    let mut arguments: Vec<String> = vec!["-g".into(), "-j".into(), "-n".into()];
    arguments.extend([
        "--env".into(),
        format!("{SOCKET_ENVIRONMENT_KEY}={}", socket.display()),
    ]);
    match app_bundle(executable) {
        Some(bundle) => arguments.push(bundle.to_string_lossy().trim_end_matches('/').to_owned()),
        None => arguments.extend(["-b".into(), identity.bundle_identifier().into()]),
    }
    arguments.extend([
        "--args".into(),
        HEADLESS_ARGUMENT.into(),
        DETACHED_ARGUMENT.into(),
    ]);
    arguments
}

/// Where a headless Tether without a terminal writes its events.
pub fn headless_log(home: &Path, identity: &AppIdentity) -> PathBuf {
    home.join(identity.headless_log_path())
}

/// The one sentence a headless start says when another Tether serves the socket.
pub fn already_running(pid: i32) -> String {
    format!(
        "Tether is already running (pid {pid}); quit it with `tether app quit` first, or pass --socket to run another copy beside it."
    )
}

fn server_line(state: &ServerState) -> String {
    match state.server {
        ServerSwitch::On if state.starting => "Its MCP server is starting.".into(),
        ServerSwitch::On => "Its MCP server is on.".into(),
        ServerSwitch::Off => "Its MCP server is off; `tether mcp on` turns it on.".into(),
    }
}

pub fn app(verb: AppVerb, machine: &mut Machine) -> Outcome {
    match verb {
        AppVerb::Open { headless: true, .. } => open_headless(machine),
        AppVerb::Open { hidden, .. } => open(hidden, machine),
        AppVerb::Quit => quit(machine),
    }
}

fn open(hidden: bool, machine: &mut Machine) -> Outcome {
    let running = (machine.state)();
    if let Some(state) = &running
        && hidden
    {
        return Outcome::ok([format!(
            "Tether is already running (pid {}). {}",
            state.pid,
            server_line(state)
        )]);
    }
    let arguments = open_arguments(&machine.executable, &machine.identity, hidden);
    let program = machine.open_command.clone();
    match (machine.run)(&program, &arguments) {
        Ok(ran) if ran.success => {}
        Ok(ran) => {
            return Outcome::failed(
                exit::FAILED,
                format!("could not open Tether: {}", ran.stderr.trim()),
            );
        }
        Err(message) => return Outcome::failed(exit::FAILED, message),
    }
    if let Some(state) = running {
        return Outcome::ok([format!(
            "Tether is running (pid {}). {}",
            state.pid,
            server_line(&state)
        )]);
    }
    let mut started = None;
    machine.wait_until(|m| {
        started = (m.state)();
        started.is_some()
    });
    match started {
        Some(state) => Outcome::ok([format!(
            "Opened Tether (pid {}). {}",
            state.pid,
            server_line(&state)
        )]),
        None => Outcome::failed(
            exit::UNREACHABLE,
            format!(
                "Tether did not start within {} seconds.",
                machine.wait.as_secs()
            ),
        ),
    }
}

/// Starts Tether headless in the background. Like `tether headless`, it refuses when another
/// Tether serves the socket, and never contacts that copy.
fn open_headless(machine: &mut Machine) -> Outcome {
    if let Some(state) = (machine.state)() {
        return Outcome::failed(exit::ALREADY_RUNNING, already_running(state.pid));
    }
    let arguments =
        headless_open_arguments(&machine.executable, &machine.identity, &machine.socket);
    let program = machine.open_command.clone();
    match (machine.run)(&program, &arguments) {
        Ok(ran) if ran.success => {}
        Ok(ran) => {
            return Outcome::failed(
                exit::FAILED,
                format!("could not open Tether: {}", ran.stderr.trim()),
            );
        }
        Err(message) => return Outcome::failed(exit::FAILED, message),
    }
    let mut started = None;
    machine.wait_until(|m| {
        started = (m.state)();
        started.is_some()
    });
    let log = headless_log(&machine.home, &machine.identity);
    match started {
        Some(state) => Outcome::ok([
            format!("Opened Tether headless (pid {}).", state.pid),
            format!(
                "Its events go to {}; approvals and requests come as Mac notifications. `tether app quit` stops it.",
                log.display()
            ),
        ]),
        None => Outcome::failed(
            exit::UNREACHABLE,
            format!(
                "Tether did not start within {} seconds; {} may say why.",
                machine.wait.as_secs(),
                log.display()
            ),
        ),
    }
}

fn quit(machine: &mut Machine) -> Outcome {
    let Some(state) = (machine.state)() else {
        return Outcome::ok(["Tether is not running.".to_owned()]);
    };
    if let Err(message) = (machine.post_quit)(state.pid) {
        return Outcome::failed(
            exit::FAILED,
            format!("could not ask Tether to quit: {message}"),
        );
    }
    let pid = state.pid;
    let gone = machine.wait_until(|m| (m.state)().is_none_or(|s| s.pid != pid));
    if gone {
        Outcome::ok(["Tether quit.".to_owned()])
    } else {
        Outcome::failed(
            exit::FAILED,
            format!(
                "asked Tether (pid {pid}) to quit, but it is still running after {} seconds. It may be waiting for an answer in its window, or be a version that does not take quit requests; quit it from its menu.",
                machine.wait.as_secs()
            ),
        )
    }
}

// MARK: tether mcp

/// The switch as Tether last saved it: on, off, or never set (off).
fn saved_switch(machine: &mut Machine) -> Option<bool> {
    let arguments = [
        "read".to_owned(),
        machine.identity.bundle_identifier().to_owned(),
        SERVER_ENABLED_KEY.to_owned(),
    ];
    let ran = (machine.run)("/usr/bin/defaults", &arguments).ok()?;
    if !ran.success {
        return None;
    }
    match ran.stdout.trim() {
        "1" | "YES" | "true" => Some(true),
        "0" | "NO" | "false" => Some(false),
        _ => None,
    }
}

pub fn mcp(verb: McpVerb, json_output: bool, machine: &mut Machine) -> Outcome {
    match verb {
        McpVerb::Status => status(json_output, machine),
        McpVerb::On => switch(true, machine),
        McpVerb::Off => switch(false, machine),
        McpVerb::Setup {
            agent,
            print,
            headless,
        } => setup(agent, print, headless, machine),
        McpVerb::Config => config(machine),
    }
}

/// From the state file and the preference only: it never connects to the socket and never
/// starts Tether.
fn status(json_output: bool, machine: &mut Machine) -> Outcome {
    let state = (machine.state)();
    let socket = machine.socket.to_string_lossy().into_owned();
    let (name, line, code) = match &state {
        Some(s) if s.starting => (
            "starting",
            format!(
                "Tether is running (pid {}) and starting its MCP server; try again in a moment.",
                s.pid
            ),
            exit::UNREACHABLE,
        ),
        Some(s) if s.server == ServerSwitch::On => (
            "on",
            format!("Tether's MCP server is on (pid {}).", s.pid),
            exit::OK,
        ),
        Some(s) => (
            "off",
            format!(
                "Tether is running (pid {}) with its MCP server off; `tether mcp on` turns it on.",
                s.pid
            ),
            exit::UNREACHABLE,
        ),
        None => {
            let line = match saved_switch(machine) {
                Some(true) => {
                    "Tether is not running; its MCP server turns on when it opens (`tether app open`)."
                }
                _ => {
                    "Tether is not running, and its MCP server is off; `tether mcp on` turns it on for the next launch."
                }
            };
            ("not_running", line.to_owned(), exit::UNREACHABLE)
        }
    };
    if json_output {
        let mut report = json!({
            "state": name,
            "running": state.is_some(),
            "server_on": name == "on",
            "socket": socket,
        });
        if let Some(s) = &state {
            report["pid"] = json!(s.pid);
        }
        return Outcome {
            code,
            stdout: vec![serde_json::to_string_pretty(&report).unwrap_or_default()],
            stderr: Vec::new(),
        };
    }
    Outcome {
        code,
        stdout: vec![line, format!("Socket: {socket}")],
        stderr: Vec::new(),
    }
}

/// Writes the preference; a running Tether follows it, one that is not running reads it at launch.
fn switch(on: bool, machine: &mut Machine) -> Outcome {
    let arguments = [
        "write".to_owned(),
        machine.identity.bundle_identifier().to_owned(),
        SERVER_ENABLED_KEY.to_owned(),
        "-bool".to_owned(),
        if on { "true" } else { "false" }.to_owned(),
    ];
    match (machine.run)("/usr/bin/defaults", &arguments) {
        Ok(ran) if ran.success => {}
        Ok(ran) => {
            return Outcome::failed(
                exit::FAILED,
                format!("could not save the setting: {}", ran.stderr.trim()),
            );
        }
        Err(message) => return Outcome::failed(exit::FAILED, message),
    }
    let word = if on { "on" } else { "off" };
    let Some(state) = (machine.state)() else {
        return Outcome::ok([format!(
            "Tether is not running. Its MCP server will be {word} when it opens."
        )]);
    };
    let wanted = if on {
        ServerSwitch::On
    } else {
        ServerSwitch::Off
    };
    let pid = state.pid;
    let switched =
        machine.wait_until(|m| (m.state)().is_some_and(|s| s.server == wanted && !s.starting));
    if !switched {
        return Outcome::failed(
            exit::FAILED,
            format!(
                "saved the setting, but Tether (pid {pid}) has not turned its MCP server {word} after {} seconds. A version that does not watch the setting reads it at its next launch; Settings ▸ MCP switches it now.",
                machine.wait.as_secs()
            ),
        );
    }
    let mut lines = vec![format!("Turned Tether's MCP server {word}.")];
    if on {
        lines.push(format!("Socket: {}", machine.socket.display()));
    }
    Outcome::ok(lines)
}

/// The commands Settings ▸ Agents runs to connect `agent`: the program, its arguments, and
/// whether a failure is fine. `headless` registers the helper with `--headless`.
pub fn setup_commands(
    server_name: &str,
    agent: SetupAgent,
    helper: &Path,
    headless: bool,
) -> Vec<(&'static str, Vec<String>, bool)> {
    let mut path = vec![helper.to_string_lossy().into_owned()];
    if headless {
        path.push(HEADLESS_ARGUMENT.to_owned());
    }
    let words = |list: &[&str]| list.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
    match agent {
        SetupAgent::Claude => vec![
            // `claude mcp add` refuses a name that exists, so remove it first; that fails when
            // there is nothing to remove, which is fine.
            (
                "claude",
                words(&["mcp", "remove", "--scope", "user", server_name]),
                true,
            ),
            (
                "claude",
                [
                    words(&["mcp", "add", "--scope", "user", server_name, "--"]),
                    path,
                ]
                .concat(),
                false,
            ),
        ],
        // Replaces an existing entry of the same name.
        SetupAgent::Codex => vec![(
            "codex",
            [words(&["mcp", "add", server_name, "--"]), path].concat(),
            false,
        )],
    }
}

/// A word as the shell reads it: bare when it is plain, else in double quotes.
pub(crate) fn shell_word(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c));
    if plain {
        return word.to_owned();
    }
    let mut quoted = String::from("\"");
    for c in word.chars() {
        if "\"\\$`".contains(c) {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted
}

/// What `--headless` setup adds to its output.
pub const HEADLESS_SETUP_NOTE: &str = "Tether starts headless for this agent when it is not running; with no terminal, approvals and requests come only as Mac notifications.";

fn setup(agent: SetupAgent, print: bool, headless: bool, machine: &mut Machine) -> Outcome {
    let Some(helper) = helper_path(&machine.executable) else {
        return no_helper();
    };
    let commands = setup_commands(machine.identity.command_name(), agent, &helper, headless);
    if print {
        let mut outcome = Outcome::ok(commands.iter().map(|(program, arguments, ignores)| {
            let mut line = std::iter::once(*program)
                .chain(arguments.iter().map(String::as_str))
                .map(shell_word)
                .collect::<Vec<_>>()
                .join(" ");
            if *ignores {
                line.push_str(" || true");
            }
            line
        }));
        // stdout stays a list of commands to run.
        if headless {
            outcome.stderr.push(HEADLESS_SETUP_NOTE.to_owned());
        }
        return outcome;
    }
    for (program, arguments, ignores) in &commands {
        match (machine.run)(program, arguments) {
            Ok(ran) if ran.success || *ignores => {}
            Ok(ran) => {
                let detail = [ran.stderr.trim(), ran.stdout.trim()]
                    .into_iter()
                    .find(|t| !t.is_empty())
                    .unwrap_or("it exited with an error");
                return Outcome::failed(
                    exit::FAILED,
                    format!("`{program} {}` failed: {detail}", arguments.join(" ")),
                );
            }
            Err(message) if *ignores => {
                // The next command fails the same way and says so.
                let _ = message;
            }
            Err(message) => {
                return Outcome::failed(
                    exit::FAILED,
                    format!(
                        "could not connect {}: {message}. `tether mcp setup {} --print` shows the commands.",
                        agent.display_name(),
                        match agent {
                            SetupAgent::Claude => "claude",
                            SetupAgent::Codex => "codex",
                        }
                    ),
                );
            }
        }
    }
    let mut lines = vec![
        format!(
            "Connected {} to Tether. New {} sessions have Tether's tools.",
            agent.display_name(),
            agent.display_name()
        ),
        format!(
            "Server: {} → {}",
            machine.identity.command_name(),
            helper.display()
        ),
    ];
    if headless {
        lines[1].push_str(&format!(" {HEADLESS_ARGUMENT}"));
        lines.push(HEADLESS_SETUP_NOTE.to_owned());
    }
    Outcome::ok(lines)
}

/// The entry other MCP clients take, as Settings ▸ Agents ▸ Other clients shows it.
pub fn config_json(server_name: &str, helper: &Path) -> Value {
    json!({
        "mcpServers": {
            (server_name): {
                "command": helper.to_string_lossy(),
                "args": [],
            }
        }
    })
}

fn config(machine: &mut Machine) -> Outcome {
    let Some(helper) = helper_path(&machine.executable) else {
        return no_helper();
    };
    Outcome::ok([serde_json::to_string_pretty(&config_json(
        machine.identity.command_name(),
        &helper,
    ))
    .unwrap_or_default()])
}

// MARK: The quit request

#[cfg(target_os = "macos")]
fn post_quit_request(name: &str, pid: i32) -> Result<(), String> {
    use std::ffi::{CString, c_char, c_void};

    type CFTypeRef = *const c_void;
    const UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFNotificationCenterGetDistributedCenter() -> CFTypeRef;
        fn CFNotificationCenterPostNotification(
            center: CFTypeRef,
            name: CFTypeRef,
            object: CFTypeRef,
            user_info: CFTypeRef,
            deliver_immediately: u8,
        );
        fn CFStringCreateWithCString(
            allocator: CFTypeRef,
            text: *const c_char,
            encoding: u32,
        ) -> CFTypeRef;
        fn CFRelease(object: CFTypeRef);
    }

    let name = CString::new(name).map_err(|e| e.to_string())?;
    let object = CString::new(pid.to_string()).map_err(|e| e.to_string())?;
    // SAFETY: CoreFoundation calls with valid C strings; each created string is released once.
    unsafe {
        let name = CFStringCreateWithCString(std::ptr::null(), name.as_ptr(), UTF8);
        let object = CFStringCreateWithCString(std::ptr::null(), object.as_ptr(), UTF8);
        if name.is_null() || object.is_null() {
            for string in [name, object] {
                if !string.is_null() {
                    CFRelease(string);
                }
            }
            return Err("could not make the notification".into());
        }
        let center = CFNotificationCenterGetDistributedCenter();
        CFNotificationCenterPostNotification(center, name, object, std::ptr::null(), 1);
        CFRelease(name);
        CFRelease(object);
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn post_quit_request(_: &str, _: i32) -> Result<(), String> {
    Err("quitting Tether needs macOS".into())
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use super::*;

    type Calls = Rc<RefCell<Vec<(String, Vec<String>)>>>;

    struct Fake {
        machine: Machine,
        calls: Calls,
        quits: Rc<RefCell<Vec<i32>>>,
    }

    fn state(pid: i32, server: ServerSwitch) -> ServerState {
        ServerState {
            pid,
            process_started: None,
            server,
            starting: false,
        }
    }

    /// A Mac whose state file reads `states` in turn (the last one repeats) and whose programs
    /// answer with `answer`.
    fn fake(
        executable: &Path,
        states: Vec<Option<ServerState>>,
        answer: impl Fn(&str, &[String]) -> Result<Ran, String> + 'static,
    ) -> Fake {
        let calls: Calls = Rc::default();
        let quits: Rc<RefCell<Vec<i32>>> = Rc::default();
        let index = Cell::new(0);
        let recorded = calls.clone();
        let posted = quits.clone();
        Fake {
            machine: Machine {
                identity: AppIdentity::release(),
                socket: PathBuf::from("/test/mcp.sock"),
                executable: executable.to_path_buf(),
                state: Box::new(move || {
                    let i = index.get();
                    index.set(i + 1);
                    states[i.min(states.len() - 1)].clone()
                }),
                run: Box::new(move |program, arguments| {
                    recorded
                        .borrow_mut()
                        .push((program.to_owned(), arguments.to_vec()));
                    answer(program, arguments)
                }),
                post_quit: Box::new(move |pid| {
                    posted.borrow_mut().push(pid);
                    Ok(())
                }),
                open_command: "/test/open".into(),
                home: PathBuf::from("/test/home"),
                wait: Duration::from_millis(200),
                poll: Duration::from_millis(1),
            },
            calls,
            quits,
        }
    }

    fn ok(_: &str, _: &[String]) -> Result<Ran, String> {
        Ok(Ran {
            success: true,
            ..Ran::default()
        })
    }

    /// A folder laid out like an installed Tether, removed when dropped.
    struct Bundle {
        root: PathBuf,
    }

    impl Bundle {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "tether-cli-app-test-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let contents = root.join("Tether Test.app/Contents");
            std::fs::create_dir_all(contents.join("Helpers")).unwrap();
            std::fs::create_dir_all(contents.join("MacOS")).unwrap();
            std::fs::write(contents.join("Helpers/tether"), "").unwrap();
            std::fs::write(contents.join("MacOS/tether-mcp"), "").unwrap();
            Self { root }
        }

        fn app(&self) -> PathBuf {
            std::fs::canonicalize(self.root.join("Tether Test.app")).unwrap()
        }

        fn cli(&self) -> PathBuf {
            self.root.join("Tether Test.app/Contents/Helpers/tether")
        }

        fn helper(&self) -> PathBuf {
            self.app().join("Contents/MacOS/tether-mcp")
        }
    }

    impl Drop for Bundle {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn programs(calls: &Calls) -> Vec<String> {
        calls.borrow().iter().map(|(p, _)| p.clone()).collect()
    }

    // MARK: Finding the app

    #[test]
    fn finds_the_bundle_from_helpers_or_macos_and_the_helper_inside_it() {
        let bundle = Bundle::new();
        assert_eq!(app_bundle(&bundle.cli()), Some(bundle.app()));
        assert_eq!(
            app_bundle(&bundle.app().join("Contents/MacOS/tether-mcp")),
            Some(bundle.app())
        );
        assert_eq!(helper_path(&bundle.cli()), Some(bundle.helper()));
        assert_eq!(app_bundle(Path::new("/usr/local/bin/tether")), None);
    }

    #[test]
    fn open_arguments_start_in_the_background_and_hidden_adds_the_agent_launch() {
        let bundle = Bundle::new();
        let app = bundle.app().to_string_lossy().into_owned();
        assert_eq!(
            open_arguments(&bundle.cli(), &AppIdentity::release(), false),
            ["-g", app.as_str()]
        );
        assert_eq!(
            open_arguments(&bundle.cli(), &AppIdentity::release(), true),
            ["-g", "-j", app.as_str(), "--args", "--launched-by-agent"]
        );
        assert_eq!(
            open_arguments(Path::new("/nowhere/tether"), &AppIdentity::release(), false),
            ["-g", "-b", "dev.tether.Tether"]
        );
    }

    // MARK: tether app

    #[test]
    fn open_starts_tether_and_waits_for_it() {
        let bundle = Bundle::new();
        let mut f = fake(
            &bundle.cli(),
            vec![None, None, Some(state(42, ServerSwitch::On))],
            ok,
        );
        let outcome = app(
            AppVerb::Open {
                hidden: true,
                headless: false,
            },
            &mut f.machine,
        );
        assert_eq!(outcome.code, exit::OK);
        assert_eq!(
            outcome.stdout,
            ["Opened Tether (pid 42). Its MCP server is on."]
        );
        let calls = f.calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "/test/open");
        assert!(calls[0].1.contains(&"-j".to_owned()));
    }

    #[test]
    fn open_of_a_running_tether_reopens_it_unless_hidden() {
        let running = Some(state(7, ServerSwitch::Off));
        let mut f = fake(Path::new("/nowhere/tether"), vec![running.clone()], ok);
        let outcome = app(
            AppVerb::Open {
                hidden: true,
                headless: false,
            },
            &mut f.machine,
        );
        assert_eq!(outcome.code, exit::OK);
        assert!(outcome.stdout[0].starts_with("Tether is already running (pid 7)."));
        assert!(f.calls.borrow().is_empty());

        let mut f = fake(Path::new("/nowhere/tether"), vec![running], ok);
        let outcome = app(
            AppVerb::Open {
                hidden: false,
                headless: false,
            },
            &mut f.machine,
        );
        assert_eq!(outcome.code, exit::OK);
        assert_eq!(
            outcome.stdout,
            ["Tether is running (pid 7). Its MCP server is off; `tether mcp on` turns it on."]
        );
        assert_eq!(f.calls.borrow()[0].1, ["-g", "-b", "dev.tether.Tether"]);
    }

    #[test]
    fn open_that_never_starts_is_unreachable_and_a_failed_open_fails() {
        let mut f = fake(Path::new("/nowhere/tether"), vec![None], ok);
        assert_eq!(
            app(
                AppVerb::Open {
                    hidden: false,
                    headless: false,
                },
                &mut f.machine
            )
            .code,
            exit::UNREACHABLE
        );
        let mut f = fake(Path::new("/nowhere/tether"), vec![None], |_, _| {
            Ok(Ran {
                success: false,
                stderr: "Unable to find application".into(),
                ..Ran::default()
            })
        });
        let outcome = app(
            AppVerb::Open {
                hidden: false,
                headless: false,
            },
            &mut f.machine,
        );
        assert_eq!(outcome.code, exit::FAILED);
        assert_eq!(
            outcome.stderr,
            ["tether: could not open Tether: Unable to find application"]
        );
    }

    #[test]
    fn quit_asks_the_process_in_the_state_file_and_waits_for_it_to_go() {
        let mut f = fake(
            Path::new("/nowhere/tether"),
            vec![
                Some(state(99, ServerSwitch::On)),
                Some(state(99, ServerSwitch::On)),
                None,
            ],
            ok,
        );
        let outcome = app(AppVerb::Quit, &mut f.machine);
        assert_eq!(outcome, Outcome::ok(["Tether quit.".to_owned()]));
        assert_eq!(*f.quits.borrow(), [99]);
        // It never runs a program: no `open`, no Apple Event.
        assert!(f.calls.borrow().is_empty());
    }

    #[test]
    fn quit_when_not_running_or_when_tether_stays() {
        let mut f = fake(Path::new("/nowhere/tether"), vec![None], ok);
        assert_eq!(
            app(AppVerb::Quit, &mut f.machine),
            Outcome::ok(["Tether is not running.".to_owned()])
        );
        assert!(f.quits.borrow().is_empty());

        let mut f = fake(
            Path::new("/nowhere/tether"),
            vec![Some(state(5, ServerSwitch::Off))],
            ok,
        );
        let outcome = app(AppVerb::Quit, &mut f.machine);
        assert_eq!(outcome.code, exit::FAILED);
        assert!(outcome.stderr[0].contains("still running"), "{outcome:?}");
    }

    // MARK: tether mcp

    #[test]
    fn status_reads_the_state_file_and_never_opens_or_connects() {
        let mut f = fake(
            Path::new("/nowhere/tether"),
            vec![Some(state(3, ServerSwitch::On))],
            ok,
        );
        let on = mcp(McpVerb::Status, false, &mut f.machine);
        assert_eq!(on.code, exit::OK);
        assert_eq!(
            on.stdout,
            [
                "Tether's MCP server is on (pid 3).",
                "Socket: /test/mcp.sock"
            ]
        );

        let starting = ServerState {
            starting: true,
            ..state(3, ServerSwitch::On)
        };
        let mut f = fake(Path::new("/nowhere/tether"), vec![Some(starting)], ok);
        let starting = mcp(McpVerb::Status, true, &mut f.machine);
        assert_eq!(starting.code, exit::UNREACHABLE);
        let report: Value = serde_json::from_str(&starting.stdout[0]).unwrap();
        assert_eq!(report["state"], "starting");
        assert_eq!(report["server_on"], false);

        let mut f = fake(
            Path::new("/nowhere/tether"),
            vec![Some(state(3, ServerSwitch::Off))],
            ok,
        );
        let off = mcp(McpVerb::Status, true, &mut f.machine);
        assert_eq!(off.code, exit::UNREACHABLE);
        let report: Value = serde_json::from_str(&off.stdout[0]).unwrap();
        assert_eq!(
            report,
            json!({"state": "off", "running": true, "server_on": false, "pid": 3, "socket": "/test/mcp.sock"})
        );

        let mut f = fake(Path::new("/nowhere/tether"), vec![None], |_, _| {
            Ok(Ran {
                success: true,
                stdout: "1\n".into(),
                ..Ran::default()
            })
        });
        let stopped = mcp(McpVerb::Status, false, &mut f.machine);
        assert_eq!(stopped.code, exit::UNREACHABLE);
        assert!(stopped.stdout[0].contains("turns on when it opens"));
        // Only a read of the preference.
        assert_eq!(
            *f.calls.borrow(),
            [(
                "/usr/bin/defaults".to_owned(),
                vec![
                    "read".to_owned(),
                    "dev.tether.Tether".into(),
                    "MCPServerEnabled".into()
                ]
            )]
        );
    }

    #[test]
    fn on_and_off_write_the_preference_and_wait_for_a_running_tether() {
        let mut f = fake(
            Path::new("/nowhere/tether"),
            vec![
                Some(state(8, ServerSwitch::Off)),
                Some(state(8, ServerSwitch::Off)),
                Some(state(8, ServerSwitch::On)),
            ],
            ok,
        );
        let outcome = mcp(McpVerb::On, false, &mut f.machine);
        assert_eq!(
            outcome,
            Outcome::ok([
                "Turned Tether's MCP server on.".to_owned(),
                "Socket: /test/mcp.sock".to_owned()
            ])
        );
        assert_eq!(
            *f.calls.borrow(),
            [(
                "/usr/bin/defaults".to_owned(),
                [
                    "write",
                    "dev.tether.Tether",
                    "MCPServerEnabled",
                    "-bool",
                    "true"
                ]
                .map(str::to_owned)
                .to_vec()
            )]
        );

        // Not running: saved for the next launch, and nothing is opened.
        let mut f = fake(Path::new("/nowhere/tether"), vec![None], ok);
        let outcome = mcp(McpVerb::Off, false, &mut f.machine);
        assert_eq!(
            outcome,
            Outcome::ok([
                "Tether is not running. Its MCP server will be off when it opens.".to_owned()
            ])
        );
        assert_eq!(f.calls.borrow()[0].1[4], "false");
        assert_eq!(programs(&f.calls), ["/usr/bin/defaults"]);
    }

    #[test]
    fn each_build_has_its_own_names() {
        // The release's, pinned.
        let release = AppIdentity::release();
        assert_eq!(
            headless_log(Path::new("/test/home"), &release),
            PathBuf::from("/test/home/Library/Logs/Tether/Headless.log")
        );
        // A Debug build's tool switches, starts and quits only the Debug app.
        let debug = AppIdentity::resolving(Some("dev.tether.Tether.debug"));
        assert_eq!(debug.quit_request(), "dev.tether.Tether.debug.quitRequest");
        assert_eq!(
            open_arguments(Path::new("/nowhere/tether"), &debug, false),
            ["-g", "-b", "dev.tether.Tether.debug"]
        );
        let mut f = fake(Path::new("/nowhere/tether"), vec![None], ok);
        f.machine.identity = debug;
        mcp(McpVerb::Off, false, &mut f.machine);
        assert_eq!(f.calls.borrow()[0].1[1], "dev.tether.Tether.debug");
    }

    #[test]
    fn a_tether_that_does_not_follow_the_preference_is_a_failure() {
        let mut f = fake(
            Path::new("/nowhere/tether"),
            vec![Some(state(8, ServerSwitch::On))],
            ok,
        );
        let outcome = mcp(McpVerb::Off, false, &mut f.machine);
        assert_eq!(outcome.code, exit::FAILED);
        assert!(outcome.stderr[0].contains("has not turned its MCP server off"));

        let mut f = fake(Path::new("/nowhere/tether"), vec![None], |_, _| {
            Ok(Ran {
                success: false,
                stderr: "Could not write domain".into(),
                ..Ran::default()
            })
        });
        let outcome = mcp(McpVerb::On, false, &mut f.machine);
        assert_eq!(outcome.code, exit::FAILED);
        assert_eq!(
            outcome.stderr,
            ["tether: could not save the setting: Could not write domain"]
        );
    }

    #[test]
    fn setup_print_shows_the_commands_settings_runs() {
        let bundle = Bundle::new();
        let helper = bundle.helper().to_string_lossy().into_owned();
        let mut f = fake(&bundle.cli(), vec![None], ok);
        let claude = mcp(
            McpVerb::Setup {
                agent: SetupAgent::Claude,
                print: true,
                headless: false,
            },
            false,
            &mut f.machine,
        );
        assert_eq!(
            claude.stdout,
            [
                "claude mcp remove --scope user tether || true".to_owned(),
                format!("claude mcp add --scope user tether -- \"{helper}\""),
            ]
        );
        let codex = mcp(
            McpVerb::Setup {
                agent: SetupAgent::Codex,
                print: true,
                headless: false,
            },
            false,
            &mut f.machine,
        );
        assert_eq!(
            codex.stdout,
            [format!("codex mcp add tether -- \"{helper}\"")]
        );
        // Printing runs nothing.
        assert!(f.calls.borrow().is_empty());
    }

    #[test]
    fn setup_runs_them_in_order_and_a_missing_remove_is_fine() {
        let bundle = Bundle::new();
        let helper = bundle.helper().to_string_lossy().into_owned();
        let mut f = fake(&bundle.cli(), vec![None], |_, arguments| {
            Ok(Ran {
                // Nothing to remove the first time.
                success: arguments[1] != "remove",
                ..Ran::default()
            })
        });
        let outcome = mcp(
            McpVerb::Setup {
                agent: SetupAgent::Claude,
                print: false,
                headless: false,
            },
            false,
            &mut f.machine,
        );
        assert_eq!(outcome.code, exit::OK, "{outcome:?}");
        assert!(outcome.stdout[0].starts_with("Connected Claude Code to Tether."));
        let calls = f.calls.borrow();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].0, "claude");
        assert_eq!(
            calls[1].1,
            [
                "mcp",
                "add",
                "--scope",
                "user",
                "tether",
                "--",
                helper.as_str()
            ]
        );
    }

    #[test]
    fn setup_fails_with_the_agents_words_or_a_missing_command() {
        let bundle = Bundle::new();
        let mut f = fake(&bundle.cli(), vec![None], |_, _| {
            Ok(Ran {
                success: false,
                stderr: "not logged in".into(),
                ..Ran::default()
            })
        });
        let outcome = mcp(
            McpVerb::Setup {
                agent: SetupAgent::Codex,
                print: false,
                headless: false,
            },
            false,
            &mut f.machine,
        );
        assert_eq!(outcome.code, exit::FAILED);
        assert!(
            outcome.stderr[0].ends_with("failed: not logged in"),
            "{outcome:?}"
        );

        let mut f = fake(&bundle.cli(), vec![None], |program, _| {
            Err(format!("`{program}` was not found on PATH"))
        });
        let outcome = mcp(
            McpVerb::Setup {
                agent: SetupAgent::Claude,
                print: false,
                headless: false,
            },
            false,
            &mut f.machine,
        );
        assert_eq!(outcome.code, exit::FAILED);
        assert!(
            outcome.stderr[0]
                .contains("could not connect Claude Code: `claude` was not found on PATH"),
            "{outcome:?}"
        );
    }

    #[test]
    fn nightly_setup_leaves_the_stable_server_alone() {
        let nightly = AppIdentity::resolving(Some("dev.tether.Tether.nightly"));
        let helper = Path::new("/Applications/Tether Nightly.app/Contents/MacOS/tether-mcp");
        let config = config_json(nightly.command_name(), helper);
        let servers = &config["mcpServers"];
        assert!(servers.get("tether").is_none());
        assert_eq!(
            servers["tether-nightly"]["command"],
            helper.to_str().unwrap()
        );
        for agent in [SetupAgent::Claude, SetupAgent::Codex] {
            for (_, args, _) in setup_commands(nightly.command_name(), agent, helper, false) {
                assert!(args.iter().any(|s| s == "tether-nightly"));
                assert!(!args.iter().any(|s| s == "tether"));
            }
        }
    }

    #[test]
    fn config_prints_the_entry_other_clients_take() {
        let bundle = Bundle::new();
        let mut f = fake(&bundle.cli(), vec![None], ok);
        let outcome = mcp(McpVerb::Config, false, &mut f.machine);
        let printed: Value = serde_json::from_str(&outcome.stdout.join("\n")).unwrap();
        assert_eq!(
            printed,
            json!({"mcpServers": {"tether": {"command": bundle.helper().to_string_lossy(), "args": []}}})
        );
        assert!(f.calls.borrow().is_empty());

        let mut f = fake(Path::new("/nowhere/tether"), vec![None], ok);
        assert_eq!(
            mcp(McpVerb::Config, false, &mut f.machine).code,
            exit::FAILED
        );
    }

    #[test]
    fn no_mcp_command_opens_tether() {
        let bundle = Bundle::new();
        for verb in [
            McpVerb::Status,
            McpVerb::On,
            McpVerb::Off,
            McpVerb::Config,
            McpVerb::Setup {
                agent: SetupAgent::Codex,
                print: false,
                headless: false,
            },
        ] {
            let mut f = fake(&bundle.cli(), vec![None], ok);
            mcp(verb, false, &mut f.machine);
            assert!(
                !programs(&f.calls).iter().any(|p| p.ends_with("open")),
                "{verb:?}"
            );
            assert!(f.quits.borrow().is_empty());
        }
    }

    // MARK: Headless

    #[test]
    fn setup_with_headless_registers_the_flag_and_says_notifications_only() {
        let bundle = Bundle::new();
        let helper = bundle.helper().to_string_lossy().into_owned();
        let mut f = fake(&bundle.cli(), vec![None], ok);
        let printed = mcp(
            McpVerb::Setup {
                agent: SetupAgent::Claude,
                print: true,
                headless: true,
            },
            false,
            &mut f.machine,
        );
        assert_eq!(
            printed.stdout,
            [
                "claude mcp remove --scope user tether || true".to_owned(),
                format!("claude mcp add --scope user tether -- \"{helper}\" --headless"),
            ]
        );
        assert_eq!(printed.stderr, [HEADLESS_SETUP_NOTE]);
        let codex = mcp(
            McpVerb::Setup {
                agent: SetupAgent::Codex,
                print: true,
                headless: true,
            },
            false,
            &mut f.machine,
        );
        assert_eq!(
            codex.stdout,
            [format!("codex mcp add tether -- \"{helper}\" --headless")]
        );
        assert!(f.calls.borrow().is_empty());

        // Run for real against the fake: the flag follows the helper, and one line says it.
        let mut f = fake(&bundle.cli(), vec![None], ok);
        let outcome = mcp(
            McpVerb::Setup {
                agent: SetupAgent::Codex,
                print: false,
                headless: true,
            },
            false,
            &mut f.machine,
        );
        assert_eq!(outcome.code, exit::OK, "{outcome:?}");
        assert_eq!(
            f.calls.borrow()[0].1,
            ["mcp", "add", "tether", "--", helper.as_str(), "--headless"]
        );
        assert_eq!(outcome.stdout.last().unwrap(), HEADLESS_SETUP_NOTE);
        assert!(HEADLESS_SETUP_NOTE.contains("only as Mac notifications"));
    }

    #[test]
    fn open_headless_starts_a_new_copy_on_the_socket_and_says_where_the_log_is() {
        let bundle = Bundle::new();
        let app_path = bundle.app().to_string_lossy().into_owned();
        let mut f = fake(
            &bundle.cli(),
            vec![None, None, Some(state(51, ServerSwitch::On))],
            ok,
        );
        let outcome = app(
            AppVerb::Open {
                hidden: false,
                headless: true,
            },
            &mut f.machine,
        );
        assert_eq!(outcome.code, exit::OK, "{outcome:?}");
        assert_eq!(outcome.stdout[0], "Opened Tether headless (pid 51).");
        assert!(
            outcome.stdout[1].contains("/test/home/Library/Logs/Tether/Headless.log"),
            "{outcome:?}"
        );
        assert!(outcome.stdout[1].contains("`tether app quit` stops it"));
        assert_eq!(
            f.calls.borrow()[0].1,
            [
                "-g",
                "-j",
                "-n",
                "--env",
                "TETHER_MCP_SOCKET=/test/mcp.sock",
                app_path.as_str(),
                "--args",
                "--headless",
                "--detached"
            ]
        );
    }

    #[test]
    fn open_headless_refuses_while_another_tether_serves_the_socket() {
        let mut f = fake(
            Path::new("/nowhere/tether"),
            vec![Some(state(77, ServerSwitch::On))],
            ok,
        );
        let outcome = app(
            AppVerb::Open {
                hidden: false,
                headless: true,
            },
            &mut f.machine,
        );
        assert_eq!(outcome.code, exit::ALREADY_RUNNING);
        assert_eq!(outcome.stderr, [format!("tether: {}", already_running(77))]);
        assert!(outcome.stderr[0].contains("`tether app quit`"));
        // Nothing was run and nothing was sent to the running copy.
        assert!(f.calls.borrow().is_empty());
        assert!(f.quits.borrow().is_empty());
    }

    #[test]
    fn shell_words_are_quoted_only_when_needed() {
        assert_eq!(shell_word("tether"), "tether");
        assert_eq!(shell_word("/a b/$x\"y"), "\"/a b/\\$x\\\"y\"");
    }
}
