use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{missing, offer};
use crate::android::{Sdk, abi};
use crate::doctor::{Check, Status};
use crate::{network, probe};

const MANAGER: &str = "cmdline-tools/latest/bin/sdkmanager";

fn brew_tool(name: &str) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    ["/opt/homebrew/bin", "/usr/local/bin"]
        .into_iter()
        .map(|folder| Path::new(folder).join(name))
        .find(|file| file.is_file())
}

fn brew_install(cask: &str) -> bool {
    let Some(program) = brew_tool("brew") else {
        return false;
    };
    offer(probe::command(program).args(["install", "--cask", cask]))
}

fn packages(checks: &[Check]) -> Vec<String> {
    let no_sdk = missing(checks, "sdk");
    let mut packages = Vec::new();
    for (id, package) in [
        ("cmdline_tools", "cmdline-tools;latest"),
        ("adb", "platform-tools"),
        ("emulator", "emulator"),
        ("aapt", "build-tools;35.0.0"),
    ] {
        if no_sdk || missing(checks, id) {
            packages.push(package.into());
        }
    }
    if (no_sdk || missing(checks, "image"))
        && let Some(arch) = abi()
    {
        packages.push(format!("system-images;android-35;google_apis;{arch}"));
    }
    packages
}

fn sdk_command(sdk: &Sdk, tool: &Path) -> Option<Command> {
    let root = sdk.root.as_ref()?;
    let mut command = probe::command(tool);
    command
        .env("ANDROID_HOME", root)
        .env("ANDROID_SDK_ROOT", root)
        .env("JAVA_HOME", sdk.java.as_ref()?)
        .env("ANDROID_AVD_HOME", sdk.avds.as_ref()?);
    Some(command)
}

fn install(sdk: &Sdk, packages: &[String]) -> bool {
    let (Some(root), Some(java)) = (&sdk.root, &sdk.java) else {
        return false;
    };
    let tool = if sdk.has(MANAGER) {
        root.join(MANAGER)
    } else {
        if brew_tool("sdkmanager").is_none() && !brew_install("android-commandlinetools") {
            return false;
        }
        let Some(tool) = brew_tool("sdkmanager") else {
            return false;
        };
        tool
    };
    let Some(mut command) = sdk_command(sdk, &tool) else {
        return false;
    };
    let mut argument = OsString::from("--sdk_root=");
    argument.push(root);
    println!(
        "Review licenses in sdkmanager. Only continue if you trust the SDK tools and JDK at {java:?}."
    );
    offer(command.arg(argument).args(packages))
}

pub(super) fn setup() -> bool {
    let mut sdk = Sdk::locate();
    if sdk.root.is_none() || sdk.avds.is_none() {
        println!("Set HOME to an absolute directory and retry setup android.");
        return false;
    }
    if sdk.java.is_none() {
        println!(
            "Install a JDK and set JAVA_HOME. On a Mac with Homebrew: brew install --cask temurin@17"
        );
        if brew_install("temurin@17") {
            sdk = Sdk::locate();
        }
    }
    let mut checks = sdk.checks();
    let packages = packages(&checks);
    if !packages.is_empty() {
        if !sdk.has(MANAGER) {
            println!(
                "Install Android SDK Command-line Tools (latest) in Android Studio or with brew install --cask android-commandlinetools on macOS."
            );
        }
        println!(
            "Install missing SDK components: sdkmanager --sdk_root=\"$ANDROID_HOME\" {}",
            packages
                .iter()
                .map(|item| format!("'{item}'"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        if network::local_terminal() && sdk.java.is_some() && install(&sdk, &packages) {
            checks = sdk.checks();
        }
    }
    for check in &checks {
        println!("{}", check.message);
    }
    checks.iter().all(|check| check.status == Status::Ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_sdk_requests_all_packages_but_partial_install_does_not_update_existing_tools() {
        let missing = [Check::new("sdk", Status::Fail, "")];
        let all = packages(&missing);
        assert_eq!(
            &all[..4],
            [
                "cmdline-tools;latest",
                "platform-tools",
                "emulator",
                "build-tools;35.0.0"
            ]
        );
        if let Some(arch) = abi() {
            assert_eq!(
                all[4],
                format!("system-images;android-35;google_apis;{arch}")
            );
        }
        let partial = [
            Check::new("sdk", Status::Ok, ""),
            Check::new("adb", Status::Fail, ""),
            Check::new("aapt", Status::Ok, ""),
        ];
        assert_eq!(packages(&partial), ["platform-tools"]);
    }

    #[test]
    fn sdk_tools_use_one_explicit_root_and_do_not_inherit_tokens() {
        let temp = tempfile::tempdir().unwrap();
        let sdk = Sdk {
            root: Some(temp.path().join("Android SDK")),
            avds: Some(temp.path().join("avd")),
            java: Some(temp.path().join("jdk")),
        };
        let command = sdk_command(&sdk, Path::new(MANAGER)).unwrap();
        let env = command
            .get_envs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(
            env[std::ffi::OsStr::new("ANDROID_HOME")],
            sdk.root.as_ref().map(|path| path.as_os_str())
        );
        assert!(
            env.keys()
                .all(|name| !name.to_string_lossy().starts_with("TETHER_"))
        );
    }
}
