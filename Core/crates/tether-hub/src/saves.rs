//! The saves of held devices (`save_baseline`): what a booking's receipt says of one, from the
//! request until the pool of the device's Mac reports the end, and across a restart of the hub.
//!
//! The report comes with the pool's other events, over the connection of any worker of that pool
//! and possibly more than once. It is matched by the id the hub gave the save, which only that
//! Mac was sent, and changes a save that has not ended.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use rusqlite::{Connection, params};
use serde_json::{Value, json};
use tether_hub_link::baseline::{save::reason, valid_digest};
use tether_hub_link::protocol::{HostEvent, HostEventKind};

use crate::history::History;
use crate::secrets;

/// How long a save is remembered, in seconds.
const KEPT: i64 = 86_400;

const SAVING: &str = "saving";
const SAVED: &str = "saved";
const FAILED: &str = "failed";

/// A newer Mac can give a reason the hub does not yet know.
fn failure_reason(event: &HostEvent) -> Option<&str> {
    event
        .reason
        .as_deref()
        .filter(|word| reason::ALL.contains(word))
}

#[derive(Clone, Debug, PartialEq)]
struct Save {
    /// The booking, as `booking_requests` knows it.
    request: String,
    name: String,
    asked: i64,
    state: &'static str,
    reason: Option<String>,
    digest: Option<String>,
}

impl Save {
    fn shown(&self) -> Value {
        let mut shown = json!({"asked": self.name, "state": self.state});
        if let Some(reason) = &self.reason {
            shown["reason"] = reason.as_str().into();
        }
        if let Some(digest) = &self.digest {
            shown["digest"] = digest.as_str().into();
        }
        shown
    }
}

/// A validated answer. The booking still says `saving` until the write commits.
pub(crate) struct Answer {
    id: String,
    save: Save,
}

/// The saves of the last day, by the hub's id. The lock is a leaf.
#[derive(Default)]
pub(crate) struct Saves(Mutex<HashMap<String, Save>>);

impl Saves {
    pub(crate) fn load(database: &Connection, now: i64) -> rusqlite::Result<Self> {
        let mut query = database.prepare(
            "SELECT save,request,name,asked,state,reason,digest FROM baseline_saves WHERE asked>=?1",
        )?;
        let kept = query
            .query_map([now - KEPT], |row| {
                let state: String = row.get(4)?;
                // An older hub could persist a success without the version's digest.
                // Keep that request open to a complete report from the same save.
                let digest = row
                    .get::<_, Option<String>>(6)?
                    .filter(|value| state == SAVED && valid_digest(value));
                Ok((
                    row.get(0)?,
                    Save {
                        request: row.get(1)?,
                        name: row.get(2)?,
                        asked: row.get(3)?,
                        state: match state.as_str() {
                            SAVED if digest.is_some() => SAVED,
                            FAILED => FAILED,
                            _ => SAVING,
                        },
                        reason: row.get(5)?,
                        digest,
                    },
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self(Mutex::new(kept)))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Save>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Writes down that booking `request` asks to save its device as `name`, before the Mac is
    /// asked, and returns the save's id.
    pub(crate) fn begin(
        &self,
        history: &History,
        request: &str,
        name: &str,
        now: i64,
    ) -> rusqlite::Result<String> {
        // The link takes letters, digits and hyphens in an id.
        let id = secrets::random_secret().replace('_', "-");
        history.database().execute(
            "INSERT INTO baseline_saves(save,request,name,asked,state) VALUES(?1,?2,?3,?4,?5)",
            params![id, request, name, now, SAVING],
        )?;
        let mut kept = self.lock();
        kept.retain(|_, save| save.asked >= now - KEPT);
        kept.insert(
            id.clone(),
            Save {
                request: request.to_owned(),
                name: name.to_owned(),
                asked: now,
                state: SAVING,
                reason: None,
                digest: None,
            },
        );
        Ok(id)
    }

    /// The Mac refused: there never was a save.
    pub(crate) fn refused(&self, history: &History, id: &str) -> rusqlite::Result<()> {
        self.lock().remove(id);
        history
            .database()
            .execute("DELETE FROM baseline_saves WHERE save=?1", [id])?;
        Ok(())
    }

    /// Check a report without changing the booking. A stale or unrecognized answer
    /// needs no retry. Only an answer the hub asked for can require a write.
    pub(crate) fn answer(&self, event: &HostEvent, now: i64) -> Option<Answer> {
        if event.event != HostEventKind::BaselineSaveEnded {
            return None;
        }
        let told = event.more.as_deref()?;
        let id = told.save.as_deref()?;
        let mut save = self.lock().get(id)?.clone();
        if save.state != SAVING
            || save.asked < now - KEPT
            || told.baseline.as_deref() != Some(save.name.as_str())
        {
            return None;
        }
        if event.reason.as_deref() == Some(SAVED) {
            let digest = told.digest.as_deref().filter(|value| valid_digest(value))?;
            save.state = SAVED;
            save.reason = None;
            save.digest = Some(digest.to_owned());
        } else {
            save.state = FAILED;
            save.digest = None;
            save.reason = failure_reason(event).map(str::to_owned);
        }
        Some(Answer {
            id: id.to_owned(),
            save,
        })
    }

    /// One transaction per report. Keep the database turn until the committed
    /// answers are visible, so a concurrent report cannot replace one of them.
    /// Never hold the map lock during a database operation.
    pub(crate) fn write(&self, history: &History, answers: Vec<Answer>) -> rusqlite::Result<()> {
        let mut db = history.database();
        let mut seen = HashSet::new();
        let mut written = Vec::new();
        let transaction = db.transaction()?;
        for answer in answers {
            let Answer { id, save } = &answer;
            // Another link may have finished this save while we waited for the database.
            if !seen.insert(id.clone())
                || self
                    .lock()
                    .get(id)
                    .is_none_or(|current| current.state != SAVING)
            {
                continue;
            }
            let changed = transaction.execute(
                "UPDATE baseline_saves SET state=?2, reason=?3, digest=?4 WHERE save=?1",
                params![id, save.state, save.reason, save.digest],
            )?;
            if changed == 1 {
                written.push(answer);
            } else if transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM baseline_saves WHERE save=?1)",
                [id],
                |row| row.get::<_, bool>(0),
            )? {
                // An absent row may have expired during the database wait. A
                // still-present request must have been updated before replying.
                return Err(rusqlite::Error::StatementChangedRows(changed));
            }
        }
        transaction.commit()?;
        let mut kept = self.lock();
        for Answer { id, save } in written {
            // A refusal must never be undone by a report already in flight.
            if let Some(current) = kept.get_mut(&id) {
                *current = save;
            }
        }
        Ok(())
    }

    /// What a receipt says of save `id`.
    pub(crate) fn shown(&self, id: &str, now: i64) -> Option<Value> {
        self.lock()
            .get(id)
            .filter(|save| save.asked >= now - KEPT)
            .map(Save::shown)
    }

    /// The journal must agree with the booking even if two links race to report a save.
    /// Reports without a matching request still follow the ordinary journal rules.
    pub(crate) fn agrees(&self, event: &HostEvent) -> bool {
        if event.event != HostEventKind::BaselineSaveEnded {
            return true;
        }
        let Some(told) = event.more.as_deref() else {
            return true;
        };
        let Some(id) = told.save.as_deref() else {
            return true;
        };
        let kept = self.lock();
        let Some(save) = kept.get(id) else {
            return true;
        };
        if told.baseline.as_deref() != Some(save.name.as_str()) {
            return false;
        }
        if event.reason.as_deref() == Some(SAVED) {
            save.state == SAVED && told.digest == save.digest
        } else {
            save.state == FAILED && failure_reason(event) == save.reason.as_deref()
        }
    }

    /// What a receipt says of the save of booking `request`, when the hub knows nothing else of
    /// the booking.
    pub(crate) fn shown_of(&self, request: &str, now: i64) -> Option<Value> {
        let kept = self.lock();
        let matching: Vec<_> = kept
            .values()
            .filter(|save| save.asked >= now - KEPT && save.request == request)
            .collect();
        // Only a refusal leaves the hold open for another save. If deleting the
        // refused row failed, the pool's answer identifies the one that began.
        let mut ended = matching.iter().filter(|save| save.state != SAVING);
        if let Some(result) = ended.next() {
            return ended.next().is_none().then(|| result.shown());
        }
        // The clock resolves only seconds. Keep every id open for a report
        // without guessing the version when the latest requests disagree.
        let latest = matching.iter().max_by_key(|save| save.asked)?;
        matching
            .iter()
            .all(|save| save.asked != latest.asked || save == latest)
            .then(|| latest.shown())
    }
}

pub(crate) fn prune(database: &Connection, now: i64) -> rusqlite::Result<()> {
    database.execute("DELETE FROM baseline_saves WHERE asked<?1", [now - KEPT])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_hub_link::protocol::More;

    const NOW: i64 = 1_800_000_000;

    fn end(id: &str, name: &str, reason: &str) -> HostEvent {
        HostEvent {
            reason: Some(reason.into()),
            more: Some(Box::new(More {
                baseline: Some(name.into()),
                save: Some(id.into()),
                digest: (reason == SAVED).then(|| "ab".repeat(32)),
                ..Default::default()
            })),
            ..HostEvent::new(HostEventKind::BaselineSaveEnded, NOW)
        }
    }

    fn report(saves: &Saves, history: &History, event: &HostEvent) -> Option<String> {
        let answer = saves.answer(event, NOW)?;
        let id = answer.id.clone();
        saves.write(history, vec![answer]).unwrap();
        Some(id)
    }

    #[test]
    fn an_incomplete_success_cannot_replace_the_original_save_receipt() {
        let folder = tempfile::tempdir().unwrap();
        let history = History::open(folder.path(), NOW).unwrap();
        let saves = Saves::load(&history.database(), NOW).unwrap();
        let id = saves.begin(&history, "one", "shop@1", NOW).unwrap();
        let waiting = json!({"asked": "shop@1", "state": "saving"});
        for digest in [None, Some("ac".repeat(31)), Some("g".repeat(64))] {
            let mut incomplete = end(&id, "shop@1", SAVED);
            incomplete.more.as_mut().unwrap().digest = digest;
            assert_eq!(report(&saves, &history, &incomplete), None);
            assert_eq!(saves.shown(&id, NOW), Some(waiting.clone()));
        }
        // An older hub can have stored the success word without the version's digest.
        history
            .database()
            .execute(
                "UPDATE baseline_saves SET state='saved', digest=NULL WHERE save=?1",
                [&id],
            )
            .unwrap();
        let again = Saves::load(&history.database(), NOW).unwrap();
        assert_eq!(again.shown_of("one", NOW), Some(waiting));
        assert_eq!(
            report(&again, &history, &end(&id, "shop@1", SAVED)),
            Some(id.clone())
        );
        assert_eq!(again.shown(&id, NOW).unwrap()["digest"], "ab".repeat(32));
        assert_eq!(
            report(&again, &history, &end(&id, "shop@1", "interrupted")),
            None
        );
    }

    #[test]
    fn save_receipts_expire_without_another_save_or_restart() {
        let folder = tempfile::tempdir().unwrap();
        let history = History::open(folder.path(), NOW).unwrap();
        let saves = Saves::load(&history.database(), NOW).unwrap();
        let id = saves.begin(&history, "one", "shop@1", NOW).unwrap();
        let last = NOW + KEPT;
        let waiting = json!({"asked": "shop@1", "state": "saving"});
        assert_eq!(saves.shown(&id, last), Some(waiting.clone()));
        assert_eq!(saves.shown_of("one", last), Some(waiting));
        // Both the live receipt and the lookup by booking respect the same cutoff.
        assert_eq!(saves.shown(&id, last + 1), None);
        assert_eq!(saves.shown_of("one", last + 1), None);
    }

    #[test]
    fn a_save_ends_once_and_a_hub_that_starts_again_knows_how() {
        let folder = tempfile::tempdir().unwrap();
        let history = History::open(folder.path(), NOW).unwrap();
        let saves = Saves::load(&history.database(), NOW).unwrap();
        let first = saves.begin(&history, "one", "shop@1", NOW).unwrap();
        let second = saves.begin(&history, "two", "shop@2", NOW).unwrap();
        assert!(tether_hub_link::protocol::event_word(&first), "{first}");
        let saving = json!({"asked": "shop@1", "state": "saving"});
        assert_eq!(saves.shown(&first, NOW), Some(saving.clone()));

        // Not this hub's id, and not the name it asked for.
        assert_eq!(
            report(&saves, &history, &end("other", "shop@1", SAVED)),
            None
        );
        assert_eq!(
            report(&saves, &history, &end(&first, "shop@2", SAVED)),
            None
        );
        let mut nameless = end(&first, "shop@1", SAVED);
        nameless.event = HostEventKind::BaselineSaved;
        assert_eq!(report(&saves, &history, &nameless), None);
        assert_eq!(saves.shown(&first, NOW), Some(saving));

        assert_eq!(
            report(&saves, &history, &end(&first, "shop@1", SAVED)),
            Some(first.clone())
        );
        // The pool sends an event again until it knows that the hub has it.
        assert_eq!(
            report(&saves, &history, &end(&first, "shop@1", SAVED)),
            None
        );
        assert_eq!(
            report(&saves, &history, &end(&first, "shop@1", reason::NO_ROOM)),
            None
        );
        assert!(report(&saves, &history, &end(&second, "shop@2", "A sentence.")).is_some());

        let again = Saves::load(&history.database(), NOW).unwrap();
        assert_eq!(
            again.shown_of("one", NOW),
            Some(json!({"asked": "shop@1", "state": "saved", "digest": "ab".repeat(32)}))
        );
        assert_eq!(
            again.shown_of("two", NOW),
            Some(json!({"asked": "shop@2", "state": "failed"}))
        );
        assert_eq!(again.shown_of("three", NOW), None);
    }

    #[test]
    fn save_receipts_recheck_answers_queued_before_another_report_or_a_refusal() {
        let folder = tempfile::tempdir().unwrap();
        let history = History::open(folder.path(), NOW).unwrap();
        let saves = Saves::load(&history.database(), NOW).unwrap();
        let first = saves.begin(&history, "one", "shop@1", NOW).unwrap();
        let refused = saves.begin(&history, "two", "shop@2", NOW).unwrap();
        let success = || saves.answer(&end(&first, "shop@1", SAVED), NOW).unwrap();
        let failed = saves
            .answer(&end(&first, "shop@1", reason::NO_ROOM), NOW)
            .unwrap();
        let late = vec![
            success(),
            saves.answer(&end(&refused, "shop@2", SAVED), NOW).unwrap(),
        ];
        // The first valid answer within a report wins. A second link can have
        // validated an answer before either the first report or a refusal commits.
        saves.write(&history, vec![failed, success()]).unwrap();
        saves.refused(&history, &refused).unwrap();
        saves.write(&history, late).unwrap();
        let reloaded = Saves::load(&history.database(), NOW).unwrap();
        for receipts in [&saves, &reloaded] {
            assert_eq!(
                receipts.shown(&first, NOW).unwrap()["reason"],
                reason::NO_ROOM
            );
            assert_eq!(receipts.shown(&refused, NOW), None);
        }
    }

    #[test]
    fn a_failed_refusal_cleanup_cannot_hide_a_save_in_the_same_second() {
        let folder = tempfile::tempdir().unwrap();
        let history = History::open(folder.path(), NOW).unwrap();
        let saves = Saves::load(&history.database(), NOW).unwrap();
        let refused = saves.begin(&history, "one", "shop@1", NOW).unwrap();
        history
            .database()
            .execute_batch("PRAGMA query_only=ON")
            .unwrap();
        assert!(saves.refused(&history, &refused).is_err());
        history
            .database()
            .execute_batch("PRAGMA query_only=OFF")
            .unwrap();
        assert_eq!(saves.shown_of("one", NOW), None);

        let id = saves.begin(&history, "one", "shop@2", NOW).unwrap();
        let waiting = json!({"asked": "shop@2", "state": "saving"});
        assert_eq!(saves.shown_of("one", NOW), Some(waiting.clone()));
        let again = Saves::load(&history.database(), NOW).unwrap();
        assert_eq!(
            again.shown_of("one", NOW),
            None,
            "no way to tell which began"
        );
        assert_eq!(again.shown(&id, NOW), Some(waiting));
        assert_eq!(
            report(&again, &history, &end(&id, "shop@2", SAVED)),
            Some(id.clone())
        );

        let reloaded = Saves::load(&history.database(), NOW).unwrap();
        for receipts in [&again, &reloaded] {
            assert_eq!(
                receipts.shown_of("one", NOW),
                Some(json!({"asked": "shop@2", "state": "saved", "digest": "ab".repeat(32)}))
            );
        }
    }

    #[test]
    fn a_restarted_receipt_needs_one_result_or_an_unambiguous_latest_request() {
        let folder = tempfile::tempdir().unwrap();
        let history = History::open(folder.path(), NOW).unwrap();
        history
            .database()
            .execute(
                "INSERT INTO baseline_saves(save,request,name,asked,state,reason) VALUES
                 ('first','one','shop@1',?1,'failed','not_quiet'),
                 ('second','one','shop@2',?1+1,'saving',NULL),
                 ('third','two','shop@1',?1,'saving',NULL),
                 ('fourth','two','shop@2',?1+1,'saving',NULL),
                 ('fifth','two','shop@2',?1+1,'saving',NULL),
                 ('sixth','three','shop@1',?1,'failed','not_quiet'),
                 ('seventh','three','shop@2',?1+1,'failed','not_quiet')",
                [NOW],
            )
            .unwrap();
        let saves = Saves::load(&history.database(), NOW + 1).unwrap();
        assert_eq!(
            saves.shown_of("one", NOW + 1),
            Some(json!({"asked": "shop@1", "state": "failed", "reason": reason::NOT_QUIET}))
        );
        let waiting = json!({"asked": "shop@2", "state": "saving"});
        assert_eq!(saves.shown("second", NOW + 1), Some(waiting.clone()));
        assert_eq!(saves.shown_of("two", NOW + 1), Some(waiting));
        assert_eq!(saves.shown_of("three", NOW + 1), None);
        for id in ["sixth", "seventh"] {
            assert_eq!(saves.shown(id, NOW + 1).unwrap()["state"], "failed");
        }
    }

    #[test]
    fn a_refused_save_leaves_nothing_and_an_open_one_goes_on_after_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let history = History::open(folder.path(), NOW).unwrap();
        let saves = Saves::load(&history.database(), NOW).unwrap();
        let refused = saves.begin(&history, "one", "shop@1", NOW).unwrap();
        saves.refused(&history, &refused).unwrap();
        assert_eq!(saves.shown_of("one", NOW), None);
        let open = saves.begin(&history, "one", "shop@1", NOW).unwrap();

        let again = Saves::load(&history.database(), NOW).unwrap();
        assert_eq!(again.shown(&refused, NOW), None);
        let failed = end(&open, "shop@1", reason::NOT_QUIET);
        assert!(report(&again, &history, &failed).is_some());
        assert_eq!(
            again.shown_of("one", NOW),
            Some(json!({"asked": "shop@1", "state": "failed", "reason": reason::NOT_QUIET}))
        );

        prune(&history.database(), NOW + KEPT + 1).unwrap();
        let later = Saves::load(&history.database(), NOW).unwrap();
        assert_eq!(later.shown_of("one", NOW), None);
    }
}
