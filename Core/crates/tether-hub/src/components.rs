//! iOS runtimes and Android images across the fleet: an administrator asks, or a booking that
//! allows it ([`booked`]), each chosen Mac decides and works for itself, and the hub collects the
//! answers.
//!
//! The hub sends a Mac an action, a platform, a version, a kind of image and a time limit, all
//! read into checked values first; the Mac reads them again. It never sends a command, a path, an
//! address or a package name. A request is sent once: a lost connection makes its answer
//! `unknown` until the Mac, back again, reports how it ended. Requests are kept in memory only,
//! so a restarted hub starts nothing again.

mod allow;
pub(crate) mod booked;
mod command;

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tether_components::{
    ADMINISTRATOR, Action, BOOKING, Component, DEFAULT_LIMIT_SECONDS, LIMIT_SECONDS, ListAnswer,
    Outcome, Platform, Policy, Reason, Refusal, Report, Request, Run, RunState,
};
use tether_hub_link::components::code;
use tether_hub_link::refusal::Code;
use tokio::time::Instant;

pub use allow::Allowed;
pub use command::{ComponentCommand, OPTIONS};

use crate::fleet::{Shared, now};
use crate::journal::{Detail, Event};

/// Installations and removals remembered, and lists, which are larger.
const JOBS: usize = 32;
const LISTS: usize = 8;
/// How long a connected Mac may take to say that it took a request, and to answer a list.
const TAKE_TIMEOUT: Duration = Duration::from_secs(60);
const LIST_TIMEOUT: Duration = Duration::from_secs(150);
/// Added to a request's own time limit before the hub stops waiting for the end.
const SLACK: Duration = Duration::from_secs(180);

/// What an administrator asks for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    pub action: Action,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// Macs by name or id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all_hosts: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
}

/// Why the hub has no answer of the Mac's own. The Mac's reasons are [`Reason`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    NotConnected,
    TooOld,
    ConnectionLost,
    NoAnswer,
}

impl Why {
    fn result(self) -> &'static str {
        match self {
            Self::NotConnected | Self::TooOld => "skipped",
            Self::ConnectionLost | Self::NoAnswer => "unknown",
        }
    }

    fn code(self) -> Code {
        match self {
            Self::NotConnected => Code::HostOffline,
            Self::TooOld => Code::MacTooOld,
            Self::ConnectionLost | Self::NoAnswer => Code::OutcomeUnknown,
        }
    }

    fn sentence(self) -> &'static str {
        match self {
            Self::NotConnected => "The Mac is not connected. Nothing was sent to it.",
            Self::TooOld => "The Mac's Tether is too old for this. Update it.",
            Self::ConnectionLost => {
                "The connection to the Mac ended before it answered. The work may still finish \
                 there, and the Mac says so when it is back."
            }
            Self::NoAnswer => "The Mac did not say in time how it ended. It may still finish.",
        }
    }
}

#[derive(Clone, Debug)]
enum State {
    /// Sent, not yet in a report.
    Asked,
    Reported(Run),
    Listed(ListAnswer),
    /// The hub's own settings are against it.
    Refused(Reason),
    None(Why),
}

struct Row {
    mac: String,
    name: String,
    /// The connection it was sent on, or last reported on.
    connection: Option<u64>,
    state: State,
}

/// Who a request came from.
enum Origin {
    Administrator,
    /// A booking of this account.
    Booking(String),
}

impl Origin {
    fn word(&self) -> &'static str {
        match self {
            Self::Administrator => ADMINISTRATOR,
            Self::Booking(_) => BOOKING,
        }
    }
}

struct Job {
    id: String,
    origin: Origin,
    action: Action,
    component: Option<Component>,
    at: i64,
    begun: Instant,
    limit: Duration,
    rows: Vec<Row>,
}

impl Row {
    fn open(&self) -> bool {
        match &self.state {
            State::Asked => true,
            State::Reported(run) => run.state == RunState::Running,
            _ => false,
        }
    }

    /// The state, or that it is overdue.
    fn state_at(&self, job: &Job, at: Instant) -> State {
        let patience = match (&self.state, job.action) {
            (State::Asked, Action::List) => LIST_TIMEOUT,
            (State::Asked, _) => TAKE_TIMEOUT,
            _ => job.limit + SLACK,
        };
        if self.open() && at.duration_since(job.begun) > patience {
            State::None(Why::NoAnswer)
        } else {
            self.state.clone()
        }
    }

    fn view(&self, job: &Job, at: Instant) -> Value {
        let mut row = json!({"id": self.mac, "name": self.name});
        match self.state_at(job, at) {
            State::Asked => row["result"] = json!("working"),
            State::Reported(run) => {
                row["result"] = json!(result(&run));
                row["phase"] = json!(run.phase);
                row["percent"] = json!(run.percent);
                row["size_bytes"] = json!(run.size_bytes);
                if let Some(refusal) = &run.refusal {
                    explain(&mut row, refusal, "mac");
                }
            }
            State::Listed(answer) => match &answer.refusal {
                Some(refusal) => {
                    row["result"] = json!("refused");
                    explain(&mut row, refusal, "mac");
                }
                None => {
                    row["result"] = json!("listed");
                    row["components"] = json!(answer.rows);
                    row["unavailable"] = json!(answer.unavailable);
                }
            },
            State::Refused(reason) => {
                row["result"] = json!("refused");
                explain(&mut row, &reason.into(), "hub");
            }
            State::None(why) => {
                row["result"] = json!(why.result());
                name(&mut row, why.code());
                row["message"] = json!(why.sentence());
            }
        }
        if let Some(fields) = row.as_object_mut() {
            fields.retain(|_, value| !value.is_null());
        }
        row
    }
}

fn result(run: &Run) -> &'static str {
    match (run.state, run.outcome) {
        (RunState::Running, _) => "working",
        (RunState::Refused, _) => "refused",
        (RunState::Failed, _) => "failed",
        (RunState::Done, Some(Outcome::Installed)) => "installed",
        (RunState::Done, Some(Outcome::AlreadyInstalled)) => "already_installed",
        (RunState::Done, Some(Outcome::Removed)) => "removed",
        (RunState::Done, Some(Outcome::NotInstalled)) => "not_installed",
        (RunState::Done, Some(Outcome::WouldRemove)) => "would_remove",
        (RunState::Done | RunState::Unknown, _) => "unknown",
    }
}

/// Says `code` as the hub's own errors do.
fn name(row: &mut Value, code: Code) {
    row["code"] = json!(code.word());
    row["retryable"] = json!(code.retryable());
}

fn explain(row: &mut Value, refusal: &Refusal, by: &str) {
    name(row, code(refusal.reason));
    row["by"] = json!(by);
    row["message"] = json!(refusal.message());
    row["missing_bytes"] = json!(refusal.missing_bytes);
    row["licence"] = json!(refusal.licence);
    row["devices"] = json!(refusal.devices);
}

impl Job {
    fn open(&self, at: Instant) -> bool {
        self.rows
            .iter()
            .any(|row| row.open() && !matches!(row.state_at(self, at), State::None(_)))
    }

    fn view(&self, at: Instant) -> Value {
        json!({
            "id": self.id,
            "origin": self.origin.word(),
            "action": self.action,
            "component": self.component.as_ref().map(Component::key),
            "name": self.component.as_ref().map(ToString::to_string),
            "started_at": self.at,
            "settled": !self.open(at),
            "hosts": self.rows.iter().map(|row| row.view(self, at)).collect::<Vec<_>>(),
        })
    }
}

/// What was asked of the Macs since the hub started, and what they last said of it.
#[derive(Default)]
pub(crate) struct Jobs(Mutex<Kept>);

#[derive(Default)]
struct Kept {
    jobs: VecDeque<Job>,
    said: booked::Said,
}

impl Kept {
    /// Makes room by forgetting the oldest of the same kind that ended. False when all still run.
    fn add(&mut self, job: Job) -> bool {
        let list = job.action == Action::List;
        let jobs = &mut self.jobs;
        let same = |job: &Job| (job.action == Action::List) == list;
        if jobs.iter().filter(|job| same(job)).count() >= if list { LISTS } else { JOBS } {
            let Some(ended) = jobs
                .iter()
                .position(|old| same(old) && !old.open(Instant::now()))
            else {
                return false;
            };
            jobs.remove(ended);
        }
        jobs.push_back(job);
        true
    }
}

impl Jobs {
    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update(&self, id: &str, mac: &str, change: impl FnOnce(&mut Row)) {
        if let Some(row) = self
            .lock()
            .jobs
            .iter_mut()
            .find(|job| job.id == id)
            .and_then(|job| job.rows.iter_mut().find(|row| row.mac == mac))
        {
            change(row);
        }
    }

    /// Notes the connection a request went out on, or that it did not go out. Called under the
    /// hosts' lock, so that the end of that connection always finds it noted.
    pub(crate) fn sent(&self, id: &str, mac: &str, sent: Option<u64>) {
        self.update(id, mac, |row| match sent {
            Some(_) => row.connection = sent,
            None => row.state = State::None(Why::NotConnected),
        });
    }

    /// Takes a Mac's checked report. A request it does not name stays as it was.
    pub(crate) fn report(&self, mac: &str, connection: u64, report: &Report) {
        for run in &report.runs {
            self.update(&run.id, mac, |row| {
                if matches!(row.state, State::Asked | State::Reported(_))
                    || matches!(row.state, State::None(why) if why.result() == "unknown")
                {
                    row.connection = Some(connection);
                    row.state = State::Reported(run.clone());
                }
            });
        }
        self.lock().said.hear(mac, connection, &report.runs);
    }

    pub(crate) fn listed(&self, mac: &str, answer: ListAnswer) {
        let id = answer.id.clone();
        self.update(&id, mac, |row| {
            if matches!(row.state, State::Asked) {
                row.state = State::Listed(answer);
            }
        });
    }

    /// The connection ended: what was still open on it has an unknown end.
    pub(crate) fn lost(&self, connection: u64) {
        for job in &mut self.lock().jobs {
            for row in &mut job.rows {
                if row.connection == Some(connection) && row.open() {
                    row.state = State::None(Why::ConnectionLost);
                }
            }
        }
    }

    pub(crate) fn view(&self, id: &str) -> Option<Value> {
        let kept = self.lock();
        (kept.jobs.iter())
            .find(|job| job.id == id)
            .map(|job| job.view(Instant::now()))
    }
}

/// Why a request was not taken at all: nothing was sent to any Mac.
#[derive(Debug)]
pub(crate) struct NotTaken {
    pub status: StatusCode,
    pub code: Code,
    pub message: String,
}

impl NotTaken {
    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            code: Code::BadRequest,
            message: message.into(),
        }
    }

    pub fn body(&self) -> Value {
        json!({"error": self.message, "code": self.code.word()})
    }
}

impl From<Reason> for NotTaken {
    fn from(reason: Reason) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            code: code(reason),
            message: reason.sentence().into(),
        }
    }
}

/// The chosen Macs of the fleet, each once: those `named`, or `all`.
pub(crate) fn chosen(
    shared: &Shared,
    named: &[String],
    all: bool,
) -> Result<Vec<(String, String)>, NotTaken> {
    let fleet = shared.enrolled_hosts();
    if all != named.is_empty() {
        return Err(NotTaken::invalid("Choose Macs by name, or all of them."));
    }
    if fleet.is_empty() {
        return Err(NotTaken::invalid("The fleet has no Macs."));
    }
    if all {
        return Ok(fleet);
    }
    let mut hosts: Vec<(String, String)> = Vec::new();
    for wanted in named {
        let Some(host) = fleet
            .iter()
            .find(|(id, _)| id == wanted)
            .or_else(|| fleet.iter().find(|(_, name)| name == wanted))
        else {
            return Err(NotTaken {
                status: StatusCode::NOT_FOUND,
                code: Code::NotFound,
                message: format!(
                    "The fleet has no Mac “{}”. Nothing was started.",
                    short(wanted)
                ),
            });
        };
        if !hosts.contains(host) {
            hosts.push(host.clone());
        }
    }
    Ok(hosts)
}

/// Text from a request as an error repeats it.
fn short(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(80).collect()
}

/// Starts what `ask` says on all chosen Macs at once and returns the request's first view.
/// `actor` is the administrator, or None for the owner of the state folder. The caller has
/// checked that they may.
pub(crate) fn begin(shared: &Shared, ask: &Ask, actor: Option<&str>) -> Result<Value, NotTaken> {
    let platform = match ask.platform.as_deref() {
        Some(word) => Some(
            Platform::parse(word)
                .ok_or_else(|| NotTaken::invalid("The platform is ios or android."))?,
        ),
        None => None,
    };
    let component = match (ask.action, platform, ask.version.as_deref()) {
        (Action::List, _, None) if ask.tag.is_none() => None,
        (Action::Install | Action::Remove, Some(platform), Some(version)) => {
            Some(Component::parse(platform, version, ask.tag.as_deref())?)
        }
        _ => {
            return Err(NotTaken::invalid(
                "Give a platform and a version to install or remove, and at most a platform to list.",
            ));
        }
    };
    if ask.dry_run && ask.action != Action::Remove {
        return Err(NotTaken::invalid("Only a removal has a dry run."));
    }
    if (ask.seconds.is_some() && ask.action != Action::Install)
        || ask.seconds.is_some_and(|s| !LIMIT_SECONDS.contains(&s))
    {
        return Err(NotTaken::invalid(
            "The time limit of an installation is 5 minutes to 6 hours.",
        ));
    }
    shared.refresh();
    let hosts = chosen(shared, &ask.hosts, ask.all_hosts)?;
    let limits = shared.limits();
    let refused = component.as_ref().and_then(|component| {
        let allowed = match component.platform() {
            Platform::Ios => limits.component_ios,
            Platform::Android => limits.component_android,
        };
        let off = limits.component_installs == Policy::Off
            || (ask.action == Action::Install && !allowed.allows(component));
        off.then_some(Reason::InstallsOff)
    });
    let supported = shared.component_hosts();
    let id = uuid::Uuid::new_v4().to_string();
    let seconds = ask.seconds.unwrap_or(DEFAULT_LIMIT_SECONDS);
    let request = Request {
        id: id.clone(),
        action: ask.action,
        // Written from the checked values, never passed through.
        platform: platform.map(|platform| platform.as_str().to_owned()),
        version: component.as_ref().map(Component::version),
        tag: component
            .as_ref()
            .and_then(Component::tag)
            .map(|tag| tag.as_str().to_owned()),
        origin: ADMINISTRATOR.to_owned(),
        seconds: (ask.action == Action::Install).then_some(seconds),
        dry_run: ask.dry_run,
    };
    let rows: Vec<Row> = hosts
        .iter()
        .map(|(mac, name)| Row {
            mac: mac.clone(),
            name: name.clone(),
            connection: None,
            state: match (supported.get(mac), refused) {
                (None, _) => State::None(Why::NotConnected),
                (Some(false), _) => State::None(Why::TooOld),
                (Some(true), Some(reason)) => State::Refused(reason),
                (Some(true), None) => State::Asked,
            },
        })
        .collect();
    let send_to: Vec<String> = rows
        .iter()
        .filter(|row| row.open())
        .map(|row| row.mac.clone())
        .collect();
    let job = Job {
        id: id.clone(),
        origin: Origin::Administrator,
        action: ask.action,
        component: component.clone(),
        at: now(),
        begun: Instant::now(),
        limit: Duration::from_secs(seconds),
        rows,
    };
    // Kept before anything is sent, so that no answer comes too early.
    if !shared.components.lock().add(job) {
        return Err(NotTaken {
            status: StatusCode::CONFLICT,
            code: Code::ComponentBusy,
            message: format!(
                "{JOBS} installations and removals, or {LISTS} lists, still run. Wait for one to end."
            ),
        });
    }
    if let Some(component) = component.filter(|_| !ask.dry_run) {
        shared.notices.events.record_detail(
            Event::ComponentRequested,
            None,
            Detail::default()
                .actor(actor)
                .device(&component.key())
                .reason(if ask.action == Action::Install {
                    "install"
                } else {
                    "remove"
                })
                .number(i64::try_from(hosts.len()).unwrap_or(i64::MAX)),
        );
    }
    for mac in &send_to {
        shared.send_component(mac, &request);
    }
    shared
        .components
        .view(&id)
        .ok_or_else(|| NotTaken::invalid("The request ended at once."))
}

/// Everything about components: the hub's settings, what each Mac allows and runs, and what was
/// asked since the hub started, newest first.
pub(crate) fn overview(shared: &Shared) -> Value {
    let limits = shared.limits();
    let reports: HashMap<String, Option<Report>> = shared.component_reports();
    let hosts: Vec<Value> = shared
        .enrolled_hosts()
        .into_iter()
        .map(|(id, name)| {
            let live = reports.get(&id);
            let report = live.and_then(Option::as_ref);
            json!({
                "id": id,
                "name": name,
                "connected": live.is_some(),
                // Null: too old, or not connected.
                "installs": report.map(|report| &report.policy),
                "accepts_android_licences": report.map(|report| report.licences),
                "running": report.map(|report| {
                    report.runs.iter().filter(|run| run.state == RunState::Running).collect::<Vec<_>>()
                }).unwrap_or_default(),
            })
        })
        .collect();
    let at = Instant::now();
    let requests: Vec<Value> = shared
        .components
        .lock()
        .jobs
        .iter()
        .rev()
        .filter(|job| job.action != Action::List)
        .map(|job| job.view(at))
        .collect();
    json!({
        "settings": {
            "installs": limits.component_installs.as_str(),
            "ios": limits.component_ios.to_string(),
            "android": limits.component_android.to_string(),
        },
        "hosts": hosts,
        "requests": requests,
    })
}
