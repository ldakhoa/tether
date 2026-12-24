//! What the Mac and the hub say to each other about components, and what `--json` prints. The
//! hub reads these from Macs and the Mac reads requests from a hub, so each side calls
//! `checked` or parses the words again before it uses them.

use serde::{Deserialize, Serialize};

use crate::{Component, Outcome, Phase, Platform, Reason, Refusal};

/// Operations a report holds, and rows of one list.
pub(crate) const RUNS: usize = 32;
const ROWS: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowState {
    Installed,
    /// Files are there, but it cannot be used: an interrupted installation, or one that still
    /// runs.
    #[default]
    #[serde(other)]
    Incomplete,
}

/// How many devices use a component.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Devices {
    /// Those Tether made for a lease.
    pub tether: u32,
    /// The account's own, and running ones of other accounts.
    pub others: u32,
}

impl Devices {
    pub fn total(self) -> u32 {
        self.tether.saturating_add(self.others)
    }
}

/// One installed runtime or image.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub platform: Platform,
    /// The iOS version or the Android API level.
    pub version: String,
    /// The runtime's build, or the image's revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abi: Option<String>,
    #[serde(default)]
    pub size_bytes: u64,
    pub state: RowState,
    /// When Tether installed it, in seconds since 1970. None: somebody else did, or changed it
    /// since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_at: Option<u64>,
    /// Whether Tether installed it because a booking on the fleet hub needed it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub for_booking: bool,
    #[serde(default)]
    pub devices: Devices,
}

/// Names from the vendors' own lists: short, and without anything a terminal acts on.
fn word(mut text: String) -> String {
    text.retain(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    text.truncate(40);
    text
}

impl Row {
    pub fn checked(mut self) -> Self {
        self.version = word(self.version);
        self.build = self.build.map(word);
        self.tag = self.tag.map(word);
        self.abi = self.abi.map(word);
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    List,
    Install,
    Remove,
}

/// What a hub asks of a Mac. All text: the Mac reads it into its own checked values and refuses
/// what it does not know.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// The hub's name for this operation. The Mac never does the same one twice.
    pub id: String,
    pub action: Action,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// On whose behalf: `administrator` or `booking`. The Mac's policy decides which it serves.
    pub origin: String,
    /// The time limit; the Mac keeps it within its own range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
}

/// Whether text can be an operation's id: up to 64 letters, digits and dashes.
pub fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Running,
    /// Ended as asked; `outcome` says how.
    Done,
    /// Nothing was started; `refusal` says why.
    Refused,
    Failed,
    #[serde(other)]
    Unknown,
}

/// One operation a hub asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub action: Action,
    /// [`Component::key`], empty when the request named none this Mac knows.
    #[serde(default)]
    pub component: String,
    pub state: RunState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<Phase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Refusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    /// How many seconds before the report it ended. None while it runs, and from older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ago: Option<u64>,
}

/// What a Mac says about itself when it connects and whenever something changes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// The Mac's own policy: `off`, `administrators` or `bookings`.
    pub policy: String,
    /// Whether the Mac lets Tether accept Android licenses.
    #[serde(default)]
    pub licences: bool,
    #[serde(default)]
    pub runs: Vec<Run>,
    /// The hub link's mark of this computer, which its workers send too: what is installed here is
    /// there for them. Never shown to anybody.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

impl Report {
    pub fn checked(mut self) -> Self {
        self.policy = word(self.policy);
        self.runs.retain(|run| valid_id(&run.id));
        self.runs.truncate(RUNS);
        for run in &mut self.runs {
            if Component::from_key(&run.component).is_none() {
                run.component.clear();
            }
            run.percent = run.percent.map(|percent| percent.min(100));
            run.refusal = run.refusal.take().map(Refusal::checked);
        }
        self
    }
}

/// The answer to a [`Action::List`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListAnswer {
    pub id: String,
    #[serde(default)]
    pub rows: Vec<Row>,
    /// Platforms whose tools are missing on the Mac or do not answer.
    #[serde(default)]
    pub unavailable: Vec<Platform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Refusal>,
}

impl ListAnswer {
    pub fn refused(id: String, reason: Reason) -> Self {
        Self {
            id,
            rows: Vec::new(),
            unavailable: Vec::new(),
            refusal: Some(reason.into()),
        }
    }

    pub fn checked(mut self) -> Self {
        self.rows.truncate(ROWS);
        self.rows = self.rows.into_iter().map(Row::checked).collect();
        self.unavailable.truncate(Platform::ALL.len());
        self.refusal = self.refusal.map(Refusal::checked);
        self
    }
}

/// Reads a time limit such as `20m`, `90s` or `2h`: its seconds, when they are in
/// [`crate::LIMIT_SECONDS`].
pub fn parse_limit(text: &str) -> Option<u64> {
    let (digits, unit) = [("s", 1), ("m", 60), ("h", 3600)]
        .into_iter()
        .find_map(|(suffix, unit)| Some((text.strip_suffix(suffix)?, unit)))?;
    let plain = (1..=6).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
    let seconds = plain.then(|| digits.parse::<u64>().ok()).flatten()? * unit;
    crate::LIMIT_SECONDS.contains(&seconds).then_some(seconds)
}

/// "2026-12-22" for seconds since 1970, in UTC.
fn date(seconds: u64) -> String {
    // Days to a date in the Gregorian calendar, counted in eras of 400 years from March.
    let days = seconds / 86_400 + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = era * 400 + year + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// One line for people.
impl std::fmt::Display for Row {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.platform {
            Platform::Ios => write!(f, "iOS {}", self.version)?,
            Platform::Android => write!(f, "Android {}", self.version)?,
        }
        let details: Vec<&str> = [&self.tag, &self.abi, &self.build]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        if !details.is_empty() {
            write!(f, " ({})", details.join(", "))?;
        }
        write!(f, ", {}", crate::reason::gigabytes(self.size_bytes))?;
        match (self.state, self.installed_at) {
            (RowState::Incomplete, _) => write!(f, ", not usable (unfinished)")?,
            (_, Some(at)) if self.for_booking => {
                write!(f, ", installed by Tether for a booking on {}", date(at))?;
            }
            (_, Some(at)) => write!(f, ", installed by Tether on {}", date(at))?,
            (_, None) => write!(f, ", not installed by Tether")?,
        }
        let Devices { tether, others } = self.devices;
        match (tether, others) {
            (0, 0) => write!(f, ", no devices"),
            _ => write!(f, ", devices: {tether} of Tether, {others} others"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_and_dates_are_read_and_written() {
        for (text, seconds) in [("5m", 300), ("300s", 300), ("6h", 21_600), ("20m", 1_200)] {
            assert_eq!(parse_limit(text), Some(seconds));
        }
        for text in [
            "", "m", "20", "4m", "7h", "-5m", "1.5h", "5m ", "9999999s", "5M",
        ] {
            assert_eq!(parse_limit(text), None, "{text}");
        }
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(951_782_400), "2000-02-29");
        assert_eq!(date(1_798_675_199), "2026-12-30");
    }

    #[test]
    fn a_mac_cannot_put_controls_or_long_text_into_a_hubs_answer() {
        let row = Row {
            platform: Platform::Android,
            version: "35\u{1b}[2J".into(),
            build: Some("x".repeat(500)),
            tag: Some("google apis\n".into()),
            abi: None,
            size_bytes: 1,
            state: RowState::Installed,
            installed_at: None,
            for_booking: false,
            devices: Devices::default(),
        }
        .checked();
        assert_eq!(row.version, "352J");
        assert_eq!(row.build.unwrap().len(), 40);
        assert_eq!(row.tag.unwrap(), "googleapis");
        let run = |id: &str| Run {
            id: id.into(),
            action: Action::Install,
            component: "ios-26.0;x".into(),
            state: RunState::Running,
            phase: None,
            percent: Some(250),
            outcome: None,
            refusal: None,
            size_bytes: None,
            ended_ago: None,
        };
        let mut runs = vec![run("bad id")];
        runs.extend((0..50).map(|n| run(&format!("r{n}"))));
        let report = Report {
            policy: "administrators".into(),
            licences: false,
            runs,
            machine: None,
        }
        .checked();
        assert_eq!(report.runs.len(), 32);
        assert_eq!(report.runs[0].id, "r0");
        assert_eq!(report.runs[0].component, "");
        assert_eq!(report.runs[0].percent, Some(100));
    }

    #[test]
    fn newer_words_do_not_break_an_older_side() {
        let run: Run = serde_json::from_str(
            r#"{"id":"a","action":"install","state":"paused","phase":"dancing","outcome":"half",
               "refusal":{"reason":"moon","more":1},"extra":true}"#,
        )
        .unwrap();
        assert_eq!(run.state, RunState::Unknown);
        assert_eq!(run.phase, Some(Phase::Unknown));
        assert_eq!(run.refusal.unwrap().reason, Reason::Unknown);
    }
}
