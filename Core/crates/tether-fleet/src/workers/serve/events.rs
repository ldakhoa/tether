//! What a worker says: one line per event for its supervisor, the same events and words as a
//! Mac's workers use, and the few of them that a hub keeps.
use std::collections::VecDeque;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use rustix::fs::CWD;
use serde_json::{Map, Value};
use tether_fleet_client::worker::private_dir;
use tether_hub_link::outbox::EventOutbox;
use tether_hub_link::protocol::{HostEvent, HostEventKind};

/// How many events wait for the first link; the oldest goes first.
const PENDING_LIMIT: usize = 32;
/// How many events of the slot's earlier workers one worker passes on.
const PAST_LIMIT: usize = 8;
/// What a supervisor may have seen while no worker had a link.
const PAST_EVENTS: [&str; 5] = [
    "recovered",
    "recovery_failed",
    "purged",
    "purge_failed",
    "boot_stalled",
];

type Sink = Box<dyn Fn(&str, &str) + Send + Sync>;

enum Hub {
    Waiting(VecDeque<HostEvent>),
    Linked(Arc<EventOutbox>),
}

pub struct Output {
    json: bool,
    /// Gets the event's name and its line.
    sink: Sink,
    hub: Mutex<Hub>,
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

impl Output {
    /// Writes events to standard output. Without `json` only the first and the last go there and
    /// the rest to standard error, as sentences.
    pub fn new(json: bool) -> Arc<Self> {
        Self::with_sink(
            json,
            Box::new(move |event, line| {
                // Nobody may read this any more: a write that fails must not stop a cleanup.
                let _ = if json || matches!(event, "started" | "stopped") {
                    writeln!(std::io::stdout().lock(), "{line}")
                } else {
                    writeln!(std::io::stderr().lock(), "{line}")
                };
            }),
        )
    }

    pub fn with_sink(json: bool, sink: Sink) -> Arc<Self> {
        Arc::new(Self {
            json,
            sink,
            hub: Mutex::new(Hub::Waiting(VecDeque::new())),
        })
    }

    pub fn emit(&self, event: &str, message: &str, fields: &[(&str, &str)]) {
        let line = if self.json {
            let mut record = Map::new();
            for (name, value) in fields {
                record.insert((*name).into(), Value::from(*value));
            }
            record.insert("event".into(), event.into());
            record.insert("message".into(), message.into());
            Value::Object(record).to_string()
        } else {
            printable(message)
        };
        (self.sink)(event, &line);
        if let Some(event) = for_the_hub(event, fields) {
            self.tell(HostEvent {
                at: unix_now(),
                ..event
            });
        }
    }

    /// The line of a Mac's worker that refuses its folder, when `folder` is there and is not a
    /// private one of this account. It names no folder.
    pub fn refused_root(&self, folder: &Path) {
        if std::fs::symlink_metadata(folder).is_ok() && private_dir(CWD, folder).is_err() {
            self.emit(
                "root_rejected",
                "Refused a folder of this worker: it must be a private folder of this account, in \
                 its original place.",
                &[],
            );
        }
    }

    /// The same for what keeps the worker's device apart from every other one.
    pub fn refused_sandbox(&self) {
        self.emit(
            "sandbox_rejected",
            "Refused the private device storage of this worker: it was changed, or it holds \
             something else.",
            &[],
        );
    }

    fn hub(&self) -> MutexGuard<'_, Hub> {
        self.hub.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn tell(&self, event: HostEvent) {
        match &mut *self.hub() {
            Hub::Linked(outbox) => outbox.push(event),
            Hub::Waiting(waiting) => {
                waiting.push_back(event);
                if waiting.len() > PENDING_LIMIT {
                    waiting.pop_front();
                }
            }
        }
    }

    /// Queues what happened to this slot before its worker ran. Call it before any event.
    pub fn past(&self, text: &str) {
        for event in past_events(text, unix_now()) {
            self.tell(event);
        }
    }

    /// From now on `outbox` gets every event a hub keeps, first those that waited for it.
    pub fn link(&self, outbox: Arc<EventOutbox>) {
        let mut hub = self.hub();
        if let Hub::Waiting(waiting) = &mut *hub {
            for event in waiting.drain(..) {
                outbox.push(event);
            }
        }
        *hub = Hub::Linked(outbox);
    }
}

/// The event as a hub knows it, without its time; none for one that stays on this machine.
fn for_the_hub(event: &str, fields: &[(&str, &str)]) -> Option<HostEvent> {
    let field = |name: &str| {
        fields
            .iter()
            .find(|(field, _)| *field == name)
            .map(|(_, value)| (*value).to_owned())
    };
    let count = field("boot_ms").and_then(|count| count.parse().ok());
    let (kind, reason) = match event {
        "provisioned" => (HostEventKind::Provisioned, None),
        "warmed" => (HostEventKind::Warmed, None),
        "replenishing" => (HostEventKind::Replenishing, None),
        "retired" => (HostEventKind::Retired, field("rule")),
        "cleanup_unconfirmed" => (HostEventKind::CleanupUnconfirmed, None),
        "worker_crashed" => (HostEventKind::Crashed, None),
        "boot_stalled" => (HostEventKind::BootStalled, field("stage")),
        "creation_stalled" => (HostEventKind::CreationStalled, field("stage")),
        "cleanup_stalled" => (HostEventKind::CleanupStalled, field("stage")),
        _ => return None,
    };
    // The spool acknowledges by ID. Life::end emits just one of these two
    // terminal outcomes, so only that outcome can use the worker's generation.
    let more = if matches!(
        kind,
        HostEventKind::Retired | HostEventKind::CleanupUnconfirmed
    ) {
        field("worker_generation").and_then(|id| {
            let generation = uuid::Uuid::parse_str(&id).ok()?;
            let mut more = tether_hub_link::protocol::More {
                id: Some(generation.to_string()),
                ..Default::default()
            };
            if kind == HostEventKind::Retired {
                for key in ["worker_claimed", "unused_warm_ms"] {
                    if let Some(number) = field(key).and_then(|value| value.parse().ok()) {
                        more.counts.insert(key.into(), number);
                    }
                }
            }
            Some(Box::new(more))
        })
    } else {
        None
    };
    Some(HostEvent {
        event: kind,
        at: 0,
        device: field("device"),
        reason,
        count,
        more,
    })
}

/// Reads `event:seconds:device:reason`, separated by commas. An entry that is not exactly that is
/// left out: it came through the environment.
fn past_events(text: &str, now: i64) -> Vec<HostEvent> {
    let word = |text: &str, most: usize| -> Option<Option<String>> {
        if text.is_empty() {
            return Some(None);
        }
        (text.len() <= most
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        .then(|| Some(text.to_owned()))
    };
    text.split(',')
        .filter_map(|entry| {
            let parts = entry.split(':').collect::<Vec<_>>();
            let [event, at, device, reason] = parts.as_slice() else {
                return None;
            };
            let at = at.parse::<i64>().ok().filter(|at| (1..=now).contains(at))?;
            Some(HostEvent {
                event: PAST_EVENTS
                    .contains(event)
                    .then(|| serde_json::from_value(Value::from(*event)).ok())??,
                at,
                device: word(device, 128)?,
                reason: word(reason, 32)?,
                count: None,
                more: None,
            })
        })
        .take(PAST_LIMIT)
        .collect()
}

/// Text for a terminal, where a hub or a client may have chosen part of it: whatever would move
/// the cursor, hide text or change its direction shows as a replacement character.
fn printable(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\n' | '\t' => c,
            '\u{61c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => '\u{fffd}',
            c if c.is_control() => '\u{fffd}',
            c => c,
        })
        .collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// An output that keeps each event's name and fields.
    pub fn recorded() -> (Arc<Output>, Arc<Mutex<Vec<Value>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let kept = lines.clone();
        let output = Output::with_sink(
            true,
            Box::new(move |_, line| {
                kept.lock()
                    .unwrap()
                    .push(serde_json::from_str(line).unwrap());
            }),
        );
        (output, lines)
    }

    #[test]
    fn events_are_lines_a_supervisor_can_read() {
        let (output, lines) = recorded();
        output.emit(
            "retired",
            "Deleted \"A\"\n(b).",
            &[("device", "Fleet-CI-1")],
        );
        assert_eq!(
            lines.lock().unwrap()[0],
            serde_json::json!({"event": "retired", "message": "Deleted \"A\"\n(b).",
                "device": "Fleet-CI-1"})
        );
        assert_eq!(
            printable("a\u{1b}[2Jb\u{202e}c\n"),
            "a\u{fffd}[2Jb\u{fffd}c\n"
        );
    }

    #[test]
    fn a_hub_hears_what_happened_before_the_link_and_nothing_private() {
        let (output, _) = recorded();
        output.past("purged:1700000000:Fleet-CI-9:");
        output.emit("pool_reserved", "", &[("pool_slot", "1")]);
        output.emit("provisioned", "", &[("device", "Fleet-CI-1")]);
        output.emit("approval", "", &[("title", "Install Shop?")]);
        let outbox = Arc::new(EventOutbox::default());
        output.link(outbox.clone());
        output.emit(
            "warmed",
            "",
            &[("device", "Fleet-CI-1"), ("boot_ms", "4200")],
        );
        assert_eq!(outbox.len(), 3);
        let Some(tether_hub_link::protocol::HostMessage::Events { events, .. }) = outbox.take()
        else {
            panic!("no events");
        };
        let seen = events
            .iter()
            .map(|event| (event.event, event.device.as_deref().unwrap(), event.count))
            .collect::<Vec<_>>();
        assert_eq!(
            seen,
            [
                (HostEventKind::Purged, "Fleet-CI-9", None),
                (HostEventKind::Provisioned, "Fleet-CI-1", None),
                (HostEventKind::Warmed, "Fleet-CI-1", Some(4200)),
            ]
        );
        assert_eq!(events[0].at, 1_700_000_000);
    }

    #[test]
    fn worker_usage_reports_only_a_terminal_generation_and_bounded_numbers() {
        let id = "3da4726c-dda1-40c7-a3c2-c676c8bb70b4";
        let fields = [
            ("worker_generation", id),
            ("worker_claimed", "0"),
            ("unused_warm_ms", "750"),
            ("unrelated", "private"),
            ("path", "/private"),
        ];
        let event = for_the_hub("retired", &fields).unwrap();
        let more = event.more.unwrap();
        assert_eq!(more.id.as_deref(), Some(id));
        assert_eq!(more.counts.len(), 2);
        assert_eq!(more.counts["unused_warm_ms"], 750);
        let failed = for_the_hub("cleanup_unconfirmed", &fields).unwrap();
        let more = failed.more.unwrap();
        assert_eq!(more.id.as_deref(), Some(id));
        assert!(more.counts.is_empty());
        for event in ["warmed", "provisioned", "worker_crashed"] {
            assert!(for_the_hub(event, &fields).unwrap().more.is_none());
        }
        assert!(
            for_the_hub("retired", &[("worker_generation", "unknown")])
                .unwrap()
                .more
                .is_none()
        );
    }

    #[test]
    fn a_step_that_takes_too_long_is_told_with_its_name() {
        let told = |event, fields: &[(&str, &str)]| {
            let told = for_the_hub(event, fields).unwrap();
            (told.event, told.device, told.reason)
        };
        assert_eq!(
            told("creation_stalled", &[("stage", "create")]),
            (HostEventKind::CreationStalled, None, Some("create".into()))
        );
        assert_eq!(
            told(
                "cleanup_stalled",
                &[("stage", "delete"), ("device", "Fleet-CI-1")]
            ),
            (
                HostEventKind::CleanupStalled,
                Some("Fleet-CI-1".into()),
                Some("delete".into())
            )
        );
    }

    #[test]
    fn a_device_that_went_unused_says_which_rule_took_it() {
        let told = |fields: &[(&str, &str)]| for_the_hub("retired", fields).unwrap().reason;
        assert_eq!(told(&[("device", "Fleet-CI-1")]), None);
        assert_eq!(
            told(&[("device", "Fleet-CI-1"), ("rule", "memory_pressure")]).as_deref(),
            Some("memory_pressure")
        );
    }

    #[test]
    fn only_so_many_events_wait_and_the_newest_stay() {
        let (output, _) = recorded();
        for number in 0..40 {
            output.emit("retired", "", &[("device", &format!("d{number}"))]);
        }
        let outbox = Arc::new(EventOutbox::default());
        output.link(outbox.clone());
        assert_eq!(outbox.len(), PENDING_LIMIT);
    }

    #[test]
    fn a_damaged_note_about_the_past_is_left_out() {
        let read = |text: &str| past_events(text, 2_000);
        assert_eq!(read("boot_stalled:1500:Fleet-CI-1:booting").len(), 1);
        assert_eq!(
            read("boot_stalled:1500:Fleet-CI-1:booting")[0]
                .reason
                .as_deref(),
            Some("booting")
        );
        for wrong in [
            "",
            "retired:1500:a:",
            "purged:2001:a:",
            "purged:0:a:",
            "purged:1500:a",
            "purged:1500:a b:",
            "purged:1500:a:b:c",
        ] {
            assert!(read(wrong).is_empty(), "{wrong}");
        }
        assert_eq!(read(&vec!["purged:1:a:"; 20].join(",")).len(), PAST_LIMIT);
    }
}
