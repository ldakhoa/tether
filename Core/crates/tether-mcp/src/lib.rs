//! The stdio MCP helper agents launch (`claude mcp add tether -- …/tether-mcp`).
//!
//! It connects to Tether's socket and copies bytes both ways. When it cannot connect it starts
//! Tether in the background and waits; when Tether runs with its server off it says so at once.
//! With no connection every request gets a JSON-RPC error the agent can show the user, and each
//! one looks again for a Tether that has come up since.
//! stdout carries protocol bytes only; diagnostics go to stderr.

use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
pub use tether_core::identity::{AppIdentity, BUNDLE_IDENTIFIER_KEY};
use tether_core::statefile::{HostState, host_state, local_use_off};

pub const SOCKET_ENVIRONMENT_KEY: &str = "TETHER_MCP_SOCKET";
/// Set to any non-empty value to never start Tether: with no socket the helper fails at once.
pub const NO_LAUNCH_KEY: &str = "TETHER_MCP_NO_LAUNCH";
/// Replaces `/usr/bin/open`, for tests that must not start the real app.
pub const OPEN_COMMAND_KEY: &str = "TETHER_MCP_OPEN_COMMAND";
/// Path to the standalone `tether-daemon` executable, used when running without `Tether.app`.
pub const DAEMON_ENVIRONMENT_KEY: &str = "TETHER_DAEMON";
/// On Linux the host is a program of its own (`tether-linux-host`), under its own name so that a
/// Mac that builds the whole workspace never takes it for the Mac's.
pub const DAEMON_NAME: &str = if cfg!(target_os = "linux") {
    "tether-linux-daemon"
} else {
    "tether-daemon"
};
pub const LAUNCHED_BY_AGENT_ARGUMENT: &str = "--launched-by-agent";
/// Tether runs headless: no window, Dock icon or menu bar item, and its MCP server always on.
pub const HEADLESS_ARGUMENT: &str = "--headless";
/// With `--headless`: no terminal is attached. Events go to the log file
/// (`AppIdentity::headless_log_path` in the home folder) and approvals come as Mac notifications only.
pub const DETACHED_ARGUMENT: &str = "--detached";
pub const NOT_CONNECTED_CODE: i64 = -32000;
/// The word for [`failure::local_use_off`], the same as `tether_hub_link::refusal`'s.
pub const LOCAL_USE_OFF_CODE: &str = "local_use_off";

pub mod failure {
    use super::NO_LAUNCH_KEY;

    pub const SERVER_OFF: &str =
        "Tether's MCP server is off. Turn it on in Tether → Settings → MCP, then reconnect.";

    /// Tether was there when the helper started and is gone now. It is not opened again.
    pub const NOT_RUNNING: &str = "Tether is not running. Open Tether, then reconnect.";

    /// What [`could_not_start`] says of a host that went away before it listened.
    pub const STOPPED: &str = "it stopped while it was starting";

    pub fn could_not_start(detail: &str) -> String {
        format!(
            "Tether is not running and could not be started ({detail}). Open Tether, then reconnect."
        )
    }

    const ELSEWHERE: &str = "Nothing answers at ";

    /// Nothing answers at a socket named for this run, and the app would listen elsewhere.
    pub fn elsewhere(socket: &std::path::Path) -> String {
        format!(
            "{ELSEWHERE}{}, and the Tether this command would start listens at its own socket, so it was not started. Start the server for that socket, or leave out --socket and TETHER_MCP_SOCKET.",
            socket.display()
        )
    }

    pub fn is_elsewhere(message: &str) -> bool {
        message.starts_with(ELSEWHERE)
    }

    /// The Mac lends its devices to the hub at `hub`, so nothing here is started or asked.
    pub fn local_use_off(hub: &str) -> String {
        tether_core::statefile::local_use_off_sentence(hub)
    }

    pub fn is_local_use_off(message: &str) -> bool {
        message.starts_with(tether_core::statefile::LOCAL_USE_OFF)
    }

    pub fn launch_disabled() -> String {
        format!(
            "Tether is not accepting connections and starting it automatically is disabled ({NO_LAUNCH_KEY} is set). Open Tether and turn on Settings → MCP, then reconnect."
        )
    }

    pub fn startup_timeout(seconds: u64) -> String {
        format!(
            "Tether was started but its MCP server did not come up within {seconds} seconds. Check Tether → Settings → MCP, then reconnect."
        )
    }
}

/// `$TETHER_MCP_SOCKET`, else the build's own: `~/Library/Application Support/Tether/mcp.sock`
/// for the release.
pub fn socket_path(
    identity: &AppIdentity,
    environment: impl Fn(&str) -> Option<String>,
) -> PathBuf {
    if let Some(path) = environment(SOCKET_ENVIRONMENT_KEY).filter(|p| !p.is_empty()) {
        return PathBuf::from(path);
    }
    let home = environment("HOME").unwrap_or_else(|| "/".into());
    identity.socket_path(Path::new(&home))
}

/// The `.app` that contains `executable` (`Something.app/Contents/MacOS/tether-mcp`).
pub fn app_bundle(executable: &Path) -> Option<PathBuf> {
    let resolved = std::fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    let mac_os = resolved.parent()?;
    let contents = mac_os.parent()?;
    let bundle = contents.parent()?;
    let is_app = bundle.extension().is_some_and(|e| e == "app");
    (mac_os.file_name()? == "MacOS" && contents.file_name()? == "Contents" && is_app)
        .then(|| bundle.to_path_buf())
}

/// Finds the standalone `tether-daemon` executable, when installed outside an app bundle.
///
/// Search order: `TETHER_DAEMON`, sibling [`DAEMON_NAME`] beside `executable`, then `PATH`.
pub fn standalone_daemon(
    executable: &Path,
    environment: impl Fn(&str) -> Option<String>,
) -> Option<PathBuf> {
    if let Some(path) = environment(DAEMON_ENVIRONMENT_KEY).filter(|p| !p.is_empty()) {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if app_bundle(executable).is_none() {
        for base in [
            Some(executable.to_path_buf()),
            std::fs::canonicalize(executable).ok(),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(dir) = base.parent() {
                let sibling = dir.join(DAEMON_NAME);
                if sibling.is_file() {
                    return Some(sibling);
                }
            }
        }
    }
    if let Some(path_var) = environment("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(DAEMON_NAME);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Spawns `tether-daemon` detached in its own process group for `socket_path`.
pub fn spawn_standalone_daemon(daemon: &Path, socket_path: &Path) -> Result<(), String> {
    use std::os::unix::process::CommandExt;

    let mut command = std::process::Command::new(daemon);
    command
        .args([DETACHED_ARGUMENT, "--socket"])
        .arg(socket_path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0);
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", daemon.display()))?;
    // Until its parent asks how it ended, a daemon that is gone still counts as a live process,
    // and the wait for its socket would go on.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Arguments for `open`: start the containing app hidden, or the build by bundle id.
pub fn open_arguments(executable: &Path, identity: &AppIdentity) -> Vec<String> {
    open_arguments_for(executable, identity, false)
}

/// Arguments for `open`; `headless` starts Tether headless with no terminal instead of hidden.
pub fn open_arguments_for(
    executable: &Path,
    identity: &AppIdentity,
    headless: bool,
) -> Vec<String> {
    let mut arguments: Vec<String> = vec!["-g".into(), "-j".into()];
    match app_bundle(executable) {
        Some(bundle) => arguments.push(bundle.to_string_lossy().trim_end_matches('/').to_owned()),
        None => arguments.extend(["-b".into(), identity.bundle_identifier().into()]),
    }
    arguments.extend(["--args".into(), LAUNCHED_BY_AGENT_ARGUMENT.into()]);
    if headless {
        arguments.extend([HEADLESS_ARGUMENT.into(), DETACHED_ARGUMENT.into()]);
    }
    arguments
}

/// The helper's own arguments: `--headless`, or nothing. Returns whether to start Tether
/// headless.
pub fn parse_arguments(arguments: &[String]) -> Result<bool, String> {
    let mut headless = false;
    for argument in arguments {
        match argument.as_str() {
            HEADLESS_ARGUMENT => headless = true,
            other => {
                return Err(format!(
                    "unknown argument \"{other}\"; the only option is {HEADLESS_ARGUMENT}, which starts Tether headless when it is not running"
                ));
            }
        }
    }
    Ok(headless)
}

/// Starts Tether for the helper at the given executable path, to listen at the given socket.
pub type Launcher = Box<dyn Fn(&Path, &Path) -> Result<(), String>>;

/// How the helper starts something to listen at a socket nobody answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchRoute {
    /// The standalone daemon, told to listen at that socket.
    Daemon(PathBuf),
    /// The app, through `open`.
    Open,
    /// Nothing: the app `open` would start listens elsewhere, so starting it cannot help, and it
    /// would be a Tether the caller never asked for.
    Refused,
}

/// Chooses how to start Tether for `socket`. `app_socket` is where the app `open` starts
/// listens; a socket named somewhere else (`--socket`, `TETHER_MCP_SOCKET`) is never answered
/// by it, so only a standalone daemon, or an `open` command the caller named, is used for one.
pub fn launch_route(
    socket: &Path,
    app_socket: &Path,
    daemon: Option<&Path>,
    prefer_daemon: bool,
    explicit_open: bool,
) -> LaunchRoute {
    if let Some(daemon) = daemon
        && prefer_daemon
    {
        return LaunchRoute::Daemon(daemon.to_path_buf());
    }
    if explicit_open || socket == app_socket {
        return LaunchRoute::Open;
    }
    match daemon {
        Some(daemon) => LaunchRoute::Daemon(daemon.to_path_buf()),
        None => LaunchRoute::Refused,
    }
}

/// Everything the helper needs from the outside world, so its decisions can be tested.
pub struct Context {
    pub socket_path: PathBuf,
    pub executable: PathBuf,
    pub launch_disabled: bool,
    /// Start Tether headless instead of hidden when it is not running (`tether-mcp --headless`).
    pub headless: bool,
    pub host_state: Box<dyn Fn() -> HostState>,
    /// The hub of a host that keeps the socket closed, from the note beside it.
    pub local_use_off: Box<dyn Fn() -> Option<String>>,
    pub launch: Launcher,
    /// How long to wait for the socket of a running app whose server reads as off.
    pub grace: Duration,
    pub startup: Duration,
    /// How long to wait, all in all, for a live host that says it is still getting ready.
    pub preparing: Duration,
    pub poll_interval: Duration,
}

impl Context {
    pub fn live() -> Self {
        Self::live_with(false)
    }

    /// The live context; `headless` starts Tether headless when it is not running.
    pub fn live_with(headless: bool) -> Self {
        let environment = |key: &str| std::env::var(key).ok();
        let executable = std::env::current_exe()
            .unwrap_or_else(|_| PathBuf::from(std::env::args().next().unwrap_or_default()));
        // The app this helper is inside, or `TETHER_BUNDLE_ID`, or the release.
        let identity = AppIdentity::for_helper(&executable, environment);
        let socket_path = socket_path(&identity, environment);
        let explicit_open = environment(OPEN_COMMAND_KEY).filter(|c| !c.is_empty());
        let open = explicit_open
            .clone()
            .unwrap_or_else(|| "/usr/bin/open".into());
        let daemon = standalone_daemon(&executable, environment);
        let prefer_daemon = explicit_open.is_none()
            && app_bundle(&executable).is_none()
            && daemon.as_ref().is_some_and(|path| {
                environment(DAEMON_ENVIRONMENT_KEY)
                    .filter(|v| !v.is_empty())
                    .is_some()
                    || executable
                        .parent()
                        .is_some_and(|dir| path.parent() == Some(dir))
                    || std::fs::canonicalize(&executable)
                        .ok()
                        .and_then(|p| p.parent().map(Path::to_path_buf))
                        .is_some_and(|dir| path.parent() == Some(dir.as_path()))
            });
        let state_socket = socket_path.clone();
        let note_socket = socket_path.clone();
        let app_socket = identity.socket_path(Path::new(
            &environment("HOME").unwrap_or_else(|| "/".into()),
        ));
        Self {
            launch_disabled: environment(NO_LAUNCH_KEY).is_some_and(|v| !v.is_empty()),
            headless,
            host_state: Box::new(move || host_state(&state_socket)),
            local_use_off: Box::new(move || local_use_off(&note_socket)),
            launch: Box::new(move |executable, socket| {
                let route = launch_route(
                    socket,
                    &app_socket,
                    daemon.as_deref(),
                    prefer_daemon,
                    explicit_open.is_some(),
                );
                match route {
                    LaunchRoute::Daemon(daemon) => spawn_standalone_daemon(&daemon, socket),
                    LaunchRoute::Refused => Err(failure::elsewhere(socket)),
                    LaunchRoute::Open => {
                        // `open` must not touch the protocol: no stdin, and its stdout goes
                        // nowhere.
                        let status = std::process::Command::new(&open)
                            .args(open_arguments_for(executable, &identity, headless))
                            .stdin(std::process::Stdio::null())
                            .stdout(std::process::Stdio::null())
                            .status()
                            .map_err(|e| format!("could not run {open}: {e}"))?;
                        if status.success() {
                            Ok(())
                        } else if explicit_open.is_none()
                            && let Some(daemon) = &daemon
                        {
                            spawn_standalone_daemon(daemon, socket)
                        } else {
                            Err(format!("open exited with {status}"))
                        }
                    }
                }
            }),
            socket_path,
            executable,
            grace: Duration::from_secs(1),
            startup: Duration::from_secs(10),
            // Listing the devices can take longer than `startup`. Agents commonly give a server
            // 30 seconds to answer `initialize`, and should hear from the helper before that.
            preparing: Duration::from_secs(25),
            poll_interval: Duration::from_millis(50),
        }
    }
}

pub fn try_connect(path: &Path) -> Option<UnixStream> {
    let stream = UnixStream::connect(path).ok()?;
    // The helper ignores SIGPIPE at startup. Apple also supports suppressing it per socket.
    #[cfg(target_vendor = "apple")]
    // SAFETY: setsockopt on a valid fd with a correctly sized int option.
    unsafe {
        let on: libc::c_int = 1;
        libc::setsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_NOSIGPIPE,
            (&on as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
    }
    Some(stream)
}

/// Connects to Tether's socket, starting Tether first when it is not running.
pub fn connect(context: &Context) -> Result<UnixStream, String> {
    if let Some(stream) = try_connect(&context.socket_path) {
        return Ok(stream);
    }
    // A host that keeps the socket closed is named, and nothing is started beside it. The note
    // counts for nothing while another Tether runs here.
    if let Some(hub) = (context.local_use_off)() {
        return Err(failure::local_use_off(&hub));
    }
    if context.launch_disabled {
        return Err(failure::launch_disabled());
    }
    match (context.host_state)() {
        HostState::ServerOff => {
            // The user may be turning it on right now; otherwise it is off.
            wait(context, context.grace).ok_or_else(|| failure::SERVER_OFF.to_owned())
        }
        HostState::Starting | HostState::Preparing => wait_for_startup(context),
        HostState::NotRunning => {
            (context.launch)(&context.executable, &context.socket_path).map_err(|e| {
                if failure::is_elsewhere(&e) {
                    e
                } else {
                    failure::could_not_start(&e)
                }
            })?;
            wait_for_startup(context)
        }
    }
}

fn wait(context: &Context, duration: Duration) -> Option<UnixStream> {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        std::thread::sleep(context.poll_interval);
        if let Some(stream) = try_connect(&context.socket_path) {
            return Some(stream);
        }
    }
    None
}

/// Waits for the socket of a host that is starting, and for longer once the host says that it is
/// getting ready. When the host reports its server off, or goes away after it was getting ready,
/// the socket gets only the grace period more.
fn wait_for_startup(context: &Context) -> Result<UnixStream, String> {
    let began = Instant::now();
    let mut limit = context.startup;
    let mut prepared = false;
    let mut off_since: Option<Instant> = None;
    let mut gone_since: Option<Instant> = None;
    while began.elapsed() < limit {
        std::thread::sleep(context.poll_interval);
        if let Some(stream) = try_connect(&context.socket_path) {
            return Ok(stream);
        }
        let state = (context.host_state)();
        if state == HostState::Preparing {
            prepared = true;
            limit = context.startup.max(context.preparing);
        }
        if state == HostState::ServerOff {
            let since = *off_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= context.grace {
                return Err(failure::SERVER_OFF.to_owned());
            }
        } else {
            off_since = None;
        }
        if state == HostState::NotRunning && prepared {
            let since = *gone_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= context.grace {
                return Err(failure::could_not_start(failure::STOPPED));
            }
        } else {
            gone_since = None;
        }
    }
    Err(failure::startup_timeout(limit.as_secs()))
}

// MARK: Copying bytes

fn write_all_fd(fd: i32, mut bytes: &[u8]) -> bool {
    while !bytes.is_empty() {
        // SAFETY: writing from a valid buffer to an fd this process owns.
        let written = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
        if written < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return false;
        }
        bytes = &bytes[written as usize..];
    }
    true
}

/// Copies `input` to the socket and the socket to `output` until either side closes.
pub fn pump(socket: UnixStream, input: i32, output: i32) -> io::Result<()> {
    let socket_fd = socket.as_raw_fd();
    let mut descriptors = [
        libc::pollfd {
            fd: input,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: socket_fd,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        // SAFETY: two valid pollfd entries.
        if unsafe { libc::poll(descriptors.as_mut_ptr(), 2, -1) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        // Read the socket first so a reply that raced with stdin closing is not lost.
        for (index, source, destination) in [(1, socket_fd, output), (0, input, socket_fd)] {
            if descriptors[index].revents == 0 {
                continue;
            }
            // SAFETY: reading into a valid buffer from an fd this process owns.
            let count = unsafe { libc::read(source, buffer.as_mut_ptr().cast(), buffer.len()) };
            if count < 0 {
                let kind = io::Error::last_os_error().kind();
                if matches!(kind, io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock) {
                    continue;
                }
            }
            if count <= 0 || !write_all_fd(destination, &buffer[..count as usize]) {
                return Ok(());
            }
        }
    }
}

// MARK: Fallback

/// Splits bytes into non-empty lines.
#[derive(Default)]
pub struct LineBuffer {
    pending: Vec<u8>,
}

impl LineBuffer {
    pub fn append(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        self.pending.extend_from_slice(bytes);
        let mut lines = Vec::new();
        while let Some(newline) = self.pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=newline).take(newline).collect();
            if !line.is_empty() {
                lines.push(line);
            }
        }
        lines
    }
}

/// The JSON-RPC error reply for one line, or `None` when the line needs none (notifications,
/// responses, garbage).
pub fn error_reply(line: &[u8], message: &str) -> Option<Vec<u8>> {
    let value: Value = serde_json::from_slice(line).ok()?;
    let reply = |item: &Value| -> Option<Value> {
        let request = item.as_object()?;
        request.get("method")?.as_str()?;
        let id = request.get("id").filter(|id| !id.is_null())?;
        let mut error = json!({"code": NOT_CONNECTED_CODE, "message": message});
        if failure::is_local_use_off(message) {
            error["data"] = json!({"code": LOCAL_USE_OFF_CODE});
        }
        Some(json!({"jsonrpc": "2.0", "id": id, "error": error}))
    };
    let payload = match &value {
        Value::Array(batch) => {
            let replies: Vec<Value> = batch.iter().filter_map(reply).collect();
            if replies.is_empty() {
                return None;
            }
            Value::Array(replies)
        }
        single => reply(single)?,
    };
    serde_json::to_vec(&payload).ok()
}

/// Looks for Tether again after the first connection failed. It never starts Tether: the first
/// attempt did if that was called for, and a person may have quit it since.
pub struct Reconnection<'a> {
    context: &'a Context,
    /// Why there is no connection, for the client.
    message: String,
    /// The client's `initialize`, which it sends once and had answered with an error.
    initialize: Option<Value>,
    /// The host that is starting now was already waited for once. Later requests only look.
    waited: bool,
    failed_at: Option<Instant>,
}

/// A connection made for a client that was answered without one.
pub struct Connected {
    pub stream: UnixStream,
    /// What the host already sent for the client.
    pub received: Vec<u8>,
}

impl<'a> Reconnection<'a> {
    /// After [`connect`] failed with `message`.
    pub fn new(context: &'a Context, message: String) -> Self {
        Self {
            context,
            message,
            initialize: None,
            waited: is_starting((context.host_state)()),
            failed_at: None,
        }
    }

    /// A connection ready for the request on `line`, or why there is none.
    pub fn connect_for(&mut self, line: &[u8]) -> Result<Connected, String> {
        let request: Option<Value> = serde_json::from_slice(line).ok();
        let initialize = request.filter(|r| r["method"] == "initialize");
        let handshake = if initialize.is_some() {
            self.initialize = initialize;
            None
        } else {
            self.initialize.clone()
        };
        // Requests sent all at once share one look.
        if self
            .failed_at
            .is_some_and(|at| at.elapsed() < self.context.poll_interval)
        {
            return Err(self.message.clone());
        }
        let connected = self.look().and_then(|stream| {
            // The host answers nothing before `initialize`. A client of a protocol without one
            // sent none, and needs none.
            let received = match handshake {
                Some(initialize) => introduce(&stream, initialize, self.context.startup)?,
                None => Vec::new(),
            };
            Ok(Connected { stream, received })
        });
        if let Err(message) = &connected {
            self.message = message.clone();
            self.failed_at = Some(Instant::now());
        }
        connected
    }

    fn look(&mut self) -> Result<UnixStream, String> {
        if let Some(stream) = try_connect(&self.context.socket_path) {
            return Ok(stream);
        }
        if let Some(hub) = (self.context.local_use_off)() {
            return Err(failure::local_use_off(&hub));
        }
        if self.context.launch_disabled {
            return Err(failure::launch_disabled());
        }
        let state = (self.context.host_state)();
        if is_starting(state) {
            if std::mem::replace(&mut self.waited, true) {
                return Err(self.message.clone());
            }
            return wait_for_startup(self.context);
        }
        self.waited = false;
        if state == HostState::ServerOff {
            return Err(failure::SERVER_OFF.to_owned());
        }
        // Why Tether could not be started stays true. That its server is off does not.
        if self.message == failure::SERVER_OFF || failure::is_local_use_off(&self.message) {
            return Err(failure::NOT_RUNNING.to_owned());
        }
        Err(self.message.clone())
    }
}

fn is_starting(state: HostState) -> bool {
    matches!(state, HostState::Starting | HostState::Preparing)
}

/// Makes the client's handshake for it: sends its `initialize`, keeps the reply from it (it had
/// its answer, an error) and confirms. Returns anything else the host sent meanwhile.
fn introduce(
    mut stream: &UnixStream,
    mut initialize: Value,
    limit: Duration,
) -> Result<Vec<u8>, String> {
    const ID: &str = "tether-mcp-initialize";
    initialize["id"] = json!(ID);
    let no_answer = |_: io::Error| failure::startup_timeout(limit.as_secs());
    stream.set_read_timeout(Some(limit)).map_err(no_answer)?;
    stream
        .write_all(format!("{initialize}\n").as_bytes())
        .map_err(no_answer)?;
    let mut framer = LineBuffer::default();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut others = Vec::new();
    let mut reply: Option<Value> = None;
    while reply.is_none() {
        let count = match stream.read(&mut buffer) {
            Ok(0) => return Err(no_answer(io::ErrorKind::UnexpectedEof.into())),
            Ok(count) => count,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(no_answer(e)),
        };
        for line in framer.append(&buffer[..count]) {
            match serde_json::from_slice::<Value>(&line) {
                Ok(value) if value["id"] == ID => reply = Some(value),
                _ => {
                    others.extend_from_slice(&line);
                    others.push(b'\n');
                }
            }
        }
    }
    others.append(&mut framer.pending);
    if let Some(error) = reply.as_ref().and_then(|r| r["error"]["message"].as_str()) {
        return Err(error.to_owned());
    }
    stream.set_read_timeout(None).map_err(no_answer)?;
    stream
        .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n")
        .map_err(no_answer)?;
    Ok(others)
}

/// Asks `connect` for a connection at each request, and answers the request with its error when
/// there is none. Returns the first connection with the bytes read from `input` that belong on
/// it, from that request on, or `None` once `input` closes.
pub fn answer_until_connected<C>(
    input: impl Read,
    mut output: impl Write,
    mut connect: impl FnMut(&[u8]) -> Result<C, String>,
) -> io::Result<Option<(C, Vec<u8>)>> {
    let mut input = input;
    let mut framer = LineBuffer::default();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let count = match input.read(&mut buffer) {
            Ok(0) => return Ok(None),
            Ok(count) => count,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let lines = framer.append(&buffer[..count]);
        for (index, line) in lines.iter().enumerate() {
            // Only a request gets an answer, so only a request is worth a connection.
            if error_reply(line, "").is_none() {
                continue;
            }
            let message = match connect(line) {
                Ok(connection) => {
                    let mut unsent = Vec::new();
                    for line in &lines[index..] {
                        unsent.extend_from_slice(line);
                        unsent.push(b'\n');
                    }
                    unsent.append(&mut framer.pending);
                    return Ok(Some((connection, unsent)));
                }
                Err(message) => message,
            };
            if let Some(mut reply) = error_reply(line, &message) {
                reply.push(b'\n');
                if output
                    .write_all(&reply)
                    .and_then(|()| output.flush())
                    .is_err()
                {
                    return Ok(None);
                }
            }
        }
    }
}

/// Relays between the client and `stream` until either side closes. Returns the exit status.
fn relay(stream: UnixStream) -> i32 {
    match pump(stream, libc::STDIN_FILENO, libc::STDOUT_FILENO) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("tether-mcp: {error}");
            1
        }
    }
}

/// The helper's whole life. Returns the exit status.
pub fn run(context: &Context) -> i32 {
    // A vanished peer must surface as a failed write, not kill the process.
    // SAFETY: setting a signal disposition.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    match connect(context) {
        Ok(stream) => relay(stream),
        Err(message) => {
            eprintln!("tether-mcp: {message}");
            // SAFETY: stdin and stdout stay open for the life of the process; ManuallyDrop keeps
            // them from being closed here.
            let input = std::mem::ManuallyDrop::new(unsafe {
                std::fs::File::from(OwnedFd::from_raw_fd(libc::STDIN_FILENO))
            });
            let mut reconnection = Reconnection::new(context, message);
            let connected = answer_until_connected(&*input, io::stdout().lock(), |line| {
                reconnection.connect_for(line)
            });
            let Ok(Some((Connected { stream, received }, unsent))) = connected else {
                return 0;
            };
            if write_all_fd(libc::STDOUT_FILENO, &received)
                && write_all_fd(stream.as_raw_fd(), &unsent)
            {
                relay(stream)
            } else {
                0
            }
        }
    }
}

#[cfg(test)]
mod tests;
