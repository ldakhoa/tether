//! A mark that the connections of one computer share, so that a hub can tell that a Mac without
//! room for one new device has none for its other slots either, and counts its load once.
//!
//! It is a digest of the random number the kernel draws at each start. It names no hardware, says
//! nothing about the computer and is another one after a restart.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// The length of a mark: 16 bytes in base64.
const LENGTH: usize = 22;

/// The mark of this computer, or None where the kernel has no such number.
pub fn mark() -> Option<String> {
    let start = this_start()?;
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    context.update(b"tether fleet machine\0");
    context.update(start.trim().as_bytes());
    Some(URL_SAFE_NO_PAD.encode(&context.finish().as_ref()[..16]))
}

/// Whether `text` can be a mark. A hub drops any other.
pub fn valid(text: &str) -> bool {
    text.len() == LENGTH
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

#[cfg(target_os = "macos")]
fn this_start() -> Option<String> {
    let mut text = [0u8; 64];
    let mut size = text.len();
    // SAFETY: `text` has room for `size` bytes, the name ends with a zero, and the kernel writes
    // no more than `size` and says how much it wrote.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            text.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    let text = std::ffi::CStr::from_bytes_until_nul(text.get(..size)?).ok()?;
    let text = text.to_str().ok()?;
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(target_os = "linux")]
fn this_start() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn this_start() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_connection_of_this_computer_has_the_same_mark() {
        let mark = mark().expect("a mark on macOS and Linux");
        assert!(valid(&mark));
        assert_eq!(super::mark(), Some(mark.clone()));
        // The number itself is not told.
        assert!(!this_start().unwrap().contains(&mark));
    }

    #[test]
    fn nothing_else_is_taken_for_one() {
        for bad in ["", "a", "a/bcdefghijklmnopqrstu", "abcdefghijklmnopqrstuvw"] {
            assert!(!valid(bad), "{bad}");
        }
    }
}
