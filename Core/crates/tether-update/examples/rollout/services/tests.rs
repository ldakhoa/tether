use super::*;
use crate::Simulation;

#[test]
fn a_stopped_service_cannot_be_the_spare_for_an_update() {
    use tether_update::schedule::{Clock, Reason, Schedule};
    let sim = Simulation::new(Case::Success);
    let mut policy = sim.control.schedule.policy().unwrap().clone();
    policy.reserve_slots = 1;
    let clock = Clock {
        now: sim.control.now,
        zone: policy.window.zone.clone(),
        offset_minutes: 0,
        valid_until: sim.control.now + 86_400,
    };
    let schedule = Schedule::enabled(policy, sim.package.release);
    let preview = |spare: &Host| {
        schedule.preview(&clock, &[sim.services[0].inventory(0), spare.inventory(1)])
    };
    let mut spare = sim.services[1].clone();
    // Declining updates does not prevent an otherwise healthy worker taking jobs.
    spare.allowed = false;
    assert!(preview(&spare).batch.is_some());
    spare.desired = false;
    assert_eq!(preview(&spare).skipped["0"], Reason::Reserve);
    spare.desired = true;
    spare.drained = true;
    assert_eq!(preview(&spare).skipped["0"], Reason::Reserve);
    spare.drained = false;
    spare.holds = 1;
    assert_eq!(preview(&spare).skipped["0"], Reason::Reserve);
}

/// Use a real planner decision and exercise the service one operation at a time.
fn fixture(through: Stage) -> (Host, Command, Package) {
    let mut sim = Simulation::new(Case::Pilot);
    sim.advance().unwrap();
    let mut cmd = sim.control.rows[0]
        .command(sim.control.schedule.active().unwrap(), 0, Stage::Checking)
        .unwrap();
    let mut host = sim.services.remove(0);
    for stage in [
        Stage::Checking,
        Stage::Copying,
        Stage::Waiting,
        Stage::Installing,
        Stage::Restarting,
    ] {
        cmd.stage = stage;
        host.apply(&cmd, &sim.package, Case::Pilot, sim.control.now)
            .unwrap();
        if stage == through {
            return (host, cmd, sim.package);
        }
    }
    panic!("unexpected fixture boundary")
}

const UNKNOWN: &[fn(&mut Host)] = &[
    |h| h.installed.version = version("9.9.9"),
    |h| h.installed.schema ^= 3,
    |h| h.installed.digest[0] ^= 1,
    |h| h.saved.as_mut().unwrap().schema += 1,
    |h| h.approved_return.as_mut().unwrap().digest[0] ^= 1,
    |h| h.backup_ready = false,
    |h| h.compatible = false,
    |h| h.progress.as_mut().unwrap().id.push('1'),
    |h| h.progress.as_mut().unwrap().by_hub = false,
];

const UNAVAILABLE: &[fn(&mut Host)] = &[
    |h| h.generation += 1,
    |h| h.connected = false,
    |h| h.allowed = false,
    |h| h.desired = false,
    |h| h.holds = 1,
    |h| h.drained = !h.drained,
];

#[test]
fn the_adapter_refuses_a_drain_that_started_after_the_decision() {
    let (mut host, mut cmd, package) = fixture(Stage::Copying);
    cmd.stage = Stage::Waiting;
    host.drained = true;
    let before = host.clone();
    assert_eq!(
        host.apply(&cmd, &package, Case::Pilot, 100_000),
        Err(Incident::Changed)
    );
    assert_eq!(host, before);
}

#[test]
fn siblings_on_either_side_of_install_need_a_current_decision_and_backup() {
    for stage in [Stage::Waiting, Stage::Installing] {
        let (host, mut cmd, package) = fixture(stage);
        cmd.stage = Stage::Installing;
        host.pre_switch(&cmd, &package).unwrap();
        let stale: &[fn(&mut Host)] = &[
            |h| h.progress.as_mut().unwrap().stage = Stage::Checking,
            |h| h.progress.as_mut().unwrap().outcome = Some(Outcome::Failed),
            |h| h.staged.as_mut().unwrap().push(1),
        ];
        for alter in UNKNOWN.iter().chain(UNAVAILABLE).chain(stale) {
            let mut changed = host.clone();
            alter(&mut changed);
            assert!(changed.pre_switch(&cmd, &package).is_err());
            assert!(changed.apply(&cmd, &package, Case::Pilot, 100_000).is_err());
            assert_eq!(changed.operations, host.operations);
        }
    }
    let (mut switched, cmd, package) = fixture(Stage::Installing);
    let before = switched.clone();
    assert!(
        switched
            .apply(&cmd, &package, Case::Pilot, 100_000)
            .is_err()
    );
    assert_eq!(switched, before);
}

#[test]
fn recovery_refuses_unknown_images_and_only_accepts_the_known_partial_migration() {
    let (host, mut cmd, package) = fixture(Stage::Restarting);
    cmd.stage = Stage::Returning;
    for alter in UNKNOWN {
        let mut changed = host.clone();
        alter(&mut changed);
        assert_eq!(
            changed.apply(&cmd, &package, Case::Health, 100_000),
            Err(Incident::Rollback)
        );
        assert_eq!(changed.operations, host.operations);
        assert_eq!(changed.rollback, Rollback::Unavailable);
    }
    let (mut partial, mut cmd, package) = fixture(Stage::Waiting);
    cmd.stage = Stage::Installing;
    assert_eq!(
        partial.apply(&cmd, &package, Case::Migration, 100_000),
        Err(Incident::Migration)
    );
    cmd.stage = Stage::Returning;
    assert!(!partial.can_return(&cmd, Case::Health));
    let mut changed = partial.clone();
    changed.installed.schema = 2;
    assert!(!changed.can_return(&cmd, Case::Migration));
    partial
        .apply(&cmd, &package, Case::Migration, 100_001)
        .unwrap();
    partial.returned_to(&cmd).unwrap();
}

#[test]
fn changed_or_stopped_after_a_successful_restore_does_not_confirm_recovery() {
    for stage in [Stage::Waiting, Stage::Installing, Stage::Restarting] {
        let (mut host, mut cmd, package) = fixture(stage);
        cmd.stage = Stage::Returning;
        assert!(host.returned_to(&cmd).is_err());
        host.apply(&cmd, &package, Case::Health, 100_000).unwrap();
        host.returned_to(&cmd).unwrap();
        for alter in UNKNOWN.iter().chain(UNAVAILABLE) {
            let mut changed = host.clone();
            alter(&mut changed);
            assert!(changed.returned_to(&cmd).is_err());
            assert_eq!(changed.operations, host.operations);
        }
    }
}

#[test]
fn fresh_reads_cannot_reuse_an_old_reservation_or_a_missing_acknowledgment() {
    let (mut host, cmd, package) = fixture(Stage::Restarting);
    let first = host.reserve(&cmd);
    let old_read = host.read_device(Case::Pilot);
    let old_release = host.release(&first);
    first.verify(old_read.clone(), old_release.clone()).unwrap();
    let mut host: Host = serde_json::from_slice(&serde_json::to_vec(&host).unwrap()).unwrap();
    let second = host.reserve(&cmd);
    let read = host.read_device(Case::Pilot);
    assert_ne!(first, second);
    assert_eq!(host.release(&first), None);
    assert_eq!(host.holds, 1);
    assert_eq!(second.verify(read.clone(), None), Err(Incident::Health));
    assert_eq!(
        second.verify(read.clone(), old_release),
        Err(Incident::Health)
    );
    let release = host.release(&second);
    assert_eq!(
        second.verify(old_read, release.clone()),
        Err(Incident::Health)
    );
    assert_eq!(second.verify(None, release.clone()), Err(Incident::Health));
    second.verify(read, release).unwrap();
    assert_eq!(host.holds, 0);

    let before = host.operations.len();
    assert_eq!(
        host.probe(&cmd, &package.release, Case::Health),
        Err(Incident::Health)
    );
    assert_eq!(
        &host.operations[before..],
        &[Operation::Grant, Operation::Read, Operation::Release]
    );
    assert_eq!(host.holds, 0);
    host.saved = None;
    let before = host.operations.clone();
    assert_eq!(
        host.probe(&cmd, &package.release, Case::Pilot),
        Err(Incident::Compatibility)
    );
    assert_eq!(host.operations, before);
}
