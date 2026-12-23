//! Updates of Tether on the Macs, asked for from here: one Mac after the other, stopping at the
//! first that does not come out well.
//!
//! The hub sends a Mac a version and nothing else. The Mac decides whether it takes updates from
//! a hub, how Tether was installed there and what that takes. While its update runs it says so
//! in reports, and the hub gives out none of its devices ([`Shared::set_updates`]). A request is
//! sent once: a Mac that does not say how it ended leaves that `unknown`, and its later report
//! corrects it. A Mac that goes on reporting without an end holds up the others for two hours at
//! most. Requests are kept in memory only, so a restarted hub starts nothing again.

mod command;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tether_hub_link::refusal::Code;
use tether_update::{Outcome, Progress, Reason, Report, Request, Version};
use tokio::sync::Notify;
use tokio::time::Instant;

pub use command::{OPTIONS, UpdateCommand};

use crate::components::{NotTaken, chosen};
use crate::fleet::{Shared, now};
use crate::journal::{Detail, Event};

/// Requests remembered. One runs at a time.
const JOBS: usize = 8;
/// Macs whose last update is remembered, so that each event is recorded once.
const TOLD: usize = 4096;
/// How long a Mac that just connected may take to say whether it takes updates.
const GREETING: Duration = Duration::from_secs(10);
/// How long a Mac may take to say that it took a request. It asks its own updater first.
const ANSWER: Duration = Duration::from_secs(90);
/// How long a Mac may say nothing while its update runs. It reports every few seconds, except
/// while its services restart, and once more when they go back to the previous version.
const SILENCE: Duration = Duration::from_secs(600);
/// How long the hub waits for one Mac in all, whatever it reports: the hour its agents may finish
/// their work in, the longest installation (`tether_update::package::INSTALL_LIMIT`), and the
/// restart with the new version and the one back, with half an hour to spare for both.
const TURN: Duration = Duration::from_secs(2 * 60 * 60);

/// What an administrator asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    /// Macs by name or id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all_hosts: bool,
    /// The hub's own version when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<Version>,
    /// Do not wait for agents to finish with their devices.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub now: bool,
}

/// What the hub knows of a connected Mac before it asks.
pub(crate) struct Target {
    pub version: String,
    pub supported: bool,
    /// None before the Mac's first report.
    pub allowed: Option<bool>,
    /// Whether an update runs there already.
    pub running: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum State {
    /// Its turn has not come.
    Waiting,
    /// Sent, not yet in a report.
    Asked,
    Reported(Progress),
    /// It ran the version already, or a newer one. Nothing was sent.
    Current,
    Newer,
    /// Nothing was sent, because the Mac could not have done it.
    NotConnected,
    Skipped(Reason),
    /// The Mac's own answer.
    Refused(Reason),
    NoAnswer,
    /// It still reported its update when its [`TURN`] was over.
    TooLong,
    /// The request stopped at an earlier Mac.
    NotStarted,
}

impl State {
    /// Whether the Mac is done, and if so whether the next one may begin. A Mac that nothing was
    /// sent to says nothing about the version, so it does not stop the others.
    fn verdict(&self) -> Option<bool> {
        match self {
            Self::Waiting | Self::Asked => None,
            Self::Reported(update) => update.outcome.map(|outcome| outcome != Outcome::Failed),
            Self::Current | Self::Newer | Self::NotConnected | Self::Skipped(_) => Some(true),
            // Nothing says that the version is at fault, and the others have waited long enough.
            Self::TooLong => Some(true),
            Self::Refused(_) | Self::NoAnswer | Self::NotStarted => Some(false),
        }
    }

    fn result(&self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Asked => "working",
            Self::Reported(update) => match update.outcome {
                None => "working",
                Some(Outcome::Updated) => "updated",
                Some(Outcome::Current) => "current",
                Some(Outcome::Failed) => "failed",
            },
            Self::Current => "current",
            Self::Newer => "newer",
            Self::NotConnected | Self::Skipped(_) => "skipped",
            Self::Refused(_) => "refused",
            Self::NoAnswer | Self::TooLong => "unknown",
            Self::NotStarted => "not_started",
        }
    }
}

struct Row {
    mac: String,
    name: String,
    /// The id the Mac was sent, which its reports name.
    request: Option<String>,
    /// When the Mac was asked. Its reports do not move it.
    asked_at: Instant,
    heard: Instant,
    /// Whether the Mac said that the update it was asked for began, and that it ended: the event
    /// of each has a place in the history even when the Mac's minute is full, once.
    start_noted: bool,
    end_noted: bool,
    state: State,
}

impl Row {
    fn view(&self) -> Value {
        let mut row = json!({"id": self.mac, "name": self.name, "result": self.state.result()});
        match &self.state {
            State::Reported(update) => {
                row["from"] = json!(update.from);
                row["stage"] = json!(update.failed_at.unwrap_or(update.stage));
                if update.outcome == Some(Outcome::Failed) {
                    explain(&mut row, update.reason.unwrap_or(Reason::Unknown));
                    row["down"] = json!(update.down);
                }
            }
            State::Skipped(reason) | State::Refused(reason) => explain(&mut row, *reason),
            State::NotConnected => {
                row["reason"] = json!(Code::HostOffline.word());
                row["message"] = json!("The Mac is not connected. Nothing was sent to it.");
            }
            State::NoAnswer => {
                row["reason"] = json!(Code::OutcomeUnknown.word());
                row["message"] = json!(
                    "The Mac did not say how it ended. It may still finish, and says so when it is \
                     connected again."
                );
            }
            State::TooLong => {
                row["reason"] = json!(Code::OutcomeUnknown.word());
                row["message"] = json!(
                    "The Mac still said that it was working on it after two hours, so the hub went \
                     on without it. It may still finish, and says so then."
                );
            }
            _ => {}
        }
        row
    }

    /// When the hub stops waiting for the Mac's next word, and what the Mac's row says then.
    fn patience(&self) -> (Instant, State) {
        let silence = if self.state == State::Asked {
            ANSWER
        } else {
            SILENCE
        };
        let (silent, over) = (self.heard + silence, self.asked_at + TURN);
        if over <= silent {
            (over, State::TooLong)
        } else {
            (silent, State::NoAnswer)
        }
    }
}

fn explain(row: &mut Value, reason: Reason) {
    row["reason"] = json!(reason);
    row["message"] = json!(reason.sentence());
}

struct Job {
    id: String,
    version: Version,
    at: i64,
    /// Whether the hub is through with it. A Mac's late report still changes its row.
    done: bool,
    rows: Vec<Row>,
}

impl Job {
    fn view(&self) -> Value {
        json!({
            "id": self.id,
            "version": self.version,
            "started_at": self.at,
            "settled": self.done,
            "hosts": self.rows.iter().map(Row::view).collect::<Vec<_>>(),
        })
    }
}

/// A Mac's last update with an event.
struct Told {
    id: String,
    /// Whether the event was about its end.
    ended: bool,
    /// Whether the event did not fit into the Mac's minute. The Mac's next report tries again.
    owed: bool,
}

/// An event about an update that the history does not have yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct News {
    pub event: Event,
    pub detail: Detail,
    /// Whether it is the first start, or the first end, of an update the hub asked this Mac for.
    pub asked: bool,
    /// Whether it did not fit before.
    pub again: bool,
}

#[derive(Default)]
struct Kept {
    jobs: VecDeque<Job>,
    told: HashMap<String, Told>,
}

/// What was asked of the Macs since the hub started, and what they said.
#[derive(Default)]
pub(crate) struct Updates {
    kept: Mutex<Kept>,
    /// A row changed. Only the request that runs waits for it.
    changed: Notify,
}

impl Updates {
    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps `job` unless another still runs.
    fn add(&self, job: Job) -> bool {
        let mut kept = self.lock();
        let jobs = &mut kept.jobs;
        if jobs.iter().any(|job| !job.done) {
            return false;
        }
        if jobs.len() >= JOBS {
            jobs.pop_front();
        }
        jobs.push_back(job);
        true
    }

    fn change(&self, job: &str, mac: &str, change: impl FnOnce(&mut Row)) {
        let mut kept = self.lock();
        let job = kept.jobs.iter_mut().find(|kept| kept.id == job);
        if let Some(row) = job.and_then(|job| job.rows.iter_mut().find(|row| row.mac == mac)) {
            change(row);
        }
    }

    /// What a Mac came to, or when the hub stops waiting for its next word.
    fn standing(&self, job: &str, mac: &str) -> Result<bool, Instant> {
        let kept = self.lock();
        let job = kept.jobs.iter().find(|kept| kept.id == job);
        let Some(row) = job.and_then(|job| job.rows.iter().find(|row| row.mac == mac)) else {
            return Ok(false);
        };
        row.state.verdict().ok_or_else(|| row.patience().0)
    }

    fn finish(&self, job: &str) {
        if let Some(job) = self.lock().jobs.iter_mut().find(|kept| kept.id == job) {
            job.done = true;
            for row in &mut job.rows {
                if row.state == State::Waiting {
                    row.state = State::NotStarted;
                }
            }
        }
    }

    pub(crate) fn view(&self, id: &str) -> Option<Value> {
        let kept = self.lock();
        kept.jobs.iter().find(|job| job.id == id).map(Job::view)
    }

    /// Takes a Mac's checked report, and says which event it is, if it is news. An update that a
    /// person at the Mac started has events too. A caller that could not record it says so with
    /// [`Self::owe`].
    pub(crate) fn report(&self, mac: &str, label: &str, report: &Report) -> Option<News> {
        let mut kept = self.lock();
        let ended = (report.update.as_ref()).is_some_and(|update| update.outcome.is_some());
        let mut asked = false;
        for row in (kept.jobs.iter_mut()).flat_map(|job| &mut job.rows) {
            let Some(request) = row.request.as_deref().filter(|_| row.mac == mac) else {
                continue;
            };
            let state = match (&report.update, &report.refused) {
                (Some(update), _) if update.id == request => State::Reported(update.clone()),
                (_, Some(refused)) if refused.id == request => State::Refused(refused.reason),
                _ => continue,
            };
            let open = match row.state {
                State::NoAnswer => true,
                // Only how it ended is still of interest.
                State::TooLong => state.verdict().is_some(),
                _ => row.state.verdict().is_none(),
            };
            if matches!(state, State::Reported(_)) {
                let noted = if ended {
                    &mut row.end_noted
                } else {
                    &mut row.start_noted
                };
                asked |= !std::mem::replace(noted, true);
            }
            if open {
                row.state = state;
                row.heard = Instant::now();
                self.changed.notify_one();
            }
        }
        let update = report.update.as_ref()?;
        let before = (kept.told.get(mac)).filter(|told| told.id == update.id);
        let again = before.is_some_and(|told| told.owed && told.ended == ended);
        match before {
            _ if again => {}
            Some(told) if told.ended || !ended => return None,
            // Another run of this hub recorded it.
            None if ended && update.noted => return None,
            _ => {}
        }
        if kept.told.len() >= TOLD && !kept.told.contains_key(mac) {
            kept.told.clear();
        }
        let told = Told {
            id: update.id.clone(),
            ended,
            owed: false,
        };
        kept.told.insert(mac.to_owned(), told);
        let (event, detail) = event(mac, label, update);
        Some(News {
            event,
            detail,
            asked,
            again,
        })
    }

    /// The last news of `mac` was counted and not recorded.
    pub(crate) fn owe(&self, mac: &str) {
        if let Some(told) = self.lock().told.get_mut(mac) {
            told.owed = true;
        }
    }

    /// Whether the event history lacks the end of update `id` of `mac`.
    pub(crate) fn owes_end(&self, mac: &str, id: &str) -> bool {
        (self.lock().told.get(mac)).is_some_and(|told| told.owed && told.ended && told.id == id)
    }
}

fn event(mac: &str, label: &str, update: &Progress) -> (Event, Detail) {
    let mut detail = Detail::mac(mac, Some(label));
    if let Some(to) = update.to {
        detail = detail.device(&key(to));
    }
    match update.outcome {
        None => {
            let by = if update.by_hub { "hub" } else { "mac" };
            (Event::UpdateStarted, detail.reason(by))
        }
        Some(Outcome::Updated) => (Event::UpdateFinished, detail),
        Some(Outcome::Current) => (Event::UpdateFinished, detail.reason("current")),
        Some(Outcome::Failed) => {
            let reason = update.reason.unwrap_or(Reason::Unknown);
            (Event::UpdateFailed, detail.reason(reason.as_str()))
        }
    }
}

/// A version as events name it.
fn key(version: Version) -> String {
    format!("tether-{version}")
}

/// Adds what a Mac says about updates to its row of the hub's status.
pub(crate) fn describe(row: &mut Value, report: &Report) {
    row["takes_updates"] = json!(report.allowed);
    if let Some(newest) = report.newest {
        row["newest_version"] = json!(newest);
    }
    let Some(update) = &report.update else {
        return;
    };
    match update.outcome {
        None => row["updating"] = json!({"version": update.to, "stage": update.stage}),
        Some(Outcome::Failed) => {
            let mut failed = json!({
                "version": update.to,
                "stage": update.failed_at.unwrap_or(update.stage),
                "at": update.finished_at,
                "down": update.down,
            });
            explain(&mut failed, update.reason.unwrap_or(Reason::Unknown));
            row["update_failed"] = failed;
        }
        Some(_) => {}
    }
}

/// Starts what `ask` says and returns the request's first view. The caller has checked that they
/// may ask.
pub(crate) fn begin(shared: &Arc<Shared>, ask: &Ask) -> Result<Value, NotTaken> {
    let own = Version::parse(env!("CARGO_PKG_VERSION"));
    let version = (ask.version.or(own))
        .ok_or_else(|| NotTaken::invalid("Say which version: this hub is not a released one."))?;
    if own.is_some_and(|own| version > own) {
        return Err(NotTaken::invalid(format!(
            "Update the hub first. It runs {}, and its Macs may not run a newer version.",
            env!("CARGO_PKG_VERSION")
        )));
    }
    shared.refresh();
    let hosts = chosen(shared, &ask.hosts, ask.all_hosts)?;
    let id = uuid::Uuid::new_v4().to_string();
    let job = Job {
        id: id.clone(),
        version,
        at: now(),
        done: false,
        rows: (hosts.iter())
            .map(|(mac, name)| Row {
                mac: mac.clone(),
                name: name.clone(),
                request: None,
                asked_at: Instant::now(),
                heard: Instant::now(),
                start_noted: false,
                end_noted: false,
                state: State::Waiting,
            })
            .collect(),
    };
    let view = job.view();
    if !shared.updates.add(job) {
        return Err(NotTaken {
            status: StatusCode::CONFLICT,
            code: Code::Conflict,
            message: "The hub already updates Macs, one after the other. See tether hub status."
                .into(),
        });
    }
    shared.notices.events.record_detail(
        Event::UpdateRequested,
        None,
        Detail::default()
            .device(&key(version))
            .number(i64::try_from(hosts.len()).unwrap_or(i64::MAX)),
    );
    let (shared, now) = (Arc::clone(shared), ask.now);
    tokio::spawn(async move {
        for (mac, _) in &hosts {
            let went_well = tokio::select! {
                () = shared.shutdown.cancelled() => return,
                went_well = update(&shared, &id, mac, version, now) => went_well,
            };
            if !went_well {
                break;
            }
        }
        shared.updates.finish(&id);
    });
    Ok(view)
}

/// Updates one Mac and waits for its end. False when the next Mac must not begin.
async fn update(shared: &Shared, job: &str, mac: &str, version: Version, now: bool) -> bool {
    let greeted = Instant::now() + GREETING;
    let target = loop {
        match shared.update_host(mac) {
            Some(target)
                if target.supported && target.allowed.is_none() && Instant::now() < greeted =>
            {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            target => break target,
        }
    };
    let state = match target {
        None => State::NotConnected,
        Some(target) => match Version::parse(&target.version) {
            Some(runs) if runs == version && !target.running => State::Current,
            Some(runs) if runs > version && !target.running => State::Newer,
            _ if !target.supported => State::Skipped(Reason::TooOld),
            _ if target.allowed == Some(false) => State::Skipped(Reason::UpdatesOff),
            _ => State::Asked,
        },
    };
    let asked = state == State::Asked;
    let request = Request {
        id: uuid::Uuid::new_v4().to_string(),
        version,
        now,
    };
    // Kept before it is sent, so that no answer comes too early.
    shared.updates.change(job, mac, |row| {
        row.state = state;
        row.asked_at = Instant::now();
        row.heard = row.asked_at;
        row.request = asked.then(|| request.id.clone());
    });
    if asked && !shared.send_update(mac, request) {
        shared
            .updates
            .change(job, mac, |row| row.state = State::NotConnected);
    }
    loop {
        let until = match shared.updates.standing(job, mac) {
            Ok(went_well) => return went_well,
            Err(until) => until,
        };
        if Instant::now() >= until {
            shared.updates.change(job, mac, |row| {
                // Its word may have come just now.
                let (until, state) = row.patience();
                if row.state.verdict().is_none() && Instant::now() >= until {
                    row.state = state;
                }
            });
            continue;
        }
        let _ = tokio::time::timeout_at(until, shared.updates.changed.notified()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn job(id: &str, macs: &[&str]) -> Job {
        Job {
            id: id.into(),
            version: version("0.8.0"),
            at: 1,
            done: false,
            rows: (macs.iter())
                .map(|mac| Row {
                    mac: (*mac).into(),
                    name: (*mac).into(),
                    request: Some(format!("{id}-{mac}")),
                    asked_at: Instant::now(),
                    heard: Instant::now(),
                    start_noted: false,
                    end_noted: false,
                    state: State::Asked,
                })
                .collect(),
        }
    }

    fn progress(id: &str, change: Value) -> Report {
        let mut update = json!({"id": id, "by_hub": true, "from": "0.7.0", "to": "0.8.0",
                                "stage": "waiting", "started_at": 5});
        for (key, value) in change.as_object().unwrap() {
            update[key] = value.clone();
        }
        serde_json::from_value(json!({"allowed": true, "update": update})).unwrap()
    }

    #[test]
    fn one_request_runs_and_a_bounded_number_is_remembered() {
        let updates = Updates::default();
        for n in 0..JOBS + 3 {
            assert!(updates.add(job(&n.to_string(), &["one"])));
            assert!(!updates.add(job("second", &["one"])), "{n} still runs");
            updates.finish(&n.to_string());
        }
        assert_eq!(updates.lock().jobs.len(), JOBS);
        assert_eq!(updates.view("0"), None);
        assert!(updates.view(&(JOBS + 2).to_string()).is_some());
        for n in 0..TOLD + 5 {
            updates.report(&n.to_string(), "Mac", &progress("a", json!({})));
        }
        assert!(updates.lock().told.len() <= TOLD);
    }

    #[test]
    fn a_mac_answers_only_for_the_request_it_was_sent() {
        let updates = Updates::default();
        updates.add(job("j", &["one", "two"]));
        let result = |row: usize| updates.view("j").unwrap()["hosts"][row]["result"].clone();
        updates.report("two", "Two", &progress("j-one", json!({})));
        updates.report("one", "One", &progress("another", json!({})));
        assert_eq!((result(0), result(1)), (json!("working"), json!("working")));
        assert!(updates.standing("j", "one").is_err());
        // An answer after the hub stopped waiting still counts.
        updates.change("j", "one", |row| row.state = State::NoAnswer);
        assert_eq!(updates.standing("j", "one"), Ok(false));
        updates.report(
            "one",
            "One",
            &progress("j-one", json!({"outcome": "updated"})),
        );
        assert_eq!(result(0), json!("updated"));
        // An end is an end.
        updates.report("one", "One", &progress("j-one", json!({})));
        assert_eq!(result(0), json!("updated"));
        let refused = json!({"allowed": true, "refused": {"id": "j-two", "reason": "no_service"}});
        updates.report("two", "Two", &serde_json::from_value(refused).unwrap());
        let row = updates.view("j").unwrap()["hosts"][1].clone();
        assert_eq!(
            (&row["result"], &row["reason"]),
            (&json!("refused"), &json!("no_service"))
        );
        assert_eq!(updates.standing("j", "two"), Ok(false));
    }

    #[test]
    fn each_update_has_one_event_for_its_start_and_one_for_its_end() {
        let updates = Updates::default();
        let told = |report: &Report| updates.report("one", "One", report);
        let News { event, detail, .. } = told(&progress("a", json!({}))).unwrap();
        assert_eq!(event, Event::UpdateStarted);
        assert_eq!(
            (detail.device.as_deref(), detail.reason.as_deref()),
            (Some("tether-0.8.0"), Some("hub"))
        );
        assert_eq!(told(&progress("a", json!({"stage": "installing"}))), None);
        let failed = json!({"outcome": "failed", "reason": "not_started",
                            "failed_at": "restarting", "stage": "returning"});
        let News { event, detail, .. } = told(&progress("a", failed.clone())).unwrap();
        assert_eq!(
            (event, detail.reason.as_deref()),
            (Event::UpdateFailed, Some("not_started"))
        );
        assert_eq!(told(&progress("a", failed.clone())), None);
        // A hub that started again records an end nobody noted, and no other.
        let updates = Updates::default();
        let mut noted = progress("a", failed.clone());
        noted.update.as_mut().unwrap().noted = true;
        assert_eq!(updates.report("one", "One", &noted), None);
        let unheard = updates.report("one", "One", &progress("a", failed));
        assert_eq!(unheard.unwrap().event, Event::UpdateFailed);
    }

    #[test]
    fn the_status_says_the_stage_that_failed_and_not_the_way_back() {
        let mut row = json!({});
        let failed = json!({"outcome": "failed", "reason": "not_started",
                            "failed_at": "restarting", "stage": "returning", "finished_at": 9});
        describe(&mut row, &progress("a", failed));
        assert_eq!(row["update_failed"]["stage"], "restarting");
        assert_eq!(row["update_failed"]["reason"], "not_started");
        assert_eq!(row.get("updating"), None);
        let mut row = json!({});
        describe(&mut row, &progress("a", json!({})));
        assert_eq!(
            row["updating"],
            json!({"version": "0.8.0", "stage": "waiting"})
        );
        assert_eq!(row["takes_updates"], true);
    }
}
