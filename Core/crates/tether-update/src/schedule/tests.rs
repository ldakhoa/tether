use super::*;

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

fn release() -> Release {
    Release {
        version: version("1.2.0"),
        channel: Channel::Stable,
        published_at: 0,
        artifact: [1; 32],
        verification: Verification::ApprovedSignature,
    }
}

fn policy() -> Policy {
    Policy {
        channel: Channel::Stable,
        minimum_age_secs: 86_400,
        window: Window {
            zone: "UTC".into(),
            start: 23 * 60,
            end: 2 * 60,
        },
        work_secs: 1800,
        reserve_slots: 1,
        max_batch: 2,
        downgrade_to: None,
    }
}

const MIDNIGHT: u64 = 2 * 86_400;

fn clock(seconds: i64) -> Clock {
    Clock {
        now: MIDNIGHT.checked_add_signed(seconds).unwrap(),
        zone: "UTC".into(),
        offset_minutes: 0,
        valid_until: u64::MAX,
    }
}

fn worker(id: &str, work: u64) -> Machine {
    Machine {
        id: id.into(),
        role: Role::Worker,
        version: version("1.1.0"),
        artifact: None,
        service: Service::Ready,
        compatibility: Compatibility::Compatible,
        recent_work: work,
        active_leases: 0,
        free_slots: 1,
    }
}

fn fleet() -> Vec<Machine> {
    vec![
        worker("four", 8),
        worker("one", 0),
        worker("two", 2),
        worker("three", 2),
    ]
}

fn planner() -> Schedule {
    Schedule::enabled(policy(), release())
}

fn observation(id: &str, started: i64, seconds: i64, useful: bool) -> Observation {
    Observation {
        machine: id.into(),
        artifact: release().artifact,
        started_at: clock(started).now,
        observed_at: clock(seconds).now,
        result: ResultKind::Healthy {
            version: release().version,
            useful,
        },
    }
}

fn restored(model: &Schedule) -> Schedule {
    let bytes = serde_json::to_vec(model).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn chosen(plan: &Preview) -> Vec<&str> {
    plan.batch
        .iter()
        .flat_map(|b| &b.machines)
        .map(|(id, _)| id.as_str())
        .collect()
}

#[test]
fn nothing_runs_without_explicit_policy_and_approved_release() {
    let mut off = Schedule::default();
    assert_eq!(
        off.tick(&clock(0), &fleet()),
        Preview::blocked(Reason::Disabled)
    );
    assert_eq!(off, Schedule::default());
    for proof in [Verification::ChecksumOnly, Verification::Missing] {
        let item = Release {
            verification: proof,
            ..release()
        };
        assert_eq!(
            Schedule::enabled(policy(), item)
                .tick(&clock(0), &fleet())
                .blocked,
            Some(Reason::Unverified)
        );
    }
    for (item, reason) in [
        (
            Release {
                artifact: [0; 32],
                ..release()
            },
            Reason::Unverified,
        ),
        (
            Release {
                channel: Channel::Beta,
                ..release()
            },
            Reason::WrongChannel,
        ),
        (
            Release {
                published_at: MIDNIGHT + 1,
                ..release()
            },
            Reason::TooNew,
        ),
        (
            Release {
                published_at: MIDNIGHT - 86_399,
                ..release()
            },
            Reason::TooNew,
        ),
    ] {
        let mut model = Schedule::enabled(policy(), item);
        assert_eq!(model.tick(&clock(0), &fleet()), Preview::blocked(reason));
        assert!(model.active().is_none());
    }
}

#[test]
fn first_batch_is_one_least_busy_worker_and_a_tick_is_replay_safe() {
    let mut model = planner();
    let mut machines = fleet();
    let plan = model.preview(&clock(0), &machines);
    assert_eq!(chosen(&plan), ["one"]);
    assert_eq!(plan.skipped["two"], Reason::PilotFirst);
    assert_eq!(model, planner());
    machines.reverse();
    assert_eq!(model.tick(&clock(0), &machines), plan);
    let mut again = restored(&model);
    assert_eq!(
        again.tick(&clock(0), &machines).blocked,
        Some(Reason::DuplicateTick)
    );
    assert_eq!(
        again.tick(&clock(-1), &machines).blocked,
        Some(Reason::InvalidClock)
    );
    assert_eq!(
        again.tick(&clock(1), &machines).blocked,
        Some(Reason::AwaitingResult)
    );
    assert_eq!(again.active(), plan.batch.as_ref());
}

#[test]
fn local_midnight_is_inside_the_window_and_transition_boundaries_are_not_guessed() {
    let model = planner();
    let machines = fleet();
    for at in [-3600, -1, 0, 1, 4800] {
        assert_eq!(chosen(&model.preview(&clock(at), &machines)), ["one"]);
    }
    for at in [-3601, 7200] {
        assert_eq!(
            model.preview(&clock(at), &machines).blocked,
            Some(Reason::OutsideWindow)
        );
    }
    assert_eq!(
        model.preview(&clock(4801), &machines).blocked,
        Some(Reason::TooLittleTime)
    );

    let mut rules = policy();
    let mut eastern = clock(4 * 3600);
    rules.window.zone = "America/New_York".into();
    eastern.zone.clone_from(&rules.window.zone);
    eastern.offset_minutes = -240;
    let regional = Schedule::enabled(rules, release());
    assert_eq!(
        regional.preview(&clock(0), &machines).blocked,
        Some(Reason::InvalidClock)
    );
    assert_eq!(chosen(&regional.preview(&eastern, &machines)), ["one"]);
    eastern.valid_until = eastern.now + 2399;
    assert_eq!(
        regional.preview(&eastern, &machines).blocked,
        Some(Reason::TooLittleTime)
    );
    eastern.now = eastern.valid_until;
    assert_eq!(
        regional.preview(&eastern, &machines).blocked,
        Some(Reason::InvalidClock)
    );
    eastern.valid_until = u64::MAX;
    eastern.offset_minutes = -300;
    assert_eq!(chosen(&regional.preview(&eastern, &machines)), ["one"]);

    let end_of_time = Clock {
        now: u64::MAX - 1,
        ..clock(0)
    };
    assert!(model.preview(&end_of_time, &machines).batch.is_none());
}

#[test]
fn ten_minutes_must_be_observed_even_across_restart_and_a_bounded_batch_waits_for_every_worker() {
    let mut model = planner();
    let mut machines = fleet();
    model.tick(&clock(-60), &machines);
    for seconds in (-60..=240).step_by(60) {
        model.observe(&observation("one", -60, seconds, seconds == 0));
    }
    let mut model = restored(&model);
    for seconds in (300..=480).step_by(60) {
        model.observe(&observation("one", -60, seconds, false));
    }
    model.observe(&observation("one", -60, 539, false));
    machines[1].version = release().version;
    machines[1].artifact = Some(release().artifact);
    assert_eq!(
        model.preview(&clock(540), &machines).blocked,
        Some(Reason::Observing)
    );
    model.observe(&observation("one", -60, 540, false));
    let next = model.tick(&clock(541), &machines);
    assert_eq!(chosen(&next), ["three", "two"]);
    assert_eq!(next.skipped["four"], Reason::BatchLimit);
    assert!(!next.batch.unwrap().pilot);
    model.observe(&observation("three", 541, 600, true));
    assert_eq!(
        model.preview(&clock(601), &machines).blocked,
        Some(Reason::AwaitingResult)
    );
    model.observe(&observation("two", 541, 601, false));
    assert!(model.active().is_some());
    model.observe(&observation("two", 541, 602, true));
    for m in &mut machines[2..] {
        m.version = release().version;
        m.artifact = Some(release().artifact);
    }
    assert_eq!(chosen(&model.tick(&clock(603), &machines)), ["four"]);
}

#[test]
fn paused_or_unobserved_time_and_idle_heartbeats_cannot_certify_the_pilot() {
    let mut model = planner();
    let machines = fleet();
    model.tick(&clock(0), &machines);
    for seconds in (0..=300).step_by(60) {
        model.observe(&observation("one", 0, seconds, true));
    }
    model.pause();
    let mut model = restored(&model);
    model.observe(&observation("one", 0, 600, true));
    assert_eq!(
        model.tick(&clock(601), &machines).blocked,
        Some(Reason::Paused)
    );
    model.resume(clock(602).now).unwrap();
    model.observe(&observation("one", 0, 602, true));
    // A missing heartbeat restarts the count including the evidence of useful work.
    for seconds in (700..=1300).step_by(60) {
        model.observe(&observation("one", 0, seconds, false));
    }
    assert_eq!(
        model.preview(&clock(1301), &machines).blocked,
        Some(Reason::Observing)
    );
    let mut stale = observation("one", 0, 1301, true);
    stale.artifact = [2; 32];
    model.observe(&stale);
    model.observe(&observation("one", 1, 1301, true));
    model.observe(&observation("two", 0, 1301, true));
    model.observe(&observation("one", 0, 800, true));
    assert!(model.active().is_some());
    model.observe(&observation("one", 0, 1301, true));
    assert!(model.active().is_none());
}

#[test]
fn a_failure_freezes_expansion_instead_of_moving_on_after_restart() {
    for result in [
        ResultKind::Failed,
        ResultKind::Healthy {
            version: version("1.1.1"),
            useful: true,
        },
    ] {
        let mut model = planner();
        model.tick(&clock(0), &fleet());
        model.pause();
        model.observe(&Observation {
            result,
            ..observation("one", 0, 1, false)
        });
        let mut model = restored(&model);
        assert_eq!(model.resume(clock(2).now), Err(Reason::Unhealthy));
        model.observe(&observation("one", 0, 2, true));
        assert_eq!(
            model.tick(&clock(3), &fleet()),
            Preview::blocked(Reason::Unhealthy)
        );
    }
    let mut model = planner();
    model.tick(&clock(0), &fleet());
    assert_eq!(
        model.tick(&clock(2401), &fleet()).blocked,
        Some(Reason::TimedOut)
    );
    assert_eq!(
        restored(&model).tick(&clock(3000), &fleet()).blocked,
        Some(Reason::TimedOut)
    );
}

#[test]
fn reserve_applies_to_the_whole_batch_and_rechecks_current_capacity() {
    let mut machines = fleet();
    machines[0].active_leases = 1;
    machines[0].free_slots = 0;
    let mut model = Schedule::enabled(
        Policy {
            reserve_slots: 2,
            ..policy()
        },
        release(),
    );
    let pilot = model.tick(&clock(0), &machines);
    assert_eq!(chosen(&pilot), ["one"]);
    assert_eq!(pilot.skipped["four"], Reason::InUse);
    for seconds in (0..=600).step_by(60) {
        model.observe(&observation("one", 0, seconds, true));
    }
    machines[1].version = release().version;
    machines[1].artifact = Some(release().artifact);
    let second = model.preview(&clock(601), &machines);
    assert_eq!(chosen(&second), ["three"]);
    assert_eq!(second.skipped["two"], Reason::Reserve);
    machines[2].service = Service::Disconnected;
    let tight = model.tick(&clock(601), &machines);
    assert!(tight.batch.is_none());
    assert_eq!(tight.skipped["three"], Reason::Reserve);
    assert_eq!(tight.skipped["two"], Reason::Offline);
    machines[1].version = version("1.1.0");
    assert_eq!(
        model.tick(&clock(602), &machines).blocked,
        Some(Reason::ChangedInstallation)
    );
}

#[test]
fn one_installation_with_a_hub_needs_a_backup_a_quiet_fleet_and_an_exclusive_window() {
    let mut machines = fleet();
    machines[1].role = Role::HubAndWorkers {
        backup_ready: false,
    };
    let skip = |machines: &[Machine]| planner().preview(&clock(0), machines).skipped["one"];
    assert_eq!(skip(&machines), Reason::NeedsBackup);
    machines[1].role = Role::HubAndWorkers { backup_ready: true };
    machines[3].active_leases = 1;
    assert_eq!(skip(&machines), Reason::FleetInUse);
    machines[3].active_leases = 0;
    assert_eq!(skip(&machines), Reason::Reserve);
    let model = Schedule::enabled(
        Policy {
            reserve_slots: 0,
            ..policy()
        },
        release(),
    );
    assert_eq!(chosen(&model.preview(&clock(0), &machines)), ["one"]);
    machines[3].id = "one".into();
    assert_eq!(
        model.preview(&clock(0), &machines).blocked,
        Some(Reason::InvalidInventory)
    );
}

#[test]
fn preview_explains_each_refusal_and_downgrade_consent_is_version_specific() {
    let mut machines = vec![
        Machine {
            service: Service::Unsupported,
            ..worker("manual", 0)
        },
        Machine {
            service: Service::Draining,
            ..worker("draining", 0)
        },
        Machine {
            service: Service::NotAllowed,
            ..worker("local", 0)
        },
        Machine {
            compatibility: Compatibility::IncompatibleState,
            ..worker("schema", 0)
        },
        Machine {
            compatibility: Compatibility::NoRollback,
            ..worker("rollback", 0)
        },
        Machine {
            version: version("1.4.0"),
            ..worker("newer", 0)
        },
        Machine {
            version: release().version,
            artifact: Some(release().artifact),
            ..worker("same", 0)
        },
    ];
    let plan = planner().preview(&clock(0), &machines);
    assert!(plan.batch.is_none());
    assert_eq!(plan.skipped["manual"], Reason::NoService);
    assert_eq!(plan.skipped["local"], Reason::NoConsent);
    assert_eq!(plan.skipped["draining"], Reason::Draining);
    assert_eq!(plan.skipped["schema"], Reason::Schema);
    assert_eq!(plan.skipped["rollback"], Reason::Rollback);
    assert_eq!(plan.skipped["newer"], Reason::Downgrade);
    assert_eq!(plan.skipped["same"], Reason::AlreadyCurrent);
    machines.reverse();
    for (target, permitted) in [("1.1.0", false), ("1.2.0", true)] {
        let rules = Policy {
            downgrade_to: Some(version(target)),
            ..policy()
        };
        let plan = Schedule::enabled(rules, release()).preview(&clock(0), &machines);
        assert_eq!(plan.batch.is_some(), permitted);
    }
}

#[test]
fn resume_cannot_reuse_the_pilots_last_useful_sample() {
    let mut model = planner();
    let fleet = fleet();
    model.tick(&clock(0), &fleet);
    let work = observation("one", 0, 1, true);
    model.observe(&work);
    model.pause();
    let mut check = restored(&model);
    assert_eq!(check.resume(work.observed_at), Err(Reason::DuplicateTick));
    assert_eq!(check, model);
    assert_eq!(
        check.preview(&clock(2), &fleet).blocked,
        Some(Reason::Paused)
    );

    let mut check = restored(&check);
    check.resume(clock(2).now).unwrap();
    assert_eq!(check.active(), model.active());
    let mut resumed = restored(&check);
    resumed.observe(&work);
    assert_eq!(resumed, check);
    for second in (2..=602).step_by(60) {
        resumed.observe(&observation("one", 0, second, false));
    }
    assert!(resumed.active().is_some());
    resumed.observe(&observation("one", 0, 603, true));
    assert!(resumed.active().is_none());
}

#[test]
fn paused_observations_set_the_resume_boundary_without_counting_as_work() {
    let (mut model, _) = after_pilot();
    model.pause();
    let paused = observation("two", 601, 640, true);
    model.observe(&paused);
    // A different operation cannot advance the clock, nor can older samples move it back.
    model.observe(&observation("three", 601, 610, true));
    model.observe(&observation("three", 600, 700, true));
    model.observe(&observation("one", 601, 700, true));
    let mut resumed = restored(&model);
    assert_eq!(resumed.resume(clock(639).now), Err(Reason::InvalidClock));
    assert_eq!(
        resumed.resume(paused.observed_at),
        Err(Reason::DuplicateTick)
    );
    assert_eq!(resumed, model);
    resumed.resume(clock(641).now).unwrap();
    assert_eq!(resumed.active(), model.active());
    resumed.observe(&paused);
    resumed.observe(&observation("three", 601, 641, true));
    assert!(resumed.active().is_some());
    resumed.observe(&observation("two", 601, 641, true));
    assert!(resumed.active().is_none());
}

#[test]
fn a_paused_sample_cannot_move_the_deadline() {
    let mut model = planner();
    model.tick(&clock(0), &fleet());
    model.pause();
    let deadline = model.active().unwrap().deadline;
    let mut sample = observation("one", 0, 0, true);
    sample.observed_at = deadline;
    model.observe(&sample);
    assert_eq!(model.resume(deadline), Err(Reason::DuplicateTick));
    assert_eq!(model.active().unwrap().deadline, deadline);
    let mut resumed = restored(&model);
    assert_eq!(resumed.resume(deadline + 1), Err(Reason::TimedOut));
    sample.observed_at += 1;
    model.observe(&sample);
    assert_eq!(restored(&model), resumed);
}

#[test]
fn pause_never_extends_the_deadline_or_counts_old_samples_received_after_resume() {
    let mut model = planner();
    model.tick(&clock(0), &fleet());
    model.pause();
    model.tick(&clock(1000), &fleet());
    let mut resumed = restored(&model);
    assert_eq!(resumed.resume(clock(1000).now), Err(Reason::DuplicateTick));
    resumed.resume(clock(1001).now).unwrap();
    for seconds in (360..=960).step_by(60) {
        resumed.observe(&observation("one", 0, seconds, true));
    }
    assert!(resumed.active().is_some());
    model.tick(&clock(2401), &fleet());
    assert_eq!(model.resume(clock(2402).now), Err(Reason::TimedOut));
    assert_eq!(
        model.tick(&clock(2402), &fleet()).blocked,
        Some(Reason::TimedOut)
    );
}

#[test]
fn a_partial_record_cannot_clear_pending_work_or_a_failure() {
    let mut model = planner();
    model.tick(&clock(0), &fleet());
    let saved = serde_json::to_value(&model).unwrap();
    for field in ["active", "frozen", "last_tick", "checked", "selected"] {
        let mut partial = saved.clone();
        partial.as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<Schedule>(partial).is_err(),
            "{field}"
        );
    }
    for (pointer, value) in [
        ("/active/batch/pilot", serde_json::json!(false)),
        ("/active/batch/machines", serde_json::json!([])),
        ("/active/batch/deadline", serde_json::json!(u64::MAX)),
        ("/active/ready", serde_json::json!(["outsider"])),
        ("/selected/1/version", serde_json::json!("3.0.0")),
    ] {
        let mut changed = saved.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        assert!(
            serde_json::from_value::<Schedule>(changed).is_err(),
            "{pointer}"
        );
    }
}

fn after_pilot() -> (Schedule, Vec<Machine>) {
    let mut model = planner();
    let mut machines = fleet();
    model.tick(&clock(0), &machines);
    for seconds in (0..=600).step_by(60) {
        model.observe(&observation("one", 0, seconds, true));
    }
    machines[1].version = release().version;
    machines[1].artifact = Some(release().artifact);
    assert_eq!(
        chosen(&model.tick(&clock(601), &machines)),
        ["three", "two"]
    );
    (model, machines)
}

#[test]
fn two_workers_can_report_in_either_order() {
    let (mut model, _) = after_pilot();
    model.observe(&observation("three", 601, 700, true));
    model.observe(&observation("two", 601, 699, true));
    assert!(model.active().is_none());
}

#[test]
fn loss_of_the_completed_pilot_freezes_the_rest_of_the_rollout() {
    let (mut model, mut machines) = after_pilot();
    machines[1].service = Service::Disconnected;
    assert_eq!(
        model.tick(&clock(602), &machines).blocked,
        Some(Reason::ChangedInstallation)
    );
    machines[1].service = Service::Ready;
    assert_eq!(
        restored(&model).tick(&clock(603), &machines).blocked,
        Some(Reason::ChangedInstallation)
    );
}

#[test]
fn successful_samples_must_match_the_installed_build_and_later_failures_still_count() {
    let (model, machines) = after_pilot();
    for artifact in [Some([2; 32]), None] {
        let mut changed = machines.clone();
        changed[1].artifact = artifact;
        let mut check = restored(&model);
        assert_eq!(
            check.tick(&clock(602), &changed).blocked,
            Some(Reason::ChangedInstallation)
        );
        assert_eq!(
            restored(&check).tick(&clock(603), &machines).blocked,
            Some(Reason::ChangedInstallation)
        );
        let preview = planner().preview(&clock(0), &changed);
        assert_eq!(preview.skipped["one"], Reason::ChangedInstallation);
    }
    for (id, started) in [("one", 0), ("three", 601)] {
        let mut check = restored(&model);
        check.observe(&Observation {
            result: ResultKind::Failed,
            ..observation(id, started + 1, 602, false)
        });
        assert_eq!(check, model);
        check.observe(&Observation {
            result: ResultKind::Failed,
            ..observation(id, started, 603, false)
        });
        assert_eq!(
            restored(&check).tick(&clock(604), &machines).blocked,
            Some(Reason::Unhealthy)
        );
    }
}

#[test]
fn resumed_batches_need_fresh_work_from_every_member() {
    let (mut model, machines) = after_pilot();
    model.observe(&observation("two", 601, 620, true));
    model.pause();
    assert_eq!(model.resume(clock(619).now), Err(Reason::InvalidClock));
    assert_eq!(model.resume(clock(620).now), Err(Reason::DuplicateTick));
    assert_eq!(
        model.preview(&clock(621), &machines).blocked,
        Some(Reason::Paused)
    );
    model.resume(clock(700).now).unwrap();
    let mut check = restored(&model);
    check.observe(&observation("two", 601, 699, true));
    check.observe(&observation("three", 601, 700, true));
    assert!(check.active().is_some());
    check.observe(&observation("two", 601, 700, true));
    assert!(check.active().is_none());
    assert_eq!(restored(&check), check);
    let mut changed = serde_json::to_value(&check).unwrap();
    changed["selected"][1]["artifact"][0] = serde_json::json!(2);
    assert!(serde_json::from_value::<Schedule>(changed).is_err());
}

#[test]
fn invalid_policies_and_unknown_clock_offsets_cannot_schedule_work() {
    assert_eq!(restored(&Schedule::default()), Schedule::default());
    let mut rules = policy();
    rules.window.start = 8 * 60;
    rules.window.end = 10 * 60;
    let normal = Schedule::enabled(rules.clone(), release());
    assert_eq!(chosen(&normal.preview(&clock(8 * 3600), &fleet())), ["one"]);
    assert_eq!(
        normal.preview(&clock(10 * 3600), &fleet()).blocked,
        Some(Reason::OutsideWindow)
    );
    let bad_clock = Clock {
        offset_minutes: 60,
        ..clock(8 * 3600)
    };
    assert_eq!(
        normal.preview(&bad_clock, &fleet()).blocked,
        Some(Reason::InvalidClock)
    );
    rules.window.end = rules.window.start;
    for invalid in [
        rules,
        Policy {
            max_batch: 0,
            ..policy()
        },
        Policy {
            work_secs: 0,
            ..policy()
        },
    ] {
        let model = Schedule::enabled(invalid, release());
        assert_eq!(
            model.preview(&clock(0), &fleet()).blocked,
            Some(Reason::InvalidPolicy)
        );
    }
}

#[test]
fn a_quiet_combined_installation_is_alone_and_all_other_workers_must_be_accounted_for() {
    let mut machines = fleet();
    machines[1].role = Role::HubAndWorkers { backup_ready: true };
    machines[0].service = Service::Disconnected;
    let model = Schedule::enabled(
        Policy {
            reserve_slots: 0,
            ..policy()
        },
        release(),
    );
    assert_eq!(
        model.preview(&clock(0), &machines).skipped["one"],
        Reason::FleetInUse
    );
    machines[0].service = Service::Ready;
    let mut model = restored(&model);
    let first = model.tick(&clock(0), &machines);
    assert_eq!(chosen(&first), ["one"]);
    for seconds in (0..=600).step_by(60) {
        model.observe(&observation("one", 0, seconds, seconds == 300));
    }
    machines[1].version = release().version;
    machines[1].artifact = Some(release().artifact);
    assert_eq!(
        chosen(&restored(&model).tick(&clock(601), &machines)),
        ["three", "two"]
    );
}

#[test]
fn an_active_batch_cannot_have_started_before_its_pilot_was_checked() {
    let (model, _) = after_pilot();
    let mut early = serde_json::to_value(&model).unwrap();
    let start = clock(1).now;
    early["active"]["batch"]["started_at"] = start.into();
    early["active"]["batch"]["deadline"] = (start + 1800).into();
    early["active"]["floor"] = start.into();
    assert!(serde_json::from_value::<Schedule>(early).is_err());
}

#[test]
fn delayed_heartbeats_from_an_unobserved_period_do_not_count() {
    let mut model = planner();
    model.tick(&clock(0), &fleet());
    model.tick(&clock(1000), &fleet());
    for seconds in (0..=600).step_by(60) {
        model.observe(&observation("one", 0, seconds, true));
    }
    assert!(model.active().is_some());
    for seconds in (1000..=1600).step_by(60) {
        model.observe(&observation("one", 0, seconds, true));
    }
    assert!(model.active().is_none());
    assert_eq!(restored(&model), model);
}
