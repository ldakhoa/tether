//! Log lines about requests anyone can send: a request the hub refused for its host, its origin
//! or a missing WebSocket upgrade, and an answer the hub could not give (HTTP 500 or 507).
//!
//! Each kind is logged in full at most once a [`WINDOW`]; the next line of that kind, or the
//! line [`Notices::flush`] writes once the window is over, says how many were left out. So a
//! stranger cannot fill the log, and an operator still sees that something keeps happening and
//! what the latest of it looked like: the line that counts does not take the next window, so
//! the event after it is logged in full however steadily others arrive.
//!
//! What a client sent goes into a line only through [`shown`]: cut to a bounded length, with
//! every byte that is not a visible ASCII character written as `%XX`, so that it can neither
//! forge log lines, nor read as words of the hub's own, nor bloat them.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How often each kind of line is logged at most.
pub const WINDOW: Duration = Duration::from_secs(60);
/// The most characters of a client's value that reach an answer or a log line.
const MAX_SHOWN: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Host,
    Origin,
    Upgrade,
    ServerError,
    Sessions,
    Config,
}

impl Kind {
    const ALL: [Kind; 6] = [
        Kind::Host,
        Kind::Origin,
        Kind::Upgrade,
        Kind::ServerError,
        Kind::Sessions,
        Kind::Config,
    ];

    /// What the left-out lines were about, for the line that counts them.
    fn about(self) -> &'static str {
        match self {
            Kind::Host => "requests refused for their host name",
            Kind::Origin => "requests refused for their origin",
            Kind::Upgrade => "requests refused for a missing WebSocket upgrade",
            Kind::ServerError => "answers the hub could not give",
            Kind::Sessions => "failures to save the members' sessions",
            Kind::Config => "failures to read the fleet",
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct Slot {
    last: Option<Instant>,
    left_out: u64,
}

#[derive(Debug, Default)]
pub struct Notices {
    slots: Mutex<[Slot; Kind::ALL.len()]>,
    pub(crate) events: crate::journal::Journal,
}

impl Notices {
    /// The line to log now for an event of `kind`, or None when one of its kind was logged less
    /// than a [`WINDOW`] ago (it is then counted). `line` is only made when it is logged.
    pub fn admit(&self, kind: Kind, now: Instant, line: impl FnOnce() -> String) -> Option<String> {
        let mut slots = self
            .slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let slot = &mut slots[kind as usize];
        if slot
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < WINDOW)
        {
            slot.left_out += 1;
            return None;
        }
        let left_out = std::mem::take(&mut slot.left_out);
        slot.last = Some(now);
        let mut text = line();
        if left_out > 0 {
            text.push_str(&format!(
                " ({left_out} more {} in the last minute were not logged)",
                kind.about()
            ));
        }
        Some(text)
    }

    /// The lines that say how many were left out, for each kind whose window is over; called
    /// every second, so that a count is not held back until the next event of its kind. Such a
    /// line starts no window: the next event is logged in full.
    pub fn flush(&self, now: Instant) -> Vec<String> {
        let mut slots = self
            .slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut lines = Vec::new();
        for kind in Kind::ALL {
            let slot = &mut slots[kind as usize];
            if slot.left_out > 0
                && slot
                    .last
                    .is_none_or(|last| now.saturating_duration_since(last) >= WINDOW)
            {
                lines.push(format!(
                    "{} more {} in the last minute were not logged",
                    slot.left_out,
                    kind.about()
                ));
                slot.left_out = 0;
            }
        }
        lines
    }

    /// Logs the line for an event of `kind`, if it is its turn.
    pub fn log(&self, kind: Kind, line: impl FnOnce() -> String) {
        if let Some(line) = self.admit(kind, Instant::now(), line) {
            use crate::journal::Event;
            self.events.record_detail(
                match kind {
                    Kind::Host => Event::Host,
                    Kind::Origin => Event::Origin,
                    Kind::Upgrade => Event::Upgrade,
                    Kind::ServerError => Event::ServerError,
                    Kind::Sessions => Event::Sessions,
                    Kind::Config => Event::ReloadFailed,
                },
                None,
                // The file that could not be read, by its code.
                if matches!(kind, Kind::Config) {
                    crate::journal::Detail::default().reason("hub-json")
                } else {
                    crate::journal::Detail::default()
                },
            );
            match kind {
                Kind::ServerError | Kind::Sessions | Kind::Config => crate::log_error(&line),
                Kind::Host | Kind::Origin | Kind::Upgrade => crate::log(&line),
            }
        }
    }
}

/// A value a client sent, as it may appear in an answer or a log line: at most [`MAX_SHOWN`]
/// characters, in which every byte that is not a visible ASCII character (a space, a control,
/// anything outside ASCII) is written as `%XX`. So the value cannot break a line, close the
/// quotation marks around it, or put words between the hub's own with spaces of any kind.
pub fn shown(bytes: &[u8]) -> String {
    let mut shown = String::new();
    let mut length = 0;
    for &byte in bytes {
        let width = if byte.is_ascii_graphic() { 1 } else { 3 };
        if length + width > MAX_SHOWN {
            shown.push('…');
            break;
        }
        if byte.is_ascii_graphic() {
            shown.push(char::from(byte));
        } else {
            shown.push_str(&format!("%{byte:02X}"));
        }
        length += width;
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_each_kind_once_a_minute_and_counts_the_rest() {
        let notices = Notices::default();
        let start = Instant::now();
        let line = || "refused".to_owned();
        assert_eq!(
            notices.admit(Kind::Host, start, line).as_deref(),
            Some("refused")
        );
        for second in 1..=3 {
            let at = start + Duration::from_secs(second);
            assert_eq!(notices.admit(Kind::Host, at, line), None);
        }
        // Another kind has a window of its own.
        assert!(notices.admit(Kind::Origin, start, line).is_some());
        assert!(notices.flush(start + Duration::from_secs(59)).is_empty());
        let next = notices.admit(Kind::Host, start + WINDOW, line).unwrap();
        assert_eq!(
            next,
            "refused (3 more requests refused for their host name in the last minute were not logged)"
        );
        assert_eq!(
            notices.admit(Kind::Host, start + WINDOW + Duration::from_secs(1), line),
            None
        );
        let flushed = notices.flush(start + WINDOW * 2);
        assert_eq!(
            flushed,
            ["1 more requests refused for their host name in the last minute were not logged"]
        );
        // The line that counts starts no window: the next event is logged in full.
        assert_eq!(
            notices
                .admit(Kind::Host, start + WINDOW * 2, line)
                .as_deref(),
            Some("refused")
        );
        assert!(notices.flush(start + WINDOW * 2).is_empty());
    }

    /// A stranger who sends one refused request every few seconds must not keep every later
    /// line of that kind out of the log: the operator should still see, once a window, what one
    /// of the requests was, and not only how many there were.
    #[test]
    fn a_steady_trickle_of_refusals_still_shows_one_of_them_each_window() {
        let notices = Notices::default();
        let start = Instant::now();
        let mut shown_in_full = 0;
        // Events every 7 s for 10 minutes; the hub's tick flushes every second, between them.
        for second in 0..600u64 {
            let at = start + Duration::from_secs(second);
            notices.flush(at);
            if second % 7 == 1 {
                let at = at + Duration::from_millis(500);
                if notices
                    .admit(Kind::Host, at, || "refused".to_owned())
                    .is_some()
                {
                    shown_in_full += 1;
                }
            }
        }
        assert!(
            shown_in_full >= 9,
            "{shown_in_full} lines in full in 10 minutes"
        );
    }

    /// A path or host that carries spaces other than U+0020 must not read as part of the line,
    /// for example as a second "from <address>" before the real peer.
    #[test]
    fn a_clients_value_cannot_name_another_peer() {
        let path = shown("/api/x\u{A0}from\u{A0}198.51.100.7\u{2003}with".as_bytes());
        assert!(!path.contains(char::is_whitespace), "{path}");
    }

    #[test]
    fn a_clients_value_cannot_break_or_bloat_a_line() {
        assert_eq!(shown(b"fleet.example.com:8443"), "fleet.example.com:8443");
        assert_eq!(
            shown(b"evil\r\n2026-12-18T00:00:00Z the hub stopped"),
            "evil%0D%0A2026-12-18T00:00:00Z%20the%20hub%20stopped"
        );
        // A closing quotation mark, a direction mark and a line separator of the client's own.
        assert_eq!(
            shown("a\u{201D}b\u{61C}\u{2028}\u{0}".as_bytes()),
            "a%E2%80%9Db%D8%9C%E2%80%A8%00"
        );
        assert_eq!(shown(b"\xff\xfeok"), "%FF%FEok");
        let long = shown("x".repeat(5000).as_bytes());
        assert_eq!(long.chars().count(), MAX_SHOWN + 1);
        assert!(long.ends_with('…'));
        assert_eq!(shown(&[b'y'; MAX_SHOWN]), "y".repeat(MAX_SHOWN));
        // An escape is never cut in two.
        let escaped = shown(&[b' '; MAX_SHOWN]);
        assert_eq!(escaped, format!("{}…", "%20".repeat(MAX_SHOWN / 3)));
    }
}
