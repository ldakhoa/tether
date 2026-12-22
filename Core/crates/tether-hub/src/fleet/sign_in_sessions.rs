//! Sessions a sign-in proxy's token opens: ordinary sessions of an account, with the same cookie,
//! limit and ending, that last only as long as the token (see [`crate::sign_in_proxy`]).

use super::*;

/// The smallest move of a proxy session's end that is saved: with a new token on every request,
/// a smaller one would write the sessions file and set a cookie on every request.
const EXTEND_STEP: i64 = 30;

/// What a session the sign-in proxy opened keeps besides the account.
#[derive(Clone)]
pub(crate) struct ProxySession {
    /// When it opened, in seconds since 1970: a newer token extends it, never past
    /// [`crate::accounts::LIFETIME`] from then.
    pub(crate) since: i64,
    /// The hash of the identity it opened for
    /// ([`crate::accounts::sign_in_proxy::identity_hash`]): it ends when that identity no longer
    /// reaches the account, whoever else is linked to it by then.
    pub(crate) identity: String,
}

/// A live session, as [`Shared::session_of`] sees it.
pub(crate) struct LiveSession {
    pub(crate) key: String,
    /// Set when the sign-in proxy opened it.
    pub(crate) proxy: Option<ProxySession>,
    /// Seconds since 1970.
    pub(crate) ends: i64,
}

impl Shared {
    /// A live session: its account, when the sign-in proxy opened it (if it did), and its end.
    pub(crate) fn session_of(&self, cookie: &str) -> Option<LiveSession> {
        if !secrets::well_formed(cookie) {
            return None;
        }
        let sessions = lock(&self.sessions);
        let session = sessions.get(&secrets::hash(cookie))?;
        (session.expires_at > now()).then(|| LiveSession {
            key: session.invite.clone(),
            proxy: session.proxy.clone(),
            ends: session.expires_at,
        })
    }

    /// Opens a session for account `key` and the identity with hash `identity` that ends at
    /// `until` (seconds since 1970), ending the account's oldest sessions beyond [`ACCOUNT_SESSIONS`], as a password sign-in does.
    pub(crate) fn open_proxy_session(&self, key: String, identity: String, until: i64) -> String {
        let cookie = secrets::random_secret();
        {
            let mut sessions = lock(&self.sessions);
            let mut own: Vec<(i64, u64, String)> = sessions
                .iter()
                .filter(|(_, session)| session.invite == key)
                .map(|(hash, session)| (session.expires_at, session.opened, hash.clone()))
                .collect();
            // Ends the sessions that would end first; for proxy sessions those are the oldest.
            own.sort_unstable();
            let ended = (own.len() + 1).saturating_sub(ACCOUNT_SESSIONS);
            for (_, _, hash) in own.into_iter().take(ended) {
                if let Some(session) = sessions.remove(&hash) {
                    session.cancel.cancel();
                }
            }
            sessions.insert(
                secrets::hash(&cookie),
                Session {
                    invite: key,
                    expires_at: until,
                    opened: self.next_number(),
                    proxy: Some(ProxySession {
                        since: now(),
                        identity,
                    }),
                    cancel: CancellationToken::new(),
                },
            );
        }
        self.save_sessions();
        cookie
    }

    /// Moves the end of the proxy session of `cookie` to `until`, never past
    /// [`crate::accounts::LIFETIME`] after it opened and never earlier than it was, and only by
    /// [`EXTEND_STEP`] or more. Returns the new end when it moved.
    pub(crate) fn extend_proxy_session(&self, cookie: &str, until: i64) -> Option<i64> {
        let changed = {
            let mut sessions = lock(&self.sessions);
            match sessions.get_mut(&secrets::hash(cookie)) {
                Some(session) if session.expires_at > now() => match &session.proxy {
                    Some(proxy) => {
                        let until =
                            until.min(proxy.since + crate::accounts::LIFETIME.as_secs() as i64);
                        (until >= session.expires_at + EXTEND_STEP).then(|| {
                            session.expires_at = until;
                            until
                        })
                    }
                    None => None,
                },
                _ => None,
            }
        };
        if changed.is_some() {
            self.save_sessions();
        }
        changed
    }

    /// Runs `read` on the team as the hub knows it now, without copying it.
    pub(crate) fn with_team<T>(&self, read: impl FnOnce(&crate::accounts::Team) -> T) -> T {
        self.refresh();
        read(&lock(&self.registry).fleet.team)
    }

    /// Ends the sessions the sign-in proxy opened for account `key`, and closes their
    /// connections. Password sessions stay.
    pub(crate) fn end_proxy_sessions(&self, key: &str) {
        self.end_sessions(|session| session.proxy.is_some() && session.invite == key);
    }

    /// Ends the proxy sessions whose own identity no longer reaches the account, also when
    /// another process unlinked it (`tether-hub sign-in-proxy unlink`). Password sessions and
    /// those of other identities stay.
    pub(crate) fn end_unlinked_sessions(&self) {
        // Taken before the team is read: an account is linked before its session opens, so a
        // person who signs in meanwhile is not mistaken for an unlinked one.
        let mut opened: HashSet<(String, String)> = lock(&self.sessions)
            .values()
            .filter_map(|session| {
                let proxy = session.proxy.as_ref()?;
                Some((session.invite.clone(), proxy.identity.clone()))
            })
            .collect();
        if opened.is_empty() {
            return;
        }
        self.with_team(|team| {
            opened.retain(|(key, identity)| !team.sign_in_reaches(key, identity));
        });
        if !opened.is_empty() {
            self.end_sessions(|session| {
                session.proxy.as_ref().is_some_and(|proxy| {
                    opened.iter().any(|(key, identity)| {
                        *key == session.invite && *identity == proxy.identity
                    })
                })
            });
        }
    }

    /// Ends the sessions whose time has passed, and closes the connections they keep open.
    pub(crate) fn end_expired_sessions(&self) {
        let time = now();
        self.end_sessions(|session| session.expires_at <= time);
    }

    fn end_sessions(&self, ends: impl Fn(&Session) -> bool) {
        let ended = {
            let mut sessions = lock(&self.sessions);
            let before = sessions.len();
            sessions.retain(|_, session| {
                let keep = !ends(session);
                if !keep {
                    session.cancel.cancel();
                }
                keep
            });
            before != sessions.len()
        };
        if ended {
            self.save_sessions();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::sign_in_proxy::{identity_hash, link, unlink};

    const ISSUER: &str = "https://sso.example.com";
    const EMAIL: &str = "admin@example.com";

    #[test]
    fn a_session_ends_with_its_own_identity_even_when_another_is_linked_at_once() {
        let folder = tempfile::tempdir().unwrap();
        let state = StateDir::open(folder.path()).unwrap();
        let key = crate::accounts::initialize(&state, "Admin", EMAIL, "correct horse").unwrap();
        let shared = Shared::new(
            state.clone(),
            History::open(folder.path(), now()).unwrap(),
            OriginPolicy::new(None),
            HashSet::new(),
            None,
            FleetRules::default(),
        )
        .unwrap();
        let open = |subject: &str| {
            shared.open_proxy_session(key.clone(), identity_hash(ISSUER, subject), now() + 300)
        };
        link(&state, EMAIL, ISSUER, "wrong").unwrap();
        let wrong = open("wrong");
        let connection = shared.member(&wrong).unwrap().cancel;
        // The operator corrects the link before the hub looks again.
        unlink(&state, EMAIL).unwrap();
        link(&state, EMAIL, ISSUER, "right").unwrap();
        let right = open("right");
        assert!(shared.member(&wrong).is_none());
        assert!(shared.member(&right).is_some());
        assert!(!connection.is_cancelled());
        shared.end_unlinked_sessions();
        assert!(connection.is_cancelled());
        assert!(shared.session_of(&wrong).is_none());
        assert!(shared.member(&right).is_some());
    }
}
