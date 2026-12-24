//! Who holds a device and who waits for one, and ending that.
//!
//! A hold is ended the way it always ends: a booking like its own client's `cancel`, a direct
//! connection by closing it, a person's session like the page's **End session**. The Mac stops
//! what runs and cleans up before it offers the device again. A release only asks for that and
//! then watches: it says `released` when the Mac is known to be done, and never before.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Write};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use http::StatusCode;
use serde_json::{Value, json};
use tether_hub_link::administration::{CLEANING, REFUSED, RELEASED, UNREACHABLE};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::{Answer, By, ids_field, only_fields, refusal, text_field, unconfirmed, unreadable};
use crate::fleet::holders::OperatorEnd;
use crate::fleet::{Member, Shared};
use crate::http::BookingEnded;
use crate::journal::{Detail, Event};
use crate::status::{ago, plain, span, write_rows};

/// The most holds one request ends.
const MAX_ITEMS: usize = 500;
/// The most releases the hub remembers.
const MAX_JOBS: usize = 32;
/// How long it remembers one, in seconds.
const JOB_KEPT: i64 = 10 * 60;
/// How long the hub watches one hold's end. A Mac that has not said by then that it is done is
/// reported as still cleaning.
const SETTLE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(250);

/// How a hold is ended, and how its end is seen.
#[derive(Clone, Debug)]
enum Handle {
    /// The hash of its token, and its id.
    Booking((String, String)),
    Direct {
        token: String,
        id: String,
        operator: Arc<OperatorEnd>,
    },
    Person {
        /// The Mac's id for the session. An older Mac has none.
        session: Option<String>,
        since: i64,
    },
}

/// One hold, or one request that waits for a device.
#[derive(Clone, Debug)]
struct Hold {
    id: String,
    /// `booking`, `token`, `flow` or `person`.
    kind: &'static str,
    /// `held`, `waiting` or `ending`.
    state: &'static str,
    /// The Mac; None for a request that takes a device on any of several.
    host: Option<String>,
    host_name: Option<String>,
    device: Option<String>,
    device_name: Option<String>,
    token: Option<String>,
    person: Option<String>,
    /// The name of the token, or of the person.
    holder: Option<String>,
    run: Option<String>,
    booking: Option<String>,
    /// What the booking is for, in its owner's words, and the name its agent gave itself. Both
    /// are shown here and written nowhere.
    label: Option<String>,
    agent: Option<String>,
    since: i64,
    /// When it ends unless it is renewed.
    until: Option<i64>,
    handle: Handle,
}

impl Hold {
    fn json(&self) -> Value {
        json!({
            "id": self.id, "kind": self.kind, "state": self.state,
            "host": self.host, "host_name": self.host_name,
            "device": self.device, "device_name": self.device_name,
            "holder": self.holder, "token": self.token, "person": self.person,
            "run": self.run, "booking": self.booking,
            "label": self.label, "agent_label": self.agent,
            "since": self.since, "until": self.until,
        })
    }

    /// One line that tells it from the others, for the question before several are ended.
    fn line(&self) -> String {
        format!(
            "{}  {} on {}, {} {}",
            self.id,
            self.device_name.as_deref().unwrap_or("any device"),
            (self.host_name.as_deref().or(self.host.as_deref())).unwrap_or("any Mac"),
            if self.state == "waiting" {
                "waited for by"
            } else {
                "held by"
            },
            self.holder.as_deref().unwrap_or("someone"),
        )
    }
}

/// An id that stays the same as long as the hold does and says nothing about its token. It
/// begins with a letter, so that a command never takes it for an option.
fn hold_id(parts: &[&str]) -> String {
    let digest = crate::secrets::hash(&format!("tether-hub hold {}", parts.join("\n")));
    format!("h{}", &digest[..15])
}

/// Everything held and waited for through the hub, oldest first. Someone who paired at a Mac
/// itself is known to that Mac only.
fn all(shared: &Shared) -> Vec<Hold> {
    let fleet = shared.fleet();
    let tokens = fleet.team.token_owners();
    let people: HashMap<String, String> = (fleet.team.contributors().into_iter())
        .map(|(id, name)| (id.to_owned(), name.to_owned()))
        .collect();
    let members = fleet.team.member_ids();
    let label = |id: &str| {
        (fleet.hosts.iter())
            .find(|record| record.id == id)
            .map(|record| record.name.clone())
    };
    let now = crate::fleet::now();
    let mut holds = Vec::new();
    for listed in shared.bookings.listed() {
        let facts = listed.facts;
        holds.push(Hold {
            id: hold_id(&["booking", &listed.key.0, &listed.key.1]),
            kind: "booking",
            state: match (listed.ending, listed.held) {
                (true, _) => "ending",
                (false, Some(_)) => "held",
                (false, None) => "waiting",
            },
            host_name: label(&facts.host).or(facts.label),
            // One that waits for any of several devices has none yet.
            host: Some(facts.host).filter(|host| !host.is_empty()),
            device: Some(facts.device).filter(|device| !device.is_empty()),
            device_name: facts.name,
            holder: (facts.token.as_ref())
                .and_then(|id| tokens.get(id))
                .map(|(name, _)| name.clone()),
            token: facts.token,
            person: facts.member,
            run: facts.run,
            booking: Some(facts.booking),
            label: facts.purpose,
            agent: facts.agent,
            since: listed.held.unwrap_or(listed.created),
            until: (listed.left).map(|left| now + i64::try_from(left).unwrap_or(0)),
            handle: Handle::Booking(listed.key),
        });
    }
    let clock = Instant::now();
    for direct in shared.holders.connections() {
        let place = direct.operator.place();
        let owner = tokens.get(&direct.token);
        holds.push(Hold {
            id: hold_id(&["direct", &direct.token, &direct.id]),
            kind: if direct.flow { "flow" } else { "token" },
            state: match (direct.operator.is_asked(), place) {
                (true, _) => "ending",
                (false, Some(_)) => "held",
                (false, None) => "waiting",
            },
            host_name: place.and_then(|place| label(&place.host)),
            host: place.map(|place| place.host.clone()),
            device: place.map(|place| place.device.clone()),
            device_name: direct.name,
            holder: owner.map(|(name, _)| name.clone()),
            person: owner.map(|(_, person)| person.clone()),
            token: Some(direct.token.clone()),
            run: None,
            booking: None,
            label: None,
            agent: direct.agent,
            since: direct.since,
            until: place.and_then(|place| place.until).map(|until| {
                now + i64::try_from(until.saturating_duration_since(clock).as_secs()).unwrap_or(0)
            }),
            handle: Handle::Direct {
                token: direct.token,
                id: direct.id,
                operator: direct.operator,
            },
        });
    }
    for (facts, session, since, _) in shared.device_sessions.of_people() {
        let person = (facts.member.as_ref())
            .and_then(|id| members.get(id))
            .cloned();
        let begun = since.to_string();
        holds.push(Hold {
            id: hold_id(&[
                "person",
                &facts.host,
                &facts.device,
                session.as_deref().unwrap_or(&begun),
            ]),
            kind: "person",
            state: "held",
            host_name: label(&facts.host).or(facts.label),
            host: Some(facts.host),
            device: Some(facts.device),
            device_name: facts.name,
            holder: (person.as_ref()).and_then(|id| people.get(id)).cloned(),
            token: None,
            person,
            run: None,
            booking: None,
            label: None,
            agent: None,
            since,
            until: None,
            handle: Handle::Person { session, since },
        });
    }
    holds.sort_by(|a, b| (a.since, &a.id).cmp(&(b.since, &b.id)));
    holds
}

pub(super) fn list(shared: &Shared) -> Value {
    let holds: Vec<Value> = all(shared).iter().map(Hold::json).collect();
    json!({"holds": holds})
}

pub(super) fn write_list(list: &Value, now: i64, out: &mut impl Write) -> io::Result<()> {
    let holds = list["holds"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if holds.is_empty() {
        return writeln!(out, "Nobody holds a device or waits for one.");
    }
    let text = |value: &Value| value.as_str().unwrap_or("-").to_owned();
    let mut rows = vec![
        [
            "HOLD", "KIND", "STATE", "MAC", "DEVICE", "HOLDER", "SINCE", "ENDS IN", "RUN", "LABEL",
            "AGENT",
        ]
        .map(str::to_owned),
    ];
    for hold in holds {
        let until = hold["until"].as_i64().filter(|_| hold["state"] == "held");
        rows.push([
            text(&hold["id"]),
            text(&hold["kind"]),
            text(&hold["state"]),
            text(if hold["host_name"].is_string() {
                &hold["host_name"]
            } else {
                &hold["host"]
            }),
            text(&hold["device_name"]),
            text(&hold["holder"]),
            ago(hold["since"].as_i64(), now),
            until.map_or_else(|| "-".to_owned(), |until| span(until - now)),
            text(&hold["run"]),
            text(&hold["label"]),
            text(&hold["agent_label"]),
        ]);
    }
    write_rows(&rows, "", out)
}

// MARK: Releasing

/// One hold that is being ended.
#[derive(Debug)]
struct Item {
    hold: Value,
    result: &'static str,
    /// Why a Mac refused, in the hub's words.
    message: Option<&'static str>,
    settled: bool,
}

#[derive(Debug)]
struct Job {
    id: String,
    created: i64,
    items: Vec<Item>,
}

impl Job {
    fn settled(&self) -> bool {
        self.items.iter().all(|item| item.settled)
    }

    fn json(&self) -> Value {
        let items: Vec<Value> = (self.items.iter())
            .map(|item| {
                let mut hold = item.hold.clone();
                hold["result"] = item.result.into();
                hold["message"] = json!(item.message);
                hold
            })
            .collect();
        json!({"id": self.id, "settled": self.settled(), "items": items})
    }
}

/// The releases of the last minutes. Only in memory: after a restart nothing is held through the
/// hub, and `holds` shows what the Macs report.
#[derive(Debug, Default)]
pub(crate) struct Releases(Mutex<VecDeque<Job>>);

impl Releases {
    fn jobs(&self) -> MutexGuard<'_, VecDeque<Job>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn view(&self, id: &str) -> Option<Value> {
        self.jobs().iter().find(|job| job.id == id).map(Job::json)
    }

    /// Remembers a new release, unless too many still run.
    fn begin(&self, holds: &[Hold], now: i64) -> Option<String> {
        let mut jobs = self.jobs();
        jobs.retain(|job| !job.settled() || now - job.created < JOB_KEPT);
        while jobs.len() >= MAX_JOBS {
            let old = jobs.iter().position(Job::settled)?;
            jobs.remove(old);
        }
        let id = crate::secrets::random_secret()[..22].to_owned();
        jobs.push_back(Job {
            id: id.clone(),
            created: now,
            items: (holds.iter())
                .map(|hold| Item {
                    hold: hold.json(),
                    result: CLEANING,
                    message: None,
                    settled: false,
                })
                .collect(),
        });
        Some(id)
    }

    fn settle(&self, id: &str, index: usize, end: End) {
        let mut jobs = self.jobs();
        let item =
            (jobs.iter_mut().find(|job| job.id == id)).and_then(|job| job.items.get_mut(index));
        if let Some(item) = item {
            item.result = end.result;
            item.message = end.message;
            item.settled = true;
        }
    }
}

/// How the end of one hold came out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct End {
    result: &'static str,
    message: Option<&'static str>,
}

impl From<&'static str> for End {
    fn from(result: &'static str) -> Self {
        Self {
            result,
            message: None,
        }
    }
}

/// What was asked to be released, in words for the refusals.
enum Choice<'a> {
    Holds(Vec<&'a str>),
    Token(&'a str),
    Run(&'a str),
    Host(&'a str),
    All,
}

fn choice(body: &Value) -> Result<Choice<'_>, Answer> {
    only_fields(
        body,
        &["holds", "token", "run", "host", "all", "yes", "reason"],
    )?;
    let mut choices = Vec::new();
    choices.extend(ids_field(body, "holds")?.map(Choice::Holds));
    choices.extend(text_field(body, "token")?.map(Choice::Token));
    choices.extend(text_field(body, "run")?.map(Choice::Run));
    choices.extend(text_field(body, "host")?.map(Choice::Host));
    match &body["all"] {
        Value::Null | Value::Bool(false) => {}
        Value::Bool(true) => choices.push(Choice::All),
        _ => return Err(unreadable()),
    }
    match choices.pop() {
        Some(choice) if choices.is_empty() => Ok(choice),
        _ => Err(refusal(
            StatusCode::BAD_REQUEST,
            "Name what to release in one way: holds, token, run, host or all.",
        )),
    }
}

/// The holds that were chosen.
fn chosen(shared: &Shared, choice: &Choice<'_>) -> Result<Vec<Hold>, Answer> {
    let mut holds = all(shared);
    match choice {
        Choice::All => {}
        Choice::Token(token) => holds.retain(|hold| hold.token.as_deref() == Some(*token)),
        Choice::Run(run) => holds.retain(|hold| hold.run.as_deref() == Some(*run)),
        Choice::Host(wanted) => {
            let host = super::hosts::find(shared, wanted)
                .ok_or_else(|| refusal(StatusCode::NOT_FOUND, super::hosts::UNKNOWN))?;
            holds.retain(|hold| hold.host.as_deref() == Some(host.id.as_str()));
        }
        Choice::Holds(ids) => {
            holds.retain(|hold| ids.contains(&hold.id.as_str()));
            if (ids.iter()).any(|id| !holds.iter().any(|hold| hold.id == **id)) {
                return Err(refusal(
                    StatusCode::NOT_FOUND,
                    "Nothing was released: one of these holds is unknown, or ended a moment ago. Look at holds again.",
                ));
            }
        }
    }
    Ok(holds)
}

/// Ends the chosen holds and answers at once. How each came out is read with the release's id.
pub(super) fn release(shared: &Arc<Shared>, by: &By, body: &Value, text: bool) -> Answer {
    let (holds, reason) = match wanted(shared, body) {
        Ok(wanted) => wanted,
        Err(refused) => return refused,
    };
    let now = crate::fleet::now();
    let Some(id) = shared.releases.begin(&holds, now) else {
        return refusal(
            StatusCode::TOO_MANY_REQUESTS,
            "The hub still works on earlier releases. Try again in a minute.",
        );
    };
    for (index, hold) in holds.into_iter().enumerate() {
        // Bookings and connections are told now, while the authority just checked stands. A
        // person's session takes a request to the Mac, whose task checks once more.
        let asked = match &hold.handle {
            Handle::Booking(key) => shared.bookings.end(shared, key, reason.as_deref()),
            Handle::Direct { operator, .. } => {
                let first = !operator.is_asked();
                operator.ask(reason.as_deref());
                first
            }
            Handle::Person { .. } => false,
        };
        if asked {
            record(shared, by, &hold, reason.as_deref());
        }
        let (shared, by, id, reason) = (shared.clone(), by.clone(), id.clone(), reason.clone());
        tokio::spawn(async move {
            let until = Instant::now() + SETTLE;
            let end = tokio::select! {
                () = shared.shutdown.cancelled() => return,
                end = tokio::time::timeout_at(until, watch(&shared, &by, &hold, reason.as_deref())) => {
                    end.unwrap_or_else(|_| still(&shared, hold.host.as_deref()).into())
                }
            };
            shared.releases.settle(&id, index, end);
        });
    }
    let mut view = shared.releases.view(&id).unwrap_or_default();
    if text {
        let mut out = Vec::new();
        let _ = write_release(&view, &mut out);
        view["text"] = String::from_utf8_lossy(&out).into();
    }
    (StatusCode::ACCEPTED, view)
}

/// Reads the request: which holds, and the reason for their holders.
fn wanted(shared: &Shared, body: &Value) -> Result<(Vec<Hold>, Option<String>), Answer> {
    let choice = choice(body)?;
    let reason = match text_field(body, "reason")? {
        Some(text) => tether_hub_link::administration::reason(text)
            .map_err(|sentence| refusal(StatusCode::BAD_REQUEST, &sentence))?,
        None => None,
    };
    let holds = chosen(shared, &choice)?;
    if holds.len() > MAX_ITEMS {
        return Err(refusal(
            StatusCode::BAD_REQUEST,
            &format!(
                "{} holds match, and one request ends at most {MAX_ITEMS}. Release them Mac by Mac.",
                holds.len()
            ),
        ));
    }
    if holds.len() > 1 && body["yes"] != true {
        return Err(unconfirmed(
            format!(
                "{} holds match. Nothing was released; confirm with yes to end them all.",
                holds.len()
            ),
            holds.iter().map(Hold::line).collect(),
        ));
    }
    Ok((holds, reason))
}

fn record(shared: &Shared, by: &By, hold: &Hold, reason: Option<&str>) {
    let mut detail = match &hold.host {
        Some(host) => Detail::mac(host, hold.host_name.as_deref()),
        None => Detail::default(),
    };
    detail.booking.clone_from(&hold.booking);
    detail.device.clone_from(&hold.device);
    detail.reason = reason.map(str::to_owned);
    shared
        .notices
        .events
        .record_detail(Event::AdminHoldReleased, None, detail.actor(by.actor()));
}

/// What is known of a Mac that has not confirmed: it still cleans up, or it is away.
fn still(shared: &Shared, host: Option<&str>) -> &'static str {
    match host {
        Some(host) if !shared.connected_hosts().iter().any(|id| id == host) => UNREACHABLE,
        _ => CLEANING,
    }
}

async fn watch(shared: &Arc<Shared>, by: &By, hold: &Hold, reason: Option<&str>) -> End {
    match &hold.handle {
        Handle::Booking(key) => loop {
            match shared.bookings.ended(key) {
                // The Mac confirmed, or was never asked for the device.
                BookingEnded::With(Some("done") | None) => return RELEASED.into(),
                BookingEnded::With(Some("unconfirmed")) => {
                    return still(shared, hold.host.as_deref()).into();
                }
                BookingEnded::With(Some(_)) | BookingEnded::Not => {}
            }
            tokio::time::sleep(POLL).await;
        },
        Handle::Direct {
            token,
            id,
            operator,
        } => {
            while shared.holders.connected(token, id) {
                tokio::time::sleep(POLL).await;
            }
            let Some(place) = operator.place() else {
                return RELEASED.into();
            };
            let Some(connection) = place.release.connection.get().copied() else {
                return RELEASED.into();
            };
            if place
                .release
                .confirmed
                .load(std::sync::atomic::Ordering::Acquire)
            {
                return RELEASED.into();
            }
            let device = (place.host.as_str(), place.device.as_str());
            let held = place.release.hold.get().cloned();
            match crate::http::watch_release(shared, device, connection, held).await {
                "done" => RELEASED.into(),
                _ => still(shared, Some(&place.host)).into(),
            }
        }
        Handle::Person { session, since } => {
            end_person(shared, by, hold, session.as_deref(), *since, reason).await
        }
    }
}

async fn end_person(
    shared: &Arc<Shared>,
    by: &By,
    hold: &Hold,
    session: Option<&str>,
    since: i64,
    reason: Option<&str>,
) -> End {
    let (Some(host), Some(device)) = (&hold.host, &hold.device) else {
        return RELEASED.into();
    };
    // None once the session is over; else whether its Mac is away.
    let away = || {
        (shared.device_sessions.of_people().into_iter())
            .find(|(facts, id, began, _)| {
                facts.host == *host
                    && facts.device == *device
                    && match session {
                        Some(session) => id.as_deref() == Some(session),
                        None => *began == since,
                    }
            })
            .map(|(_, _, _, away)| away)
    };
    match away() {
        None => return RELEASED.into(),
        Some(true) => return UNREACHABLE.into(),
        Some(false) => {}
    }
    let refused = |message| End {
        result: REFUSED,
        message: Some(message),
    };
    // Whoever lost the right since the request came ends nothing more.
    if !by.allowed(shared) {
        return refused("The administrator who asked is one no longer.");
    }
    if session.is_none() {
        return refused("This Mac runs an older Tether; end the session on the device's page.");
    }
    let asker = match by {
        By::Person(member) => member.clone(),
        By::Local | By::Token { .. } => Member {
            key: String::new(),
            id: "administrator".into(),
            name: "An administrator".into(),
            cancel: CancellationToken::new(),
        },
    };
    let asked = shared
        .change_session(host, &asker, device, session, true, None)
        .await;
    if asked.is_ok() {
        record(shared, by, hold, reason);
    }
    // The Mac's word is its list of devices: the session is over when it is gone from there. Right
    // after a refusal the list can also show that it ended by itself.
    let until = asked
        .is_err()
        .then(|| Instant::now() + Duration::from_secs(2));
    loop {
        match away() {
            None => return RELEASED.into(),
            Some(true) => return UNREACHABLE.into(),
            Some(false) if until.is_some_and(|until| Instant::now() >= until) => {
                return refused(
                    "The Mac did not end this session. Open the device to end it there.",
                );
            }
            Some(false) => {}
        }
        tokio::time::sleep(POLL).await;
    }
}

pub(super) fn write_release(job: &Value, out: &mut Vec<u8>) -> io::Result<()> {
    let items = job["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if items.is_empty() {
        return writeln!(out, "Nothing to release: no hold matches.");
    }
    for item in items {
        let text = |name: &str| item[name].as_str().map(plain);
        let device = text("device_name").unwrap_or_else(|| "A device".into());
        let mac = text("host_name").or_else(|| text("host"));
        let place = mac.map_or(device.clone(), |mac| format!("{device} on {mac}"));
        let result = item["result"].as_str().unwrap_or("?");
        let more = match result {
            _ if item["message"].is_string() => text("message").unwrap_or_default(),
            RELEASED if item["state"] == "waiting" => "The request no longer waits.".into(),
            RELEASED => String::new(),
            CLEANING => {
                "The hold is over; the Mac has not said yet that the device is clean.".into()
            }
            UNREACHABLE => {
                "The Mac is away. It keeps the device closed by its own rules until it is back."
                    .into()
            }
            _ => String::new(),
        };
        writeln!(out, "{}", format!("{place}: {result}. {more}").trim_end())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hold(id: &str) -> Hold {
        Hold {
            id: id.into(),
            kind: "booking",
            state: "held",
            host: Some("studio-mac".into()),
            host_name: Some("Studio Mac".into()),
            device: Some("d1".into()),
            device_name: Some("Test iPhone".into()),
            token: Some("t1".into()),
            person: None,
            holder: Some("Night build".into()),
            run: Some("run-1".into()),
            booking: Some("b1".into()),
            label: Some("Checkout smoke".into()),
            agent: None,
            since: 100,
            until: Some(400),
            handle: Handle::Booking(("hash".into(), "b1".into())),
        }
    }

    #[test]
    fn a_hold_is_named_the_same_until_it_ends_and_never_like_an_option() {
        let first = hold_id(&["booking", "hash", "b1"]);
        assert_eq!(first, hold_id(&["booking", "hash", "b1"]));
        assert_ne!(first, hold_id(&["booking", "hash", "b2"]));
        assert_eq!(first.len(), 16);
        assert!(first.starts_with('h'));
        assert!(!first.contains("hash"));
    }

    #[test]
    fn the_hub_remembers_a_bounded_number_of_releases() {
        let releases = Releases::default();
        let ids: Vec<String> = (0..MAX_JOBS)
            .map(|_| releases.begin(&[hold("h1")], 1_000).unwrap())
            .collect();
        assert!(
            releases.begin(&[hold("h1")], 1_000).is_none(),
            "none that still runs is forgotten"
        );
        releases.settle(&ids[3], 0, RELEASED.into());
        let next = releases.begin(&[hold("h1")], 1_000).unwrap();
        assert!(releases.view(&ids[3]).is_none());
        assert_eq!(releases.view(&next).unwrap()["settled"], false);
        assert_eq!(releases.jobs().len(), MAX_JOBS);
        for id in &ids {
            releases.settle(id, 0, RELEASED.into());
        }
        releases.settle(&next, 0, UNREACHABLE.into());
        // Old ones go by themselves.
        let last = releases.begin(&[], 1_000 + JOB_KEPT).unwrap();
        assert_eq!(releases.jobs().len(), 1);
        assert_eq!(
            releases.view(&last).unwrap()["settled"],
            true,
            "nothing to end is settled at once"
        );
    }

    #[test]
    fn says_how_each_device_came_out() {
        let releases = Releases::default();
        let mut waiting = hold("h2");
        waiting.state = "waiting";
        let id = releases
            .begin(
                &[hold("h1"), waiting, hold("h3"), hold("h4"), hold("h5")],
                0,
            )
            .unwrap();
        releases.settle(&id, 0, RELEASED.into());
        releases.settle(&id, 1, RELEASED.into());
        releases.settle(&id, 3, UNREACHABLE.into());
        let refused = End {
            result: REFUSED,
            message: Some("The Mac did not end this session."),
        };
        releases.settle(&id, 4, refused);
        let mut out = Vec::new();
        let view = releases.view(&id).unwrap();
        assert_eq!(view["settled"], false);
        write_release(&view, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "\
Test iPhone on Studio Mac: released.
Test iPhone on Studio Mac: released. The request no longer waits.
Test iPhone on Studio Mac: cleaning. The hold is over; the Mac has not said yet that the device is clean.
Test iPhone on Studio Mac: unreachable. The Mac is away. It keeps the device closed by its own rules until it is back.
Test iPhone on Studio Mac: refused. The Mac did not end this session.
"
        );
    }

    #[test]
    fn a_release_is_asked_for_in_exactly_one_way() {
        for body in [
            json!({}),
            json!({"all": false}),
            json!({"all": true, "run": "r"}),
            json!({"holds": []}),
            json!({"holds": ["h1", 2]}),
            json!({"token": ""}),
            json!({"all": "yes"}),
            // Left unread, a misspelled filter would end more than was meant.
            json!({"all": true, "hosts": "studio-mac"}),
        ] {
            assert!(choice(&body).is_err(), "{body}");
        }
        assert!(matches!(
            choice(&json!({"run": "r", "yes": true, "reason": "Needed"})),
            Ok(Choice::Run("r"))
        ));
    }

    #[test]
    fn lists_holds_without_anything_a_name_could_do_to_the_terminal() {
        let mut odd = hold("h1");
        odd.device_name = Some("Bad\u{1b}[2J".into());
        odd.agent = Some("Agent\u{7} 1".into());
        let list = json!({"holds": [odd.json()]});
        let mut out = Vec::new();
        write_list(&list, 160, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            text,
            "\
HOLD  KIND     STATE  MAC         DEVICE   HOLDER       SINCE      ENDS IN  RUN    LABEL           AGENT
h1    booking  held   Studio Mac  Bad?[2J  Night build  1 min ago  4 min    run-1  Checkout smoke  Agent? 1
"
        );
        assert!(
            !list.to_string().contains("hash"),
            "the token's hash stays here"
        );
    }
}
