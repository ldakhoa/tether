//! How much runs on a Mac and what stops its next start: the numbers a Mac sends with its devices
//! ([`crate::protocol::HostMessage::Devices`]) and `tether status` prints.
//!
//! The Mac decides about every start. A hub uses the report to keep a request in its queue while
//! the Mac has no room, instead of sending it there to be refused.

use serde::{Deserialize, Serialize};

use crate::agent::Admission;
use crate::refusal::Code;

/// The longest a Mac takes for one start, in seconds, unless it says otherwise.
pub const START_SECONDS: u64 = 360;
/// The longest a hub and a client wait for one: the longest start timeout and a minute to end in.
pub const MAX_START_SECONDS: u64 = 16 * 60;

/// A client sends it with a claim to say it knows every reason of [`Admission`]. Without it a hub
/// answers with the four reasons from before the limits.
pub const REASONS_HEADER: &str = "tether-limit-reasons";
/// The argument a hub adds to an immediate `boot_device` for such a client, and only for a Mac
/// that reports its capacity.
pub const REASONS_ARGUMENT: &str = "limits";

/// Counts above this are a mistake or an attempt to look odd.
const MAX_COUNT: u32 = 4096;

/// Which limit of a Mac stops a start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartLimit {
    Ios,
    Android,
    Running,
    Agents,
    Memory,
    /// macOS is short of memory. The word is older than the limits: every client knows it.
    Pressure,
}

impl StartLimit {
    pub const ALL: [Self; 6] = [
        Self::Ios,
        Self::Android,
        Self::Running,
        Self::Agents,
        Self::Memory,
        Self::Pressure,
    ];

    /// What programs match, and what a refusal starts with.
    pub fn reason(self) -> &'static str {
        self.code().word()
    }

    pub fn code(self) -> Code {
        match self {
            Self::Ios => Code::IosLimit,
            Self::Android => Code::AndroidLimit,
            Self::Running => Code::RunningLimit,
            Self::Agents => Code::AgentLimit,
            Self::Memory => Code::MemoryBudget,
            Self::Pressure => Code::LowMemory,
        }
    }

    /// The limit whose whole answer `sentence` is ([`Self::refusal`]).
    pub fn from_sentence(sentence: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|limit| limit.refusal() == sentence)
    }

    /// The whole answer to a start this limit stopped, for a reader who sees only text.
    pub fn refusal(self) -> &'static str {
        match self {
            Self::Ios => {
                "ios_limit: This Mac already runs as many simulators as it allows. Nothing was started. Try again when a device has stopped."
            }
            Self::Android => {
                "android_limit: This Mac already runs as many Android emulators as it allows. Nothing was started. Try again when a device has stopped."
            }
            Self::Running => {
                "running_limit: This Mac already runs as many simulators and emulators as it allows. Nothing was started. Try again when a device has stopped."
            }
            Self::Agents => {
                "agent_limit: Agents already keep as many devices started on this Mac as it allows them. Nothing was started. Try again when a device has stopped."
            }
            Self::Memory => {
                "memory_budget: What runs on this Mac leaves too little of its memory for this device. Nothing was started. Try again when a device has stopped."
            }
            Self::Pressure => {
                "low_memory: This Mac is short of memory, so it starts no device now. Nothing was started. Try again when a device has stopped."
            }
        }
    }

    pub fn from_reason(reason: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|limit| limit.reason() == reason)
    }

    /// The limit a Mac's refusal names. Only its first word counts: the rest of the sentence is
    /// the Mac's and is never passed on.
    pub fn from_refusal(message: &str) -> Option<Self> {
        // The Mac may have put what it was doing in front.
        message
            .split_whitespace()
            .find_map(|word| word.strip_suffix(':').and_then(Self::from_reason))
    }

    /// The answer to a claim or a start. `typed`: whether the client knows the reasons that came
    /// with the limits.
    pub fn admission(self, typed: bool) -> Admission {
        match self {
            Self::Pressure => Admission::LowMemory,
            _ if !typed => Admission::Capacity,
            Self::Ios => Admission::IosLimit,
            Self::Android => Admission::AndroidLimit,
            Self::Running => Admission::RunningLimit,
            Self::Agents => Admission::Capacity,
            Self::Memory => Admission::MemoryBudget,
        }
    }
}

/// The simulators or the emulators of a Mac.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformCapacity {
    /// How many run, whoever started them.
    pub running: u32,
    /// How many more have a place because they are about to start.
    pub starting: u32,
    /// How many may run; none without a limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// More run than the limit allows: it was lowered, or someone else started one. Nothing is
    /// stopped for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub over_limit: bool,
    /// How many of the running ones agents keep started.
    #[serde(default)]
    pub agents: u32,
    /// The reason the next start of this platform would get now ([`StartLimit::reason`]); none
    /// while there is room.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

impl PlatformCapacity {
    fn bounded(mut self) -> Self {
        self.running = self.running.min(MAX_COUNT);
        self.starting = self.starting.min(MAX_COUNT);
        self.agents = self.agents.min(MAX_COUNT);
        self.limit = self.limit.map(|limit| limit.min(MAX_COUNT));
        self.next = self
            .next
            .filter(|reason| StartLimit::from_reason(reason).is_some());
        self
    }
}

/// What agents keep started, by weight.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentCapacity {
    pub held: f64,
    pub limit: f64,
}

/// What one device counts for agents.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Weights {
    pub ios: f64,
    pub slim: f64,
    pub android: f64,
}

/// The estimate of what runs, in gigabytes, and what may be used.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MemoryCapacity {
    pub estimated_gb: f64,
    pub budget_gb: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MacCapacity {
    pub ios: PlatformCapacity,
    pub android: PlatformCapacity,
    /// How many of both may run together; none without a limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub over_limit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<AgentCapacity>,
    pub weights: Weights,
    /// Only on a Mac that keeps memory free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemoryCapacity>,
    /// The longest one start may take, in seconds; none for the usual [`START_SECONDS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_seconds: Option<u64>,
}

impl MacCapacity {
    /// What a hub keeps of a report.
    pub fn bounded(mut self) -> Option<Self> {
        let size = |value: f64| value.is_finite() && (0.0..=1e6).contains(&value);
        let right = [self.weights.ios, self.weights.slim, self.weights.android]
            .into_iter()
            .chain(self.agents.iter().flat_map(|a| [a.held, a.limit]))
            .chain(
                self.memory
                    .iter()
                    .flat_map(|m| [m.estimated_gb, m.budget_gb]),
            )
            .all(size);
        if !right {
            return None;
        }
        self.ios = self.ios.bounded();
        self.android = self.android.bounded();
        self.limit = self.limit.map(|limit| limit.min(MAX_COUNT));
        self.start_seconds = self
            .start_seconds
            .map(|seconds| seconds.clamp(START_SECONDS, MAX_START_SECONDS))
            .filter(|seconds| *seconds != START_SECONDS);
        Some(self)
    }

    pub fn longest_start(&self) -> u64 {
        self.start_seconds.unwrap_or(START_SECONDS)
    }

    fn platform(&self, android: bool) -> &PlatformCapacity {
        if android { &self.android } else { &self.ios }
    }

    /// What stops a start, when `promised` devices of each platform (simulators, emulators) are
    /// already given to someone and not started yet. The Mac may count some of those as starting.
    pub fn next_start(&self, android: bool, promised: (u32, u32)) -> Option<StartLimit> {
        let mine = self.platform(android);
        if let Some(limit) = mine.next.as_deref().and_then(StartLimit::from_reason) {
            return Some(limit);
        }
        let used = |row: &PlatformCapacity, promised: u32| row.running + row.starting.max(promised);
        let (ios, droid) = (used(&self.ios, promised.0), used(&self.android, promised.1));
        if mine
            .limit
            .is_some_and(|limit| (if android { droid } else { ios }) >= limit)
        {
            return Some(if android {
                StartLimit::Android
            } else {
                StartLimit::Ios
            });
        }
        self.limit
            .is_some_and(|limit| ios + droid >= limit)
            .then_some(StartLimit::Running)
    }

    /// A few lines for a person.
    pub fn lines(&self) -> Vec<String> {
        let number = |value: f64| {
            let text = format!("{value:.2}");
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        };
        let row = |name: &str, row: &PlatformCapacity| {
            let mut line = format!("{name}: {} running", row.running);
            if row.starting > 0 {
                line += &format!(", {} starting", row.starting);
            }
            if let Some(limit) = row.limit {
                line += &format!(", limit {limit}");
                if row.over_limit {
                    line += " (over the limit until devices end)";
                }
            }
            if row.agents > 0 {
                line += &format!(", {} kept by agents", row.agents);
            }
            if let Some(next) = &row.next {
                line += &format!("; the next start waits: {next}");
            }
            line
        };
        let mut lines = vec![
            row("Simulators", &self.ios),
            row("Android emulators", &self.android),
        ];
        if let Some(limit) = self.limit {
            lines.push(format!(
                "Together: {} of {limit}{}",
                self.ios.running + self.android.running,
                if self.over_limit {
                    " (over the limit until devices end)"
                } else {
                    ""
                }
            ));
        }
        if let Some(agents) = &self.agents {
            lines.push(format!(
                "Agents: {} of {} (a simulator counts {}, a slim one {}, an emulator {})",
                number(agents.held),
                number(agents.limit),
                number(self.weights.ios),
                number(self.weights.slim),
                number(self.weights.android),
            ));
        }
        if let Some(memory) = &self.memory {
            lines.push(format!(
                "Memory: about {} GB of {} GB for devices",
                number(memory.estimated_gb),
                number(memory.budget_gb),
            ));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full(running: u32, limit: u32) -> PlatformCapacity {
        PlatformCapacity {
            running,
            limit: Some(limit),
            ..Default::default()
        }
    }

    #[test]
    fn a_device_given_to_someone_takes_a_place_before_it_starts() {
        let mac = MacCapacity {
            ios: full(1, 2),
            limit: Some(3),
            ..Default::default()
        };
        assert_eq!(mac.next_start(false, (0, 0)), None);
        assert_eq!(mac.next_start(false, (1, 0)), Some(StartLimit::Ios));
        assert_eq!(mac.next_start(true, (1, 0)), None);
        assert_eq!(mac.next_start(true, (1, 1)), Some(StartLimit::Running));
        // The one that was given away is the one the Mac says is starting.
        let mut starting = mac.clone();
        starting.ios.limit = Some(3);
        starting.ios.starting = 1;
        starting.limit = None;
        assert_eq!(starting.next_start(false, (1, 0)), None);
        // What the Mac says wins, also for reasons a hub cannot work out.
        let mut memory = mac;
        memory.android.next = Some("memory_budget".into());
        assert_eq!(memory.next_start(true, (0, 0)), Some(StartLimit::Memory));
        memory.android.next = Some("low_memory".into());
        let kept = memory.bounded().unwrap();
        assert_eq!(kept.next_start(true, (0, 0)), Some(StartLimit::Pressure));
    }

    #[test]
    fn a_report_is_bounded_and_odd_numbers_drop_it() {
        let mac = MacCapacity {
            ios: PlatformCapacity {
                running: u32::MAX,
                next: Some("because I say so".into()),
                ..Default::default()
            },
            start_seconds: Some(9999),
            ..Default::default()
        };
        let kept = mac.clone().bounded().unwrap();
        assert_eq!(kept.ios.running, MAX_COUNT);
        assert_eq!(kept.ios.next, None);
        assert_eq!(kept.longest_start(), MAX_START_SECONDS);
        let usual = MacCapacity {
            start_seconds: Some(1),
            ..Default::default()
        };
        assert_eq!(usual.bounded().unwrap().start_seconds, None);
        for weight in [f64::NAN, f64::INFINITY, -1.0] {
            let mut odd = mac.clone();
            odd.weights.ios = weight;
            assert_eq!(odd.bounded(), None);
        }
    }

    #[test]
    fn a_refusal_is_read_by_its_reason_alone() {
        for limit in StartLimit::ALL {
            assert!(
                limit
                    .refusal()
                    .starts_with(&format!("{}: ", limit.reason()))
            );
            assert_eq!(StartLimit::from_refusal(limit.refusal()), Some(limit));
            assert_eq!(Code::of_sentence(limit.refusal()), Some(limit.code()));
            assert!(limit.code().retryable());
            let untyped = match limit {
                StartLimit::Pressure => Admission::LowMemory,
                _ => Admission::Capacity,
            };
            assert_eq!(limit.admission(false), untyped);
            // The words a program reads are the same everywhere, but for the oldest one.
            let word = serde_json::to_value(limit.admission(true)).unwrap();
            let expected = match limit {
                StartLimit::Agents => "capacity",
                _ => limit.reason(),
            };
            assert_eq!(word, expected);
        }
        assert_eq!(
            StartLimit::from_refusal("Could not boot Test iPhone: ios_limit: Full."),
            Some(StartLimit::Ios)
        );
        assert_eq!(StartLimit::from_refusal("The ios_limit is 3."), None);
    }

    /// The Mac's own sentences are the ones a hub's client reads.
    #[test]
    fn the_mac_writes_the_same_sentences() {
        let swift =
            include_str!("../../../../Packages/TetherCore/Sources/TetherCore/DeviceCapacity.swift");
        for limit in StartLimit::ALL {
            let sentence = limit.refusal();
            let (_, rest) = sentence.split_once(": ").unwrap();
            let (what, tail) = rest.split_once(" Nothing").unwrap();
            assert!(swift.contains(&format!("\"{what}\"")), "{what}");
            assert!(swift.contains(&format!("Nothing{tail}\"")), "{tail}");
            assert!(swift.contains(&format!("= \"{}\"", limit.reason())));
        }
    }

    #[test]
    fn the_lines_name_what_a_person_can_act_on() {
        let mac = MacCapacity {
            ios: PlatformCapacity {
                running: 3,
                starting: 1,
                limit: Some(2),
                over_limit: true,
                agents: 1,
                next: Some("ios_limit".into()),
            },
            agents: Some(AgentCapacity {
                held: 2.5,
                limit: 8.0,
            }),
            weights: Weights {
                ios: 1.0,
                slim: 0.5,
                android: 2.0,
            },
            memory: Some(MemoryCapacity {
                estimated_gb: 4.5,
                budget_gb: 8.0,
            }),
            ..Default::default()
        };
        assert_eq!(
            mac.lines(),
            [
                "Simulators: 3 running, 1 starting, limit 2 (over the limit until devices end), 1 kept by agents; the next start waits: ios_limit",
                "Android emulators: 0 running",
                "Agents: 2.5 of 8 (a simulator counts 1, a slim one 0.5, an emulator 2)",
                "Memory: about 4.5 GB of 8 GB for devices",
            ]
        );
    }
}
