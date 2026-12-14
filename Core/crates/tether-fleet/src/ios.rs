use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::doctor::{Check, Status};
use crate::{network, probe};

fn run(program: &str, args: &[&str]) -> Option<String> {
    let (success, output) = probe::read(
        probe::command(program).args(args),
        Duration::from_secs(15),
        8 * 1024 * 1024,
    )?;
    success.then_some(output)
}

fn supports_tiers(version: &str) -> bool {
    let mut parts = version.split('.');
    let Some(major) = parts.next().and_then(|part| part.parse::<u32>().ok()) else {
        return false;
    };
    let Ok(minor) = parts.next().unwrap_or("0").parse::<u32>() else {
        return false;
    };
    (major, minor) >= (18, 5)
}

fn inventory(output: &str) -> Option<Vec<Check>> {
    let data: Value = serde_json::from_str(output).ok()?;
    let runtimes = data["runtimes"].as_array()?;
    let devices = data["devices"].as_object()?;
    let mut installed = false;
    let mut available = false;
    let mut tiers = false;
    for runtime in runtimes {
        let id = runtime["identifier"].as_str()?;
        if !id.starts_with("com.apple.CoreSimulator.SimRuntime.iOS-")
            || !runtime["isAvailable"].as_bool()?
        {
            continue;
        }
        installed = true;
        tiers |= supports_tiers(runtime["version"].as_str()?);
        if let Some(group) = devices.get(id) {
            available |= group
                .as_array()?
                .iter()
                .any(|device| device["isAvailable"] == true);
        }
    }
    Some(vec![
        Check::required(
            "runtime",
            installed,
            "Found an available iOS runtime.",
            "Download an iOS runtime in Xcode Settings → Components.",
        ),
        Check::optional(
            "simulator",
            available,
            "Found an available iOS simulator.",
            "Create an iOS simulator in Xcode → Window → Devices and Simulators.",
        ),
        Check::optional(
            "service_tiers",
            tiers,
            "An iOS runtime supports lean and slim boots.",
            "Lean and slim boots require an iOS runtime of 18.5 or newer.",
        ),
    ])
}

pub fn tools() -> Vec<Check> {
    let selected = run("/usr/bin/xcode-select", &["--print-path"]).is_some_and(|path| {
        let developer = Path::new(path.trim());
        developer.is_absolute() && developer.join("usr/bin/xcodebuild").is_file()
    });
    let mut checks = vec![Check::required(
        "xcode",
        selected,
        "Full Xcode is selected.",
        "Install Xcode and select its developer directory with xcode-select.",
    )];
    if !selected {
        return checks;
    }
    let initialized = run("/usr/bin/xcodebuild", &["-checkFirstLaunchStatus"]).is_some();
    checks.push(Check::required(
        "first_launch",
        initialized,
        "Xcode first launch is complete.",
        "Open Xcode to review its license and install required components.",
    ));
    if !initialized {
        return checks;
    }
    let inventory = run("/usr/bin/xcrun", &["--find", "simctl"])
        .and_then(|_| run("/usr/bin/xcrun", &["simctl", "list", "--json"]))
        .and_then(|output| inventory(&output));
    checks.push(Check::required(
        "simctl",
        inventory.is_some(),
        "simctl can list simulators.",
        "Check xcrun simctl list --json and the selected Xcode installation.",
    ));
    checks.extend(inventory.into_iter().flatten());
    checks
}

pub fn checks() -> Vec<Check> {
    if !cfg!(target_os = "macos") {
        return vec![Check::new(
            "macos",
            Status::Warning,
            "iOS simulators need a Mac.",
        )];
    }
    let mut checks = tools();
    let mut filter = network::check();
    if filter.status == Status::Fail {
        filter.status = Status::Warning;
    }
    checks.push(filter);
    checks
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_available_ios_runtimes_and_matching_devices_count() {
        let ios = "com.apple.CoreSimulator.SimRuntime.iOS-18-5";
        let watch = "com.apple.CoreSimulator.SimRuntime.watchOS-11-0";
        let mut data = json!({
            "runtimes":[
                {"identifier":ios, "version":"18.5", "isAvailable":false},
                {"identifier":watch, "version":"11.0", "isAvailable":true}
            ],
            "devices":{
                (ios):[{"isAvailable":true,"state":"Shutdown","name":"private-response"}],
                (watch):[{"isAvailable":true}]
            }
        });
        let checks = inventory(&data.to_string()).unwrap();
        assert_eq!(checks[0].status, Status::Fail);
        assert_eq!(checks[1].status, Status::Warning);
        data["runtimes"][0]["isAvailable"] = json!(true);
        let checks = inventory(&data.to_string()).unwrap();
        assert!(
            checks
                .iter()
                .all(|check| check.status == Status::Ok
                    && !check.message.contains("private-response"))
        );
        data["devices"][ios][0]["isAvailable"] = json!(false);
        assert_eq!(
            inventory(&data.to_string()).unwrap()[1].status,
            Status::Warning
        );
        assert!(!supports_tiers("18.4.9"));
        assert!(supports_tiers("26.0"));
    }

    #[test]
    fn malformed_inventory_is_not_an_empty_machine() {
        for output in [
            "",
            "{}",
            r#"{"runtimes":[],"devices":[]}"#,
            r#"{"runtimes":[null],"devices":{}}"#,
        ] {
            assert!(inventory(output).is_none());
        }
        assert!(inventory(r#"{"runtimes":[],"devices":{}}"#).is_some());
    }
}
