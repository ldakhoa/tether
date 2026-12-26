//! The simulators and emulators this Mac has, read without starting anything.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// The id Tether knows it by: a simulator's UDID, an emulator's AVD name.
    pub id: String,
    pub name: String,
    /// Such as "iOS 27.1" or "Android".
    pub system: String,
}

/// What was found, and a sentence for each place that could not be read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub devices: Vec<Device>,
    pub notes: Vec<String>,
}

pub fn find() -> Found {
    let mut found = Found::default();
    let listed = Command::new("/usr/bin/xcrun")
        .args(["simctl", "list", "devices", "available", "--json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| serde_json::from_slice(&output.stdout).ok());
    match listed {
        Some(listed) => found.devices = simulators(&listed),
        None => found
            .notes
            .push("Xcode did not list its simulators. xcrun simctl list devices shows why.".into()),
    }
    if let Some(folder) = avd_folder(&|name| std::env::var(name).ok()) {
        found.devices.extend(emulators(&folder));
    }
    tell_apart(&mut found.devices);
    found
}

/// Adds the end of the id to devices that share a name and a system.
fn tell_apart(devices: &mut [Device]) {
    let twins: Vec<bool> = (devices.iter())
        .map(|one| {
            let same = |other: &&Device| (&other.name, &other.system) == (&one.name, &one.system);
            devices.iter().filter(same).count() > 1
        })
        .collect();
    for (device, _) in devices.iter_mut().zip(twins).filter(|(_, twin)| *twin) {
        let letters = device.id.chars().count();
        let end: String = device.id.chars().skip(letters.saturating_sub(4)).collect();
        device.system.push_str(&format!(", …{end}"));
    }
}

/// The simulators Tether shows, newest system first, from `simctl list devices --json`.
fn simulators(listed: &Value) -> Vec<Device> {
    let mut systems: BTreeMap<(bool, Vec<u32>), Vec<Device>> = BTreeMap::new();
    for (runtime, devices) in listed["devices"].as_object().into_iter().flatten() {
        let Some((platform, version)) = runtime
            .rsplit('.')
            .next()
            .and_then(|system| system.split_once('-'))
            .filter(|(platform, _)| matches!(*platform, "iOS" | "watchOS"))
        else {
            continue;
        };
        let system = format!("{platform} {}", version.replace('-', "."));
        let order = version.split('-').map(|part| part.parse().unwrap_or(0));
        let devices = devices.as_array().into_iter().flatten().filter_map(|row| {
            (row["isAvailable"] != false).then_some(())?;
            Some(Device {
                id: row["udid"].as_str()?.to_owned(),
                name: row["name"].as_str()?.to_owned(),
                system: system.clone(),
            })
        });
        systems
            .entry((platform == "iOS", order.collect()))
            .or_default()
            .extend(devices);
    }
    systems.into_values().rev().flatten().collect()
}

/// Where the emulator looks for its virtual devices.
fn avd_folder(variable: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let folder = |name: &str| {
        variable(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    folder("ANDROID_AVD_HOME")
        .or_else(|| Some(folder("ANDROID_EMULATOR_HOME")?.join("avd")))
        .or_else(|| Some(folder("ANDROID_USER_HOME")?.join("avd")))
        .or_else(|| Some(folder("HOME")?.join(".android/avd")))
}

fn emulators(folder: &Path) -> Vec<Device> {
    let mut found: Vec<Device> = (std::fs::read_dir(folder).into_iter().flatten().flatten())
        .filter_map(|entry| {
            let path = entry.path();
            let id = (path.extension()? == "ini").then(|| path.file_stem()?.to_str())??;
            let config = folder.join(format!("{id}.avd/config.ini"));
            let text = std::fs::read_to_string(config).unwrap_or_default();
            let value = |key: &str| {
                text.lines().find_map(|line| {
                    let (name, value) = line.split_once('=')?;
                    (name.trim() == key && !value.trim().is_empty()).then(|| value.trim())
                })
            };
            Some(Device {
                id: id.to_owned(),
                name: value("avd.ini.displayname").unwrap_or(id).to_owned(),
                system: "Android".into(),
            })
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// The devices `wanted` names, by name or id as `--offer` compares them. The error names the
/// first word that is no device.
pub fn named(devices: &[Device], wanted: &str) -> Result<Vec<String>, String> {
    let mut ids: Vec<String> = Vec::new();
    for word in wanted
        .split(',')
        .map(str::trim)
        .filter(|word| !word.is_empty())
    {
        let same = |text: &str| text.to_lowercase() == word.to_lowercase();
        let before = ids.len();
        let named = (devices.iter())
            .filter(|device| same(&device.id) || same(&device.name))
            .map(|device| device.id.clone());
        ids.extend(named);
        if ids.len() == before {
            return Err(format!(
                "This Mac has no simulator or emulator “{word}”. tether join in a terminal lists them."
            ));
        }
    }
    let mut seen = std::collections::HashSet::new();
    ids.retain(|id| seen.insert(id.clone()));
    if ids.is_empty() {
        return Err("--devices needs at least one name or id, or all.".into());
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_that_look_the_same_show_the_end_of_their_id() {
        let mut devices = [
            ("A001", "Test iPhone"),
            ("A002", "Test iPhone"),
            ("A003", "Test iPad"),
        ]
        .map(|(id, name)| Device {
            id: id.into(),
            name: name.into(),
            system: "iOS 27.1".into(),
        });
        tell_apart(&mut devices);
        assert_eq!(
            devices.map(|device| device.system),
            ["iOS 27.1, …A001", "iOS 27.1, …A002", "iOS 27.1"]
        );
    }
    use serde_json::json;

    fn device(id: &str, name: &str, system: &str) -> Device {
        Device {
            id: id.into(),
            name: name.into(),
            system: system.into(),
        }
    }

    #[test]
    fn simulators_are_listed_newest_first_without_what_tether_does_not_show() {
        let row = |name: &str, udid: &str, available: bool| json!({"name": name, "udid": udid, "isAvailable": available, "state": "Shutdown"});
        let runtime = |name: &str| format!("com.apple.CoreSimulator.SimRuntime.{name}");
        let listed = json!({"devices": {
            runtime("iOS-9-3"): [row("Old iPhone", "A001", true)],
            runtime("watchOS-26-0"): [row("Test Watch", "A002", true)],
            runtime("iOS-27-1"): [row("Test iPhone", "A003", true), row("Gone", "A004", false)],
            runtime("tvOS-26-0"): [row("Test TV", "A005", true)],
        }});
        assert_eq!(
            simulators(&listed),
            [
                device("A003", "Test iPhone", "iOS 27.1"),
                device("A001", "Old iPhone", "iOS 9.3"),
                device("A002", "Test Watch", "watchOS 26.0"),
            ]
        );
        assert_eq!(simulators(&json!([])), []);
    }

    #[test]
    fn emulators_have_the_name_android_studio_shows() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("Test_Pixel.avd")).unwrap();
        std::fs::write(
            root.path().join("Test_Pixel.avd/config.ini"),
            "abi.type=arm64-v8a\navd.ini.displayname = Test Pixel\n",
        )
        .unwrap();
        for file in ["Test_Pixel.ini", "Bare.ini", "notes.txt"] {
            std::fs::write(root.path().join(file), "").unwrap();
        }
        assert_eq!(
            emulators(root.path()),
            [
                device("Bare", "Bare", "Android"),
                device("Test_Pixel", "Test Pixel", "Android")
            ]
        );
        assert_eq!(emulators(&root.path().join("missing")), []);
        let variable = |name: &str| (name == "HOME").then(|| "/Users/someone".to_owned());
        assert_eq!(
            avd_folder(&variable),
            Some("/Users/someone/.android/avd".into())
        );
    }

    #[test]
    fn devices_are_named_by_name_or_id() {
        let all = [
            device("A001", "Test iPhone", "iOS 27.1"),
            device("A002", "Test iPhone", "iOS 26.0"),
            device("Test_Pixel", "Test Pixel", "Android"),
        ];
        assert_eq!(named(&all, "test iphone, a001").unwrap(), ["A001", "A002"]);
        assert_eq!(named(&all, "test_pixel").unwrap(), ["Test_Pixel"]);
        assert!(named(&all, "Test iPad").unwrap_err().contains("Test iPad"));
        assert!(named(&all, " , ").is_err());
    }
}
