//! Readings from this machine. A reading is a sample, not a reservation: the memory figures are
//! the operator's estimates, and only memory pressure and free disk space are measured.
//!
//! Pressure is given in macOS's three levels on every system: 1 is normal, 2 a warning and 4
//! critical. Linux has no such level, so [`linux_pressure`] makes it from how long programs had to
//! wait for memory (`/proc/pressure/memory`) and from how much is left (`MemAvailable`).
use std::path::Path;

use tether_fleet_client::worker::installed::Installed;
use tether_fleet_client::worker::report;

use super::config::WorkersFile;
use super::plan::Readings;

const GB: f64 = (1u64 << 30) as f64;

#[cfg(target_os = "macos")]
fn sysctl<T: Copy + Default>(name: &std::ffi::CStr) -> Option<T> {
    let mut value = T::default();
    let mut size = std::mem::size_of::<T>();
    // SAFETY: `value` is a plain integer of `size` bytes and both pointers live through the call.
    let status = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&mut value as *mut T).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (status == 0 && size == std::mem::size_of::<T>()).then_some(value)
}

/// What the machine says of its memory; the disk is read apart.
#[cfg(target_os = "macos")]
fn memory() -> Readings {
    let pressure =
        sysctl::<i32>(c"kern.memorystatus_vm_pressure_level").filter(|l| [1, 2, 4].contains(l));
    let free = sysctl::<i32>(c"kern.memorystatus_level");
    Readings {
        pressure: test_pressure().or(pressure),
        memory_gb: sysctl::<u64>(c"hw.memsize").map(|b| b as f64 / GB),
        free_percent: free.and_then(percent),
        free_disk_gb: None,
    }
}

#[cfg(target_os = "macos")]
fn percent(value: i32) -> Option<u8> {
    u8::try_from(value).ok().filter(|value| *value <= 100)
}

#[cfg(target_os = "linux")]
fn memory() -> Readings {
    let read = |path| std::fs::read_to_string(path).ok();
    let memory = read("/proc/meminfo").unwrap_or_default();
    let pressure = linux_pressure(&memory, read("/proc/pressure/memory").as_deref());
    let bytes = tether_hub_link::load::physical_memory();
    Readings {
        pressure: test_pressure().or(pressure),
        memory_gb: bytes.map(|b| b as f64 / GB),
        free_percent: linux_free_percent(&memory),
        free_disk_gb: None,
    }
}

/// The share of a Linux machine's memory that programs can still have, from `/proc/meminfo`.
#[cfg(any(target_os = "linux", test))]
fn linux_free_percent(meminfo: &str) -> Option<u8> {
    let (used, total) = tether_hub_link::load::linux_memory(meminfo)?;
    u8::try_from(u128::from(total - used) * 100 / u128::from(total)).ok()
}

/// The pressure level of a Linux machine, from the text of `/proc/meminfo` and, where the kernel
/// keeps it, of `/proc/pressure/memory`. `None` when the memory left cannot be read.
#[cfg(any(target_os = "linux", test))]
fn linux_pressure(meminfo: &str, stalls: Option<&str>) -> Option<i32> {
    let (used, total) = tether_hub_link::load::linux_memory(meminfo)?;
    let left = (total - used) as f64 / total as f64;
    // The share of the last ten seconds in which some, or all, programs waited for memory.
    let stalled = |kind: &str| {
        stalls
            .unwrap_or_default()
            .lines()
            .find_map(|line| line.strip_prefix(kind)?.trim_start().strip_prefix("avg10="))
            .and_then(|rest| rest.split_whitespace().next()?.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    Some(if left < 0.05 || stalled("full") >= 10.0 {
        4
    } else if left < 0.10 || stalled("some") >= 10.0 {
        2
    } else {
        1
    })
}

/// Debug builds only: the end-to-end tests fix the pressure level so they do not depend on how
/// busy the machine that runs them is. Release builds always read the system.
#[cfg(all(any(target_os = "macos", target_os = "linux"), debug_assertions))]
fn test_pressure() -> Option<i32> {
    std::env::var("TETHER_FLEET_TEST_PRESSURE")
        .ok()
        .and_then(|level| level.parse().ok())
        .filter(|level| [1, 2, 4].contains(level))
}

#[cfg(all(any(target_os = "macos", target_os = "linux"), not(debug_assertions)))]
fn test_pressure() -> Option<i32> {
    None
}

/// What is installed on this Mac now.
pub fn installed() -> Installed {
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("TETHER_FLEET_TEST_RUNTIMES") {
        // Debug builds only: the end-to-end tests must not depend on the runtimes of the Mac
        // that runs them.
        let text = std::fs::read_to_string(path).unwrap_or_default();
        return Installed::from_parts(Some(&text), None);
    }
    Installed::read(report::android_sdk())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn memory() -> Readings {
    Readings::default()
}

/// macOS's boot session, a UUID that changes with every restart.
#[cfg(target_os = "macos")]
pub fn boot_session() -> Option<String> {
    let mut value = [0u8; 64];
    let mut size = value.len();
    // SAFETY: the buffer is `size` bytes long and both pointers live through the call.
    let status = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            value.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 || size == 0 || size > value.len() {
        return None;
    }
    let text = std::str::from_utf8(&value[..size])
        .ok()?
        .trim_end_matches('\0');
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        .then(|| text.to_owned())
}

/// The id Linux gives each start of the machine, a UUID as well.
#[cfg(not(target_os = "macos"))]
pub fn boot_session() -> Option<String> {
    let text = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let text = text.trim();
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        .then(|| text.to_owned())
}

/// Tells `tether-fleet component` and the hub's installations about this pool: where its devices
/// are, so that none loses its runtime, and how much disk space it keeps free.
pub fn note_place(file: &WorkersFile) -> bool {
    let keep_free = (file.limits.free_disk_gb * GB) as u64;
    tether_components::state_folder().is_some_and(|folder| {
        tether_components::note_place(&folder, &file.state, Some(keep_free)).is_ok()
    })
}

pub fn read(state: &Path) -> Readings {
    let free_disk_gb = rustix::fs::statvfs(state)
        .ok()
        .map(|info| info.f_bavail as f64 * info.f_frsize as f64 / GB);
    Readings {
        free_disk_gb,
        ..memory()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_linux_machine_says_how_short_of_memory_it_is_in_the_same_levels() {
        let memory = |available: u64| {
            format!("MemTotal:       1000 kB\nMemFree:  1 kB\nMemAvailable:    {available} kB\n")
        };
        let stalls = |some: &str, full: &str| {
            format!(
                "some avg10={some} avg60=0.00 avg300=0.00 total=12\n\
                 full avg10={full} avg60=0.00 avg300=0.00 total=3\n"
            )
        };
        let level =
            |available, stalls: Option<&str>| super::linux_pressure(&memory(available), stalls);
        assert_eq!(level(600, Some(&stalls("0.00", "0.00"))), Some(1));
        assert_eq!(level(600, None), Some(1), "a kernel without the figures");
        assert_eq!(level(90, None), Some(2));
        assert_eq!(level(40, None), Some(4));
        assert_eq!(level(600, Some(&stalls("14.50", "2.00"))), Some(2));
        assert_eq!(level(600, Some(&stalls("40.00", "11.00"))), Some(4));
        assert_eq!(super::linux_pressure("", None), None);
        assert_eq!(super::linux_free_percent(&memory(195)), Some(19));
        assert_eq!(super::linux_free_percent(""), None);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn this_machine_reports_pressure_memory_and_disk() {
        let readings = super::read(std::path::Path::new("/"));
        assert!(readings.pressure.is_some());
        assert!(readings.memory_gb.is_some_and(|gb| gb > 1.0));
        assert!(readings.free_disk_gb.is_some());
        let boot = super::boot_session().unwrap();
        assert_eq!(boot.len(), 36, "{boot}");
    }
}
