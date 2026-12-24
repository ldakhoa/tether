//! `GET /api/v1/bookings/{id}/events`: what happens to a booking, as server-sent events. Every
//! event has a number, and a listener that lost its connection goes on after the last one it saw.
//! Nothing here keeps a booking alive or changes it.
//!
//! `GET /api/v1/bookings/events`: the same events of every booking of the token, in the order
//! they happened, each with the booking's ID.
use super::super::super::listening::{self, Listening, QUIET_TICKS, Sender};
use super::*;
use bytes::Bytes;
use http::HeaderMap;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

/// The events kept of a booking, and of one that ended more than [`HEARD`] ago.
const KEPT: usize = 16;
const KEPT_ENDED: usize = 4;
/// A listener looks once a second. A booking that is granted and over within that second still tells
/// it everything.
const HEARD: Duration = Duration::from_secs(60);
/// The most listeners with one token, of one account and of the hub.
const PER_TOKEN: usize = 8;
const PER_ACCOUNT: usize = 32;
const IN_ALL: usize = 256;
/// How long before its end a hold is announced to end.
const SOON_SECONDS: i64 = 60;
/// A device that ran has to be stopped for so long before it is reported.
const STOPPED: Duration = Duration::from_secs(15);
const UNHEALTHY: &str = "device_unhealthy";
const RECOVERED: &str = "device_recovered";
/// The most events of all bookings sent at once; the rest follows at once.
const AT_ONCE: usize = 256;

/// The order of the events of all bookings, since the hub started.
pub(super) struct Order {
    /// Names this run of the hub: the numbers begin again with the next.
    stream: String,
    last: AtomicU64,
}

impl Default for Order {
    fn default() -> Self {
        Self {
            stream: secrets::random_secret()[..16].to_owned(),
            last: AtomicU64::new(0),
        }
    }
}

impl Order {
    fn next(&self) -> u64 {
        self.last.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn last(&self) -> u64 {
        self.last.load(Ordering::Relaxed)
    }

    /// The number in `id`: an error when it is no ID of such an event, None when it is one of
    /// an earlier run of the hub.
    fn read(&self, id: &str) -> Result<Option<u64>, ()> {
        let (stream, number) = id.split_once(':').ok_or(())?;
        let number = event_number(number).ok_or(())?;
        if !crate::journal::valid_stream(stream) {
            return Err(());
        }
        Ok((stream == self.stream && number <= self.last()).then_some(number))
    }
}

struct Event {
    id: u64,
    /// Its place among the events of all bookings.
    order: u64,
    name: &'static str,
    data: String,
    /// The event whose end this one tells, by its two numbers.
    ends: Option<Trouble>,
}

/// A `device_unhealthy`: its number in the booking, and its place among all events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Trouble {
    id: u64,
    order: u64,
}

/// The events of a booking, numbered from 1, and what they told so far.
#[derive(Default)]
pub(super) struct Log {
    count: u64,
    kept: VecDeque<Event>,
    status: &'static str,
    code: Option<Code>,
    position: Option<usize>,
    /// How far a device made for the booking was.
    stage: Option<&'static str>,
    /// The end that was announced; a renewed hold has another.
    warned: Option<i64>,
    ran: bool,
    stopped: Option<Instant>,
    /// What was told of the device and is not over.
    unhealthy: Option<Trouble>,
    released: bool,
    ended: Option<Instant>,
}

impl Log {
    fn push(&mut self, name: &'static str, data: String, order: u64) {
        self.count += 1;
        let ends = match name {
            UNHEALTHY => {
                self.unhealthy = Some(Trouble {
                    id: self.count,
                    order,
                });
                None
            }
            RECOVERED => self.unhealthy.take(),
            _ => None,
        };
        self.kept.push_back(Event {
            id: self.count,
            order,
            name,
            data,
            ends,
        });
        self.keep(KEPT);
    }

    fn keep(&mut self, most: usize) {
        let old = self.kept.len().saturating_sub(most);
        self.kept.drain(..old);
    }

    /// Leaves a booking that ended a while before `at` its last events only.
    pub(super) fn thin_out(&mut self, at: Instant) {
        if (self.ended).is_some_and(|ended| at.saturating_duration_since(ended) >= HEARD) {
            self.keep(KEPT_ENDED);
        }
    }

    /// Whether the listener that `heard` of some events may hear `event`: the end of a trouble is
    /// nothing to one that never heard of the trouble and no longer can.
    fn makes_sense(&self, event: &Event, heard: impl Fn(Trouble) -> bool) -> bool {
        event.ends.is_none_or(|trouble| {
            heard(trouble) || (self.kept.front()).is_some_and(|oldest| oldest.id <= trouble.id)
        })
    }

    /// The events after number `last`, as they go over the wire, and the number of the newest.
    fn after(&self, last: u64) -> (String, u64) {
        let mut text = String::new();
        let news = self.kept.iter().filter(|event| {
            event.id > last && self.makes_sense(event, |trouble| trouble.id <= last)
        });
        for event in news {
            text.push_str(&format!(
                "id: {}\nevent: {}\ndata: {}\n\n",
                event.id, event.name, event.data
            ));
        }
        (text, self.count.max(last))
    }
}

impl Entry {
    /// Compares the booking with what its events told so far, and adds what is new.
    pub(super) fn note(&mut self, shared: &Shared) {
        let position = self.position(shared);
        let code = self.code.or_else(|| self.waits_for(shared));
        let expires = (self.lifetime.as_ref())
            .filter(|_| self.status == "attached")
            .map(|life| life.unix_start + life.seconds() as i64);
        let stage = self.preparing.as_ref().map(preparing::Preparing::stage);
        let mut news = Vec::new();
        if self.status != self.log.status {
            news.push(if self.status == "reserved" {
                "granted"
            } else {
                "status"
            });
        } else if self.status == "pending"
            && (position != self.log.position || code != self.log.code)
        {
            news.push("position");
        } else if self.status == "preparing" && stage != self.log.stage {
            news.push("status");
        }
        if let Some(end) = expires
            && end - now() <= SOON_SECONDS
            && self.log.warned != Some(end)
        {
            self.log.warned = Some(end);
            news.push("expires_soon");
        }
        if expires.is_some()
            && let Some(device) = shared.device_now(&self.host, &self.device)
        {
            if device.runs {
                self.log.ran = true;
                if self.log.unhealthy.is_some() {
                    news.push(RECOVERED);
                }
            }
            if device.stopped && self.log.ran {
                let since = *self.log.stopped.get_or_insert_with(Instant::now);
                if since.elapsed() >= STOPPED && self.log.unhealthy.is_none() {
                    news.push(UNHEALTHY);
                }
            } else {
                self.log.stopped = None;
            }
        }
        if !self.log.released && self.settled() && self.released.is_some() {
            self.log.released = true;
            news.push("released");
        }
        self.log.status = self.status;
        self.log.code = code;
        self.log.position = position;
        self.log.stage = stage;
        if self.finished {
            self.log.ended.get_or_insert_with(Instant::now);
        }
        if news.is_empty() {
            return;
        }
        let (session, revision) = self.names().unzip();
        let mut data = json!({
            "at": now(), "status": self.status, "code": code.map(Code::word),
            "queuePosition": position, "sessionId": session, "revision": revision,
            "device": self.about, "attachBy": self.attach_by,
            "expiresAt": expires, "release": self.released.map(|(state, _)| state),
        });
        if let Some(preparing) = &self.preparing {
            data["creation"] = preparing.shown();
        }
        let data = data.to_string();
        for name in news {
            let order = shared.bookings.order.next();
            self.log.push(name, data.clone(), order);
        }
    }

    /// Whether nothing more can happen to the booking.
    fn settled(&self) -> bool {
        self.finished && self.released.is_none_or(|(state, _)| state != "pending")
    }
}

fn event_number(text: &str) -> Option<u64> {
    (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| text.parse().ok())?
}

/// The number in `Last-Event-ID`: 0 without one, None when it is none of ours.
fn last_seen(headers: &HeaderMap) -> Option<u64> {
    listening::last_event(headers)
        .ok()?
        .map_or(Some(0), event_number)
}

/// Whose listeners a new one counts among, and how many each may have. Guests count apart from the
/// booking's owner, who hears of it however many guests listen.
fn places(token: &str, account: &str, guest: bool) -> [(String, usize); 2] {
    let who = if guest { "guest" } else { "owner" };
    [
        (format!("{who} token {token}"), PER_TOKEN),
        (format!("{who} account {account}"), PER_ACCOUNT),
    ]
}

fn too_many(shared: &Shared) -> Response<Body> {
    error(
        shared,
        StatusCode::TOO_MANY_REQUESTS,
        "Too many listeners. Close one, or read the booking instead.",
    )
}

pub(super) fn follow(
    shared: &Arc<Shared>,
    key: Key,
    guest: Option<Guest>,
    headers: &HeaderMap,
) -> Response<Body> {
    let last = last_seen(headers);
    let account = {
        let mut entries = (shared.bookings.live)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(entry) = entries.get_mut(&key) else {
            return no_such_booking(shared);
        };
        entry.note(shared);
        let Some(last) = last.filter(|last| *last <= entry.log.count) else {
            return error(
                shared,
                StatusCode::BAD_REQUEST,
                "Last-Event-ID names no event of this booking.",
            );
        };
        // Told a listener that comes back that there is nothing to come back for.
        if entry.settled() && last == entry.log.count {
            let mut response = Response::new(super::super::super::full(Bytes::new()));
            *response.status_mut() = StatusCode::NO_CONTENT;
            return super::super::super::secure(shared, response);
        }
        entry.principal.clone()
    };
    let places = places(&key.0, &account, guest.is_some());
    let Some(listening) = shared.bookings.listeners.admit(&places, IN_ALL) else {
        return too_many(shared);
    };
    let (sender, response) = listening::open(shared);
    let shared = shared.clone();
    tokio::spawn(tell(
        shared,
        listening,
        key,
        guest,
        last.unwrap_or(0),
        sender,
    ));
    response
}

/// Sends a listener its events until the booking is over, the listener leaves or does not read,
/// or the token may not see the booking any more.
async fn tell(
    shared: Arc<Shared>,
    _listening: Listening,
    key: Key,
    guest: Option<Guest>,
    mut last: u64,
    sender: Sender,
) {
    let mut quiet = 0;
    loop {
        if !shared.allows_device_agent(&key.0) {
            return;
        }
        let (mut text, over) = {
            let mut entries = (shared.bookings.live)
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let Some(entry) = entries.get_mut(&key) else {
                return;
            };
            if guest
                .as_ref()
                .is_some_and(|guest| !handover::stands(entry, guest))
            {
                return;
            }
            entry.note(&shared);
            let (text, newest) = entry.log.after(last);
            last = newest;
            (text, entry.settled())
        };
        quiet += 1;
        if text.is_empty() && quiet >= QUIET_TICKS {
            text.push_str(":\n\n");
        }
        if !text.is_empty() {
            quiet = 0;
            if !sender.send(text).await {
                return;
            }
        }
        if over || !sender.tick().await {
            return;
        }
    }
}

/// Follows every booking of token `hash`, those it makes later included.
pub(super) fn follow_all(
    shared: &Arc<Shared>,
    hash: String,
    headers: &HeaderMap,
) -> Response<Body> {
    let last = match listening::last_event(headers) {
        Ok(None) => Ok(None),
        Ok(Some(id)) => match shared.bookings.order.read(id) {
            Ok(Some(number)) => Ok(Some(number)),
            Ok(None) => {
                return error(
                    shared,
                    StatusCode::GONE,
                    "The hub has restarted since this event. Listen again without Last-Event-ID.",
                );
            }
            Err(()) => Err(()),
        },
        Err(()) => Err(()),
    };
    let Ok(last) = last else {
        return error(
            shared,
            StatusCode::BAD_REQUEST,
            "Last-Event-ID names no event of this hub.",
        );
    };
    // A token that ended meanwhile hears nothing: `tell_all` asks for it before every look.
    let account = shared.device_principal(&hash).unwrap_or_default();
    let places = places(&hash, &account, false);
    let Some(listening) = shared.bookings.listeners.admit(&places, IN_ALL) else {
        return too_many(shared);
    };
    let (sender, response) = listening::open(shared);
    tokio::spawn(tell_all(shared.clone(), listening, hash, last, sender));
    response
}

/// The events of token `hash` after number `last`, as they go over the wire, the number to go on
/// after, and whether more wait. Without a number they begin with what is kept of the bookings
/// that go on.
fn all_after(shared: &Shared, hash: &str, last: Option<u64>) -> (String, u64, bool) {
    let mut entries = (shared.bookings.live)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut own: Vec<(&String, &Entry)> = Vec::new();
    for ((owner, id), entry) in entries.iter_mut() {
        if owner != hash {
            continue;
        }
        if !entry.finished || entry.released.is_some() && !entry.log.released {
            entry.note(shared);
        }
        if last.is_some() || !entry.settled() {
            own.push((id, &*entry));
        }
    }
    let after = last.unwrap_or(0);
    let mut news: Vec<_> = own
        .iter()
        .flat_map(|(id, entry)| (entry.log.kept.iter()).map(move |event| (event, *id, *entry)))
        .filter(|(event, _, entry)| {
            event.order > after && (entry.log).makes_sense(event, |trouble| trouble.order <= after)
        })
        .collect();
    news.sort_unstable_by_key(|(event, ..)| event.order);
    let more = news.len() > AT_ONCE;
    news.truncate(AT_ONCE);
    let mut text = String::new();
    for (event, id, entry) in &news {
        // Every event's data is an object with fields: these two go in front of them.
        text.push_str(&format!(
            "id: {}:{}\nevent: {}\ndata: {{\"requestId\":{},\"runId\":{},{}\n\n",
            shared.bookings.order.stream,
            event.order,
            event.name,
            json!(id),
            json!(entry.selection.run_id),
            &event.data[1..],
        ));
    }
    let newest = match news.last() {
        Some((event, ..)) if more => event.order,
        // Every event is numbered under the lock held here, so none is on its way.
        _ => shared.bookings.order.last(),
    };
    (text, newest, more)
}

/// Sends a listener the events of all bookings of token `hash` until it leaves or does not read,
/// or the token ends.
async fn tell_all(
    shared: Arc<Shared>,
    _listening: Listening,
    hash: String,
    mut last: Option<u64>,
    sender: Sender,
) {
    // The first look says something in any case, so that a listener knows that it is heard.
    let mut quiet = QUIET_TICKS;
    loop {
        if !shared.allows_device_agent(&hash) {
            return;
        }
        let (mut text, newest, more) = all_after(&shared, &hash, last);
        last = Some(newest);
        quiet += 1;
        if text.is_empty() && quiet >= QUIET_TICKS {
            text.push_str(":\n\n");
        }
        if !text.is_empty() {
            quiet = 0;
            if !sender.send(text).await {
                return;
            }
        }
        if !more && !sender.tick().await {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listener_goes_on_after_the_last_event_it_saw() {
        let mut log = Log::default();
        for _ in 0..3 {
            log.push("position", "{}".into(), 0);
        }
        let (all, newest) = log.after(0);
        assert_eq!((all.matches("event: position").count(), newest), (3, 3));
        let (rest, newest) = log.after(2);
        assert_eq!(rest, "id: 3\nevent: position\ndata: {}\n\n");
        assert_eq!(newest, 3);
        assert_eq!(log.after(3), (String::new(), 3));
    }

    #[test]
    fn a_booking_keeps_its_newest_events_only() {
        let mut log = Log::default();
        for _ in 0..100 {
            log.push("position", "{}".into(), 0);
        }
        assert_eq!(log.kept.len(), KEPT);
        assert_eq!(log.kept.back().map(|event| event.id), Some(100));
        // Whoever listens hears the end before the rest of it goes.
        let ended = Instant::now();
        log.ended = Some(ended);
        log.push("status", "{}".into(), 0);
        log.thin_out(ended + HEARD / 2);
        assert_eq!(log.kept.len(), KEPT);
        log.thin_out(ended + HEARD);
        assert_eq!(log.kept.len(), KEPT_ENDED);
        assert_eq!(log.kept.front().map(|event| event.id), Some(98));
    }

    #[test]
    fn the_end_of_a_trouble_is_told_only_to_whoever_can_know_of_the_trouble() {
        let mut log = Log::default();
        log.push("granted", "{}".into(), 10);
        log.push(UNHEALTHY, "{}".into(), 11);
        log.push(RECOVERED, "{}".into(), 12);
        assert_eq!(log.unhealthy, None, "the next one is told again");
        let hears = |log: &Log, last| log.after(last).0.contains("event: device_recovered");
        assert!(hears(&log, 0), "with the trouble before it");
        assert!(hears(&log, 2), "after the trouble");
        assert!(!hears(&log, 3), "once");
        // The trouble is no longer kept: only one that heard of it hears the end.
        for order in 13..=12 + KEPT as u64 - 1 {
            log.push("expires_soon", "{}".into(), order);
        }
        assert_eq!(log.kept.front().map(|event| event.name), Some(RECOVERED));
        assert!(!hears(&log, 0) && !hears(&log, 1));
        assert!(hears(&log, 2));
        let end = log.kept.front().unwrap();
        assert!(log.makes_sense(end, |trouble| trouble.order <= 11));
        assert!(!log.makes_sense(end, |trouble| trouble.order <= 10));
    }

    #[test]
    fn one_account_leaves_listeners_for_the_others_and_a_guest_for_the_owner() {
        let listeners = listening::Listeners::default();
        let join = |account: &str, token: usize, guest| {
            let places = places(&format!("{account} {token}"), account, guest);
            listeners.admit(&places, IN_ALL)
        };
        // One token, then every token of the account.
        let mut open: Vec<_> = (0..PER_TOKEN)
            .map(|_| join("first", 0, false).unwrap())
            .collect();
        assert!(join("first", 0, false).is_none());
        for token in 1..PER_ACCOUNT / PER_TOKEN {
            open.extend((0..PER_TOKEN).map(|_| join("first", token, false).unwrap()));
        }
        assert!(join("first", 99, false).is_none());
        // Neither another account nor somebody the account handed a booking to is kept out.
        let other = join("second", 0, false);
        let guest = join("first", 0, true);
        assert!(other.is_some() && guest.is_some());
        // A listener that leaves makes room.
        open.pop();
        assert!(join("first", 99, false).is_some());
    }

    #[test]
    fn only_a_number_is_an_event() {
        let with = |values: &[&str]| {
            let mut headers = HeaderMap::new();
            for value in values {
                headers.append("last-event-id", value.parse().unwrap());
            }
            last_seen(&headers)
        };
        assert_eq!(with(&[]), Some(0));
        assert_eq!(with(&["12"]), Some(12));
        for bad in [
            &["-1"][..],
            &["+1"],
            &[""],
            &["x"],
            &["99999999999999999999999"],
            &["1", "2"],
        ] {
            assert_eq!(with(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn an_event_of_an_earlier_run_of_the_hub_is_told_from_what_is_no_event() {
        let order = Order::default();
        assert_eq!((order.next(), order.next(), order.last()), (1, 2, 2));
        let id = |number: &str| format!("{}:{number}", order.stream);
        assert_eq!(order.read(&id("0")), Ok(Some(0)));
        assert_eq!(order.read(&id("2")), Ok(Some(2)));
        assert_eq!(order.read(&id("3")), Ok(None), "not told yet by this one");
        assert_eq!(order.read("AAAAAAAAAAAAAAAA:1"), Ok(None));
        for bad in [
            "",
            "1",
            ":1",
            "x:1",
            "AAAAAAAAAAAAAAAA:",
            "AAAAAAAAAAAAAAAA:-1",
        ] {
            assert_eq!(order.read(bad), Err(()), "{bad:?}");
        }
    }
}
