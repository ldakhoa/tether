//! Components for a fleet hub. The Mac decides what a hub may ask for, and the work belongs to
//! the Mac: it goes on when the connection drops, and the next connection hears how it ended.

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::wire::{Action, ListAnswer, RUNS, Report, Request, Run, RunState, valid_id};
use crate::{
    Cancel, Component, DEFAULT_LIMIT_SECONDS, Install, LIMIT_SECONDS, LicenceBy, Manager, Outcome,
    Phase, Platform, Progress, Reason, Refusal,
};

/// Operations at once, the waiting ones included. Another is refused as busy.
const AT_ONCE: usize = 8;

/// [`Request::origin`] of an administrator of the hub.
pub const ADMINISTRATOR: &str = "administrator";
/// [`Request::origin`] of a booking that needs a system the Mac lacks.
pub const BOOKING: &str = "booking";

/// Whose requests this Mac serves (`tether serve --component-installs`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Policy {
    #[default]
    Off,
    /// The hub's administrators.
    Administrators,
    /// Administrators, and bookings that ask for a component this Mac lacks.
    Bookings,
}

impl Policy {
    pub const ALL: [Self; 3] = [Self::Off, Self::Administrators, Self::Bookings];

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == text)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Administrators => "administrators",
            Self::Bookings => "bookings",
        }
    }

    fn serves(self, origin: &str, action: Action) -> bool {
        match origin {
            ADMINISTRATOR => self != Self::Off,
            // A booking adds what it needs. It never learns what else there is, or removes it.
            BOOKING => self == Self::Bookings && action == Action::Install,
            // Nobody else is served, whatever a newer hub calls them.
            _ => false,
        }
    }
}

/// What the service tells whoever holds the connection to the hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// The report changed.
    Changed,
    Started(Component),
    Installed(Component),
    Failed(Component, Reason),
    Removed(Component),
}

type Notify = dyn Fn(Notice) + Send + Sync;

pub struct Service {
    manager: Manager,
    policy: Policy,
    licences: bool,
    notify: Box<Notify>,
    cancel: Cancel,
    /// With when each ended.
    runs: Mutex<VecDeque<(Run, Option<Instant>)>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl fmt::Debug for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Service")
            .field("policy", &self.policy)
            .field("licences", &self.licences)
            .finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Service {
    /// `licences`: the person at the Mac let Tether accept Android licenses.
    pub fn new(
        manager: Manager,
        policy: Policy,
        licences: bool,
        notify: impl Fn(Notice) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            manager,
            policy,
            licences,
            notify: Box::new(notify),
            cancel: Cancel::default(),
            runs: Mutex::default(),
            threads: Mutex::default(),
        })
    }

    pub fn report(&self) -> Report {
        Report {
            policy: self.policy.as_str().into(),
            licences: self.licences,
            runs: lock(&self.runs)
                .iter()
                .map(|(run, ended)| Run {
                    ended_ago: ended.map(|at| at.elapsed().as_secs()),
                    ..run.clone()
                })
                .collect(),
            machine: None,
        }
    }

    /// Answers a hub's [`Action::List`]. Takes as long as the vendors' tools do.
    pub fn list(&self, request: &Request) -> ListAnswer {
        let id = request.id.clone();
        if !self.policy.serves(&request.origin, Action::List) {
            return ListAnswer::refused(id, Reason::InstallsOff);
        }
        let platforms = match request.platform.as_deref() {
            None => Platform::ALL.to_vec(),
            Some(platform) => match Platform::parse(platform) {
                Some(platform) => vec![platform],
                None => return ListAnswer::refused(id, Reason::ComponentUnknown),
            },
        };
        let mut answer = ListAnswer {
            id,
            rows: Vec::new(),
            unavailable: Vec::new(),
            refusal: None,
        };
        for platform in platforms {
            match self.manager.list(platform, &self.cancel) {
                Ok(rows) => answer.rows.extend(rows),
                Err(refusal) if refusal.reason == Reason::ToolsMissing => {
                    answer.unavailable.push(platform);
                }
                Err(refusal) => answer.refusal = Some(refusal),
            }
        }
        answer.checked()
    }

    /// Takes a hub's install or remove. The result appears in the report.
    pub fn request(self: &Arc<Self>, request: &Request) {
        if !valid_id(&request.id) || request.action == Action::List {
            return;
        }
        let component = request
            .platform
            .as_deref()
            .and_then(Platform::parse)
            .zip(request.version.as_deref())
            .ok_or(Reason::ComponentUnknown)
            .and_then(|(platform, version)| {
                Component::parse(platform, version, request.tag.as_deref())
            });
        let mut run = Run {
            id: request.id.clone(),
            action: request.action,
            component: component.as_ref().map(Component::key).unwrap_or_default(),
            state: RunState::Running,
            phase: None,
            percent: None,
            outcome: None,
            refusal: None,
            size_bytes: None,
            ended_ago: None,
        };
        let accepted = {
            let mut runs = lock(&self.runs);
            // A repeated request is the same operation.
            if runs.iter().any(|(known, _)| known.id == run.id) {
                return;
            }
            let running = runs
                .iter()
                .filter(|(run, _)| run.state == RunState::Running)
                .count();
            let accepted = if !self.policy.serves(&request.origin, request.action) {
                Err(Reason::InstallsOff)
            } else if self.cancel.is_set() {
                Err(Reason::Stopped)
            } else if running >= AT_ONCE {
                Err(Reason::ComponentBusy)
            } else {
                component
            };
            let mut ended = None;
            if let Err(reason) = &accepted {
                run.state = RunState::Refused;
                run.refusal = Some((*reason).into());
                ended = Some(Instant::now());
            }
            runs.push_back((run, ended));
            while runs.len() > RUNS {
                let Some(ended) = runs
                    .iter()
                    .position(|(run, _)| run.state != RunState::Running)
                else {
                    break;
                };
                runs.remove(ended);
            }
            accepted
        };
        (self.notify)(Notice::Changed);
        let Ok(component) = accepted else { return };
        let service = Arc::clone(self);
        let work = request.clone();
        let handle = std::thread::Builder::new()
            .name("components".into())
            .spawn(move || {
                let run = std::panic::AssertUnwindSafe(|| service.work(&work, &component));
                if std::panic::catch_unwind(run).is_err() {
                    let failed = Refusal::from(match work.action {
                        Action::Remove => Reason::RemoveFailed,
                        _ => Reason::InstallFailed,
                    });
                    service.finish(&work.id, &component, work.action, Err(failed.after_start()));
                }
            });
        match handle {
            Ok(handle) => {
                let mut threads = lock(&self.threads);
                threads.retain(|thread| !thread.is_finished());
                threads.push(handle);
            }
            Err(_) => self.update(&request.id, |run| {
                run.state = RunState::Refused;
                run.refusal = Some(Reason::ComponentBusy.into());
            }),
        }
    }

    fn update(&self, id: &str, change: impl FnOnce(&mut Run)) {
        if let Some((run, ended)) = lock(&self.runs).iter_mut().find(|(run, _)| run.id == id) {
            change(run);
            if run.state != RunState::Running {
                ended.get_or_insert_with(Instant::now);
            }
        }
        (self.notify)(Notice::Changed);
    }

    fn work(&self, request: &Request, component: &Component) {
        let mut told: Option<(Phase, bool, Instant)> = None;
        let mut started = false;
        let mut progress = |now: Progress| {
            let began = matches!(now.phase, Phase::Downloading | Phase::Installing);
            if began && !std::mem::replace(&mut started, true) {
                (self.notify)(Notice::Started(component.clone()));
            }
            // A new phase and its first percentage at once, the next ones at most every two
            // seconds.
            let measured = now.percent.is_some();
            if told.is_some_and(|(phase, before, at)| {
                (phase, before) == (now.phase, measured) && at.elapsed() < Duration::from_secs(2)
            }) {
                return;
            }
            told = Some((now.phase, measured, Instant::now()));
            self.update(&request.id, |run| {
                run.phase = Some(now.phase);
                run.percent = now.percent;
            });
        };
        let result = match request.action {
            Action::Install => {
                let seconds = request.seconds.unwrap_or(DEFAULT_LIMIT_SECONDS);
                let options = Install {
                    limit: Duration::from_secs(
                        seconds.clamp(*LIMIT_SECONDS.start(), *LIMIT_SECONDS.end()),
                    ),
                    accept_licences: self.licences.then_some(LicenceBy::Setting),
                    cancel: &self.cancel,
                    for_booking: request.origin == BOOKING,
                };
                self.manager
                    .install(component, Some(&request.id), &options, &mut progress)
            }
            Action::Remove => self.manager.remove(
                component,
                Some(&request.id),
                request.dry_run,
                &self.cancel,
                &mut progress,
            ),
            Action::List => return,
        };
        self.finish(&request.id, component, request.action, result);
    }

    fn finish(
        &self,
        id: &str,
        component: &Component,
        action: Action,
        result: Result<crate::Done, Refusal>,
    ) {
        // The request that did the work reports it, not those that waited for it.
        let notice = match &result {
            Ok(done) if done.outcome == Outcome::Installed && !done.joined => {
                Some(Notice::Installed(component.clone()))
            }
            Ok(done) if done.outcome == Outcome::Removed => {
                Some(Notice::Removed(component.clone()))
            }
            Err(refusal) if action == Action::Install && refusal.started && !refusal.joined => {
                Some(Notice::Failed(component.clone(), refusal.reason))
            }
            _ => None,
        };
        if let Some(notice) = notice {
            (self.notify)(notice);
        }
        self.update(id, |run| {
            run.phase = None;
            run.percent = None;
            match result {
                Ok(done) => {
                    run.state = RunState::Done;
                    run.outcome = Some(done.outcome);
                    run.size_bytes = done.size_bytes;
                }
                Err(refusal) => {
                    run.state = if refusal.started {
                        RunState::Failed
                    } else {
                        RunState::Refused
                    };
                    run.refusal = Some(refusal);
                }
            }
        });
    }

    /// Stops what runs without waiting.
    pub fn cancel(&self) {
        self.cancel.set();
    }

    /// Stops what runs and waits, some seconds at most, until the installers have ended. For the
    /// end of the process: an installer must not go on without anyone to record its result. A
    /// removal that takes longer may, because its record stays true either way.
    pub fn stop(&self) {
        self.cancel.set();
        for thread in std::mem::take(&mut *lock(&self.threads)) {
            let _ = thread.join();
        }
    }
}
