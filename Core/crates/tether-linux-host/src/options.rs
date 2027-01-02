//! What `tether serve` and `tether-mcp` pass on. An option this host cannot honour stops it with a
//! sentence that says so, rather than being ignored.
use std::collections::BTreeSet;
use std::path::PathBuf;

use tether_core::tools::Tool;
use tether_core::tools::catalog::parse_allow;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub socket: Option<PathBuf>,
    /// The action keys that run without a question
    /// ([`tether_core::host::ApprovalRequest::action_key`]).
    pub allow: BTreeSet<String>,
    pub state_dir: Option<PathBuf>,
    pub json: bool,
    pub android_only: bool,
    pub check_android: bool,
    pub web_port: Option<u16>,
    pub slots: Vec<crate::android::Slot>,
}

const NO_PAGE: &str = "The packaged Linux page requires tether serve --android-only with --port on localhost. Otherwise use --no-web.";

impl Options {
    pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut options = Self::default();
        let mut arguments = arguments.into_iter();
        let mut page = false;
        while let Some(argument) = arguments.next() {
            let mut value = || {
                arguments
                    .next()
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| format!("{argument} needs a value."))
            };
            match argument.as_str() {
                "--check-android" => options.check_android = true,
                "--android-only" => options.android_only = true,
                "--boot-avd" => {
                    let slot = crate::android::Slot::parse(&value()?)?;
                    if options.slots.iter().any(|s| s.name == slot.name) {
                        return Err("Give each Android slot once.".into());
                    }
                    options.slots.push(slot);
                }
                "--socket" => options.socket = Some(value()?.into()),
                "--state-dir" => options.state_dir = Some(value()?.into()),
                "--allow" => options.allow = allowed(&value()?)?,
                "--json" => options.json = true,
                // A Linux page requires an explicit loopback port.
                "--detached" | "--no-real-devices" | "--session-web-if-available" => {}
                "--web" | "--session-pair" => page = true,
                "--web-port" => options.web_port = Some(value()?.parse().map_err(|_| NO_PAGE)?),
                "--web-root" | "--web-api-only" | "--network" | "--tailscale" | "--allow-host" => {
                    return Err(NO_PAGE.into());
                }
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
        if (page || options.web_port.is_some())
            && (!options.android_only || options.web_port.is_none())
        {
            return Err(NO_PAGE.into());
        }
        if options.android_only && options.slots.is_empty() && !options.check_android {
            return Err("Select a private emulator with --boot-avd left=phone@android-35.".into());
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
        assert!(parse(&["--detached", "--socket", "/tmp/t/mcp.sock"]).is_ok());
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
            (&["--web", "--session-pair"][..], "--no-web"),
            (&["--android-only"], "--boot-avd"),
            (&["--boot-avd", "a=tablet", "--boot-avd", "a=phone"], "once"),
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
