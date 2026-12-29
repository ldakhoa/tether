//! Offline examples for a Mac. This model has no manager, filesystem or way to start a service.
//! The login service is the only supported owner of a worker pool. A trial represents a
//! hypothetical second registration for that same pool, including a job between restarts.

use crate::manager::Loaded;
use crate::unit::Ownership;
use serde_json::json;
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Session {
    Boot,
    DiskLocked,
    Unlocked,
    Login,
    Logout,
    Restart,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Job {
    unit: Option<Ownership>,
    loaded: Loaded,
}

const ABSENT: Job = Job {
    unit: None,
    loaded: Loaded::NotLoaded,
};

/// Each observation belongs to the current session only. A PID proves none of them.
#[derive(Clone, Copy, Default)]
struct Checks {
    hub: bool,
    worker: bool,
    runtime: bool,
    grant: bool,
    ui_read: bool,
    approval: bool,
    permitted_action: bool,
    released: bool,
    stream: bool,
}

/// A missing registration alone proves neither guest cleanup nor process exit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TrialEnd {
    Pending,
    Drained,
    Stopped,
}

#[derive(Clone, Copy)]
struct Mac {
    session: Session,
    login: Job,
    trial: Job,
    trial_end: TrialEnd,
    // Restore a service to its previous state, including intentionally stopped.
    was_running: bool,
    checks: Checks,
}

#[derive(Debug, PartialEq, Eq)]
enum Rollback {
    Wait,
    Inspect,
    Drain,
    Unload,
    Remove,
    Restore,
    Start,
    Keep,
    LeaveStopped,
}

impl Rollback {
    fn instruction(&self) -> &'static str {
        match self {
            Self::Wait => "Wait for disk unlock and the service account's desktop login.",
            Self::Inspect => {
                "Stop the rehearsal. Have the operator identify both registrations before changing either."
            }
            Self::Drain => {
                "Block new work. Confirm the trial drained and every guest was returned before continuing."
            }
            Self::Unload => "Stop only the trial. Wait until its job and process are both gone.",
            Self::Remove => {
                "Remove only the unchanged trial registration. Check again for another owner."
            }
            Self::Restore => "Restore the saved login registration and its previous settings.",
            Self::Start => {
                "Start the original login service once. Repeat all checks before accepting work."
            }
            Self::Keep => "Keep the single login service. Resume work only after all checks pass.",
            Self::LeaveStopped => "Keep the original login service stopped.",
        }
    }
}

impl Mac {
    /// Even the same process ID after a reboot needs new evidence. A new trial must drain again.
    fn observe(mut self, session: Session, login: Job, trial: Job) -> Self {
        if session != Session::Login
            || self.session != session
            || self.login != login
            || self.trial != trial
        {
            self.checks = Checks::default();
        }
        if matches!(trial.loaded, Loaded::Running { .. })
            && (self.trial != trial || matches!(session, Session::Boot | Session::Restart))
        {
            self.trial_end = TrialEnd::Pending;
        }
        Self {
            session,
            login,
            trial,
            ..self
        }
    }

    fn without(mut self, drop_check: fn(&mut Checks)) -> Self {
        drop_check(&mut self.checks);
        self
    }

    /// A plan for a recovery operator. A stopped job or its file can still restart at login.
    fn rollback(self) -> Rollback {
        if matches!(
            self.session,
            Session::Boot | Session::DiskLocked | Session::Restart | Session::Logout
        ) {
            return Rollback::Wait;
        }
        let uncertain = |job: Job| {
            matches!(job.unit, Some(Ownership::Edited | Ownership::Foreign))
                || job.unit.is_none()
                    && matches!(job.loaded, Loaded::Running { .. } | Loaded::Stopped)
        };
        if uncertain(self.trial) || uncertain(self.login) || self.trial.loaded == Loaded::NoSession
        {
            return Rollback::Inspect;
        }
        if self.trial_end == TrialEnd::Pending {
            return Rollback::Drain;
        }
        if self.trial_end == TrialEnd::Drained || self.trial.loaded != Loaded::NotLoaded {
            return Rollback::Unload;
        }
        if self.trial.unit.is_some() {
            return Rollback::Remove;
        }
        if self.session != Session::Login || self.login.loaded == Loaded::NoSession {
            return Rollback::Wait;
        }
        if self.login.unit.is_none() {
            return Rollback::Restore;
        }
        match (self.was_running, self.login.loaded) {
            (true, Loaded::Running { .. }) => Rollback::Keep,
            (true, _) => Rollback::Start,
            (false, Loaded::Running { .. }) => Rollback::Inspect,
            (false, _) => Rollback::LeaveStopped,
        }
    }

    fn diagnose(self) -> Finding {
        let rollback = self.rollback();
        let blocked = |state, next| Finding {
            owner: None,
            hub: state,
            worker: state,
            simulator: state,
            stream: state,
            approvals: state,
            next,
            rollback: rollback.instruction(),
        };
        match self.session {
            Session::Boot => {
                return blocked(
                    UNAVAILABLE,
                    "Wait for startup. Discard checks from the previous boot.",
                );
            }
            Session::DiskLocked => {
                return blocked(UNAVAILABLE, "An authorized operator must unlock the disk.");
            }
            Session::Unlocked => {
                return blocked(
                    LOGIN,
                    if rollback == Rollback::Wait {
                        "Log in to the desktop. Unlocking the disk starts no worker."
                    } else {
                        "Resolve the trial before login. A running trial cannot establish pre-login support."
                    },
                );
            }
            Session::Logout => {
                return blocked(
                    LOGIN,
                    "Drain before logout. Require fresh checks at the next login.",
                );
            }
            Session::Restart => {
                return blocked(
                    UNAVAILABLE,
                    "Wait for a new session and repeat all checks after restart.",
                );
            }
            Session::Login => {}
        }
        if self.login.loaded == Loaded::NoSession {
            return blocked(
                LOGIN,
                "Log in to the service account's desktop. An SSH session cannot run its LaunchAgent.",
            );
        }
        // A separate hub in this desktop session may still answer when no worker is usable.
        let checks = self.checks;
        let mut finding = blocked(
            UNAVAILABLE,
            "Resolve worker ownership before accepting a grant.",
        );
        finding.hub = capability(checks.hub);
        if rollback != Rollback::Keep {
            if matches!(
                rollback,
                Rollback::Start | Rollback::Restore | Rollback::LeaveStopped
            ) {
                finding.next = "The login worker is absent or stopped. Check its previous state.";
            }
            return finding;
        }
        finding.owner = Some("login");
        finding.approvals = capability(checks.approval);
        let requirements = [
            (
                checks.hub,
                "Check the hub's health before requesting a worker.",
            ),
            (
                checks.worker,
                "Check the login worker's health and connection to the hub.",
            ),
            (
                checks.runtime,
                "Select an installed Simulator runtime for this account.",
            ),
            (
                checks.approval,
                "Wait for the account owner's approval. Do not start the action.",
            ),
            (
                checks.grant,
                "Obtain a fresh exclusive grant on the selected simulator.",
            ),
            (checks.ui_read, "Confirm a readable UI through this grant."),
            (
                checks.permitted_action,
                "Verify one explicitly approved action on this simulator.",
            ),
            (
                checks.released,
                "Check that the grant ended and cleanup returned the guest.",
            ),
        ];
        if let Some((_, next)) = requirements.into_iter().find(|(confirmed, _)| !confirmed) {
            finding.next = next;
            return finding;
        }
        finding.worker = AVAILABLE;
        finding.simulator = AVAILABLE;
        finding.stream = capability(checks.stream);
        finding.next = if checks.stream {
            "Use the login service. Repeat the checks after any session change."
        } else {
            "Verify a live frame separately before offering a stream."
        };
        finding
    }
}

const UNAVAILABLE: &str = "unavailable";
const LOGIN: &str = "login_required";
const AVAILABLE: &str = "available";

fn capability(passed: bool) -> &'static str {
    if passed { AVAILABLE } else { UNAVAILABLE }
}

struct Finding {
    owner: Option<&'static str>,
    hub: &'static str,
    worker: &'static str,
    simulator: &'static str,
    stream: &'static str,
    approvals: &'static str,
    next: &'static str,
    rollback: &'static str,
}

fn verified_login_example() -> Mac {
    let active = Job {
        unit: Some(Ownership::Own),
        loaded: Loaded::Running { pid: 41 },
    };
    let checks = Checks {
        hub: true,
        worker: true,
        runtime: true,
        grant: true,
        ui_read: true,
        approval: true,
        permitted_action: true,
        released: true,
        stream: true,
    };
    Mac {
        session: Session::Login,
        login: active,
        trial: ABSENT,
        trial_end: TrialEnd::Stopped,
        was_running: true,
        checks,
    }
}

fn examples() -> impl Iterator<Item = (&'static str, Finding)> {
    let login = verified_login_example();
    let active = login.login;
    let absent = Job {
        loaded: Loaded::NoSession,
        ..active
    };
    let away = |session| login.observe(session, absent, ABSENT);
    let trial = Job {
        loaded: Loaded::Running { pid: 42 },
        ..active
    };
    let mut before_login = login.observe(Session::Unlocked, absent, trial);
    // Even reported success from a trial cannot establish pre-login support.
    before_login.checks = login.checks;
    let mut conflict = before_login.observe(Session::Login, active, trial);
    conflict.checks.hub = true;
    let mut drained = conflict;
    drained.trial_end = TrialEnd::Drained;
    let stopped = Job {
        loaded: Loaded::NotLoaded,
        ..active
    };
    let mut unloaded = drained.observe(Session::Login, stopped, stopped);
    unloaded.trial_end = TrialEnd::Stopped;
    let restoring = unloaded.observe(Session::Login, stopped, ABSENT);
    [
        ("boot", away(Session::Boot)),
        ("disk_locked", away(Session::DiskLocked)),
        ("unlocked", away(Session::Unlocked)),
        ("pre_login_trial", before_login),
        ("login", login),
        ("no_runtime", login.without(|c| c.runtime = false)),
        ("no_approval", login.without(|c| c.approval = false)),
        ("no_grant", login.without(|c| c.grant = false)),
        ("no_ui", login.without(|c| c.ui_read = false)),
        ("cleanup_pending", login.without(|c| c.released = false)),
        ("no_stream", login.without(|c| c.stream = false)),
        ("logout", away(Session::Logout)),
        ("restart", away(Session::Restart)),
        ("conflict", conflict),
        ("trial_drained", drained),
        ("trial_unloaded", unloaded),
        ("restore_login", restoring),
        (
            "login_restarted",
            restoring.observe(Session::Login, active, ABSENT),
        ),
    ]
    .into_iter()
    .map(|(name, mac)| (name, mac.diagnose()))
}

/// Render fixed examples. No argument can supply observations or select an operating system job.
pub fn mac_examples(as_json: bool) -> String {
    if as_json {
        let scenarios = examples()
            .map(|(id, row)| {
                json!({
                    "id": id, "workerOwner": row.owner, "hub": row.hub, "worker": row.worker,
                    "simulator": row.simulator, "stream": row.stream, "approvals": row.approvals,
                    "next": row.next, "rollback": row.rollback,
                })
            })
            .collect::<Vec<_>>();
        return json!({
            "example": true, "platform": "macOS", "default": "login",
            "preLoginSupported": false, "scenarios": scenarios,
        })
        .to_string();
    }
    let mut text = "Mac service examples only. No machine was checked or changed. Login is the default. Pre-login is unavailable.\n".to_owned();
    for (id, row) in examples() {
        let _ = writeln!(
            text,
            "\n{id}  worker owner {}\n  hub {}  worker {}  simulator {}  stream {}  approvals {}\n  Next  {}\n  Rollback  {}",
            row.owner.unwrap_or("none"),
            row.hub,
            row.worker,
            row.simulator,
            row.stream,
            row.approvals,
            row.next,
            row.rollback
        );
    }
    text
}

#[cfg(test)]
mod tests;
