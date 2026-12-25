//! What the gateway remembers between two calls: which device a session looks at or holds, and
//! screenshots that wait to be fetched. All of it is in memory and belongs to one token.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ring::digest::{SHA256, digest};
use serde_json::Value;

use crate::hold::Held;

/// How long a session without a call is remembered.
const SESSION_LIFE: Duration = Duration::from_secs(30 * 60);
/// How long a screenshot waits to be fetched. The tool fetches it at once.
const FILE_LIFE: Duration = Duration::from_secs(2 * 60);
/// How long after a device was given back an `open` still waits for it: a Mac shuts down what it
/// started for the hold, which takes a while.
const RETURN_LIFE: Duration = Duration::from_secs(30);
const MAX_SESSIONS: usize = 1024;
/// The most sessions of one caller, so that nobody can take the room of everyone else.
const MAX_OWN_SESSIONS: usize = 64;
/// The most memory that waiting screenshots take, over all callers.
const MAX_FILES: usize = 64 * 1024 * 1024;
/// The most of it that one caller's take.
const MAX_OWN_FILES: usize = 16 * 1024 * 1024;

/// Who calls, without keeping the token itself. Tools name every session `default` unless told
/// otherwise, so a session's name alone does not tell two people apart.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Caller([u8; 32]);

impl Caller {
    pub fn new(token: &str) -> Self {
        let mut hash = [0; 32];
        hash.copy_from_slice(digest(&SHA256, token.as_bytes()).as_ref());
        Self(hash)
    }
}

/// One session. A command locks it from start to end, so a session does one thing at a time.
pub struct Session {
    /// The device it looks at.
    pub device: Option<String>,
    pub held: Option<Held>,
    /// The hold ended without a `close`. The session must not go on as if nothing had happened.
    pub ended: bool,
    /// The elements of the held device when they were last read, to tell what an action changed.
    pub seen: Vec<Value>,
    /// The device it gave back last, and when.
    returned: Option<(String, Instant)>,
    pub used: Instant,
}

impl Session {
    pub fn reset(&mut self) {
        *self = Self {
            returned: self.returned.take(),
            ..Self::default()
        };
    }

    fn is_empty(&self) -> bool {
        self.device.is_none() && self.held.is_none() && !self.ended && self.returning().is_none()
    }

    /// Gives the held device back, if there is one, and forgets the rest.
    pub async fn give_back(&mut self) {
        if let Some(held) = self.held.take() {
            held.release().await;
            self.returned = self.device.take().map(|device| (device, Instant::now()));
        }
        self.reset();
    }

    /// The device this session gave back so recently that its Mac may still be busy with it.
    pub fn returning(&self) -> Option<&str> {
        let (device, when) = self.returned.as_ref()?;
        (when.elapsed() < RETURN_LIFE).then_some(device)
    }
}

impl Default for Session {
    fn default() -> Self {
        Self {
            device: None,
            held: None,
            ended: false,
            seen: Vec::new(),
            returned: None,
            used: Instant::now(),
        }
    }
}

type Slot = Arc<tokio::sync::Mutex<Session>>;

struct File {
    caller: Caller,
    bytes: Vec<u8>,
    made: Instant,
}

#[derive(Default)]
pub struct Sessions {
    sessions: Mutex<HashMap<(Caller, String), Slot>>,
    files: Mutex<HashMap<String, File>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Sessions {
    /// The session `name` of `caller`, or nothing when there are too many sessions. Whoever asks
    /// calls [`Self::forget`] when the command is done.
    pub fn session(&self, caller: &Caller, name: &str) -> Option<Slot> {
        let mut sessions = lock(&self.sessions);
        let key = (caller.clone(), name.to_owned());
        if !sessions.contains_key(&key) {
            let own = sessions.keys().filter(|(owner, _)| owner == caller).count();
            if sessions.len() >= MAX_SESSIONS || own >= MAX_OWN_SESSIONS {
                return None;
            }
        }
        Some(sessions.entry(key).or_default().clone())
    }

    /// Forgets the session `name` of `caller` at once if it remembers nothing, such as one of a
    /// token the hub refused.
    pub fn forget(&self, caller: &Caller, name: &str) {
        let mut sessions = lock(&self.sessions);
        let key = (caller.clone(), name.to_owned());
        let empty = sessions.get(&key).is_some_and(|slot| {
            Arc::strong_count(slot) == 1 && slot.try_lock().is_ok_and(|session| session.is_empty())
        });
        if empty {
            sessions.remove(&key);
        }
    }

    /// Takes the devices of sessions that were quiet for `idle`, for the caller to give back, and
    /// forgets sessions and files nobody came back for. The tool keeps no connection open, so a
    /// tool that went away looks like one that is quiet.
    pub fn sweep(&self, idle: Duration) -> Vec<Held> {
        lock(&self.files).retain(|_, file| file.made.elapsed() < FILE_LIFE);
        let mut quiet = Vec::new();
        lock(&self.sessions).retain(|_, slot| {
            // Someone who has a copy of the slot is in a command, or about to start one.
            if Arc::strong_count(slot) > 1 {
                return true;
            }
            let Ok(mut session) = slot.try_lock() else {
                return true;
            };
            if session.held.is_some() && session.used.elapsed() >= idle {
                quiet.extend(session.held.take());
                session.ended = true;
            }
            session.held.is_some()
                || session.returning().is_some()
                || (session.device.is_some() || session.ended)
                    && session.used.elapsed() < SESSION_LIFE
        });
        quiet
    }

    /// Keeps a file for `caller` and returns its ID, or nothing when too much waits already.
    pub fn keep(&self, caller: &Caller, bytes: Vec<u8>) -> Option<String> {
        let mut files = lock(&self.files);
        files.retain(|_, file| file.made.elapsed() < FILE_LIFE);
        let waiting: usize = files.values().map(|file| file.bytes.len()).sum();
        let own: usize = (files.values())
            .filter(|file| file.caller == *caller)
            .map(|file| file.bytes.len())
            .sum();
        if waiting + bytes.len() > MAX_FILES || own + bytes.len() > MAX_OWN_FILES {
            return None;
        }
        let id = uuid::Uuid::new_v4().to_string();
        let file = File {
            caller: caller.clone(),
            bytes,
            made: Instant::now(),
        };
        files.insert(id.clone(), file);
        Some(id)
    }

    /// Hands a file out once, and only to the caller it was made for.
    pub fn take(&self, caller: &Caller, id: &str) -> Option<Vec<u8>> {
        let mut files = lock(&self.files);
        if files.get(id)?.caller != *caller {
            return None;
        }
        files.remove(id).map(|file| file.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn two_callers_with_the_same_session_name_share_nothing() {
        let sessions = Sessions::default();
        let (one, two) = (Caller::new("one"), Caller::new("two"));
        let slot = sessions.session(&one, "default").unwrap();
        slot.lock().await.device = Some("a".into());
        let other = sessions.session(&two, "default").unwrap();
        assert_eq!(other.lock().await.device, None);
        drop((slot, other));
        // A session that looks at a device is remembered, an empty one is not.
        sessions.sweep(Duration::ZERO);
        assert_eq!(lock(&sessions.sessions).len(), 1);

        let id = sessions.keep(&one, vec![1]).unwrap();
        assert_eq!(sessions.take(&two, &id), None);
        assert_eq!(sessions.take(&one, &id), Some(vec![1]));
        assert_eq!(sessions.take(&one, &id), None);
    }

    #[test]
    fn waiting_screenshots_take_a_bounded_amount_of_memory() {
        let sessions = Sessions::default();
        let caller = Caller::new("one");
        assert!(sessions.keep(&caller, vec![0; MAX_OWN_FILES]).is_some());
        assert!(sessions.keep(&caller, vec![0]).is_none());
        // Someone else still has room, until all of it is taken.
        for name in 1..MAX_FILES / MAX_OWN_FILES {
            let other = Caller::new(&name.to_string());
            assert!(sessions.keep(&other, vec![0; MAX_OWN_FILES]).is_some());
        }
        assert!(sessions.keep(&Caller::new("last"), vec![0]).is_none());
    }

    #[tokio::test]
    async fn nobody_takes_the_sessions_of_everyone_else() {
        let sessions = Sessions::default();
        let (one, two) = (Caller::new("one"), Caller::new("two"));
        for name in 0..MAX_OWN_SESSIONS {
            let slot = sessions.session(&one, &name.to_string()).unwrap();
            slot.lock().await.device = Some("a".into());
        }
        assert!(sessions.session(&one, "more").is_none());
        assert!(sessions.session(&one, "0").is_some());
        // One that remembers nothing goes at once, one that looks at a device stays.
        drop(sessions.session(&two, "default").unwrap());
        sessions.forget(&two, "default");
        sessions.forget(&one, "0");
        assert_eq!(lock(&sessions.sessions).len(), MAX_OWN_SESSIONS);
    }
}
