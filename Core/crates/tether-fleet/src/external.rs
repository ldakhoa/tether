use std::time::Duration;

use crate::{android::Sdk, probe};
use serde_json::Value;
use tether_fleet_client::spec::Opt;

pub const OPTIONS: &[Opt] = &[
    Opt::value(
        "platform",
        "ios|android",
        "Choose a free simulator or emulator, preferring a booted device.",
    ),
    Opt::value(
        "command-timeout",
        "seconds",
        "Stop the foreground command after 1 to 86400 seconds (default 3600).",
    ),
    Opt::flag(
        "timings",
        "Print local device grant and boot timings to stderr as JSON.",
    ),
    Opt::value("mac", "name", "Fleet name of the local Mac."),
    Opt::value("device", "name", "Exact Fleet device name."),
    Opt::value(
        "junit",
        "file",
        "Publish a new JUnit file written by the command.",
    ),
    Opt::flag(
        "share-messages",
        "Include JUnit failure and error message attributes.",
    ),
];

/// Fleet identity and driver address. Only the latter goes into the command environment.
pub fn devices(android: bool, shutdown: bool) -> Result<Vec<(String, String)>, String> {
    if android {
        let tools = Sdk::locate();
        if shutdown {
            if !tools.has("platform-tools/adb") {
                return Err("Install Android platform-tools before starting an emulator.".into());
            }
            let folder = tools
                .avds
                .ok_or("Set ANDROID_AVD_HOME to the local AVD folder.")?;
            return configured(&folder);
        }
        let sdk = tools.root.ok_or("Set ANDROID_HOME to the local SDK.")?;
        let adb = |args: &[&str]| {
            let (ok, output) = probe::read(
                probe::command(sdk.join("platform-tools/adb")).args(args),
                Duration::from_secs(5),
                1024 * 1024,
            )?;
            ok.then_some(output)
        };
        let listing = adb(&["devices"]).ok_or("Cannot list local adb devices.")?;
        emulators(&listing, |serial| {
            adb(&["-s", serial, "emu", "avd", "name"])
        })
    } else {
        let mut command = probe::command("/usr/bin/xcrun");
        if let Some(path) = std::env::var_os("DEVELOPER_DIR") {
            command.env("DEVELOPER_DIR", path);
        }
        let set = std::env::var_os("TETHER_SIM_DEVICE_SET");
        simulator_inventory(&mut command, set.as_deref().map(std::path::Path::new))?;
        // A newly booted CoreSimulator set may still be busy servicing
        // launch requests. Bound one read, then require the exact native
        // identity and a fresh lease proof before dispatch as usual.
        let limit = if shutdown { 12 } else { 60 };
        read_simulators(&mut command, shutdown, Duration::from_secs(limit))
    }
}

fn read_simulators(
    command: &mut std::process::Command,
    shutdown: bool,
    limit: Duration,
) -> Result<Vec<(String, String)>, String> {
    let start = std::time::Instant::now();
    match probe::read(command, limit, 8 * 1024 * 1024) {
        Some((true, json)) => simulators(&json, shutdown),
        Some((false, _)) => Err("Cannot list available simulators with simctl.".into()),
        None if start.elapsed() >= limit => Err("Simulator inventory deadline exceeded.".into()),
        None => Err("Cannot read simulator inventory.".into()),
    }
}

// An AVD has no adb serial until the emulator starts. Re-read adb after boot.
fn configured(folder: &std::path::Path) -> Result<Vec<(String, String)>, String> {
    let entries =
        std::fs::read_dir(folder).map_err(|_| "Cannot list local Android virtual devices.")?;
    Ok(entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|file| {
            file.extension().is_some_and(|ext| ext == "ini") && crate::android::avd_config(file)
        })
        .filter_map(|file| Some((file.file_stem()?.to_str()?.to_owned(), String::new())))
        .collect())
}

fn simulator_inventory(
    command: &mut std::process::Command,
    set: Option<&std::path::Path>,
) -> Result<(), String> {
    command.arg("simctl");
    if let Some(path) = set.filter(|p| !p.as_os_str().is_empty()) {
        if !path.is_absolute() || !path.is_dir() {
            return Err("TETHER_SIM_DEVICE_SET must name an existing absolute directory.".into());
        }
        command.arg("--set").arg(path);
    }
    command.args(["list", "devices", "available", "--json"]);
    Ok(())
}

fn simulators(text: &str, shutdown: bool) -> Result<Vec<(String, String)>, String> {
    let state = if shutdown { "Shutdown" } else { "Booted" };
    let data: Value = serde_json::from_str(text).map_err(|_| "Invalid simctl JSON.")?;
    let runtimes = data["devices"]
        .as_object()
        .ok_or("Missing simctl devices.")?;
    Ok(runtimes
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .filter(|row| row["state"] == state && row["isAvailable"] != false)
        .filter_map(|row| row["udid"].as_str())
        .filter(|id| {
            id.len() == 36
                && id.bytes().enumerate().all(|(n, c)| {
                    if matches!(n, 8 | 13 | 18 | 23) {
                        c == b'-'
                    } else {
                        c.is_ascii_hexdigit()
                    }
                })
        })
        .map(|id| (id.to_owned(), id.to_owned()))
        .collect())
}

fn emulators(
    list: &str,
    mut name: impl FnMut(&str) -> Option<String>,
) -> Result<Vec<(String, String)>, String> {
    let mut devices = Vec::new();
    for line in list.lines() {
        let mut fields = line.split_whitespace();
        let Some(serial) = fields.next() else {
            continue;
        };
        if !serial.strip_prefix("emulator-").is_some_and(|port| {
            port.bytes().all(|c| c.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|n| n > 0)
        }) {
            continue;
        }
        if fields.next() != Some("device") {
            continue;
        }
        let output = name(serial).ok_or("Cannot check the AVD name of a running emulator.")?;
        let lines = output.lines().collect::<Vec<_>>();
        let [avd, "OK"] = lines.as_slice() else {
            return Err("Unexpected adb emulator name response.".into());
        };
        if avd.is_empty() || avd.chars().any(char::is_control) {
            return Err("Invalid AVD name.".into());
        }
        devices.push(((*avd).to_owned(), serial.to_owned()));
    }
    Ok(devices)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inventory_errors_do_not_expose_output_or_retry() {
        let root = tempfile::tempdir().unwrap();
        let mut command = probe::command("/bin/sh");
        command
            .current_dir(root.path())
            .args(["-c", "echo started >> attempts; exec /bin/sleep 10"]);
        assert_eq!(
            read_simulators(&mut command, false, Duration::from_millis(500)),
            Err("Simulator inventory deadline exceeded.".into())
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("attempts")).unwrap(),
            "started\n"
        );
        let mut failed = probe::command("/bin/sh");
        failed.args(["-c", "echo private; exit 1"]);
        assert_eq!(
            read_simulators(&mut failed, false, Duration::from_secs(2)),
            Err("Cannot list available simulators with simctl.".into())
        );
        let mut malformed = probe::command("/bin/echo");
        malformed.arg("private");
        assert_eq!(
            read_simulators(&mut malformed, false, Duration::from_secs(2)),
            Err("Invalid simctl JSON.".into())
        );
    }

    #[test]
    fn explicit_simulator_sets_do_not_fall_back_to_the_default() {
        let root = tempfile::tempdir().unwrap();
        let set = root.path().join("Fleet devices");
        let mut command = std::process::Command::new("xcrun");
        assert!(simulator_inventory(&mut command, Some(&set)).is_err());
        assert!(simulator_inventory(&mut command, Some(std::path::Path::new("."))).is_err());
        std::fs::create_dir(&set).unwrap();
        let mut command = std::process::Command::new("xcrun");
        simulator_inventory(&mut command, Some(&set)).unwrap();
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "simctl",
                "--set",
                set.to_str().unwrap(),
                "list",
                "devices",
                "available",
                "--json"
            ]
        );
        let mut command = std::process::Command::new("xcrun");
        simulator_inventory(&mut command, None).unwrap();
        assert_eq!(command.get_args().nth(1).unwrap(), "list");
    }

    #[test]
    fn only_online_local_emulators_reach_the_console() {
        let rows = "List of devices attached\nserial device\nemulator-5554 offline\nlocalhost:5555 device\nemulator-invalid device\nemulator-5556 device\n";
        let list = emulators(rows, |serial| {
            assert_eq!(serial, "emulator-5556");
            Some("Pixel_API_35\r\nOK\r\n".into())
        })
        .unwrap();
        assert_eq!(
            list,
            [("Pixel_API_35".to_owned(), "emulator-5556".to_owned())]
        );
        for invalid in ["Pixel\n", "Pixel\nKO\n", "Pixel\nOK\nextra", "\nOK\n"] {
            assert!(emulators(rows, |_| Some(invalid.into())).is_err());
        }
    }
    #[test]
    fn simulators_require_the_requested_state_and_an_available_uuid() {
        let id = "00000000-0000-4000-8000-00000000a001";
        let text = serde_json::json!({"devices":{"iOS":[
            {"state":"Shutdown","udid":"00000000-0000-4000-8000-00000000a002"},
            {"state":"Booted","udid":id,"isAvailable":false},
            {"state":"Booted","udid":"--help"},
            {"state":"Booted","udid":id}]}})
        .to_string();
        assert_eq!(
            simulators(&text, false).unwrap(),
            [(id.to_owned(), id.to_owned())]
        );
        assert!(simulators("{}", false).is_err());
        assert_eq!(
            simulators(&text, true).unwrap()[0].0,
            "00000000-0000-4000-8000-00000000a002"
        );
    }
}
