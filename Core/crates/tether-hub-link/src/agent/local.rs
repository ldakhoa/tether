//! A local test driver must see the same simulator or AVD as the Mac holding the lease.
//! This is a locality check between trusted processes, not a substitute for authorization.
use std::sync::{Arc, OnceLock};
use std::task::{Context, Wake, Waker};
use std::time::Duration;

use ring::hmac;
use tokio::time::Instant;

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
    enabled: bool,
    renewals: u64,
    peak: Option<Renewal>,
    pub(super) end: Option<super::SessionEnd>,
}

impl LeaseTrace {
    pub(super) fn new() -> Self {
        Self {
            enabled: timing_enabled(),
            ..Self::default()
        }
    }

    /// Observe the slowest attempt without doing any I/O on the renewal path.
    /// A wake is a request to poll again, not evidence that access was granted.
    pub(super) async fn renew(
        &mut self,
        limit: Duration,
        work: impl Future<Output = bool>,
    ) -> std::io::Result<bool> {
        if !self.enabled {
            return super::with_deadline(limit, work).await;
        }
        let start = Instant::now();
        let first = Arc::new(OnceLock::new());
        let mut sample = Renewal::default();
        tokio::pin!(work);
        let observed = std::future::poll_fn(|cx| {
            let before = Instant::now();
            let waker = Waker::from(Arc::new(RenewalWake {
                first: first.clone(),
                parent: cx.waker().clone(),
            }));
            let result = work.as_mut().poll(&mut Context::from_waker(&waker));
            sample.polls += 1;
            sample.poll_time += before.elapsed();
            sample.ready = result.is_ready();
            result
        });
        let result = super::provider_until(start + limit, observed).await;
        sample.first_wake = first
            .get()
            .map(|wake| wake.saturating_duration_since(start));
        sample.elapsed = start.elapsed();
        self.renewals += 1;
        if self
            .peak
            .as_ref()
            .is_none_or(|old| sample.elapsed >= old.elapsed)
        {
            self.peak = Some(sample);
        }
        result
    }
}

#[derive(Clone, Copy, Default)]
struct Renewal {
    elapsed: Duration,
    polls: u64,
    poll_time: Duration,
    first_wake: Option<Duration>,
    ready: bool,
}

struct RenewalWake {
    first: Arc<OnceLock<Instant>>,
    parent: Waker,
}

impl Wake for RenewalWake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.first.get_or_init(Instant::now);
        self.parent.wake_by_ref();
    }
}

impl Drop for LeaseTrace {
    fn drop(&mut self) {
        if self.enabled {
            use std::io::Write;
            let mut log = std::io::stderr().lock();
            let count = self.renewals;
            let mut peak = 0;
            if let Some(sample) = &self.peak {
                peak = sample.elapsed.as_micros();
                let wake = sample
                    .first_wake
                    .map_or_else(|| "-".into(), |t| t.as_micros().to_string());
                let _ = writeln!(
                    log,
                    "Fleet renewal {peak} {} {} {wake} {}",
                    sample.polls,
                    sample.poll_time.as_micros(),
                    u8::from(sample.ready)
                );
            }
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

    #[tokio::test(start_paused = true)]
    async fn renewal_records_wake_even_if_runtime_resumes_at_the_deadline() {
        let mut trace = LeaseTrace {
            enabled: true,
            ..Default::default()
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            let attempt = trace.renew(Duration::from_secs(4), async { rx.await.unwrap() });
            tokio::pin!(attempt);
            std::future::poll_fn(|cx| {
                assert!(attempt.as_mut().poll(cx).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
            tokio::time::advance(Duration::from_secs(1)).await;
            tx.send(true).unwrap();
            tokio::time::advance(Duration::from_secs(3)).await;
            assert_eq!(
                attempt.await.unwrap_err().kind(),
                std::io::ErrorKind::TimedOut
            );
        }
        assert!(
            !trace
                .renew(Duration::from_secs(4), async { false })
                .await
                .unwrap()
        );
        trace.enabled = false;
        let sample = trace.peak.as_ref().unwrap();
        assert_eq!(trace.renewals, 2);
        assert_eq!(sample.first_wake, Some(Duration::from_secs(1)));
        assert_eq!(sample.polls, 1);
        assert!(!sample.ready);
        assert_eq!(sample.elapsed, Duration::from_secs(4));
    }

    #[tokio::test(start_paused = true)]
    async fn traced_renewal_forwards_wake_and_preserves_the_result() {
        let mut trace = LeaseTrace {
            enabled: true,
            ..Default::default()
        };
        let result = trace
            .renew(Duration::from_secs(4), async {
                tokio::time::sleep(Duration::from_millis(25)).await;
                true
            })
            .await;
        trace.enabled = false;
        assert!(result.unwrap());
        let sample = trace.peak.as_ref().unwrap();
        assert!(sample.ready);
        assert!(sample.polls >= 2);
        assert!(sample.first_wake.is_some());
    }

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
