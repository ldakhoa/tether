//! Per-device capture state: status, certificate trust and pinned hosts.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::watch;

use crate::conditions::Shaper;
use crate::model::{CaptureStatus, CertificateTrust};

/// How many refusals in a row, after the device has trusted Tether, mark a host as pinned.
const PIN_AFTER_REFUSALS: u32 = 2;

/// What the device's HTTPS handshakes say about Tether's certificate.
#[derive(Default, Debug)]
pub(crate) struct TrustTracker {
    trusted: bool,
    refused: bool,
    /// Refusals in a row per host, counted only once the device trusts Tether.
    refusals: HashMap<String, u32>,
    pinned: HashSet<String>,
}

impl TrustTracker {
    pub fn trust(&self) -> CertificateTrust {
        if self.trusted {
            CertificateTrust::Trusted
        } else if self.refused {
            CertificateTrust::Rejected
        } else {
            CertificateTrust::Unknown
        }
    }

    /// An intercepted handshake with `host` succeeded.
    pub fn accepted(&mut self, host: &str) {
        self.trusted = true;
        self.refusals.remove(host);
    }

    /// The device refused Tether's certificate for `host`.
    pub fn refused(&mut self, host: &str) {
        self.refused = true;
        if self.trusted {
            let count = self.refusals.entry(host.to_owned()).or_default();
            *count += 1;
            if *count >= PIN_AFTER_REFUSALS {
                self.pinned.insert(host.to_owned());
            }
        }
    }

    /// True when connections to `host` should pass through unread.
    pub fn is_pinned(&self, host: &str) -> bool {
        self.pinned.contains(host)
    }
}

/// One device's status, trust and network conditions, shared by its listener and the engine.
pub(crate) struct DeviceState {
    pub id: String,
    status: watch::Sender<CaptureStatus>,
    trust: Mutex<TrustTracker>,
    /// The network conditions applied to the device's traffic; `seed` drives its failures.
    pub shaper: Arc<Shaper>,
}

impl DeviceState {
    pub fn new(id: &str, seed: u64) -> Self {
        Self {
            id: id.to_owned(),
            status: watch::Sender::new(CaptureStatus::idle(id)),
            trust: Mutex::default(),
            shaper: Arc::new(Shaper::new(seed)),
        }
    }

    fn trust(&self) -> MutexGuard<'_, TrustTracker> {
        self.trust.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self) -> CaptureStatus {
        self.status.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<CaptureStatus> {
        self.status.subscribe()
    }

    pub fn change_status(&self, change: impl FnOnce(&mut CaptureStatus)) {
        self.status.send_if_modified(|status| {
            let before = status.clone();
            change(status);
            *status != before
        });
    }

    /// Forgets trust, pinned hosts, seen traffic and certificate downloads: capture is starting
    /// again.
    pub fn reset(&self) {
        *self.trust() = TrustTracker::default();
        self.change_status(|s| {
            s.has_seen_traffic = false;
            s.has_downloaded_certificate = false;
            s.certificate_trust = CertificateTrust::Unknown;
        });
    }

    pub fn saw_traffic(&self) {
        self.change_status(|s| s.has_seen_traffic = true);
    }

    /// A client fetched the root certificate from this device's listener.
    pub fn downloaded_certificate(&self) {
        self.change_status(|s| s.has_downloaded_certificate = true);
    }

    pub fn is_pinned(&self, host: &str) -> bool {
        self.trust().is_pinned(host)
    }

    pub fn handshake_accepted(&self, host: &str) {
        let trust = {
            let mut tracker = self.trust();
            tracker.accepted(host);
            tracker.trust()
        };
        self.change_status(|s| s.certificate_trust = trust);
    }

    pub fn handshake_refused(&self, host: &str) {
        let trust = {
            let mut tracker = self.trust();
            tracker.refused(host);
            tracker.trust()
        };
        self.change_status(|s| s.certificate_trust = trust);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_follows_handshakes() {
        let mut t = TrustTracker::default();
        assert_eq!(t.trust(), CertificateTrust::Unknown);
        t.refused("a.com");
        t.refused("a.com");
        t.refused("a.com");
        assert_eq!(t.trust(), CertificateTrust::Rejected);
        // Not trusted yet: keep trying to intercept.
        assert!(!t.is_pinned("a.com"));
        t.accepted("b.com");
        assert_eq!(t.trust(), CertificateTrust::Trusted);
        t.refused("b.com");
        assert_eq!(t.trust(), CertificateTrust::Trusted);
    }

    #[test]
    fn two_refusals_in_a_row_after_trust_pin_a_host() {
        let mut t = TrustTracker::default();
        t.accepted("ok.com");
        t.refused("pinned.com");
        assert!(!t.is_pinned("pinned.com"));
        t.accepted("pinned.com");
        t.refused("pinned.com");
        assert!(
            !t.is_pinned("pinned.com"),
            "a success in between resets the count"
        );
        t.refused("pinned.com");
        assert!(t.is_pinned("pinned.com"));
        assert!(!t.is_pinned("ok.com"));
    }

    #[test]
    fn reset_forgets_everything() {
        let d = DeviceState::new("x", 0);
        d.saw_traffic();
        d.downloaded_certificate();
        assert!(d.status().has_downloaded_certificate);
        d.handshake_accepted("a");
        d.handshake_refused("b");
        d.handshake_refused("b");
        assert!(d.is_pinned("b"));
        d.reset();
        assert!(!d.is_pinned("b"));
        let s = d.status();
        assert!(!s.has_seen_traffic);
        assert!(!s.has_downloaded_certificate);
        assert_eq!(s.certificate_trust, CertificateTrust::Unknown);
    }
}
