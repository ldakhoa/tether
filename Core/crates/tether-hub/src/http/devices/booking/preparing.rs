//! A device made for one booking: which Macs could make it, who is first when a slot opens, and
//! the time from the order to the finished device. The booking is `preparing` then; its attach
//! deadline starts when the device is ready.
//!
//! The Mac checks the order against its operator's own list, and tells how far it is
//! ([`crate::fleet::creation`]). Whatever ends the booking in between drops its [`Creation`],
//! which tells the Mac to delete what it made. Nothing is asked for a second time: not of the
//! same Mac, whose slot is used up, and not of another one.
use super::choosing::Names;
use super::*;
use crate::fleet::{AgentLease, Creation};
use std::collections::HashSet;
use tether_hub_link::creation::{self, CREATE_LIMIT, Failure, PREPARE_LIMIT, Progress};

/// How much longer than the Mac's own limit the hub waits for its last word.
const LAST_WORD: Duration = Duration::from_secs(120);
/// How long after the Mac's word that the device is ready it may take until the Mac's list shows
/// it as what was asked for.
const LISTED: Duration = Duration::from_secs(30);
const LOOK: Duration = Duration::from_millis(250);
/// The longest a preparation takes, which the receipt says.
const IN_ALL: Duration =
    Duration::from_secs(CREATE_LIMIT.as_secs() + LAST_WORD.as_secs() + LISTED.as_secs());
/// What clients wait that do not read it.
const _: () = assert!(IN_ALL.as_secs() <= PREPARE_LIMIT.as_secs());

/// What the receipt says beside the Mac's own reasons.
const DISCONNECTED: &str = "disconnected";
const MISMATCH: &str = "mismatch";

/// The device one Mac could make for a booking.
#[derive(Clone)]
pub(super) struct Opening {
    pub host: String,
    pub entry: creation::Entry,
    /// Its row, as the list would show it, without the ids it does not have yet.
    summary: Value,
    /// Whether the Mac's slot is open now.
    pub open: bool,
}

impl Opening {
    pub fn same(&self, other: &Self) -> bool {
        self.host == other.host && self.entry == other.entry
    }
}

impl<'a> From<&'a Opening> for admitting::Candidate<'a> {
    fn from(opening: &'a Opening) -> Self {
        Self {
            host: &opening.host,
            device: "",
            summary: std::borrow::Cow::Borrowed(&opening.summary),
        }
    }
}

/// A Mac that was asked to make the device.
pub(super) struct Slot<'a> {
    pub opening: Opening,
    pub creation: Creation<'a>,
}

/// How far the device is, for the receipt.
pub(super) struct Preparing {
    /// How long the booking waited for the slot.
    pub waited_ms: u64,
    since: Instant,
    took_ms: Option<u64>,
    stage: &'static str,
    reason: Option<&'static str>,
    /// What is made, in the words of the list.
    device: Value,
}

impl Preparing {
    pub fn shown(&self) -> Value {
        let elapsed = || self.since.elapsed().as_millis() as u64;
        json!({
            "stage": self.stage, "ms": self.took_ms.unwrap_or_else(elapsed),
            "limitMs": IN_ALL.as_millis() as u64, "reason": self.reason, "device": self.device,
        })
    }

    pub fn stage(&self) -> &'static str {
        self.stage
    }

    /// The device is ready, or nobody waits for it any more.
    pub fn over(&mut self) {
        let elapsed = self.since.elapsed().as_millis() as u64;
        self.took_ms.get_or_insert(elapsed);
    }
}

/// Whether the device `row` describes is what the booking asks for.
fn fits(wanted: &choice::Wanted, selection: &Selection, row: &Value) -> bool {
    let unmet = |found: explain::Evaluation| found.unmet().next().is_some();
    wanted.matches(row)
        && !unmet(explain::evaluate(row, &wanted.requirements))
        && selection.unmet_by(row).is_none()
}

/// The first device of each Mac's catalog that is what the booking asks for: the newest system
/// that fits. One rule for a device that exists and one that does not.
pub(super) fn openings(
    shared: &Shared,
    hash: &str,
    wanted: &choice::Wanted,
    selection: &Selection,
    refused: &HashSet<String>,
) -> Vec<Opening> {
    let mut found: Vec<Opening> = catalog::makers(shared, hash)
        .unwrap_or_default()
        .iter()
        .filter(|maker| !refused.contains(&maker.id))
        .filter_map(|maker| {
            maker.catalog.report.entries.iter().find_map(|entry| {
                let (mut summary, _) = maker.describe(shared, entry)?;
                fits(wanted, selection, &summary).then(|| {
                    summary["sessionId"] = Value::Null;
                    summary["revision"] = Value::Null;
                    Opening {
                        host: maker.id.clone(),
                        entry: entry.clone(),
                        summary,
                        open: maker.catalog.open,
                    }
                })
            })
        })
        .collect();
    // An open slot first; the order of the Macs says nothing.
    found.sort_by(|a, b| b.open.cmp(&a.open).then_with(|| a.host.cmp(&b.host)));
    found
}

/// The Macs whose slot a booking that is before `key` in line waits for: one with a higher
/// priority, or as high and made earlier. A slot has no queue of its own, so this is what keeps
/// the order when one opens.
pub(super) fn ahead(shared: &Shared, key: &Key) -> HashSet<String> {
    let entries = (shared.bookings.live)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(own) = entries.get(key) else {
        return HashSet::new();
    };
    fn place(entry: &Entry) -> (std::cmp::Reverse<i32>, Instant) {
        (std::cmp::Reverse(entry.priority), entry.started)
    }
    entries
        .iter()
        .filter(|(other, entry)| *other != key && entry.status == "pending")
        .filter(|(_, entry)| place(entry) < place(own))
        .flat_map(|(_, entry)| entry.openings.iter().cloned())
        .collect()
}

/// Waits until the Mac made the device and lists it, and takes it for the booking.
pub(super) async fn prepare<'a>(
    shared: &'a Arc<Shared>,
    names: &'a Names,
    key: &Key,
    selection: &Selection,
    slot: Slot<'a>,
) -> Result<(Target, AgentLease<'a>), End> {
    let Slot {
        opening,
        mut creation,
    } = slot;
    begin(shared, key, selection, &opening);
    let result = made(shared, names, key, selection, &opening, &mut creation).await;
    // The Mac hears that nobody wants the device before the booking says that it ended.
    drop(creation);
    result.map_err(|(code, reason)| {
        change(shared, key, |preparing| {
            preparing.stage = "failed";
            preparing.reason = Some(reason);
        });
        ("unavailable", code)
    })
}

/// How a preparation ended, and the reason for the receipt.
type Failed = (Code, &'static str);

fn failed(reason: &'static str) -> Failed {
    (Code::CreateFailed, reason)
}

fn too_late() -> Failed {
    (Code::CreateTimedOut, Failure::TimedOut.name())
}

async fn made<'a>(
    shared: &'a Arc<Shared>,
    names: &'a Names,
    key: &Key,
    selection: &Selection,
    opening: &Opening,
    creation: &mut Creation<'a>,
) -> Result<(Target, AgentLease<'a>), Failed> {
    let until = Instant::now() + CREATE_LIMIT + LAST_WORD;
    let disconnected = creation.disconnected.clone();
    let device = loop {
        let progress = creation.progress.borrow_and_update().clone();
        let stage = match progress {
            Some(Progress::Ready { device }) => break device,
            Some(Progress::Failed {
                reason: Failure::TimedOut,
            }) => return Err(too_late()),
            Some(Progress::Failed { reason }) => return Err(failed(reason.name())),
            Some(Progress::Creating) => Some("creating"),
            Some(Progress::Booting) => Some("booting"),
            Some(Progress::Unknown) | None => None,
        };
        if let Some(stage) = stage {
            change(shared, key, |preparing| preparing.stage = stage);
        }
        tokio::select! {
            biased;
            () = disconnected.cancelled() => return Err(failed(DISCONNECTED)),
            changed = creation.progress.changed() => {
                changed.map_err(|_| failed(DISCONNECTED))?;
            }
            () = tokio::time::sleep_until(until) => return Err(too_late()),
        }
    };
    // The list and the word that the device is ready are two messages, and the Mac may still
    // measure what it made.
    let wanted = (selection.criteria.as_ref()).and_then(|criteria| criteria.read().ok());
    let until = Instant::now() + LISTED;
    let mut why = MISMATCH;
    loop {
        let row = visible(shared, &key.0, false)
            .unwrap_or_default()
            .into_iter()
            .find(|row| row.host == opening.host && row.device == device);
        if let Some(target) = row
            && !target.excluded
            && target.summary["state"] == "booted"
            && let Some(wanted) = &wanted
            && fits(wanted, selection, &target.summary)
        {
            let (_, own) = names.keep(&target.host, &target.device);
            match creation.adopt(own, &target.revision) {
                Ok(lease) => {
                    change(shared, key, |preparing| {
                        preparing.stage = "ready";
                        preparing.over();
                    });
                    return Ok((target, lease));
                }
                // It is what was asked for, and the Mac does not let it be used.
                Err(_) => why = Failure::Boot.name(),
            }
        }
        if Instant::now() >= until {
            return Err(failed(why));
        }
        tokio::select! {
            biased;
            () = disconnected.cancelled() => return Err(failed(DISCONNECTED)),
            () = tokio::time::sleep(LOOK) => {}
        }
    }
}

/// The booking has a slot: whoever waits for a word on it hears that now.
fn begin(shared: &Shared, key: &Key, selection: &Selection, opening: &Opening) {
    let facts = selection.facts(shared, key, (&opening.host, "", &opening.summary));
    let mut entries = (shared.bookings.live)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(entry) = entries
        .get_mut(key)
        .filter(|entry| entry.status == "pending")
    else {
        return;
    };
    let row = &opening.summary;
    entry.preparing = Some(Preparing {
        waited_ms: entry.started.elapsed().as_millis() as u64,
        since: Instant::now(),
        took_ms: None,
        stage: "asked",
        reason: None,
        device: json!({
            "host": row["host"], "platform": row["platform"], "kind": row["kind"],
            "model": row["model"], "osVersion": row["osVersion"],
        }),
    });
    entry.status = "preparing";
    entry.host = opening.host.clone();
    entry.facts = Some(facts);
    entry.places.clear();
    entry.openings.clear();
    entry.none = None;
    entry.observer.take();
    entry.note(shared);
}

fn change(shared: &Shared, key: &Key, how: impl FnOnce(&mut Preparing)) {
    let mut entries = (shared.bookings.live)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = entries.get_mut(key)
        && let Some(preparing) = &mut entry.preparing
    {
        how(preparing);
        entry.note(shared);
    }
}
