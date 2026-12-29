//! Booking events: what the booking routes (`http/devices/booking.rs`) tell the history.
//!
//! The routes hand over ids and codes only; this module turns them into typed events and, for
//! a grant that finished, a usage row (see [`super::usage`]).

use crate::fleet::Shared;
use crate::journal::{Detail, Event};
use tether_hub_link::refusal::Code;

/// What kind of hold a finished one was.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    Booking,
    /// An agent held the device without a booking.
    Agent,
    /// A person held the device in the browser.
    Person,
}

impl Kind {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Booking => "booking",
            Self::Agent => "agent",
            Self::Person => "person",
        }
    }
}

/// Only what can be counted before a device is selected. A Mac can be in several pools.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Requested {
    /// The token-scoped request, for recognising a retry. Never returned to a caller.
    pub hash: String,
    pub pool: Option<String>,
    pub platform: Option<String>,
}

/// What a booking or another hold is about, gathered when it is made and kept until it ends.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    pub kind: Kind,
    pub booking: String,
    pub request: Option<Requested>,
    pub host: String,
    pub label: Option<String>,
    pub device: String,
    /// The device's name on its Mac.
    pub name: Option<String>,
    pub model: Option<String>,
    pub platform: Option<String>,
    pub token: Option<String>,
    pub member: Option<String>,
    pub run: Option<String>,
    /// What the caller says the booking is for. Never written to the event history.
    pub purpose: Option<String>,
    /// The caller's own pairs about the booking. Never written to the event history.
    pub meta: std::collections::BTreeMap<String, String>,
    /// The name the caller's agent gave itself. Never written to the event history.
    pub agent: Option<String>,
}

impl Facts {
    pub(crate) fn new(
        shared: &Shared,
        hash: &str,
        booking: &str,
        target: (&str, &str, &serde_json::Value),
        run: Option<&str>,
    ) -> Self {
        let (host, device, summary) = target;
        let text = |name: &str| {
            summary[name]
                .as_str()
                .filter(|value| value.len() <= 128)
                .map(str::to_owned)
        };
        Self {
            kind: Kind::Booking,
            booking: booking.to_owned(),
            request: None,
            host: host.to_owned(),
            label: shared.host_label(host),
            device: device.to_owned(),
            name: text("name"),
            model: text("model"),
            platform: text("platform"),
            token: shared.device_token(hash),
            member: shared.device_owner(hash),
            run: run.map(str::to_owned),
            purpose: None,
            meta: Default::default(),
            agent: None,
        }
    }

    /// The Mac's id. None while a booking that lets the hub choose has no device.
    pub(crate) fn mac(&self) -> Option<&str> {
        (!self.host.is_empty()).then_some(self.host.as_str())
    }

    /// The device's id, like [`Self::mac`].
    pub(crate) fn held(&self) -> Option<&str> {
        (!self.device.is_empty()).then_some(self.device.as_str())
    }

    fn detail(&self) -> Detail {
        let mut detail = match self.mac() {
            Some(mac) => Detail::mac(mac, self.label.as_deref()),
            None => Detail::default(),
        };
        if let Some(device) = self.held() {
            detail = detail.device(device);
        }
        detail.booking(&self.booking).actor(self.token.as_deref())
    }
}

/// A booking was made and waits for its device.
pub(crate) fn requested(shared: &Shared, facts: &Facts) {
    shared
        .notices
        .events
        .record_detail(Event::BookingRequested, None, facts.detail());
}

/// The booking waits in the device's queue, at `position` (1 is next). A priority other than 0 is
/// the event's reason, `priority=<n>`.
pub(crate) fn queued(shared: &Shared, facts: &Facts, position: Option<usize>, priority: i32) {
    let mut detail = facts.detail();
    if priority != 0 {
        detail = detail.reason(&format!("priority={priority}"));
    }
    detail.number = position.and_then(|n| i64::try_from(n).ok());
    shared
        .notices
        .events
        .record_detail(Event::BookingQueued, None, detail);
}

/// The booking waits until a Mac installed the system it asks for. Neither the Mac nor the system
/// is named here: the events of the installation say both.
pub(crate) fn waits_for_install(shared: &Shared, facts: &Facts) {
    let detail = facts.detail().reason(Code::ComponentInstalling.word());
    shared
        .notices
        .events
        .record_detail(Event::BookingQueued, None, detail);
}

/// The device was granted after `queue_ms`.
pub(crate) fn granted(shared: &Shared, facts: &Facts, queue_ms: u64) {
    let booking = Some(facts.booking.as_str());
    let reports = &shared.operations.reports;
    reports.held(&facts.host, &facts.device, booking, crate::fleet::now());
    shared.notices.events.record_detail(
        Event::BookingGranted,
        None,
        facts
            .detail()
            .number(i64::try_from(queue_ms).unwrap_or(i64::MAX)),
    );
}

/// The holder renewed the lease to `seconds` from attachment.
pub(crate) fn renewed(shared: &Shared, facts: &Facts, seconds: u64) {
    shared.notices.events.record_detail(
        Event::BookingRenewed,
        None,
        facts
            .detail()
            .number(i64::try_from(seconds).unwrap_or(i64::MAX)),
    );
}

/// Somebody else got a secret for the booking, or lost it. `how` is `by-owner`,
/// `by-administrator` or `revoked`.
pub(crate) fn handed_over(shared: &Shared, facts: &Facts, how: &str) {
    shared
        .notices
        .events
        .record_detail(Event::BookingHandedOver, None, facts.detail().reason(how));
}

/// A booking request the hub refused before it reached the queue. `code` says why; the token is
/// named by id when the request came with a device token.
pub(crate) fn rejected(
    shared: &Shared,
    hash: &str,
    booking: &str,
    request: &Requested,
    code: &'static str,
) {
    let token = shared.device_token(hash);
    shared.notices.events.record_detail(
        Event::BookingRejected,
        None,
        Detail::default()
            .booking(booking)
            .actor(token.as_deref())
            .reason(code),
    );
    shared
        .operations
        .ungranted(request, token.as_deref(), None, code);
}

/// Inventory can establish that a hold ended without proving cleanup. Only the
/// host's acknowledgment on the original connection earns a timing sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cleanup {
    Pending(uuid::Uuid),
    Confirmed(Option<u64>),
    Observed,
    Unconfirmed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkerStart {
    Cold { started: bool },
    Warm(tether_hub_link::protocol::WorkerBackend),
}

/// How a booking ended, as the booking task saw it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Ending {
    /// `cancelled`, `ended`, `revoked`, `expired`, `busy`, `unavailable` or `unconfirmed`.
    pub outcome: &'static str,
    /// When the booking was made, in seconds since 1970.
    pub created: i64,
    pub queue_ms: Option<u64>,
    pub attach_ms: Option<u64>,
    pub ready_ms: Option<u64>,
    pub first_reply_ms: Option<u64>,
    pub first_reply_failed: Option<bool>,
    /// From joining the queue, including device creation and waiting for attachment.
    pub request_reply_ms: Option<u64>,
    pub request_success_ms: Option<u64>,
    pub cleanup: Option<Cleanup>,
    pub worker: Option<WorkerStart>,
    pub boot_reply_ms: Option<u64>,
    pub first_frame_ms: Option<u64>,
    pub granted_ms: Option<u64>,
    /// Whether an administrator ended it. Its receipt says `cancelled`, as for its own client.
    pub by_administrator: bool,
}

/// The event a booking's end is recorded as, with its reason code. A booking that never got its
/// device was declined (busy, unavailable), expired in the queue, or rejected (its token
/// revoked); one that got it was released, expired or lost.
pub(crate) fn end_event(outcome: &'static str, granted: bool) -> (Event, &'static str) {
    match (outcome, granted) {
        ("expired", false) => (Event::BookingExpired, "queue-expired"),
        ("expired", true) => (Event::BookingExpired, "lease-expired"),
        ("revoked", false) => (Event::BookingRejected, "revoked"),
        ("busy" | "unavailable" | "unconfirmed", false) => (Event::BookingDeclined, outcome),
        (outcome, _) => (Event::BookingReleased, outcome),
    }
}

/// The booking ended. Records its event and, when it got its device, its usage row; a booking
/// that never did keeps its own outcome, including a cancellation before the grant.
pub(crate) fn ended(shared: &Shared, facts: &Facts, ending: Ending) {
    let granted = ending.queue_ms.is_some();
    let (event, code) = match end_event(ending.outcome, granted) {
        (Event::BookingReleased, _) if ending.by_administrator => {
            (Event::BookingReleased, "ended-by-administrator")
        }
        end => end,
    };
    shared
        .notices
        .events
        .record_detail(event, None, facts.detail().reason(code));
    if granted {
        let reports = &shared.operations.reports;
        reports.let_go(
            &facts.host,
            &facts.device,
            &facts.booking,
            crate::fleet::now(),
        );
        shared.operations.finished(facts, ending, code);
    } else if let Some(request) = &facts.request {
        shared
            .operations
            .ungranted(request, facts.token.as_deref(), Some(ending.outcome), code);
    }
}

/// The most held and the most waiting bookings listed by `status` and the bookings route.
pub(crate) const OVERVIEW_LIMIT: usize = 200;
/// The same as a table, which says nothing about rows it leaves out.
pub(crate) const CSV_LIMIT: usize = 5000;

/// Who holds a device and who waits for one, with the token's name and the member's name as
/// `hub.json` has them now.
pub(crate) fn overview(shared: &Shared, limit: usize) -> serde_json::Value {
    let mut overview = shared.bookings.overview(shared, limit);
    let fleet = shared.fleet();
    let tokens = fleet.team.token_owners();
    let members: std::collections::HashMap<String, String> = fleet
        .team
        .contributors()
        .into_iter()
        .map(|(id, name)| (id.to_owned(), name.to_owned()))
        .collect();
    let labels: std::collections::HashMap<&str, &str> = fleet
        .hosts
        .iter()
        .map(|host| (host.id.as_str(), host.name.as_str()))
        .collect();
    for list in ["held", "waiting"] {
        for item in overview[list]["items"].as_array_mut().into_iter().flatten() {
            let token = item["token"].as_str().and_then(|id| tokens.get(id));
            item["tokenName"] = serde_json::json!(token.map(|(name, _)| name));
            let member = item["member"].as_str().and_then(|id| members.get(id));
            item["memberName"] = serde_json::json!(member);
            let label = item["mac"].as_str().and_then(|id| labels.get(id));
            item["macName"] = serde_json::json!(label);
        }
    }
    overview
}

/// The columns of [`csv`]: which list a booking is in, and then the fields of its item there. New
/// ones go to the end.
const CSV_COLUMNS: &[&str] = &[
    "booking",
    "status",
    "created",
    "token",
    "tokenName",
    "member",
    "memberName",
    "run",
    "mac",
    "macName",
    "device",
    "model",
    "platform",
    "priority",
    "label",
    "handover",
    "heldSeconds",
    "leftSeconds",
    "waitingSeconds",
    "position",
    "code",
];

/// An [`overview`] as comma-separated values, held bookings first.
pub(crate) fn csv(overview: &serde_json::Value) -> String {
    let header: Vec<&str> = ["list"].iter().chain(CSV_COLUMNS).copied().collect();
    let mut out = crate::journal::csv_line(&header) + "\n";
    for list in ["held", "waiting"] {
        for item in overview[list]["items"].as_array().into_iter().flatten() {
            let fields = CSV_COLUMNS.iter().map(|name| match &item[name] {
                serde_json::Value::Null => String::new(),
                serde_json::Value::String(text) => text.clone(),
                other => other.to_string(),
            });
            let cells: Vec<String> = [list.to_owned()].into_iter().chain(fields).collect();
            out += &(crate::journal::csv_line(&cells) + "\n");
        }
    }
    out
}

/// The bookings part of `status` as text.
pub(crate) fn write_overview(
    status: &serde_json::Value,
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    let bookings = &status["bookings"];
    if !bookings.is_object() {
        return Ok(());
    }
    let text = |value: &serde_json::Value| {
        value
            .as_str()
            .map(|s| {
                s.chars()
                    .map(|c| if c.is_control() { '?' } else { c })
                    .collect()
            })
            .unwrap_or_else(|| "-".to_owned())
    };
    let minutes = |value: &serde_json::Value| {
        value
            .as_i64()
            .map_or("-".to_owned(), |s| format!("{}m{:02}s", s / 60, s % 60))
    };
    let pick = |item: &serde_json::Value, name: &str, id: &str| {
        if item[name].is_string() {
            text(&item[name])
        } else {
            text(&item[id])
        }
    };
    for (list, title) in [("held", "Held"), ("waiting", "Waiting")] {
        let total = bookings[list]["total"].as_u64().unwrap_or(0);
        writeln!(out)?;
        writeln!(out, "{title} bookings: {total}")?;
        for item in bookings[list]["items"].as_array().into_iter().flatten() {
            let how = if list == "held" {
                format!(
                    "held {}, {} left",
                    minutes(&item["heldSeconds"]),
                    minutes(&item["leftSeconds"])
                )
            } else {
                format!(
                    "waiting {}, position {}, priority {}, waits for {}",
                    minutes(&item["waitingSeconds"]),
                    item["position"]
                        .as_u64()
                        .map_or("-".to_owned(), |n| n.to_string()),
                    item["priority"].as_i64().unwrap_or(0),
                    text(&item["code"])
                )
            };
            // What the booking is for and what its agent calls itself, when they said so.
            let named: String = [("label", "label"), ("agent", "agentLabel")]
                .into_iter()
                .filter(|(_, field)| item[field].is_string())
                .map(|(word, field)| format!("  {word} {}", text(&item[field])))
                .collect();
            writeln!(
                out,
                "  {}  token {}  member {}  mac {}  device {} ({})  run {}{named}  {how}",
                text(&item["booking"]),
                pick(item, "tokenName", "token"),
                pick(item, "memberName", "member"),
                pick(item, "macName", "mac"),
                text(&item["device"]),
                text(&item["model"]),
                text(&item["run"]),
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_text_shows_the_labels_that_were_given_and_nothing_a_terminal_would_obey() {
        let status = json!({"bookings": {
            "held": {"total": 1, "items": [{
                "booking": "b1", "run": "nightly-1", "label": "Checkout\u{1b}[2J",
                "agentLabel": "Test agent", "heldSeconds": 61, "leftSeconds": 5,
            }]},
            "waiting": {"total": 1, "items": [{"booking": "b2", "label": null, "position": 1}]},
        }});
        let mut out = Vec::new();
        write_overview(&status, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains(
                "run nightly-1  label Checkout?[2J  agent Test agent  held 1m01s, 0m05s left"
            ),
            "{text}"
        );
        assert!(text.contains("run -  waiting -, position 1"), "{text}");
    }

    #[test]
    fn the_table_has_fixed_columns_and_no_cell_a_spreadsheet_would_run() {
        let overview = json!({
            "held": {"total": 1, "items": [{
                "booking": "b1", "status": "attached", "tokenName": "=1+1", "memberName": "@someone",
                "label": "nightly, \"smoke\"", "model": "-2", "macName": "\tMac", "priority": 5,
                "unknown": "never shown",
            }]},
            "waiting": {"total": 1, "items": [{"booking": "b2", "position": 1}]},
        });
        let table = csv(&overview);
        let lines: Vec<&str> = table.lines().collect();
        assert_eq!(lines.len(), 3, "{table}");
        assert_eq!(
            lines[0],
            "list,booking,status,created,token,tokenName,member,memberName,run,mac,macName,device,\
             model,platform,priority,label,handover,heldSeconds,leftSeconds,waitingSeconds,position,\
             code"
        );
        assert_eq!(
            lines[1],
            "held,b1,attached,,,'=1+1,,'@someone,,,?Mac,,'-2,,5,\"nightly, \"\"smoke\"\"\",,,,,,"
        );
        assert_eq!(lines[2], "waiting,b2,,,,,,,,,,,,,,,,,,,1,");
        assert!(!table.contains("never shown"));
    }
}
