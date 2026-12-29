use super::*;
use crate::manager::{Manager, System, fake::Fake};
use crate::unit::{self, Unit};
use crate::{Kind, Platform};
use std::path::Path;
use std::time::Duration;

fn manager(fake: &Fake) -> Manager<'_> {
    Manager {
        platform: Platform::Launchd,
        system: fake,
    }
}

fn job(manager: &Manager<'_>, name: &str) -> Job {
    Job {
        unit: Some(Ownership::Own),
        loaded: manager.query(name).loaded,
    }
}

fn no_access(mac: Mac, expected: &str) {
    let report = mac.diagnose();
    assert_eq!(report.owner, None);
    for value in [
        report.hub,
        report.worker,
        report.simulator,
        report.stream,
        report.approvals,
    ] {
        assert_eq!(value, expected);
    }
}

#[test]
fn only_the_desktop_session_can_use_fresh_login_checks() {
    let fake = Fake::new().without_session();
    let absent = job(&manager(&fake), "login");
    assert_eq!(absent.loaded, Loaded::NoSession);
    let verified = verified_login_example();
    for (session, expected) in [
        (Session::Boot, UNAVAILABLE),
        (Session::DiskLocked, UNAVAILABLE),
        (Session::Unlocked, LOGIN),
        (Session::Login, LOGIN),
        (Session::Logout, LOGIN),
        (Session::Restart, UNAVAILABLE),
    ] {
        // Even stale successes for every check cannot override a missing desktop.
        no_access(
            Mac {
                session,
                login: absent,
                ..verified
            },
            expected,
        );
    }
    assert!(
        fake.calls()
            .iter()
            .all(|call| call.starts_with("launchctl print gui/501"))
    );

    let fake = Fake::new();
    let login = manager(&fake);
    login.load("login", Path::new("login.plist")).unwrap();
    let active = job(&login, "login");
    let mut mac = verified.observe(Session::Login, active, ABSENT);
    assert_eq!(mac.diagnose().worker, UNAVAILABLE);
    mac.checks = verified.checks;
    assert_eq!(mac.diagnose().worker, AVAILABLE);
    for away in [Session::Logout, Session::Restart] {
        let returned = mac
            .observe(away, absent, ABSENT)
            .observe(Session::Login, active, ABSENT);
        assert_eq!(returned.diagnose().worker, UNAVAILABLE);
    }
    fake.crash("login", 1);
    let stopped = mac.observe(Session::Login, job(&login, "login"), ABSENT);
    assert_eq!(stopped.rollback(), Rollback::Start);
    login.start("login", Path::new("login.plist")).unwrap();
    let restarted = mac.observe(Session::Login, job(&login, "login"), ABSENT);
    assert_eq!(restarted.diagnose().worker, UNAVAILABLE);
    assert!(fake.calls().iter().all(|call| call.contains("gui/501")));
}

#[test]
fn no_second_owner_while_a_trial_can_restart_or_is_still_draining() {
    let fake = Fake::new();
    let manager = manager(&fake);
    let verified = verified_login_example();
    let login = job(&manager, "login");
    manager.load("trial", Path::new("trial.plist")).unwrap();
    let trial = job(&manager, "trial");
    let mut mac = verified.observe(Session::Unlocked, login, trial);
    mac.checks = verified.checks;
    no_access(mac, LOGIN);
    mac = mac.observe(Session::Login, login, trial);
    assert_eq!(mac.rollback(), Rollback::Drain);
    assert_eq!(mac.diagnose().owner, None);
    // A disappeared trial is no evidence that its last guest was returned.
    assert_eq!(
        mac.observe(Session::Login, login, ABSENT).rollback(),
        Rollback::Drain
    );
    mac.trial_end = TrialEnd::Drained;
    assert_eq!(mac.rollback(), Rollback::Unload);
    *fake.stop_sleeps.lock().unwrap() = 1;
    let pid = manager.query("trial").running();
    manager.request_stop("trial").unwrap();
    assert!(!manager.stopped("trial", pid));
    assert_eq!(job(&manager, "login").loaded, Loaded::NotLoaded);
    assert_eq!(
        mac.observe(Session::Login, login, job(&manager, "trial"))
            .rollback(),
        Rollback::Unload
    );
    // real-time: Fake::sleep advances just the manager's simulated clock.
    fake.sleep(Duration::from_secs(1));
    assert_eq!(*fake.slept.lock().unwrap(), Duration::from_secs(1));
    assert!(manager.stopped("trial", pid));
    // A missing job alone cannot stand in for the manager's positive process-exit check.
    assert_eq!(
        mac.observe(Session::Login, login, ABSENT).rollback(),
        Rollback::Unload
    );
    mac.trial_end = TrialEnd::Stopped;
    mac = mac.observe(Session::Login, login, job(&manager, "trial"));
    assert_eq!(mac.rollback(), Rollback::Remove);
    mac = mac.observe(Session::Login, login, ABSENT);
    assert_eq!(mac.rollback(), Rollback::Start);
    assert_eq!(
        Mac {
            was_running: false,
            ..mac
        }
        .rollback(),
        Rollback::LeaveStopped
    );
    manager.load("login", Path::new("login.plist")).unwrap();
    mac = mac.observe(Session::Login, job(&manager, "login"), ABSENT);
    assert_eq!(mac.diagnose().owner, Some("login"));
    assert_eq!(mac.diagnose().worker, UNAVAILABLE);
    assert_eq!(fake.jobs.lock().unwrap().len(), 1);
    // A second registration would conflict even while stopped.
    mac = mac.observe(
        Session::Login,
        mac.login,
        Job {
            loaded: Loaded::Stopped,
            ..trial
        },
    );
    assert_eq!(mac.diagnose().owner, None);
    assert_eq!(mac.rollback(), Rollback::Unload);
}

#[test]
fn an_unrecognized_job_or_changed_unit_needs_operator_review() {
    let mac = verified_login_example();
    let unit = unit::render(
        Platform::Launchd,
        &Unit {
            label: "example".into(),
            kind: Kind::Workers,
            program: "/example/program".into(),
            arguments: vec![],
            environment: vec![],
            working_directory: "/example".into(),
        },
    )
    .unwrap();
    assert_eq!(unit::ownership(&unit), Ownership::Own);
    for unit in [unit + "edited", "some other unit".to_owned()] {
        let suspect = Job {
            unit: Some(unit::ownership(&unit)),
            ..mac.login
        };
        for state in [
            Mac {
                login: suspect,
                ..mac
            },
            Mac {
                trial: suspect,
                ..mac
            },
        ] {
            assert_eq!(state.rollback(), Rollback::Inspect);
            assert_eq!(state.diagnose().owner, None);
        }
    }
    for trial in [
        Job {
            loaded: Loaded::NoSession,
            ..ABSENT
        },
        Job {
            loaded: Loaded::Running { pid: 7 },
            ..ABSENT
        },
    ] {
        assert_eq!(Mac { trial, ..mac }.rollback(), Rollback::Inspect);
    }
    assert_eq!(
        Mac {
            login: ABSENT,
            ..mac
        }
        .rollback(),
        Rollback::Restore
    );
}

#[test]
fn hub_health_and_a_worker_pid_do_not_prove_a_device_stream_or_permission() {
    let mac = verified_login_example();
    for missing in [
        mac.without(|c| c.worker = false),
        mac.without(|c| c.runtime = false),
        mac.without(|c| c.grant = false),
        mac.without(|c| c.ui_read = false),
        mac.without(|c| c.approval = false),
        mac.without(|c| c.permitted_action = false),
        mac.without(|c| c.released = false),
    ] {
        let report = missing.diagnose();
        assert_eq!(report.hub, AVAILABLE);
        assert_eq!(report.approvals, capability(missing.checks.approval));
        assert_eq!(
            [report.worker, report.simulator, report.stream],
            [UNAVAILABLE; 3]
        );
    }
    let no_stream = mac.without(|c| c.stream = false).diagnose();
    assert_eq!(no_stream.worker, AVAILABLE);
    assert_eq!(no_stream.simulator, AVAILABLE);
    assert_eq!(no_stream.stream, UNAVAILABLE);
    let no_hub = mac.without(|c| c.hub = false).diagnose();
    assert_eq!(no_hub.worker, UNAVAILABLE);
    assert_eq!(no_hub.hub, UNAVAILABLE);
}
