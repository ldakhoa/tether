//! What `tether serve` and `tether-mcp` pass on. An option this host cannot honour stops it with a
//! sentence that says so, rather than being ignored.
use std::collections::BTreeSet;
use std::path::PathBuf;

use tether_core::tools::Tool;
use tether_core::tools::catalog::parse_allow;
use tether_web_host::DEFAULT_PORT;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub socket: Option<PathBuf>,
    /// The action keys that run without a question
    /// ([`tether_core::host::ApprovalRequest::action_key`]).
    pub allow: BTreeSet<String>,
    pub state_dir: Option<PathBuf>,
    pub json: bool,
    /// Nobody reads this host's terminal.
    pub detached: bool,
    pub web: Web,
}

/// The browser page, as `--web` and the options after it ask for it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Web {
    pub wanted: Wanted,
    /// Print a private link when the host starts.
    pub pair: bool,
    /// The folder with the built page, when it is not the one beside this program.
    pub root: Option<PathBuf>,
    /// Serve only the endpoints, for a page that another web server has.
    pub api_only: bool,
    port: Option<u16>,
    /// Host names a proxy on this computer may use for the page.
    pub hosts: Vec<String>,
}

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub enum Wanted {
    #[default]
    No,
    /// When the page is installed.
    IfInstalled,
    Yes,
}

impl Web {
    pub fn port(&self) -> u16 {
        self.port.unwrap_or(DEFAULT_PORT)
    }
}

const LOCAL_ONLY: &str = "On Linux the browser page is reachable from this computer only. Forward its port with ssh -L, or use --tunnel, or --allow-host with a proxy of your own.";

impl Options {
    pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut options = Self::default();
        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            let mut value = || {
                arguments
                    .next()
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| format!("{argument} needs a value."))
            };
            match argument.as_str() {
                "--socket" => options.socket = Some(value()?.into()),
                "--state-dir" => options.state_dir = Some(value()?.into()),
                "--allow" => options.allow = allowed(&value()?)?,
                "--json" => options.json = true,
                "--detached" => options.detached = true,
                // This host has no real devices to leave out.
                "--no-real-devices" => {}
                "--session-web-if-available" => {
                    options.web.pair = true;
                    if options.web.wanted == Wanted::No {
                        options.web.wanted = Wanted::IfInstalled;
                    }
                }
                "--web" => options.web.wanted = Wanted::Yes,
                "--session-pair" => options.web.pair = true,
                "--web-port" => {
                    let text = value()?;
                    let port = text.parse().map_err(|_| {
                        format!("--web-port must be a number from 0 to 65535, not {text}.")
                    })?;
                    options.web.port = Some(port);
                }
                "--web-root" => options.web.root = Some(value()?.into()),
                "--web-api-only" => options.web.api_only = true,
                "--allow-host" => {
                    let names = value()?;
                    let names = names.split(',').map(str::trim);
                    options
                        .web
                        .hosts
                        .extend(names.filter(|name| !name.is_empty()).map(str::to_owned));
                }
                "--network" | "--tailscale" => return Err(LOCAL_ONLY.into()),
                "--demo" => {
                    return Err("The demo devices are not available on Linux yet.".into());
                }
                "--real-devices" => {
                    return Err("Real devices are not available on Linux yet.".into());
                }
                "--hub" => {
                    return Err(
                        "This host does not join a fleet. Use tether-fleet join on Linux.".into(),
                    );
                }
                other => return Err(format!("{other} is not available on Linux yet.")),
            }
        }
        if options.web.api_only && options.web.root.is_some() {
            return Err("--web-api-only serves no page, so it does not go with --web-root.".into());
        }
        Ok(options)
    }
}

/// Reads `all`, or the action keys `tether serve` made of its own `--allow`. Those are taken as they
/// are: `write_app_file` without its key for `source` means that `source` still asks.
fn allowed(text: &str) -> Result<BTreeSet<String>, String> {
    if text == "all" {
        let keys = parse_allow(text)?.names();
        return Ok(keys.split(',').map(str::to_owned).collect());
    }
    text.split(',')
        .map(|key| {
            let own_key = Tool::ALL.iter().any(|tool| tool.action_key(true) == key);
            if !own_key {
                parse_allow(key)?;
            }
            Ok(key.to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Result<Options, String> {
        Options::parse(arguments.iter().map(|text| (*text).to_owned()))
    }

    #[test]
    fn takes_what_the_command_and_the_agent_helper_pass() {
        let served = parse(&[
            "--socket",
            "/tmp/t/mcp.sock",
            "--allow",
            "install_app,write_app_file,write_app_file:source",
            "--session-web-if-available",
            "--json",
        ])
        .unwrap();
        assert_eq!(served.socket, Some("/tmp/t/mcp.sock".into()));
        assert!(served.json);
        assert_eq!(
            Vec::from_iter(served.allow),
            ["install_app", "write_app_file", "write_app_file:source"]
        );
        assert_eq!(served.web.wanted, Wanted::IfInstalled);
        assert!(served.web.pair);
        assert_eq!(served.web.port(), DEFAULT_PORT);

        let helper = parse(&["--detached", "--socket", "/tmp/t/mcp.sock"]).unwrap();
        assert!(helper.detached);
        assert_eq!(helper.web, Web::default());
    }

    #[test]
    fn takes_the_options_of_the_browser_page() {
        let web = parse(&[
            "--web",
            "--session-pair",
            "--web-port",
            "0",
            "--web-root",
            "/opt/tether/web",
            "--allow-host",
            "phones.example.com, lab.example.com",
        ])
        .unwrap()
        .web;
        assert_eq!(web.wanted, Wanted::Yes);
        assert!(web.pair && !web.api_only);
        assert_eq!(web.port(), 0);
        assert_eq!(web.root, Some("/opt/tether/web".into()));
        assert_eq!(web.hosts, ["phones.example.com", "lab.example.com"]);
        assert!(parse(&["--web", "--web-api-only"]).unwrap().web.api_only);
    }

    #[test]
    fn all_leaves_out_what_the_command_leaves_out() {
        let all = parse_allow("all").unwrap().names();
        for text in ["all", all.as_str()] {
            let allow = parse(&["--allow", text]).unwrap().allow;
            assert!(allow.contains("install_app") && allow.contains("write_app_file"));
            assert!(!allow.contains("write_app_file:source"));
            assert!(!allow.contains("evaluate_webview_js"));
        }
    }

    #[test]
    fn refuses_what_it_cannot_do() {
        for (arguments, words) in [
            (&["--web", "--network"][..], "ssh -L"),
            (&["--web", "--tailscale"], "ssh -L"),
            (&["--web-port", "70000"], "0 to 65535"),
            (
                &["--web", "--web-api-only", "--web-root", "/w"],
                "--web-root",
            ),
            (&["--demo"], "demo"),
            (&["--real-devices"], "Real devices"),
            (&["--hub", "https://fleet.example.com"], "tether-fleet join"),
            (&["--run-goal"], "--run-goal"),
            (&["--socket"], "needs a value"),
            (&["--allow", "no_such_tool"], "unknown tool"),
        ] {
            let message = parse(arguments).unwrap_err();
            assert!(message.contains(words), "{message}");
        }
    }
}
