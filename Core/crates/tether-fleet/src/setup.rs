pub mod agent;
mod android;
mod edit;
mod shell;

use std::io::{self, BufRead, Write};
use std::path::Path;
use std::process::Command;

use tether_fleet_client::session::exit;

use crate::android::Sdk;
use crate::doctor::{Check, Status};
use crate::{ios, network, probe};

const HELP: &str = "Usage: tether-fleet setup [ios|android]
       tether-fleet setup agent <client>   connect a coding agent; see setup agent --help
Prepare local host tools without booting devices. Review each step at a local terminal.
Default: iOS on a Mac, plus Android if adb is installed or you request it.
Redirected input or output only lists outstanding steps. Use doctor for a JSON report.
Network setup can interrupt connections and requires local macOS approval.";

fn yes(input: &mut impl BufRead) -> bool {
    let mut line = String::new();
    input.read_line(&mut line).is_ok()
        && line.ends_with('\n')
        && matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

fn confirm(prompt: &str) -> bool {
    if !network::local_terminal() {
        return false;
    }
    print!("{prompt} [y/N] ");
    io::stdout().flush().is_ok() && yes(&mut io::stdin().lock())
}

fn offer(command: &mut Command) -> bool {
    if !network::local_terminal() {
        return false;
    }
    print!("  {:?}", command.get_program());
    for argument in command.get_args() {
        print!(" {argument:?}");
    }
    println!();
    if !confirm("Run this command?") {
        return false;
    }
    if command.status().is_ok_and(|status| status.success()) {
        return true;
    }
    eprintln!("The command did not complete successfully. Check the messages and retry setup.");
    false
}

fn missing(checks: &[Check], key: &str) -> bool {
    checks
        .iter()
        .any(|check| check.id == key && check.status != Status::Ok)
}

fn xcode_step(key: &str) -> Option<(&'static str, &'static [&'static str])> {
    match key {
        "xcode"
            if Path::new("/Applications/Xcode.app/Contents/Developer/usr/bin/xcodebuild")
                .is_file() =>
        {
            Some((
                "/usr/bin/sudo",
                &[
                    "/usr/bin/xcode-select",
                    "--switch",
                    "/Applications/Xcode.app/Contents/Developer",
                ],
            ))
        }
        "xcode" => Some((
            "/usr/bin/open",
            &["macappstore://itunes.apple.com/app/id497799835"],
        )),
        "first_launch" => Some(("/usr/bin/open", &["-a", "Xcode"])),
        "runtime" => Some(("/usr/bin/xcodebuild", &["-downloadPlatform", "iOS"])),
        _ => None,
    }
}

fn setup_ios() -> Result<i32, String> {
    if !cfg!(target_os = "macos") {
        println!("Run setup ios on the Mac that hosts the simulators.");
        return Ok(exit::FAILED);
    }
    let mut checks = ios::tools();
    let mut attempted = Vec::new();
    while let Some((program, args)) = ["xcode", "first_launch", "runtime"]
        .into_iter()
        .find(|key| missing(&checks, key))
        .and_then(xcode_step)
    {
        if attempted.contains(&(program, args)) {
            break;
        }
        attempted.push((program, args));
        if !network::local_terminal() {
            println!("Next: {program} {}", args.join(" "));
            break;
        }
        if program.ends_with("sudo") {
            println!(
                "This changes the system developer directory and requires administrator approval."
            );
        }
        if !offer(probe::command(program).args(args)) {
            break;
        }
        if program.ends_with("open")
            && !confirm("Finish installation and license review in Xcode. Check again now?")
        {
            break;
        }
        checks = ios::tools();
    }
    for check in &checks {
        println!("{}", check.message);
    }
    let mut complete = !checks.iter().any(|check| check.status == Status::Fail);
    println!(
        "To capture simulator audio, enable sound in a session and approve the macOS prompt on the host."
    );
    let filter = network::check();
    println!("{}", filter.message);
    if filter.status != Status::Ok {
        println!(
            "For offline tests: install the signed Tether Network app and run tether-fleet migrate net-filter at this Mac."
        );
        if !network::local_terminal() {
            return Ok(exit::FAILED);
        }
        let code = network::setup()?;
        if code != exit::OK {
            return Ok(code);
        }
        complete &= network::check().status == Status::Ok;
    }
    Ok(if complete { exit::OK } else { exit::FAILED })
}

pub fn run(args: &[String]) -> Result<i32, String> {
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    let target = match words.as_slice() {
        ["setup", "--help" | "-h"] => {
            print!(
                "{HELP}\n\nOptions of setup agent:\n{}",
                agent::options_help()
            );
            return Ok(exit::OK);
        }
        ["setup", "ios" | "android", "--help" | "-h"] => {
            println!("{HELP}");
            return Ok(exit::OK);
        }
        ["setup"] => None,
        ["setup", platform @ ("ios" | "android")] => Some(*platform),
        _ => return Err(HELP.into()),
    };
    if network::remote_shell() {
        return Err("setup requires a local terminal, not SSH".into());
    }
    if !network::local_terminal() {
        println!("Read-only setup: use a local terminal to make changes.");
    }
    let ios = target.map_or(cfg!(target_os = "macos"), |name| name == "ios");
    let android = target.map_or_else(
        || Sdk::locate().has("platform-tools/adb") || confirm("No SDK adb found. Set up Android?"),
        |name| name == "android",
    );
    let mut code = if ios { setup_ios()? } else { exit::OK };
    if android && !android::setup() && code == exit::OK {
        code = exit::FAILED;
    }
    if !ios && !android {
        println!(
            "No target detected. Use tether-fleet setup android to prepare the SDK. For a hub alone, use tether-fleet doctor hub."
        );
        code = exit::FAILED;
    }
    if code == exit::OK {
        println!("SETUP COMPLETE");
    } else {
        println!("SETUP INCOMPLETE");
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_requires_an_explicit_affirmative_line_for_each_step() {
        let mut input = &b"\nno\nyes please\nY\n Yes \r\ny"[..];
        for expected in [false, false, false, true, true, false, false] {
            assert_eq!(yes(&mut input), expected);
        }
    }

    #[test]
    fn no_command_to_automatically_accept_licenses_or_replace_devices() {
        assert_eq!(
            xcode_step("first_launch"),
            Some(("/usr/bin/open", &["-a", "Xcode"][..]))
        );
        for key in ["simulator", "simctl", "net_filter", "service_tiers"] {
            assert!(xcode_step(key).is_none());
        }
    }
}
