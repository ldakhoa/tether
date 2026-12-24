//! What every change to a file of the hub's operator from the fleet page has in common.
//!
//! Two administrators, or one of them and the operator at the terminal, may look at the same file
//! at once. So each reading carries a `version`, each change sends it back, and a change to a file
//! that is another by then saves nothing and gets the file as it is now. The comparison, the last
//! question whether the person may still do it, and the writing happen under the one lock of the
//! state folder that `tether hub …` takes as well.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use http::StatusCode;
use serde_json::{Map, Value};
use tether_hub_link::refusal::Code;

use super::{Answer, By, coded, not_saved, unreadable};
use crate::fleet::Shared;
use crate::journal::{Detail, Event};
use crate::store::Lock;

/// More than any of the files may have.
const MAX_FILE: u64 = 1024 * 1024;

/// What `file` of the state folder is now, to tell later whether it is still the same. It says
/// nothing about the content: a value chosen when the hub starts goes into it, so nobody can try
/// guesses at a secret in the file against it. A hub that starts again gives other versions, and
/// whoever has an old one reads again.
pub(super) fn version(shared: &Shared, file: &str) -> String {
    match content(&shared.state.path().join(file)) {
        Ok(Some(content)) => version_of("file", &content),
        Ok(None) => version_of("none", &[]),
        // Links, folders and files that cannot be read are no version of the file at all; the
        // change that follows says what is wrong with them.
        Err(error) => version_of("unread", error.to_string().as_bytes()),
    }
}

/// The same for `content` of a `kind`, where only a part of a file is shown and changed.
pub(super) fn version_of(kind: &str, content: &[u8]) -> String {
    static SALT: OnceLock<String> = OnceLock::new();
    let salt = SALT.get_or_init(crate::secrets::random_secret);
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    for part in [salt.as_bytes(), kind.as_bytes(), content] {
        digest.update(part);
    }
    (digest.finish().as_ref()[..16].iter())
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn content(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut content = Vec::new();
    file.take(MAX_FILE).read_to_end(&mut content)?;
    Ok(Some(content))
}

/// The `version` of a change, which says what it was made to.
pub(super) fn sent_version(body: &Value) -> Result<String, Answer> {
    match body["version"].as_str() {
        Some(version) if !version.is_empty() && version.len() <= 64 => Ok(version.to_owned()),
        _ => Err(unreadable()),
    }
}

/// A field that is true or false, false when left out.
pub(super) fn flag(body: &Value, name: &str) -> Result<bool, Answer> {
    match &body[name] {
        Value::Null => Ok(false),
        Value::Bool(value) => Ok(*value),
        _ => Err(unreadable()),
    }
}

/// A field that is an object when it is there at all.
pub(super) fn object<'a>(
    body: &'a Value,
    name: &str,
) -> Result<Option<&'a Map<String, Value>>, Answer> {
    match &body[name] {
        Value::Null => Ok(None),
        Value::Object(fields) => Ok(Some(fields)),
        _ => Err(unreadable()),
    }
}

/// Does `work` where it may wait for files, after asking again whether `by` may do it.
pub(super) async fn changing(
    shared: &Arc<Shared>,
    by: &By,
    work: impl FnOnce(&Arc<Shared>, &By) -> Result<Answer, Answer> + Send + 'static,
) -> Answer {
    let (writer, by) = (shared.clone(), by.clone());
    let done = tokio::task::spawn_blocking(move || {
        writer.refresh();
        by.may_widen(&writer, &writer.fleet().team)?;
        work(&writer, &by)
    })
    .await;
    match done {
        Ok(Ok(answer) | Err(answer)) => answer,
        Err(error) => not_saved(&error),
    }
}

/// Takes the state folder's lock for a change of `file` that was made to its version `sent`. With
/// the lock held it reads who `by` is once more, and what the settings allow, as the files have
/// it. `now` is the answer of a reading, for whoever comes too late.
///
/// While the lock is held nothing may ask for it again: not [`Shared::state`]'s `update`, and not
/// a change of the settings.
pub(super) fn lock(
    shared: &Shared,
    by: &By,
    file: &str,
    sent: &str,
    now: impl FnOnce() -> Value,
) -> Result<Lock, Answer> {
    let lock = shared.state.lock().map_err(|error| not_saved(&error))?;
    let fleet = shared.state.load().map_err(|error| not_saved(&error))?;
    shared.follow_settings();
    by.may_widen(shared, &fleet.team)?;
    if (shared.state.path().join(file).symlink_metadata()).is_ok_and(|found| !found.is_file()) {
        // Replacing a link would leave the file it names behind without a word.
        return Err(coded(
            StatusCode::CONFLICT,
            Code::LocalOnly,
            &format!("{file} is a link on the hub's computer, so it is changed only there."),
        ));
    }
    if version(shared, file) != sent {
        drop(lock);
        return Err(changed_meanwhile(now()));
    }
    Ok(lock)
}

/// The answer to a change of something that is not what it was made to any more, with what is
/// there `now`.
pub(super) fn changed_meanwhile(now: Value) -> Answer {
    let (status, mut answer) = coded(
        StatusCode::CONFLICT,
        Code::ChangedMeanwhile,
        "Somebody changed this since you opened it. Nothing was saved. Look at it as it is now and make your change again.",
    );
    answer["current"] = now;
    (status, answer)
}

/// `message` without the names of folders on the hub's computer: they are nobody's business who
/// is not at it.
pub(super) fn without_folder(shared: &Shared, message: &str) -> String {
    crate::settings::without_folder(shared.state.path(), message)
}

/// Records what `by` changed: `what` in a word, and the names of the entries.
pub(super) fn changed(shared: &Shared, by: &By, what: &str, keys: Vec<String>, detail: Detail) {
    let mut detail = detail.actor(by.actor()).reason(what);
    detail.more.keys = keys;
    shared
        .notices
        .events
        .record_detail(Event::AdminChanged, None, detail);
}

/// How often one person may do something that leaves the hub's computer or fills its files.
#[derive(Default)]
pub(crate) struct Pace(Mutex<HashMap<(&'static str, String), VecDeque<Instant>>>);

impl Pace {
    /// Whether `by` may do `what` once more: `most` times in `span`. It counts when they may.
    pub(super) fn may(&self, by: &By, what: &'static str, most: usize, span: Duration) -> bool {
        self.may_at(
            by.actor().unwrap_or_default(),
            what,
            most,
            span,
            Instant::now(),
        )
    }

    fn may_at(
        &self,
        who: &str,
        what: &'static str,
        most: usize,
        span: Duration,
        now: Instant,
    ) -> bool {
        let mut kept = self.0.lock().unwrap_or_else(|error| error.into_inner());
        // Whoever did nothing lately is forgotten, so the list has as many entries as there are
        // administrators at work.
        kept.retain(|(kept, _), times| {
            if *kept == what {
                while (times.front()).is_some_and(|time| now.duration_since(*time) >= span) {
                    times.pop_front();
                }
            }
            !times.is_empty()
        });
        let times = kept.entry((what, who.to_owned())).or_default();
        let may = times.len() < most;
        if may {
            times.push_back(now);
        }
        may
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_person_may_do_a_thing_so_often_and_again_later() {
        let pace = Pace::default();
        let (start, hour) = (Instant::now(), Duration::from_secs(3600));
        let may = |who: &str, after: u64| {
            pace.may_at(who, "host-add", 3, hour, start + Duration::from_secs(after))
        };
        assert!(may("a", 0) && may("a", 1) && may("a", 2));
        assert!(!may("a", 3), "a fourth within the hour");
        assert!(may("b", 3), "somebody else");
        assert!(may("a", 3600), "the first is an hour old");
        assert!(!may("a", 3600));
    }
}
