//! Sign-in through the company's sign-in proxy.
//!
//! A proxy in front of the hub signs people in with the company's single sign-on and passes a
//! signed token on every request, in a header `sign-in-proxy.json` names. The hub checks the
//! token's signature with the proxy's public keys, its issuer, audience and times, and opens an
//! ordinary session for the account the token's identity is linked to (see
//! [`crate::accounts::sign_in_proxy`] for how identities reach accounts, and
//! `crate::http::sign_in_proxy` for how requests meet it). Without the file, nothing here runs
//! and the header means nothing to the hub.
//!
//! The file is read again when it changes. A damaged file keeps the last good settings for the
//! sessions that exist and opens no new ones until it is fixed.

use std::collections::HashMap;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub(crate) mod command;
pub(crate) mod config;
pub(crate) mod keys;
pub(crate) mod token;

pub use command::Operation;
use config::Rules;
use keys::Keys;
use token::{Expected, Identity, Reason};

use crate::fleet::now;

/// Tokens whose session cookie the hub keeps for a while, so that a browser's first requests,
/// sent together before it has the cookie, share one session.
const RECENT: usize = 1024;
/// How often one kind of line goes to the log.
const SAY_EVERY: Duration = Duration::from_secs(60);

/// The value of the cookie that marks, in one browser, that the person with `subject` at
/// `issuer` signed out: while the browser sends it, that person's tokens open no session there.
pub(crate) fn signed_out_mark(issuer: &str, subject: &str) -> String {
    crate::secrets::hash(&format!("tether-hub signed out\n{issuer}\n{subject}"))
}

/// Whether `text` is an email the hub takes, lowercased.
pub(crate) fn email(text: &str) -> Option<String> {
    crate::accounts::address(text).ok()
}

/// The settings in force and the keys for them.
pub(crate) struct SignInProxy {
    folder: PathBuf,
    current: Mutex<Current>,
    recent: Mutex<HashMap<String, (String, i64)>>,
    said: Mutex<HashMap<&'static str, Instant>>,
}

#[derive(Default)]
struct Current {
    rules: Option<Arc<Rules>>,
    keys: Option<Arc<Keys>>,
    fingerprint: Option<(u64, i64, i64, u64)>,
    damaged: bool,
}

/// The settings in force, for one request.
pub(crate) struct Active {
    pub(crate) rules: Arc<Rules>,
    keys: Arc<Keys>,
    /// The file is damaged: sessions that exist go on, no new ones open.
    pub(crate) damaged: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn fingerprint(folder: &Path) -> Option<(u64, i64, i64, u64)> {
    let metadata = std::fs::symlink_metadata(config::path(folder)).ok()?;
    Some((
        metadata.ino(),
        // The change time, which `chmod` moves as well: a file made private is read again.
        metadata.ctime(),
        metadata.ctime_nsec(),
        metadata.len(),
    ))
}

impl SignInProxy {
    /// Reads the settings in `folder`. A damaged file stops the hub from starting.
    pub(crate) fn load(folder: &Path) -> io::Result<Self> {
        let fingerprint = fingerprint(folder);
        let rules = config::read(folder)
            .map_err(|message| io::Error::new(io::ErrorKind::InvalidData, message))?;
        let proxy = Self {
            folder: folder.to_owned(),
            current: Mutex::default(),
            recent: Mutex::default(),
            said: Mutex::default(),
        };
        if let Some(rules) = rules {
            crate::log(&format!(
                "people sign in through the sign-in proxy as well: tokens from {} in the {} header (sign-in-proxy.json)",
                rules.issuer, rules.header
            ));
            proxy.apply(rules);
        }
        lock(&proxy.current).fingerprint = fingerprint;
        Ok(proxy)
    }

    fn apply(&self, rules: Rules) {
        let mut current = lock(&self.current);
        let same_keys = current
            .rules
            .as_ref()
            .is_some_and(|old| old.keys_url == rules.keys_url);
        if !same_keys {
            let keys = Keys::new(rules.keys_url.clone());
            if tokio::runtime::Handle::try_current().is_ok() {
                keys.warm();
            }
            current.keys = Some(keys);
        }
        current.rules = Some(Arc::new(rules));
        current.damaged = false;
    }

    /// Reads the settings again if the file changed.
    pub(crate) fn reload(&self) {
        let fingerprint = fingerprint(&self.folder);
        {
            let mut current = lock(&self.current);
            if current.fingerprint == fingerprint {
                return;
            }
            current.fingerprint = fingerprint;
        }
        match config::read(&self.folder) {
            Ok(Some(rules)) => {
                self.apply(rules);
                crate::log_open(
                    crate::LogLevel::Info,
                    "applied the changed sign-in-proxy.json",
                );
            }
            Ok(None) => {
                let mut current = lock(&self.current);
                if current.rules.take().is_some() {
                    crate::log_open(
                        crate::LogLevel::Info,
                        "sign-in-proxy.json was removed: nobody new signs in through the proxy",
                    );
                }
                current.keys = None;
                current.damaged = false;
            }
            Err(message) => {
                let mut current = lock(&self.current);
                current.damaged = current.rules.is_some();
                crate::log_warn(&format!(
                    "{message} The hub keeps the last good settings for the sessions that exist and opens no new ones through the proxy until the file is fixed."
                ));
            }
        }
    }

    /// The settings in force, when there are any.
    pub(crate) fn active(&self) -> Option<Active> {
        let current = lock(&self.current);
        Some(Active {
            rules: current.rules.clone()?,
            keys: current.keys.clone()?,
            damaged: current.damaged,
        })
    }

    /// Checks `token`: its shape, its signature with the proxy's keys, and its claims. `wait`
    /// lets the check wait for the keys, for a request that has no session.
    pub(crate) async fn verify(
        &self,
        active: &Active,
        token: &str,
        wait: bool,
    ) -> Result<Identity, Reason> {
        let parsed = token::parse(token)?;
        let keys = active.keys.get(parsed.key_id.as_deref(), wait).await?;
        parsed.verify(&keys)?;
        parsed.identity(
            &Expected {
                issuer: &active.rules.issuer,
                audience: &active.rules.audience,
            },
            now(),
        )
    }

    /// The session a request with `token` opened lately, if `alive` still holds for its cookie;
    /// otherwise the one `open` opens, remembered for the next requests with the token. One
    /// lock around both, so requests sent together with a new token share one session.
    pub(crate) fn session_for(
        &self,
        token: &str,
        alive: impl Fn(&str) -> bool,
        open: impl FnOnce() -> (String, i64),
    ) -> (String, i64) {
        let hash = crate::secrets::hash(token);
        let mut recent = lock(&self.recent);
        if let Some((cookie, until)) = recent.get(&hash)
            && alive(cookie)
        {
            return (cookie.clone(), *until);
        }
        let (cookie, until) = open();
        if recent.len() >= RECENT {
            let time = now();
            recent.retain(|_, (_, end)| *end > time);
            if recent.len() >= RECENT
                && let Some(first) = recent
                    .iter()
                    .min_by_key(|(_, (_, end))| *end)
                    .map(|(hash, _)| hash.clone())
            {
                // It only means one more session for that token later.
                recent.remove(&first);
            }
        }
        recent.insert(hash, (cookie.clone(), until));
        (cookie, until)
    }

    /// Writes `line` to the log, at most once a minute for each `kind`.
    pub(crate) fn say(&self, kind: &'static str, line: impl FnOnce() -> String) {
        let mut said = lock(&self.said);
        let now = Instant::now();
        if said.get(kind).is_some_and(|at| now - *at < SAY_EVERY) {
            return;
        }
        said.insert(kind, now);
        drop(said);
        crate::log(&line());
    }

    /// Forgets what has ended.
    fn sweep(&self) {
        let time = now();
        lock(&self.recent).retain(|_, (_, until)| *until > time);
    }
}

/// Once a second, from the hub's maintenance: reads the file again if it changed and ends
/// sessions whose time has passed or whose sign-in was unlinked, closing their connections.
pub(crate) fn tick(shared: &crate::fleet::Shared) {
    shared.sign_in_proxy.reload();
    shared.sign_in_proxy.sweep();
    shared.end_expired_sessions();
    shared.end_unlinked_sessions();
}
