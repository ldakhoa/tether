//! Network conditions: making a device's traffic through the proxy slow, unreliable or offline.
//!
//! An application-level proxy sees connections and requests, not packets, so conditions are
//! applied in those terms:
//!
//! - Bandwidth: every byte the device sends to the proxy (upload) and every byte the proxy
//!   sends back (download) passes a token bucket shared by all of the device's connections. It
//!   counts what crosses the device's own connection, so plain HTTP, decrypted HTTPS (TLS bytes
//!   included) and pass-through tunnels are all limited the same way.
//! - Latency: added once per request, before it is sent to the server, and once per CONNECT,
//!   before the tunnel opens. It stands in for round trips, not for a delay on every packet.
//! - Failure rate: the share of new requests and tunnels that fail with a connection error (the
//!   proxy closes the device's connection with a reset), standing in for packet loss.
//! - Offline: new connections are reset as soon as they arrive, requests and tunnels fail the
//!   same way, and open connections are closed when offline starts.
//!
//! Hosts can narrow all of this to some servers; the rest of the traffic is untouched. Only
//! traffic that goes through Tether's proxy is affected.

use std::future::Future as _;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::time::{Instant, Sleep};
use tokio_util::sync::CancellationToken;

/// The most latency that can be added, so a typo cannot stall a device for hours.
pub const MAX_LATENCY: Duration = Duration::from_secs(60);
/// Bandwidth limits allowed, in kbit/s (1000 bits per second).
pub const BANDWIDTH_RANGE: std::ops::RangeInclusive<u32> = 1..=10_000_000;

/// How a device's traffic through the proxy is degraded. The default changes nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Conditions {
    /// What to call these conditions in the network log, e.g. "3G" or "Custom".
    pub label: String,
    /// Added once per request and once per tunnel.
    pub latency: Duration,
    /// Device-wide download limit in kbit/s; None for no limit.
    pub download_kbps: Option<u32>,
    /// Device-wide upload limit in kbit/s; None for no limit.
    pub upload_kbps: Option<u32>,
    /// Percent (0 to 100) of new requests and tunnels that fail with a connection error.
    pub failure_percent: u8,
    /// Every new connection, request and tunnel fails; open connections are closed.
    pub offline: bool,
    /// Host patterns the conditions apply to; empty for every host. "example.com" matches it
    /// and its subdomains, "*.example.com" only its subdomains.
    pub hosts: Vec<String>,
}

impl Conditions {
    /// Checks the values and tidies the host patterns (trimmed, lowercased, empty ones
    /// dropped). The error is a sentence a person can act on.
    pub fn validated(mut self) -> Result<Self, String> {
        if self.latency > MAX_LATENCY {
            return Err(format!(
                "Latency can be at most {} ms.",
                MAX_LATENCY.as_millis()
            ));
        }
        for (name, value) in [
            ("download", self.download_kbps),
            ("upload", self.upload_kbps),
        ] {
            if let Some(kbps) = value
                && !BANDWIDTH_RANGE.contains(&kbps)
            {
                return Err(format!(
                    "The {name} limit must be from {} to {} kbit/s.",
                    BANDWIDTH_RANGE.start(),
                    BANDWIDTH_RANGE.end()
                ));
            }
        }
        if self.failure_percent > 100 {
            return Err("The failure rate must be from 0 to 100 percent.".into());
        }
        let mut hosts = Vec::new();
        for pattern in &self.hosts {
            let pattern = pattern.trim().trim_end_matches('.').to_ascii_lowercase();
            if pattern.is_empty() {
                continue;
            }
            let name = pattern.strip_prefix("*.").unwrap_or(&pattern);
            let valid = !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | ':' | '_'));
            if !valid {
                return Err(format!(
                    "\"{pattern}\" is not a host pattern. Use a name such as \"example.com\" (it and its subdomains) or \"*.example.com\" (its subdomains)."
                ));
            }
            if !hosts.contains(&pattern) {
                hosts.push(pattern);
            }
        }
        self.hosts = hosts;
        Ok(self)
    }

    /// True when nothing would change: no latency, limits, failures or offline.
    pub fn is_neutral(&self) -> bool {
        self.latency.is_zero()
            && self.download_kbps.is_none()
            && self.upload_kbps.is_none()
            && self.failure_percent == 0
            && !self.offline
    }

    /// True when the conditions cover `host` (a bare name, lowercase or not).
    pub fn applies_to(&self, host: &str) -> bool {
        if self.hosts.is_empty() {
            return true;
        }
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        self.hosts
            .iter()
            .any(|pattern| match pattern.strip_prefix("*.") {
                Some(parent) => is_subdomain(&host, parent),
                None => host == *pattern || is_subdomain(&host, pattern),
            })
    }

    /// The note recorded on a request these conditions slowed, e.g. "3G, +100 ms".
    pub(crate) fn note(&self, added: Duration) -> String {
        let label = if self.label.trim().is_empty() {
            "Network conditions"
        } else {
            self.label.trim()
        };
        let mut parts = vec![label.to_owned()];
        if !added.is_zero() {
            parts.push(format!("+{} ms", added.as_millis()));
        }
        match (self.download_kbps, self.upload_kbps) {
            (None, None) => {}
            (down, up) => parts.push(format!(
                "{} down / {} up kbit/s",
                down.map_or("unlimited".to_owned(), |k| k.to_string()),
                up.map_or("unlimited".to_owned(), |k| k.to_string())
            )),
        }
        parts.join(", ")
    }
}

fn is_subdomain(host: &str, parent: &str) -> bool {
    host.len() > parent.len() + 1
        && host.ends_with(parent)
        && host.as_bytes()[host.len() - parent.len() - 1] == b'.'
}

/// Why a request or tunnel was failed on purpose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    Offline,
    Failure,
}

impl Refusal {
    /// The reason recorded on the request.
    pub fn reason(self, conditions: &Conditions) -> String {
        match self {
            Refusal::Offline => {
                "Offline: Tether's network conditions reset the connection.".to_owned()
            }
            Refusal::Failure => format!(
                "Dropped by Tether's network conditions ({}% failure rate): the connection was reset.",
                conditions.failure_percent
            ),
        }
    }
}

// MARK: Per device

/// One client connection as the shaper sees it: the host it is talking to, and a way to close
/// it.
pub(crate) struct ConnShape {
    host: Mutex<Option<String>>,
    /// Cancelled to close the connection and every task serving it.
    pub token: CancellationToken,
    /// Set when the connection is closed on purpose, so the socket is reset rather than closed
    /// politely, the way a dropped network connection looks to the device.
    reset: AtomicBool,
    /// Work waiting for the device to have received everything written to it so far.
    flush_waiters: Mutex<Vec<FlushWaiter>>,
    has_flush_waiters: AtomicBool,
    closed: AtomicBool,
}

/// Run with true once everything written to the device has been flushed to its socket, or with
/// false when the connection closed first.
type FlushWaiter = Box<dyn FnOnce(bool) + Send>;

impl ConnShape {
    pub fn new(token: CancellationToken) -> Self {
        Self {
            host: Mutex::new(None),
            token,
            reset: AtomicBool::new(false),
            flush_waiters: Mutex::new(Vec::new()),
            has_flush_waiters: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        }
    }

    /// Runs `waiter` once the connection has flushed what was written to it before this call:
    /// with true then, or with false if the connection closes first (at once when it already
    /// has). A throttled connection writes slowly, so this is when the device really had the
    /// last byte.
    pub fn on_flushed(&self, waiter: impl FnOnce(bool) + Send + 'static) {
        {
            let mut waiters = lock(&self.flush_waiters);
            // Checked under the lock, so a close that follows cannot miss this waiter.
            if !self.closed.load(Ordering::Acquire) {
                waiters.push(Box::new(waiter));
                self.has_flush_waiters.store(true, Ordering::Release);
                return;
            }
        }
        waiter(false);
    }

    /// Called when a flush of the connection's socket has finished.
    pub fn flushed(&self) {
        if self.has_flush_waiters.load(Ordering::Acquire) {
            self.run_flush_waiters(true);
        }
    }

    /// Called when the connection is dropped: nothing more will be flushed.
    pub fn close(&self) {
        {
            let _waiters = lock(&self.flush_waiters);
            self.closed.store(true, Ordering::Release);
        }
        self.run_flush_waiters(false);
    }

    fn run_flush_waiters(&self, flushed: bool) {
        let waiters = {
            let mut waiters = lock(&self.flush_waiters);
            self.has_flush_waiters.store(false, Ordering::Release);
            std::mem::take(&mut *waiters)
        };
        for waiter in waiters {
            waiter(flushed);
        }
    }

    pub fn set_host(&self, host: &str) {
        *lock(&self.host) = Some(host.to_owned());
    }

    fn host(&self) -> Option<String> {
        lock(&self.host).clone()
    }

    /// Closes the connection with a reset.
    pub fn reset(&self) {
        self.reset.store(true, Ordering::Relaxed);
        self.token.cancel();
    }

    pub fn wants_reset(&self) -> bool {
        self.reset.load(Ordering::Relaxed)
    }
}

/// A device's conditions and the state that enforces them, shared by all its connections.
pub(crate) struct Shaper {
    /// False when no conditions are set, so connections skip every lock.
    enabled: AtomicBool,
    active: Mutex<Option<Arc<Conditions>>>,
    pub down: Bucket,
    pub up: Bucket,
    rng: Mutex<u64>,
    conns: Mutex<Vec<Weak<ConnShape>>>,
}

impl Shaper {
    pub fn new(seed: u64) -> Self {
        Self {
            enabled: AtomicBool::new(false),
            active: Mutex::new(None),
            down: Bucket::default(),
            up: Bucket::default(),
            rng: Mutex::new(seed),
            conns: Mutex::new(Vec::new()),
        }
    }

    /// The conditions in force, if any.
    pub fn current(&self) -> Option<Arc<Conditions>> {
        if !self.enabled.load(Ordering::Acquire) {
            return None;
        }
        lock(&self.active).clone()
    }

    /// The conditions in force for `host`, if they cover it.
    pub fn for_host(&self, host: &str) -> Option<Arc<Conditions>> {
        self.current().filter(|c| c.applies_to(host))
    }

    /// Puts `conditions` in force (None lifts them). Going offline closes the open
    /// connections it covers.
    pub fn set(&self, conditions: Option<Conditions>) {
        let conditions = conditions.filter(|c| !c.is_neutral()).map(Arc::new);
        let now = Instant::now();
        self.down
            .set_rate(conditions.as_ref().and_then(|c| c.download_kbps), now);
        self.up
            .set_rate(conditions.as_ref().and_then(|c| c.upload_kbps), now);
        *lock(&self.active) = conditions.clone();
        self.enabled.store(conditions.is_some(), Ordering::Release);
        if let Some(conditions) = conditions.filter(|c| c.offline) {
            for conn in self.live_conns() {
                // A connection that has not said where it goes yet is covered only when every
                // host is.
                let covered = match conn.host() {
                    Some(host) => conditions.applies_to(&host),
                    None => conditions.hosts.is_empty(),
                };
                if covered {
                    conn.reset();
                }
            }
        }
    }

    /// Remembers a connection so going offline can close it.
    pub fn register(&self, conn: &Arc<ConnShape>) {
        let mut conns = lock(&self.conns);
        conns.retain(|c| c.strong_count() > 0);
        conns.push(Arc::downgrade(conn));
    }

    fn live_conns(&self) -> Vec<Arc<ConnShape>> {
        lock(&self.conns).iter().filter_map(Weak::upgrade).collect()
    }

    /// The conditions when a connection that has just arrived should be failed straight away:
    /// offline for every host.
    pub fn refusing_new_connections(&self) -> Option<Arc<Conditions>> {
        self.current().filter(|c| c.offline && c.hosts.is_empty())
    }

    /// Whether a new request or tunnel to a host covered by `conditions` fails, and why.
    pub fn refusal(&self, conditions: &Conditions) -> Option<Refusal> {
        if conditions.offline {
            return Some(Refusal::Offline);
        }
        if conditions.failure_percent == 0 {
            return None;
        }
        (self.roll() < u64::from(conditions.failure_percent)).then_some(Refusal::Failure)
    }

    /// A number from 0 to 99 (splitmix64), deterministic for a given seed.
    fn roll(&self) -> u64 {
        let mut state = lock(&self.rng);
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % 100
    }

    /// The connection's bucket for `direction` when bytes on it are limited now.
    pub fn limit(&self, conn: &ConnShape, direction: Direction) -> Option<&Bucket> {
        let conditions = self.current()?;
        let bucket = match direction {
            Direction::Down => &self.down,
            Direction::Up => &self.up,
        };
        if !bucket.is_limited() {
            return None;
        }
        let covered = match conn.host() {
            Some(host) => conditions.applies_to(&host),
            None => conditions.hosts.is_empty(),
        };
        covered.then_some(bucket)
    }
}

/// Which way bytes go, seen from the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    /// From the proxy to the device.
    Down,
    /// From the device to the proxy.
    Up,
}

/// How far ahead of the clock a bucket may run before senders wait: a small burst, so short
/// exchanges are not delayed by rounding while long transfers keep to the rate.
const BURST: Duration = Duration::from_millis(10);

/// A bandwidth limit as a virtual clock: `free_at` is when everything already sent would have
/// left the link at the configured rate. A sender may go when that is no more than [`BURST`]
/// ahead of now, then pushes it on by its bytes' share of a second.
#[derive(Default)]
pub(crate) struct Bucket {
    state: Mutex<BucketState>,
}

#[derive(Default)]
struct BucketState {
    /// Bytes per second; 0 for no limit.
    rate: u64,
    free_at: Option<Instant>,
}

impl Bucket {
    fn set_rate(&self, kbps: Option<u32>, now: Instant) {
        let mut state = lock(&self.state);
        state.rate = kbps.map_or(0, |k| u64::from(k) * 1000 / 8);
        state.free_at = Some(now);
    }

    pub fn is_limited(&self) -> bool {
        lock(&self.state).rate > 0
    }

    /// The most bytes one read or write should move at once: about 20 ms worth, so a transfer
    /// is spread evenly instead of arriving in bursts.
    pub fn chunk(&self) -> usize {
        let rate = lock(&self.state).rate;
        if rate == 0 {
            return usize::MAX;
        }
        usize::try_from(rate / 50)
            .unwrap_or(usize::MAX)
            .clamp(512, 64 * 1024)
    }

    /// Ready when bytes may go now; otherwise arms `sleep` to wake the task when they may.
    pub fn poll_ready(
        &self,
        cx: &mut Context<'_>,
        sleep: &mut Option<Pin<Box<Sleep>>>,
    ) -> Poll<()> {
        loop {
            let now = Instant::now();
            let wait_until = {
                let state = lock(&self.state);
                if state.rate == 0 {
                    return Poll::Ready(());
                }
                match state.free_at {
                    Some(free_at) if free_at > now + BURST => free_at - BURST,
                    _ => {
                        *sleep = None;
                        return Poll::Ready(());
                    }
                }
            };
            match sleep {
                Some(s) if s.deadline() == wait_until => {}
                _ => *sleep = Some(Box::pin(tokio::time::sleep_until(wait_until))),
            }
            if let Some(s) = sleep.as_mut()
                && s.as_mut().poll(cx).is_pending()
            {
                return Poll::Pending;
            }
        }
    }

    /// Counts `bytes` that just went.
    pub fn charge(&self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        let now = Instant::now();
        let mut state = lock(&self.state);
        if state.rate == 0 {
            return;
        }
        let start = state.free_at.map_or(now, |f| f.max(now));
        let nanos = (bytes as u128) * 1_000_000_000 / u128::from(state.rate);
        state.free_at =
            Some(start + Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX)));
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conditions() -> Conditions {
        Conditions {
            label: "Test".into(),
            ..Default::default()
        }
    }

    #[test]
    fn host_patterns_match_names_and_subdomains() {
        let c = Conditions {
            hosts: vec!["example.com".into(), "*.api.test".into()],
            ..conditions()
        };
        assert!(c.applies_to("example.com"));
        assert!(c.applies_to("WWW.Example.com."));
        assert!(!c.applies_to("notexample.com"));
        assert!(c.applies_to("v1.api.test"));
        assert!(!c.applies_to("api.test"));
        assert!(!c.applies_to("other.org"));
        assert!(conditions().applies_to("anything.at.all"));
    }

    #[test]
    fn validation_tidies_hosts_and_rejects_bad_values() {
        let c = Conditions {
            hosts: vec![" Example.COM ".into(), "".into(), "example.com".into()],
            ..conditions()
        }
        .validated()
        .unwrap();
        assert_eq!(c.hosts, ["example.com"]);
        let bad = |c: Conditions| c.validated().unwrap_err();
        assert!(
            bad(Conditions {
                latency: Duration::from_secs(61),
                ..conditions()
            })
            .contains("60000 ms")
        );
        assert!(
            bad(Conditions {
                download_kbps: Some(0),
                ..conditions()
            })
            .contains("download limit")
        );
        assert!(
            bad(Conditions {
                failure_percent: 101,
                ..conditions()
            })
            .contains("failure rate")
        );
        assert!(
            bad(Conditions {
                hosts: vec!["exa mple.com".into()],
                ..conditions()
            })
            .contains("not a host pattern")
        );
    }

    #[test]
    fn notes_say_what_was_added() {
        let c = Conditions {
            label: "3G".into(),
            download_kbps: Some(780),
            ..conditions()
        };
        assert_eq!(
            c.note(Duration::from_millis(100)),
            "3G, +100 ms, 780 down / unlimited up kbit/s"
        );
        assert_eq!(
            Conditions::default().note(Duration::ZERO),
            "Network conditions"
        );
    }

    #[test]
    fn the_failure_rate_is_seeded_and_about_right() {
        let c = Conditions {
            failure_percent: 25,
            ..conditions()
        };
        let a = Shaper::new(7);
        let b = Shaper::new(7);
        let rolls_a: Vec<_> = (0..1000).map(|_| a.refusal(&c)).collect();
        let rolls_b: Vec<_> = (0..1000).map(|_| b.refusal(&c)).collect();
        assert_eq!(rolls_a, rolls_b, "the same seed gives the same failures");
        let failed = rolls_a.iter().filter(|r| r.is_some()).count();
        assert!((200..=300).contains(&failed), "{failed} of 1000 failed");
        assert!(rolls_a.iter().flatten().all(|r| *r == Refusal::Failure));
        let none = Conditions {
            failure_percent: 0,
            ..conditions()
        };
        assert!((0..100).all(|_| a.refusal(&none).is_none()));
        let all = Conditions {
            failure_percent: 100,
            ..conditions()
        };
        assert!((0..100).all(|_| a.refusal(&all).is_some()));
    }

    #[test]
    fn neutral_conditions_switch_the_shaper_off() {
        let shaper = Shaper::new(1);
        shaper.set(Some(conditions()));
        assert!(shaper.current().is_none());
        shaper.set(Some(Conditions {
            latency: Duration::from_millis(5),
            ..conditions()
        }));
        assert!(shaper.current().is_some());
        shaper.set(None);
        assert!(shaper.current().is_none());
    }

    #[tokio::test]
    async fn going_offline_resets_the_connections_it_covers() {
        let shaper = Shaper::new(1);
        let covered = Arc::new(ConnShape::new(CancellationToken::new()));
        covered.set_host("api.example.com");
        let other = Arc::new(ConnShape::new(CancellationToken::new()));
        other.set_host("other.org");
        let unknown = Arc::new(ConnShape::new(CancellationToken::new()));
        for conn in [&covered, &other, &unknown] {
            shaper.register(conn);
        }
        shaper.set(Some(Conditions {
            offline: true,
            hosts: vec!["example.com".into()],
            ..conditions()
        }));
        assert!(covered.token.is_cancelled() && covered.wants_reset());
        assert!(!other.token.is_cancelled());
        assert!(!unknown.token.is_cancelled(), "its host is not known yet");
        assert!(shaper.refusing_new_connections().is_none());
        shaper.set(Some(Conditions {
            offline: true,
            ..conditions()
        }));
        assert!(other.token.is_cancelled() && unknown.token.is_cancelled());
        assert!(shaper.refusing_new_connections().is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_bucket_keeps_to_its_rate() {
        let bucket = Bucket::default();
        let start = Instant::now();
        bucket.set_rate(Some(1000), start); // 125 000 bytes per second
        let mut sleep = None;
        let mut sent = 0usize;
        while sent < 250_000 {
            std::future::poll_fn(|cx| bucket.poll_ready(cx, &mut sleep)).await;
            let n = bucket.chunk().min(250_000 - sent);
            bucket.charge(n);
            sent += n;
        }
        let took = start.elapsed();
        assert!(
            took >= Duration::from_millis(1950) && took <= Duration::from_millis(2010),
            "{took:?}"
        );
    }
}
