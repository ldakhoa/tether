//! What `worker status` shows. The running supervisor writes the same document to its private
//! state folder. It holds states, typed reasons, counts and baselines: no paths and no tokens.
use std::collections::BTreeMap;

use serde_json::{Value, json};
use tether_fleet_client::worker::Platform;
use tether_fleet_client::worker::installed::Stale;

use super::config::{Started, WorkersFile};
use super::learn::Learned;
use super::plan::{Readings, TargetState};
use super::run::phase_of;
use super::slots::{SlotRecord, State};

pub struct Input<'a> {
    pub file: &'a WorkersFile,
    pub platforms: &'a [Platform],
    pub slots: &'a [SlotRecord],
    pub targets: &'a BTreeMap<String, TargetState>,
    pub learned: &'a Learned,
    /// Why a target's baseline no longer fits this Mac, by its name and version.
    pub stale: &'a BTreeMap<String, Stale>,
    pub readings: Option<Readings>,
    pub running: bool,
    pub draining: bool,
    pub decision: Option<(&'static str, Option<u64>)>,
    pub pid: Option<u32>,
    pub now: u64,
}

/// True when a phase has taken `factor` times its usual length and at least `after_ms`.
pub(super) fn stalled(
    record: &SlotRecord,
    learned: &Learned,
    factor: u32,
    after_ms: u64,
    now: u64,
) -> bool {
    let Some((phase, began)) = phase_of(record) else {
        return false;
    };
    let Some(baseline) = record.baseline.as_deref() else {
        return false;
    };
    let Some(usual) = learned.usual(baseline, phase) else {
        return false;
    };
    now.saturating_sub(began) >= usual.saturating_mul(factor.into()).max(after_ms)
}

fn platform_name(platform: Option<Platform>) -> Value {
    match platform {
        Some(Platform::Ios) => "ios".into(),
        Some(Platform::Android) => "android".into(),
        None => Value::Null,
    }
}

pub fn build(input: Input<'_>) -> Value {
    let limits = &input.file.limits;
    // A file that loaded has a duration here.
    let stalled_after = input
        .file
        .timing()
        .map_or(u64::MAX, |t| t.stalled_after.as_millis() as u64);
    let occupied = input
        .slots
        .iter()
        .filter(|s| s.state.busy())
        .collect::<Vec<_>>();
    let count = |p: Platform| occupied.iter().filter(|s| s.platform == Some(p)).count();
    let estimate = limits.reserve_gb
        + occupied
            .iter()
            .map(|s| match s.platform {
                Some(Platform::Ios) => limits.ios_gb,
                Some(Platform::Android) => limits.android_gb,
                None => limits.ios_gb.max(limits.android_gb),
            })
            .sum::<f64>();
    let slots = input
        .slots
        .iter()
        .enumerate()
        .map(|(index, record)| {
            // Without a running supervisor nobody watches a busy slot: say so.
            let state = if !input.running && record.state.busy() && record.state != State::Parked {
                State::Unknown
            } else {
                record.state
            };
            json!({
                "slot": index + 1,
                "state": state,
                "baseline": record.baseline,
                "platform": platform_name(record.platform),
                "started": record.warm,
                "since": record.since,
                "reason": record.reason,
                "stalled": input.running
                    && stalled(record, input.learned, limits.stalled_factor, stalled_after, input.now),
                "generation": record.generation,
                "pool_slot": record.pool_slot,
                "garbage_lines": record.seen.garbage,
                "hub": record.hub,
                "bookable": input.running && record.bookable(),
                "quiet": record.quiet,
            })
        })
        .collect::<Vec<_>>();
    let targets = input
        .file
        .targets
        .iter()
        .enumerate()
        .map(|(index, target)| {
            let id = target.id();
            let state = input.targets.get(id).cloned().unwrap_or_default();
            let mine = input
                .slots
                .iter()
                .filter(|s| {
                    s.baseline.as_deref() == Some(id)
                        && matches!(
                            s.state,
                            State::Provisioning | State::Starting | State::Ready | State::Held
                        )
                });
            let (have, held, bookable) = mine.fold((0, 0, 0), |(have, held, bookable), s| {
                (have + 1, held + usize::from(s.state == State::Held), bookable + usize::from(s.bookable()))
            });
            let started = match target.started() {
                Started::Count(n) => json!({"mode": "count", "goal": n}),
                Started::Learn { most } => {
                    let estimate = input.learned.estimate(id, most, limits.learn_after, input.now);
                    json!({"mode": "learn", "goal": estimate.count, "most": most, "why": estimate.why})
                }
            };
            json!({
                "baseline": id,
                "platform": platform_name(input.platforms.get(index).copied()),
                "ready": target.ready,
                "have": have,
                "free": have - held,
                "held": held,
                "bookable": bookable,
                "started": started,
                "missed": input.learned.missed(id, input.now),
                "stale": input.stale.get(id).map(|stale| stale.as_str()),
                "idle_cooled": state.idle_cooled,
                "failures": state.failures,
                "stopped": state.stopped,
                "retry_after": (state.not_before > input.now).then_some(state.not_before),
            })
        })
        .collect::<Vec<_>>();
    let (why, until) = input
        .decision
        .map_or((Value::Null, None), |(why, until)| (why.into(), until));
    json!({
        "version": 1,
        "running": input.running,
        "pid": input.pid,
        "draining": input.draining,
        "updated": input.now,
        "fill": {"waiting_for": why, "next": until},
        "limits": {
            "total": limits.total, "ios": limits.ios, "android": limits.android, "boots": limits.boots,
            "memory_estimate_gb": estimate, "free_disk_gb_needed": limits.free_disk_gb,
            "on_demand": limits.on_demand, "on_demand_ios": limits.on_demand_ios,
            "on_demand_android": limits.on_demand_android, "stalled_factor": limits.stalled_factor,
        },
        "in_use": {"total": occupied.len(), "ios": count(Platform::Ios), "android": count(Platform::Android)},
        "measured": input.readings.map(|r| json!({
            "memory_pressure": r.pressure, "memory_gb": r.memory_gb, "free_disk_gb": r.free_disk_gb,
        })),
        "targets": targets,
        "slots": slots,
    })
}

fn ago(now: u64, since: u64) -> String {
    let secs = now.saturating_sub(since) / 1000;
    match secs {
        0..=119 => format!("{secs} s"),
        120..=7199 => format!("{} min", secs / 60),
        _ => format!("{} h", secs / 3600),
    }
}

pub fn render(status: &Value, now: u64) -> String {
    let mut out = Vec::new();
    let running = status["running"] == true;
    out.push(match (running, status["draining"] == true) {
        (true, true) => "Supervisor running and draining.".to_owned(),
        (true, false) => format!(
            "Supervisor running. Filling: {}.",
            status["fill"]["waiting_for"]
                .as_str()
                .unwrap_or("unknown")
                .replace('_', " ")
        ),
        (false, _) => "No supervisor runs for this file. Busy slots show as unknown.".to_owned(),
    });
    let limits = &status["limits"];
    let in_use = &status["in_use"];
    out.push(format!(
        "In use {} of {} (iOS {} of {}, Android {} of {}), {} boot(s) at a time.",
        in_use["total"],
        limits["total"],
        in_use["ios"],
        limits["ios"],
        in_use["android"],
        limits["android"],
        limits["boots"]
    ));
    let kept = |field: &str| limits[field].as_u64().unwrap_or(0);
    let (ios, android) = (kept("on_demand_ios"), kept("on_demand_android"));
    if ios + android > 0 {
        out.push(format!(
            "Kept for unstarted devices: {ios} iOS slot(s), {android} Android slot(s), {} for either.",
            kept("on_demand")
        ));
    }
    let measured = &status["measured"];
    if measured.is_object() {
        let pressure = match measured["memory_pressure"].as_i64() {
            Some(1) => "normal",
            Some(2) => "warning",
            Some(4) => "critical",
            _ => "unreadable",
        };
        out.push(format!(
            "Memory estimate {:.1} of {:.1} GB (estimated, not reserved); memory pressure {pressure}; free disk {:.0} GB, needs {}.",
            limits["memory_estimate_gb"].as_f64().unwrap_or(0.0),
            measured["memory_gb"].as_f64().unwrap_or(0.0),
            measured["free_disk_gb"].as_f64().unwrap_or(0.0),
            limits["free_disk_gb_needed"]
        ));
    }
    for target in status["targets"].as_array().into_iter().flatten() {
        let started = &target["started"];
        let goal = if started["mode"] == "learn" {
            format!(
                "started {} (learned: {}, at most {})",
                started["goal"],
                started["why"].as_str().unwrap_or(""),
                started["most"]
            )
        } else {
            format!("started {}", started["goal"])
        };
        let mut line = format!(
            "{}: {} free of {} wanted, {} held, {goal}",
            target["baseline"].as_str().unwrap_or("?"),
            target["free"],
            target["ready"],
            target["held"]
        );
        let waiting = target["free"]
            .as_u64()
            .unwrap_or(0)
            .saturating_sub(target["bookable"].as_u64().unwrap_or(0));
        if running && waiting > 0 {
            line.push_str(&format!(" ({waiting} not bookable through the hub)"));
        }
        // An older supervisor does not count them.
        if let Some(missed) = target["missed"].as_u64().filter(|missed| *missed > 0) {
            line.push_str(&format!(
                ", {missed} grant(s) in 24 hours found no started device"
            ));
        }
        if target["stopped"] == true {
            line.push_str("; stopped after 3 failures in a row");
        } else if let Some(at) = target["retry_after"].as_u64()
            && at > now
        {
            line.push_str(&format!("; retrying in {}", ago(at, now)));
        }
        out.push(line + ".");
        if let Some(reason) = target["stale"].as_str()
            && let Ok(stale) = serde_json::from_value::<Stale>(reason.into())
        {
            out.push(format!(
                "{} is stale. {}",
                target["baseline"].as_str().unwrap_or("?"),
                stale.sentence()
            ));
        }
    }
    for slot in status["slots"].as_array().into_iter().flatten() {
        let state = slot["state"].as_str().unwrap_or("unknown");
        let mut line = format!("Slot {}: {state}", slot["slot"]);
        if state != "free" {
            if let Some(baseline) = slot["baseline"].as_str() {
                line.push_str(&format!(" {baseline}"));
            }
            // A damaged record does not say since when.
            if let Some(since) = slot["since"].as_u64().filter(|since| *since > 0) {
                line.push_str(&format!(" for {}", ago(now, since)));
            }
        }
        if let Some(reason) = slot["reason"].as_str() {
            line.push_str(&format!(" ({reason})"));
        }
        match (state, slot["hub"].as_str()) {
            ("ready", Some("refused")) => {
                line.push_str(", not bookable: the hub refused its worker (check the token)")
            }
            ("ready", Some("failed")) => {
                line.push_str(", not bookable: its worker cannot join the hub")
            }
            ("ready", Some("connecting" | "reconnecting") | None) => {
                line.push_str(", not bookable yet: its worker has not joined the hub")
            }
            _ => {}
        }
        if slot["quiet"] == false && matches!(state, "ready") {
            line.push_str(", did not become quiet after its start");
        }
        if slot["stalled"] == true {
            // An older supervisor does not say its factor: it was three.
            match limits["stalled_factor"].as_u64().unwrap_or(3) {
                1 => line.push_str(", stalled: longer than usual"),
                3 => line.push_str(", stalled: three times longer than usual"),
                times => line.push_str(&format!(", stalled: {times} times longer than usual")),
            }
        }
        out.push(line + ".");
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::super::learn::Phase;
    use super::*;

    #[test]
    fn a_phase_is_stalled_after_three_times_its_usual_length_and_at_least_two_minutes() {
        let file: WorkersFile = serde_json::from_value(json!({
            "version": 1, "hub": "https://hub.example.com", "pool": "/Users/someone/pool",
            "state": "/Users/someone/state", "tokens": "/Users/someone/tokens",
            "limits": {"total": 1}, "targets": [{"baseline": "phone@1", "ready": 1}]}))
        .unwrap();
        let began = 1_000_000;
        let shown = |state: State, usual: Option<u64>, elapsed: u64, running: bool| {
            let mut learned = Learned::default();
            // Another baseline's times say nothing about this one.
            learned.record_time("tablet@1", Phase::Starting, 1);
            if let Some(usual) = usual {
                learned.record_time("phone@1", Phase::Starting, usual);
            }
            let slot = SlotRecord {
                state,
                baseline: Some("phone@1".into()),
                platform: Some(Platform::Ios),
                spawned_at: Some(1),
                provisioned_at: Some(began),
                ..SlotRecord::default()
            };
            let now = began + elapsed;
            let status = build(Input {
                file: &file,
                platforms: &[Platform::Ios],
                slots: &[slot],
                targets: &BTreeMap::new(),
                learned: &learned,
                stale: &BTreeMap::new(),
                readings: None,
                running,
                draining: false,
                decision: None,
                pid: None,
                now,
            });
            let stalled = status["slots"][0]["stalled"].as_bool().unwrap();
            assert_eq!(render(&status, now).contains("stalled"), stalled);
            stalled
        };
        // Usually 100 s: three times that is what counts.
        assert!(!shown(State::Starting, Some(100_000), 299_999, true));
        assert!(shown(State::Starting, Some(100_000), 300_000, true));
        // Usually 10 s: 30 s is no reason to worry yet, two minutes are.
        assert!(!shown(State::Starting, Some(10_000), 119_999, true));
        assert!(shown(State::Starting, Some(10_000), 120_000, true));
        // Nothing to compare with, a phase without an end, and nobody watching.
        assert!(!shown(State::Starting, None, 86_400_000, true));
        assert!(!shown(State::Held, Some(10_000), 86_400_000, true));
        assert!(!shown(State::Starting, Some(10_000), 86_400_000, false));
    }

    #[test]
    fn stalled_after_and_stalled_factor_say_when_a_phase_is_stalled() {
        let shown = |limits: Value, elapsed: u64| {
            let file: WorkersFile = serde_json::from_value(json!({
                "version": 1, "hub": "https://hub.example.com", "pool": "/Users/someone/pool",
                "state": "/Users/someone/state", "tokens": "/Users/someone/tokens",
                "limits": limits, "targets": [{"baseline": "phone@1", "ready": 1}]}))
            .unwrap();
            let mut learned = Learned::default();
            learned.record_time("phone@1", Phase::Starting, 100_000);
            let began = 1_000_000;
            let slot = SlotRecord {
                state: State::Starting,
                baseline: Some("phone@1".into()),
                platform: Some(Platform::Ios),
                spawned_at: Some(1),
                provisioned_at: Some(began),
                ..SlotRecord::default()
            };
            let status = build(Input {
                file: &file,
                platforms: &[Platform::Ios],
                slots: &[slot],
                targets: &BTreeMap::new(),
                learned: &learned,
                stale: &BTreeMap::new(),
                readings: None,
                running: true,
                draining: false,
                decision: None,
                pid: None,
                now: began + elapsed,
            });
            (
                status["slots"][0]["stalled"].as_bool().unwrap(),
                render(&status, began + elapsed),
            )
        };
        // Usually 100 s. The least time counts when it is the longer one.
        let after = json!({"total": 1, "stalled_after": "10m"});
        assert!(!shown(after.clone(), 599_999).0);
        assert!(shown(after, 600_000).0);
        let factor = json!({"total": 1, "stalled_after": "10s", "stalled_factor": 5});
        assert!(!shown(factor.clone(), 499_999).0);
        let (stalled, text) = shown(factor, 500_000);
        assert!(
            stalled && text.contains("stalled: 5 times longer than usual"),
            "{text}"
        );
        let once = json!({"total": 1, "stalled_after": "10s", "stalled_factor": 1});
        assert!(
            shown(once, 100_000)
                .1
                .contains("stalled: longer than usual")
        );
    }
}
