use super::report::{Incident, Migration, Phase, Rollback, State};
use super::services::{Image, Operation, version};
use super::*;
use sha2::Digest;
use tether_update::Stage;

fn finish(mut sim: Simulation) -> Simulation {
    for _ in 0..200 {
        let copy = Simulation::restore(sim.save().unwrap().as_bytes()).unwrap();
        assert_eq!(copy, sim);
        if copy.control.state != State::Running {
            return copy;
        }
        sim = copy;
        sim.advance().unwrap();
    }
    panic!("controller did not settle");
}

fn after(stage: Stage) -> Simulation {
    let mut sim = Simulation::new(Case::Pilot);
    for _ in 0..20 {
        sim.advance().unwrap();
        if sim
            .control
            .dispatched
            .as_ref()
            .is_some_and(|cmd| cmd.stage == stage)
        {
            return sim;
        }
    }
    panic!("stage was never dispatched");
}

fn installs(host: &services::Host) -> usize {
    host.operations
        .iter()
        .filter(|&&op| op == Operation::Install)
        .count()
}

#[test]
fn restarting_at_every_boundary_updates_a_pilot_a_pair_then_the_combined_host() {
    let mut sim = Simulation::new(Case::Success);
    let mut batches = vec![];
    for _ in 0..100 {
        sim = Simulation::restore(sim.save().unwrap().as_bytes()).unwrap();
        if let Some(batch) = sim.control.schedule.active() {
            let ids: Vec<_> = batch.machines.iter().map(|(id, _)| id.clone()).collect();
            if batches.last() != Some(&ids) {
                batches.push(ids);
            }
        }
        if sim.control.state == State::Complete {
            break;
        }
        sim.advance().unwrap();
    }
    assert_eq!(batches, [vec!["0"], vec!["1", "2"], vec!["3"]]);
    assert_eq!(sim.control.state, State::Complete);
    assert_eq!(sim.control.pilot, Some(1));
    assert_eq!(sim.report().machines[0].health_seconds, 600);
    for host in &sim.services {
        assert_eq!(installs(host), 1);
        assert_eq!(host.holds, 0);
        assert_eq!(host.installed.version, version("1.2.0"));
        assert_eq!(host.installed.schema, 2);
        assert!(host.staged.is_none());
    }
    use Operation::*;
    assert_eq!(
        sim.services[3].operations,
        [
            DrainWorkers,
            DrainHub,
            Install,
            StartHub,
            StartWorkers,
            Grant,
            Read,
            Release
        ]
    );
    let ended = sim.clone();
    sim.advance().unwrap();
    assert_eq!(sim, ended);
    assert!(sim.resume().is_err());
}

#[test]
fn a_shared_hub_can_only_return_when_every_worker_is_idle_and_reachable() {
    let mut sim = Simulation::new(Case::Success);
    for _ in 0..100 {
        sim.advance().unwrap();
        if sim.services[3].operations.contains(&Operation::StartHub) {
            break;
        }
    }
    sim.pause();
    assert_eq!(sim.control.rows[3].phase, Phase::Observing);
    let previous = sim.services[3].operations.clone();
    for (connected, holds, reason) in [
        (true, 1, Incident::Busy),
        (false, 0, Incident::Disconnected),
    ] {
        let mut interrupted = Simulation::restore(sim.save().unwrap().as_bytes()).unwrap();
        interrupted.services[0].connected = connected;
        interrupted.services[0].holds = holds;
        let sibling = interrupted.services[0].clone();
        interrupted.resume().unwrap();
        let end = finish(interrupted);
        assert_eq!(end.control.state, State::Stopped);
        assert_eq!(end.control.rows[3].phase, Phase::Quarantined);
        assert_eq!(end.control.rows[3].incident, Some(reason));
        assert_eq!(end.services[3].operations, previous);
        assert_eq!(end.services[0], sibling);
    }
    // With the fleet still idle a timed-out pause can safely restore once.
    sim.control.now = sim.control.schedule.active().unwrap().deadline;
    sim.resume().unwrap();
    let end = finish(sim);
    assert_eq!(end.control.rows[3].phase, Phase::Restored);
    assert_eq!(end.control.rows[3].incident, Some(Incident::Timeout));
    use Operation::*;
    assert_eq!(
        &end.services[3].operations[previous.len()..],
        &[DrainWorkers, DrainHub, Restore, StartHub, StartWorkers]
    );
}

#[test]
fn sample_and_display_consume_the_same_projection() {
    let mut sim = Simulation::new(Case::Pilot);
    for _ in 0..40 {
        if sim.control.rows[0].healthy_for == 300 {
            break;
        }
        sim.advance().unwrap();
    }
    let fixture = include_str!("../../../../../Fleet/Tests/fixtures/rollout-status.json");
    assert_eq!(
        serde_json::to_value(sim.report()).unwrap(),
        serde_json::from_str::<serde_json::Value>(fixture).unwrap()
    );
    let text = sim.report().to_string();
    for word in ["1.1.0", "1.2.0", "Observing", "300 s", "Eligible"] {
        assert!(text.contains(word));
    }
    let deadline = sim.control.schedule.active().unwrap().deadline;
    sim.pause();
    assert_eq!(sim.control.rows[0].healthy_for, 0);
    let mut resumed = Simulation::restore(sim.save().unwrap().as_bytes()).unwrap();
    resumed.advance().unwrap();
    assert_eq!(sim, resumed);
    resumed.resume().unwrap();
    let saved = resumed.clone();
    assert!(resumed.resume().is_err());
    assert_eq!(resumed, saved);
    assert_eq!(
        resumed.control.schedule.active().unwrap().deadline,
        deadline
    );
    let end = finish(resumed);
    assert_eq!(end.control.state, State::Complete);
    assert_eq!(installs(&end.services[0]), 1);
    assert!(end.control.now >= sim.control.now + 600);
}

#[test]
fn only_an_operator_can_enable_an_exact_downgrade() {
    let allowed = finish(Simulation::new(Case::ApprovedDowngrade));
    assert_eq!(allowed.control.state, State::Complete);
    let row = &allowed.report().machines[0];
    assert!(row.downgrade_approved);
    assert_eq!(row.prior, version("1.3.0"));
    assert_eq!(row.observed, Some(version("1.2.0")));
    let denied = finish(Simulation::new(Case::Downgrade));
    assert_eq!(denied.control.state, State::Stopped);
    assert!(denied.services[0].operations.is_empty());
    assert!(!denied.report().machines[0].downgrade_approved);
    assert_eq!(
        denied.report().machines[0].incident,
        Some(Incident::Downgrade)
    );
}

#[test]
fn no_service_or_signed_approval_means_no_dispatch() {
    for case in [
        Case::Disabled,
        Case::NoService,
        Case::Unsigned,
        Case::Checksum,
    ] {
        let sim = finish(Simulation::new(case));
        assert_eq!(sim.control.state, State::Disabled);
        assert_eq!(sim.control.pilot, None);
        assert!(sim.services[0].operations.is_empty());
        assert!(sim.services[0].staged.is_none());
    }
    let mut sim = Simulation::new(Case::Pilot);
    sim.package.bytes.push(2);
    sim.package.release.artifact = sha2::Sha256::digest(&sim.package.bytes).into();
    assert_eq!(
        sim.package.verify(&sim.package.bytes),
        Err(Incident::Unverified)
    );
}

#[test]
fn recheck_identity_approval_and_staged_bytes_before_switching() {
    for reason in [
        Incident::Changed,
        Incident::OperatorStop,
        Incident::Service,
        Incident::Artifact,
        Incident::Busy,
        Incident::Compatibility,
    ] {
        let mut sim = after(Stage::Waiting);
        let host = &mut sim.services[0];
        match reason {
            Incident::Changed => host.generation += 1,
            Incident::OperatorStop => host.desired = false,
            Incident::Service => host.allowed = false,
            Incident::Artifact => host.staged.as_mut().unwrap().push(0),
            Incident::Busy => host.holds = 1,
            Incident::Compatibility => host.saved = None,
            _ => unreachable!(),
        }
        let end = finish(sim);
        assert_eq!(installs(&end.services[0]), 0);
        assert_eq!(end.control.state, State::Stopped);
        assert_eq!(end.control.rows[0].incident, Some(reason));
        if reason != Incident::Artifact {
            assert!(
                !end.services[0]
                    .operations
                    .contains(&Operation::StartWorkers)
            );
        }
    }
}

#[test]
fn resume_never_adopts_an_independent_drain() {
    for stage in [None, Some(Stage::Checking), Some(Stage::Copying)] {
        let mut sim = match stage {
            None => {
                let mut selected = Simulation::new(Case::Pilot);
                selected.advance().unwrap();
                selected
            }
            Some(stage) => after(stage),
        };
        sim.pause();
        sim.services[0].drained = true;
        let before = sim.services[0].clone();
        let mut resumed = Simulation::restore(sim.save().unwrap().as_bytes()).unwrap();
        resumed.resume().unwrap();
        let end = finish(resumed);
        assert_eq!(end.control.state, State::Stopped);
        assert_eq!(end.control.rows[0].phase, Phase::Quarantined);
        assert_eq!(end.control.rows[0].incident, Some(Incident::Changed));
        assert_eq!(end.services[0], before);
    }
}

#[test]
fn operator_stop_before_install_or_restart_is_never_undone() {
    let stopped = finish(Simulation::new(Case::OperatorStop));
    assert_eq!(
        stopped.control.rows[0].incident,
        Some(Incident::OperatorStop)
    );
    assert_eq!(stopped.control.rows[0].phase, Phase::Stopped);
    assert!(!stopped.services[0].desired);
    assert!(stopped.services[0].operations.is_empty());
    for stage in [Stage::Copying, Stage::Installing, Stage::Restarting] {
        let mut sim = after(stage);
        sim.services[0].desired = false;
        let before = sim.services[0].operations.clone();
        let end = finish(sim);
        assert_eq!(end.control.rows[0].incident, Some(Incident::OperatorStop));
        assert_eq!(before, end.services[0].operations);
        assert_eq!(end.report().machines[0].observed, None);
    }
}

#[test]
fn a_missing_or_unrelated_receipt_is_never_retried() {
    for stage in [
        Stage::Checking,
        Stage::Copying,
        Stage::Waiting,
        Stage::Installing,
        Stage::Restarting,
    ] {
        for wrong in [false, true] {
            let mut sim = after(stage);
            if wrong {
                sim.receipt.as_mut().unwrap().0.request.id.push('0');
            } else {
                sim.receipt = None;
            }
            let before = sim.services[0].operations.clone();
            let end = finish(sim);
            assert_eq!(end.control.rows[0].incident, Some(Incident::Uncertain));
            assert_eq!(end.control.rows[0].phase, Phase::Quarantined);
            assert_eq!(end.services[0].operations, before);
        }
    }
}

#[test]
fn each_failure_stops_the_next_batch_and_recovers_only_when_safe() {
    for (case, reason, phase) in [
        (Case::Artifact, Incident::Artifact, Phase::Stopped),
        (Case::Incompatible, Incident::Compatibility, Phase::Stopped),
        (Case::NoBackup, Incident::Compatibility, Phase::Stopped),
        (Case::Busy, Incident::Busy, Phase::Stopped),
        (Case::Changed, Incident::Changed, Phase::Quarantined),
        (
            Case::Disconnected,
            Incident::Disconnected,
            Phase::Quarantined,
        ),
        (Case::Migration, Incident::Migration, Phase::Restored),
        (Case::Timeout, Incident::Timeout, Phase::Restored),
        (Case::Health, Incident::Health, Phase::Restored),
        (Case::Uncertain, Incident::Uncertain, Phase::Quarantined),
        (Case::Rollback, Incident::Health, Phase::Quarantined),
    ] {
        let mut end = finish(Simulation::new(case));
        assert_eq!(end.control.state, State::Stopped, "{case:?}");
        assert!(end.resume().is_err());
        let row = &end.report().machines[0];
        assert_eq!(row.incident, Some(reason), "{case:?}");
        assert_eq!(row.phase, phase, "{case:?}");
        assert!(end.report().to_string().contains(reason.recovery()));
        let host = &end.services[0];
        assert!(installs(host) <= 1);
        if phase == Phase::Restored {
            assert_eq!(row.migration, Migration::Restored);
            assert_eq!(row.rollback, Rollback::Returned);
            assert_eq!(host.installed, Image::original(row.prior));
        }
        if case == Case::Rollback {
            assert_eq!(row.rollback, Rollback::Failed);
        }
        if case == Case::Health {
            assert_eq!(host.holds, 0);
        }
    }
}

#[test]
fn one_failed_member_rolls_back_the_pair_and_never_touches_the_hub() {
    let sim = finish(Simulation::new(Case::BatchFailure));
    assert_eq!(sim.control.state, State::Stopped);
    assert_eq!(sim.control.rows[0].phase, Phase::Verified);
    assert_eq!(sim.control.rows[1].phase, Phase::Restored);
    assert_eq!(sim.control.rows[2].phase, Phase::Restored);
    assert_eq!(sim.control.rows[3].phase, Phase::Pending);
    assert!(sim.services[3].operations.is_empty());
    assert_eq!(sim.services[2].holds, 0);
}

#[test]
fn resume_refuses_truncated_inconsistent_oversized_and_display_records() {
    let mut sim = after(Stage::Waiting);
    let bytes = sim.save().unwrap();
    assert!(Simulation::restore(&bytes.as_bytes()[..bytes.len() - 1]).is_err());
    assert!(Simulation::restore(&vec![0; checkpoint::LIMIT + 1]).is_err());
    assert!(Simulation::restore(&serde_json::to_vec(&sim.report()).unwrap()).is_err());
    let altered = bytes.replace("1.2.0", "1.2.5");
    assert!(Simulation::restore(altered.as_bytes()).is_err());
    sim.control.dispatched.as_mut().unwrap().slot = 9;
    assert!(Simulation::restore(sim.save().unwrap().as_bytes()).is_err());
}

#[test]
fn command_line_requires_an_explicit_fixture_and_keeps_the_journal_private() {
    let cli = |command: &str, stdin: &str| {
        run(
            &command
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>(),
            stdin.as_bytes(),
        )
    };
    for invalid in [
        "",
        "success",
        "--simulate unsupported",
        "--simulate pilot --steps 501",
        "--simulate health --checkpoint --json",
        "--simulate resume",
        "--simulate success --live",
    ] {
        assert!(cli(invalid, "").is_err());
    }
    let saved = cli("--simulate success --steps 5 --pause --checkpoint", "").unwrap();
    assert!(saved.contains("paused"));
    let report = cli("--simulate resume --json", &saved).unwrap();
    assert!(report.contains("complete"));
    for key in [
        "digest",
        "operations",
        "saved",
        "schedule",
        "checksum",
        "dispatched",
        "signature",
    ] {
        assert!(!report.contains(key));
    }
}

#[test]
fn an_interrupted_return_is_journaled_and_never_repeated() {
    for (case, drop_reply) in [
        (Case::Health, false),
        (Case::Rollback, false),
        (Case::Health, true),
    ] {
        let mut sim = Simulation::new(case);
        for _ in 0..16 {
            sim.advance().unwrap();
            if sim.services[0].operations.contains(&Operation::Restore) {
                break;
            }
        }
        let cmd = sim.control.dispatched.as_ref().unwrap();
        assert_eq!(cmd.stage, Stage::Returning);
        assert_eq!(&sim.receipt.as_ref().unwrap().0, cmd);
        if drop_reply {
            sim.receipt = None;
        }
        let end = finish(sim);
        assert_eq!(
            end.services[0]
                .operations
                .iter()
                .filter(|&&step| step == Operation::Restore)
                .count(),
            1
        );
        if drop_reply || case == Case::Rollback {
            assert_eq!(end.control.rows[0].phase, Phase::Quarantined);
            assert!(
                end.report()
                    .to_string()
                    .contains(Incident::Rollback.recovery())
            );
        } else {
            assert_eq!(end.control.rows[0].phase, Phase::Restored);
        }
    }
}

#[test]
fn a_different_policy_or_an_impossible_phase_cannot_enable_dispatch() {
    let mut denied = Simulation::new(Case::Downgrade);
    denied.control.schedule = Simulation::new(Case::ApprovedDowngrade).control.schedule;
    assert!(Simulation::restore(denied.save().unwrap().as_bytes()).is_err());
    let mut ended = finish(Simulation::new(Case::Downgrade));
    ended.control.state = State::Running;
    assert!(Simulation::restore(ended.save().unwrap().as_bytes()).is_err());
    let mut wrong = Simulation::new(Case::Pilot);
    wrong.control.rows[0].phase = Phase::Verified;
    wrong.control.state = State::Complete;
    assert!(Simulation::restore(wrong.save().unwrap().as_bytes()).is_err());
}

#[test]
fn recheck_a_verified_member_before_expanding_or_finishing() {
    for case in [Case::Pilot, Case::Success] {
        for change in [
            "generation",
            "disconnect",
            "stop",
            "migration",
            "rollback",
            "prior",
            "permission",
            "backup",
            "compatibility",
        ] {
            let mut sim = Simulation::new(case);
            for _ in 0..30 {
                sim.advance().unwrap();
                if sim.control.rows[0].phase == Phase::Verified {
                    break;
                }
            }
            assert_eq!(sim.control.rows[0].phase, Phase::Verified);
            match change {
                "generation" => sim.services[0].generation += 1,
                "disconnect" => sim.services[0].connected = false,
                "stop" => sim.services[0].desired = false,
                "migration" => sim.services[0].migration = Migration::Failed,
                "rollback" => sim.services[0].rollback = Rollback::Failed,
                "prior" => sim.services[0].saved.as_mut().unwrap().digest[0] ^= 1,
                "permission" => sim.services[0].approved_return = None,
                "backup" => sim.services[0].backup_ready = false,
                "compatibility" => sim.services[0].compatible = false,
                _ => unreachable!(),
            }
            let before = sim.services.clone();
            let end = finish(sim);
            assert_eq!(end.control.state, State::Stopped, "{change}");
            assert_eq!(end.control.rows[0].phase, Phase::Quarantined);
            assert_eq!(end.services, before, "{change}");
            assert!(end.services.iter().skip(1).all(|h| h.operations.is_empty()));
        }
    }
}

#[test]
fn a_stale_updater_receipt_cannot_start_observation_or_expand_a_verified_pilot() {
    for verified in [false, true] {
        let mut sim = Simulation::new(Case::Success);
        for _ in 0..30 {
            sim.advance().unwrap();
            if (verified && sim.control.rows[0].phase == Phase::Verified)
                || (!verified
                    && sim.services[0]
                        .operations
                        .contains(&Operation::StartWorkers))
            {
                break;
            }
        }
        sim.pause();
        let phase = if verified {
            Phase::Verified
        } else {
            Phase::Observing
        };
        assert_eq!(sim.control.rows[0].phase, phase);
        for change in ["missing", "id", "failed", "old", "future"] {
            let mut changed = sim.clone();
            let progress = &mut changed.services[0].progress;
            match change {
                "missing" => *progress = None,
                "id" => progress.as_mut().unwrap().id.push('0'),
                "failed" => {
                    progress.as_mut().unwrap().outcome = Some(tether_update::Outcome::Failed)
                }
                "old" => progress.as_mut().unwrap().started_at = 0,
                "future" => {
                    let later = if verified {
                        changed.control.now as i64 + 1
                    } else {
                        i64::MAX
                    };
                    progress.as_mut().unwrap().finished_at = Some(later);
                }
                _ => unreachable!(),
            }
            let before = changed.services.clone();
            let mut resumed = Simulation::restore(changed.save().unwrap().as_bytes()).unwrap();
            resumed.resume().unwrap();
            let end = finish(resumed);
            assert_eq!(end.control.state, State::Stopped, "{phase:?} {change}");
            assert_eq!(end.control.rows[0].phase, Phase::Quarantined);
            assert_eq!(end.control.rows[0].incident, Some(Incident::Changed));
            assert_eq!(end.services, before);
        }
    }
}

#[test]
fn health_cannot_precede_the_restart_it_certifies() {
    for elapsed in [300, 600] {
        let mut sim = Simulation::new(Case::Success);
        for _ in 0..30 {
            sim.advance().unwrap();
            if sim.control.rows[0].healthy_for == elapsed {
                break;
            }
        }
        assert_eq!(sim.control.rows[0].healthy_for, elapsed);
        let first = sim.control.now - elapsed;
        sim.services[0].progress.as_mut().unwrap().finished_at = Some((first + 1) as i64);
        let before = sim.services.clone();
        let end = finish(sim);
        assert_eq!(end.control.state, State::Stopped);
        assert_eq!(end.control.rows[0].phase, Phase::Quarantined);
        assert_eq!(end.control.rows[0].incident, Some(Incident::Changed));
        assert_eq!(end.services, before);
    }
}

#[test]
fn a_sibling_losing_consent_blocks_the_entire_switch() {
    for after_first in [false, true] {
        let mut sim = Simulation::new(Case::Success);
        for _ in 0..50 {
            sim.advance().unwrap();
            if sim.services[1].drained
                && sim.services[2].drained
                && (installs(&sim.services[1]) == usize::from(after_first))
            {
                break;
            }
        }
        assert!(sim.services[1].drained && sim.services[2].drained);
        sim.services[2].desired = false;
        let end = finish(sim);
        assert_eq!(end.control.state, State::Stopped);
        assert_eq!(installs(&end.services[1]), usize::from(after_first));
        assert_eq!(installs(&end.services[2]), 0);
        assert_eq!(end.control.rows[2].incident, Some(Incident::OperatorStop));
        assert_eq!(end.control.rows[2].phase, Phase::Quarantined);
        assert_eq!(end.control.rows[1].phase, Phase::Restored);
        assert!(
            !end.services[2]
                .operations
                .contains(&Operation::StartWorkers)
        );
    }
}

#[test]
fn recovery_leaves_a_replacement_host_alone_after_a_sibling_stops() {
    let mut sim = Simulation::new(Case::Success);
    for _ in 0..50 {
        sim.advance().unwrap();
        if sim.services[1].drained && sim.services[2].drained {
            break;
        }
    }
    sim.pause();
    assert_eq!(sim.control.rows[1].phase, Phase::Switching);
    assert_eq!(sim.control.rows[2].phase, Phase::Switching);
    sim.services[1].desired = false;
    sim.services[2].generation += 1;
    sim.services[2].staged = Some(b"replacement".to_vec());
    let before = sim.services.clone();
    sim.resume().unwrap();
    let end = finish(sim);
    assert_eq!(end.control.state, State::Stopped);
    assert_eq!(end.control.rows[1].incident, Some(Incident::OperatorStop));
    assert_eq!(end.control.rows[2].incident, Some(Incident::Changed));
    assert_eq!(end.control.rows[2].phase, Phase::Quarantined);
    assert_eq!(end.services, before);
}

#[test]
fn recovery_leaves_a_replacement_host_alone_across_return_confirmation() {
    for confirmed in [false, true] {
        let mut sim = Simulation::new(Case::BatchFailure);
        for _ in 0..70 {
            sim.advance().unwrap();
            if sim.services[1].operations.contains(&Operation::Restore) {
                break;
            }
        }
        assert_eq!(sim.services[1].rollback, Rollback::Returned);
        if confirmed {
            sim.confirm();
            assert_eq!(sim.control.rows[1].phase, Phase::Restored);
        }
        sim.services[1].generation += 1;
        sim.services[1].staged = Some(b"replacement".to_vec());
        sim.services[1].rollback = Rollback::Eligible;
        let replacement = sim.services[1].clone();
        let end = finish(sim);
        assert_eq!(end.control.state, State::Stopped);
        assert_eq!(end.control.rows[1].phase, Phase::Quarantined);
        assert_eq!(end.control.rows[1].incident, Some(Incident::Changed));
        assert_eq!(end.services[1], replacement, "confirmed {confirmed}");
        assert_eq!(end.control.rows[2].phase, Phase::Restored);
        assert!(end.services[3].operations.is_empty());
    }
}

#[test]
fn a_stale_return_cannot_claim_recovery() {
    let mut sim = Simulation::new(Case::Health);
    for _ in 0..16 {
        sim.advance().unwrap();
        if sim.services[0].operations.contains(&Operation::Restore) {
            break;
        }
    }
    sim.services[0].connected = false;
    let end = finish(sim);
    assert_eq!(end.control.rows[0].phase, Phase::Quarantined);
    assert_eq!(end.report().machines[0].observed, None);
}

#[test]
fn a_pause_cannot_hide_a_stop_or_an_uncertain_install() {
    for (case, steps, incident) in [
        ("operator_stop", "3", "operator_stop"),
        ("uncertain", "5", "uncertain"),
    ] {
        let args = ["--simulate", case, "--steps", steps, "--pause", "--json"].map(String::from);
        let output = run(&args, io::empty()).unwrap();
        let report: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(report["state"], "stopped");
        assert_eq!(report["machines"][0]["incident"], incident);
    }
}

#[test]
fn an_expired_pause_only_resumes_to_confirm_one_return() {
    let mut sim = after(Stage::Installing);
    sim.pause();
    sim.control.now = sim.control.schedule.active().unwrap().deadline;
    let mut saved = Simulation::restore(sim.save().unwrap().as_bytes()).unwrap();
    saved.resume().unwrap();
    assert!(saved.report().recovery_pending);
    assert_eq!(saved.control.rows[0].incident, Some(Incident::Timeout));
    let end = finish(saved);
    assert_eq!(end.control.state, State::Stopped);
    assert!(!end.report().recovery_pending);
    assert_eq!(end.control.rows[0].phase, Phase::Restored);
    assert_eq!(installs(&end.services[0]), 1);
    assert_eq!(
        end.services[0]
            .operations
            .iter()
            .filter(|&&op| op == Operation::Restore)
            .count(),
        1
    );
}

#[test]
fn a_frozen_or_backdated_schedule_cannot_switch() {
    use tether_update::schedule::{Observation, ResultKind};
    let mut sim = after(Stage::Waiting);
    let batch = sim.control.schedule.active().unwrap().clone();
    let mut backdated = sim.clone();
    backdated.control.now = batch.started_at - 1;
    assert!(Simulation::restore(backdated.save().unwrap().as_bytes()).is_err());
    sim.control.schedule.observe(&Observation {
        machine: batch.machines[0].0.clone(),
        artifact: batch.release.artifact,
        started_at: batch.started_at,
        observed_at: sim.control.now,
        result: ResultKind::Failed,
    });
    assert!(Simulation::restore(sim.save().unwrap().as_bytes()).is_err());
    assert!(sim.advance().is_err());
    assert_eq!(installs(&sim.services[0]), 0);
}

#[test]
fn refuse_a_changed_prior_and_inconsistent_pilot_evidence() {
    let mut sim = Simulation::new(Case::Pilot);
    sim.services[0].installed = Image::original(version("1.0.0"));
    let end = finish(sim);
    let row = &end.report().machines[0];
    assert_eq!(row.prior, version("1.1.0"));
    assert_eq!(row.observed, Some(version("1.0.0")));
    assert_eq!(row.incident, Some(Incident::Changed));
    assert!(end.services[0].operations.is_empty());
    let end = finish(Simulation::new(Case::Success));
    for pilot in [None, Some(2), Some(0)] {
        let mut changed = end.clone();
        changed.control.pilot = pilot;
        assert!(Simulation::restore(changed.save().unwrap().as_bytes()).is_err());
    }
    let mut short = end;
    short.control.rows[0].healthy_for = 599;
    assert!(Simulation::restore(short.save().unwrap().as_bytes()).is_err());
}

#[test]
fn inspect_paused_stopping_and_terminal_checkpoints_without_advancing() {
    let status = ["--simulate", "status", "--json"].map(String::from);
    for (case, steps, expected, pending) in [
        ("pilot", "5", "paused", false),
        ("health", "7", "stopped", true),
        ("rollback", "500", "stopped", false),
        ("disabled", "0", "disabled", false),
        ("success", "500", "complete", false),
    ] {
        let mut args = ["--simulate", case, "--steps", steps, "--checkpoint"]
            .map(String::from)
            .to_vec();
        if expected == "paused" {
            args.push("--pause".into());
        }
        let saved = run(&args, io::empty()).unwrap();
        let text = run(&status, saved.as_bytes()).unwrap();
        assert_eq!(run(&status, saved.as_bytes()).unwrap(), text);
        let report: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(report["state"], expected);
        assert_eq!(report["recoveryPending"], pending);
        if case == "rollback" {
            let row = &report["machines"][0];
            assert_eq!(row["rollback"], "failed");
            assert_eq!(row["incident"], "health");
        }
    }
    for option in ["--pause", "--checkpoint", "--steps"] {
        let args = ["--simulate", "status", option].map(String::from);
        assert!(run(&args, io::empty()).is_err());
    }
}

#[test]
fn every_lost_member_is_quarantined_before_expansion_or_recovery_finishes() {
    for case in [Case::Success, Case::BatchFailure] {
        let mut sim = Simulation::new(case);
        let failure = case == Case::BatchFailure;
        let waiting = if failure {
            Phase::Restored
        } else {
            Phase::Verified
        };
        for _ in 0..70 {
            sim.advance().unwrap();
            if sim.control.rows[1].phase == waiting {
                break;
            }
        }
        assert_eq!(sim.control.rows[1].phase, waiting);
        sim.services[0].desired = false;
        sim.services[1].connected = false;
        let previous = sim.services[1].operations.clone();
        let end = finish(sim);
        assert_eq!(end.control.rows[0].phase, Phase::Quarantined);
        assert_eq!(end.control.rows[0].incident, Some(Incident::OperatorStop));
        assert_eq!(end.control.rows[1].phase, Phase::Quarantined);
        assert_eq!(end.control.rows[1].incident, Some(Incident::Disconnected));
        assert_eq!(end.services[1].operations, previous);
        assert!(end.services[3].operations.is_empty());
        if failure {
            assert_eq!(end.report().machines[1].rollback, Rollback::Failed);
            assert_eq!(end.control.rows[2].phase, Phase::Restored);
        }
    }
}

#[test]
fn an_operator_stop_during_recovery_is_visible_beside_the_original_incident() {
    for step in [7, 8] {
        let mut sim = Simulation::new(Case::Health);
        for _ in 0..step {
            sim.advance().unwrap();
        }
        assert!(sim.control.stopping);
        sim.services[0].desired = false;
        let previous = sim.services[0].operations.clone();
        let end = finish(sim);
        let report = end.report();
        let row = &report.machines[0];
        assert_eq!(row.phase, Phase::Quarantined);
        assert_eq!(row.incident, Some(Incident::Health));
        assert!(row.operator_stopped);
        assert!(
            report
                .to_string()
                .contains(Incident::OperatorStop.recovery())
        );
        assert_eq!(end.services[0].operations, previous);
    }
}
