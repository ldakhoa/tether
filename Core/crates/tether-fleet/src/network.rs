use std::io::IsTerminal;
use tether_fleet_client::session::exit;

const HELP: &str = "Usage: tether-fleet doctor ios
       tether-fleet setup ios
       tether-fleet migrate net-filter [--ignore-running-devices]

These commands use Tether Network in Applications on this Mac, never the hub.
Setup and upgrades require confirmation at the Mac and can disrupt connections.
--ignore-running-devices bypasses only the check for running devices and servers.";

fn arguments(words: &[&str]) -> Result<&'static [&'static str], String> {
    match words {
        ["doctor", "ios"] => Ok(&["--status"]),
        ["setup", "ios"] | ["migrate", "net-filter"] => Ok(&["--install"]),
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
    let flags = arguments(&words)?;
    if flags.contains(&"--install")
        && (!std::io::stdin().is_terminal()
            || ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
                .iter()
                .any(|key| std::env::var_os(key).is_some()))
    {
        return Err("network setup requires a local terminal on the simulator Mac".into());
    }
    Ok(invoke(flags))
}

#[cfg(not(target_os = "macos"))]
fn invoke(_: &[&str]) -> i32 {
    eprintln!("Run this command on the Mac that hosts the simulators.");
    exit::FAILED
}

#[cfg(target_os = "macos")]
fn invoke(flags: &[&str]) -> i32 {
    use std::path::Path;
    use std::process::Command;

    let bundle = Path::new("/Applications/Tether Network.app");
    let manager = bundle.join("Contents/MacOS/TetherNetwork");
    if !manager.is_file() {
        eprintln!("Network filter: Tether Network is missing from Applications.");
        eprintln!("Network filter version: unknown. Check Network Extensions before reinstalling.");
        return exit::FAILED;
    }
    let requirement = "=anchor apple generic and identifier \"dev.tether.Tether.Network\" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists";
    let verified = Command::new("/usr/bin/codesign")
        .env_clear()
        .args(["--verify", "--strict", "-R", requirement])
        .arg(&manager)
        .status();
    if !verified.is_ok_and(|status| status.success()) {
        eprintln!("Cannot verify the Developer ID signature of Tether Network. Nothing was run.");
        return exit::FAILED;
    }
    let mut command = Command::new(manager);
    command.env_clear().env("PATH", "/usr/bin:/bin");
    for key in ["HOME", "USER", "LOGNAME", "TMPDIR", "TERM", "LANG"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    match command.args(flags).status() {
        Ok(status) => status.code().unwrap_or(exit::FAILED),
        Err(error) => {
            eprintln!("Cannot run Tether Network: {error}");
            exit::FAILED
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_explicit_upgrade_can_skip_the_device_check() {
        assert_eq!(arguments(&["doctor", "ios"]).unwrap(), ["--status"]);
        assert_eq!(arguments(&["setup", "ios"]).unwrap(), ["--install"]);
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
}
