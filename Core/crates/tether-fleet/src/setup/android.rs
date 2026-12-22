use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{confirm, missing, offer};
use crate::android::{Sdk, abi, avd_config};
use crate::doctor::{Check, Status};
use crate::{network, probe};

const MANAGER: &str = "cmdline-tools/latest/bin/sdkmanager";
const DEVICES: [(&str, &str); 4] = [
    ("Tether-Compact", "pixel_4a"),
    ("Tether-Phone", "pixel_5"),
    ("Tether-Large", "pixel_4_xl"),
    ("Tether-Tablet", "pixel_c"),
];

fn empty_avds(folder: &Path) -> bool {
    match folder.symlink_metadata() {
        Ok(meta) if meta.is_dir() => (),
        Err(error) if error.kind() == ErrorKind::NotFound => return true,
        _ => return false,
    }
    fs::read_dir(folder).is_ok_and(|mut entries| {
        entries.all(|entry| {
            entry.is_ok_and(|entry| {
                entry.path().extension().is_none_or(|ext| {
                    !ext.eq_ignore_ascii_case("ini") && !ext.eq_ignore_ascii_case("avd")
                })
            })
        })
    })
}

fn create_devices(sdk: &Sdk, image: &str, mut run: impl FnMut(&mut Command) -> bool) -> bool {
    let (Some(root), Some(folder)) = (&sdk.root, &sdk.avds) else {
        return false;
    };
    if !empty_avds(folder) {
        return false;
    }
    for (name, model) in DEVICES {
        let ini = folder.join(format!("{name}.ini"));
        let device = folder.join(format!("{name}.avd"));
        if [&ini, &device].iter().any(|path| {
            !path
                .symlink_metadata()
                .is_err_and(|error| error.kind() == ErrorKind::NotFound)
        }) {
            return false;
        }
        let Some(mut command) = sdk_command(sdk, &root.join("cmdline-tools/latest/bin/avdmanager"))
        else {
            return false;
        };
        command
            .args([
                "create",
                "avd",
                "--name",
                name,
                "--package",
                image,
                "--device",
                model,
            ])
            .arg("--path")
            .arg(&device);
        if !run(&mut command) || !avd_config(&ini) {
            return false;
        }
    }
    true
}

fn offer_devices(sdk: &Sdk) -> bool {
    let (Some(root), Some(java), Some(folder), Some(image)) =
        (&sdk.root, &sdk.java, &sdk.avds, sdk.phone_image())
    else {
        return false;
    };
    if !empty_avds(folder) {
        println!(
            "Existing or unreadable AVD files: check Device Manager. No devices will be created."
        );
        return false;
    }
    println!(
        "Example: avdmanager create avd --name Tether-Phone --package '{image}' --device pixel_5"
    );
    if !network::local_terminal() {
        return false;
    }
    println!("SDK: {root:?}. JDK: {java:?}. AVD directory: {folder:?}.");
    if !confirm(
        "Use avdmanager to create Tether-Compact, Tether-Phone, Tether-Large and Tether-Tablet? (No boot)",
    ) {
        return false;
    }
    let complete = create_devices(sdk, &image, |command| {
        network::local_terminal() && command.status().is_ok_and(|status| status.success())
    });
    if !complete {
        println!(
            "Could not create all four devices. Check Device Manager; any created devices were kept."
        );
    }
    complete
}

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
    if !checks.iter().any(|check| check.status == Status::Fail)
        && let Some(root) = &sdk.root
    {
        super::shell::offer(root);
    }
    if missing(&checks, "avd")
        && checks
            .iter()
            .all(|check| check.id == "avd" || check.status == Status::Ok)
    {
        if !offer_devices(&sdk) {
            return false;
        }
        checks = sdk.checks();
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
    fn image_selection_ignores_unrelated_targets_and_prefers_latest_native_apis() {
        let Some(arch) = abi() else { return };
        let temp = tempfile::tempdir().unwrap();
        let sdk = Sdk {
            root: Some(temp.path().to_owned()),
            avds: None,
            java: None,
        };
        for image in [
            "android-9/default",
            "android-35/google_apis",
            "android-35/google_apis_playstore",
            "android-36/android-tv",
            "android-37;other/default",
            "android-36.1/android-tv",
        ] {
            let folder = temp.path().join("system-images").join(image).join(arch);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("system.img"), "").unwrap();
        }
        assert_eq!(
            sdk.phone_image().unwrap(),
            format!("system-images;android-35;google_apis;{arch}")
        );
        let minor = temp
            .path()
            .join("system-images/android-36.1/default")
            .join(arch);
        fs::create_dir_all(&minor).unwrap();
        fs::write(minor.join("system.img"), "").unwrap();
        assert_eq!(
            sdk.phone_image().unwrap(),
            format!("system-images;android-36.1;default;{arch}")
        );
        let whole = temp
            .path()
            .join("system-images/android-36/default")
            .join(arch);
        fs::create_dir_all(&whole).unwrap();
        fs::write(whole.join("system.img"), "").unwrap();
        assert_eq!(
            sdk.phone_image().unwrap(),
            format!("system-images;android-36.1;default;{arch}")
        );
    }

    #[test]
    fn never_overwrite_existing_broken_unreadable_or_linked_avd_entries() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("avd");
        assert!(empty_avds(&folder));
        std::os::unix::fs::symlink(temp.path().join("missing"), &folder).unwrap();
        assert!(!empty_avds(&folder));
        fs::remove_file(&folder).unwrap();
        fs::create_dir(&folder).unwrap();
        assert!(empty_avds(&folder));
        fs::write(folder.join("Broken.INI"), "").unwrap();
        assert!(!empty_avds(&folder));
        fs::remove_file(folder.join("Broken.INI")).unwrap();
        fs::create_dir(folder.join("Unregistered.avd")).unwrap();
        assert!(!empty_avds(&folder));
    }

    #[test]
    fn partial_creation_stops_on_error_and_never_retries_over_existing_devices() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("avd");
        let sdk = Sdk {
            root: Some(temp.path().join("sdk")),
            avds: Some(folder.clone()),
            java: Some(temp.path().join("jdk")),
        };
        let mut count = 0;
        assert!(!create_devices(&sdk, "image", |command| {
            count += 1;
            assert!(command.get_args().all(|arg| arg != "--force"));
            if count > 1 {
                return false;
            }
            let device = folder.join("Tether-Compact.avd");
            fs::create_dir_all(&device).unwrap();
            fs::write(device.join("config.ini"), "").unwrap();
            fs::write(
                folder.join("Tether-Compact.ini"),
                "path.rel=avd/Tether-Compact.avd",
            )
            .unwrap();
            true
        }));
        assert_eq!(count, 2);
        assert!(!create_devices(&sdk, "image", |_| panic!(
            "must not create more"
        )));
        assert!(folder.join("Tether-Compact.ini").exists());
    }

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
