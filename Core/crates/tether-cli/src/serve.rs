//! `tether serve`: runs the standalone `tether-daemon` directly without requiring `Tether.app`,
//! optionally exposing an authenticated loopback HTTP MCP bridge beside it.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::net::Ipv4Addr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tether_core::tools::catalog::{AllowList, Tool, parse_allow};
use tether_mcp::{DAEMON_NAME, SOCKET_ENVIRONMENT_KEY};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;

use crate::app::{Machine, already_running};
use crate::http_bridge::Bridge;
use crate::mac_settings;
use crate::remote_connect::{self, RemoteUrl};
use crate::render::print_json;
use crate::session::{Failure, Options, exit};
use crate::tunnel::{self, QuickTunnel};

/// Names the daemon's file of service headers for the hub.
const HUB_HEADERS_VARIABLE: &str = tether_hub_link::service_headers::HUB_VARIABLE;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Request {
    pub allow: Option<String>,
    pub device_set: Option<String>,
    pub state_dir: Option<String>,
    pub http_port: Option<u16>,
    pub web: bool,
    pub web_port: Option<u16>,
    pub web_root: Option<String>,
    pub web_api_only: bool,
    pub android_only: bool,
    pub boot_avds: Vec<String>,
    pub network: bool,
    /// `--tailscale`: also serve the page to machines on this Mac's Tailscale tailnet.
    pub tailscale: bool,
    pub browser_network_capture: bool,
    /// `--browser-saved-passcodes`: every paired browser may use a passcode saved without Touch ID.
    pub browser_saved_passcodes: bool,
    pub allow_hosts: Vec<String>,
    pub tunnel: bool,
    pub public_origin: Option<RemoteUrl>,
    pub demo: bool,
    pub detached: bool,
    /// The fleet hub to join, and the file holding this Mac's token for it. The token itself
    /// never becomes an argument; without a file the daemon reads `TETHER_HUB_TOKEN`.
    pub hub: Option<String>,
    pub hub_token_file: Option<String>,
    /// `--hub-headers`: the private file of headers an access proxy in front of the hub asks
    /// for. It reaches the daemon as `TETHER_HUB_HEADERS_FILE`, never as an argument.
    pub hub_headers_file: Option<String>,
    pub fleet_agent_access: bool,
    /// Keep files for each held device on this Mac, behind the hub's lease channel.
    pub fleet_agent_files: bool,
    /// Let an agent connect ports of the virtual device it holds.
    pub fleet_agent_ports: bool,
    /// The only ports of that device it may connect, as numbers and ranges.
    pub fleet_agent_port_list: Option<String>,
    /// Let a program of an agent watch the virtual device it holds live and touch it.
    pub fleet_agent_screen: bool,
    /// Let an agent use adb on the emulator it holds. Only for a worker with one of its own.
    pub fleet_agent_adb: bool,
    /// `--screen-previews`: answer the hub with small stills of devices no person holds.
    pub screen_previews: bool,
    /// `--hub-updates`: the hub's administrators may update Tether on this Mac.
    pub hub_updates: bool,
    pub fleet_agents_only: bool,
    /// `--lab-devices`: offer enrolled lab phones to the hub's agents.
    pub lab_devices: bool,
    /// Whether the hub may have this Mac install iOS runtimes and Android images.
    pub components: ComponentInstalls,
    /// `--auto-enroll`: enroll ready phones plugged in by cable.
    pub auto_enroll: bool,
    pub fleet_avd_idle_exit: bool,
    pub fleet_simulator: Option<String>,
    pub fleet_emulator: Option<String>,
    /// Hardware from an Android baseline, as `cores=4,memory=4096,gpu=host`.
    pub fleet_emulator_hardware: Option<String>,
    /// The baseline both came from, as `name@version#digest`.
    pub fleet_baseline_pin: Option<String>,
    /// `--fleet-create`: the rules for a device that is made once a booking asks for one.
    pub fleet_create: Option<String>,
    /// `--fleet-simulator-sandbox`: the worker's simulator runs in a sandbox of macOS. The text
    /// is `--fleet-simulator-sandbox-ports`, empty for none.
    pub fleet_simulator_sandbox: Option<String>,
    /// `--fleet-prepare`: one private device for setting up a baseline, kept at the end.
    pub fleet_prepare: bool,
    pub fleet_worker_pool: Option<String>,
    pub fleet_worker_limit: Option<String>,
    pub fleet_worker_warm: bool,
    pub fleet_worker_idle: Option<String>,
    /// `--recover-simulators`: the daemon may end a broken simulator service while nothing uses it.
    pub recover_simulators: bool,
    /// `--allow-display-sleep`: while joined to the hub, keep the Mac awake but not its display.
    pub allow_display_sleep: bool,
    /// `--real-devices` (`Some(true)`) or `--no-real-devices` (`Some(false)`); `None` leaves the
    /// choice to the daemon, which serves them unless the Mac joins a hub.
    pub real_devices: Option<bool>,
    /// `--device-sessions`: keep each device for one person at a time on a Mac that is not
    /// joined to a hub (a joined Mac always does).
    pub device_sessions: bool,
    /// `--session-grace`, in seconds: how long a device waits for its person after they leave.
    pub session_grace: Option<u64>,
    /// `--load-limit`, checked: a percentage, or `off`. A joined Mac uses the hub's instead.
    pub load_limit: Option<String>,
    /// `--agent-devices`: how many devices agents may keep started; `None` is `auto`.
    pub agent_devices: Option<u32>,
    /// `--device-sound` (`Some(true)`) or `--no-device-sound` (`Some(false)`): whether a browser
    /// that asks hears the device it shows. `None` leaves it to the daemon, which has it off.
    pub device_sound: Option<bool>,
    pub browser_microphone: bool,
    /// `--run-goal`: offer `run_goal` to Claude Code, Codex and Gemini in Antigravity.
    pub run_goal: bool,
    /// What this Mac offers, how its simulators start and what it keeps free, by key
    /// ([`mac_settings::OFFER_KEYS`], [`mac_settings::PROTECT_KEYS`]):
    /// the options' texts, and once [`mac_settings::resolve`] ran also the variables' and the
    /// settings file's.
    pub settings: BTreeMap<&'static str, String>,
}

/// The two options about iOS runtimes and Android images, kept together: what they are called,
/// what they need and how they go on to the daemon.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComponentInstalls {
    /// `--component-installs` as given, checked. An `off` stays, so that it wins over the
    /// settings file; `None` leaves the choice to the file.
    pub installs: Option<String>,
    /// `--accept-android-licenses`: Tether may accept the licenses an image asks for.
    pub accept_licenses: bool,
}

impl ComponentInstalls {
    pub const INSTALLS: &str = "component-installs";
    pub const ACCEPT: &str = "accept-android-licenses";

    /// Reads the options as given. `alone` says that they stand where they cannot work: without
    /// a hub, in the demo or on a disposable worker.
    pub fn read(
        installs: Option<&str>,
        accept_licenses: bool,
        alone: bool,
    ) -> Result<Self, String> {
        use tether_components::Policy;
        let policy = installs
            .map(|text| {
                Policy::parse(text)
                    .ok_or("--component-installs expects off, administrators or bookings")
            })
            .transpose()?;
        if alone && (installs.is_some() || accept_licenses) {
            return Err("--component-installs and --accept-android-licenses need --hub, and go with neither --demo nor a private worker".into());
        }
        Ok(Self {
            installs: policy.map(|policy| policy.as_str().to_owned()),
            accept_licenses,
        })
    }

    /// Whether the hub may have this Mac install anything.
    pub fn on(&self) -> bool {
        self.installs
            .as_deref()
            .is_some_and(|policy| policy != tether_components::Policy::Off.as_str())
    }

    fn arguments(&self) -> Vec<String> {
        let mut arguments = Vec::new();
        if !self.on() {
            return arguments;
        }
        if let Some(policy) = &self.installs {
            arguments.extend([format!("--{}", Self::INSTALLS), policy.clone()]);
        }
        if self.accept_licenses {
            arguments.push(format!("--{}", Self::ACCEPT));
        }
        arguments
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    /// Variables to set in the daemon's environment.
    pub environment: Vec<(String, String)>,
    pub notes: Vec<String>,
}

/// Tells the daemon which process supervises it, so that it stops when that process is gone even
/// if it was killed.
pub(crate) const SUPERVISOR_VARIABLE: &str = "TETHER_SUPERVISOR_PID";

/// Locates `tether-daemon`: `TETHER_DAEMON`, sibling next to `executable`, `PATH`, or a local
/// checkout's `build/standalone/bin` / `Packages/TetherDaemon/.build/release` /
/// `.build/packages/debug` (`make test-packages`) / `Packages/TetherDaemon/.build/debug`.
pub fn find_daemon(
    executable: &Path,
    environment: impl Fn(&str) -> Option<String>,
) -> Option<PathBuf> {
    if let Some(found) = tether_mcp::standalone_daemon(executable, &environment) {
        return Some(found);
    }
    let cwd = std::env::current_dir().ok();
    cwd.iter()
        .map(PathBuf::as_path)
        .chain(executable.parent())
        .flat_map(Path::ancestors)
        .flat_map(|root| {
            [
                root.join("build/standalone/bin").join(DAEMON_NAME),
                root.join("Packages/TetherDaemon/.build/release")
                    .join(DAEMON_NAME),
                root.join(".build/packages/debug").join(DAEMON_NAME),
                root.join("Packages/TetherDaemon/.build/debug")
                    .join(DAEMON_NAME),
            ]
        })
        .find(|path| is_executable(path))
}

fn is_executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

pub fn plan(
    request: &Request,
    json: bool,
    machine: &Machine,
    daemon: Option<PathBuf>,
) -> Result<Planned, Failure> {
    if let Some(state) = (machine.state)() {
        return Err(Failure::new(
            exit::ALREADY_RUNNING,
            already_running(state.pid),
        ));
    }
    let allowed = match &request.allow {
        Some(text) => parse_allow(text).map_err(|message| Failure::new(exit::USAGE, message))?,
        None => AllowList::default(),
    };
    let Some(program) = daemon else {
        return Err(Failure::new(
            exit::FAILED,
            if cfg!(target_os = "linux") {
                "could not find tether-daemon for Linux; put tether-linux-daemon beside this command or set TETHER_DAEMON."
            } else {
                "could not find tether-daemon; run `make standalone` (or `Scripts/build-standalone.sh`) or set TETHER_DAEMON."
            },
        ));
    };
    let mut environment = Vec::new();
    let mut arguments = vec![
        "--socket".into(),
        machine.socket.to_string_lossy().into_owned(),
    ];
    if let Some(path) = &request.device_set {
        arguments.extend(["--device-set".into(), path.clone()]);
    }
    if let Some(path) = &request.state_dir {
        arguments.extend(["--state-dir".into(), path.clone()]);
    }
    if !allowed.is_empty() {
        arguments.extend(["--allow".into(), allowed.names()]);
    }
    if request.demo {
        arguments.push("--demo".into());
    }
    if request.android_only {
        arguments.push("--android-only".into());
    }
    for avd in &request.boot_avds {
        arguments.extend(["--boot-avd".into(), avd.clone()]);
    }
    if request.detached {
        arguments.push("--detached".into());
    }
    if request.browser_network_capture {
        arguments.push("--browser-network-capture".into());
    }
    if request.browser_saved_passcodes {
        arguments.push("--browser-saved-passcodes".into());
    }
    match request.real_devices {
        Some(true) => arguments.push("--real-devices".into()),
        Some(false) => arguments.push("--no-real-devices".into()),
        None => {}
    }
    if request.device_sessions {
        arguments.push("--device-sessions".into());
    }
    if let Some(seconds) = request.session_grace {
        arguments.extend(["--session-grace".into(), format!("{seconds}s")]);
    }
    if let Some(limit) = &request.load_limit {
        arguments.extend(["--load-limit".into(), limit.clone()]);
    }
    if let Some(count) = request.agent_devices {
        arguments.extend(["--agent-devices".into(), count.to_string()]);
    }
    if request.browser_microphone {
        arguments.push("--browser-microphone".into());
    }
    if request.run_goal {
        arguments.push("--run-goal".into());
    }
    for (key, value) in &request.settings {
        arguments.extend([format!("--{key}"), value.clone()]);
    }
    match request.device_sound {
        Some(true) => arguments.push("--device-sound".into()),
        Some(false) => arguments.push("--no-device-sound".into()),
        None => {}
    }
    if request.hub.is_some() || request.fleet_prepare {
        for (option, value) in [
            ("--fleet-simulator", &request.fleet_simulator),
            ("--fleet-emulator", &request.fleet_emulator),
            (
                "--fleet-emulator-hardware",
                &request.fleet_emulator_hardware,
            ),
            // A daemon that does not know this option refuses to start: it would make a new
            // device where a copy of a saved one is wanted.
            ("--fleet-baseline-pin", &request.fleet_baseline_pin),
            ("--fleet-create", &request.fleet_create),
            ("--fleet-worker-pool", &request.fleet_worker_pool),
        ] {
            if let Some(value) = value {
                arguments.extend([option.into(), value.clone()]);
            }
        }
        // Nor does one that does not know this one run a simulator without its sandbox.
        if let Some(ports) = &request.fleet_simulator_sandbox {
            arguments.push("--fleet-simulator-sandbox".into());
            if !ports.is_empty() {
                arguments.extend(["--fleet-simulator-sandbox-ports".into(), ports.clone()]);
            }
        }
        if request.fleet_prepare {
            arguments.push("--fleet-prepare".into());
        }
    }
    if let Some(hub) = &request.hub {
        // The daemon turns its browser endpoints on for the hub by itself.
        arguments.extend(["--hub".into(), hub.clone()]);
        if request.fleet_agent_access {
            arguments.push("--fleet-agent-access".into());
        }
        if request.fleet_agent_files {
            arguments.push("--fleet-agent-files".into());
        }
        if request.fleet_agent_ports {
            arguments.push("--fleet-agent-ports".into());
        }
        if request.fleet_agent_adb {
            arguments.push("--fleet-agent-adb".into());
        }
        if let Some(list) = &request.fleet_agent_port_list {
            arguments.extend(["--fleet-agent-port-list".into(), list.clone()]);
        }
        if request.fleet_agent_screen {
            arguments.push("--fleet-agent-screen".into());
        }
        if request.screen_previews {
            arguments.push("--screen-previews".into());
        }
        if request.hub_updates {
            arguments.push("--hub-updates".into());
        }
        if request.fleet_agents_only {
            arguments.push("--fleet-agents-only".into());
        }
        if request.lab_devices {
            arguments.push("--lab-devices".into());
        }
        if request.auto_enroll {
            arguments.push("--auto-enroll".into());
        }
        arguments.extend(request.components.arguments());
        if request.fleet_avd_idle_exit {
            arguments.push("--fleet-avd-idle-exit".into());
        }
        if let Some(count) = &request.fleet_worker_limit {
            arguments.extend(["--fleet-worker-limit".into(), count.clone()]);
        }
        if request.fleet_worker_warm {
            arguments.push("--fleet-worker-warm".into());
        }
        if let Some(idle) = &request.fleet_worker_idle {
            arguments.extend(["--fleet-worker-idle".into(), idle.clone()]);
        }
        if request.recover_simulators {
            arguments.push("--recover-simulators".into());
        }
        if let Some(path) = &request.hub_token_file {
            arguments.extend(["--hub-token-file".into(), path.clone()]);
        }
        if let Some(path) = &request.hub_headers_file {
            // Read now, so that a wrong file stops the run here; only the path goes on.
            tether_hub_link::ServiceHeaders::read(Path::new(path))
                .map_err(|message| Failure::new(exit::USAGE, message))?;
            environment.push((HUB_HEADERS_VARIABLE.to_owned(), path.clone()));
        }
        if request.allow_display_sleep {
            arguments.push("--allow-display-sleep".into());
        }
    }
    if request.web {
        if request.hub.is_some() {
            // Under a hub, members pair through the hub: no code of this Mac's own at startup.
            if request.web_port.is_some() || request.web_root.is_some() || request.web_api_only {
                arguments.push("--web".into());
            }
        } else if request.web_port.is_some()
            || request.web_root.is_some()
            || request.web_api_only
            || request.network
            || request.tailscale
            || !request.allow_hosts.is_empty()
            || request.tunnel
            || request.public_origin.is_some()
        {
            arguments.extend(["--web".into(), "--session-pair".into()]);
        } else {
            arguments.push("--session-web-if-available".into());
        }
        if let Some(port) = request.web_port {
            arguments.extend(["--web-port".into(), port.to_string()]);
        }
        if let Some(path) = &request.web_root {
            arguments.extend(["--web-root".into(), path.clone()]);
        }
        if request.web_api_only {
            arguments.push("--web-api-only".into());
        }
        if request.network {
            arguments.push("--network".into());
        }
        if request.tailscale {
            arguments.push("--tailscale".into());
        }
        if !request.allow_hosts.is_empty() {
            arguments.extend(["--allow-host".into(), request.allow_hosts.join(",")]);
        }
    }
    if json {
        arguments.push("--json".into());
    }
    let notes = allow_notes(&allowed);
    Ok(Planned {
        program,
        arguments,
        environment,
        notes,
    })
}

fn allow_notes(allowed: &AllowList) -> Vec<String> {
    let mut notes: Vec<String> = allowed
        .still_ask
        .iter()
        .map(|tool| {
            let why = if *tool == Tool::UnpairDevice {
                "cannot be undone from this Mac"
            } else if *tool == Tool::PasteText {
                "writes to the device's pasteboard"
            } else {
                "erases data"
            };
            format!(
                "{} {why}, so Tether still asks before it runs.",
                tool.name()
            )
        })
        .collect();
    let left_out = allowed.left_out_names();
    if !left_out.is_empty() {
        notes.push(format!(
            "--allow all leaves out {}: asked every time unless you name the tool in --allow.",
            spoken_list(&left_out)
        ));
    }
    notes
}

fn spoken_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// `request` with this Mac's settings file and variables, after printing what does not count.
pub(crate) fn with_settings(request: &Request) -> Result<Request, Failure> {
    let (request, notes) = mac_settings::resolve(request, &|name| std::env::var(name).ok())
        .map_err(|message| Failure::new(exit::USAGE, message))?;
    for note in notes {
        eprintln!("tether: {note}");
    }
    Ok(request)
}

/// `tether serve config …`.
pub fn config(
    config: &tether_hub_link::settings::Config,
    request: &Request,
    json_output: bool,
) -> i32 {
    use tether_hub_link::settings::Config;
    let config = match config {
        Config::List { .. } => &Config::List { json: json_output },
        other => other,
    };
    let result = mac_settings::run(
        config,
        request,
        &|name| std::env::var(name).ok(),
        &crate::service::restart_command,
        &mut io::stdout(),
    );
    match result {
        Ok(()) => exit::OK,
        Err(message) => {
            eprintln!("tether: {message}");
            exit::FAILED
        }
    }
}

pub fn run(request: &Request, options: &Options, json_output: bool) -> i32 {
    let request = &match with_settings(request) {
        Ok(request) => request,
        Err(failure) => {
            eprintln!("tether: {}", failure.message);
            return failure.code;
        }
    };
    let machine = Machine::live(options);
    let daemon = find_daemon(&machine.executable, |key| std::env::var(key).ok());
    let planned = match plan(request, json_output, &machine, daemon) {
        Ok(planned) => planned,
        Err(failure) => {
            eprintln!("tether: {}", failure.message);
            return failure.code;
        }
    };
    for note in &planned.notes {
        eprintln!("tether: {note}");
    }
    // A process that writes its own log (`--log-file`) stays as the daemon's parent: the log's
    // writer lives in it.
    if request.http_port.is_some()
        || request.tunnel
        || request.public_origin.is_some()
        || crate::service::capturing()
    {
        return match run_supervised(request, &planned, &machine.socket, options, json_output) {
            Ok(()) => exit::OK,
            Err(failure) => {
                eprintln!("tether: {}", failure.message);
                failure.code
            }
        };
    }
    use std::os::unix::process::CommandExt;
    let error = std::process::Command::new(&planned.program)
        .args(&planned.arguments)
        .envs(planned.environment.iter().map(|(key, value)| (key, value)))
        .env(SOCKET_ENVIRONMENT_KEY, &machine.socket)
        .exec();
    eprintln!(
        "tether: could not start {}: {error}",
        planned.program.display()
    );
    exit::FAILED
}

fn run_supervised(
    request: &Request,
    planned: &Planned,
    socket: &Path,
    options: &Options,
    json_output: bool,
) -> Result<(), Failure> {
    let token = if request.http_port.is_some() {
        Some(match remote_connect::token(options.auth_token.as_deref()) {
            Some(token) => {
                remote_connect::authorization(&token)?;
                token
            }
            None => remote_connect::random_token()?,
        })
    } else {
        None
    };
    tunnel::runtime()?.block_on(async {
        let mut interrupt = crate::service::Stops::new()?;
        let mut daemon_args = planned.arguments.clone();
        let mut quick_tunnel: Option<QuickTunnel> = None;
        let mut proxy_listener: Option<TcpListener> = None;
        if request.tunnel {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .await
                .map_err(|error| {
                    Failure::new(
                        exit::FAILED,
                        format!("could not bind the loopback tunnel forwarder: {error}"),
                    )
                })?;
            let proxy_addr = listener
                .local_addr()
                .map_err(|error| Failure::new(exit::FAILED, error.to_string()))?;
            let local_proxy = format!("http://{proxy_addr}");
            let started = tokio::select! {
                _ = interrupt.recv() => return Ok(()),
                result = QuickTunnel::start(&local_proxy) => result?,
            };
            daemon_args.extend([
                "--allow-host".into(),
                started.origin().authority().to_owned(),
            ]);
            if request.web_port.is_none() {
                daemon_args.extend(["--web-port".into(), "0".into()]);
            }
            quick_tunnel = Some(started);
            proxy_listener = Some(listener);
        }
        let public_origin = quick_tunnel
            .as_ref()
            .map(|t| t.origin().clone())
            .or_else(|| request.public_origin.clone());
        let pipe_stdout = public_origin.is_some();

        let mut command = Command::new(&planned.program);
        command
            .args(&daemon_args)
            .envs(planned.environment.iter().map(|(key, value)| (key, value)))
            .env(SOCKET_ENVIRONMENT_KEY, socket)
            .env(SUPERVISOR_VARIABLE, std::process::id().to_string())
            .kill_on_drop(true);
        if pipe_stdout {
            command.stdout(Stdio::piped());
        }
        let mut child = command.spawn().map_err(|error| {
            Failure::new(
                exit::FAILED,
                format!("could not start {}: {error}", planned.program.display()),
            )
        })?;

        let mut forwarder_handle: Option<tokio::task::JoinHandle<()>> = None;
        let stdout_task = if let Some(stdout) = child.stdout.take() {
            let origin = public_origin.clone();
            let (port_tx, mut port_rx) = tokio::sync::oneshot::channel::<u16>();
            let reader_task = tokio::spawn(async move {
                let mut reader = BufReader::new(stdout);
                let mut line = String::new();
                let mut port_tx = Some(port_tx);
                let mut emitted_public = false;
                loop {
                    line.clear();
                    match reader.read_line(&mut line).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let trimmed = line.trim_end_matches(['\r', '\n']);
                            println!("{trimmed}");
                            if !emitted_public
                                && let Some(ref origin) = origin
                                && let Some((code, port)) = extract_pairing(trimmed)
                            {
                                emitted_public = true;
                                if let Some(tx) = port_tx.take() {
                                    let _ = tx.send(port);
                                }
                                let public_url = format!("{}/#pair={code}", origin.url());
                                if json_output {
                                    print_json(
                                        &json!({"event": "public", "public_url": public_url}),
                                    );
                                } else {
                                    println!("Public:    {public_url}");
                                }
                            }
                            let _ = io::stdout().flush();
                        }
                    }
                }
            });
            if let Some(listener) = proxy_listener.take() {
                forwarder_handle = Some(tokio::spawn(async move {
                    if let Ok(port) = (&mut port_rx).await {
                        forward_tcp(listener, port).await;
                    }
                }));
            }
            Some(reader_task)
        } else {
            None
        };

        let bridge_handle = if let (Some(http_port), Some(token)) = (request.http_port, token) {
            let ready = tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    if tether_mcp::try_connect(socket).is_some() {
                        return Ok(());
                    }
                    if let Some(status) = child
                        .try_wait()
                        .map_err(|error| Failure::new(exit::FAILED, error.to_string()))?
                    {
                        return Err(Failure::new(
                            exit::FAILED,
                            format!(
                                "tether-daemon stopped before opening its MCP socket ({status})."
                            ),
                        ));
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            });
            tokio::select! {
                _ = interrupt.recv() => {
                    stop_daemon(&mut child).await;
                    if let Some(mut tunnel) = quick_tunnel { let _ = tunnel.stop().await; }
                    if let Some(h) = forwarder_handle { h.abort(); }
                    if let Some(h) = stdout_task { h.abort(); }
                    return Ok(());
                }
                result = ready => match result {
                    Ok(Ok(())) => {}
                    Ok(Err(failure)) => {
                        if let Some(mut tunnel) = quick_tunnel { let _ = tunnel.stop().await; }
                        if let Some(h) = forwarder_handle { h.abort(); }
                        if let Some(h) = stdout_task { h.abort(); }
                        return Err(failure);
                    }
                    Err(_) => {
                        stop_daemon(&mut child).await;
                        if let Some(mut tunnel) = quick_tunnel { let _ = tunnel.stop().await; }
                        if let Some(h) = forwarder_handle { h.abort(); }
                        if let Some(h) = stdout_task { h.abort(); }
                        return Err(Failure::new(
                            exit::FAILED,
                            "tether-daemon did not open its MCP socket within 20 seconds.",
                        ));
                    }
                },
            }
            let bridge = Bridge::bind(socket.to_path_buf(), http_port, &token)
                .await
                .map_err(|error| {
                    Failure::new(
                        exit::FAILED,
                        format!("could not bind the loopback MCP bridge: {error}"),
                    )
                })?;
            let local = format!(
                "http://{}",
                bridge
                    .local_addr()
                    .map_err(|error| Failure::new(exit::FAILED, error.to_string()))?
            );
            if json_output {
                print_json(&json!({"event": "http_bridge", "local_url": local, "token": token}));
            } else {
                println!("HTTP MCP:   {local}\nToken:      {token}");
            }
            io::stdout()
                .flush()
                .map_err(|error| Failure::new(exit::FAILED, error.to_string()))?;
            Some(tokio::spawn(async move { bridge.serve().await }))
        } else {
            None
        };

        let result = match (quick_tunnel.as_mut(), bridge_handle) {
            (Some(tunnel), Some(mut bridge)) => tokio::select! {
                _ = interrupt.recv() => {
                    stop_daemon(&mut child).await;
                    let _ = tunnel.stop().await;
                    bridge.abort();
                    Ok(())
                }
                failure = tunnel.wait_exit() => {
                    stop_daemon(&mut child).await;
                    bridge.abort();
                    Err(failure)
                }
                status = child.wait() => {
                    let _ = tunnel.stop().await;
                    bridge.abort();
                    daemon_exited(status)
                }
                res = &mut bridge => {
                    stop_daemon(&mut child).await;
                    let _ = tunnel.stop().await;
                    bridge_task_exited(res)
                }
            },
            (Some(tunnel), None) => tokio::select! {
                _ = interrupt.recv() => {
                    stop_daemon(&mut child).await;
                    let _ = tunnel.stop().await;
                    Ok(())
                }
                failure = tunnel.wait_exit() => {
                    stop_daemon(&mut child).await;
                    Err(failure)
                }
                status = child.wait() => {
                    let _ = tunnel.stop().await;
                    daemon_exited(status)
                }
            },
            (None, Some(mut bridge)) => tokio::select! {
                _ = interrupt.recv() => {
                    stop_daemon(&mut child).await;
                    bridge.abort();
                    Ok(())
                }
                status = child.wait() => {
                    bridge.abort();
                    daemon_exited(status)
                }
                res = &mut bridge => {
                    stop_daemon(&mut child).await;
                    bridge_task_exited(res)
                }
            },
            (None, None) => tokio::select! {
                _ = interrupt.recv() => {
                    stop_daemon(&mut child).await;
                    Ok(())
                }
                status = child.wait() => daemon_exited(status),
            },
        };
        if let Some(h) = forwarder_handle {
            h.abort();
        }
        if let Some(h) = stdout_task {
            let _ = tokio::time::timeout(Duration::from_millis(200), h).await;
        }
        result
    })
}

/// Asks the daemon to stop and waits for it, so it can take devices off its capture proxy and
/// delete its temporary simulators. Kills it only if it does not exit in time.
pub(crate) async fn stop_daemon(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id().and_then(|pid| libc::pid_t::try_from(pid).ok()) {
        // SAFETY: the child has not been waited for, so the process id is still its own.
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
    // A service's manager waits longer (`tether service`: 120 s for a Mac), so its daemon may
    // finish retiring devices.
    let within = if crate::service::capturing() {
        tether_service::Kind::Mac.stop_timeout() - Duration::from_secs(10)
    } else {
        Duration::from_secs(20)
    };
    if tokio::time::timeout(within, child.wait()).await.is_err() {
        let _ = child.kill().await;
    }
}

pub(crate) fn daemon_exited(status: io::Result<std::process::ExitStatus>) -> Result<(), Failure> {
    let status = status.map_err(|error| Failure::new(exit::FAILED, error.to_string()))?;
    if status.success() {
        Ok(())
    } else {
        Err(Failure::new(
            exit::FAILED,
            format!("tether-daemon stopped ({status})."),
        ))
    }
}

fn bridge_task_exited(res: Result<io::Result<()>, tokio::task::JoinError>) -> Result<(), Failure> {
    match res {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(Failure::new(
            exit::FAILED,
            format!("the MCP bridge stopped: {error}"),
        )),
        Err(error) => Err(Failure::new(
            exit::FAILED,
            format!("the MCP bridge stopped: {error}"),
        )),
    }
}

async fn forward_tcp(listener: TcpListener, upstream_port: u16) {
    while let Ok((mut inbound, _)) = listener.accept().await {
        tokio::spawn(async move {
            if let Ok(mut outbound) = TcpStream::connect((Ipv4Addr::LOCALHOST, upstream_port)).await
            {
                let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
            }
        });
    }
}

/// Extracts `(code, port)` from either a `tether-daemon` JSON pairing event or human line:
/// `Open http://localhost:<port>/#pair=<code> to pair...`
pub(crate) fn extract_pairing(line: &str) -> Option<(String, u16)> {
    if let Ok(value) = serde_json::from_str::<Value>(line)
        && value.get("event").and_then(Value::as_str) == Some("pairing")
        && let Some(code) = value.get("code").and_then(Value::as_str)
        && let Some(port) = value
            .get("port")
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            })
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p != 0)
    {
        return Some((code.to_owned(), port));
    }
    let start = line.find("http://localhost:")?;
    let rest = &line[start + "http://localhost:".len()..];
    let (port_str, after_port) = rest.split_once("/#pair=")?;
    let port: u16 = port_str.parse().ok().filter(|p| *p != 0)?;
    let code: String = after_port
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    (!code.is_empty()).then_some((code, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_machine(socket: PathBuf, running: bool) -> Machine {
        Machine {
            executable: PathBuf::from("/usr/local/bin/tether"),
            socket,
            identity: tether_mcp::AppIdentity::release(),
            state: Box::new(move || {
                running.then_some(tether_core::statefile::ServerState {
                    pid: 42,
                    server: tether_core::statefile::ServerSwitch::On,
                    process_started: None,
                    starting: false,
                })
            }),
            run: Box::new(|_, _| unreachable!()),
            post_quit: Box::new(|_| unreachable!()),
            open_command: "/test/open".into(),
            home: PathBuf::from("/tmp"),
            wait: Duration::from_millis(10),
            poll: Duration::from_millis(1),
        }
    }

    #[tokio::test]
    async fn stopping_the_daemon_lets_it_finish_what_it_was_doing() {
        use tokio::io::AsyncReadExt;
        let mut child = Command::new("/bin/sh")
            .args([
                "-c",
                "trap 'kill $!; echo cleaned up; exit 0' TERM; echo ready; sleep 30 & wait",
            ])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        output.read_line(&mut line).await.unwrap();
        assert_eq!(line, "ready\n");
        stop_daemon(&mut child).await;
        let mut rest = String::new();
        output.read_to_string(&mut rest).await.unwrap();
        assert_eq!(rest, "cleaned up\n");
    }

    #[cfg(unix)]
    #[test]
    fn the_daemon_gets_the_service_headers_file_in_its_environment_and_a_public_one_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("tether-serve-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("headers.json");
        std::fs::write(&file, r#"{"X-Access-Client-Secret": "s3cret"}"#).unwrap();
        let path = file.to_string_lossy().into_owned();
        let planned = |mode: u32| {
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
            plan(
                &Request {
                    hub: Some("https://fleet.example.com".into()),
                    hub_headers_file: Some(path.clone()),
                    ..Request::default()
                },
                false,
                &fake_machine(folder.join("socket"), false),
                Some(folder.join("tether-daemon")),
            )
        };
        let good = planned(0o600).unwrap();
        assert_eq!(
            good.environment,
            [("TETHER_HUB_HEADERS_FILE".to_owned(), path.clone())]
        );
        assert!(
            !good
                .arguments
                .iter()
                .any(|argument| argument.contains("headers") || argument.contains("s3cret"))
        );
        let refused = planned(0o644).err().unwrap();
        assert!(refused.message.contains("chmod 600"), "{}", refused.message);
        assert!(!refused.message.contains("s3cret"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn builds_daemon_arguments_and_refuses_when_already_running_or_missing() {
        let socket = PathBuf::from("/tmp/tether-serve-test/mcp.sock");
        let daemon = PathBuf::from("/opt/tether/tether-daemon");
        let planned = plan(
            &Request {
                allow: Some("open_url,install_app".into()),
                device_set: Some("/tmp/sims".into()),
                state_dir: Some("/tmp/state".into()),
                http_port: Some(48630),
                web: true,
                web_port: Some(48635),
                web_root: None,
                web_api_only: false,
                android_only: false,
                boot_avds: Vec::new(),
                network: true,
                tailscale: true,
                allow_hosts: vec!["sim.example.com".into()],
                tunnel: false,
                public_origin: None,
                demo: true,
                detached: true,
                browser_network_capture: true,
                browser_saved_passcodes: true,
                hub: None,
                hub_token_file: None,
                hub_headers_file: None,
                fleet_agent_access: false,
                fleet_agent_files: false,
                fleet_agent_ports: false,
                fleet_agent_port_list: None,
                fleet_agent_screen: false,
                fleet_agent_adb: false,
                screen_previews: false,
                hub_updates: false,
                fleet_agents_only: false,
                lab_devices: false,
                components: Default::default(),
                auto_enroll: false,
                fleet_avd_idle_exit: false,
                fleet_simulator: None,
                fleet_emulator: None,
                fleet_emulator_hardware: None,
                fleet_baseline_pin: None,
                fleet_create: None,
                fleet_simulator_sandbox: None,
                fleet_prepare: false,
                fleet_worker_pool: None,
                fleet_worker_limit: None,
                fleet_worker_warm: false,
                fleet_worker_idle: None,
                recover_simulators: false,
                allow_display_sleep: false,
                real_devices: None,
                device_sessions: false,
                device_sound: None,
                browser_microphone: false,
                run_goal: false,
                session_grace: None,
                load_limit: None,
                agent_devices: None,
                settings: BTreeMap::from([("tags", "ci,gpu".to_owned())]),
            },
            true,
            &fake_machine(socket.clone(), false),
            Some(daemon.clone()),
        )
        .unwrap();
        assert_eq!(planned.program, daemon);
        assert_eq!(
            planned.arguments,
            [
                "--socket",
                "/tmp/tether-serve-test/mcp.sock",
                "--device-set",
                "/tmp/sims",
                "--state-dir",
                "/tmp/state",
                "--allow",
                "open_url,install_app",
                "--demo",
                "--detached",
                "--browser-network-capture",
                "--browser-saved-passcodes",
                "--tags",
                "ci,gpu",
                "--web",
                "--session-pair",
                "--web-port",
                "48635",
                "--network",
                "--tailscale",
                "--allow-host",
                "sim.example.com",
                "--json"
            ]
        );

        assert_eq!(
            extract_pairing(
                "Open http://localhost:48632/#pair=428913 to pair. Code 428913 expires at 2026-12-08T05:00:00Z."
            ),
            Some(("428913".into(), 48632))
        );
        assert_eq!(
            extract_pairing(r#"{"event":"pairing","code":"991122","port":"51234"}"#),
            Some(("991122".into(), 51234))
        );

        let managed = plan(
            &Request {
                hub: Some("https://fleet.example.com".into()),
                fleet_agent_access: true,
                fleet_agent_files: false,
                fleet_agent_ports: false,
                fleet_agent_port_list: None,
                fleet_agent_screen: false,
                fleet_agent_adb: false,
                fleet_agents_only: true,
                lab_devices: false,
                components: Default::default(),
                auto_enroll: false,
                android_only: true,
                fleet_avd_idle_exit: true,
                ..Request::default()
            },
            false,
            &fake_machine(socket.clone(), false),
            Some(daemon.clone()),
        )
        .unwrap();
        assert!(
            managed
                .arguments
                .iter()
                .any(|arg| arg == "--fleet-avd-idle-exit")
        );

        // What the Mac offers for a held device reaches the daemon, with the agent access it needs.
        let files = plan(
            &Request {
                hub: Some("https://fleet.example.com".into()),
                fleet_agent_access: true,
                fleet_agent_files: true,
                fleet_agent_ports: true,
                fleet_agent_port_list: Some("8081,3000-3999".into()),
                fleet_agent_screen: true,
                fleet_agent_adb: true,
                screen_previews: true,
                hub_updates: true,
                ..Request::default()
            },
            false,
            &fake_machine(socket.clone(), false),
            Some(daemon.clone()),
        )
        .unwrap();
        assert!(files.arguments.windows(4).any(|w| w
            == [
                "--fleet-agent-access",
                "--fleet-agent-files",
                "--fleet-agent-ports",
                "--fleet-agent-adb"
            ]));
        assert!(files.arguments.windows(3).any(|w| w
            == [
                "--fleet-agent-port-list",
                "8081,3000-3999",
                "--fleet-agent-screen"
            ]));
        for flag in ["--screen-previews", "--hub-updates"] {
            assert!(files.arguments.iter().any(|arg| arg == flag), "{flag}");
        }
        let without = plan(
            &Request {
                hub: Some("https://fleet.example.com".into()),
                fleet_agent_access: true,
                ..Request::default()
            },
            false,
            &fake_machine(socket.clone(), false),
            Some(daemon.clone()),
        )
        .unwrap();
        assert!(!without.arguments.iter().any(|arg| {
            arg == "--fleet-agent-files"
                || arg == "--fleet-agent-ports"
                || arg == "--fleet-agent-port-list"
                || arg == "--fleet-agent-screen"
                || arg == "--fleet-agent-adb"
                || arg == "--screen-previews"
                || arg == "--hub-updates"
        }));

        let dedicated = plan(
            &Request {
                hub: Some("https://fleet.example.com".into()),
                fleet_agent_access: true,
                fleet_agent_files: false,
                fleet_agent_ports: false,
                fleet_agent_port_list: None,
                fleet_agent_screen: false,
                fleet_agent_adb: false,
                fleet_agents_only: true,
                lab_devices: false,
                components: Default::default(),
                auto_enroll: false,
                fleet_simulator: Some("phone@runtime".into()),
                detached: true,
                fleet_worker_pool: Some("/tmp/private pool".into()),
                fleet_baseline_pin: Some("phone@1#aa".into()),
                fleet_worker_limit: Some("2".into()),
                fleet_worker_warm: true,
                fleet_worker_idle: Some("15m".into()),
                recover_simulators: true,
                ..Request::default()
            },
            false,
            &fake_machine(socket.clone(), false),
            Some(daemon.clone()),
        )
        .unwrap();
        assert!(dedicated.arguments.windows(4).any(|w| w
            == [
                "--fleet-baseline-pin",
                "phone@1#aa",
                "--fleet-worker-pool",
                "/tmp/private pool",
            ]));
        assert!(
            !dedicated
                .arguments
                .iter()
                .any(|arg| arg == "--fleet-prepare")
        );
        assert!(dedicated.arguments.windows(5).any(|w| w
            == [
                "--fleet-worker-limit",
                "2",
                "--fleet-worker-warm",
                "--fleet-worker-idle",
                "15m"
            ]));
        assert!(
            dedicated
                .arguments
                .windows(2)
                .any(|w| w == ["--fleet-agent-access", "--fleet-agents-only"])
        );

        assert!(
            dedicated
                .arguments
                .windows(2)
                .any(|w| w == ["--fleet-simulator", "phone@runtime"])
        );

        let rules = r#"{"platform":"ios","models":["*"],"os":["*"]}"#;
        let waiting = plan(
            &Request {
                hub: Some("https://fleet.example.com".into()),
                fleet_agent_access: true,
                fleet_agents_only: true,
                detached: true,
                fleet_create: Some(rules.into()),
                fleet_simulator_sandbox: Some("8081".into()),
                fleet_worker_pool: Some("/tmp/pool".into()),
                ..Request::default()
            },
            false,
            &fake_machine(socket.clone(), false),
            Some(daemon.clone()),
        )
        .unwrap();
        assert!(
            waiting
                .arguments
                .windows(2)
                .any(|w| w == ["--fleet-create", rules])
        );
        let sandbox = [
            "--fleet-simulator-sandbox",
            "--fleet-simulator-sandbox-ports",
            "8081",
        ];
        assert!(waiting.arguments.windows(3).any(|w| w == sandbox));

        // A preparation carries its device without any hub.
        let prepared = plan(
            &Request {
                detached: true,
                fleet_prepare: true,
                fleet_simulator: Some("phone@runtime".into()),
                fleet_baseline_pin: Some("phone@1#aa".into()),
                fleet_worker_pool: Some("/tmp/pool".into()),
                ..Request::default()
            },
            true,
            &fake_machine(socket.clone(), false),
            Some(daemon.clone()),
        )
        .unwrap();
        assert_eq!(
            prepared.arguments[2..],
            [
                "--detached",
                "--fleet-simulator",
                "phone@runtime",
                "--fleet-baseline-pin",
                "phone@1#aa",
                "--fleet-worker-pool",
                "/tmp/pool",
                "--fleet-prepare",
                "--json"
            ]
        );

        // Device sessions and their grace period go to the daemon as they are.
        let kept = plan(
            &Request {
                device_sessions: true,
                session_grace: Some(90),
                load_limit: Some("off".into()),
                agent_devices: Some(2),
                ..Request::default()
            },
            false,
            &fake_machine(socket.clone(), false),
            Some(daemon.clone()),
        )
        .unwrap();
        assert!(
            kept.arguments
                .windows(3)
                .any(|w| w == ["--device-sessions", "--session-grace", "90s"]),
            "{:?}",
            kept.arguments
        );
        assert!(
            kept.arguments
                .windows(4)
                .any(|w| w == ["--load-limit", "off", "--agent-devices", "2"]),
            "{:?}",
            kept.arguments
        );

        // run_goal goes to the daemon only when asked for.
        let goals = |run_goal| {
            plan(
                &Request {
                    run_goal,
                    ..Request::default()
                },
                false,
                &fake_machine(socket.clone(), false),
                Some(daemon.clone()),
            )
            .unwrap()
            .arguments
            .contains(&"--run-goal".to_owned())
        };
        assert!(goals(true));
        assert!(!goals(false));

        // Device sound goes to the daemon only when asked for, either way.
        let sound = |device_sound| {
            plan(
                &Request {
                    device_sound,
                    ..Request::default()
                },
                false,
                &fake_machine(socket.clone(), false),
                Some(daemon.clone()),
            )
            .unwrap()
            .arguments
        };
        assert!(sound(Some(true)).contains(&"--device-sound".to_string()));
        assert!(sound(Some(false)).contains(&"--no-device-sound".to_string()));
        assert!(!sound(None).iter().any(|a| a.contains("device-sound")));

        // Under a hub, the daemon turns the endpoints on and opens no code of its own.
        let joined = plan(
            &Request {
                web: true,
                web_port: Some(48745),
                hub: Some("https://fleet.example.com".into()),
                hub_token_file: Some("/tmp/hub-token".into()),
                allow_display_sleep: true,
                real_devices: Some(true),
                ..Request::default()
            },
            false,
            &fake_machine(socket.clone(), false),
            Some(daemon.clone()),
        )
        .unwrap();
        assert_eq!(
            joined.arguments,
            [
                "--socket",
                "/tmp/tether-serve-test/mcp.sock",
                "--real-devices",
                "--hub",
                "https://fleet.example.com",
                "--hub-token-file",
                "/tmp/hub-token",
                "--allow-display-sleep",
                "--web",
                "--web-port",
                "48745",
            ]
        );
        assert!(
            !joined
                .arguments
                .iter()
                .any(|argument| argument.contains("thub_"))
        );

        let running = plan(
            &Request::default(),
            false,
            &fake_machine(socket.clone(), true),
            Some(daemon),
        )
        .unwrap_err();
        assert_eq!(running.code, exit::ALREADY_RUNNING);

        let missing = plan(
            &Request::default(),
            false,
            &fake_machine(socket, false),
            None,
        )
        .unwrap_err();
        assert_eq!(missing.code, exit::FAILED);
        assert!(missing.message.contains("tether-daemon"));
    }
}
