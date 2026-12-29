//! A bounded schedule driving the actual update guardian and worker. The package,
//! service manager, clock, approval and target are fixtures in the Rig's own folder.

use super::rollout_runner::{request, returned};
use super::*;
use sha2::{Digest, Sha256};
use tether_update::Progress;
use tether_update::schedule::{
    self, Batch, Channel, Clock, Compatibility, Observation, Policy, Release, ResultKind, Role,
    Schedule, Verification, Window,
};

// A test-only device operation. The new program must change a freshly held target,
// and a reply left by another update cannot satisfy the probe.
const WORKER: &str = r#"#!/bin/sh
if [ "$1" = fixture-toggle ]; then
  [ "$2" = a@1 ] && [ "$(cat "$2")" = "off:$3" ] || exit 1
  printf '%s\n' "$3" >> operations || exit 1
  [ ! -f fail-toggle ] || exit 1
  printf 'on:%s' "$3" > "$2"
  exit $?
fi
echo tether 0.8.0
"#;

fn clock(now: u64) -> Clock {
    Clock {
        now,
        zone: "UTC".into(),
        offset_minutes: 0,
        valid_until: 3600,
    }
}

fn pilot(start: u64) -> (Schedule, Vec<schedule::Machine>) {
    let mut schedule = Schedule::enabled(
        Policy {
            channel: Channel::Stable,
            minimum_age_secs: 0,
            window: Window {
                zone: "UTC".into(),
                start: 0,
                end: 60,
            },
            work_secs: 300,
            reserve_slots: 1,
            max_batch: 2,
            downgrade_to: None,
        },
        Release {
            version: version(NEW),
            channel: Channel::Stable,
            published_at: 0,
            artifact: Sha256::digest(WORKER).into(),
            verification: Verification::ApprovedSignature,
        },
    );
    let hosts: Vec<_> = ["pilot", "north", "south", "reserve"]
        .into_iter()
        .enumerate()
        .map(|(index, id)| schedule::Machine {
            id: id.into(),
            role: Role::Worker,
            service: schedule::Service::Ready,
            version: version(OLD),
            artifact: None,
            compatibility: Compatibility::Compatible,
            active_leases: 0,
            free_slots: 1,
            recent_work: index as u64,
        })
        .collect();
    let batch = schedule.tick(&clock(start), &hosts).batch.unwrap();
    assert!(batch.pilot);
    assert_eq!(batch.machines, [("pilot".to_owned(), version(OLD))]);
    assert!(request(&batch, "north", version(OLD)).is_none());
    assert!(request(&batch, "pilot", version(NEW)).is_none());
    // Restart between reserving the batch and acting on the request.
    let mut restored: Schedule =
        serde_json::from_slice(&serde_json::to_vec(&schedule).unwrap()).unwrap();
    assert_eq!(
        restored.tick(&clock(start + 1), &hosts).blocked,
        Some(schedule::Reason::AwaitingResult)
    );
    (restored, hosts)
}

/// Capture pass_on's actual argv in place of the service command, parse that argv
/// with the real command parser, and run precisely that Ask on the stand-in.
fn dispatch(batch: &Batch, name: &str, rig: &Rig) -> Progress {
    let from = version(&rig.runs(Kind::Workers).unwrap());
    let order = request(batch, name, from).unwrap();
    assert!(!order.now);
    let staged = rig.prefix().join("fixture-worker");
    fs::write(&staged, WORKER).unwrap();
    assert_eq!(
        <[u8; 32]>::from(Sha256::digest(fs::read(staged).unwrap())),
        batch.release.artifact
    );
    let adapter = rig.root.join("update-command");
    script(
        &adapter,
        r#"#!/bin/sh
printf '%s\n' "$@" > "$(dirname "$0")/argv"
printf '{"started":"%s"}\n' "$5"
"#,
    );
    launch::pass_on(&adapter, &order).unwrap();
    let words = fs::read_to_string(rig.root.join("argv")).unwrap();
    let words: Vec<_> = words.lines().map(str::to_owned).collect();
    assert_eq!(words[0], "update");
    let command::Request::Update { ask, json: false } = command::parse(&words[1..]).unwrap() else {
        panic!("expected an update");
    };
    assert_eq!(
        ask,
        Ask {
            by_hub: Some(order.id.clone()),
            ..to(NEW)
        }
    );
    let state = rig.update(&ask).unwrap();
    let receipt = rig.folder().progress().unwrap();
    assert_eq!(receipt, state.progress);
    assert_eq!(receipt.id, order.id);
    assert!(receipt.by_hub);
    receipt
}

fn toggle(rig: &Rig, nonce: &str) -> bool {
    let target = rig.root.join("a@1");
    assert_eq!(rig.holds.compare_exchange(0, 1, SeqCst, SeqCst), Ok(0));
    fs::write(&target, format!("off:{nonce}")).unwrap();
    let ran = std::process::Command::new(rig.unit_program(Kind::Workers))
        .env_clear()
        .env("PATH", "/bin:/usr/bin")
        .current_dir(&rig.root)
        .args(["fixture-toggle", "a@1", nonce])
        .status();
    let changed = fs::read_to_string(&target).unwrap() == format!("on:{nonce}");
    let released = fs::remove_file(&target).is_ok();
    let held = rig.holds.swap(0, SeqCst);
    ran.is_ok_and(|status| status.success()) && changed && released && held == 1
}

fn observe(
    schedule: &mut Schedule,
    hosts: &[schedule::Machine],
    name: &str,
    rig: &Rig,
    receipt: &Progress,
    now: u64,
    work: bool,
) {
    let Some(batch) = schedule.active() else {
        return;
    };
    let Some(order) = request(batch, name, version(OLD)) else {
        return;
    };
    // Reject old ticks before any target operation, including after a restart.
    // These probes run serially, with a fresh clock sample for each installation.
    if receipt.id != order.id
        || !receipt.by_hub
        || !matches!(
            schedule.preview(&clock(now), hosts).blocked,
            Some(schedule::Reason::AwaitingResult | schedule::Reason::Observing)
        )
    {
        return;
    }
    rig.link();
    let status: serde_json::Value =
        serde_json::from_slice(&fs::read(rig.root.join("status.json")).unwrap()).unwrap();
    let state = rig.folder().state().unwrap().unwrap();
    let ready = |target: &str| {
        status["slots"].as_array().unwrap().iter().any(|slot| {
            slot["baseline"] == target && slot["state"] == "ready" && slot["hub"] == "connected"
        })
    };
    let connected = rig
        .pid(Kind::Workers)
        .is_some_and(|pid| status["pid"] == pid)
        && ready("a@1")
        && state.services[0].answering.iter().all(|name| ready(name));
    let artifact: [u8; 32] =
        Sha256::digest(fs::read(rig.unit_program(Kind::Workers)).unwrap()).into();
    let running = rig.runs(Kind::Workers).as_deref().and_then(Version::parse);
    let result = if returned(&order, version(OLD), receipt)
        && connected
        && artifact == batch.release.artifact
        && running == Some(order.version)
        && (!work || toggle(rig, &format!("{}-{now}", order.id)))
    {
        ResultKind::Healthy {
            version: order.version,
            useful: work,
        }
    } else {
        ResultKind::Failed
    };
    schedule.observe(&Observation {
        machine: name.into(),
        artifact: batch.release.artifact,
        started_at: batch.started_at,
        observed_at: now,
        result,
    });
}

#[test]
fn pilot_and_one_bounded_batch_drain_verify_work_and_release() {
    let (mut schedule, mut hosts) = pilot(10);
    let rig = Rig::with_workers();
    // These leases arrived after the planner's inventory snapshot.
    rig.holds.store(12, SeqCst);
    let receipt = dispatch(schedule.active().unwrap(), "pilot", &rig);
    let state = rig.folder().state().unwrap().unwrap();
    rig.check(&state, Outcome::Updated);
    assert_eq!(rig.holds.load(SeqCst), 0);
    assert_eq!(state.services[0].answering, ["a@1", "b@1"]);
    let (mut another, _) = pilot(20);
    let later = request(another.active().unwrap(), "pilot", version(OLD)).unwrap();
    assert!(!returned(&later, version(OLD), &receipt));
    let unchanged = another.clone();
    observe(&mut another, &hosts, "pilot", &rig, &receipt, 22, true);
    assert_eq!(another, unchanged);
    let mut local = receipt.clone();
    local.by_hub = false;
    let order = request(schedule.active().unwrap(), "pilot", version(OLD)).unwrap();
    assert!(!returned(&order, version(OLD), &local));
    // Ten minutes of healthy samples without a useful operation are insufficient.
    for now in (12..=612).step_by(60) {
        observe(&mut schedule, &hosts, "pilot", &rig, &receipt, now, false);
    }
    assert_eq!(
        schedule.preview(&clock(613), &hosts).blocked,
        Some(schedule::Reason::Observing)
    );
    observe(&mut schedule, &hosts, "pilot", &rig, &receipt, 613, true);
    assert!(schedule.active().is_none());
    assert!(!rig.root.join("a@1").exists());
    assert_eq!(rig.holds.load(SeqCst), 0);
    hosts[0].version = order.version;
    hosts[0].artifact = Some(schedule.release().unwrap().artifact);
    let next = schedule.tick(&clock(614), &hosts).batch.unwrap();
    assert!(!next.pilot);
    assert_eq!(
        next.machines,
        [
            ("north".to_owned(), version(OLD)),
            ("south".to_owned(), version(OLD))
        ]
    );
    for (name, at) in [("north", 615), ("south", 616)] {
        let worker = Rig::with_workers();
        let progress = dispatch(&next, name, &worker);
        observe(&mut schedule, &hosts, name, &worker, &progress, at, true);
        assert_eq!(worker.holds.load(SeqCst), 0);
        assert_eq!(schedule.active().is_some(), name == "north");
    }
    assert_eq!(
        rig.calls()
            .iter()
            .filter(|line| line.starts_with("install "))
            .count(),
        1
    );
}

#[test]
fn probes_are_fresh_and_every_previously_connected_target_must_stay_up() {
    for answered in [true, false] {
        let (mut schedule, hosts) = pilot(10);
        let rig = Rig::with_workers();
        if !answered {
            rig.short.lock().unwrap().extend(["b@1 0.7.0", "b@1 0.8.0"]);
            rig.link();
        }
        let receipt = dispatch(schedule.active().unwrap(), "pilot", &rig);
        assert_eq!(receipt.outcome, Some(Outcome::Updated));
        let state = rig.folder().state().unwrap().unwrap();
        assert_eq!(
            state.services[0].answering.iter().any(|id| id == "b@1"),
            answered
        );
        let operations = || fs::read_to_string(rig.root.join("operations")).unwrap();
        observe(&mut schedule, &hosts, "pilot", &rig, &receipt, 12, true);
        let saved = schedule.clone();
        schedule = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        for tick in [12, 11] {
            observe(&mut schedule, &hosts, "pilot", &rig, &receipt, tick, true);
        }
        assert_eq!(schedule, saved);
        assert_eq!(operations(), format!("{}-12\n", receipt.id));
        observe(&mut schedule, &hosts, "pilot", &rig, &receipt, 72, true);
        let two = format!("{0}-12\n{0}-72\n", receipt.id);
        assert_eq!(operations(), two);
        if answered {
            // The update has succeeded. Only the second target disappears later.
            rig.short.lock().unwrap().push("b@1 0.8.0");
            observe(&mut schedule, &hosts, "pilot", &rig, &receipt, 132, true);
            assert_eq!(
                schedule.tick(&clock(133), &hosts).blocked,
                Some(schedule::Reason::Unhealthy)
            );
            assert_eq!(operations(), two);
        } else {
            for tick in (132..=612).step_by(60) {
                observe(&mut schedule, &hosts, "pilot", &rig, &receipt, tick, false);
            }
            assert!(schedule.active().is_none());
        }
        assert_eq!(rig.holds.load(SeqCst), 0);
    }
}

#[test]
fn stalled_drain_rollback_or_changed_build_freezes_expansion() {
    for fault in [
        "held",
        "rollback",
        "down",
        "replaced",
        "disconnected",
        "work",
    ] {
        let (mut schedule, hosts) = pilot(10);
        let rig = Rig::with_workers();
        match fault {
            "held" => {
                rig.holds.store(1, SeqCst);
                rig.keep.store(true, SeqCst);
            }
            "rollback" => rig.short.lock().unwrap().push("b@1 0.8.0"),
            "down" => rig.dies.lock().unwrap().extend([NEW, OLD]),
            _ => {}
        }
        let receipt = dispatch(schedule.active().unwrap(), "pilot", &rig);
        match fault {
            "held" => {
                assert_eq!(receipt.reason, Some(Reason::HoldsRemain));
                assert_eq!(rig.holds.load(SeqCst), 1);
                assert!(!rig.calls().iter().any(|line| line.starts_with("install ")));
            }
            "rollback" => {
                assert_eq!(receipt.reason, Some(Reason::NotJoined));
                assert_eq!(receipt.failed_at, Some(Stage::Restarting));
                rig.check(&rig.folder().state().unwrap().unwrap(), Outcome::Failed);
            }
            "down" => assert!(receipt.down),
            "replaced" => program(&rig.unit_program(Kind::Workers), NEW),
            "disconnected" => rig.short.lock().unwrap().push("a@1 0.8.0"),
            "work" => fs::write(rig.root.join("fail-toggle"), "").unwrap(),
            _ => unreachable!(),
        }
        observe(&mut schedule, &hosts, "pilot", &rig, &receipt, 12, true);
        assert!(!rig.root.join("a@1").exists());
        assert_eq!(rig.holds.load(SeqCst), u64::from(fault == "held"));
        if matches!(fault, "replaced" | "disconnected" | "work") {
            assert_eq!(receipt.outcome, Some(Outcome::Updated));
        }
        assert_eq!(
            schedule.tick(&clock(13), &hosts).blocked,
            Some(schedule::Reason::Unhealthy),
            "{fault}"
        );
        assert_eq!(schedule.resume(14), Err(schedule::Reason::Unhealthy));
    }
}
