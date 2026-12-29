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
    /// Whether the Mac has as many devices of this kind as it may. The booking then stands in
    /// nobody's way: the slot is still open for a device of the other kind.
    pub full: bool,
    /// Whether the Mac says when that is so.
    pub tells_full: bool,
    /// Tells the slots of one Mac from those of another. Never shown to anybody.
    pub machine: String,
    /// When the Mac last said how loaded it is.
    pub reported: Option<Instant>,
    /// Since when the Mac offers it. Who has not looked since does not wait for it yet.
    pub since: Instant,
}

impl Opening {
    /// A slot of `machine`, which said how loaded it is at `reported`.
    #[cfg(test)]
    pub fn on(machine: &str, platform: &str, reported: Option<Instant>) -> Self {
        Self {
            host: format!("slot of {machine}"),
            entry: creation::Entry {
                platform: platform.into(),
                model_key: "example/phone".into(),
                name: "Phone".into(),
                form: None,
                os_version: "1".into(),
                abi: None,
                image: String::new(),
            },
            summary: Value::Null,
            open: true,
            full: false,
            tells_full: false,
            machine: machine.into(),
            reported,
            since: Instant::now(),
        }
    }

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
/// that fits, and one of a kind that the Mac has room for before one of the other. One rule for a
/// device that exists and one that does not.
pub(super) fn openings(
    shared: &Shared,
    makers: &[catalog::Maker],
    wanted: &choice::Wanted,
    selection: &Selection,
    refused: &HashSet<String>,
    capped: &HashSet<&str>,
) -> Vec<Opening> {
    let named = |entry: &creation::Entry| {
        (wanted.names.as_ref()).is_none_or(|names| names.fits(&entry.into()))
    };
    let mut found: Vec<Opening> = makers
        .iter()
        .filter(|maker| !refused.contains(&maker.id))
        .filter_map(|maker| {
            let report = &maker.catalog.report;
            let of = |full: bool, limited: bool| {
                (report.entries.iter())
                    .filter(move |entry| {
                        report.is_full(entry.kind()) == full
                            && capped.contains(entry.kind()) == limited
                    })
                    .filter(|entry| named(entry))
                    .find_map(|entry| {
                        let (mut summary, _) = maker.describe(shared, entry)?;
                        fits(wanted, selection, &summary).then(|| {
                            summary["sessionId"] = Value::Null;
                            summary["revision"] = Value::Null;
                            Opening {
                                host: maker.id.clone(),
                                entry: entry.clone(),
                                summary,
                                open: maker.is_open(entry),
                                full,
                                tells_full: report.kinds.contains_key(entry.kind()),
                                machine: (report.machine.clone())
                                    .unwrap_or_else(|| maker.id.clone()),
                                reported: maker.catalog.reported.map(Instant::from_std),
                                since: Instant::from_std(maker.catalog.since),
                            }
                        })
                    })
            };
            // Keep a capped kind when it is the only match, so the receipt can say why it waits.
            [false, true]
                .into_iter()
                .find_map(|limited| of(false, limited).or_else(|| of(true, limited)))
        })
        .collect();
    // An open slot first; the order of the Macs says nothing.
    found.sort_by(|a, b| b.open.cmp(&a.open).then_with(|| a.host.cmp(&b.host)));
    found
}

/// The Macs of `openings` whose slot a booking that is before `key` in line ([`Entry::before`])
/// waits for, or may turn out to: the slot is newer than its last look.
pub(super) fn ahead(shared: &Shared, key: &Key, openings: &[Opening]) -> HashSet<String> {
    let entries = (shared.bookings.live)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(own) = entries.get(key) else {
        return HashSet::new();
    };
    let before: Vec<&Entry> = entries
        .iter()
        .filter(|(other, entry)| *other != key && entry.status == "pending")
        .filter(|(_, entry)| entry.before(own) && !entry.unattended())
        .map(|(_, entry)| entry)
        .collect();
    let taken = |opening: &&Opening| before.iter().any(|entry| entry.wants_slot(opening));
    (openings.iter().filter(taken))
        .map(|opening| opening.host.clone())
        .collect()
}

/// Why the booking did not get the device.
pub(super) enum Unmade {
    End(End),
    /// The Mac had no room and began nothing. The booking has its place in line again.
    NoRoom(NoRoom),
}

/// What a Mac without room was asked for.
pub(super) struct NoRoom {
    reason: Failure,
    asked: Option<Preparing>,
}

impl NoRoom {
    /// The booking does not wait any longer: it ends as if the Mac had failed to make the device.
    pub fn give_up(self, shared: &Shared, key: &Key) -> End {
        let mut entries = (shared.bookings.live)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = entries.get_mut(key) {
            entry.preparing = self.asked.map(|mut asked| {
                asked.stage = "failed";
                asked.reason = Some(self.reason.name());
                asked
            });
        }
        ("unavailable", Code::CreateFailed)
    }
}

/// Waits until the Mac made the device and lists it, and takes it for the booking.
pub(super) async fn prepare<'a>(
    shared: &'a Arc<Shared>,
    names: &'a Names,
    key: &Key,
    selection: &Selection,
    slot: Slot<'a>,
    wanted: &choice::Wanted,
) -> Result<(Target, AgentLease<'a>), Unmade> {
    let Slot {
        opening,
        mut creation,
    } = slot;
    begin(shared, key, selection, &opening);
    let result = made(
        shared,
        names,
        key,
        selection,
        &opening,
        &mut creation,
        wanted,
    )
    .await;
    let refusal = match &*creation.progress.borrow() {
        Some(Progress::Failed { reason }) if creation.refused() && reason.is_no_room() => {
            Some(*reason)
        }
        _ => None,
    };
    // The Mac hears that nobody wants the device before the booking says that it ended.
    drop(creation);
    result.map_err(|(code, reason)| {
        if let Some(reason) = refusal {
            shared.bookings.shorts.refused(&opening, reason);
            let asked = back_in_line(shared, key, selection);
            return Unmade::NoRoom(NoRoom { reason, asked });
        }
        change(shared, key, |preparing| {
            preparing.stage = "failed";
            preparing.reason = Some(reason);
        });
        Unmade::End(("unavailable", code))
    })
}

/// The booking waits again, as it did before it had the slot.
fn back_in_line(shared: &Shared, key: &Key, selection: &Selection) -> Option<Preparing> {
    let facts = selection.facts(shared, key, ("", "", &Value::Null));
    let mut entries = (shared.bookings.live)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let entry = entries
        .get_mut(key)
        .filter(|entry| entry.status == "preparing")?;
    entry.status = "pending";
    entry.host.clear();
    entry.facts = Some(facts);
    entry.none = Some(Code::Held);
    // It has not seen any other Mac since it was asked for this one.
    entry.looked = Some(entry.started);
    let asked = entry.preparing.take();
    entry.note(shared);
    asked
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
    wanted: &choice::Wanted,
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
            shared.bookings.shorts.began(opening);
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
    entry.line = None;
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
