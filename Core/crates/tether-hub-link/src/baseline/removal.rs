//! Removing a version of a pool's baselines when an administrator of the hub asks for it.
//!
//! The worker the hub asks owns one slot and never the pool, so it leaves the request in a private
//! folder of the pool ([`FOLDER`]) and waits for the word of the supervisor, which removes the
//! version with the checks of `tether-fleet baseline remove`. The folder is there only while the
//! workers file allows this (`remote_remove`): without it a pool takes no request, and the hub is
//! told so in each worker's report ([`super::report::Report::removes`]).
//!
//! Each request is one file, written whole. The supervisor deletes it before it does anything, so
//! a request is carried out at most once, and never when it is older than [`OLDEST`].

use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::fs::{AtFlags, CWD, Dir, fstat, unlinkat};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::{
    close_folder, open_folder, private_dir, private_file, read_json, version, write_whole,
};
use crate::protocol::event_word;

/// The folder in the pool. Tether's own names there begin with `.tether-`.
pub const FOLDER: &str = ".tether-removals";
/// How long a worker waits for the supervisor before it says [`Answer::Pending`].
pub const PATIENCE: Duration = Duration::from_secs(30);
/// A request this old is dropped: whoever asked has long looked elsewhere.
pub const OLDEST: Duration = Duration::from_secs(600);
/// The most requests that wait in one pool.
pub const WAITING: usize = 16;
/// How often a worker looks for the answer.
const LOOK: Duration = Duration::from_millis(200);
/// How long the pool remembers which request removed a version. The next report about the pool
/// takes the word along, once a worker runs that sends one.
const REMEMBERED: Duration = Duration::from_secs(24 * 3600);
const ORDER: &str = ".order";
const ANSWER: &str = ".answer";
const ASKED: &str = ".asked";
const LIMIT: u64 = 1024;

/// What became of a request.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Removed,
    /// A slot, a preparation or a workers file uses the version.
    InUse,
    /// The pool's workers file does not allow it.
    NotAllowed,
    NoSuchVersion,
    /// The supervisor has not answered yet. It may still remove the version within [`OLDEST`].
    Pending,
    /// It could not be done, or the answer is one this version does not know.
    #[serde(other)]
    Failed,
}

impl Answer {
    pub fn word(self) -> &'static str {
        match self {
            Self::Removed => "removed",
            Self::InUse => "in_use",
            Self::NotAllowed => "not_allowed",
            Self::NoSuchVersion => "no_such_version",
            Self::Pending => "pending",
            Self::Failed => "failed",
        }
    }
}

/// One request.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    version: u32,
    /// `name@version`.
    pub baseline: String,
    /// The hub's own word for the request. It names the files and comes back in the event of the
    /// removal, so that the hub's history says who asked.
    asked: String,
    /// In seconds since 1970.
    at: i64,
}

impl Order {
    fn valid(&self) -> bool {
        self.version == 1 && version(&self.baseline).is_ok() && event_word(&self.asked)
    }
}

fn folder(pool: &Path) -> PathBuf {
    pool.join(FOLDER)
}

fn now() -> i64 {
    crate::device_events::seconds_since_1970()
}

fn drop_file(pool: &Path, name: &str) {
    let _ = unlinkat(CWD, folder(pool).join(name), AtFlags::empty());
}

fn read<T: DeserializeOwned>(pool: &Path, name: &str) -> Option<T> {
    read_json(&folder(pool), name, LIMIT)
}

/// The folder's files whose name ends with `ending`, with the time each was written.
fn files(pool: &Path, ending: &str) -> Vec<(String, i64)> {
    let Ok(dir) = private_dir(CWD, &folder(pool)) else {
        return Vec::new();
    };
    let Ok(entries) = Dir::read_from(&dir) else {
        return Vec::new();
    };
    let mut found: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str().ok()?.to_owned();
            let written = fstat(private_file(&dir, &name).ok()?).ok()?.st_mtime;
            name.ends_with(ending).then_some((name, written as i64))
        })
        .collect();
    found.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
    found
}

/// Takes requests from now on. Only the pool's supervisor calls this, and [`close`].
pub fn open(pool: &Path) -> Result<(), &'static str> {
    if open_folder(&folder(pool)) {
        Ok(())
    } else {
        Err("The pool's folder for removals cannot be made, or is not private.")
    }
}

/// Takes no more requests, and forgets those that wait.
pub fn close(pool: &Path) {
    close_folder(&folder(pool));
}

/// Whether the pool takes requests now.
pub fn accepts(pool: &Path) -> bool {
    private_dir(CWD, &folder(pool)).is_ok()
}

/// A worker's part: leaves the request and waits for what the supervisor says.
pub async fn ask(pool: &Path, baseline: String, asked: String) -> Answer {
    if !accepts(pool) {
        return Answer::NotAllowed;
    }
    let order = Order {
        version: 1,
        baseline,
        asked,
        at: now(),
    };
    if !order.valid() || files(pool, ORDER).len() >= WAITING {
        return Answer::Failed;
    }
    let written = serde_json::to_vec(&order)
        .is_ok_and(|bytes| write_whole(&folder(pool), &format!("{}{ORDER}", order.asked), &bytes));
    if !written {
        return Answer::Failed;
    }
    let until = Instant::now() + PATIENCE;
    let answer = format!("{}{ANSWER}", order.asked);
    loop {
        if let Some(said) = read(pool, &answer) {
            drop_file(pool, &answer);
            return said;
        }
        // The owner took the permission back meanwhile, and the request went with the folder.
        if !accepts(pool) {
            return Answer::NotAllowed;
        }
        if Instant::now() >= until {
            return Answer::Pending;
        }
        tokio::time::sleep(LOOK).await;
    }
}

/// Whether a request waits.
pub fn waiting(pool: &Path) -> bool {
    !files(pool, ORDER).is_empty()
}

/// The oldest request, taken out of the folder before it is returned. What is too old or no
/// request goes unanswered, and so do answers nobody fetched.
pub fn take(pool: &Path) -> Option<Order> {
    take_at(pool, now())
}

fn take_at(pool: &Path, now: i64) -> Option<Order> {
    let old = |written: i64, most: Duration| written.abs_diff(now) > most.as_secs();
    for (name, _) in files(pool, ANSWER)
        .iter()
        .filter(|(_, written)| old(*written, OLDEST))
    {
        drop_file(pool, name);
    }
    for (name, _) in files(pool, ASKED)
        .iter()
        .filter(|(_, written)| old(*written, REMEMBERED))
    {
        drop_file(pool, name);
    }
    for (name, _) in files(pool, ORDER) {
        let order = read::<Order>(pool, &name);
        // A request that cannot be taken away would be carried out again and again.
        if unlinkat(CWD, folder(pool).join(&name), AtFlags::empty()).is_err() {
            continue;
        }
        if let Some(order) = order.filter(|order| {
            order.valid() && name == format!("{}{ORDER}", order.asked) && !old(order.at, OLDEST)
        }) {
            return Some(order);
        }
    }
    None
}

/// Remembers, before the version goes, which request removes it. False when that failed.
pub fn remember(pool: &Path, order: &Order) -> bool {
    let name = format!("{}{ASKED}", order.baseline);
    serde_json::to_vec(&order.asked).is_ok_and(|bytes| write_whole(&folder(pool), &name, &bytes))
}

/// Takes back [`remember`] when the version stayed.
pub fn forget(pool: &Path, order: &Order) {
    drop_file(pool, &format!("{}{ASKED}", order.baseline));
}

/// Leaves what became of the request for the worker that asked.
pub fn answer(pool: &Path, order: &Order, answer: Answer) {
    if let Ok(bytes) = serde_json::to_vec(&answer) {
        write_whole(&folder(pool), &format!("{}{ANSWER}", order.asked), &bytes);
    }
}

/// The hub's word for the request that removed `baseline`, once. None when somebody at the Mac
/// removed it.
pub(super) fn asked_for(pool: &Path, baseline: &str) -> Option<String> {
    version(baseline).ok()?;
    let name = format!("{baseline}{ASKED}");
    let asked = read::<String>(pool, &name);
    drop_file(pool, &name);
    asked.filter(|asked| event_word(asked))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn a_pool() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        root
    }

    fn order(asked: &str, at: i64) -> Order {
        Order {
            version: 1,
            baseline: "shop@1".into(),
            asked: asked.into(),
            at,
        }
    }

    fn leave(pool: &Path, name: &str, order: &Order) {
        let bytes = serde_json::to_vec(order).unwrap();
        assert!(write_whole(&folder(pool), name, &bytes));
    }

    #[tokio::test]
    async fn a_pool_that_was_not_opened_takes_no_request() {
        let root = a_pool();
        assert!(!accepts(root.path()));
        let said = ask(root.path(), "shop@1".into(), "r1".into()).await;
        assert_eq!(said, Answer::NotAllowed);
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_is_taken_once_and_its_answer_reaches_who_asked() {
        let root = a_pool();
        let pool = root.path().to_owned();
        open(&pool).unwrap();
        let asking = tokio::spawn({
            let pool = pool.clone();
            async move { ask(&pool, "shop@1".into(), "r1".into()).await }
        });
        while !waiting(&pool) {
            tokio::task::yield_now().await;
        }
        let taken = take(&pool).unwrap();
        assert_eq!(taken.baseline, "shop@1");
        assert_eq!(take(&pool), None);
        assert!(remember(&pool, &taken));
        answer(&pool, &taken, Answer::Removed);
        assert_eq!(asking.await.unwrap(), Answer::Removed);
        assert_eq!(asked_for(&pool, "shop@1").as_deref(), Some("r1"));
        assert_eq!(asked_for(&pool, "shop@1"), None);
        assert_eq!(std::fs::read_dir(folder(&pool)).unwrap().count(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_supervisor_the_answer_is_that_it_is_pending() {
        let root = a_pool();
        open(root.path()).unwrap();
        let said = ask(root.path(), "shop@1".into(), "r1".into()).await;
        assert_eq!(said, Answer::Pending);
        // A supervisor that starts soon still finds it.
        assert!(take(root.path()).is_some());
    }

    #[tokio::test]
    async fn what_is_no_request_is_neither_left_nor_carried_out() {
        let root = a_pool();
        let pool = root.path();
        open(pool).unwrap();
        for (baseline, asked) in [("../shop@1", "r1"), ("shop", "r1"), ("shop@1", "../r1")] {
            let said = ask(pool, baseline.into(), asked.into()).await;
            assert_eq!(said, Answer::Failed, "{baseline} {asked}");
        }
        assert!(!waiting(pool));
        let long_ago = 1_000 + OLDEST.as_secs() as i64 + 1;
        leave(pool, "r1.order", &order("r1", 1_000));
        assert_eq!(take_at(pool, long_ago), None);
        // Under a name that is not its own the answer would go to somebody else.
        leave(pool, "r2.order", &order("r1", 1_000));
        assert_eq!(take_at(pool, 1_000), None);
        assert!(!waiting(pool), "both are gone");
        for n in 0..WAITING {
            leave(
                pool,
                &format!("w{n}.order"),
                &order(&format!("w{n}"), now()),
            );
        }
        let said = ask(pool, "shop@1".into(), "r3".into()).await;
        assert_eq!(said, Answer::Failed);
        close(pool);
        assert!(!accepts(pool) && !waiting(pool));
    }

    #[test]
    fn an_answer_of_a_later_version_is_a_failure() {
        for answer in [
            Answer::Removed,
            Answer::InUse,
            Answer::NotAllowed,
            Answer::NoSuchVersion,
            Answer::Pending,
            Answer::Failed,
        ] {
            let text = serde_json::to_string(&answer).unwrap();
            assert_eq!(text, format!("\"{}\"", answer.word()));
            assert_eq!(serde_json::from_str::<Answer>(&text).unwrap(), answer);
        }
        assert_eq!(
            serde_json::from_str::<Answer>("\"later\"").unwrap(),
            Answer::Failed
        );
    }
}
