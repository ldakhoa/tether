//! The hub's commands, shared by the `tether-hub` binary and by `tether hub`: the same words, the
//! same settings and the same environment variables, so one description serves both.
//!
//! Each setting has one flag and one environment variable, and a flag wins over its variable.
//! `settings.json` in the state folder can hold most of them (see [`crate::settings`], which
//! describes every setting once), and an option and a variable win over it:
//!
//! | Setting       | Flag              | Variable                   | Default                         |
//! |---------------|-------------------|----------------------------|---------------------------------|
//! | state folder  | `--state-dir`     | `TETHER_HUB_STATE_DIR`     | `$XDG_STATE_HOME/tether-hub`, else `~/.local/state/tether-hub` |
//! | listen        | `--listen`        | `TETHER_HUB_LISTEN`        | `127.0.0.1:48640`               |
//! | HTTPS bind    | `--https`         | `TETHER_HUB_HTTPS`         | off                            |
//! | public origin | `--public-origin` | `TETHER_HUB_PUBLIC_ORIGIN` | none: loopback names only       |
//! | page folder   | `--web-root`      | `TETHER_HUB_WEB_ROOT`      | `web/` beside the `bin/` folder |
//! | session grace | `--session-grace` | `TETHER_HUB_SESSION_GRACE` | `5m`                            |
//! | load limit    | `--load-limit`    | `TETHER_HUB_LOAD_LIMIT`    | `80` (percent), `off` for none  |
//! | agents' cap   | `--agent-devices` | `TETHER_HUB_AGENT_DEVICES` | `auto`: each Mac from its memory |
//! | SSH tunnel    | `--tunnel`        | `TETHER_HUB_TUNNEL`        | off                             |
//! | event history | `--event-days`    | `TETHER_HUB_EVENT_DAYS`    | `30` (days, 1 to 365)           |
//! | usage history | `--usage-days`    | `TETHER_HUB_USAGE_DAYS`    | `90` (days, 1 to 400)           |
//! | log level     | `--log-level`     | `TETHER_HUB_LOG_LEVEL`     | `info` (or `error`, `warn`, `debug`) |

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tether_hub_link::administration;
pub use tether_hub_link::health::{listen_address, local_address};
pub use tether_hub_link::settings::Config;
use tether_hub_link::settings::Configured;

pub use crate::access::{OPTIONS as ACCESS_OPTIONS, Operation as AccessOperation};
use crate::accounts::open_owner;
use crate::admin::{self, AdminError};
use crate::administration::joining;
pub use crate::components::{ComponentCommand, OPTIONS as COMPONENT_OPTIONS};
pub use crate::init::{Init, OPTIONS as INIT_OPTIONS};
pub use crate::journal::Options as LogOptions;
use crate::settings::{self, Applied, Limits, Source, TABLE};
pub use crate::sign_in_proxy::Operation as SignInProxyOperation;
use crate::store::StateDir;
pub use crate::updates::{OPTIONS as UPDATE_OPTIONS, UpdateCommand};
use crate::{DEFAULT_PORT, Hub, HubConfig, default_web_root};

/// The environment variable of the state folder.
pub const STATE_DIR_VARIABLE: &str = "TETHER_HUB_STATE_DIR";

/// How long `health` waits for the hub's answer.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(5);

/// The usage text, for `program` (`tether-hub` or `tether hub`).
pub fn usage(program: &str) -> String {
    format!(
        "\
{program}: one address for a team, many Macs behind it.

Usage:
  {program} serve [--listen <address>] [--public-origin https://fleet.example.com] [--https <ip>]
             [--trusted-proxies <ips>] [--web-root <folder>] [--session-grace <duration>]
             [--load-limit <percent|off>] [--agent-devices <count|auto>]
             [--tunnel <settings.json>] [--<setting> <value>]
  {program} health                  Exit 0 if the hub on --listen answers, 1 if not
  {program} status [--json]         The Macs: connected or not, load, last seen, devices,
                                    and the bookings held and waiting
  {program} logs [--lines <n>] [--follow] [--since <unix-seconds|2h> | --after <cursor>]
             [--event <name>] [--host <mac>] [--json | --csv]
                                    Operational events, kept across restarts (alias: events)
  {program} usage [--since <7d|24h>] [--by mac|member|token|model|pool|platform|outcome] [--json | --csv]
                                    Bookings, device time, refusals and waits
  {program} holds [--json]          Who holds a device or waits for one
  {program} release <hold>… | --token <id> | --run <run> | --host <mac> | --all
             [--reason <text>] [--yes] [--json]
                                    End holds, and wait until the Macs have cleaned up; more
                                    than one needs --yes
  {program} settings [--json]       Every setting of the running hub, and its source
  {program} token list [--json]     Every token: whose it is, when it was used last, its end
  {program} token revoke <id>… | --unused-for <90d> | --person <id> [--yes] [--json]
                                    Put -- before an id that begins with a dash
  {program} token create --admin --name <name> --days <1 to 90> [--person <id>] [--json]
                                    A token for tether-fleet admin on another computer, shown
                                    once; needs the setting admin-tokens
  {program} token create --kind view|build|device --name <name> --for <id or address>
                    [--days <1 to 365>] [--pool <name>] [--json]
                                    A token of that person, as Settings on the fleet page
                                    makes it, shown once
  {program} account email <address now> <new address> [--json]
                                    Give a person another address; their browsers sign in again
  {program} device list [--json]    The devices, with their Macs' tags and the hub's own
  {program} device tag <device> [--set <tag,tag> | --clear] [--json]
                                    The tags of one device, by its session ID or
                                    <mac>/<device>: read them, or give it the hub's own
  {program} config list [--json]    Every setting, its value and where the value comes from
  {program} config get <key>        The value a setting has now
  {program} config set <key> <value>
  {program} config unset <key>      Go back to the default (or the variable)
  {program} config check            Check the settings file and the environment
  {program} config path             Where the settings file is
  {program} admission test --request <file.json>
                                    Run the admission-command once with this request and print
                                    its decision, without booking anything
  {program} access import|replace <chain.pem> <key.pem> [<ca.pem>] --public-origin <https-url>
  {program} access status|rollback|resume [--json]
  {program} launch-defaults check|list
                                    Whether launch-defaults.json is valid, or what a launch of
                                    each app gets from it, without the values
  {program} alerts list|check       The alert destinations in alerts.json, or whether it is valid
  {program} alerts test <name>      Send a test alert to one destination now
  {program} access dns-check|issue|renew <settings.json> --public-origin <https-url>
  {program} access issue --staging <settings.json>   Try the whole request with a test authority
  {program} access publish-address <settings.json> [--address <ip>] [--dry-run] [--yes]
             [--allow-shared-range] [--public] [--remove]
                                    Point the public origin's name at the --https address in DNS
  {program} access tunnel-check <settings.json> --public-origin <https-url>
  {program} sign-in-proxy check|list
  {program} sign-in-proxy test < token.txt
  {program} sign-in-proxy link <email> <subject> | unlink <email>
                                    People signing in through a company sign-in proxy
                                    (sign-in-proxy.json in the state folder)
  {program} init [--admin-email <email>] [--admin-password-file <file>] [--public-origin <url>]
             [--listen <address> | --https <ip>] [--join] [--service] [--yes] [--force]
                                    Set up a hub: its settings, the first administrator and,
                                    when asked, its service. Asks for what no option gives
  {program} admin init              Set up the first administrator on this machine
  {program} component list [--platform ios|android] [--host <mac>…] [--json]
  {program} component install ios <version> | android <level> [--tag <tag>]
             --host <mac>… | --all-hosts [--timeout <20m>] [--json]
  {program} component remove ios <version> | android <level> [--tag <tag>]
             --host <mac>… | --all-hosts --yes | --dry-run [--json]
                                    iOS runtimes and Android images on the Macs of a running
                                    hub; each Mac's own settings decide too
  {program} host add <name>         Add a Mac and print the command that joins it (shown once)
  {program} host list
  {program} host drain-agents <name>   Pause new agent and inspection grants
  {program} host resume-agents <name>  Allow new agent and inspection grants
  {program} host update <name>… | --all [--version <x.y.z>] [--now] [--detach] [--json]
                                    Update one machine at a time, up to the hub's version.
                                    Allow it with tether serve --hub-updates on a Mac, or
                                    hub_updates in the workers file (including Linux and WSL 2).
                                    Name any worker to update its whole machine.
  {program} host remove <name>      Remove a Mac; a connected one is disconnected
  {program} invite add <name>       Add an invite and print its join link (shown once)
  {program} invite list
  {program} invite remove <name>    Remove an invite; its members are signed out

Every command takes --state-dir <folder>. Changes apply to a running hub at once. status
asks the hub running with that folder, on this machine only; with none running, it says so and
prints what the folder knows.
logs reads the event history in the state folder, with or without a running hub. It shows the
last 100 events by default, up to 512. Use --after with the cursor from --json to read the next
page in order.

Each setting is an option of serve, and can come from its environment variable or from
settings.json in the state folder instead. An option wins over its variable, and a variable
over the file. config list shows each one with where its value comes from.

{settings}
Set the public origin to the address people open. Use a reverse proxy for HTTPS, or run access
import and add --https <ip> with --listen on loopback. `make standalone-web` builds the page into
build/standalone/web; without it the hub lists the Macs but cannot open them.
",
        settings = settings_help()
    )
}

/// The settings as the usage text lists them, from the table.
fn settings_help() -> String {
    let mut text = String::new();
    for setting in TABLE {
        let option = format!("--{}", setting.key);
        let variable = setting.variable.unwrap_or("");
        let help = format!(
            "{} Default: {}.{}",
            setting.help,
            setting.default,
            match setting.apply {
                settings::Apply::Live if setting.file => " Applies at once.",
                _ => "",
            }
        );
        let lines = wrap(&help, 53);
        for (index, line) in lines.iter().enumerate() {
            if index == 0 {
                text.push_str(&format!("  {option:<22}{variable:<31}{line}\n"));
            } else {
                text.push_str(&format!("{:53}{line}\n", ""));
            }
        }
    }
    text
}

/// `text` in lines of at most `100 - indent` characters.
fn wrap(text: &str, indent: usize) -> Vec<String> {
    let width = 100usize.saturating_sub(indent);
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.len() + 1 + word.len() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// What to do: the words after the program's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// `init`: the first setup of a hub (see [`crate::init`]).
    Init(Init),
    AdminInit,
    Serve,
    Health,
    /// `status`, as a table or (`json`) as JSON.
    Status {
        json: bool,
    },
    Logs {
        json: bool,
        options: LogOptions,
    },
    Config(Config),
    /// `usage`: bookings, device time, refusals and waits since `since` seconds ago.
    Usage {
        json: bool,
        csv: bool,
        since: i64,
        by: crate::operations::usage::GroupBy,
    },
    Access {
        operation: AccessOperation,
        json: bool,
    },
    SignInProxy(SignInProxyOperation),
    /// `component list|install|remove`: iOS runtimes and Android images on the Macs.
    Component {
        operation: ComponentCommand,
        json: bool,
    },
    /// `admission test --request <file>`: one run of the admission program, without a booking.
    AdmissionTest(PathBuf),
    /// `alerts list|check|test <name>`: the destinations in `alerts.json`.
    Alerts(AlertsOperation),
    /// `launch-defaults check|list`: the hub's `launch-defaults.json`.
    LaunchDefaults(LaunchDefaultsOperation),
    HostAdd(String),
    HostList,
    HostDrain {
        name: String,
        drain: bool,
    },
    HostRemove(String),
    /// `host update`: Tether itself on the machines of the running hub.
    HostUpdate {
        operation: UpdateCommand,
        json: bool,
    },
    InviteAdd(String),
    InviteList,
    InviteRemove(String),
    /// `holds`, `release`, `settings`, `token` and `device`: what an administrator does without the page.
    Administration {
        command: administration::Command,
        json: bool,
    },
}

/// What `launch-defaults` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchDefaultsOperation {
    Check,
    List,
}

/// What `alerts` does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AlertsOperation {
    List,
    Check,
    Test(String),
}

impl Command {
    /// Reads the words; a name may be several words, which are joined with spaces.
    pub fn parse(words: &[impl AsRef<str>]) -> Option<Self> {
        let words: Vec<&str> = words.iter().map(AsRef::as_ref).collect();
        let joined = |name: &[&str]| (!name.is_empty()).then(|| name.join(" "));
        Some(match words.as_slice() {
            ["init", options @ ..] => Self::Init(Init::parse(options).ok()?),
            ["admin", "init"] => Self::AdminInit,
            ["serve"] => Self::Serve,
            ["health"] => Self::Health,
            ["status"] => Self::Status { json: false },
            ["access", operation @ ..] => Self::Access {
                operation: AccessOperation::parse(operation)?,
                json: false,
            },
            ["component", operation @ ..] => Self::Component {
                operation: ComponentCommand::parse(operation).ok()?,
                json: false,
            },
            [word, ..] if administration::begins(word, administration::Side::Near) => {
                Self::Administration {
                    command: crate::administration::command::parse(&words).ok()?,
                    json: false,
                }
            }
            ["sign-in-proxy", operation @ ..] => {
                Self::SignInProxy(SignInProxyOperation::parse(operation)?)
            }
            ["admission", "test", "--request", file] => Self::AdmissionTest(PathBuf::from(file)),
            ["logs" | "events"] => Self::Logs {
                json: false,
                options: LogOptions::default(),
            },
            ["config", words @ ..] => Self::Config(Config::parse(words)?),
            ["usage"] => Self::Usage {
                json: false,
                csv: false,
                since: crate::operations::usage::DEFAULT_SINCE,
                by: Default::default(),
            },
            ["launch-defaults", "check"] => Self::LaunchDefaults(LaunchDefaultsOperation::Check),
            ["launch-defaults", "list"] => Self::LaunchDefaults(LaunchDefaultsOperation::List),
            ["alerts", "list"] => Self::Alerts(AlertsOperation::List),
            ["alerts", "check"] => Self::Alerts(AlertsOperation::Check),
            ["alerts", "test", name] => Self::Alerts(AlertsOperation::Test((*name).to_owned())),
            ["host", "add", name @ ..] => Self::HostAdd(joined(name)?),
            ["host", "list"] => Self::HostList,
            [
                "host",
                action @ ("drain-agents" | "resume-agents"),
                name @ ..,
            ] => Self::HostDrain {
                name: joined(name)?,
                drain: *action == "drain-agents",
            },
            ["host", "update", operation @ ..] => Self::HostUpdate {
                operation: UpdateCommand::parse(operation).ok()?,
                json: false,
            },
            ["host", "remove", name @ ..] => Self::HostRemove(joined(name)?),
            ["invite", "add", name @ ..] => Self::InviteAdd(joined(name)?),
            ["invite", "list"] => Self::InviteList,
            ["invite", "remove", name @ ..] => Self::InviteRemove(joined(name)?),
            _ => return None,
        })
    }

    /// Both command-line entry points use the same limits and cursor grammar.
    pub fn with_log_options(
        mut self,
        lines: Option<&str>,
        since: Option<&str>,
        after: Option<&str>,
        follow: bool,
    ) -> Result<Self, String> {
        if let Self::Logs { options, .. } = &mut self {
            *options = LogOptions::parse(lines, since, after, follow)?;
        } else if let Self::Usage { since: window, .. } = &mut self {
            if lines.is_some() || after.is_some() || follow {
                return Err("--lines, --after and --follow require logs or events.".into());
            }
            if let Some(text) = since {
                *window = crate::operations::usage::parse_since(text)?;
            }
        } else if lines.is_some() || since.is_some() || after.is_some() || follow {
            return Err("--lines, --since, --after and --follow require logs or events.".into());
        }
        Ok(self)
    }
}

impl Command {
    /// The options of the operational history: `--event`, `--host` and `--csv` for logs,
    /// `--csv` and `--by` for usage.
    pub fn with_operations_options(
        mut self,
        event: Option<&str>,
        host: Option<&str>,
        csv: bool,
        by: Option<&str>,
    ) -> Result<Self, String> {
        match &mut self {
            Self::Logs { options, .. } => {
                if by.is_some() {
                    return Err("--by goes with usage.".into());
                }
                *options = options.clone().filters(event, host, csv)?;
            }
            Self::Usage {
                csv: wants_csv,
                by: group,
                ..
            } => {
                if event.is_some() || host.is_some() {
                    return Err("--event and --host go with logs or events.".into());
                }
                *wants_csv = csv;
                if let Some(by) = by {
                    *group = crate::operations::usage::GroupBy::parse(by)?;
                }
            }
            _ if event.is_some() || host.is_some() || csv || by.is_some() => {
                return Err(
                    "--event and --host go with logs, --by with usage, --csv with either.".into(),
                );
            }
            _ => {}
        }
        Ok(self)
    }
}

/// The settings every command reads: what the options and the environment gave, and, once
/// [`Settings::with_file`] has run, what `settings.json` holds. [`TABLE`] says which settings
/// there are; a new one needs no field here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub state_dir: Option<PathBuf>,
    /// What an option or a variable gave, by key.
    values: BTreeMap<&'static str, (String, Source)>,
    /// What the settings file holds, once read.
    file: Option<BTreeMap<String, String>>,
    /// What the file looked like just before it was read.
    seen: Option<settings::Fingerprint>,
    /// Where the state folder came from: an option, a variable, or neither.
    state_source: Option<Source>,
}

impl Settings {
    /// Settings that only name the state folder, for the commands that need nothing else.
    pub fn for_folder(folder: impl Into<PathBuf>) -> Self {
        Self {
            state_dir: Some(folder.into()),
            ..Self::default()
        }
    }

    /// These settings with `key` given as an option, as `--key value` would.
    ///
    /// # Panics
    /// When there is no such setting.
    pub fn with_option(mut self, key: &str, value: impl Into<String>) -> Self {
        assert!(
            self.set_option(key, value.into()),
            "there is no setting {key}"
        );
        self
    }

    /// Records an option. False when there is no such setting.
    pub fn set_option(&mut self, key: &str, value: String) -> bool {
        let Some(setting) = settings::find(key) else {
            return false;
        };
        if key == "state-dir" {
            self.state_dir = Some(PathBuf::from(value));
            self.state_source = Some(Source::Option);
        } else {
            self.values.insert(setting.key, (value, Source::Option));
        }
        true
    }

    /// The value `key` has: its option, its variable or the file's, in that order. None when
    /// only its default applies.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.effective(key).map(|(value, _)| value)
    }

    fn effective(&self, key: &str) -> Option<(&str, Source)> {
        if key == "state-dir" {
            // The folder in use, and where it came from; the file cannot name it.
            return self
                .state_dir
                .as_deref()
                .and_then(Path::to_str)
                .map(|folder| (folder, self.state_source.unwrap_or(Source::Default)));
        }
        if let Some((value, source)) = self.values.get(key) {
            return Some((value, *source));
        }
        self.file
            .as_ref()?
            .get(key)
            .map(|value| (value.as_str(), Source::File))
    }

    /// What an option or a variable gave, except the state folder.
    pub(crate) fn given(&self) -> impl Iterator<Item = (&'static str, &str, Source)> {
        self.values
            .iter()
            .map(|(key, (value, source))| (*key, value.as_str(), *source))
    }

    /// The state folder, when an option or a variable named it: a command that is printed or
    /// installed has to name it too.
    pub(crate) fn named_folder(&self) -> Option<&Path> {
        self.state_source.and(self.state_dir.as_deref())
    }

    /// These settings with `values` as what the file holds, whatever the folder has.
    pub(crate) fn with_file_values(mut self, values: BTreeMap<String, String>) -> Self {
        self.file = Some(values);
        self
    }

    /// Fills each setting no option gave from its environment variable, and the state folder from
    /// its defaults. `variable` reads the environment; an empty value counts as none.
    pub fn with_environment(mut self, variable: impl Fn(&str) -> Option<String>) -> Self {
        let variable = |name: &str| variable(name).filter(|value| !value.is_empty());
        if self.state_dir.is_none() && variable(STATE_DIR_VARIABLE).is_some() {
            self.state_source = Some(Source::Variable);
        }
        self.state_dir = self
            .state_dir
            .or_else(|| variable(STATE_DIR_VARIABLE).map(PathBuf::from))
            .or_else(|| {
                variable("XDG_STATE_HOME").map(|folder| Path::new(&folder).join("tether-hub"))
            })
            .or_else(|| {
                variable("HOME").map(|home| Path::new(&home).join(".local/state/tether-hub"))
            });
        for setting in TABLE {
            if setting.key == "state-dir" || self.values.contains_key(setting.key) {
                continue;
            }
            if let Some(value) = setting.variable.and_then(variable) {
                self.values.insert(setting.key, (value, Source::Variable));
            }
        }
        self
    }

    /// Reads `settings.json` from the state folder, for the settings no option or variable gave.
    /// A file that cannot be trusted is an error that names it. Does nothing the second time.
    pub fn with_file(mut self) -> Result<Self, String> {
        if self.file.is_none() {
            // Look before reading, so a change made in between is seen as one later.
            self.seen = self.state_dir.as_deref().map(settings::fingerprint);
            self.file = Some(match &self.state_dir {
                Some(folder) => settings::read(folder)?,
                None => BTreeMap::new(),
            });
        }
        Ok(self)
    }

    /// Like [`Self::with_file`], for a command that needs only `keys`: the file must still be
    /// one that can be trusted, but a wrong value of another setting is left to `serve` and
    /// `config check`.
    pub fn with_file_keys(mut self, keys: &[&str]) -> Result<Self, String> {
        if self.file.is_none() {
            self.file = Some(match &self.state_dir {
                Some(folder) => settings::read_keys(folder, keys)?,
                None => BTreeMap::new(),
            });
        }
        Ok(self)
    }

    /// These settings for `health`, which needs only the listen address: with the file's value
    /// if an option or a variable did not give one. When the file cannot be used the default
    /// address is asked, and the reason comes back to be named if nobody answers.
    fn for_health(&self) -> (Settings, Option<String>) {
        if self.values.contains_key("listen") {
            return (self.clone(), None);
        }
        match self.clone().with_file_keys(&["listen"]) {
            Ok(settings) => (settings, None),
            Err(why) => (self.clone(), Some(why)),
        }
    }

    /// The text `key` was given and the words that name it in a message.
    fn text_and_label(&self, key: &str) -> Option<(String, String)> {
        let (value, source) = self.effective(key)?;
        let label = match source {
            Source::File => format!("{key} in {}", settings::FILE),
            _ => format!("--{key}"),
        };
        Some((value.to_owned(), label))
    }

    /// The limits these settings give, checked.
    fn limits(&self) -> Result<Limits, String> {
        Limits::from_values(|key| self.text_and_label(key))
    }

    /// The program that decides on new claims, checked: nobody else may be able to change it.
    fn admission_program(
        &self,
    ) -> Result<Option<std::sync::Arc<crate::admission_command::Program>>, String> {
        settings::admission_program(self.text_and_label("admission-command"), None)
    }

    /// The address to listen on.
    pub fn listen_address(&self) -> Result<SocketAddr, String> {
        listen_address(self.get("listen"))
    }

    /// The state folder's path, without creating it or making it private.
    fn state_folder(&self) -> Result<&Path, String> {
        self.state_dir.as_deref().ok_or_else(|| {
            format!("Give a folder for the hub's state with --state-dir or {STATE_DIR_VARIABLE}.")
        })
    }

    /// The state folder, opened.
    pub fn open_state(&self) -> Result<StateDir, String> {
        let folder = self.state_folder()?;
        StateDir::open(folder).map_err(|error| {
            format!(
                "Could not open the state folder {}: {error}. The hub needs a folder it can write to; choose one with --state-dir.",
                folder.display()
            )
        })
    }

    /// The configuration `serve` starts a hub with. `executable` is the running program, beside
    /// whose `bin/` folder the browser page is looked for when no folder is given.
    pub fn hub_config(&self, executable: Option<&Path>) -> Result<HubConfig, String> {
        let state_dir = self.state_folder()?.to_path_buf();
        // Every value is checked the way the option checks it, wherever it came from.
        for setting in TABLE {
            if let Some((value, label)) = self.text_and_label(setting.key) {
                (setting.check)(&value, &label)?;
            }
        }
        let limits = self.limits()?;
        let pinned = TABLE
            .iter()
            .filter_map(|setting| match self.effective(setting.key) {
                Some((value, Source::Option | Source::Variable)) => {
                    Some((setting.key, value.to_owned()))
                }
                _ => None,
            })
            .collect();
        let variables = TABLE
            .iter()
            .filter(|setting| matches!(self.effective(setting.key), Some((_, Source::Variable))))
            .map(|setting| setting.key)
            .collect();
        let file = TABLE
            .iter()
            .filter_map(|setting| match self.effective(setting.key) {
                Some((value, Source::File)) => Some((setting.key, value.to_owned())),
                _ => None,
            })
            .collect();
        Ok(HubConfig {
            listen: self.listen_address()?,
            state_dir,
            public_origin: self.get("public-origin").map(str::to_owned),
            trusted_proxies: match self.get("trusted-proxies") {
                Some(list) => settings::trusted_proxies(list, "--trusted-proxies")?,
                None => Default::default(),
            },
            web_root: self
                .get("web-root")
                .map(PathBuf::from)
                .or_else(|| default_web_root(executable)),
            session_grace: match self.get("session-grace") {
                Some(text) => tether_hub_link::sessions::parse_grace(text, "--session-grace")?,
                None => tether_hub_link::sessions::DEFAULT_GRACE,
            },
            load_limit: match self.get("load-limit") {
                Some(text) => tether_hub_link::admission::parse_load_limit(text, "--load-limit")?,
                None => Some(tether_hub_link::protocol::DEFAULT_LOAD_LIMIT_PERCENT),
            },
            agent_devices: match self.get("agent-devices") {
                Some(text) => {
                    tether_hub_link::admission::parse_agent_devices(text, "--agent-devices")?
                }
                None => None,
            },
            upload_window: crate::uploads::RATE_WINDOW,
            settings: Applied {
                limits,
                program: self.admission_program()?,
                pinned,
                variables,
                file,
                shown: settings::shown(|key| self.get(key).map(str::to_owned)),
                seen: self.seen,
            },
            operations: crate::operations::Settings::parse(
                self.get("event-days"),
                self.get("usage-days"),
                self.get("log-level"),
            )?,
        })
    }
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
    let settings = &settings.clone().with_file()?;
    let config = settings.hub_config(executable)?;
    let public = crate::check_config(&config).map_err(|error| error.to_string())?;
    let mailer = crate::mail::configured(public.as_ref())?;
    let mut administrator = None;
    let email = std::env::var_os("TETHER_HUB_ADMIN_EMAIL");
    let password = std::env::var_os("TETHER_HUB_ADMIN_PASSWORD");
    if email.is_some() || password.is_some() {
        // Only the roster decides whether these variables apply. Check all saved
        // files once the hub has claimed its folder, as for a start without them.
        let fleet = StateDir::load_at(&config.state_dir).map_err(|error| error.to_string())?;
        if open_owner::awaits_administrator(&fleet) {
            let (Some(email), Some(password)) = (
                email.as_deref().and_then(|value| value.to_str()),
                password.as_deref().and_then(|value| value.to_str()),
            ) else {
                return Err(
                    "Set both TETHER_HUB_ADMIN_EMAIL and TETHER_HUB_ADMIN_PASSWORD, or neither."
                        .into(),
                );
            };
            // Refuse bad credentials before starting any listener. Only the hub that
            // actually takes this folder may assign its first administrator.
            crate::accounts::address(email).map_err(for_the_operator)?;
            crate::accounts::check_password(password).map_err(for_the_operator)?;
            administrator = Some((email, password));
        }
    }
    let https = crate::access::listener::prepare(settings, &config).await?;
    let tunnel = crate::access::tunnel::prepare(settings).await?;
    Hub::start_with_services(
        config,
        crate::MAX_CONNECTIONS,
        mailer,
        https,
        tunnel,
        administrator,
    )
    .await
    .map_err(|error| error.to_string())
}

fn initialize_admin(settings: &Settings) -> Result<(), String> {
    use crate::prompt::Ask;
    let folder = settings.state_folder()?;
    let fleet = crate::check_saved_state(folder)?;
    let Some(mut terminal) = crate::prompt::Terminal::open() else {
        return Err("Run admin init in an interactive terminal on the hub machine.".into());
    };
    if !open_owner::awaits_administrator(&fleet) {
        return Err(crate::accounts::Error::Initialized.to_string());
    }
    if !fleet.has_accounts() {
        terminal.say(
            "Creating an administrator disables existing join links and signs out their users.",
        );
    }
    let email = terminal.line("Administrator email: ")?;
    let password = terminal.hidden("Password (at least 8 characters): ")?;
    // The operator could have spent some time at either prompt. Check again before
    // open_state creates the folder or changes its permissions.
    let current = crate::check_saved_state(folder)?;
    if !open_owner::awaits_administrator(&current) {
        return Err(crate::accounts::Error::Initialized.to_string());
    }
    crate::accounts::address(&email).map_err(for_the_operator)?;
    crate::accounts::check_password(&password).map_err(for_the_operator)?;
    open_owner::set_up(&settings.open_state()?, &email, &password).map_err(for_the_operator)
}

/// An account error as the hub machine's operator reads it: a failure to save names the file
/// and the cause, which a person on the fleet page is not told.
pub(crate) fn for_the_operator(error: crate::accounts::Error) -> String {
    match error {
        crate::accounts::Error::Store(cause) => cause.to_string(),
        other => other.to_string(),
    }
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
        Command::Config(config) => config_command(config, settings, out),
        // It may install a service, which only the program itself knows how to describe.
        Command::Init(_) => Err(format!("Run {program} init as a command of its own.")),
        Command::AdminInit => {
            initialize_admin(settings)?;
            writeln!(out, "Administrator created. Sign in on the fleet page.")
                .map_err(|error| error.to_string())
        }
        Command::Serve => {
            let mut stop = StopSignals::new().map_err(|error| error.to_string())?;
            let hub = start(settings, std::env::current_exe().ok().as_deref()).await?;
            stop.recv().await;
            crate::log_open(crate::LogLevel::Info, "stopping");
            hub.shutdown().await;
            Ok(())
        }
        Command::Health => {
            // The address is all this needs: a mistake elsewhere in the file must not make a hub
            // that works look dead to the check that decides whether to restart it.
            let (settings, unread) = settings.for_health();
            health_noting(&settings, unread).await
        }
        Command::Alerts(operation) => {
            let Some(folder) = &settings.state_dir else {
                return Err(format!(
                    "Give the hub's state folder with --state-dir or {STATE_DIR_VARIABLE}."
                ));
            };
            crate::alerts::command(operation, folder, out).await
        }
        Command::LaunchDefaults(operation) => {
            let Some(folder) = &settings.state_dir else {
                return Err(format!(
                    "Give the hub's state folder with --state-dir or {STATE_DIR_VARIABLE}."
                ));
            };
            crate::launch_defaults::command(*operation, folder, out)
        }
        Command::AdmissionTest(file) => {
            let settings = settings
                .clone()
                .with_file_keys(&["admission-command", "admission-timeout"])?;
            test_admission(&settings, file, out).await
        }
        Command::Access { operation, json } => {
            // Only what `access` reads: other wrong values are for `serve` and `config check`.
            let settings = settings
                .clone()
                .with_file_keys(&["public-origin", "https"])?;
            crate::access::run(operation, &settings, *json, out).await
        }
        Command::SignInProxy(operation) => {
            crate::sign_in_proxy::command::run(operation, settings, out).await
        }
        Command::Component { operation, json } => {
            let Some(folder) = &settings.state_dir else {
                return Err(format!(
                    "Give the hub's state folder with --state-dir or {STATE_DIR_VARIABLE}."
                ));
            };
            operation.run(folder, *json, out).await
        }
        Command::HostUpdate { operation, json } => {
            let Some(folder) = &settings.state_dir else {
                return Err(format!(
                    "Give the hub's state folder with --state-dir or {STATE_DIR_VARIABLE}."
                ));
            };
            operation.run(folder, *json, out).await
        }
        // The programs call it themselves, for the exit status of a refusal.
        Command::Administration { command, json } => {
            crate::administration::command::run(command, settings, *json, out)
                .await
                .map_err(|failure| failure.message)
        }
        Command::Status { json } | Command::Logs { json, .. } | Command::Usage { json, .. } => {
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
            // Read only: status may be pointed at a read-only folder or a copy of one.
            let state = StateDir::open_to_read(folder).map_err(|error| {
                format!(
                    "Could not read the state folder {}: {error}.",
                    folder.display()
                )
            })?;
            if let Command::Logs { options, .. } = command {
                crate::journal::run(state.path(), options, *json, out).await
            } else if let Command::Usage { csv, since, by, .. } = command {
                crate::operations::usage::run(&state, *since, *by, *json, *csv, out)
            } else {
                crate::status::run(&state, *json, out).await
            }
        }
        command => {
            let state = settings.open_state()?;
            admin_command(command, &state, program, out).map_err(|error| error.to_string())
        }
    }
}

/// `admission test`: runs the configured program once with the request in `file` and prints what it
/// decided. It needs no running hub and books nothing. A program that fails is an error.
async fn test_admission(
    settings: &Settings,
    file: &Path,
    out: &mut impl Write,
) -> Result<(), String> {
    use crate::admission_command::{Decision, MAX_INPUT, run};
    let written = |error: io::Error| error.to_string();
    let Some(program) = settings.admission_program()? else {
        return Err("This hub has no admission-command. Set one with: config set admission-command <absolute path>.".into());
    };
    let limit = Duration::from_secs(settings.limits()?.admission_timeout);
    let name = file.display();
    let mut text = Vec::new();
    std::fs::File::open(file)
        .and_then(|file| {
            io::Read::read_to_end(&mut io::Read::take(file, MAX_INPUT as u64 + 1), &mut text)
        })
        .map_err(|error| format!("Could not read {name}: {error}."))?;
    if text.len() > MAX_INPUT {
        return Err(format!("{name} is larger than {} KiB.", MAX_INPUT / 1024));
    }
    let request: serde_json::Value = serde_json::from_slice(&text)
        .ok()
        .filter(serde_json::Value::is_object)
        .ok_or_else(|| format!("{name} must hold one JSON object."))?;
    let outcome = run(&program, format!("{request}\n").as_bytes(), limit).await;
    if !outcome.said.is_empty() {
        writeln!(out, "The program wrote to standard error:").map_err(written)?;
        for line in outcome.said.lines() {
            writeln!(out, "  {line}").map_err(written)?;
        }
    }
    match outcome.decision {
        Ok(Decision::Admit { priority }) => {
            writeln!(out, "Admitted with priority {priority}.").map_err(written)
        }
        Ok(Decision::Deny(sentence)) => writeln!(out, "Refused: {sentence}").map_err(written),
        Err(reason) => Err(format!("{} ({})", reason.sentence(), reason.word())),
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
        Command::Init(_)
        | Command::AdminInit
        | Command::Serve
        | Command::Health
        | Command::Status { .. }
        | Command::Access { .. }
        | Command::SignInProxy(_)
        | Command::Component { .. }
        | Command::HostUpdate { .. }
        | Command::AdmissionTest(_)
        | Command::Config(_)
        | Command::Logs { .. }
        | Command::Usage { .. }
        | Command::Administration { .. }
        | Command::LaunchDefaults(_)
        | Command::Alerts(_) => {
            unreachable!("run handles the commands that do not open the state themselves")
        }
        Command::HostAdd(name) => {
            let (record, token, secret) = admin::add_host_with_link(state, name)?;
            let origin = opened_origin(state);
            joining::write_host(&record, &token, &secret, &origin, out)?;
        }
        Command::HostList => {
            let fleet = admin::fleet(state)?;
            if fleet.hosts.is_empty() {
                writeln!(out, "No Macs. Add one with: {program} host add <name>")?;
            }
            for host in fleet.hosts {
                let suffix = if host.drain_agents {
                    "\tagents draining"
                } else {
                    ""
                };
                writeln!(out, "{}\t{}{suffix}", host.id, host.name)?;
            }
        }
        Command::HostDrain { name, drain } => {
            let record = admin::drain_agents(state, name, *drain)?;
            crate::administration::hosts::write_drain(&record.id, *drain, out)?;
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
            joining::write_invite(&record, &secret, &origin, out)?;
        }
        Command::InviteList => {
            let fleet = admin::fleet(state)?;
            joining::write_invites(&fleet, &format!("{program} invite add <name>"), out)?;
        }
        Command::InviteRemove(name) => {
            let record = admin::remove_invite(state, name)?;
            joining::write_invite_removed(&record.name, out)?;
        }
    }
    Ok(())
}

/// `config`: shows and changes `settings.json`.
fn config_command(
    config: &Config,
    settings: &Settings,
    out: &mut impl Write,
) -> Result<(), String> {
    let Some(folder) = &settings.state_dir else {
        return Err(format!(
            "Give the hub's state folder with --state-dir or {STATE_DIR_VARIABLE}."
        ));
    };
    if *config == Config::Check {
        // What `serve` checks before it takes an address: each value, how they go together, and
        // the files they name.
        let settings = settings.clone().with_file()?;
        let hub = settings.hub_config(std::env::current_exe().ok().as_deref())?;
        let public = crate::check_setup(&hub)?;
        let fleet = crate::check_saved_state(folder)?;
        crate::mail::configured(public.as_ref())?;
        crate::access::listener::ready(&settings, &hub)?;
        crate::access::tunnel::check_files(&settings)?;
        // The pools name Macs by ID, and nothing else says when such a Mac has left the fleet.
        let rows = if folder.join("device-pools.json").exists() {
            crate::fleet::retiring::rows_without_a_mac(folder, &fleet)
                .map_err(|error| error.to_string())?
        } else {
            Vec::new()
        };
        for row in rows {
            writeln!(out, "{row}").map_err(|error| error.to_string())?;
        }
        let file = settings.file.as_ref().map_or(0, BTreeMap::len);
        return writeln!(
            out,
            "The settings are valid ({file} in {}).",
            settings::FILE
        )
        .map_err(|error| error.to_string());
    }
    if let Config::Set { key, value } = config
        && key == "admission-command"
    {
        // What runs as the hub's user must be safe before the file names it.
        settings::admission_program(Some((value.clone(), format!("--{key}"))), None)?;
    }
    let mut given = settings.values.clone();
    // The folder in use, and where it came from; the file cannot name it.
    given.insert(
        "state-dir",
        (
            folder.display().to_string(),
            settings.state_source.unwrap_or(Source::Default),
        ),
    );
    Configured {
        file: &settings::SETTINGS,
        folder,
        given: &given,
        update: &|change| {
            let state = settings.open_state()?;
            settings::update(&state, |values| {
                change(values);
                Ok(())
            })
            .map(|_| ())
        },
        applies: &|apply| applies(apply).to_owned(),
        unused: "No hub uses the file yet",
    }
    .run(config, out)
}

/// What a running hub does with a change to a setting.
fn applies(apply: settings::Apply) -> &'static str {
    match apply {
        settings::Apply::Live => "A running hub applies it at once.",
        settings::Apply::Restart => "A running hub uses it after it restarts.",
    }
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
    health_noting(settings, None).await
}

/// [`health`], naming `unread` (why the settings file could not be used) if nobody answers.
async fn health_noting(settings: &Settings, unread: Option<String>) -> Result<(), String> {
    let address = local_address(settings.listen_address()?);
    let note = |message: String| match &unread {
        Some(why) => format!(
            "{message} The settings file could not be used to find the address either: {why}"
        ),
        None => message,
    };
    let answer = match tether_hub_link::health::response(address, HEALTH_TIMEOUT).await {
        Ok(answer) => answer,
        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
            return Err(note(format!(
                "The hub on {address} did not answer within {} seconds.",
                HEALTH_TIMEOUT.as_secs()
            )));
        }
        Err(error) => return Err(note(format!("No hub answers on {address}: {error}"))),
    };
    let status = answer
        .split(|byte| *byte == b'\r')
        .next()
        .unwrap_or_default();
    if status.starts_with(b"HTTP/1.1 200 ") {
        Ok(())
    } else {
        Err(note(format!(
            "The hub on {address} answered “{}”.",
            String::from_utf8_lossy(status)
        )))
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
    fn flags_win_over_the_environment_and_become_the_hubs_configuration() {
        let environment = |name: &str| {
            match name {
                "TETHER_HUB_STATE_DIR" => Some("/var/lib/tether-hub"),
                "HOME" => Some("/Users/someone"),
                _ => None,
            }
            .map(str::to_owned)
        };
        let settings = Settings::default().with_environment(environment);
        assert_eq!(settings.state_dir, Some("/var/lib/tether-hub".into()));
        let flags = Settings::default()
            .with_option("state-dir", "/Users/someone/hub")
            .with_option("listen", "48641")
            .with_option("public-origin", "https://other.example.com")
            .with_option("https", "127.0.0.1")
            .with_option("trusted-proxies", "127.0.0.1, 2001:db8::1")
            .with_option("web-root", "/Users/someone/web")
            .with_option("session-grace", "90s")
            .with_option("load-limit", "60%")
            .with_option("agent-devices", "auto")
            .with_option("tunnel", "/Users/someone/tunnel.json")
            .with_option("event-days", "365")
            .with_option("usage-days", "1")
            .with_option("log-level", "error");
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
        assert_eq!(config.upload_window, Duration::from_secs(60));
        let unset = Settings::default()
            .with_option("state-dir", "/Users/someone/hub")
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
            let wrong = flags.clone().with_option("trusted-proxies", invalid);
            assert!(
                wrong
                    .hub_config(None)
                    .unwrap_err()
                    .contains("--trusted-proxies")
            );
        }
        for (wrong, option) in [
            (
                flags.clone().with_option("load-limit", "100"),
                "--load-limit",
            ),
            (
                flags.clone().with_option("agent-devices", "0"),
                "--agent-devices",
            ),
        ] {
            assert!(wrong.hub_config(None).unwrap_err().contains(option));
        }
        let wrong = flags.with_option("session-grace", "2s");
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

    /// A folder of its own for a test, removed when the test ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "tether-hub-command-{name}-{}-{}",
                std::process::id(),
                &crate::secrets::random_secret()[..8]
            ));
            let _ = std::fs::remove_dir_all(&path);
            Self(path)
        }

        fn settings(&self) -> Settings {
            Settings::for_folder(&self.0)
        }

        fn config(&self, command: Config) -> Result<String, String> {
            let mut out = Vec::new();
            config_command(&command, &self.settings(), &mut out)?;
            Ok(String::from_utf8(out).unwrap())
        }

        fn set(&self, key: &str, value: &str) -> Result<String, String> {
            self.config(Config::Set {
                key: key.into(),
                value: value.into(),
            })
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn each_setting_comes_from_the_option_then_the_variable_then_the_file_then_its_default() {
        // (key, by option, by variable, by file)
        let samples = [
            ("listen", "48641", "48642", "48643"),
            (
                "public-origin",
                "https://a.example.com",
                "https://b.example.com",
                "https://c.example.com",
            ),
            ("https", "10.0.0.1", "10.0.0.2", "10.0.0.3"),
            ("trusted-proxies", "127.0.0.1", "127.0.0.2", "127.0.0.3"),
            (
                "web-root",
                "/Users/someone/a",
                "/Users/someone/b",
                "/Users/someone/c",
            ),
            ("session-grace", "30s", "40s", "50s"),
            ("load-limit", "50", "60", "70"),
            ("agent-devices", "2", "3", "4"),
            (
                "tunnel",
                "/Users/someone/a.json",
                "/Users/someone/b.json",
                "/Users/someone/c.json",
            ),
            ("event-days", "10", "20", "40"),
            ("usage-days", "10", "20", "40"),
            ("log-level", "error", "warn", "info"),
            ("lease-default", "60s", "90s", "120s"),
            ("lease-max", "2h", "3h", "4h"),
            ("lease-idle", "60s", "90s", "120s"),
            ("queue-per-mac", "10", "11", "12"),
            ("queue-per-account", "2", "3", "5"),
            ("devices-per-account", "2", "3", "5"),
            ("ios-devices-per-account", "1", "2", "3"),
            ("android-devices-per-account", "2", "3", "4"),
            ("booking-records", "2h", "3h", "4h"),
            ("booking-records-max", "1000", "2000", "3000"),
            ("inspection-release-wait", "11s", "12s", "13s"),
            ("removed-devices", "2h", "3h", "off"),
            ("component-installs", "administrators", "bookings", "off"),
            ("component-ios", "18", "26.0", "any"),
            ("component-android", "34", "35:google_apis", "none"),
            ("admission-timeout", "2s", "3s", "4s"),
            ("agents-only-macs", "on", "off", "on"),
            ("admin-tokens", "on", "off", "on"),
            ("cli-logins", "off", "on", "off"),
            ("web-administration", "off", "on", "off"),
            ("recording-limit", "100", "200", "300"),
            ("host-reply-wait", "10s", "20s", "40s"),
            ("queue-wait", "10s", "20s", "40s"),
            ("queue-wait-max", "10m", "20m", "30m"),
            ("routing", "warm", "list", "warm"),
            ("load-history", "10", "20", "40"),
            ("host-retention", "10d", "20d", "off"),
            ("build-unpacked-max", "1GiB", "2GiB", "3GiB"),
            ("min-free-disk", "1MiB", "2MiB", "3MiB"),
        ];
        // admission-command has no variable; see `the_admission_program_comes_only_from...`.
        let live = |setting: &settings::Setting| setting.file && setting.variable.is_some();
        let keys: Vec<_> = TABLE
            .iter()
            .filter(|setting| live(setting))
            .map(|setting| setting.key)
            .collect();
        assert_eq!(
            keys,
            samples.iter().map(|sample| sample.0).collect::<Vec<_>>(),
            "every setting that the file can hold has a sample here"
        );
        for (key, option, variable, file) in samples {
            let folder = Folder::new(key);
            let name = settings::find(key).unwrap().variable.unwrap();
            let environment = |asked: &str| (asked == name).then(|| variable.to_owned());
            folder.set(key, file).unwrap();
            let by = |settings: Settings| settings.with_file().unwrap();
            let all = by(folder
                .settings()
                .with_option(key, option)
                .with_environment(environment));
            assert_eq!(all.get(key), Some(option), "{key}: the option wins");
            let two = by(folder.settings().with_environment(environment));
            assert_eq!(
                two.get(key),
                Some(variable),
                "{key}: the variable beats the file"
            );
            assert_eq!(
                by(folder.settings()).get(key),
                Some(file),
                "{key}: the file"
            );
            let none = Folder::new(key);
            assert_eq!(
                by(none.settings()).get(key),
                None,
                "{key}: only the default is left"
            );
            // Each given value is one the option accepts.
            let checked = by(folder.settings().with_option(key, option));
            assert!(checked.text_and_label(key).is_some());
        }
    }

    #[test]
    fn a_setting_names_its_source_in_the_message_that_refuses_it() {
        let folder = Folder::new("label");
        let wrong = folder
            .settings()
            .with_option("queue-per-mac", "0")
            .hub_config(None);
        assert!(
            wrong.unwrap_err().contains("--queue-per-mac"),
            "an option is named"
        );
        std::fs::create_dir_all(&folder.0).unwrap();
        // A hand-written file that the option's own check refuses stops the hub.
        std::fs::write(
            settings::path(&folder.0),
            r#"{"version":1,"settings":{"queue-per-mac":"0"}}"#,
        )
        .unwrap();
        std::fs::set_permissions(
            settings::path(&folder.0),
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        )
        .unwrap();
        let wrong = folder.settings().with_file().unwrap_err();
        assert!(wrong.contains(settings::FILE), "{wrong}");
        assert!(wrong.contains("queue-per-mac"), "{wrong}");
    }

    #[test]
    fn config_set_checks_the_value_as_the_option_does_and_leaves_the_file_alone_when_it_refuses() {
        let folder = Folder::new("refuse");
        let said = folder.set("lease-max", "2h").unwrap();
        assert!(said.contains("applies it at once"), "{said}");
        let before = std::fs::read(settings::path(&folder.0)).unwrap();
        for (key, value) in [
            ("lease-max", "13h"),
            ("lease-max", "soon"),
            ("queue-per-account", "65"),
            ("devices-per-account", "0"),
            ("ios-devices-per-account", "257"),
            ("android-devices-per-account", "0"),
            ("booking-records", "59m"),
            ("booking-records-max", "999"),
            ("inspection-release-wait", "2m"),
            ("removed-devices", "30s"),
            ("recording-limit", "63"),
            ("load-limit", "100"),
            // A default length longer than the ceiling is refused as a pair.
            ("lease-default", "3h"),
        ] {
            let wrong = folder.set(key, value).unwrap_err();
            assert!(!wrong.is_empty(), "{key}={value}");
            assert_eq!(
                std::fs::read(settings::path(&folder.0)).unwrap(),
                before,
                "{key}={value}"
            );
        }
        assert!(
            folder
                .set("no-such-key", "1")
                .unwrap_err()
                .contains("lease-max"),
            "names the real keys"
        );
        let state = folder.set("state-dir", "/Users/someone/hub").unwrap_err();
        assert!(state.contains("cannot be set in settings.json"), "{state}");
        assert_eq!(std::fs::read(settings::path(&folder.0)).unwrap(), before);
    }

    /// A program only this user can change, in a folder only this user can change.
    fn program(folder: &Folder, text: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(&folder.0).unwrap();
        std::fs::set_permissions(&folder.0, PermissionsExt::from_mode(0o700)).unwrap();
        let path = folder.0.canonicalize().unwrap().join("admit");
        crate::access::fake::write_program(&path, text, 0o700);
        path
    }

    #[test]
    fn the_admission_program_comes_only_from_the_option_or_the_file_and_must_be_safe() {
        use std::os::unix::fs::PermissionsExt;
        let folder = Folder::new("admission-setting");
        let path = program(&folder, "#!/bin/sh\necho '{}'\n");
        let text = path.to_str().unwrap();
        // No variable reaches it, whatever it is called.
        let settings = folder
            .settings()
            .with_environment(|_| Some(text.to_owned()));
        assert_eq!(settings.get("admission-command"), None);
        assert!(folder.set("admission-command", "admit").is_err());
        folder.set("admission-command", text).unwrap();
        let read = folder.settings().with_file().unwrap();
        assert!(read.admission_program().unwrap().is_some());
        // The option wins, also to turn it off.
        let off = read.clone().with_option("admission-command", "off");
        assert!(off.admission_program().unwrap().is_none());
        // Another user who may write to it stops the hub at start and fails the check.
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o777)).unwrap();
        assert!(read.hub_config(None).unwrap_err().contains("chmod go-w"));
        assert!(folder.config(Config::Check).is_err());
        assert!(folder.set("admission-command", text).is_err());
    }

    #[tokio::test]
    async fn admission_test_prints_the_decision_and_books_nothing() {
        let folder = Folder::new("admission-test");
        let path = program(
            &folder,
            "#!/bin/sh\nread line\ncase \"$line\" in\n*nightly*) echo '{\"priority\": -5}';;\n*night*) echo '{\"deny\": \"Come back in the morning.\"}';;\n*) echo 'no idea' >&2; exit 3;;\nesac\n",
        );
        let request = folder.0.join("request.json");
        let ask = async |text: &str| {
            std::fs::write(&request, text).unwrap();
            let words = ["admission", "test", "--request", request.to_str().unwrap()];
            let command = Command::parse(&words).unwrap();
            let mut out = Vec::new();
            let result = run(&command, &folder.settings(), "tether-hub", &mut out).await;
            (result, String::from_utf8(out).unwrap())
        };
        let (none, _) = ask("{}").await;
        assert!(none.unwrap_err().contains("no admission-command"));
        folder
            .set("admission-command", path.to_str().unwrap())
            .unwrap();
        // The file may be laid out over several lines; the program gets one.
        let (result, said) = ask("{\n \"label\": \"nightly\"\n}").await;
        assert_eq!(
            (result, said.as_str()),
            (Ok(()), "Admitted with priority -5.\n")
        );
        let (result, said) = ask(r#"{"label":"night"}"#).await;
        assert_eq!(
            (result, said.as_str()),
            (Ok(()), "Refused: Come back in the morning.\n")
        );
        let (result, said) = ask("{}").await;
        assert!(result.unwrap_err().contains("(exit-status)"));
        assert!(said.contains("no idea"), "{said}");
        assert!(ask("[1]").await.0.unwrap_err().contains("one JSON object"));
        assert!(!folder.0.join("hub.sqlite3").exists());
        assert_eq!(Command::parse(&["admission", "test"]), None);
    }

    #[test]
    fn config_set_stores_a_path_so_that_a_hub_started_anywhere_finds_it() {
        let folder = Folder::new("config-path");
        folder
            .config(Config::Set {
                key: "web-root".into(),
                value: "build/web".into(),
            })
            .unwrap();
        let stored = folder.config(Config::Get("web-root".into())).unwrap();
        assert_eq!(
            Path::new(stored.trim()),
            std::env::current_dir().unwrap().join("build/web")
        );
    }

    #[test]
    fn config_lists_gets_unsets_checks_and_names_the_file() {
        let folder = Folder::new("list");
        assert!(
            folder
                .config(Config::Path)
                .unwrap()
                .trim_end()
                .ends_with("/settings.json")
        );
        folder.set("queue-per-mac", "10").unwrap();
        folder.set("session-grace", "30s").unwrap();
        assert_eq!(
            folder.config(Config::Get("queue-per-mac".into())).unwrap(),
            "10\n"
        );
        assert_eq!(
            folder
                .config(Config::Get("queue-per-account".into()))
                .unwrap(),
            "4\n"
        );
        assert!(
            folder
                .config(Config::Check)
                .unwrap()
                .contains("valid (2 in settings.json)")
        );

        let rows = folder.config(Config::List { json: true }).unwrap();
        let rows: serde_json::Value = serde_json::from_str(&rows).unwrap();
        let rows = rows["settings"].as_array().unwrap();
        assert_eq!(rows.len(), TABLE.len());
        let row = |key: &str| rows.iter().find(|row| row["key"] == key).unwrap();
        assert_eq!(row("queue-per-mac")["value"], "10");
        assert_eq!(row("queue-per-mac")["source"], "file");
        assert_eq!(row("queue-per-mac")["applies"], "live");
        assert_eq!(row("session-grace")["applies"], "restart");
        assert_eq!(row("lease-max")["source"], "default");
        assert_eq!(row("lease-max")["value"], "1h");

        // A variable hides the file's value, and the list says so.
        let mut out = Vec::new();
        let hidden = folder
            .settings()
            .with_environment(|name| (name == "TETHER_HUB_QUEUE_PER_MAC").then(|| "20".to_owned()));
        config_command(&Config::List { json: false }, &hidden, &mut out).unwrap();
        let table = String::from_utf8(out).unwrap();
        assert!(table.lines().next().unwrap().starts_with("KEY"), "{table}");
        assert!(
            table.contains("10 in settings.json is hidden by the variable"),
            "{table}"
        );
        let mut out = Vec::new();
        config_command(
            &Config::Set {
                key: "queue-per-mac".into(),
                value: "11".into(),
            },
            &hidden,
            &mut out,
        )
        .unwrap();
        assert!(
            String::from_utf8(out)
                .unwrap()
                .contains("TETHER_HUB_QUEUE_PER_MAC is set in this environment")
        );

        let said = folder
            .config(Config::Unset("queue-per-mac".into()))
            .unwrap();
        assert!(said.starts_with("Removed queue-per-mac"), "{said}");
        let again = folder
            .config(Config::Unset("queue-per-mac".into()))
            .unwrap();
        assert!(again.contains("was not set"), "{again}");
        assert_eq!(
            folder.config(Config::Get("queue-per-mac".into())).unwrap(),
            "32\n"
        );
    }

    #[test]
    fn a_damaged_settings_file_stops_the_commands_that_read_it_and_names_the_file() {
        let folder = Folder::new("damaged");
        folder.set("queue-per-mac", "10").unwrap();
        std::fs::write(settings::path(&folder.0), "{").unwrap();
        for command in [
            Config::Check,
            Config::List { json: false },
            Config::Get("queue-per-mac".into()),
        ] {
            let wrong = folder.config(command).unwrap_err();
            assert!(wrong.contains("settings.json"), "{wrong}");
        }
        let wrong = folder.settings().with_file().map(|_| ());
        assert!(wrong.unwrap_err().contains("settings.json"));
    }

    #[test]
    fn setup_preflight_checks_the_configured_page_and_the_database() {
        let folder = Folder::new("setup-preflight");
        let page = tempfile::tempdir().unwrap();
        folder
            .set("web-root", page.path().to_str().unwrap())
            .unwrap();
        let error = folder.config(Config::Check).unwrap_err();
        assert!(error.contains("index.html"), "{error}");
        std::fs::write(page.path().join("index.html"), "device page").unwrap();
        folder.config(Config::Check).unwrap();

        let database = folder.0.join(crate::history::DATABASE_FILE);
        assert!(!database.exists());
        rusqlite::Connection::open(&database)
            .unwrap()
            .execute_batch("PRAGMA user_version=9999")
            .unwrap();
        let before = std::fs::read(&database).unwrap();
        let error = folder.config(Config::Check).unwrap_err();
        assert!(error.contains("newer version"), "{error}");
        assert!(std::fs::read(database).unwrap() == before);
    }

    #[test]
    fn config_check_reports_what_would_stop_the_hub_from_starting() {
        let folder = Folder::new("together");
        folder
            .set("public-origin", "https://a.example.com")
            .unwrap();
        folder.config(Config::Check).unwrap();

        // Each value is right on its own, but other computers would reach the hub over HTTP.
        folder
            .config(Config::Unset("public-origin".into()))
            .unwrap();
        folder.set("listen", "0.0.0.0:48641").unwrap();
        let wrong = folder.config(Config::Check).unwrap_err();
        assert!(wrong.contains("--public-origin"), "{wrong}");
        folder.config(Config::Unset("listen".into())).unwrap();

        // A tunnel whose file is missing, and HTTPS without an imported certificate.
        folder
            .set("public-origin", "https://a.example.com")
            .unwrap();
        folder.set("tunnel", "/nonexistent/tunnel.json").unwrap();
        let wrong = folder.config(Config::Check).unwrap_err();
        assert!(wrong.contains("tunnel settings file"), "{wrong}");
        folder.config(Config::Unset("tunnel".into())).unwrap();
        folder.set("https", "127.0.0.1").unwrap();
        assert!(folder.config(Config::Check).is_err());
        folder.config(Config::Unset("https".into())).unwrap();
        folder.config(Config::Check).unwrap();
    }

    #[test]
    fn config_check_names_the_pool_rows_whose_mac_left_and_accepts_them() {
        let folder = Folder::new("pool-rows");
        folder
            .set("public-origin", "https://a.example.com")
            .unwrap();
        let mac = "a".repeat(22);
        let pools = folder.0.join("device-pools.json");
        let rows = serde_json::json!({
            "pools": [{"mac": mac, "mode": "agents_only", "tokens": []}]
        });
        std::fs::write(&pools, rows.to_string()).unwrap();
        let said = folder.config(Config::Check).unwrap();
        assert!(
            said.contains(&mac) && said.contains("not in the fleet"),
            "{said}"
        );
        // A file the hub would not start with is a fault.
        std::fs::write(&pools, "{").unwrap();
        assert!(folder.config(Config::Check).is_err());
    }

    /// Writes `text` as the folder's settings file, as a person editing it by hand would.
    fn by_hand(folder: &Folder, text: &str) {
        std::fs::create_dir_all(&folder.0).unwrap();
        let path = settings::path(&folder.0);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .unwrap();
    }

    #[test]
    fn a_file_this_hub_refuses_is_repaired_one_fault_at_a_time_with_the_commands() {
        let folder = Folder::new("repair");
        by_hand(
            &folder,
            r#"{"version":1,"settings":{"future-key":"1","queue-per-mac":"0","queue-per-account":"99","lease-max":"2h"}}"#,
        );
        assert!(folder.config(Config::Check).is_err());
        // A key this hub does not know is removed, though no command may set it.
        let said = folder.config(Config::Unset("future-key".into())).unwrap();
        assert!(said.starts_with("Removed future-key"), "{said}");
        assert!(said.contains("No hub uses the file yet"), "{said}");
        // A wrong value is replaced, and a wrong one is removed, while the others still wait; and
        // nobody is told that a hub applies a file it still refuses.
        let said = folder.set("queue-per-mac", "5").unwrap();
        assert!(!said.contains("applies it at once"), "{said}");
        assert!(
            said.contains("queue-per-account in settings.json"),
            "{said}"
        );
        let said = folder
            .config(Config::Unset("queue-per-account".into()))
            .unwrap();
        assert!(said.contains("applies it at once"), "{said}");
        assert!(
            folder
                .config(Config::Check)
                .unwrap()
                .contains("valid (2 in settings.json)")
        );
        assert_eq!(
            folder.config(Config::Get("queue-per-mac".into())).unwrap(),
            "5\n"
        );
        assert_eq!(
            folder.config(Config::Get("lease-max".into())).unwrap(),
            "2h\n"
        );
        // A key that is neither known nor in the file is still refused by name.
        assert!(
            folder
                .config(Config::Unset("future-key".into()))
                .unwrap_err()
                .contains("lease-max")
        );
        // A fault the change itself would add is refused, whatever else the file holds.
        by_hand(&folder, r#"{"version":1,"settings":{"future-key":"1"}}"#);
        assert!(folder.set("lease-default", "3h").is_err());
        let before = std::fs::read(settings::path(&folder.0)).unwrap();
        assert!(folder.set("lease-max", "13h").is_err());
        assert_eq!(std::fs::read(settings::path(&folder.0)).unwrap(), before);
    }

    #[test]
    fn a_file_others_can_change_is_refused_by_every_command_until_the_chmod_the_message_names() {
        let folder = Folder::new("shared-file");
        by_hand(&folder, r#"{"version":1,"settings":{"queue-per-mac":8}}"#);
        let path = settings::path(&folder.0);
        let mode = |mode: u32| {
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(mode))
                .unwrap();
        };
        mode(0o664);
        let before = std::fs::read(&path).unwrap();
        let set = || Config::Set {
            key: "lease-max".into(),
            value: "2h".into(),
        };
        // What somebody else may have written is not taken over by writing it again.
        for command in [set(), Config::Unset("queue-per-mac".into()), Config::Check] {
            let wrong = folder.config(command).unwrap_err();
            assert!(wrong.ends_with("run chmod 600 on it."), "{wrong}");
            assert!(!wrong.contains("config set"), "{wrong}");
        }
        assert_eq!(std::fs::read(&path).unwrap(), before);
        mode(0o600);
        folder.config(Config::Check).unwrap();
        folder.config(set()).unwrap();
    }

    #[test]
    fn a_folder_that_belongs_to_another_user_is_refused_before_anything_is_written() {
        // SAFETY: geteuid has no arguments and cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let root = Settings::for_folder("/");
        let mut out = Vec::new();
        for command in [
            Config::Set {
                key: "queue-per-mac".into(),
                value: "5".into(),
            },
            Config::Unset("queue-per-mac".into()),
        ] {
            let wrong = config_command(&command, &root, &mut out).unwrap_err();
            assert!(wrong.contains("belongs to another user"), "{wrong}");
            assert!(
                wrong.contains("Run this command as the user that runs the hub"),
                "{wrong}"
            );
        }
        assert!(!Path::new("/settings.json").exists());
    }

    #[test]
    fn the_state_folder_is_shown_as_the_folder_in_use_with_where_it_came_from() {
        let folder = Folder::new("where");
        let path = folder.0.to_str().unwrap().to_owned();
        let source = |settings: Settings| {
            let mut out = Vec::new();
            config_command(&Config::Get("state-dir".into()), &settings, &mut out).unwrap();
            let got = String::from_utf8(out).unwrap();
            let mut out = Vec::new();
            config_command(&Config::List { json: true }, &settings, &mut out).unwrap();
            let list: serde_json::Value = serde_json::from_slice(&out).unwrap();
            let row = list["settings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["key"] == "state-dir")
                .unwrap();
            let text = |field: &str| row[field].as_str().unwrap().to_owned();
            (got, text("value"), text("source"))
        };
        let by_option = source(Settings::default().with_option("state-dir", path.clone()));
        assert_eq!(
            by_option,
            (format!("{path}\n"), path.clone(), "option".into())
        );
        let from = path.clone();
        let by_variable = source(
            Settings::default()
                .with_environment(|name| (name == STATE_DIR_VARIABLE).then(|| from.clone())),
        );
        assert_eq!(
            by_variable,
            (format!("{path}\n"), path.clone(), "variable".into())
        );
        let home = std::env::temp_dir();
        let by_default = source(
            Settings::default()
                .with_environment(|name| (name == "HOME").then(|| home.display().to_string())),
        );
        let used = home.join(".local/state/tether-hub").display().to_string();
        assert_eq!(by_default, (format!("{used}\n"), used, "default".into()));
    }

    /// A hub that only says it is well, on a port of its own.
    async fn well_hub() -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut request = [0; 256];
                let _ = stream.read(&mut request).await;
                let _ = stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
            }
        });
        port
    }

    #[tokio::test]
    async fn health_does_not_read_the_file_when_an_option_or_variable_gives_the_address() {
        let port = well_hub().await;
        let folder = Folder::new("health-given");
        // A typo in the file, and one that makes it unreadable, must not make the hub look dead.
        for text in [r#"{"version":1,"settings":{"queue-per-mac":"lots"}}"#, "{"] {
            by_hand(&folder, text);
            let option = folder.settings().with_option("listen", port.to_string());
            let (used, unread) = option.for_health();
            assert!(unread.is_none());
            health_noting(&used, unread).await.unwrap();
            let port = port.to_string();
            let variable = folder
                .settings()
                .with_environment(|name| (name == "TETHER_HUB_LISTEN").then(|| port.clone()));
            let (used, unread) = variable.for_health();
            assert!(unread.is_none());
            health_noting(&used, unread).await.unwrap();
        }
    }

    #[tokio::test]
    async fn health_reads_only_the_listen_address_from_the_file_and_names_the_file_only_when_nobody_answers()
     {
        let port = well_hub().await;
        let folder = Folder::new("health-file");
        // The address is the file's, though another entry of it is wrong.
        by_hand(
            &folder,
            &format!(r#"{{"version":1,"settings":{{"listen":"{port}","queue-per-mac":"lots"}}}}"#),
        );
        let (used, unread) = folder.settings().for_health();
        assert!(unread.is_none());
        health_noting(&used, unread).await.unwrap();
        // A file that cannot be used: the default address is asked, and the file is named only
        // because nothing answers there.
        by_hand(&folder, "{");
        let (used, unread) = folder.settings().for_health();
        assert_eq!(used.listen_address().unwrap().port(), 48640);
        assert!(unread.as_ref().unwrap().contains("settings.json"));
        // Nothing answers on the default port in the test environment's loopback only if it is
        // free; ask a port that is certainly free instead, as the file's reader would be told.
        let free = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = free.local_addr().unwrap().port();
        drop(free);
        let (_, unread) = folder.settings().for_health();
        let wrong = health_noting(
            &folder.settings().with_option("listen", address.to_string()),
            unread,
        )
        .await
        .unwrap_err();
        assert!(wrong.contains("No hub answers"), "{wrong}");
        assert!(wrong.contains("settings file could not be used"), "{wrong}");
    }

    #[test]
    fn access_reads_only_the_public_origin_from_the_file() {
        let folder = Folder::new("access");
        by_hand(
            &folder,
            r#"{"version":1,"settings":{"public-origin":"https://fleet.example.com","queue-per-mac":"lots"}}"#,
        );
        let settings = folder
            .settings()
            .with_file_keys(&["public-origin"])
            .unwrap();
        assert_eq!(
            settings.get("public-origin"),
            Some("https://fleet.example.com")
        );
        assert_eq!(settings.get("queue-per-mac"), None);
        // The file must still be one that can be trusted, and its own value must be good.
        by_hand(&folder, "{");
        assert!(
            folder
                .settings()
                .with_file_keys(&["public-origin"])
                .is_err()
        );
        by_hand(
            &folder,
            r#"{"version":1,"settings":{"public-origin":"nowhere"}}"#,
        );
        assert!(
            folder
                .settings()
                .with_file_keys(&["public-origin"])
                .is_err()
        );
    }
}
