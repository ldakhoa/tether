//! What this Mac is and has, read from the Mac itself. It starts nothing and changes nothing.

use std::path::Path;
use std::process::{Command, Stdio};

use tether_hub_link::baseline::installed::Installed;
use tether_hub_link::baseline::report::android_sdk;
use tether_hub_link::lease::store::volume_free_space;
use tether_hub_link::load::physical_memory;

use super::plan::Facts;

const GB: f64 = (1u64 << 30) as f64;

/// Looks at this Mac. `folder` is where the lent devices will be kept.
pub fn facts(folder: &Path) -> Facts {
    let installed = Installed::read(android_sdk());
    let volume = folder.ancestors().find(|folder| folder.is_dir());
    Facts {
        memory_gb: physical_memory().map(|bytes| bytes as f64 / GB),
        cores: std::thread::available_parallelism().map_or(1, usize::from),
        free_disk_gb: volume
            .and_then(|folder| volume_free_space(folder).ok())
            .map(|bytes| bytes as f64 / GB),
        simulators: installed.simulators(),
        emulators: installed.emulators(),
        syncs_pasteboard: cfg!(target_os = "macos") && syncs_pasteboard(),
    }
}

/// Simulator's "Automatically Sync Pasteboard". It is on until somebody turns it off, and it is
/// the person's own setting: this only reads it.
pub(crate) fn syncs_pasteboard() -> bool {
    let read = Command::new("/usr/bin/defaults")
        .args([
            "read",
            "com.apple.iphonesimulator",
            "PasteboardAutomaticSync",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match read {
        Ok(output) if output.status.success() => {
            is_on(String::from_utf8_lossy(&output.stdout).trim())
        }
        _ => true,
    }
}

/// Reads the value as the daemon does before it makes a simulator (`SimulatorPasteboardSync`).
fn is_on(value: &str) -> bool {
    !["0", "no", "false"].contains(&value.to_ascii_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pasteboards_are_synced_unless_the_setting_says_no() {
        for on in ["1", "YES", "true", ""] {
            assert!(is_on(on), "{on}");
        }
        for off in ["0", "NO", "false"] {
            assert!(!is_on(off), "{off}");
        }
    }
}
