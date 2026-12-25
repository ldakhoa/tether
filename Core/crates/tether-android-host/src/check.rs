//! What `tether-fleet doctor android --serve` adds to the Android checks: whether this machine
//! can run the emulator a hub leases. One line per part, each with what fixes it. It looks and
//! reports; it installs nothing. The SDK, adb and emulator lines stay with the doctor, which
//! already has them.

use std::path::{Path, PathBuf};

use crate::capacity::{DISK_COMFORT, DISK_FLOOR, free_disk, sysctl_u64, total_memory};
use crate::reader;
use crate::sdk::{Sdk, host_abi};

/// Memory below which one emulator (2 GiB of guest memory) and the worker do not fit.
const MINIMUM_MEMORY: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warning,
    Fail,
}

/// One line of the check. A line that is not `Ok` says in its message what fixes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckLine {
    pub id: &'static str,
    pub status: Status,
    pub message: String,
}

impl CheckLine {
    pub(crate) fn new(id: &'static str, status: Status, message: impl Into<String>) -> Self {
        Self {
            id,
            status,
            message: message.into(),
        }
    }
}

/// A distribution of WSL 2, where Windows' settings decide what the machine has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Distribution {
    pub systemd: bool,
}

/// What the check looks at. Tests point it at fakes.
#[derive(Debug, Clone)]
pub struct CheckInputs {
    /// The SDK folder the doctor found, if any.
    pub sdk: Option<PathBuf>,
    /// Where free disk space is measured: the folder the worker will keep its devices in.
    pub folder: PathBuf,
    /// `/dev/kvm` on Linux.
    pub kvm: PathBuf,
    /// Set when this machine is a distribution inside Windows.
    pub wsl: Option<Distribution>,
    /// The image a lease asks for, or `None` for the newest installed.
    pub image: Option<String>,
    /// Tether's on-device program, when this machine has it.
    pub helper: Option<PathBuf>,
}

impl CheckInputs {
    pub fn new(sdk: Option<PathBuf>, folder: impl Into<PathBuf>) -> Self {
        Self {
            sdk,
            folder: folder.into(),
            kvm: PathBuf::from("/dev/kvm"),
            wsl: None,
            image: None,
            helper: reader::locate_dex(),
        }
    }
}

/// Runs every check, in a fixed order.
pub fn run(inputs: &CheckInputs) -> Vec<CheckLine> {
    vec![
        image_line(inputs.sdk.as_deref(), inputs.image.as_deref()),
        acceleration_line(&inputs.kvm, inputs.wsl),
        disk_line(&inputs.folder),
        memory_verdict(total_memory(), inputs.wsl.is_some()),
        virtual_line(inputs.wsl.is_some()),
        helper_line(inputs.helper.as_deref()),
    ]
}

fn image_line(root: Option<&Path>, request: Option<&str>) -> CheckLine {
    let Some(abi) = host_abi() else {
        return CheckLine::new(
            "serve_image",
            Status::Fail,
            "This processor runs no Android system image. Use an x86_64 or arm64 machine.",
        );
    };
    let Some(sdk) = root.and_then(|root| Sdk::locate(Some(root)).ok()) else {
        return CheckLine::new(
            "serve_image",
            Status::Fail,
            "No leased emulator without the Android SDK: fix the SDK line first.",
        );
    };
    match sdk.image(request, abi) {
        Ok(image) => CheckLine::new(
            "serve_image",
            Status::Ok,
            format!("A lease gets {}.", image.package()),
        ),
        Err(error) => {
            let mut message = error.to_string();
            if !message.contains("sdkmanager") {
                message.push_str(&format!(
                    " Install one with `sdkmanager \"system-images;android-35;google_apis;{abi}\"`."
                ));
            }
            CheckLine::new("serve_image", Status::Fail, message)
        }
    }
}

/// Hardware acceleration: `/dev/kvm` opened for reading and writing on Linux, the hypervisor on
/// macOS.
pub(crate) fn acceleration_line(kvm: &Path, wsl: Option<Distribution>) -> CheckLine {
    let line = |status, message: &str| CheckLine::new("serve_acceleration", status, message);
    if cfg!(target_os = "macos") {
        return match sysctl_u64("kern.hv_support") {
            Some(1) => line(Status::Ok, "The macOS hypervisor is available."),
            _ => line(
                Status::Fail,
                "The macOS hypervisor is not available, as on a virtual Mac without nested virtualisation. Serve from a Mac that is not itself virtual.",
            ),
        };
    }
    if !kvm.exists()
        && let Some(distribution) = wsl
    {
        // Nothing loads the kvm module in a distribution without systemd.
        if !distribution.systemd {
            return line(
                Status::Fail,
                "/dev/kvm is missing, as it is without systemd: turn systemd on as said above and run this again.",
            );
        }
        return line(
            Status::Fail,
            "/dev/kvm is missing: nested virtualisation is off. It needs Windows 11, VT-x or AMD-V turned on in the firmware, and no nestedVirtualization=false under [wsl2] in %UserProfile%\\.wslconfig. Then run wsl --shutdown in Windows and open the distribution again.",
        );
    }
    if !kvm.exists() {
        return line(
            Status::Fail,
            "/dev/kvm is missing: virtualisation is off in the firmware, the kvm module is not loaded, or this machine is virtual without nested virtualisation. Turn on VT-x or AMD-V in the firmware and load kvm_intel or kvm_amd.",
        );
    }
    match std::fs::OpenOptions::new().read(true).write(true).open(kvm) {
        Ok(_) => line(Status::Ok, "/dev/kvm is present and this user can open it."),
        // Closing the window does not end the services of this user, which keep their old groups.
        Err(_) if wsl.is_some() => line(
            Status::Fail,
            "/dev/kvm is present but this user cannot open it. Add the user to the kvm group (sudo usermod -aG kvm \"$USER\"), run wsl --shutdown in Windows and open the distribution again.",
        ),
        Err(_) => line(
            Status::Fail,
            "/dev/kvm is present but this user cannot open it. Add the user to the kvm group (sudo usermod -aG kvm \"$USER\") and log in again.",
        ),
    }
}

fn disk_line(folder: &Path) -> CheckLine {
    disk_verdict(free_disk(folder))
}

fn disk_verdict(free: Option<u64>) -> CheckLine {
    let line = |status, message: String| CheckLine::new("serve_disk", status, message);
    match free {
        Some(free) if free >= DISK_COMFORT => line(
            Status::Ok,
            format!("{} GiB free for the leased emulator.", free >> 30),
        ),
        Some(free) if free >= DISK_FLOOR => line(
            Status::Warning,
            format!(
                "{} GiB free: enough to start an emulator, but one can grow to {} GiB. Free some disk space or keep the worker's folder on a larger disk.",
                free >> 30,
                DISK_COMFORT >> 30
            ),
        ),
        Some(free) => line(
            Status::Fail,
            format!(
                "{} GiB free; an emulator starts only with {} GiB. Free disk space or keep the worker's folder on a larger disk.",
                free >> 30,
                DISK_FLOOR >> 30
            ),
        ),
        None => line(Status::Warning, "Free disk space is unknown.".into()),
    }
}

fn memory_verdict(total: Option<u64>, wsl: bool) -> CheckLine {
    let line = |status, message: String| CheckLine::new("serve_memory", status, message);
    match total {
        Some(total) if total >= MINIMUM_MEMORY => {
            line(Status::Ok, format!("{} GiB of memory.", total >> 30))
        }
        Some(total) if wsl => line(
            Status::Fail,
            format!(
                "{} GiB of memory; one emulator and the worker need {} GiB. WSL gets half of the PC's memory unless memory= under [wsl2] in %UserProfile%\\.wslconfig says more; run wsl --shutdown in Windows after a change.",
                total >> 30,
                MINIMUM_MEMORY >> 30
            ),
        ),
        Some(total) => line(
            Status::Fail,
            format!(
                "{} GiB of memory; one emulator and the worker need {} GiB. Serve from a machine with more memory.",
                total >> 30,
                MINIMUM_MEMORY >> 30
            ),
        ),
        None => line(Status::Warning, "Memory is unknown.".into()),
    }
}

fn virtual_line(wsl: bool) -> CheckLine {
    let line = |status, message: &str| CheckLine::new("serve_virtual", status, message);
    match is_virtual() {
        // How this is meant to run: there is nothing to turn on beyond what `/dev/kvm` shows.
        _ if wsl => line(
            Status::Ok,
            "This machine is WSL 2, a virtual machine of Windows: emulators run in nested virtualisation.",
        ),
        Some(true) => line(
            Status::Warning,
            "This machine is itself virtual: emulators need nested virtualisation and run slower. Turn on nested virtualisation, or serve from a physical machine.",
        ),
        Some(false) => line(Status::Ok, "This machine is not virtual."),
        None => line(Status::Ok, "Unknown whether this machine is virtual."),
    }
}

/// Without the program everything works, only slower and with one kind of live picture less.
fn helper_line(helper: Option<&Path>) -> CheckLine {
    let line = |status, message| CheckLine::new("serve_helper", status, message);
    match helper {
        Some(_) => line(
            Status::Ok,
            "Found Tether's on-device program for H.264 live screens and fast reads of the screen.",
        ),
        None => line(
            Status::Warning,
            "Tether's on-device program (TetherAndroidAgent.dex) is missing, so live screens are JPEG only and reading the screen takes about 2 s. Put the file beside tether-fleet, or name it in TETHER_ANDROID_AGENT_DEX.",
        ),
    }
}

#[cfg(target_os = "macos")]
fn is_virtual() -> Option<bool> {
    sysctl_u64("kern.hv_vmm_present").map(|present| present == 1)
}

#[cfg(not(target_os = "macos"))]
fn is_virtual() -> Option<bool> {
    let cpu = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    if cpu.lines().any(|line| {
        line.starts_with("flags") && line.split_whitespace().any(|flag| flag == "hypervisor")
    }) {
        return Some(true);
    }
    let vendor = std::fs::read_to_string("/sys/class/dmi/id/sys_vendor").unwrap_or_default();
    Some(is_virtual_vendor(&vendor))
}

/// Vendors that only make virtual machines.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn is_virtual_vendor(vendor: &str) -> bool {
    let vendor = vendor.trim().to_ascii_lowercase();
    // Not "Microsoft Corporation": it also makes physical machines (Surface), and its virtual
    // ones set the `hypervisor` CPU flag, which is checked first.
    [
        "qemu",
        "kvm",
        "vmware",
        "innotek",
        "xen",
        "amazon ec2",
        "google",
        "parallels",
    ]
    .iter()
    .any(|known| vendor.contains(known))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdk::tests::fake_sdk;

    fn line<'a>(lines: &'a [CheckLine], id: &str) -> &'a CheckLine {
        lines.iter().find(|line| line.id == id).unwrap()
    }

    #[test]
    fn names_the_image_a_lease_gets_and_no_folder() {
        let folder = tempfile::tempdir().unwrap();
        let sdk = fake_sdk(&folder.path().join("sdk"));
        let lines = run(&CheckInputs::new(
            Some(sdk.root.clone()),
            folder.path().join("worker"),
        ));
        let ids: Vec<&str> = lines.iter().map(|line| line.id).collect();
        assert_eq!(
            ids,
            [
                "serve_image",
                "serve_acceleration",
                "serve_disk",
                "serve_memory",
                "serve_virtual",
                "serve_helper"
            ]
        );
        if host_abi() == Some("arm64-v8a") {
            assert_eq!(line(&lines, "serve_image").status, Status::Ok);
            assert!(
                line(&lines, "serve_image")
                    .message
                    .contains("android-35;google_apis;")
            );
        }
        let text: String = lines.iter().map(|line| line.message.clone()).collect();
        assert!(
            !text.contains(&folder.path().display().to_string()),
            "{text}"
        );
    }

    #[test]
    fn a_missing_sdk_or_image_fails_with_its_fix() {
        let folder = tempfile::tempdir().unwrap();
        let missing = run(&CheckInputs::new(
            Some(folder.path().join("nothing")),
            folder.path(),
        ));
        assert_eq!(line(&missing, "serve_image").status, Status::Fail);
        assert!(line(&missing, "serve_image").message.contains("SDK"));
        let sdk = fake_sdk(&folder.path().join("sdk"));
        let inputs = CheckInputs {
            image: Some("android-21".into()),
            ..CheckInputs::new(Some(sdk.root.clone()), folder.path())
        };
        let lines = run(&inputs);
        if host_abi().is_some() {
            assert_eq!(line(&lines, "serve_image").status, Status::Fail);
            assert!(line(&lines, "serve_image").message.contains("sdkmanager"));
        }
        // With no image at all the reason already names the command: once is enough.
        std::fs::remove_dir_all(sdk.root.join("system-images")).unwrap();
        let lines = run(&CheckInputs::new(Some(sdk.root.clone()), folder.path()));
        if host_abi().is_some() {
            let message = &line(&lines, "serve_image").message;
            assert_eq!(message.matches("sdkmanager").count(), 1, "{message}");
        }
    }

    #[test]
    fn a_missing_on_device_program_is_only_a_warning() {
        let missing = helper_line(None);
        assert_eq!(missing.status, Status::Warning);
        assert!(missing.message.contains("TETHER_ANDROID_AGENT_DEX"));
        let found = helper_line(Some(Path::new("/opt/tether/TetherAndroidAgent.dex")));
        assert_eq!(found.status, Status::Ok);
        assert!(!found.message.contains("/opt"));
    }

    #[test]
    fn disk_space_fails_only_where_a_start_would_be_refused() {
        assert_eq!(disk_verdict(Some(DISK_COMFORT)).status, Status::Ok);
        assert_eq!(disk_verdict(Some(DISK_FLOOR)).status, Status::Warning);
        assert_eq!(disk_verdict(Some(DISK_FLOOR - 1)).status, Status::Fail);
        assert_eq!(disk_verdict(None).status, Status::Warning);
    }

    #[test]
    fn in_wsl_too_little_memory_names_the_setting_and_being_virtual_is_expected() {
        assert_eq!(
            memory_verdict(Some(MINIMUM_MEMORY), true).status,
            Status::Ok
        );
        let little = memory_verdict(Some(MINIMUM_MEMORY - 1), true);
        assert_eq!(little.status, Status::Fail);
        assert!(little.message.contains(".wslconfig"));
        let elsewhere = memory_verdict(Some(MINIMUM_MEMORY - 1), false);
        assert!(elsewhere.message.contains("Serve from a machine"));
        assert_eq!(virtual_line(true).status, Status::Ok);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn kvm_must_be_present_and_open_for_this_user() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let missing = acceleration_line(&folder.path().join("kvm"), None);
        assert_eq!(missing.status, Status::Fail);
        assert!(!missing.message.contains("Windows"));
        let in_windows = acceleration_line(
            &folder.path().join("kvm"),
            Some(Distribution { systemd: true }),
        );
        assert_eq!(in_windows.status, Status::Fail);
        assert!(in_windows.message.contains("nestedVirtualization"));
        let without = Some(Distribution { systemd: false });
        let without = acceleration_line(&folder.path().join("kvm"), without);
        assert_eq!(without.status, Status::Fail);
        assert!(without.message.contains("turn systemd on"));
        let device = folder.path().join("kvm");
        std::fs::write(&device, "").unwrap();
        assert_eq!(acceleration_line(&device, None).status, Status::Ok);
        std::fs::set_permissions(&device, std::fs::Permissions::from_mode(0o400)).unwrap();
        // Root opens anything; the refusal is only testable for other users.
        if unsafe { libc::geteuid() } != 0 {
            let refused = acceleration_line(&device, None);
            assert_eq!(refused.status, Status::Fail);
            assert!(refused.message.contains("usermod -aG kvm"));
            let in_windows =
                acceleration_line(&device, Some(Distribution { systemd: true })).message;
            assert!(in_windows.contains("usermod -aG kvm") && in_windows.contains("--shutdown"));
        }
    }

    #[test]
    fn knows_the_vendors_that_make_only_virtual_machines() {
        assert!(is_virtual_vendor("QEMU\n"));
        assert!(is_virtual_vendor("Amazon EC2"));
        assert!(!is_virtual_vendor("Dell Inc."));
        assert!(!is_virtual_vendor("Microsoft Corporation"));
    }
}
