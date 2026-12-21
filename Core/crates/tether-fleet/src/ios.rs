use std::path::{Path, PathBuf};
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

/// Where a simulator runtime's shared cache is looked for: the folders that hold one folder per
/// macOS build, and this Mac's build. The same rule as the Mac app's `SimulatorSharedCache`.
struct CacheLocations {
    roots: Vec<PathBuf>,
    mac_build: String,
}

impl CacheLocations {
    fn standard() -> Option<Self> {
        let mac_build = run("/usr/sbin/sysctl", &["-n", "kern.osversion"])?
            .trim()
            .to_owned();
        if mac_build.is_empty() {
            return None;
        }
        let mut roots = vec![PathBuf::from(
            "/Library/Developer/CoreSimulator/Caches/dyld",
        )];
        if let Some(home) = std::env::var_os("HOME") {
            roots.push(Path::new(&home).join("Library/Developer/CoreSimulator/Caches/dyld"));
        }
        Some(Self { roots, mac_build })
    }
}

fn has_cache_file(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("dyld_sim_shared_cache_")
        })
    })
}

/// Whether the runtime certainly lacks a shared cache: its root is readable and holds none, this
/// Mac has a folder for its macOS build, and no cache for the runtime's build is in it. Anything
/// else (a cache found, or a layout this rule does not know) is not reported.
fn lacks_shared_cache(runtime: &Value, locations: &CacheLocations) -> bool {
    let (Some(root), Some(id), Some(build)) = (
        runtime["runtimeRoot"].as_str(),
        runtime["identifier"].as_str(),
        runtime["buildversion"].as_str(),
    ) else {
        return false;
    };
    let root = Path::new(root);
    if std::fs::read_dir(root).is_err()
        || has_cache_file(&root.join("System/Library/Caches/com.apple.dyld"))
    {
        return false;
    }
    let mut build_folder = false;
    for cache_root in &locations.roots {
        let folder = cache_root.join(&locations.mac_build);
        if !folder.is_dir() {
            continue;
        }
        build_folder = true;
        if has_cache_file(&folder.join(format!("{id}.{build}"))) {
            return false;
        }
    }
    build_folder
}

/// The available runtimes in `simctl list --json` output that lack a shared cache, as
/// (name, identifier). Of several images with one identifier, the first available one is the
/// one CoreSimulator uses, as Tether's own status reads it.
fn runtimes_without_cache(output: &str, locations: &CacheLocations) -> Vec<(String, String)> {
    let Ok(data) = serde_json::from_str::<Value>(output) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    data["runtimes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|runtime| runtime["isAvailable"].as_bool() == Some(true))
        .filter(|runtime| {
            seen.insert(
                runtime["identifier"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            )
        })
        .filter(|runtime| lacks_shared_cache(runtime, locations))
        .filter_map(|runtime| {
            let id = runtime["identifier"].as_str()?.to_owned();
            let name = runtime["name"].as_str().unwrap_or(&id).to_owned();
            Some((name, id))
        })
        .collect()
}

fn shared_cache_check(output: &str, locations: &CacheLocations) -> Check {
    let missing = runtimes_without_cache(output, locations);
    if missing.is_empty() {
        return Check::new(
            "shared_cache",
            Status::Ok,
            "No simulator runtime is known to lack a shared cache.",
        );
    }
    let names: Vec<&str> = missing.iter().map(|(name, _)| name.as_str()).collect();
    let commands: Vec<String> = missing
        .iter()
        .map(|(_, id)| format!("xcrun simctl runtime dyld_shared_cache update {id}"))
        .collect();
    Check::new(
        "shared_cache",
        Status::Warning,
        format!(
            "No shared cache for {}: simulators on it use several times the memory and start more slowly. Build it once for this macOS version (a few minutes, about 4 GB each) with `tether sim-cache build` or: {}",
            names.join(", "),
            commands.join("; ")
        ),
    )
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
    let listing = run("/usr/bin/xcrun", &["--find", "simctl"])
        .and_then(|_| run("/usr/bin/xcrun", &["simctl", "list", "--json"]));
    let inventory = listing.as_deref().and_then(inventory);
    checks.push(Check::required(
        "simctl",
        inventory.is_some(),
        "simctl can list simulators.",
        "Check xcrun simctl list --json and the selected Xcode installation.",
    ));
    checks.extend(inventory.into_iter().flatten());
    if let (Some(listing), Some(locations)) = (listing, CacheLocations::standard()) {
        checks.push(shared_cache_check(&listing, &locations));
    }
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

    /// A runtime root with or without a shipped cache, and the cache folders of one macOS build.
    fn layout(
        shipped: bool,
        build_folder: bool,
        built: bool,
    ) -> (tempfile::TempDir, Value, CacheLocations) {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("RuntimeRoot");
        let dyld = root.join("System/Library/Caches/com.apple.dyld");
        std::fs::create_dir_all(&dyld).unwrap();
        if shipped {
            std::fs::write(dyld.join("dyld_sim_shared_cache_arm64"), b"").unwrap();
        }
        let caches = folder.path().join("Caches/dyld");
        let id = "com.apple.CoreSimulator.SimRuntime.iOS-26-3";
        if build_folder {
            std::fs::create_dir_all(caches.join("25Z100/inc")).unwrap();
        }
        if built {
            let built = caches.join(format!("25Z100/{id}.23Z500"));
            std::fs::create_dir_all(&built).unwrap();
            std::fs::write(built.join("dyld_sim_shared_cache_arm64.01"), b"").unwrap();
        }
        let runtime = json!({
            "identifier": id, "name": "iOS 26.3", "buildversion": "23Z500", "isAvailable": true,
            "runtimeRoot": root.to_string_lossy(),
        });
        let locations = CacheLocations {
            roots: vec![caches, folder.path().join("Nowhere")],
            mac_build: "25Z100".into(),
        };
        (folder, runtime, locations)
    }

    #[test]
    fn a_runtime_lacks_a_shared_cache_only_where_the_layout_says_so() {
        let lacks = |shipped, build_folder, built| {
            let (_folder, runtime, locations) = layout(shipped, build_folder, built);
            lacks_shared_cache(&runtime, &locations)
        };
        assert!(!lacks(true, true, false), "shipped with the runtime");
        assert!(!lacks(false, true, true), "built on this Mac");
        assert!(lacks(false, true, false), "missing");
        assert!(
            !lacks(false, false, false),
            "no folder for this macOS build"
        );
        let (_folder, mut runtime, locations) = layout(false, true, false);
        runtime["runtimeRoot"] = json!("/nonexistent/RuntimeRoot");
        assert!(!lacks_shared_cache(&runtime, &locations), "unreadable root");
    }

    #[test]
    fn of_two_images_of_one_runtime_the_first_is_the_one_checked() {
        let (_with, present, locations) = layout(true, true, false);
        let (_without, missing, _) = layout(false, true, false);
        let listing = |images: Vec<&Value>| json!({"runtimes": images}).to_string();
        assert!(runtimes_without_cache(&listing(vec![&present, &missing]), &locations).is_empty());
        assert_eq!(
            runtimes_without_cache(&listing(vec![&missing, &present]), &locations).len(),
            1
        );
    }

    #[test]
    fn the_check_names_the_runtimes_and_the_command() {
        let (_folder, runtime, locations) = layout(false, true, false);
        let listing = json!({"runtimes": [runtime], "devices": {}}).to_string();
        let check = shared_cache_check(&listing, &locations);
        assert_eq!(check.status, Status::Warning);
        assert!(check.message.contains("iOS 26.3"), "{}", check.message);
        assert!(
            check.message.contains(
                "xcrun simctl runtime dyld_shared_cache update com.apple.CoreSimulator.SimRuntime.iOS-26-3"
            ),
            "{}",
            check.message
        );
        let (_folder, runtime, locations) = layout(true, true, false);
        let listing = json!({"runtimes": [runtime], "devices": {}}).to_string();
        assert_eq!(shared_cache_check(&listing, &locations).status, Status::Ok);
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
