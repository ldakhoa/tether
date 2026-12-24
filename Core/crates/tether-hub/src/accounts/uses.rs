//! When each token was used last, so that forgotten ones can be found and revoked.
//!
//! A use is noted in memory with every request that carries a token, and written about once a
//! minute: a hub that is killed forgets at most the last minute. The hub keeps this only since a
//! certain day, and a token nobody used since then counts as unused from that day on, never from
//! before.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, params};

use super::{OPERATIONS_HASH, Team, administrator::ADMINISTRATOR_HASH};
use crate::fleet::now;
use crate::secrets;

#[derive(Debug, Default)]
pub(crate) struct TokenUses(Mutex<Uses>);

#[derive(Debug, Default)]
struct Uses {
    /// Since when uses are kept.
    since: i64,
    used: HashMap<String, i64>,
    /// The tokens whose use is not written yet.
    unsaved: HashSet<String>,
}

impl TokenUses {
    pub(crate) fn load(database: &Connection) -> rusqlite::Result<Self> {
        let mut used: HashMap<String, i64> = database
            .prepare("SELECT token,used FROM token_uses")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let since = used.remove("").unwrap_or_else(now);
        Ok(Self(Mutex::new(Uses {
            since,
            used,
            unsaved: HashSet::new(),
        })))
    }

    fn uses(&self) -> MutexGuard<'_, Uses> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Notes that token `id` was used `at`.
    pub(crate) fn note(&self, id: &str, at: i64) {
        let mut uses = self.uses();
        if uses.used.get(id).is_none_or(|used| *used < at) {
            uses.used.insert(id.to_owned(), at);
            uses.unsaved.insert(id.to_owned());
        }
    }

    /// When token `id` was used last, if it was since the hub keeps this.
    pub(crate) fn last(&self, id: &str) -> Option<i64> {
        self.uses().used.get(id).copied()
    }

    /// Since when a token has not been used: its last use, or else when it was made or when the
    /// hub began to keep uses, whichever came later.
    pub(crate) fn idle_since(&self, id: &str, created: Option<i64>) -> i64 {
        let uses = self.uses();
        match uses.used.get(id) {
            Some(used) => *used,
            None => uses.since.max(created.unwrap_or(0)),
        }
    }

    /// Writes what is new and forgets the tokens that are not in `known`, so that this never holds
    /// more than there are tokens.
    pub(crate) fn save(
        &self,
        database: &mut Connection,
        known: &HashSet<String>,
    ) -> rusqlite::Result<()> {
        let (unsaved, gone) = {
            let mut uses = self.uses();
            let gone: Vec<String> = (uses.used.keys())
                .filter(|id| !known.contains(*id))
                .cloned()
                .collect();
            for id in &gone {
                uses.used.remove(id);
                uses.unsaved.remove(id);
            }
            let unsaved: Vec<(String, i64)> = (std::mem::take(&mut uses.unsaved).into_iter())
                .filter_map(|id| Some((id.clone(), *uses.used.get(&id)?)))
                .collect();
            (unsaved, gone)
        };
        if unsaved.is_empty() && gone.is_empty() {
            return Ok(());
        }
        let written = (|| {
            let transaction = database.transaction()?;
            for (id, used) in &unsaved {
                transaction.execute(
                    "INSERT INTO token_uses VALUES (?1,?2)
                     ON CONFLICT (token) DO UPDATE SET used=max(used,excluded.used)",
                    params![id, used],
                )?;
            }
            for id in &gone {
                transaction.execute("DELETE FROM token_uses WHERE token=?1", [id])?;
            }
            transaction.commit()
        })();
        if written.is_err() {
            // The next try writes them, together with what came since. A token that is gone is
            // removed when the hub starts again and finds it unknown.
            let mut uses = self.uses();
            uses.unsaved.extend(unsaved.into_iter().map(|(id, _)| id));
        }
        written
    }
}

impl Team {
    /// The id of the token `bearer` is, whatever its kind, while it is not expired.
    pub(crate) fn token_named_by(&self, bearer: &str) -> Option<&str> {
        let hash = secrets::hash(bearer);
        (self.people.iter())
            .flat_map(|owner| owner.tokens.iter())
            .find(|token| {
                let stored = [OPERATIONS_HASH, ADMINISTRATOR_HASH]
                    .iter()
                    .find_map(|kind| token.hash.strip_prefix(kind))
                    .unwrap_or(&token.hash);
                stored == hash && token.expires.is_none_or(|until| until > now())
            })
            .map(|token| token.id.as_str())
    }

    pub(crate) fn token_ids(&self) -> HashSet<String> {
        (self.people.iter())
            .flat_map(|owner| owner.tokens.iter().map(|token| token.id.clone()))
            .collect()
    }
}

impl crate::fleet::Shared {
    /// Notes the use of the token a request carries, if it is one of this workspace.
    pub(crate) fn note_token(&self, bearer: &str) {
        // No token of this hub is that long, and hashing what someone sends costs time.
        if bearer.len() > 256 {
            return;
        }
        if let Some(id) = self.fleet().team.token_named_by(bearer) {
            self.token_uses.note(id, now());
        }
    }

    /// When a token was used last. A Mac's is its connection, so that is when the Mac was last
    /// seen: `connected` are the Macs here now and `seen` is when each was here last.
    pub(crate) fn token_last_used(
        &self,
        id: &str,
        host: Option<&str>,
        connected: &[String],
        seen: &HashMap<String, i64>,
    ) -> Option<i64> {
        match host {
            Some(host) if connected.iter().any(|other| other == host) => Some(now()),
            Some(host) => seen.get(host).copied(),
            None => self.token_uses.last(id),
        }
    }

    /// Writes the uses noted since the last time. Blocks on the database.
    pub(crate) fn save_token_uses(&self) -> rusqlite::Result<()> {
        // The registry is read before the database is taken, never while it is held.
        let known = self.fleet().team.token_ids();
        self.token_uses.save(&mut self.history.database(), &known)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_use_is_kept_over_a_restart_and_goes_with_its_token() {
        let folder = tempfile::tempdir().unwrap();
        let history = crate::history::History::open(folder.path(), 1_000).unwrap();
        let uses = TokenUses::load(&history.database()).unwrap();
        let began = uses.uses().since;
        assert!(
            began > 1_700_000_000,
            "the hub knows since when it keeps uses"
        );
        uses.note("a", 500);
        uses.note("a", 400);
        uses.note("b", 600);
        assert_eq!(uses.last("a"), Some(500), "the latest one counts");
        let both: HashSet<String> = ["a", "b"].map(String::from).into();
        uses.save(&mut history.database(), &both).unwrap();
        let read = TokenUses::load(&history.database()).unwrap();
        assert_eq!((read.last("a"), read.last("b")), (Some(500), Some(600)));
        assert_eq!(read.uses().since, began);

        // Token b was revoked.
        read.save(&mut history.database(), &["a".to_owned()].into())
            .unwrap();
        assert_eq!(read.last("b"), None);
        let read = TokenUses::load(&history.database()).unwrap();
        assert_eq!((read.last("a"), read.last("b")), (Some(500), None));
    }

    #[test]
    fn a_token_is_idle_from_what_is_known_and_never_from_before() {
        let uses = TokenUses(Mutex::new(Uses {
            since: 1_000,
            ..Uses::default()
        }));
        uses.note("used", 1_500);
        assert_eq!(uses.idle_since("used", Some(10)), 1_500);
        assert_eq!(uses.idle_since("old", Some(10)), 1_000);
        assert_eq!(uses.idle_since("older hub", None), 1_000);
        assert_eq!(uses.idle_since("new", Some(1_200)), 1_200);
    }

    #[test]
    fn a_failed_write_is_tried_again() {
        let folder = tempfile::tempdir().unwrap();
        let history = crate::history::History::open(folder.path(), 1_000).unwrap();
        let uses = TokenUses::load(&history.database()).unwrap();
        uses.note("a", 500);
        let known: HashSet<String> = ["a".to_owned()].into();
        let mut other = Connection::open_in_memory().unwrap();
        assert!(uses.save(&mut other, &known).is_err());
        uses.save(&mut history.database(), &known).unwrap();
        let read = TokenUses::load(&history.database()).unwrap();
        assert_eq!(read.last("a"), Some(500));
    }
}
