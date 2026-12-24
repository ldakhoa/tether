//! The saves of held devices (`save_baseline`): what a booking's receipt says of one, from the
//! request until the pool of the device's Mac reports the end, and across a restart of the hub.
//!
//! The report comes with the pool's other events, over the connection of any worker of that pool
//! and possibly more than once. It is matched by the id the hub gave the save, which only that
//! Mac was sent, and changes a save that has not ended.

use std::collections::HashMap;
use std::sync::Mutex;

use rusqlite::{Connection, params};
use serde_json::{Value, json};
use tether_hub_link::baseline::save::reason;
use tether_hub_link::protocol::{HostEvent, HostEventKind};

use crate::history::History;
use crate::secrets;

/// How long a save is remembered, in seconds.
const KEPT: i64 = 86_400;

const SAVING: &str = "saving";
const SAVED: &str = "saved";
const FAILED: &str = "failed";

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
                Ok((
                    row.get(0)?,
                    Save {
                        request: row.get(1)?,
                        name: row.get(2)?,
                        asked: row.get(3)?,
                        state: match state.as_str() {
                            SAVED => SAVED,
                            FAILED => FAILED,
                            _ => SAVING,
                        },
                        reason: row.get(5)?,
                        digest: row.get(6)?,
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

    /// Takes the end of a save from what a Mac reports, and returns its id when that is news.
    /// [`Self::write`] stores it.
    pub(crate) fn ended(&self, event: &HostEvent) -> Option<String> {
        if event.event != HostEventKind::BaselineSaveEnded {
            return None;
        }
        let told = event.more.as_deref()?;
        let id = told.save.as_deref()?;
        let mut kept = self.lock();
        let save = kept.get_mut(id)?;
        if save.state != SAVING || told.baseline.as_deref() != Some(save.name.as_str()) {
            return None;
        }
        if event.reason.as_deref() == Some(SAVED) {
            save.state = SAVED;
            save.digest = told.digest.clone().filter(|digest| {
                digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
            });
        } else {
            save.state = FAILED;
            // Another word is a newer Mac's, or none of ours.
            save.reason = (event.reason.as_deref())
                .filter(|word| reason::ALL.contains(word))
                .map(str::to_owned);
        }
        Some(id.to_owned())
    }

    /// Stores how save `id` ended.
    pub(crate) fn write(&self, history: &History, id: &str) -> rusqlite::Result<()> {
        let Some(save) = self.lock().get(id).cloned() else {
            return Ok(());
        };
        history.database().execute(
            "UPDATE baseline_saves SET state=?2, reason=?3, digest=?4 WHERE save=?1",
            params![id, save.state, save.reason, save.digest],
        )?;
        Ok(())
    }

    /// What a receipt says of save `id`.
    pub(crate) fn shown(&self, id: &str) -> Option<Value> {
        self.lock().get(id).map(Save::shown)
    }

    /// What a receipt says of the save of booking `request`, when the hub knows nothing else of
    /// the booking.
    pub(crate) fn shown_of(&self, request: &str) -> Option<Value> {
        let kept = self.lock();
        kept.values()
            .find(|save| save.request == request)
            .map(Save::shown)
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

    #[test]
    fn a_save_ends_once_and_a_hub_that_starts_again_knows_how() {
        let folder = tempfile::tempdir().unwrap();
        let history = History::open(folder.path(), NOW).unwrap();
        let saves = Saves::load(&history.database(), NOW).unwrap();
        let first = saves.begin(&history, "one", "shop@1", NOW).unwrap();
        let second = saves.begin(&history, "two", "shop@2", NOW).unwrap();
        assert!(tether_hub_link::protocol::event_word(&first), "{first}");
        let saving = json!({"asked": "shop@1", "state": "saving"});
        assert_eq!(saves.shown(&first), Some(saving.clone()));

        // Not this hub's id, and not the name it asked for.
        assert_eq!(saves.ended(&end("other", "shop@1", SAVED)), None);
        assert_eq!(saves.ended(&end(&first, "shop@2", SAVED)), None);
        let mut nameless = end(&first, "shop@1", SAVED);
        nameless.event = HostEventKind::BaselineSaved;
        assert_eq!(saves.ended(&nameless), None);
        assert_eq!(saves.shown(&first), Some(saving));

        assert_eq!(
            saves.ended(&end(&first, "shop@1", SAVED)),
            Some(first.clone())
        );
        // The pool sends an event again until it knows that the hub has it.
        assert_eq!(saves.ended(&end(&first, "shop@1", SAVED)), None);
        assert_eq!(saves.ended(&end(&first, "shop@1", reason::NO_ROOM)), None);
        saves.write(&history, &first).unwrap();
        assert!(
            saves
                .ended(&end(&second, "shop@2", "A sentence."))
                .is_some()
        );
        saves.write(&history, &second).unwrap();

        let again = Saves::load(&history.database(), NOW).unwrap();
        assert_eq!(
            again.shown_of("one"),
            Some(json!({"asked": "shop@1", "state": "saved", "digest": "ab".repeat(32)}))
        );
        assert_eq!(
            again.shown_of("two"),
            Some(json!({"asked": "shop@2", "state": "failed"}))
        );
        assert_eq!(again.shown_of("three"), None);
    }

    #[test]
    fn a_refused_save_leaves_nothing_and_an_open_one_goes_on_after_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let history = History::open(folder.path(), NOW).unwrap();
        let saves = Saves::load(&history.database(), NOW).unwrap();
        let refused = saves.begin(&history, "one", "shop@1", NOW).unwrap();
        saves.refused(&history, &refused).unwrap();
        assert_eq!(saves.shown_of("one"), None);
        let open = saves.begin(&history, "one", "shop@1", NOW).unwrap();

        let again = Saves::load(&history.database(), NOW).unwrap();
        assert_eq!(again.shown(&refused), None);
        let failed = end(&open, "shop@1", reason::NOT_QUIET);
        assert!(again.ended(&failed).is_some());
        assert_eq!(
            again.shown_of("one"),
            Some(json!({"asked": "shop@1", "state": "failed", "reason": reason::NOT_QUIET}))
        );

        prune(&history.database(), NOW + KEPT + 1).unwrap();
        let later = Saves::load(&history.database(), NOW).unwrap();
        assert_eq!(later.shown_of("one"), None);
    }
}
