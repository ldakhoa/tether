//! The host's pairing window and its rate limits.
//!
//! The Mac app opens a timed pairing window, which
//! [`PairingGate::open`] models: it makes a fresh 6-digit code that lasts a few minutes. Then:
//!
//! - one attempt at a time, so guesses cannot run in parallel;
//! - after a wrong code the next attempt waits 1 s, 2 s, 4 s… (at most a minute);
//! - after [`MAX_ATTEMPTS_PER_CODE`] wrong codes the code is spent and the person has to start
//!   again on the Mac;
//! - a successful pairing spends the code too.
//!
//! A serve session instead uses a reusable random token with the same failure limits.
//!
//! An attacker on the network therefore gets at most 5 guesses per code out of a million, and
//! SPAKE2 makes sure a guess can only be tested by actually connecting.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::crypto::fill_random;
use crate::error::Rejection;

pub const CODE_DIGITS: usize = 6;
pub const MAX_ATTEMPTS_PER_CODE: u32 = 5;
pub const CODE_LIFETIME: Duration = Duration::from_secs(5 * 60);
const MAX_DELAY: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingOffer {
    pub code: String,
    pub expires_in: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingStatus {
    Closed,
    Open {
        code: String,
        expires_in: Option<Duration>,
        attempts_left: u32,
    },
    /// A wrong code was entered; the next attempt is allowed after `retry_in`.
    CoolingDown {
        code: String,
        retry_in: Duration,
        attempts_left: u32,
    },
    /// The code was used up by wrong attempts or expired.
    Spent,
}

#[derive(Debug)]
struct Offer {
    code: String,
    expires_at: Option<Instant>,
    attempts_left: u32,
}

#[derive(Debug, Default)]
struct State {
    offer: Option<Offer>,
    spent: bool,
    in_flight: bool,
    generation: u64,
    consecutive_failures: u32,
    retry_at: Option<Instant>,
}

#[derive(Debug, Default)]
pub struct PairingGate {
    state: Mutex<State>,
}

/// One pairing attempt in progress. Dropping it without [`PairingTicket::succeeded`] counts as a
/// wrong code, so an abandoned attempt costs the attacker as much as a failed one.
#[derive(Debug)]
pub struct PairingTicket {
    gate: Arc<PairingGate>,
    code: String,
    generation: u64,
    finished: bool,
}

impl PairingGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens pairing with a new code, replacing any earlier one.
    pub fn open(&self) -> PairingOffer {
        self.open_at(Instant::now())
    }

    pub fn open_at(&self, now: Instant) -> PairingOffer {
        self.open_for(now, CODE_LIFETIME)
    }

    pub fn open_for(&self, now: Instant, lifetime: Duration) -> PairingOffer {
        let code = random_code();
        self.install(code.clone(), Some(now + lifetime));
        PairingOffer {
            code,
            expires_in: lifetime,
        }
    }

    /// Seven independent six-digit groups give ~139 bits of entropy while passing
    /// through the same numeric normalization as a manually entered code.
    pub fn open_session(&self) -> String {
        let token: String = (0..7).map(|_| random_code()).collect();
        self.install(token.clone(), None);
        token
    }

    fn install(&self, code: String, expires_at: Option<Instant>) {
        let mut state = self.lock();
        state.generation = state.generation.wrapping_add(1);
        state.in_flight = false;
        state.offer = Some(Offer {
            code,
            expires_at,
            attempts_left: MAX_ATTEMPTS_PER_CODE,
        });
        state.spent = false;
        state.consecutive_failures = 0;
        state.retry_at = None;
    }

    pub fn close(&self) {
        let mut state = self.lock();
        state.offer = None;
        state.spent = false;
    }

    /// Which opening of the gate the current code belongs to: every `open`, `open_for` and
    /// `open_session` starts a new one, and closing does not. A client that pairs reports the
    /// generation of the code it used ([`HostConnection::paired_generation`]), so a host can tell
    /// who that code was opened for. A host that opens the gate from several threads reads this
    /// under the same lock as the opening.
    ///
    /// [`HostConnection::paired_generation`]: crate::connection::HostConnection::paired_generation
    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    pub fn status(&self) -> PairingStatus {
        self.status_at(Instant::now())
    }

    pub fn status_at(&self, now: Instant) -> PairingStatus {
        let mut state = self.lock();
        Self::expire(&mut state, now);
        match &state.offer {
            None if state.spent => PairingStatus::Spent,
            None => PairingStatus::Closed,
            Some(offer) => match state.retry_at {
                Some(at) if at > now => PairingStatus::CoolingDown {
                    code: offer.code.clone(),
                    retry_in: at - now,
                    attempts_left: offer.attempts_left,
                },
                _ => PairingStatus::Open {
                    code: offer.code.clone(),
                    expires_in: offer
                        .expires_at
                        .map(|end| end.saturating_duration_since(now)),
                    attempts_left: offer.attempts_left,
                },
            },
        }
    }

    /// Reserves the one attempt slot, or says why not.
    pub fn begin(self: &Arc<Self>, now: Instant) -> Result<PairingTicket, Rejection> {
        let mut state = self.lock();
        Self::expire(&mut state, now);
        let Some(offer) = &state.offer else {
            return Err(Rejection::PairingNotOpen);
        };
        if state.in_flight {
            return Err(Rejection::PairingBusy);
        }
        if let Some(at) = state.retry_at
            && at > now
        {
            return Err(Rejection::RateLimited {
                retry_after_ms: (at - now).as_millis() as u64,
            });
        }
        let code = offer.code.clone();
        state.in_flight = true;
        Ok(PairingTicket {
            gate: Arc::clone(self),
            code,
            generation: state.generation,
            finished: false,
        })
    }

    fn finish(&self, generation: u64, success: bool, now: Instant) -> bool {
        let mut state = self.lock();
        // Rotation invalidates outstanding handshakes without charging their attempts
        // to the replacement token or releasing its reserved slot.
        if generation != state.generation || state.offer.is_none() {
            return false;
        }
        state.in_flight = false;
        if success {
            if state
                .offer
                .as_ref()
                .is_some_and(|offer| offer.expires_at.is_some())
            {
                state.offer = None;
            }
            state.spent = false;
            state.consecutive_failures = 0;
            state.retry_at = None;
            return true;
        }
        state.consecutive_failures += 1;
        let delay =
            Duration::from_secs(1 << (state.consecutive_failures - 1).min(6)).min(MAX_DELAY);
        state.retry_at = Some(now + delay);
        if let Some(offer) = &mut state.offer {
            offer.attempts_left = offer.attempts_left.saturating_sub(1);
            if offer.attempts_left == 0 {
                state.offer = None;
                state.spent = true;
            }
        }
        false
    }

    fn expire(state: &mut State, now: Instant) {
        if let Some(offer) = &state.offer
            && offer.expires_at.is_some_and(|end| end <= now)
        {
            state.offer = None;
            state.spent = true;
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl PairingTicket {
    pub fn code(&self) -> &str {
        &self.code
    }

    /// The gate's generation when this attempt began. The attempt succeeds only if the gate has
    /// not been opened again since.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn succeeded(mut self) -> bool {
        self.finished = true;
        self.gate.finish(self.generation, true, Instant::now())
    }

    pub fn failed(mut self, now: Instant) {
        self.finished = true;
        self.gate.finish(self.generation, false, now);
    }
}

impl Drop for PairingTicket {
    fn drop(&mut self) {
        if !self.finished {
            self.gate.finish(self.generation, false, Instant::now());
        }
    }
}

/// A uniformly random code of [`CODE_DIGITS`] digits.
fn random_code() -> String {
    const LIMIT: u32 = 1_000_000;
    // Rejection sampling keeps every code equally likely.
    let zone = u32::MAX - u32::MAX % LIMIT;
    loop {
        let mut bytes = [0u8; 4];
        fill_random(&mut bytes);
        let value = u32::from_le_bytes(bytes);
        if value < zone {
            return format!("{:06}", value % LIMIT);
        }
    }
}

/// Keeps the digits of what a person typed ("123 456", "123-456").
pub fn normalize_code(input: &str) -> String {
    input.chars().filter(char::is_ascii_digit).collect()
}

/// What a QR code on the Mac carries:
/// `tether-remote://pair?v=1&host=<id>&code=<digits>&name=<name>`, then optionally `addr=<host>:<port>`
/// once for each address the Mac's remote control listener may be reached at, in the order to try
/// them (see [`PairingAddress`]).
///
/// The addresses only say where to try when Bonjour finds nothing, as on a Tailscale tailnet: the
/// code and the Mac's key still decide whom the device pairs with. They kept `v=1` because a parser
/// that predates them skips parameters it does not know, so an older app still pairs on the local
/// network from a link that carries them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingLink {
    pub host_id: String,
    pub host_name: String,
    pub code: String,
    /// Where to reach the Mac, at most [`MAX_PAIRING_ADDRESSES`], without repeats.
    pub addresses: Vec<PairingAddress>,
}

/// The most addresses a pairing link carries; any after that are left out when it is written and
/// skipped when it is read.
pub const MAX_PAIRING_ADDRESSES: usize = 6;

/// A host and port to try for a Mac's remote control listener.
///
/// `host` is a DNS name (lowercase, without a trailing dot), an IPv4 address, or an IPv6 address in
/// brackets (`[fd7a:115c:a1e0::5]`), as it appears in a URL. [`PairingAddress::new`] is the only way
/// to make one, so every address in a [`PairingLink`] passed that check.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PairingAddress {
    pub host: String,
    pub port: u16,
}

impl PairingAddress {
    /// The address if `host` is a DNS name, an IPv4 address or an IPv6 address (with or without
    /// brackets, without a scope) and `port` is not 0. Surrounding space and letter case are
    /// ignored.
    pub fn new(host: &str, port: u16) -> Option<PairingAddress> {
        if port == 0 {
            return None;
        }
        Some(PairingAddress {
            host: normalize_host(host)?,
            port,
        })
    }

    /// Reads `host:port`, or `[v6]:port` for an IPv6 address.
    pub fn parse(text: &str) -> Option<PairingAddress> {
        let text = text.trim();
        let (host, port) = if let Some(rest) = text.strip_prefix('[') {
            let (inner, after) = rest.split_once(']')?;
            (format!("[{inner}]"), after.strip_prefix(':')?)
        } else {
            let (host, port) = text.rsplit_once(':')?;
            if host.contains(':') {
                return None;
            }
            (host.to_owned(), port)
        };
        if port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        PairingAddress::new(&host, port.parse().ok()?)
    }

    /// `host:port`, as [`PairingAddress::parse`] reads it.
    pub fn text(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// The host without brackets, for a socket API.
    pub fn bare_host(&self) -> &str {
        self.host.trim_start_matches('[').trim_end_matches(']')
    }
}

/// The host as [`PairingAddress::host`] keeps it, or `None` when it is not a name or an address.
fn normalize_host(host: &str) -> Option<String> {
    let host = host.trim().to_ascii_lowercase();
    let unbracketed = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'));
    if let Some(inner) = unbracketed {
        return inner
            .parse::<std::net::Ipv6Addr>()
            .ok()
            .map(|_| format!("[{inner}]"));
    }
    if host.contains(':') {
        return host
            .parse::<std::net::Ipv6Addr>()
            .ok()
            .map(|_| format!("[{host}]"));
    }
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        return Some(host);
    }
    if host.is_empty() || host.len() > 253 {
        return None;
    }
    let labels: Vec<&str> = host.split('.').collect();
    let label_ok = |label: &&str| {
        (1..=63).contains(&label.len())
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    // All digits and dots that are not a whole IPv4 address ("1.2", "999.1.1.1") are refused.
    let numeric = labels
        .iter()
        .all(|label| label.bytes().all(|b| b.is_ascii_digit()));
    (labels.iter().all(label_ok) && !numeric).then_some(host)
}

impl PairingLink {
    pub fn to_uri(&self) -> String {
        let mut uri = format!(
            "tether-remote://pair?v=1&host={}&code={}&name={}",
            percent_encode(&self.host_id),
            percent_encode(&self.code),
            percent_encode(&self.host_name)
        );
        for address in self.addresses.iter().take(MAX_PAIRING_ADDRESSES) {
            uri.push_str("&addr=");
            uri.push_str(&percent_encode(&address.text()));
        }
        uri
    }

    pub fn parse(uri: &str) -> Option<PairingLink> {
        let query = uri.strip_prefix("tether-remote://pair?")?;
        let (mut host, mut code, mut name, mut version) = (None, None, None, None);
        let mut addresses: Vec<PairingAddress> = Vec::new();
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=')?;
            let value = percent_decode(value)?;
            match key {
                "v" => version = Some(value),
                "host" => host = Some(value),
                "code" => code = Some(normalize_code(&value)),
                "name" => name = Some(value),
                // A bad address or one past the limit is skipped: the link still pairs through
                // Bonjour, and nothing it carries is trusted beyond where to try.
                "addr" => {
                    if let Some(address) = PairingAddress::parse(&value)
                        && addresses.len() < MAX_PAIRING_ADDRESSES
                        && !addresses.contains(&address)
                    {
                        addresses.push(address);
                    }
                }
                _ => {}
            }
        }
        if version.as_deref() != Some("1") {
            return None;
        }
        let code = code.filter(|code| code.len() == CODE_DIGITS)?;
        Some(PairingLink {
            host_id: host.filter(|h| !h.is_empty())?,
            host_name: name.unwrap_or_default(),
            code,
            addresses,
        })
    }
}

fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let hex = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                index += 3;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_token_survives_time_and_success_but_not_close_or_five_failures() {
        let gate = Arc::new(PairingGate::new());
        let token = gate.open_session();
        assert_eq!(token.len(), 42);
        assert_eq!(normalize_code(&token), token);
        let mut now = Instant::now() + Duration::from_secs(86400);
        for _ in 0..2 {
            let ticket = gate.begin(now).unwrap();
            assert_eq!(ticket.code(), token);
            ticket.succeeded();
        }
        gate.close();
        assert!(gate.begin(now).is_err());
        assert_ne!(gate.open_session(), token);
        for _ in 0..MAX_ATTEMPTS_PER_CODE {
            gate.begin(now).unwrap().failed(now);
            now += MAX_DELAY;
        }
        assert_eq!(gate.status_at(now), PairingStatus::Spent);
    }

    #[test]
    fn each_opening_is_a_generation_that_closing_keeps() {
        let gate = Arc::new(PairingGate::new());
        gate.open();
        let first = gate.generation();
        let ticket = gate.begin(Instant::now()).unwrap();
        assert_eq!(ticket.generation(), first);
        assert!(ticket.succeeded());
        gate.close();
        assert_eq!(gate.generation(), first);
        gate.open_session();
        assert_ne!(gate.generation(), first);
        let session = gate.generation();
        gate.open();
        assert_ne!(gate.generation(), session);
    }

    #[test]
    fn rotation_invalidates_a_pending_handshake() {
        let gate = Arc::new(PairingGate::new());
        gate.open_session();
        let old = gate.begin(Instant::now()).unwrap();
        gate.open_session();
        let current = gate.begin(Instant::now()).unwrap();
        assert!(!old.succeeded());
        assert!(matches!(
            gate.begin(Instant::now()),
            Err(Rejection::PairingBusy)
        ));
        assert!(current.succeeded());
    }

    #[test]
    fn custom_lifetime_expires_at_deadline() {
        let gate = PairingGate::new();
        let now = Instant::now();
        let lifetime = Duration::from_secs(3600);
        gate.open_for(now, lifetime);
        assert!(matches!(
            gate.status_at(now + CODE_LIFETIME),
            PairingStatus::Open { .. }
        ));
        assert_eq!(gate.status_at(now + lifetime), PairingStatus::Spent);
    }

    #[test]
    fn codes_are_six_digits() {
        for _ in 0..200 {
            let code = random_code();
            assert_eq!(code.len(), 6);
            assert!(code.chars().all(|c| c.is_ascii_digit()));
        }
    }

    #[test]
    fn closed_until_opened() {
        let gate = Arc::new(PairingGate::new());
        assert_eq!(gate.status(), PairingStatus::Closed);
        assert_eq!(
            gate.begin(Instant::now()).unwrap_err(),
            Rejection::PairingNotOpen
        );
    }

    #[test]
    fn one_attempt_at_a_time() {
        let gate = Arc::new(PairingGate::new());
        let now = Instant::now();
        let offer = gate.open_at(now);
        let ticket = gate.begin(now).unwrap();
        assert_eq!(ticket.code(), offer.code);
        assert_eq!(gate.begin(now).unwrap_err(), Rejection::PairingBusy);
        ticket.succeeded();
        // A successful pairing spends the code.
        assert_eq!(gate.begin(now).unwrap_err(), Rejection::PairingNotOpen);
    }

    #[test]
    fn wrong_codes_back_off_then_spend_the_code() {
        let gate = Arc::new(PairingGate::new());
        let mut now = Instant::now();
        gate.open_at(now);
        let mut delays = Vec::new();
        for attempt in 1..=MAX_ATTEMPTS_PER_CODE {
            gate.begin(now).unwrap().failed(now);
            if attempt < MAX_ATTEMPTS_PER_CODE {
                match gate.begin(now) {
                    Err(Rejection::RateLimited { retry_after_ms }) => delays.push(retry_after_ms),
                    other => panic!("expected a rate limit, got {other:?}"),
                }
                match gate.status_at(now) {
                    PairingStatus::CoolingDown { attempts_left, .. } => {
                        assert_eq!(attempts_left, MAX_ATTEMPTS_PER_CODE - attempt)
                    }
                    other => panic!("expected cooling down, got {other:?}"),
                }
                now += Duration::from_millis(retry_after(&gate, now));
            }
        }
        assert_eq!(delays, vec![1000, 2000, 4000, 8000]);
        assert_eq!(gate.status_at(now), PairingStatus::Spent);
        assert_eq!(gate.begin(now).unwrap_err(), Rejection::PairingNotOpen);
        // The person opens pairing again on the Mac: a fresh code and a clean slate.
        gate.open_at(now);
        assert!(gate.begin(now).is_ok());
    }

    fn retry_after(gate: &Arc<PairingGate>, now: Instant) -> u64 {
        match gate.begin(now) {
            Err(Rejection::RateLimited { retry_after_ms }) => retry_after_ms,
            _ => 0,
        }
    }

    #[test]
    fn an_abandoned_attempt_counts_as_wrong() {
        let gate = Arc::new(PairingGate::new());
        let now = Instant::now();
        gate.open_at(now);
        drop(gate.begin(now).unwrap());
        assert!(matches!(
            gate.begin(Instant::now()),
            Err(Rejection::RateLimited { .. })
        ));
    }

    #[test]
    fn codes_expire() {
        let gate = Arc::new(PairingGate::new());
        let now = Instant::now();
        gate.open_at(now);
        let later = now + CODE_LIFETIME + Duration::from_secs(1);
        assert_eq!(gate.status_at(later), PairingStatus::Spent);
        assert_eq!(gate.begin(later).unwrap_err(), Rejection::PairingNotOpen);
    }

    #[test]
    fn links_round_trip() {
        let link = PairingLink {
            host_id: "abc123".into(),
            host_name: "Studio Mac’s “Tether”".into(),
            code: "042917".into(),
            addresses: Vec::new(),
        };
        let uri = link.to_uri();
        assert!(uri.starts_with("tether-remote://pair?v=1&host=abc123&code=042917&name="));
        assert_eq!(PairingLink::parse(&uri), Some(link));
        assert_eq!(
            PairingLink::parse("tether-remote://pair?v=2&host=a&code=123456"),
            None
        );
        assert_eq!(
            PairingLink::parse("tether-remote://pair?v=1&host=a&code=12345"),
            None
        );
        assert_eq!(PairingLink::parse("https://example.com"), None);
    }

    fn address(host: &str, port: u16) -> PairingAddress {
        PairingAddress::new(host, port).unwrap()
    }

    #[test]
    fn links_carry_addresses_in_order() {
        let link = PairingLink {
            host_id: "abc123".into(),
            host_name: "Test Mac".into(),
            code: "042917".into(),
            addresses: vec![
                address("test-mac.example-tailnet.ts.net", 48637),
                address("100.64.0.5", 48637),
                address("fd7a:115c:a1e0::5", 48637),
                address("192.0.2.4", 48637),
            ],
        };
        let uri = link.to_uri();
        assert!(
            uri.starts_with("tether-remote://pair?v=1&host=abc123&code=042917&name=Test%20Mac&addr=test-mac.example-tailnet.ts.net%3A48637&addr=100.64.0.5%3A48637&addr=%5Bfd7a%3A115c%3Aa1e0%3A%3A5%5D%3A48637"),
            "{uri}"
        );
        assert_eq!(PairingLink::parse(&uri), Some(link));
    }

    #[test]
    fn a_link_without_addresses_reads_as_before() {
        let parsed =
            PairingLink::parse("tether-remote://pair?v=1&host=a&code=123456&name=Mac").unwrap();
        assert!(parsed.addresses.is_empty());
    }

    #[test]
    fn unknown_parameters_are_ignored() {
        let parsed = PairingLink::parse(
            "tether-remote://pair?v=1&host=a&code=123456&future=yes&name=Mac&addr=192.0.2.4%3A1",
        )
        .unwrap();
        assert_eq!(parsed.host_name, "Mac");
        assert_eq!(parsed.addresses, [address("192.0.2.4", 1)]);
    }

    #[test]
    fn bad_addresses_are_skipped() {
        for bad in [
            "192.0.2.4",
            "192.0.2.4%3A0",
            "192.0.2.4%3A65536",
            "192.0.2.4%3A-1",
            "192.0.2.4%3A12a",
            "999.1.1.1%3A1",
            "1.2%3A1",
            "-bad.example%3A1",
            "bad_name.example%3A1",
            "bad..example%3A1",
            "trailing.example.%3A1",
            "user%40example.com%3A1",
            "fd7a%3A%3A5%3A1",
            "%5Bfd7a%3A%3Azz%5D%3A1",
            "%5Bfe80%3A%3A1%25en0%5D%3A1",
            "example.com%2Fpath%3A1",
            "%3A1",
        ] {
            let uri = format!("tether-remote://pair?v=1&host=a&code=123456&addr={bad}");
            let parsed = PairingLink::parse(&uri).unwrap();
            assert!(parsed.addresses.is_empty(), "{bad}: {:?}", parsed.addresses);
        }
    }

    #[test]
    fn addresses_are_limited_and_not_repeated() {
        let mut uri = "tether-remote://pair?v=1&host=a&code=123456".to_owned();
        uri.push_str("&addr=Mac.Example.ts.net%3A9&addr=mac.example.ts.net%3A9");
        for last in 1..=10 {
            uri.push_str(&format!("&addr=192.0.2.{last}%3A9"));
        }
        let parsed = PairingLink::parse(&uri).unwrap();
        assert_eq!(parsed.addresses.len(), MAX_PAIRING_ADDRESSES);
        assert_eq!(parsed.addresses[0], address("mac.example.ts.net", 9));
        assert_eq!(parsed.addresses[1], address("192.0.2.1", 9));

        let many = PairingLink {
            host_id: "a".into(),
            host_name: String::new(),
            code: "123456".into(),
            addresses: (1..=10)
                .map(|last| address(&format!("192.0.2.{last}"), 9))
                .collect(),
        };
        assert_eq!(
            many.to_uri().matches("&addr=").count(),
            MAX_PAIRING_ADDRESSES
        );
    }

    #[test]
    fn addresses_read_as_people_type_them() {
        assert_eq!(
            PairingAddress::new(" Test-Mac.Example-Tailnet.TS.net ", 1)
                .unwrap()
                .host,
            "test-mac.example-tailnet.ts.net"
        );
        assert_eq!(
            PairingAddress::new("FD7A:115C:A1E0::5", 1).unwrap().host,
            "[fd7a:115c:a1e0::5]"
        );
        assert_eq!(
            PairingAddress::new("[fd7a:115c:a1e0::5]", 1)
                .unwrap()
                .bare_host(),
            "fd7a:115c:a1e0::5"
        );
        assert_eq!(PairingAddress::new("example.com", 0), None);
        assert_eq!(PairingAddress::new("", 1), None);
        assert_eq!(
            PairingAddress::parse("[fd7a:115c:a1e0::5]:48637")
                .unwrap()
                .text(),
            "[fd7a:115c:a1e0::5]:48637"
        );
        assert_eq!(PairingAddress::parse("fd7a:115c:a1e0::5:48637"), None);
    }

    #[test]
    fn typed_codes_are_normalized() {
        assert_eq!(normalize_code(" 123-456 "), "123456");
    }
}
