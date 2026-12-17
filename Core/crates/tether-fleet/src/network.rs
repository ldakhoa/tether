use std::io::IsTerminal;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use tether_fleet_client::session::exit;

use crate::doctor::{Check, Status};
use crate::probe;

const HELP: &str = "Usage: tether-fleet migrate net-filter [--ignore-running-devices]

These commands use Tether Network in Applications on this Mac, never the hub.
Setup and upgrades require confirmation at the Mac and can disrupt connections.
--ignore-running-devices bypasses only the check for running devices and servers.";

fn arguments(words: &[&str]) -> Result<&'static [&'static str], String> {
    match words {
        ["migrate", "net-filter"] => Ok(&["--install"]),
        ["migrate", "net-filter", "--ignore-running-devices"] => {
            Ok(&["--install", "--ignore-running-devices"])
        }
        _ => Err(HELP.into()),
    }
}

pub fn run(args: &[String]) -> Result<i32, String> {
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    if matches!(
        words.as_slice(),
        [_, "--help" | "-h"] | [_, _, "--help" | "-h"]
    ) {
        println!("{HELP}");
        return Ok(exit::OK);
    }
    install(arguments(&words)?)
}

pub fn setup() -> Result<i32, String> {
    install(&["--install"])
}

fn install(flags: &[&str]) -> Result<i32, String> {
    if !local_terminal() {
        return Err("network setup requires a local terminal on the simulator Mac".into());
    }
    let mut command = match manager() {
        Ok(command) => command,
        Err(message) => {
            eprintln!("{message}");
            return Ok(exit::FAILED);
        }
    };
    Ok(command
        .args(flags)
        .status()
        .ok()
        .and_then(|status| status.code())
        .unwrap_or(exit::FAILED))
}

pub fn local_terminal() -> bool {
    std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && !remote_shell()
        && std::env::var_os("CI").is_none()
}

pub fn remote_shell() -> bool {
    ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
        .iter()
        .any(|key| std::env::var_os(key).is_some())
}

fn manager() -> Result<Command, &'static str> {
    if !cfg!(target_os = "macos") {
        return Err("Run the network filter check on the Mac that hosts the simulators.");
    }
    let bundle = Path::new("/Applications/Tether Network.app");
    let manager = bundle.join("Contents/MacOS/TetherNetwork");
    if !manager.is_file() {
        return Err(
            "Tether Network is missing from Applications. Check Network Extensions before reinstalling.",
        );
    }
    let requirement = "=anchor apple generic and identifier \"dev.tether.Tether.Network\" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists";
    let verified = probe::read(
        Command::new("/usr/bin/codesign")
            .env_clear()
            .args(["--verify", "--strict", "-R", requirement])
            .arg(&manager),
        Duration::from_secs(10),
        4096,
    );
    if !matches!(verified, Some((true, _))) {
        return Err("Cannot verify the Developer ID signature of Tether Network. Nothing was run.");
    }
    Ok(probe::command(manager))
}

fn status(success: bool, output: &str) -> Option<Check> {
    let mut lines = output.lines();
    let state = lines.next()?.strip_prefix("Network filter: ")?;
    let fields = state.split(", ").collect::<Vec<_>>();
    if !matches!(
        fields.as_slice(),
        [
            "approved" | "disabled" | "not installed" | "approval needed" | "pending removal",
            "enabled" | "off",
            "responding" | "not confirmed"
        ]
    ) {
        return None;
    }
    let versions = lines.next()?.strip_prefix("Network filter version: app ")?;
    let (app, extensions) = versions.split_once(", extension ")?;
    let valid = |version: &str| {
        !version.is_empty()
            && version.len() <= 32
            && version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    };
    if lines.next().is_some()
        || !valid(app)
        || (extensions != "none" && !extensions.split(", ").all(valid))
    {
        return None;
    }
    let ready = success && state == "approved, enabled, responding" && app == extensions;
    let message = format!("Network filter: {state}. App {app}, extension {extensions}.");
    Some(Check::required(
        "net_filter",
        ready,
        &message,
        &format!(
            "{message} Check Network Extensions and run tether-fleet migrate net-filter locally."
        ),
    ))
}

pub fn check() -> Check {
    let mut command = match manager() {
        Ok(command) => command,
        Err(error) => return Check::new("net_filter", Status::Fail, error),
    };
    probe::read(command.arg("--status"), Duration::from_secs(55), 4096)
        .and_then(|(success, output)| status(success, &output))
        .unwrap_or_else(|| {
            Check::new(
                "net_filter",
                Status::Fail,
                "Could not confirm Tether Network status. Check Network Extensions on this Mac.",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_explicit_upgrade_can_skip_the_device_check() {
        assert_eq!(
            arguments(&["migrate", "net-filter"]).unwrap(),
            ["--install"]
        );
        let skip = "--ignore-running-devices";
        assert_eq!(
            arguments(&["migrate", "net-filter", skip]).unwrap(),
            ["--install", skip]
        );
        for invalid in [
            &["doctor", "ios", skip][..],
            &["setup", "ios", skip],
            &["migrate", "net-filter", skip, skip],
            &["migrate", "net-filter", "--off"],
            &["--hub", "https://example.com", "setup", "ios"],
            &["setup", "ios", "--json"],
            &["setup", "android"],
        ] {
            assert!(arguments(invalid).is_err());
        }
    }

    #[test]
    fn only_matching_versions_and_live_approval_can_pass_the_network_check() {
        let ready = "Network filter: approved, enabled, responding\nNetwork filter version: app 10.2, extension 10.2\n";
        assert_eq!(status(true, ready).unwrap().status, Status::Ok);
        assert_eq!(status(false, ready).unwrap().status, Status::Fail);
        for output in [
            ready.replace("extension 10.2", "extension 9, 10.2"),
            ready.replace("extension 10.2", "extension none"),
            ready.replace("responding", "not confirmed"),
            ready.replace("approved", "approval needed"),
        ] {
            assert_eq!(status(true, &output).unwrap().status, Status::Fail);
        }
        assert!(status(true, &ready.replace("10.2", "private-response")).is_none());
        assert!(status(true, &format!("{ready}unexpected")).is_none());
    }
}
