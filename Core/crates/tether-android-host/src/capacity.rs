//! Whether the machine has room for one emulator right now. Asked before a virtual device is
//! made and again before its emulator starts: an emulator that fills the disk or pushes the
//! machine out of memory takes every other program on it down too.

use std::ffi::CString;
use std::path::Path;

use crate::HostError;

/// Free disk space below which no emulator starts, as on a Mac worker.
pub const DISK_FLOOR: u64 = 4 << 30;
/// Free disk space one emulator may come to use: the data it writes and its cache.
pub const DISK_COMFORT: u64 = 8 << 30;
/// macOS's memory pressure level for "critical".
const CRITICAL_PRESSURE: u64 = 4;

/// What the machine says it has; `None` where it does not say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Room {
    pub free_disk: Option<u64>,
    /// macOS: 1 normal, 2 warning, 4 critical.
    pub memory_pressure: Option<u64>,
    /// Linux: the memory a new program can use without swapping.
    pub available_memory: Option<u64>,
}

impl Room {
    /// The room now, with disk space measured where `folder` is.
    pub fn now(folder: &Path) -> Self {
        Self {
            free_disk: free_disk(folder),
            memory_pressure: sysctl_u64("kern.memorystatus_vm_pressure_level"),
            available_memory: meminfo("MemAvailable:"),
        }
    }

    /// Refuses when there is no room for an emulator with `memory_mb` of memory.
    pub fn check(&self, memory_mb: u32) -> Result<(), HostError> {
        if let Some(free) = self.free_disk
            && free < DISK_FLOOR
        {
            return Err(HostError::Setup(format!(
                "Not enough disk space to start an emulator: {} MiB free, and it needs {} GiB. \
                 Free some on the worker's disk.",
                free >> 20,
                DISK_FLOOR >> 30
            )));
        }
        if self
            .memory_pressure
            .is_some_and(|level| level >= CRITICAL_PRESSURE)
        {
            return Err(HostError::Setup(
                "This Mac is almost out of memory. Try again when memory is available.".into(),
            ));
        }
        if let Some(available) = self.available_memory
            && available < u64::from(memory_mb) << 20
        {
            return Err(HostError::Setup(format!(
                "Not enough memory to start an emulator: {} MiB available, and it takes \
                 {memory_mb} MiB. Try again when memory is available, or ask for less.",
                available >> 20
            )));
        }
        Ok(())
    }
}

/// Free disk space where `folder` is, or where the nearest folder above it that exists is.
pub fn free_disk(folder: &Path) -> Option<u64> {
    let existing = folder.ancestors().find(|ancestor| ancestor.exists())?;
    free_disk_at(existing)
}

/// Space on an existing filesystem. A missing engine root must never count the space on its
/// parent, which may be a different disk.
pub(crate) fn free_disk_at(folder: &Path) -> Option<u64> {
    let path = CString::new(folder.as_os_str().as_encoded_bytes()).ok()?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is a valid C string and `stats` is written by statvfs before it is read.
    let stats = unsafe {
        if libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) != 0 {
            return None;
        }
        stats.assume_init()
    };
    #[allow(clippy::unnecessary_cast)]
    (stats.f_bavail as u64).checked_mul(stats.f_frsize as u64)
}

/// The machine's memory in bytes.
pub fn total_memory() -> Option<u64> {
    sysctl_u64("hw.memsize").or_else(|| meminfo("MemTotal:"))
}

/// One line of Linux's `/proc/meminfo`, in bytes; `None` on macOS, which has no such file.
fn meminfo(label: &str) -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    info.lines()
        .find_map(|line| line.strip_prefix(label))
        .and_then(|value| {
            value
                .trim()
                .trim_end_matches("kB")
                .trim()
                .parse::<u64>()
                .ok()
        })
        .map(|kib| kib * 1024)
}

#[cfg(target_os = "macos")]
pub(crate) fn sysctl_u64(name: &str) -> Option<u64> {
    let name = CString::new(name).ok()?;
    let mut value: u64 = 0;
    let mut size = std::mem::size_of::<u64>();
    // SAFETY: `value` is a u64 with `size` bytes; sysctlbyname writes at most `size` bytes.
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&mut value as *mut u64).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    // A 32-bit answer fills only the low half.
    Some(if size == 4 {
        value & 0xFFFF_FFFF
    } else {
        value
    })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn sysctl_u64(_name: &str) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_without_disk_or_memory_and_says_which() {
        let enough = Room {
            free_disk: Some(DISK_FLOOR),
            memory_pressure: Some(2),
            available_memory: Some(2048 << 20),
        };
        enough.check(2048).unwrap();
        // A machine that says nothing is not refused.
        Room::default().check(2048).unwrap();
        for (room, part) in [
            (
                Room {
                    free_disk: Some(DISK_FLOOR - 1),
                    ..enough
                },
                "disk space",
            ),
            (
                Room {
                    memory_pressure: Some(4),
                    ..enough
                },
                "out of memory",
            ),
            (
                Room {
                    available_memory: Some((2048 << 20) - 1),
                    ..enough
                },
                "2048 MiB",
            ),
        ] {
            let error = room.check(2048).unwrap_err().to_string();
            assert!(error.contains(part), "{error}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reading_disk_space_does_not_require_listing_the_engine_folder() {
        use std::os::unix::fs::DirBuilderExt;
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("engine");
        std::fs::DirBuilder::new()
            .mode(0o000)
            .create(&root)
            .unwrap();
        assert!(root.is_dir());
        assert!(free_disk_at(&root).is_some());
        std::fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn measures_this_machine() {
        let folder = tempfile::tempdir().unwrap();
        // The folder need not exist yet.
        let room = Room::now(&folder.path().join("not/made/yet"));
        assert!(room.free_disk.is_some());
        assert!(free_disk_at(&folder.path().join("not/made/yet")).is_none());
        assert!(room.memory_pressure.is_some() || room.available_memory.is_some());
        assert!(total_memory().unwrap() > 1 << 30);
    }
}
