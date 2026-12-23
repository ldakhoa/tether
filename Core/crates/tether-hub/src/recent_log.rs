//! The newest lines of the hub's own log, which an administrator reads from another computer.
//!
//! A line gets here in full only when its kind was looked at and says nothing but what the fleet
//! pages show anyway: IDs, codes, names of settings and fixed words. Every other line stays on
//! the hub's computer and is counted, so that whoever reads knows that there is more to look at.
//! No line is ever shortened or edited to fit.

use std::collections::VecDeque;
use std::net::IpAddr;
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::operations::LogLevel;

/// The lines kept, and the most characters of one.
const KEPT: usize = 1000;
const LONGEST: usize = 400;
/// The most lines of one answer.
pub(crate) const MOST: usize = KEPT;

struct Line {
    at: i64,
    level: LogLevel,
    /// None for a line that stays on the hub's computer.
    text: Option<String>,
}

pub(crate) struct Recent(Mutex<VecDeque<Line>>);

/// What this process logged.
pub(crate) static RECENT: Recent = Recent::new();

/// What to read of it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub since: Option<i64>,
    /// Lines of this level and the graver ones.
    pub level: LogLevel,
    pub limit: usize,
}

impl Wanted {
    pub(crate) fn parse(
        since: Option<&str>,
        level: Option<&str>,
        limit: Option<&str>,
    ) -> Result<Self, String> {
        let since = since.map(|text| crate::journal::since_time(text, crate::fleet::now()));
        Ok(Self {
            since: since.transpose()?,
            level: level.map_or(Ok(LogLevel::Debug), |text| LogLevel::parse(text, "level"))?,
            limit: match limit {
                None => crate::EVENT_LINES,
                Some(text) => (text.parse().ok())
                    .filter(|limit| (1..=MOST).contains(limit))
                    .ok_or_else(|| format!("limit is a whole number from 1 to {MOST}."))?,
            },
        })
    }
}

/// Whether nothing in `text` looks like an address, a path or a person: the second lock, for a
/// line that was let through by mistake or carries more than it was thought to.
fn harmless(text: &str) -> bool {
    text.chars().count() <= LONGEST
        && !text.contains(['/', '\\', '@'])
        && !text.chars().any(char::is_control)
        && !(text.split(|c: char| c.is_whitespace() || "()[],;".contains(c))).any(|word| {
            let word = word.trim_end_matches(['.', ':']);
            word.parse::<IpAddr>().is_ok() || word.parse::<std::net::SocketAddr>().is_ok()
        })
}

impl Recent {
    const fn new() -> Self {
        Self(Mutex::new(VecDeque::new()))
    }

    /// Keeps a line. `open` says that its kind may be read from another computer.
    pub(crate) fn add(&self, at: i64, level: LogLevel, text: &str, open: bool) {
        let line = Line {
            at,
            level,
            text: (open && harmless(text)).then(|| text.to_owned()),
        };
        let mut lines = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if lines.len() == KEPT {
            lines.pop_front();
        }
        lines.push_back(line);
    }

    /// The newest lines `wanted` asks for, oldest first, and how many more there were that stay
    /// on the hub's computer.
    pub(crate) fn read(&self, wanted: &Wanted) -> Value {
        let lines = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let fits = (lines.iter()).filter(|line| {
            line.level <= wanted.level && wanted.since.is_none_or(|since| line.at >= since)
        });
        let mut kept_here = 0;
        let mut open = Vec::new();
        for line in fits {
            match &line.text {
                Some(text) => {
                    open.push(json!({"at": line.at, "level": line.level.word(), "text": text}));
                }
                None => kept_here += 1,
            }
        }
        let earlier = open.len().saturating_sub(wanted.limit);
        json!({"lines": open.split_off(earlier), "earlier": earlier, "keptHere": kept_here})
    }
}

/// An answer of [`Recent::read`] as a command prints it.
pub(crate) fn write(answer: &Value, out: &mut impl std::io::Write) -> std::io::Result<()> {
    for line in answer["lines"].as_array().into_iter().flatten() {
        let time = (line["at"].as_i64())
            .and_then(|at| chrono::DateTime::from_timestamp(at, 0))
            .map(|time| time.format("%Y-%m-%dT%H:%M:%SZ").to_string())
            .unwrap_or_default();
        let part = |name: &str| line[name].as_str().unwrap_or_default().to_owned();
        writeln!(out, "{time}  {:<5}  {}", part("level"), part("text"))?;
    }
    match answer["keptHere"].as_u64() {
        None | Some(0) => Ok(()),
        Some(1) => writeln!(
            out,
            "1 more line may name an address, a file or a person: it is only in the hub's own log."
        ),
        Some(count) => writeln!(
            out,
            "{count} more lines may name an address, a file or a person: they are only in the hub's own log."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Wanted {
        Wanted::parse(None, None, None).unwrap()
    }

    #[test]
    fn a_line_that_was_not_let_out_is_counted_and_never_shown() {
        let recent = Recent::new();
        recent.add(1, LogLevel::Info, "Mac studio-1 connected", true);
        recent.add(
            2,
            LogLevel::Info,
            "the hub listens on 192.0.2.4:8787",
            false,
        );
        let answer = recent.read(&all());
        assert_eq!(
            answer,
            json!({"lines": [{"at": 1, "level": "info", "text": "Mac studio-1 connected"}],
                "earlier": 0, "keptHere": 1})
        );
        let mut out = Vec::new();
        write(&answer, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "1970-01-01T00:00:01Z  info   Mac studio-1 connected\n1 more line may name an address, a file or a person: it is only in the hub's own log.\n"
        );
    }

    #[test]
    fn a_line_let_out_by_mistake_is_kept_back_by_what_it_says() {
        for text in [
            "the hub listens on 192.0.2.4:8787",
            "refused 192.0.2.4, which is not a proxy.",
            "reached over [2001:db8::4]:443",
            "reached over 2001:db8::4.",
            "could not read /Users/someone/hub.json",
            "could not read C:\\hub.json",
            "someone@example.com signed in",
            "open https://example.com",
            "a\nb",
            &"x".repeat(LONGEST + 1),
        ] {
            let recent = Recent::new();
            recent.add(1, LogLevel::Error, text, true);
            assert_eq!(recent.read(&all())["keptHere"], 1, "{text}");
        }
        // Times, counts and versions are no addresses.
        for text in ["applied 3 settings at 10:15", "version 0.5.0 (build 11)"] {
            assert!(harmless(text), "{text}");
        }
    }

    #[test]
    fn the_newest_are_kept_and_read_by_level_time_and_number() {
        let recent = Recent::new();
        for at in 0..KEPT as i64 + 5 {
            let level = if at % 2 == 0 {
                LogLevel::Warn
            } else {
                LogLevel::Debug
            };
            recent.add(at, level, &format!("line {at}"), true);
        }
        assert_eq!(recent.0.lock().unwrap().len(), KEPT);
        let read = |since, level, limit| {
            let answer = recent.read(&Wanted::parse(since, level, limit).unwrap());
            let at = |line: &Value| line["at"].as_i64().unwrap();
            let lines: Vec<i64> = answer["lines"].as_array().unwrap().iter().map(at).collect();
            (lines, answer["earlier"].as_u64().unwrap())
        };
        assert_eq!(read(None, None, Some("2")), (vec![1003, 1004], 998));
        assert_eq!(read(Some("1002"), None, None), (vec![1002, 1003, 1004], 0));
        assert_eq!(read(Some("1002"), Some("warn"), None).0, [1002, 1004]);
        assert_eq!(read(Some("0"), Some("error"), None), (vec![], 0));
        assert_eq!(read(None, None, None).0.len(), crate::EVENT_LINES);
        assert_eq!(read(None, None, Some("1000")).0.len(), KEPT);
    }

    #[test]
    fn what_no_reader_can_ask_for_is_refused() {
        for limit in ["0", "1001", "-1", "all", ""] {
            assert!(Wanted::parse(None, None, Some(limit)).is_err(), "{limit}");
        }
        assert!(Wanted::parse(Some("soon"), None, None).is_err());
        assert!(Wanted::parse(None, Some("loud"), None).is_err());
    }
}
