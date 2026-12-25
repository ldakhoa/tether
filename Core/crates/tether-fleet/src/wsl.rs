//! What a Windows PC needs to lend Android emulators. The workers of a Linux machine run in a
//! distribution of WSL 2 there, and what stops them is usually a setting of Windows or of the
//! distribution, which the checks of a Linux machine know nothing of. Each line names one and what
//! changes it. On any other machine there are no lines.

use std::path::Path;

use tether_android_host::check::Distribution;
use tether_service::wsl::{Machine, TO_WSL_2, TURN_ON_SYSTEMD, Wsl, on_windows_drive};

use crate::doctor::{Check, Status};
use crate::workers::config::{Limits, WorkersFile};

const ID: &str = "serve_wsl";

/// The lines about the distribution under `root`, with the SDK its workers use.
pub fn checks(root: &Path, sdk: Option<&Path>) -> Vec<Check> {
    let machine = Machine::read(root);
    match machine.wsl {
        None => return Vec::new(),
        Some(Wsl::One) => {
            return vec![Check::new(
                ID,
                Status::Fail,
                format!("This is WSL 1, where no emulator can start. {TO_WSL_2}"),
            )];
        }
        Some(Wsl::Two) => {}
    }
    let mut found = Vec::new();
    if !machine.systemd {
        // Workers in a terminal need `/dev/kvm` alone, which has a line of its own.
        found.push(Check::new(
            ID,
            Status::Warning,
            format!(
                "systemd does not run in this WSL distribution, so nothing starts the workers again: {TURN_ON_SYSTEMD}."
            ),
        ));
    }
    if sdk.is_some_and(|sdk| on_windows_drive(root, sdk)) {
        found.push(Check::new(
            ID,
            Status::Fail,
            "The Android SDK is on a Windows drive. Windows' own SDK does not run here, and the drive is too slow for an emulator: install the SDK for Linux in the distribution, such as in ~/android-sdk, and set ANDROID_HOME to it.",
        ));
    }
    if found.is_empty() {
        found.push(Check::new(
            ID,
            Status::Ok,
            "This is a WSL 2 distribution with systemd.",
        ));
    }
    found
}

/// The distribution of WSL 2 under `root`, for the checks of the machine.
pub fn distribution(root: &Path) -> Option<Distribution> {
    let machine = Machine::read(root);
    (machine.wsl == Some(Wsl::Two)).then_some(Distribution {
        systemd: machine.systemd,
    })
}

/// Why `setup` cannot make the folders of `file` here: under WSL 1 no worker would run, and a
/// Windows drive shows every file as open to all.
pub fn refusal(root: &Path, file: &WorkersFile) -> Option<String> {
    if Machine::read(root).wsl == Some(Wsl::One) {
        return Some(format!(
            "This is WSL 1, where no emulator can start. {TO_WSL_2}"
        ));
    }
    folder_problem(root, file)
}

/// Which folders of `file` are on a Windows drive.
pub fn folder_problem(root: &Path, file: &WorkersFile) -> Option<String> {
    Machine::read(root).wsl?;
    let folders = [
        ("pool", &file.pool),
        ("state", &file.state),
        ("tokens", &file.tokens),
    ]
    .into_iter()
    .filter(|(_, folder)| on_windows_drive(root, folder))
    .map(|(name, _)| format!("\"{name}\""))
    .collect::<Vec<_>>();
    (!folders.is_empty()).then(|| {
        format!(
            "The workers file puts {} on a Windows drive, which cannot keep a folder private. Choose folders of the distribution, such as in your home folder.",
            folders.join(" and ")
        )
    })
}

/// Whether the memory Windows gives the distribution holds the devices of all slots, counted as
/// the supervisor counts them: it starts nothing beyond, and only says that it waits.
pub fn memory(limits: &Limits, memory_gb: Option<f64>) -> Option<Check> {
    let memory = memory_gb?;
    let slots = limits.android.min(limits.total);
    let needs = limits.reserve_gb + f64::from(slots) * limits.android_gb;
    if slots == 0 || needs <= memory {
        return None;
    }
    let fit = (1..slots)
        .rev()
        .find(|&count| limits.reserve_gb + f64::from(count) * limits.android_gb <= memory)
        .unwrap_or(0);
    let status = if fit == 0 {
        Status::Fail
    } else {
        Status::Warning
    };
    Some(Check::new(
        ID,
        status,
        format!(
            "This distribution has {memory:.1} GB of memory, enough for {fit} of {slots} device(s): {slots} count {needs:.1} GB with the {:.1} GB of limits.reserve_gb. Give WSL more with memory= under [wsl2] in %UserProfile%\\.wslconfig and run wsl --shutdown in Windows, or lower limits.reserve_gb or limits.total.",
            limits.reserve_gb
        ),
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A distribution of `release`, whose drive C: is at /mnt/c.
    fn stand_in(release: &str, systemd: bool) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let kernel = root.path().join("proc/sys/kernel");
        std::fs::create_dir_all(&kernel).unwrap();
        std::fs::write(kernel.join("osrelease"), release).unwrap();
        std::fs::write(
            root.path().join("proc/mounts"),
            "/dev/sdd / ext4 rw 0 0\nC:\\134 /mnt/c 9p rw,aname=drvfs;path=C:\\ 0 0\n",
        )
        .unwrap();
        if systemd {
            std::fs::create_dir_all(root.path().join("run/systemd/system")).unwrap();
        }
        root
    }

    const TWO: &str = "6.6.87.2-microsoft-standard-WSL2\n";
    const ONE: &str = "4.4.0-26100-Microsoft\n";

    #[test]
    fn names_each_setting_that_stops_a_worker_and_what_changes_it() {
        let says = |root: &tempfile::TempDir, sdk: &str| {
            checks(root.path(), Some(Path::new(sdk)))
                .into_iter()
                .map(|check| (check.status, check.message))
                .collect::<Vec<_>>()
        };
        let good = stand_in(TWO, true);
        let found = says(&good, "/home/someone/android-sdk");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, Status::Ok);

        let found = says(&stand_in(TWO, false), "/home/someone/android-sdk");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, Status::Warning);
        assert!(found[0].1.contains("systemd=true to /etc/wsl.conf"));

        let found = says(&good, "/mnt/c/Users/someone/AppData/Local/Android/Sdk");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, Status::Fail);
        assert!(found[0].1.contains("ANDROID_HOME") && !found[0].1.contains("/mnt/c"));

        // Everything else follows from the first generation, so it is said alone.
        let found = says(&stand_in(ONE, false), "/mnt/c/sdk");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, Status::Fail);
        assert!(found[0].1.contains("wsl --set-version"));

        assert!(checks(stand_in("6.8.0-60-generic\n", false).path(), None).is_empty());
    }

    #[test]
    fn a_pool_on_a_windows_drive_is_refused_before_anything_is_made() {
        let file = |pool: &str| -> WorkersFile {
            serde_json::from_value(json!({
                "version": 1, "hub": "https://fleet.example.com", "pool": pool,
                "state": "/home/someone/state", "tokens": "/home/someone/tokens",
                "targets": [{"baseline": "pixel@1", "ready": 1}]
            }))
            .unwrap()
        };
        let two = stand_in(TWO, true);
        assert_eq!(refusal(two.path(), &file("/home/someone/pool")), None);
        let refused = refusal(two.path(), &file("/mnt/c/pool")).unwrap();
        assert!(refused.contains("\"pool\" on a Windows drive"), "{refused}");
        let one = stand_in(ONE, false);
        assert!(refusal(one.path(), &file("/home/someone/pool")).is_some());
        let linux = stand_in("6.8.0-60-generic\n", true);
        assert_eq!(refusal(linux.path(), &file("/mnt/c/pool")), None);
    }

    #[test]
    fn memory_is_counted_as_the_supervisor_counts_it() {
        let limits = |value| serde_json::from_value::<Limits>(value).unwrap();
        let two = limits(json!({"total": 2, "ios": 0, "android": 2}));
        // 6 GB kept free and 4 GB for each device.
        assert_eq!(memory(&two, Some(14.0)), None);
        assert_eq!(memory(&two, None), None);
        let one_fits = memory(&two, Some(11.7)).unwrap();
        assert_eq!(one_fits.status, Status::Warning);
        assert!(one_fits.message.contains("enough for 1 of 2 device(s)"));
        let none = memory(&two, Some(7.7)).unwrap();
        assert_eq!(none.status, Status::Fail);
        assert!(none.message.contains(".wslconfig"));
        let kept_less = limits(json!({"total": 1, "ios": 0, "android": 1, "reserve_gb": 2}));
        assert_eq!(memory(&kept_less, Some(7.7)), None);
    }
}
