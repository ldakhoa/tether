//! Readings from this Mac. A reading is a sample, not a reservation: the memory figures are the
//! operator's estimates, and only macOS pressure and free disk space are measured.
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

#[cfg(target_os = "macos")]
fn memory() -> (Option<i32>, Option<f64>) {
    let pressure =
        sysctl::<i32>(c"kern.memorystatus_vm_pressure_level").filter(|l| [1, 2, 4].contains(l));
    let bytes = sysctl::<u64>(c"hw.memsize");
    (test_pressure().or(pressure), bytes.map(|b| b as f64 / GB))
}

/// Debug builds only: the end-to-end tests fix the pressure level so they do not depend on how
/// busy the Mac that runs them is. Release builds always read macOS.
#[cfg(all(target_os = "macos", debug_assertions))]
fn test_pressure() -> Option<i32> {
    std::env::var("TETHER_FLEET_TEST_PRESSURE")
        .ok()
        .and_then(|level| level.parse().ok())
        .filter(|level| [1, 2, 4].contains(level))
}

#[cfg(all(target_os = "macos", not(debug_assertions)))]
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

#[cfg(not(target_os = "macos"))]
fn memory() -> (Option<i32>, Option<f64>) {
    (None, None)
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

#[cfg(not(target_os = "macos"))]
pub fn boot_session() -> Option<String> {
    None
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
    let (pressure, memory_gb) = memory();
    let free_disk_gb = rustix::fs::statvfs(state)
        .ok()
        .map(|info| info.f_bavail as f64 * info.f_frsize as f64 / GB);
    Readings {
        pressure,
        memory_gb,
        free_disk_gb,
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "macos")]
    #[test]
    fn this_mac_reports_pressure_memory_and_disk() {
        let readings = super::read(std::path::Path::new("/"));
        assert!(readings.pressure.is_some());
        assert!(readings.memory_gb.is_some_and(|gb| gb > 1.0));
        assert!(readings.free_disk_gb.is_some());
        let boot = super::boot_session().unwrap();
        assert_eq!(boot.len(), 36, "{boot}");
    }
}
