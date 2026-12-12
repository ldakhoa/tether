//! What a command is, and how its arguments are read. Hand-written: the grammar is small, and
//! the same tables print `--help`.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

/// One option a command takes: a flag, or a value with a placeholder name for `--help`.
#[derive(Clone, Copy, Debug)]
pub struct Opt {
    pub long: &'static str,
    pub short: Option<char>,
    pub value: Option<&'static str>,
    pub help: &'static str,
}

impl Opt {
    pub const fn flag(long: &'static str, help: &'static str) -> Self {
        Self {
            long,
            short: None,
            value: None,
            help,
        }
    }

    pub const fn value(long: &'static str, value: &'static str, help: &'static str) -> Self {
        Self {
            long,
            short: None,
            value: Some(value),
            help,
        }
    }

    pub const fn short(mut self, short: char) -> Self {
        self.short = Some(short);
        self
    }
}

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
    Status,
    Connect(Option<String>),
    Disconnect,
    Tunnel(crate::tunnel::Request),
    /// `tether skill`: works on local files and never connects to Tether.
    Skill(crate::skill::Request),
    /// `tether app`: opens or quits Tether without its socket.
    App(crate::app::AppVerb),
    /// `tether mcp`: the server switch and agent setup, without the socket.
    Mcp(crate::app::McpVerb),
    /// `tether headless`: becomes Tether, headless, in this terminal.
    Headless(crate::headless::Request),
    /// `tether serve`: runs the standalone daemon without Tether.app.
    Serve(crate::serve::Request),
    /// `tether hub`: the fleet hub's commands, and the hub with this Mac joined.
    Hub(crate::hub::Request),
    /// `tether remote browser`: opens browser pairing and prints the links for people.
    RemoteBrowser(crate::remote_browser::Request),
    /// `tether simulator run`: a temporary simulator for one command.
    SimulatorRun(crate::simulator_run::Request),
    /// `tether watch`: the live screen in this terminal.
    Watch(crate::watch::Request),
    /// `tether tools`: the list, or one tool in full.
    Tools(Option<String>),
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

#[derive(Default, Debug)]
pub struct Parsed {
    pub positionals: Vec<String>,
    pub connection_url: Option<String>,
    /// Everything after a bare `--`.
    pub rest: Vec<String>,
    values: HashMap<&'static str, Vec<String>>,
    flags: HashSet<&'static str>,
}

impl Parsed {
    /// The last value given for `name`.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.values(name).last().map(String::as_str)
    }

    pub fn values(&self, name: &str) -> &[String] {
        self.values.get(name).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn has(&self, name: &str) -> bool {
        self.flags.contains(name)
    }
}

/// A number, or numbers joined by commas such as a coordinate.
fn looks_like_number(text: &str) -> bool {
    text.split(',').all(|part| part.parse::<f64>().is_ok())
}

/// Reads `args` against `options`. Negative numbers are arguments, not options.
pub fn parse(args: &[String], options: &[&Opt]) -> Result<Parsed, String> {
    let mut parsed = Parsed::default();
    let mut index = 0;
    while index < args.len() {
        let token = &args[index];
        index += 1;
        if token == "--" {
            parsed.rest = args[index..].to_vec();
            break;
        }
        let option = if let Some(long) = token.strip_prefix("--") {
            let (name, attached) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (long, None),
            };
            let option = options
                .iter()
                .find(|o| o.long == name)
                .ok_or_else(|| format!("unknown option --{name}"))?;
            Some((**option, attached))
        } else if token.len() > 1 && token.starts_with('-') && !looks_like_number(token) {
            let mut chars = token[1..].chars();
            let short = chars.next().unwrap_or('-');
            let option = options
                .iter()
                .find(|o| o.short == Some(short))
                .ok_or_else(|| format!("unknown option -{short}"))?;
            let attached = chars.as_str();
            Some((
                **option,
                (!attached.is_empty()).then(|| attached.to_owned()),
            ))
        } else {
            None
        };
        let Some((option, attached)) = option else {
            parsed.positionals.push(token.clone());
            continue;
        };
        match option.value {
            None => {
                if attached.is_some() {
                    return Err(format!("--{} takes no value", option.long));
                }
                parsed.flags.insert(option.long);
            }
            Some(placeholder) => {
                let value = match attached {
                    Some(value) => value,
                    None => {
                        let next = args.get(index).ok_or_else(|| {
                            format!("--{} needs a value: <{placeholder}>", option.long)
                        })?;
                        index += 1;
                        next.clone()
                    }
                };
                parsed.values.entry(option.long).or_default().push(value);
            }
        }
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPTIONS: [Opt; 3] = [
        Opt::value("out", "file", "").short('o'),
        Opt::flag("all", ""),
        Opt::value("x", "x", ""),
    ];

    fn read(args: &[&str]) -> Result<Parsed, String> {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        parse(&args, &OPTIONS.iter().collect::<Vec<_>>())
    }

    #[test]
    fn reads_values_flags_and_positionals() {
        let parsed = read(&["one", "--out", "a.png", "--all", "-ob.png", "two"]).unwrap();
        assert_eq!(parsed.positionals, ["one", "two"]);
        assert_eq!(parsed.value("out"), Some("b.png"));
        assert_eq!(parsed.values("out"), ["a.png", "b.png"]);
        assert!(parsed.has("all"));
    }

    #[test]
    fn equals_form_negative_numbers_and_the_rest() {
        let parsed = read(&["--x=-5", "-3.5", "--", "--all", "-o"]).unwrap();
        assert_eq!(parsed.value("x"), Some("-5"));
        assert_eq!(parsed.positionals, ["-3.5"]);
        assert_eq!(parsed.rest, ["--all", "-o"]);
        assert!(!parsed.has("all"));
    }

    #[test]
    fn a_value_option_takes_the_next_word_even_when_it_looks_like_an_option() {
        let parsed = read(&["--x", "-5"]).unwrap();
        assert_eq!(parsed.value("x"), Some("-5"));
    }

    #[test]
    fn rejects_what_it_does_not_know() {
        assert_eq!(read(&["--nope"]).unwrap_err(), "unknown option --nope");
        assert_eq!(read(&["-q"]).unwrap_err(), "unknown option -q");
        assert_eq!(read(&["--out"]).unwrap_err(), "--out needs a value: <file>");
        assert_eq!(read(&["--all=1"]).unwrap_err(), "--all takes no value");
    }
}
