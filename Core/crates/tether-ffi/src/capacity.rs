//! How much runs on this Mac, as Swift counts it: for the hub link and for `tether status`.

use tether_hub_link::capacity::{
    AgentCapacity, MacCapacity, MemoryCapacity, PlatformCapacity, START_SECONDS, Weights,
};

/// The simulators or the emulators; see [`PlatformCapacity`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPlatformCapacity {
    pub running: u32,
    pub starting: u32,
    pub limit: Option<u32>,
    pub over_limit: bool,
    /// How many of the running ones agents keep started.
    pub agents: u32,
    /// The reason the next start would get now.
    pub next: Option<String>,
}

/// See [`MacCapacity`]. Weights and what agents hold are in quarters of a device, memory in bytes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMacCapacity {
    pub ios: FfiPlatformCapacity,
    pub android: FfiPlatformCapacity,
    pub limit: Option<u32>,
    pub over_limit: bool,
    /// None on a Mac that keeps no sessions: agents have no cap there.
    pub agents: Option<FfiAgentCapacity>,
    pub weight_ios: u32,
    pub weight_slim: u32,
    pub weight_android: u32,
    pub memory: Option<FfiMemoryCapacity>,
    /// The longest one start may take.
    pub start_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAgentCapacity {
    pub held: u32,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMemoryCapacity {
    pub estimated: u64,
    pub budget: u64,
}

fn quarters(count: u32) -> f64 {
    f64::from(count) / 4.0
}

/// Two decimals are enough for an estimate.
fn gigabytes(bytes: u64) -> f64 {
    (bytes as f64 / f64::from(1u32 << 30) * 100.0).round() / 100.0
}

impl From<FfiPlatformCapacity> for PlatformCapacity {
    fn from(row: FfiPlatformCapacity) -> Self {
        Self {
            running: row.running,
            starting: row.starting,
            limit: row.limit,
            over_limit: row.over_limit,
            agents: row.agents,
            next: row.next,
        }
    }
}

impl From<FfiMacCapacity> for MacCapacity {
    fn from(mac: FfiMacCapacity) -> Self {
        Self {
            ios: mac.ios.into(),
            android: mac.android.into(),
            limit: mac.limit,
            over_limit: mac.over_limit,
            agents: mac.agents.map(|agents| AgentCapacity {
                held: quarters(agents.held),
                limit: quarters(agents.limit),
            }),
            weights: Weights {
                ios: quarters(mac.weight_ios),
                slim: quarters(mac.weight_slim),
                android: quarters(mac.weight_android),
            },
            memory: mac.memory.map(|memory| MemoryCapacity {
                estimated_gb: gigabytes(memory.estimated),
                budget_gb: gigabytes(memory.budget),
            }),
            start_seconds: Some(mac.start_seconds).filter(|seconds| *seconds != START_SECONDS),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarters_and_bytes_become_what_a_person_reads() {
        let row = FfiPlatformCapacity {
            running: 1,
            starting: 0,
            limit: Some(2),
            over_limit: false,
            agents: 1,
            next: None,
        };
        let mac = FfiMacCapacity {
            ios: row.clone(),
            android: FfiPlatformCapacity { limit: None, ..row },
            limit: None,
            over_limit: false,
            agents: Some(FfiAgentCapacity { held: 3, limit: 32 }),
            weight_ios: 4,
            weight_slim: 3,
            weight_android: 8,
            memory: Some(FfiMemoryCapacity {
                estimated: 3 << 29,
                budget: 16 << 30,
            }),
            start_seconds: 360,
        };
        let report = serde_json::to_value(MacCapacity::from(mac.clone())).unwrap();
        assert_eq!(
            report,
            serde_json::json!({
                "ios": {"running": 1, "starting": 0, "limit": 2, "agents": 1},
                "android": {"running": 1, "starting": 0, "agents": 1},
                "agents": {"held": 0.75, "limit": 8.0},
                "weights": {"ios": 1.0, "slim": 0.75, "android": 2.0},
                "memory": {"estimated_gb": 1.5, "budget_gb": 16.0},
            })
        );
        let slow = FfiMacCapacity {
            start_seconds: 660,
            ..mac
        };
        assert_eq!(MacCapacity::from(slow).longest_start(), 660);
    }
}
