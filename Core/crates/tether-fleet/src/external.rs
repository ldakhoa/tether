use std::time::Duration;

use crate::{android::Sdk, probe};
use serde_json::Value;
use tether_fleet_client::spec::Opt;

pub const OPTIONS: &[Opt] = &[
    Opt::value(
        "platform",
        "ios|android",
        "Choose a free booted simulator or emulator.",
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
pub fn devices(android: bool) -> Result<Vec<(String, String)>, String> {
    if android {
        let sdk = Sdk::locate()
            .root
            .ok_or("Set ANDROID_HOME to the local SDK.")?;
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
        let (_, json) = probe::read(
            command.args(["simctl", "list", "devices", "booted", "--json"]),
            Duration::from_secs(12),
            8 * 1024 * 1024,
        )
        .filter(|(ok, _)| *ok)
        .ok_or("Cannot list booted simulators with simctl.")?;
        simulators(&json)
    }
}

fn simulators(text: &str) -> Result<Vec<(String, String)>, String> {
    let data: Value = serde_json::from_str(text).map_err(|_| "Invalid simctl JSON.")?;
    let runtimes = data["devices"]
        .as_object()
        .ok_or("Missing simctl devices.")?;
    Ok(runtimes
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .filter(|row| row["state"] == "Booted" && row["isAvailable"] != false)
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
    fn simulators_require_a_booted_available_uuid() {
        let id = "00000000-0000-4000-8000-00000000a001";
        let text = serde_json::json!({"devices":{"iOS":[
            {"state":"Shutdown","udid":id},
            {"state":"Booted","udid":id,"isAvailable":false},
            {"state":"Booted","udid":"--help"},
            {"state":"Booted","udid":id}]}})
        .to_string();
        assert_eq!(simulators(&text).unwrap(), [(id.to_owned(), id.to_owned())]);
        assert!(simulators("{}").is_err());
    }
}
