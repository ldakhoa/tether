//! The hub's commands, shared by the `tether-hub` binary and by `tether hub`: the same words, the
//! same settings and the same environment variables, so one description serves both.
//!
//! Each setting has one flag and one environment variable, and a flag wins over its variable:
//!
//! | Setting       | Flag              | Variable                   | Default                         |
//! |---------------|-------------------|----------------------------|---------------------------------|
//! | state folder  | `--state-dir`     | `TETHER_HUB_STATE_DIR`     | `$XDG_STATE_HOME/tether-hub`, else `~/.local/state/tether-hub` |
//! | listen        | `--listen`        | `TETHER_HUB_LISTEN`        | `127.0.0.1:48640`               |
//! | public origin | `--public-origin` | `TETHER_HUB_PUBLIC_ORIGIN` | none: loopback names only       |
//! | page folder   | `--web-root`      | `TETHER_HUB_WEB_ROOT`      | `web/` beside the `bin/` folder |
//! | session grace | `--session-grace` | `TETHER_HUB_SESSION_GRACE` | `5m`                            |
//! | load limit    | `--load-limit`    | `TETHER_HUB_LOAD_LIMIT`    | `80` (percent), `off` for none  |
//! | agents' cap   | `--agent-devices` | `TETHER_HUB_AGENT_DEVICES` | `auto`: each Mac from its memory |

use std::io::{self, IsTerminal, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::admin::{self, AdminError};
use crate::store::StateDir;
use crate::{DEFAULT_PORT, Hub, HubConfig, default_web_root, log};

/// The environment variable of each setting.
pub const STATE_DIR_VARIABLE: &str = "TETHER_HUB_STATE_DIR";
pub const LISTEN_VARIABLE: &str = "TETHER_HUB_LISTEN";
pub const PUBLIC_ORIGIN_VARIABLE: &str = "TETHER_HUB_PUBLIC_ORIGIN";
pub const TRUSTED_PROXIES_VARIABLE: &str = "TETHER_HUB_TRUSTED_PROXIES";
pub const WEB_ROOT_VARIABLE: &str = "TETHER_HUB_WEB_ROOT";
pub const SESSION_GRACE_VARIABLE: &str = "TETHER_HUB_SESSION_GRACE";
pub const LOAD_LIMIT_VARIABLE: &str = "TETHER_HUB_LOAD_LIMIT";
pub const AGENT_DEVICES_VARIABLE: &str = "TETHER_HUB_AGENT_DEVICES";

/// How long `health` waits for the hub's answer.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(5);

/// The usage text, for `program` (`tether-hub` or `tether hub`).
pub fn usage(program: &str) -> String {
    format!(
        "\
{program}: one address for a team, many Macs behind it.

Usage:
  {program} serve [--listen <address>] [--public-origin https://fleet.example.com]
             [--trusted-proxies <ips>] [--web-root <folder>] [--session-grace <duration>]
             [--load-limit <percent|off>] [--agent-devices <count|auto>]
  {program} health                  Exit 0 if the hub on --listen answers, 1 if not
  {program} status [--json]         The Macs: connected or not, load, last seen, devices
  {program} admin init              Set up the first administrator on this machine
  {program} host add <name>         Add a Mac and print its token (shown once)
  {program} host list
  {program} host remove <name>      Remove a Mac; a connected one is disconnected
  {program} invite add <name>       Add an invite and print its join link (shown once)
  {program} invite list
  {program} invite remove <name>    Remove an invite; its members are signed out

Every command takes --state-dir <folder>. Changes apply to a running hub at once. status
asks the hub running with that folder, on this machine only; with none running, it says so and
prints what the folder knows.

Each setting can come from the environment instead; a flag wins over its variable:

  --state-dir       TETHER_HUB_STATE_DIR      default $XDG_STATE_HOME/tether-hub, else
                                              ~/.local/state/tether-hub
  --listen          TETHER_HUB_LISTEN         default 127.0.0.1:{DEFAULT_PORT}; a port alone
                                              means 127.0.0.1 and that port
  --public-origin   TETHER_HUB_PUBLIC_ORIGIN  the https:// address people open, required to
                                              listen anywhere but loopback
  --trusted-proxies TETHER_HUB_TRUSTED_PROXIES
                                              comma-separated proxy IPs trusted to set
                                              X-Forwarded-For and X-Forwarded-Host; default none
  --web-root        TETHER_HUB_WEB_ROOT       Tether's browser page; default web/ beside the
                                              bin/ folder {program} is in
  --session-grace   TETHER_HUB_SESSION_GRACE  how long a device stays held for a member who
                                              went away, such as 90s or 10m; default 5m, from
                                              10s to 24h, the same on every Mac of the fleet
  --load-limit      TETHER_HUB_LOAD_LIMIT     above this share of processor or memory use a
                                              Mac hands out no free device; default 80, from
                                              1 to 99, or off
  --agent-devices   TETHER_HUB_AGENT_DEVICES  how many devices agents may keep started on one
                                              Mac, an Android emulator counting as two; default
                                              auto, half the Mac's memory in GB (1 to 8)

To let other computers reach the hub, put a proxy that serves HTTPS in front of it and give the
address people open as the public origin. `make standalone-web` builds the browser page into
build/standalone/web; without it the hub lists the Macs but cannot open them.
"
    )
}

/// What to do: the words after the program's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    AdminInit,
    Serve,
    Health,
    /// `status`, as a table or (`json`) as JSON.
    Status {
        json: bool,
    },
    HostAdd(String),
    HostList,
    HostRemove(String),
    InviteAdd(String),
    InviteList,
    InviteRemove(String),
}

impl Command {
    /// Reads the words; a name may be several words, which are joined with spaces.
    pub fn parse(words: &[impl AsRef<str>]) -> Option<Self> {
        let words: Vec<&str> = words.iter().map(AsRef::as_ref).collect();
        let joined = |name: &[&str]| (!name.is_empty()).then(|| name.join(" "));
        Some(match words.as_slice() {
            ["admin", "init"] => Self::AdminInit,
            ["serve"] => Self::Serve,
            ["health"] => Self::Health,
            ["status"] => Self::Status { json: false },
            ["host", "add", name @ ..] => Self::HostAdd(joined(name)?),
            ["host", "list"] => Self::HostList,
            ["host", "remove", name @ ..] => Self::HostRemove(joined(name)?),
            ["invite", "add", name @ ..] => Self::InviteAdd(joined(name)?),
            ["invite", "list"] => Self::InviteList,
            ["invite", "remove", name @ ..] => Self::InviteRemove(joined(name)?),
            _ => return None,
        })
    }
}

/// The settings every command reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub state_dir: Option<PathBuf>,
    pub listen: Option<String>,
    pub public_origin: Option<String>,
    pub trusted_proxies: Option<String>,
    pub web_root: Option<PathBuf>,
    /// How long a device session waits for its holder, as given (`90s`, `5m`).
    pub session_grace: Option<String>,
    /// The load limit, as given (`80`, `off`).
    pub load_limit: Option<String>,
    /// The agents' cap per Mac, as given (`4`, `auto`).
    pub agent_devices: Option<String>,
}

impl Settings {
    /// Fills each setting no flag gave from its environment variable, and the state folder from
    /// its defaults. `variable` reads the environment; an empty value counts as none.
    pub fn with_environment(mut self, variable: impl Fn(&str) -> Option<String>) -> Self {
        let variable = |name: &str| variable(name).filter(|value| !value.is_empty());
        self.state_dir = self
            .state_dir
            .or_else(|| variable(STATE_DIR_VARIABLE).map(PathBuf::from))
            .or_else(|| {
                variable("XDG_STATE_HOME").map(|folder| Path::new(&folder).join("tether-hub"))
            })
            .or_else(|| {
                variable("HOME").map(|home| Path::new(&home).join(".local/state/tether-hub"))
            });
        self.listen = self.listen.or_else(|| variable(LISTEN_VARIABLE));
        self.public_origin = self
            .public_origin
            .or_else(|| variable(PUBLIC_ORIGIN_VARIABLE));
        self.trusted_proxies = self
            .trusted_proxies
            .or_else(|| variable(TRUSTED_PROXIES_VARIABLE));
        self.web_root = self
            .web_root
            .or_else(|| variable(WEB_ROOT_VARIABLE).map(PathBuf::from));
        self.session_grace = self
            .session_grace
            .or_else(|| variable(SESSION_GRACE_VARIABLE));
        self.load_limit = self.load_limit.or_else(|| variable(LOAD_LIMIT_VARIABLE));
        self.agent_devices = self
            .agent_devices
            .or_else(|| variable(AGENT_DEVICES_VARIABLE));
        self
    }

    /// The address to listen on.
    pub fn listen_address(&self) -> Result<SocketAddr, String> {
        listen_address(self.listen.as_deref())
    }

    /// The state folder, opened.
    pub fn open_state(&self) -> Result<StateDir, String> {
        let Some(folder) = &self.state_dir else {
            return Err(format!(
                "Give a folder for the hub's state with --state-dir or {STATE_DIR_VARIABLE}."
            ));
        };
        StateDir::open(folder).map_err(|error| {
            format!(
                "Could not open the state folder {}: {error}",
                folder.display()
            )
        })
    }

    /// The configuration `serve` starts a hub with. `executable` is the running program, beside
    /// whose `bin/` folder the browser page is looked for when no folder is given.
    pub fn hub_config(&self, executable: Option<&Path>) -> Result<HubConfig, String> {
        let Some(state_dir) = self.state_dir.clone() else {
            return Err(format!(
                "Give a folder for the hub's state with --state-dir or {STATE_DIR_VARIABLE}."
            ));
        };
        Ok(HubConfig {
            listen: self.listen_address()?,
            state_dir,
            public_origin: self.public_origin.clone(),
            trusted_proxies: self
                .trusted_proxies
                .iter()
                .flat_map(|list| list.split(','))
                .map(|entry| {
                    entry.trim().parse::<IpAddr>().map_err(|_| {
                        format!(
                            "Give --trusted-proxies or {TRUSTED_PROXIES_VARIABLE} as a comma-separated list of exact IP addresses, without ports or network prefixes."
                        )
                    })
                })
                .collect::<Result<_, _>>()?,
            web_root: self
                .web_root
                .clone()
                .or_else(|| default_web_root(executable)),
            session_grace: match &self.session_grace {
                Some(text) => tether_hub_link::sessions::parse_grace(text, "--session-grace")?,
                None => tether_hub_link::sessions::DEFAULT_GRACE,
            },
            load_limit: match &self.load_limit {
                Some(text) => tether_hub_link::admission::parse_load_limit(text, "--load-limit")?,
                None => Some(tether_hub_link::protocol::DEFAULT_LOAD_LIMIT_PERCENT),
            },
            agent_devices: match &self.agent_devices {
                Some(text) => {
                    tether_hub_link::admission::parse_agent_devices(text, "--agent-devices")?
                }
                None => None,
            },
        })
    }
}

/// Reads an address to listen on: an address with a port, a port alone (on 127.0.0.1), or
/// `localhost:<port>`. None is the default, 127.0.0.1 on [`DEFAULT_PORT`].
pub fn listen_address(text: Option<&str>) -> Result<SocketAddr, String> {
    let Some(text) = text else {
        return Ok(SocketAddr::from((Ipv4Addr::LOCALHOST, DEFAULT_PORT)));
    };
    let text = text.trim();
    if let Ok(address) = text.parse() {
        return Ok(address);
    }
    if let Ok(port) = text.parse::<u16>() {
        return Ok(SocketAddr::from((Ipv4Addr::LOCALHOST, port)));
    }
    if let Some(port) = text
        .strip_prefix("localhost:")
        .and_then(|port| port.parse().ok())
    {
        return Ok(SocketAddr::from((Ipv4Addr::LOCALHOST, port)));
    }
    Err(format!(
        "“{text}” is not an address to listen on, such as 127.0.0.1:{DEFAULT_PORT} or 0.0.0.0:{DEFAULT_PORT}."
    ))
}

/// Where a program on this machine reaches a hub that listens on `listen`: the address itself,
/// or loopback when it listens on every address.
pub fn local_address(listen: SocketAddr) -> SocketAddr {
    let ip = match listen.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, listen.port())
}

/// Where the fleet is opened, for the links the commands print: what the running hub last
/// recorded, else the default local address.
pub fn opened_origin(state: &StateDir) -> String {
    state
        .load()
        .ok()
        .and_then(|fleet| fleet.public_origin)
        .unwrap_or_else(|| format!("http://localhost:{DEFAULT_PORT}"))
}

/// Starts a hub with these settings.
pub async fn start(settings: &Settings, executable: Option<&Path>) -> Result<Hub, String> {
    let config = settings.hub_config(executable)?;
    let email = std::env::var_os("TETHER_HUB_ADMIN_EMAIL");
    let password = std::env::var_os("TETHER_HUB_ADMIN_PASSWORD");
    if email.is_some() || password.is_some() {
        let state = settings.open_state()?;
        if !state
            .load()
            .map_err(|error| error.to_string())?
            .has_accounts()
        {
            let (Some(email), Some(password)) = (
                email.as_deref().and_then(|value| value.to_str()),
                password.as_deref().and_then(|value| value.to_str()),
            ) else {
                return Err(
                    "Set both TETHER_HUB_ADMIN_EMAIL and TETHER_HUB_ADMIN_PASSWORD, or neither."
                        .into(),
                );
            };
            crate::accounts::initialize(&state, "Administrator", email, password)
                .map_err(|error| error.to_string())?;
        }
    }
    Hub::start(config).await.map_err(|error| error.to_string())
}

fn initialize_admin(state: &StateDir) -> Result<(), String> {
    use rustix::termios::{LocalModes, OptionalActions, tcgetattr, tcsetattr};
    let input = io::stdin();
    if !input.is_terminal() || !io::stderr().is_terminal() {
        return Err("Run admin init in an interactive terminal on the hub machine.".into());
    }
    if state
        .load()
        .map_err(|error| error.to_string())?
        .has_accounts()
    {
        return Err(crate::accounts::Error::Initialized.to_string());
    }
    eprintln!("Creating an administrator disables existing join links and signs out their users.");
    eprint!("Administrator email: ");
    let mut email = String::new();
    input
        .read_line(&mut email)
        .map_err(|error| error.to_string())?;
    let settings = tcgetattr(&input).map_err(|error| error.to_string())?;
    let mut hidden = settings.clone();
    hidden.local_modes.remove(LocalModes::ECHO);
    let mut password = String::new();
    tcsetattr(&input, OptionalActions::Flush, &hidden).map_err(|error| error.to_string())?;
    eprint!("Password (at least 8 characters): ");
    let read = input.read_line(&mut password);
    tcsetattr(&input, OptionalActions::Flush, &settings).map_err(|error| error.to_string())?;
    eprintln!();
    read.map_err(|error| error.to_string())?;
    crate::accounts::initialize(
        state,
        "Administrator",
        &email,
        password.trim_end_matches(['\r', '\n']),
    )
    .map(|_| ())
    .map_err(|error| error.to_string())
}

/// Control-C and SIGTERM, taken from their default action (ending the process) as soon as this
/// is made, so that a program can stop in order whenever one arrives.
pub struct StopSignals {
    interrupt: tokio::signal::unix::Signal,
    terminate: tokio::signal::unix::Signal,
}

impl StopSignals {
    pub fn new() -> io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }

    /// Waits for either.
    pub async fn recv(&mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => {}
            _ = self.terminate.recv() => {}
        }
    }
}

/// Runs a command as `program`, writing what it prints to `out`. `serve` runs until Control-C
/// or SIGTERM.
pub async fn run(
    command: &Command,
    settings: &Settings,
    program: &str,
    out: &mut impl Write,
) -> Result<(), String> {
    match command {
        Command::AdminInit => {
            initialize_admin(&settings.open_state()?)?;
            writeln!(out, "Administrator created. Sign in on the fleet page.")
                .map_err(|error| error.to_string())
        }
        Command::Serve => {
            let mut stop = StopSignals::new().map_err(|error| error.to_string())?;
            let hub = start(settings, std::env::current_exe().ok().as_deref()).await?;
            stop.recv().await;
            log("stopping");
            hub.shutdown().await;
            Ok(())
        }
        Command::Health => health(settings).await,
        Command::Status { json } => {
            let Some(folder) = &settings.state_dir else {
                return Err(format!(
                    "Give the hub's state folder with --state-dir or {STATE_DIR_VARIABLE}."
                ));
            };
            if !folder.is_dir() {
                return Err(format!(
                    "There is no hub state in {}: no hub has run with that folder.",
                    folder.display()
                ));
            }
            let state = settings.open_state()?;
            crate::status::run(&state, *json, out).await
        }
        command => {
            let state = settings.open_state()?;
            admin_command(command, &state, program, out).map_err(|error| error.to_string())
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error(transparent)]
    Admin(#[from] AdminError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

fn admin_command(
    command: &Command,
    state: &StateDir,
    program: &str,
    out: &mut impl Write,
) -> Result<(), Failure> {
    match command {
        Command::AdminInit | Command::Serve | Command::Health | Command::Status { .. } => {
            unreachable!("run handles serve, health and status")
        }
        Command::HostAdd(name) => {
            let (record, token) = admin::add_host(state, name)?;
            let origin = opened_origin(state);
            writeln!(out, "Added the Mac “{}” as {}.", record.name, record.id)?;
            writeln!(out)?;
            writeln!(out, "Its token, shown only this once:")?;
            writeln!(out)?;
            writeln!(out, "  {token}")?;
            writeln!(out)?;
            writeln!(
                out,
                "Keep it in a file only you can read on that Mac (chmod 600), then join:"
            )?;
            writeln!(out)?;
            writeln!(out, "  tether serve --hub {origin} --hub-token-file <file>")?;
            writeln!(out)?;
            writeln!(out, "{}", grants("that Mac"))?;
        }
        Command::HostList => {
            let fleet = admin::fleet(state)?;
            if fleet.hosts.is_empty() {
                writeln!(out, "No Macs. Add one with: {program} host add <name>")?;
            }
            for host in fleet.hosts {
                writeln!(out, "{}\t{}", host.id, host.name)?;
            }
        }
        Command::HostRemove(name) => {
            let record = admin::remove_host(state, name)?;
            writeln!(
                out,
                "Removed the Mac “{}”. Its token no longer works.",
                record.name
            )?;
        }
        Command::InviteAdd(name) => {
            let (record, secret) = admin::add_invite(state, name)?;
            let origin = opened_origin(state);
            writeln!(out, "Added the invite “{}” as {}.", record.name, record.id)?;
            writeln!(out)?;
            writeln!(
                out,
                "Its join link, shown only this once. Anyone who opens it joins the fleet:"
            )?;
            writeln!(out)?;
            writeln!(out, "  {origin}/join#{secret}")?;
        }
        Command::InviteList => {
            let fleet = admin::fleet(state)?;
            if fleet.invites.is_empty() {
                writeln!(out, "No invites. Add one with: {program} invite add <name>")?;
            }
            for invite in fleet.invites {
                writeln!(out, "{}\t{}", invite.id, invite.name)?;
            }
        }
        Command::InviteRemove(name) => {
            let record = admin::remove_invite(state, name)?;
            writeln!(
                out,
                "Removed the invite “{}”. Everyone who joined with it is signed out.",
                record.name
            )?;
        }
    }
    Ok(())
}

/// What adding a Mac to the fleet allows, in one sentence, for `mac` ("that Mac", "this Mac").
pub fn grants(mac: &str) -> String {
    format!(
        "Every member of the fleet can then pair a browser with {mac} without anyone at the Mac approving."
    )
}

/// Asks the hub on the settings' listen address whether it is up: what a container's health
/// check runs, with no shell or HTTP client in the image.
pub async fn health(settings: &Settings) -> Result<(), String> {
    let address = local_address(settings.listen_address()?);
    let check = async {
        let mut stream = tokio::net::TcpStream::connect(address).await?;
        stream
            .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await?;
        let mut answer = Vec::new();
        stream.take(1024).read_to_end(&mut answer).await?;
        Ok::<_, io::Error>(answer)
    };
    let answer = match tokio::time::timeout(HEALTH_TIMEOUT, check).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(error)) => return Err(format!("No hub answers on {address}: {error}")),
        Err(_) => {
            return Err(format!(
                "The hub on {address} did not answer within {} seconds.",
                HEALTH_TIMEOUT.as_secs()
            ));
        }
    };
    let status = answer
        .split(|byte| *byte == b'\r')
        .next()
        .unwrap_or_default();
    if status.starts_with(b"HTTP/1.1 200 ") {
        Ok(())
    } else {
        Err(format!(
            "The hub on {address} answered “{}”.",
            String::from_utf8_lossy(status)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_words() {
        assert_eq!(Command::parse(&["serve"]), Some(Command::Serve));
        assert_eq!(Command::parse(&["health"]), Some(Command::Health));
        assert_eq!(
            Command::parse(&["status"]),
            Some(Command::Status { json: false })
        );
        assert_eq!(
            Command::parse(&["host", "add", "Build", "Mac"]),
            Some(Command::HostAdd("Build Mac".into()))
        );
        assert_eq!(
            Command::parse(&["invite", "remove", "team"]),
            Some(Command::InviteRemove("team".into()))
        );
        assert_eq!(Command::parse(&["host", "add"]), None);
        assert_eq!(Command::parse(&["serve", "now"]), None);
        assert_eq!(Command::parse(&[] as &[&str]), None);
    }

    #[test]
    fn takes_each_setting_from_its_variable_unless_a_flag_gave_it() {
        let environment = |name: &str| {
            match name {
                "TETHER_HUB_STATE_DIR" => Some("/var/lib/tether-hub"),
                "TETHER_HUB_LISTEN" => Some("0.0.0.0:48640"),
                "TETHER_HUB_PUBLIC_ORIGIN" => Some("https://fleet.example.com"),
                "TETHER_HUB_TRUSTED_PROXIES" => Some("192.0.2.1"),
                "TETHER_HUB_WEB_ROOT" => Some("/opt/tether-hub/web"),
                "TETHER_HUB_SESSION_GRACE" => Some("10m"),
                "TETHER_HUB_LOAD_LIMIT" => Some("off"),
                "TETHER_HUB_AGENT_DEVICES" => Some("3"),
                "HOME" => Some("/Users/someone"),
                _ => None,
            }
            .map(str::to_owned)
        };
        let settings = Settings::default().with_environment(environment);
        assert_eq!(
            settings,
            Settings {
                state_dir: Some("/var/lib/tether-hub".into()),
                listen: Some("0.0.0.0:48640".into()),
                public_origin: Some("https://fleet.example.com".into()),
                trusted_proxies: Some("192.0.2.1".into()),
                web_root: Some("/opt/tether-hub/web".into()),
                session_grace: Some("10m".into()),
                load_limit: Some("off".into()),
                agent_devices: Some("3".into()),
            }
        );
        let flags = Settings {
            state_dir: Some("/Users/someone/hub".into()),
            listen: Some("48641".into()),
            public_origin: Some("https://other.example.com".into()),
            trusted_proxies: Some("127.0.0.1, 2001:db8::1".into()),
            web_root: Some("/Users/someone/web".into()),
            session_grace: Some("90s".into()),
            load_limit: Some("60%".into()),
            agent_devices: Some("auto".into()),
        };
        assert_eq!(flags.clone().with_environment(environment), flags);
        let config = flags.hub_config(None).unwrap();
        assert_eq!(config.trusted_proxies.len(), 2);
        assert!(
            config
                .trusted_proxies
                .contains(&"127.0.0.1".parse().unwrap())
        );
        assert!(
            config
                .trusted_proxies
                .contains(&"2001:db8::1".parse().unwrap())
        );
        assert_eq!(config.session_grace, Duration::from_secs(90));
        assert_eq!(config.load_limit, Some(60));
        assert_eq!(config.agent_devices, None);
        let unset = Settings {
            state_dir: Some("/Users/someone/hub".into()),
            ..Settings::default()
        }
        .hub_config(None)
        .unwrap();
        assert_eq!(unset.load_limit, Some(80));
        assert_eq!(unset.agent_devices, None);
        assert!(unset.trusted_proxies.is_empty());
        for invalid in [
            "*",
            "localhost",
            "127.0.0.1:48640",
            "192.0.2.0/24",
            "[::1]",
            "127.0.0.1,",
            "127.0.0.1,invalid",
        ] {
            let wrong = Settings {
                trusted_proxies: Some(invalid.to_owned()),
                ..flags.clone()
            };
            assert!(
                wrong
                    .hub_config(None)
                    .unwrap_err()
                    .contains("--trusted-proxies")
            );
        }
        for (wrong, option) in [
            (
                Settings {
                    load_limit: Some("100".into()),
                    ..flags.clone()
                },
                "--load-limit",
            ),
            (
                Settings {
                    agent_devices: Some("0".into()),
                    ..flags.clone()
                },
                "--agent-devices",
            ),
        ] {
            assert!(wrong.hub_config(None).unwrap_err().contains(option));
        }
        let wrong = Settings {
            session_grace: Some("2s".into()),
            ..flags
        };
        assert!(
            wrong
                .hub_config(None)
                .unwrap_err()
                .contains("--session-grace")
        );
    }

    #[test]
    fn falls_back_to_the_state_folders_of_the_platform() {
        let xdg = |name: &str| match name {
            "XDG_STATE_HOME" => Some("/Users/someone/.state".to_owned()),
            "HOME" => Some("/Users/someone".to_owned()),
            "TETHER_HUB_STATE_DIR" => Some(String::new()),
            _ => None,
        };
        assert_eq!(
            Settings::default().with_environment(xdg).state_dir,
            Some(PathBuf::from("/Users/someone/.state/tether-hub"))
        );
        let home = |name: &str| (name == "HOME").then(|| "/Users/someone".to_owned());
        assert_eq!(
            Settings::default().with_environment(home).state_dir,
            Some(PathBuf::from("/Users/someone/.local/state/tether-hub"))
        );
        assert_eq!(
            Settings::default().with_environment(|_| None).state_dir,
            None
        );
    }

    #[test]
    fn reads_listen_addresses() {
        assert_eq!(
            listen_address(None).unwrap(),
            "127.0.0.1:48640".parse().unwrap()
        );
        assert_eq!(
            listen_address(Some("48641")).unwrap(),
            "127.0.0.1:48641".parse().unwrap()
        );
        assert_eq!(
            listen_address(Some("localhost:48642")).unwrap(),
            "127.0.0.1:48642".parse().unwrap()
        );
        assert_eq!(
            listen_address(Some("[::]:48640")).unwrap(),
            "[::]:48640".parse().unwrap()
        );
        assert!(listen_address(Some("fleet.example.com:443")).is_err());
    }

    #[test]
    fn reaches_a_hub_on_every_address_over_loopback() {
        assert_eq!(
            local_address("0.0.0.0:48640".parse().unwrap()),
            "127.0.0.1:48640".parse().unwrap()
        );
        assert_eq!(
            local_address("[::]:48640".parse().unwrap()),
            "[::1]:48640".parse().unwrap()
        );
        assert_eq!(
            local_address("192.0.2.4:48640".parse().unwrap()),
            "192.0.2.4:48640".parse().unwrap()
        );
    }
}
