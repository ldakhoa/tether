//! Installations a booking asks for, because no Mac its token may use has the system it names.
//!
//! One Mac is asked, once. Bookings that need the same component on the same Mac follow one
//! request, whoever made it: another account's booking, an administrator, or nobody this hub
//! remembers after a restart. The request belongs to the Mac from then on, so a booking that ends
//! takes nothing back.
//!
//! What a member can start this way is bounded: by the operator's list of versions, one
//! installation for each Mac and platform, a few open ones for an account and for the fleet, and a
//! pause after one that failed.

use std::collections::HashMap;
use std::time::Duration;

use tether_components::{
    Action, BOOKING, Component, DEFAULT_LIMIT_SECONDS, Reason, Request, Run, RunState,
};
use tokio::time::Instant;

use super::{Job, Jobs, Kept, Origin, Row, State, Why};
use crate::fleet::{Shared, now};
use crate::journal::{Detail, Event};

/// Installations for bookings that run at once, in the fleet and for one account.
const MOST: usize = 8;
const MOST_OF_ACCOUNT: usize = 2;
/// How long a Mac is not asked again for a component that failed there.
const PAUSE: Duration = Duration::from_secs(600);

/// What each Mac last said about its operations, those of an earlier hub included.
#[derive(Default)]
pub(super) struct Said {
    /// By the Mac: the connection it said it on, and its operations.
    runs: HashMap<String, (u64, Vec<Run>)>,
    /// When and why an installation failed, by the Mac and the component's key.
    failed: HashMap<(String, String), (Instant, Reason)>,
}

impl Said {
    pub fn hear(&mut self, mac: &str, connection: u64, runs: &[Run]) {
        let at = Instant::now();
        self.failed.retain(|_, (since, _)| since.elapsed() < PAUSE);
        // In the order they ended, so the last word on a component stands.
        let mut installs: Vec<_> = (runs.iter())
            .filter(|run| run.action == Action::Install)
            .collect();
        installs.sort_by_key(|run| std::cmp::Reverse(run.ended_ago.unwrap_or(0)));
        for run in installs {
            let place = (mac.to_owned(), run.component.clone());
            let known = self.failed.get(&place).map(|(since, _)| *since);
            let ended = match run.ended_ago {
                Some(ago) => at.checked_sub(Duration::from_secs(ago)),
                None => Some(known.unwrap_or(at)),
            };
            let Some(ended) = ended else { continue };
            match failure(run) {
                Some(reason) if ended.elapsed() < PAUSE => {
                    self.failed.insert(place, (ended, reason));
                }
                Some(_) => {}
                None if run.state == RunState::Done && known.is_some_and(|since| ended > since) => {
                    self.failed.remove(&place);
                }
                None => {}
            }
        }
        self.runs
            .insert(mac.to_owned(), (connection, runs.to_vec()));
    }

    fn run(&self, mac: &str, id: &str) -> Option<&Run> {
        (self.runs.get(mac)?.1.iter()).find(|run| run.id == id)
    }
}

/// Why `run` failed on its Mac, for one that would fail again at once. That something else ran,
/// or that the Mac does not serve bookings, is no failure of the component.
fn failure(run: &Run) -> Option<Reason> {
    let reason = match run.state {
        RunState::Failed | RunState::Refused => {
            (run.refusal.as_ref()).map_or(Reason::InstallFailed, |refusal| refusal.reason)
        }
        _ => return None,
    };
    (!matches!(reason, Reason::ComponentBusy | Reason::InstallsOff)).then_some(reason)
}

/// What became of asking a Mac for a component.
#[derive(Debug, PartialEq)]
pub(crate) enum Start {
    /// The request to follow, new or not.
    Follow(String),
    /// It failed there a short while ago.
    Failed(Reason),
    /// Not now: the Mac works on another one, or too many run for bookings.
    Busy,
}

/// How far a followed request is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Progress {
    /// It runs, or nobody can say while the Mac is away.
    Open,
    /// The Mac says that the component is there.
    Installed,
    Refused(Reason),
    /// It never went to the Mac.
    Unsent,
    /// The Mac is back and knows nothing of it: it ended, one way or the other.
    Forgotten,
}

fn progress(run: &Run) -> Progress {
    match run.state {
        RunState::Running => Progress::Open,
        RunState::Done => Progress::Installed,
        RunState::Refused | RunState::Failed => Progress::Refused(
            (run.refusal.as_ref()).map_or(Reason::InstallFailed, |refusal| refusal.reason),
        ),
        RunState::Unknown => Progress::Forgotten,
    }
}

impl Kept {
    /// Whether `mac` installs `component` now, by the request's id, or works on another one of
    /// the platform.
    fn running(&self, mac: &str, component: &Component, at: Instant) -> Option<Start> {
        let asked = self.jobs.iter().filter_map(|job| {
            let row = job.rows.iter().find(|row| row.mac == mac)?;
            let open = row.open() && !matches!(row.state_at(job, at), State::None(_));
            open.then_some((job.id.as_str(), job.action, job.component.clone()?))
        });
        let said = (self.said.runs.get(mac).into_iter())
            .flat_map(|(_, runs)| runs)
            .filter(|run| run.state == RunState::Running)
            .filter_map(|run| {
                let component = Component::from_key(&run.component)?;
                Some((run.id.as_str(), run.action, component))
            });
        let mut busy = None;
        for (id, action, other) in asked.chain(said) {
            if action == Action::Install && other == *component {
                return Some(Start::Follow(id.to_owned()));
            }
            if other.platform() == component.platform() {
                busy = Some(Start::Busy);
            }
        }
        busy
    }

    /// The installations for bookings that still run, and how many of them `account` started.
    fn for_bookings(&self, account: &str, at: Instant) -> (usize, usize) {
        let mut count = (0, 0);
        for job in self.jobs.iter().filter(|job| job.open(at)) {
            if let Origin::Booking(owner) = &job.origin {
                count.0 += 1;
                count.1 += usize::from(owner == account);
            }
        }
        count
    }
}

impl Jobs {
    /// Whether `mac` installs `component` now: the request to follow.
    pub(crate) fn installs(&self, mac: &str, component: &Component) -> Option<String> {
        match self.lock().running(mac, component, Instant::now()) {
            Some(Start::Follow(id)) => Some(id),
            _ => None,
        }
    }

    /// How far the request `id` is on `mac`.
    pub(crate) fn progress(&self, id: &str, mac: &str) -> Progress {
        let kept = self.lock();
        if let Some(run) = kept.said.run(mac, id) {
            return progress(run);
        }
        let row = (kept.jobs.iter())
            .find(|job| job.id == id)
            .and_then(|job| job.rows.iter().find(|row| row.mac == mac));
        let Some(row) = row else {
            return Progress::Forgotten;
        };
        if matches!(row.state, State::None(Why::NotConnected | Why::TooOld)) {
            return Progress::Unsent;
        }
        if let State::Reported(run) = &row.state
            && run.state != RunState::Running
        {
            // The Mac tells of its last operations only, and this one was told before.
            return progress(run);
        }
        // A report on the connection the request went out on may have crossed it. One on a later
        // connection would name it.
        let heard = kept.said.runs.get(mac).map(|(connection, _)| *connection);
        match (row.connection, heard) {
            (Some(sent), Some(heard)) if heard > sent => Progress::Forgotten,
            _ => Progress::Open,
        }
    }

    /// `mac` says that it has `component`, and still offers nothing that runs on it.
    pub(crate) fn of_no_use(&self, mac: &str, component: &Component) {
        let failed = (Instant::now(), Reason::InstallFailed);
        (self.lock().said.failed).insert((mac.to_owned(), component.key()), failed);
    }
}

/// Has `mac` install `component` for a booking of `account`, or finds the request that does so
/// already. The caller has checked that the hub, the pool and the Mac allow it.
pub(crate) fn start(shared: &Shared, mac: &str, component: &Component, account: &str) -> Start {
    let id = uuid::Uuid::new_v4().to_string();
    let name = shared.host_label(mac).unwrap_or_default();
    {
        // One look and one decision: two bookings never both ask.
        let mut kept = shared.components.lock();
        let at = Instant::now();
        if let Some(found) = kept.running(mac, component, at) {
            return found;
        }
        let place = (mac.to_owned(), component.key());
        if let Some((since, reason)) = kept.said.failed.get(&place)
            && since.elapsed() < PAUSE
        {
            return Start::Failed(*reason);
        }
        let (all, own) = kept.for_bookings(account, at);
        let job = Job {
            id: id.clone(),
            origin: Origin::Booking(account.to_owned()),
            action: Action::Install,
            component: Some(component.clone()),
            at: now(),
            begun: at,
            limit: Duration::from_secs(DEFAULT_LIMIT_SECONDS),
            rows: vec![Row {
                mac: mac.to_owned(),
                name,
                connection: None,
                state: State::Asked,
            }],
        };
        if all >= MOST || own >= MOST_OF_ACCOUNT || !kept.add(job) {
            return Start::Busy;
        }
    }
    // It names nobody: the event is for everyone who may read the history.
    shared.notices.events.record_detail(
        Event::ComponentRequested,
        None,
        Detail::default()
            .device(&component.key())
            .reason(BOOKING)
            .number(1),
    );
    let request = Request {
        id: id.clone(),
        action: Action::Install,
        platform: Some(component.platform().as_str().to_owned()),
        version: Some(component.version()),
        tag: component.tag().map(|tag| tag.as_str().to_owned()),
        origin: BOOKING.to_owned(),
        seconds: Some(DEFAULT_LIMIT_SECONDS),
        dry_run: false,
    };
    shared.send_component(mac, &request);
    Start::Follow(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_components::{Platform, Refusal, Report};

    fn ios(version: &str) -> Component {
        Component::parse(Platform::Ios, version, None).unwrap()
    }

    fn run(id: &str, component: &Component, state: RunState, ended_ago: Option<u64>) -> Run {
        Run {
            id: id.into(),
            action: Action::Install,
            component: component.key(),
            state,
            phase: None,
            percent: None,
            outcome: None,
            refusal: (state == RunState::Failed).then(|| Refusal::from(Reason::InstallTimeout)),
            size_bytes: None,
            ended_ago,
        }
    }

    fn says(jobs: &Jobs, connection: u64, runs: Vec<Run>) {
        let report = Report {
            runs,
            ..Report::default()
        };
        jobs.report("mac", connection, &report);
    }

    fn asked(jobs: &Jobs, id: &str, component: &Component, account: &str) {
        let job = Job {
            id: id.into(),
            origin: Origin::Booking(account.into()),
            action: Action::Install,
            component: Some(component.clone()),
            at: 0,
            begun: Instant::now(),
            limit: Duration::from_secs(DEFAULT_LIMIT_SECONDS),
            rows: vec![Row {
                mac: "mac".into(),
                name: "Test Mac".into(),
                connection: Some(1),
                state: State::Asked,
            }],
        };
        assert!(jobs.lock().add(job));
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_is_followed_through_a_lost_link_and_a_hub_that_forgot_it() {
        let jobs = Jobs::default();
        let wanted = ios("27.1");
        asked(&jobs, "one", &wanted, "someone");
        assert_eq!(jobs.installs("mac", &wanted).as_deref(), Some("one"));
        assert_eq!(jobs.installs("mac", &ios("27.0")), None);
        assert_eq!(jobs.installs("another", &wanted), None);
        // A report that crossed the request says nothing about it.
        says(&jobs, 1, vec![]);
        assert_eq!(jobs.progress("one", "mac"), Progress::Open);
        jobs.lost(1);
        assert_eq!(jobs.progress("one", "mac"), Progress::Open);
        // Back again, it either names the request or has none.
        says(&jobs, 2, vec![]);
        assert_eq!(jobs.progress("one", "mac"), Progress::Forgotten);
        says(&jobs, 2, vec![run("one", &wanted, RunState::Done, Some(1))]);
        assert_eq!(jobs.progress("one", "mac"), Progress::Installed);

        // A hub that just started knows only what the Mac says.
        let restarted = Jobs::default();
        says(
            &restarted,
            1,
            vec![run("old", &wanted, RunState::Running, None)],
        );
        assert_eq!(restarted.installs("mac", &wanted).as_deref(), Some("old"));
        assert_eq!(restarted.progress("old", "mac"), Progress::Open);
        assert_eq!(restarted.view("old"), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failure_counts_from_when_it_happened_until_a_later_success() {
        let jobs = Jobs::default();
        let wanted = ios("27.1");
        let place = ("mac".to_owned(), wanted.key());
        let failed = |jobs: &Jobs| {
            let kept = jobs.lock();
            kept.said.failed.get(&place).map(|(_, reason)| *reason)
        };
        tokio::time::advance(2 * PAUSE).await;
        let old = run("one", &wanted, RunState::Failed, Some(590));
        says(&jobs, 1, vec![old.clone()]);
        assert_eq!(failed(&jobs), Some(Reason::InstallTimeout));
        tokio::time::advance(Duration::from_secs(11)).await;
        says(
            &jobs,
            1,
            vec![run("one", &wanted, RunState::Failed, Some(601))],
        );
        assert_eq!(failed(&jobs), None);

        let done = run("two", &wanted, RunState::Done, Some(1));
        says(
            &jobs,
            1,
            vec![run("one", &wanted, RunState::Failed, Some(9)), done],
        );
        assert_eq!(failed(&jobs), None);
        // The Mac's word that it is there does not take back that it is of no use.
        tokio::time::advance(Duration::from_secs(5)).await;
        jobs.of_no_use("mac", &wanted);
        says(&jobs, 1, vec![run("two", &wanted, RunState::Done, Some(6))]);
        assert_eq!(failed(&jobs), Some(Reason::InstallFailed));
    }

    #[tokio::test(start_paused = true)]
    async fn installations_for_bookings_are_counted_for_the_account_and_the_fleet() {
        let jobs = Jobs::default();
        asked(&jobs, "one", &ios("27.1"), "someone");
        asked(&jobs, "two", &ios("27.0"), "another");
        let count = |jobs: &Jobs| jobs.lock().for_bookings("someone", Instant::now());
        assert_eq!(count(&jobs), (2, 1));
        assert_eq!(
            (jobs.lock()).running("mac", &ios("26.4"), Instant::now()),
            Some(Start::Busy)
        );
        says(
            &jobs,
            1,
            vec![run("one", &ios("27.1"), RunState::Failed, Some(0))],
        );
        assert_eq!(count(&jobs), (1, 0));
    }
}
