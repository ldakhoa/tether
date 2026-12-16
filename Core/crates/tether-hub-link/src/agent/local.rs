//! A local test driver must see the same simulator or AVD as the Mac holding the lease.
//! This is a locality check between trusted processes, not a substitute for authorization.
use ring::hmac;

pub const CHECK: &str = "check_local_device";
pub const CHECK_SHUTDOWN: &str = "check_local_shutdown_device";

fn timing_enabled() -> bool {
    cfg!(debug_assertions)
        && std::env::var_os("TETHER_TEST_PROOF_TIMING").as_deref() == Some("1".as_ref())
}

// One record per claimed circuit, even if the connector drops its future.
// A requested disconnect does not establish successful provider cleanup.
#[derive(Default)]
pub(super) struct LeaseTrace {
    pub(super) enabled: bool,
    renewals: u64,
    peak_us: u128,
    pub(super) end: Option<super::SessionEnd>,
}

impl LeaseTrace {
    pub(super) fn new() -> Self {
        Self {
            enabled: timing_enabled(),
            ..Self::default()
        }
    }

    pub(super) fn observe(&mut self, elapsed: std::time::Duration) {
        self.renewals += 1;
        self.peak_us = self.peak_us.max(elapsed.as_micros());
    }
}

impl Drop for LeaseTrace {
    fn drop(&mut self) {
        if self.enabled {
            use std::io::Write;
            let mut log = std::io::stderr().lock();
            let (count, peak) = (self.renewals, self.peak_us);
            let _ = match &self.end {
                Some(end) => writeln!(log, "Fleet lease {end:?} {count} {peak}"),
                None => writeln!(log, "Fleet lease Interrupted {count} {peak}"),
            };
        }
    }
}

/// Debug fixture only. Each side times its own work, with no request data or
/// clock synchronization across processes. Never let a log write error abort a lease.
pub struct ProofTimer(Option<std::time::Instant>);

impl ProofTimer {
    pub fn start(tool: &str) -> Self {
        let enabled = matches!(tool, CHECK | CHECK_SHUTDOWN) && timing_enabled();
        let timer = Self(enabled.then(std::time::Instant::now));
        timer.mark("received");
        timer
    }

    pub fn mark(&self, stage: &'static str) {
        if let Some(start) = self.0 {
            use std::io::Write;
            let elapsed = start.elapsed().as_micros();
            let _ = writeln!(std::io::stderr(), "Fleet proof {stage} {elapsed}");
        }
    }
}

#[cfg(target_os = "macos")]
fn session() -> Option<([u8; 36], u32)> {
    let mut bytes = [0u8; 64];
    let mut size = bytes.len();
    // SAFETY: the writable buffer has exactly size bytes. The request has no input.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            bytes.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0
        || !(36..=37).contains(&size)
        || !bytes[..36]
            .iter()
            .all(|c| c.is_ascii_hexdigit() || *c == b'-')
    {
        return None;
    }
    // SAFETY: geteuid has no arguments or preconditions.
    Some((bytes[..36].try_into().ok()?, unsafe { libc::geteuid() }))
}

#[cfg(not(target_os = "macos"))]
fn session() -> Option<([u8; 36], u32)> {
    None
}

fn digest(boot: &[u8], user: u32, device: &str, nonce: &str) -> Option<String> {
    if nonce.len() != 32 || !nonce.bytes().all(|c| c.is_ascii_hexdigit()) || device.is_empty() {
        return None;
    }
    let key = hmac::Key::new(hmac::HMAC_SHA256, boot);
    let data = format!("tether-local-v1/{user}/{nonce}/{device}");
    let tag = hmac::sign(&key, data.as_bytes());
    let mut output = String::with_capacity(64);
    use std::fmt::Write;
    for byte in tag.as_ref() {
        write!(output, "{byte:02x}").ok()?;
    }
    Some(output)
}

/// Only a per-request tag crosses the hub. The boot UUID, uid and device ID stay local.
pub fn proof(device: &str, nonce: &str) -> Option<String> {
    let (boot, user) = session()?;
    digest(&boot, user, device, nonce)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identical_avd_names_are_scoped_to_one_user_and_boot() {
        let nonce = "1".repeat(32);
        let tag = digest(b"mac-a", 501, "Pixel", &nonce).unwrap();
        for other in [
            digest(b"mac-b", 501, "Pixel", &nonce),
            digest(b"mac-a", 502, "Pixel", &nonce),
            digest(b"mac-a", 501, "Pixel2", &nonce),
            digest(b"mac-a", 501, "Pixel", &"2".repeat(32)),
        ] {
            assert_ne!(other.unwrap(), tag);
        }
        assert!(digest(b"mac-a", 501, "Pixel", "").is_none());
        assert!(digest(b"mac-a", 501, "Pixel", &"!".repeat(32)).is_none());
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn reads_a_stable_local_boot_session() {
        let nonce = "a".repeat(32);
        let expected = proof("Pixel", &nonce).unwrap();
        assert_eq!(expected.len(), 64);
        assert_eq!(proof("Pixel", &nonce).unwrap(), expected);
    }
}
