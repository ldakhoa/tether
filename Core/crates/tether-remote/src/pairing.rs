//! The host's pairing window and its rate limits.
//!
//! Pairing is only possible while the person has the pairing sheet open on the Mac, which
//! [`PairingGate::open`] models: it makes a fresh 6-digit code that lasts a few minutes. Then:
//!
//! - one attempt at a time, so guesses cannot run in parallel;
//! - after a wrong code the next attempt waits 1 s, 2 s, 4 s… (at most a minute);
//! - after [`MAX_ATTEMPTS_PER_CODE`] wrong codes the code is spent and the person has to start
//!   again on the Mac;
//! - a successful pairing spends the code too.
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
        expires_in: Duration,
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
    expires_at: Instant,
    attempts_left: u32,
}

#[derive(Debug, Default)]
struct State {
    offer: Option<Offer>,
    spent: bool,
    in_flight: bool,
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
        let code = random_code();
        let mut state = self.lock();
        state.offer = Some(Offer {
            code: code.clone(),
            expires_at: now + CODE_LIFETIME,
            attempts_left: MAX_ATTEMPTS_PER_CODE,
        });
        state.spent = false;
        state.consecutive_failures = 0;
        state.retry_at = None;
        PairingOffer {
            code,
            expires_in: CODE_LIFETIME,
        }
    }

    pub fn close(&self) {
        let mut state = self.lock();
        state.offer = None;
        state.spent = false;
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
                    expires_in: offer.expires_at.saturating_duration_since(now),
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
            finished: false,
        })
    }

    fn finish(&self, success: bool, now: Instant) {
        let mut state = self.lock();
        state.in_flight = false;
        if success {
            state.offer = None;
            state.spent = false;
            state.consecutive_failures = 0;
            state.retry_at = None;
            return;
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
    }

    fn expire(state: &mut State, now: Instant) {
        if let Some(offer) = &state.offer
            && offer.expires_at <= now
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

    pub fn succeeded(mut self) {
        self.finished = true;
        self.gate.finish(true, Instant::now());
    }

    pub fn failed(mut self, now: Instant) {
        self.finished = true;
        self.gate.finish(false, now);
    }
}

impl Drop for PairingTicket {
    fn drop(&mut self) {
        if !self.finished {
            self.gate.finish(false, Instant::now());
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

/// What a QR code on the Mac carries: `tether-remote://pair?v=1&host=<id>&code=<digits>&name=<name>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingLink {
    pub host_id: String,
    pub host_name: String,
    pub code: String,
}

impl PairingLink {
    pub fn to_uri(&self) -> String {
        format!(
            "tether-remote://pair?v=1&host={}&code={}&name={}",
            percent_encode(&self.host_id),
            percent_encode(&self.code),
            percent_encode(&self.host_name)
        )
    }

    pub fn parse(uri: &str) -> Option<PairingLink> {
        let query = uri.strip_prefix("tether-remote://pair?")?;
        let (mut host, mut code, mut name, mut version) = (None, None, None, None);
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=')?;
            let value = percent_decode(value)?;
            match key {
                "v" => version = Some(value),
                "host" => host = Some(value),
                "code" => code = Some(normalize_code(&value)),
                "name" => name = Some(value),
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

    #[test]
    fn typed_codes_are_normalized() {
        assert_eq!(normalize_code(" 123-456 "), "123456");
    }
}
