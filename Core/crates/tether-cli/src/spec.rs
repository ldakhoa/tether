//! What a command is, and how its arguments are read. Hand-written: the grammar is small, and
//! the same tables print `--help`.

use serde_json::{Map, Value};
pub use tether_fleet_client::spec::{FleetDeviceAccess, Opt, Parsed, parse};

/// Options every command takes, listed once in `--help`.
pub const COMMON: &[Opt] = &[
    Opt::value(
        "device",
        "name-or-id",
        "The device to act on (a name or id from `tether devices`). Left out, $TETHER_DEVICE if it is set, else the one booted device.",
    )
    .short('d'),
    Opt::flag(
        "json",
        "Print the tool's result as JSON, exactly as Tether sent it.",
    ),
    Opt::value(
        "save-script",
        "path",
        "Append a successful tool call and its arguments in plain text for `tether replay`. Keep secrets out.",
    ),
    Opt::flag(
        "save-script-input",
        "With --save-script, also allow typed text and other potentially sensitive input in the file.",
    ),
    Opt::flag(
        "no-launch",
        "Never start Tether (same as TETHER_MCP_NO_LAUNCH=1).",
    ),
    Opt::value(
        "socket",
        "path",
        "Use this socket instead of Tether's own (or TETHER_MCP_SOCKET), e.g. for a second, headless copy.",
    ),
    Opt::value(
        "url",
        "http(s)://host",
        "Use a remote MCP endpoint. Overrides TETHER_URL and the saved connection.",
    ),
    Opt::value(
        "auth-token",
        "token",
        "Bearer token for remote MCP. Overrides TETHER_AUTH_TOKEN.",
    ),
    Opt::value(
        "timeout",
        "seconds",
        "Give up waiting for Tether's answer after this long. Default 300.",
    ),
    Opt::flag("verbose", "Print the protocol lines on stderr.").short('v'),
    Opt::flag("help", "Show help.").short('h'),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Control,
    Devices,
    Screen,
    Touch,
    Apps,
    Build,
    Agents,
}

impl Group {
    pub const ALL: [Self; 7] = [
        Self::Control,
        Self::Devices,
        Self::Screen,
        Self::Touch,
        Self::Apps,
        Self::Build,
        Self::Agents,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Control => "Control",
            Self::Devices => "Devices",
            Self::Screen => "Screen",
            Self::Touch => "Touch and keys",
            Self::Apps => "Apps",
            Self::Build => "Build",
            Self::Agents => "Agent setup",
        }
    }
}

/// What running a command comes down to.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    InstallPair,
    Status,
    Flow,
    Connect(Option<String>),
    Disconnect,
    Tunnel(crate::tunnel::Request),
    /// `tether skill`: works on local files and never connects to Tether.
    Skill(crate::skill::Request),
    /// `tether app`: opens or quits Tether without its socket.
    App(crate::app::AppVerb),
    /// `tether mcp`: the server switch and agent setup, without the socket.
    Mcp(crate::app::McpVerb),
    FleetMcp {
        origin: String,
        screenshots: bool,
        devices: Option<FleetDeviceAccess>,
        build_project: Option<String>,
    },
    ReplayMcp(String),
    /// `tether headless`: becomes Tether, headless, in this terminal.
    Headless(crate::headless::Request),
    /// `tether serve`: runs the standalone daemon without Tether.app.
    Serve(Box<crate::serve::Request>),
    /// `tether serve config`: this Mac's settings file, with the options that go before it.
    ServeConfig(
        tether_hub_link::settings::Config,
        Box<crate::serve::Request>,
    ),
    /// `tether hub`: the fleet hub's commands, and the hub with this Mac joined.
    Hub(crate::hub::Request),
    /// `tether remote browser`: opens browser pairing and prints the links for people.
    RemoteBrowser(crate::remote_browser::Request),
    /// `tether simulator run`: a temporary simulator for one command.
    SimulatorRun(crate::simulator_run::Request),
    /// `tether shutdown --all`: every running virtual device that this Tether started.
    ShutdownAll(crate::shutdown_all::Request),
    /// `tether watch`: the live screen in this terminal.
    Watch(crate::watch::Request),
    /// `tether lab`: the operator's list of test phones, in the state folder, without the socket.
    Lab(crate::lab::Request),
    /// `tether lend`: this Mac's devices for the people and agents of a hub, without the socket.
    Lend(crate::lend::Request),
    /// `tether join`: offer this Mac's own devices to a fleet.
    Join(crate::join::Request),
    /// `tether tools`: the list, or one tool in full.
    Tools(Option<String>),
    /// `tether replay`: run the tool calls in a local script.
    Replay(String),
    /// Any tool, by name: `key=value` pairs are typed by the tool's own schema.
    Call {
        tool: String,
        args: Map<String, Value>,
        pairs: Vec<(String, String)>,
    },
    /// One tool with arguments the command worked out itself.
    Tool {
        tool: &'static str,
        args: Map<String, Value>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub action: Action,
    /// `-o`: where to save image content (a file, or a folder for a default name inside it).
    pub save_to: Option<String>,
    /// The command's result is the saved file: print its path and nothing else on stdout.
    pub path_only: bool,
    /// Never start Tether for this command, as `--no-launch` (e.g. `tether logs`).
    pub never_launches: bool,
}

impl Plan {
    pub fn of(action: Action) -> Self {
        Self {
            action,
            save_to: None,
            path_only: false,
            never_launches: false,
        }
    }

    /// The same plan, never starting Tether.
    pub fn without_launch(mut self) -> Self {
        self.never_launches = true;
        self
    }
}

pub struct Cmd {
    pub name: &'static str,
    pub group: Group,
    pub summary: &'static str,
    /// The arguments as `Usage:` shows them, e.g. `<label> | --x <x> --y <y>`.
    pub usage: &'static str,
    pub options: &'static [Opt],
    pub max_positionals: usize,
    pub notes: &'static str,
    pub example: &'static str,
    pub build: fn(&Parsed) -> Result<Plan, String>,
}
