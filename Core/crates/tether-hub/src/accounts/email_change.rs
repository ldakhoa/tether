//! A person changes the address of their own account.
//!
//! Whoever signs in with an address receives its password resets, so an address counts only once
//! somebody other than the browser that asked has vouched for it: the mailbox itself, by a link
//! only the person who asked can use, or an administrator when the hub sends no mail. Asking takes
//! the password again, so that a session left open somewhere is not enough.
//!
//! Nothing here says whether an address has an account. A request for one that has looks and
//! takes as long as any other, and its mailbox is told so instead of getting a link.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::sign_in_proxy::email_hash;
use super::{Error, Person, Role, Team, address, identifier};
use crate::fleet::{Shared, now};
use crate::journal::{Detail, Event};
use crate::secrets;

/// How long the link in the mail works.
pub(crate) const LINK: i64 = 3600;
/// How long a request waits for an administrator.
const WAITS: i64 = 7 * 86_400;
/// Requests one person may make within [`ASKS_WINDOW`] seconds. Each can send a mail to an
/// address of their choice.
pub(super) const ASKS: usize = 3;
pub(super) const ASKS_WINDOW: i64 = 3600;

pub(super) const PROXY: &str = "The address of this account comes from your company's sign-in. Change it there, or ask an administrator.";
/// Addresses the hub remembers of one account. None is forgotten: a removed person would come back
/// with it through a sign-in proxy.
const FORMER: usize = 16;
const OFTEN: &str = "The address of this account has changed as often as it can.";
const TAKEN: &str = "Someone with that email is already on the team.";
const GONE: &str = "This address change is no longer pending.";
const UNUSABLE: &str = "This link does not work here. It may have been used or have expired, or belong to another account. Sign in to the account it is for, or ask for a new one in Settings.";

/// A new address that nobody has vouched for yet. A person has at most one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct EmailChange {
    id: String,
    person: String,
    /// [`secrets::member_id`] of the person's key when they asked. A new password gives them
    /// another key, which ends the request: the notice to the old address promises that.
    member: String,
    email: String,
    /// The hash of the secret in the mailed link. None waits for an administrator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hash: Option<String>,
    /// The hash of the session that asked, which goes on when an administrator agrees.
    session: String,
    expires: i64,
}

/// An address that changed.
#[derive(Debug)]
pub(crate) struct Moved {
    pub person: String,
    pub name: String,
    pub email: String,
    key: String,
    /// The hash of the one session that goes on.
    keep: Option<String>,
}

/// Whether two addresses are one, whatever the case of their letters. The hub stores ASCII
/// letters small already.
pub(super) fn same(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

impl EmailChange {
    fn valid(&self, person: &Person, time: i64) -> bool {
        self.person == person.id
            && self.member == secrets::member_id(&person.key)
            && self.expires > time
    }
}

impl Team {
    fn waiting(&self, time: i64) -> impl Iterator<Item = (&EmailChange, &Person)> {
        self.email_changes.iter().filter_map(move |change| {
            let person = self
                .people
                .iter()
                .find(|person| change.valid(person, time))?;
            Some((change, person))
        })
    }

    /// Drops what has expired or lost its person.
    fn tidy_email_changes(&mut self) {
        let time = now();
        let kept: Vec<EmailChange> = self
            .waiting(time)
            .map(|(change, _)| change.clone())
            .collect();
        self.email_changes = kept;
    }

    pub(super) fn has_address(&self, email: &str) -> bool {
        self.people.iter().any(|person| same(&person.email, email))
    }

    /// The person's own request, as they see it.
    pub(super) fn own_email_change(&self, key: &str) -> Option<Value> {
        self.waiting(now())
            .find(|(_, person)| person.key == key)
            .map(|(change, _)| {
                json!({
                    "email": change.email, "expires": change.expires,
                    "confirm": if change.hash.is_some() { "email" } else { "administrator" },
                })
            })
    }

    /// The requests an administrator decides, newest first.
    pub(super) fn email_changes_to_decide(&self) -> Vec<Value> {
        let mut list: Vec<Value> = self
            .waiting(now())
            .filter(|(change, _)| change.hash.is_none())
            .map(|(change, person)| {
                json!({
                    "id": change.id, "person": person.id, "name": person.name,
                    "from": person.email, "email": change.email, "expires": change.expires,
                })
            })
            .collect();
        list.reverse();
        list
    }

    /// Puts down that the person with `key` wants `email`, in place of what they asked before.
    /// An address that has an account is put down like any other: `hash` is then of a secret
    /// nobody was sent, and an administrator finds out on agreeing.
    pub(super) fn ask_email_change(
        &mut self,
        key: &str,
        email: &str,
        hash: Option<String>,
        session: String,
    ) -> Result<Value, Error> {
        self.tidy_email_changes();
        let person = self.person(key)?;
        if !person.sign_in_proxy.is_empty() {
            return Err(Error::Refused(PROXY));
        }
        let change = EmailChange {
            id: identifier(),
            person: person.id.clone(),
            member: secrets::member_id(key),
            email: email.to_owned(),
            expires: now() + if hash.is_some() { LINK } else { WAITS },
            hash,
            session,
        };
        self.email_changes
            .retain(|other| other.person != change.person);
        self.email_changes.push(change);
        Ok(self.own_email_change(key).unwrap_or_default())
    }

    /// Withdraws the person's own request.
    pub(super) fn cancel_email_change(&mut self, key: &str) -> Result<(), Error> {
        self.tidy_email_changes();
        let id = self.person(key)?.id.clone();
        let before = self.email_changes.len();
        self.email_changes.retain(|change| change.person != id);
        if self.email_changes.len() == before {
            return Err(Error::Invalid(GONE));
        }
        Ok(())
    }

    /// Uses the link from the mail, for the person who asked and nobody else. An address that was
    /// taken since gets the same answer as a link that is no good.
    pub(super) fn confirm_email(
        &mut self,
        key: &str,
        secret: &str,
        session: String,
    ) -> Result<Moved, Error> {
        self.tidy_email_changes();
        let id = self.person(key)?.id.clone();
        let index = self
            .email_changes
            .iter()
            .position(|change| {
                change.person == id
                    && change
                        .hash
                        .as_ref()
                        .is_some_and(|hash| secrets::matches(hash, secret))
            })
            .ok_or(Error::Invalid(UNUSABLE))?;
        let change = self.email_changes.remove(index);
        self.move_address(&id, &change.email, Some(session))
            .map_err(|error| match error {
                Error::Invalid(_) => Error::Invalid(UNUSABLE),
                other => other,
            })
    }

    /// An administrator agrees to the request `id`, or turns it down.
    pub(super) fn settle_email_change(
        &mut self,
        administrator: &str,
        id: &str,
        agreed: bool,
    ) -> Result<Option<Moved>, Error> {
        let administrator = self.person(administrator)?;
        if administrator.role != Role::Admin {
            return Err(Error::Forbidden);
        }
        let own = administrator.id.clone();
        self.tidy_email_changes();
        let index = self
            .email_changes
            .iter()
            .position(|change| change.id == id && change.hash.is_none())
            .ok_or(Error::Invalid(GONE))?;
        if !agreed {
            self.email_changes.remove(index);
            return Ok(None);
        }
        let change = self.email_changes[index].clone();
        if change.person == own {
            return Err(Error::Invalid(
                "Another administrator has to agree to a new address of yours, or run tether hub account email on the hub's own computer.",
            ));
        }
        self.move_address(&change.person, &change.email, Some(change.session))
            .map(Some)
    }

    /// Changes the address of whoever has `old`, asked for on the hub's own computer.
    pub(crate) fn change_address(&mut self, old: &str, new: &str) -> Result<Moved, Error> {
        let new = address(new)?;
        let old = old.trim();
        let person = self
            .people
            .iter()
            .find(|person| same(&person.email, old))
            .ok_or(Error::Invalid("Nobody on the team has this address."))?
            .id
            .clone();
        self.move_address(&person, &new, None)
    }

    /// The one place an address changes. Links to either address go: an invitation for the new
    /// one would make a second account of it, and one for the old, or a password reset, belongs
    /// to a mailbox that may be someone else's by now. Tokens and the member id stay.
    fn move_address(
        &mut self,
        id: &str,
        email: &str,
        keep: Option<String>,
    ) -> Result<Moved, Error> {
        if self.has_address(email) {
            return Err(Error::Invalid(TAKEN));
        }
        let person = self
            .people
            .iter_mut()
            .find(|person| person.id == id)
            .ok_or(Error::Invalid("No such team member."))?;
        if !person.sign_in_proxy.is_empty() {
            return Err(Error::Refused(PROXY));
        }
        let before = email_hash(&person.email);
        if !person.former_emails.contains(&before) {
            if person.former_emails.len() >= FORMER {
                return Err(Error::Refused(OFTEN));
            }
            person.former_emails.push(before);
        }
        let old = std::mem::replace(&mut person.email, email.to_owned());
        let moved = Moved {
            person: person.id.clone(),
            name: person.name.clone(),
            email: email.to_owned(),
            key: person.key.clone(),
            keep,
        };
        self.links.retain(|link| {
            !same(&link.email, &old)
                && !same(&link.email, email)
                && link.reset.as_deref() != Some(id)
        });
        self.email_changes.retain(|change| change.person != id);
        Ok(moved)
    }
}

/// After the change was saved: ends the person's other sessions and puts down that it happened,
/// without either address. Returns how many sessions ended.
pub(crate) fn finish(shared: &Shared, moved: &Moved, actor: Option<&str>) -> usize {
    shared.refresh();
    let ended = shared.leave_all_but(&moved.key, moved.keep.as_deref());
    shared.notices.events.record_detail(
        Event::AccountEmailChanged,
        None,
        Detail::default().label(&moved.person).actor(actor),
    );
    ended
}

#[cfg(test)]
mod tests {
    use super::super::{Link, Password};
    use super::*;

    const ADMIN: usize = 0;
    const TESTER: usize = 1;

    fn team() -> Team {
        let mut team = Team::default();
        for (name, role) in [
            ("admin", Role::Admin),
            ("tester", Role::Qa),
            ("other", Role::Viewer),
        ] {
            let password = Password::derive("a test password");
            team.add(name.into(), format!("{name}@example.com"), role, password)
                .unwrap();
        }
        team
    }

    fn key(team: &Team, index: usize) -> String {
        team.people[index].key.clone()
    }

    fn ask(team: &mut Team, index: usize, email: &str, secret: Option<&str>) {
        let key = key(team, index);
        team.ask_email_change(&key, email, secret.map(secrets::hash), "session".into())
            .unwrap();
    }

    fn link(email: &str, reset: Option<String>) -> Link {
        Link {
            hash: secrets::hash(email),
            issuer: None,
            email: email.into(),
            role: Role::Qa,
            reset,
            expires: now() + 100,
        }
    }

    #[test]
    fn a_mailed_link_works_once_and_only_for_whoever_asked() {
        let mut team = team();
        let (admin, tester) = (key(&team, ADMIN), key(&team, TESTER));
        ask(&mut team, TESTER, "new@example.com", Some("secret"));
        assert_eq!(team.own_email_change(&tester).unwrap()["confirm"], "email");
        assert!(team.own_email_change(&admin).is_none());
        assert!(
            team.email_changes_to_decide().is_empty(),
            "an administrator has nothing to decide while the mailbox can answer"
        );
        let id = team.email_changes[0].id.clone();
        assert!(team.settle_email_change(&admin, &id, true).is_err());
        for (key, secret) in [(&admin, "secret"), (&tester, "another")] {
            assert!(team.confirm_email(key, secret, "here".into()).is_err());
        }
        assert_eq!(team.people[TESTER].email, "tester@example.com");

        let moved = team
            .confirm_email(&tester, "secret", "here".into())
            .unwrap();
        assert_eq!(moved.keep.as_deref(), Some("here"));
        assert_eq!(team.people[TESTER].email, "new@example.com");
        assert_eq!(key(&team, TESTER), tester, "tokens and holds go on");
        assert!(
            team.confirm_email(&tester, "secret", "here".into())
                .is_err()
        );
    }

    #[test]
    fn a_new_password_a_removal_and_time_end_a_request() {
        for end in ["password", "removal", "time", "cancel", "another"] {
            let mut team = team();
            let tester = key(&team, TESTER);
            ask(&mut team, TESTER, "new@example.com", Some("secret"));
            match end {
                "password" => team.people[TESTER].key = secrets::random_secret(),
                "removal" => {
                    team.people.remove(TESTER);
                }
                "time" => team.email_changes[0].expires = now(),
                "cancel" => team.cancel_email_change(&tester).unwrap(),
                _ => ask(&mut team, TESTER, "third@example.com", Some("other")),
            }
            let key = team.people.get(TESTER).map(|person| person.key.clone());
            assert!(
                team.confirm_email(&key.unwrap(), "secret", "here".into())
                    .is_err(),
                "{end}"
            );
            assert!(!team.has_address("new@example.com"), "{end}");
        }
    }

    #[test]
    fn a_request_for_an_address_with_an_account_looks_like_any_other_and_changes_nothing() {
        let mut team = team();
        let tester = key(&team, TESTER);
        let mut shown = Vec::new();
        for email in ["new@example.com", "other@example.com"] {
            ask(&mut team, TESTER, email, Some("secret"));
            let mut own = team.own_email_change(&tester).unwrap();
            assert_eq!(own["email"], email);
            own["email"] = Value::Null;
            own["expires"] = Value::Null;
            shown.push(own);
        }
        assert_eq!(shown[0], shown[1]);
        // Even with the secret, which nobody is sent.
        let refused = team
            .confirm_email(&tester, "secret", "here".into())
            .unwrap_err();
        assert_eq!(refused.to_string(), UNUSABLE);
        assert_eq!(team.people[TESTER].email, "tester@example.com");
    }

    #[test]
    fn an_administrator_decides_without_mail_but_never_for_themselves() {
        let mut team = team();
        let (admin, tester) = (key(&team, ADMIN), key(&team, TESTER));
        ask(&mut team, TESTER, "new@example.com", None);
        let list = team.email_changes_to_decide();
        assert_eq!(list[0]["from"], "tester@example.com");
        let id = list[0]["id"].as_str().unwrap().to_owned();
        assert!(matches!(
            team.settle_email_change(&tester, &id, true),
            Err(Error::Forbidden)
        ));
        let moved = team.settle_email_change(&admin, &id, true).unwrap();
        assert_eq!(moved.unwrap().keep.as_deref(), Some("session"));
        assert_eq!(team.people[TESTER].email, "new@example.com");

        ask(&mut team, ADMIN, "boss@example.com", None);
        let id = team.email_changes[0].id.clone();
        assert!(team.settle_email_change(&admin, &id, true).is_err());
        assert_eq!(team.people[ADMIN].email, "admin@example.com");
        assert!(
            team.settle_email_change(&admin, &id, false)
                .unwrap()
                .is_none()
        );
        assert!(team.email_changes.is_empty());

        // What was turned over since an administrator saw it has another id.
        ask(&mut team, TESTER, "third@example.com", None);
        let seen = team.email_changes[0].id.clone();
        ask(&mut team, TESTER, "fourth@example.com", None);
        assert!(team.settle_email_change(&admin, &seen, true).is_err());
    }

    #[test]
    fn open_links_for_either_address_end_and_no_letter_case_makes_a_second_account() {
        let mut team = team();
        let tester = team.people[TESTER].id.clone();
        team.links = vec![
            link("new@example.com", None),
            link("tester@example.com", Some(tester)),
            link("tester@example.com", None),
            link("someone@example.com", None),
        ];
        assert!(
            team.change_address("tester@example.com", "OTHER@example.com")
                .is_err()
        );
        assert!(
            team.change_address("nobody@example.com", "x@example.com")
                .is_err()
        );
        assert!(
            team.change_address("tester@example.com", "not an address")
                .is_err()
        );
        let moved = team
            .change_address("Tester@Example.com", "New@example.com")
            .unwrap();
        assert_eq!(moved.keep, None, "every session ends");
        assert_eq!(team.people[TESTER].email, "new@example.com");
        let left: Vec<_> = team.links.iter().map(|link| link.email.as_str()).collect();
        assert_eq!(left, ["someone@example.com"]);

        team.people[TESTER].email = "\u{fc}ser@example.com".into();
        assert!(
            team.change_address("other@example.com", "\u{dc}SER@example.com")
                .is_err()
        );
    }

    #[test]
    fn requests_are_kept_in_the_state_file_and_an_older_file_has_none() {
        let mut team = team();
        assert!(
            !serde_json::to_string(&team)
                .unwrap()
                .contains("email_changes")
        );
        ask(&mut team, TESTER, "new@example.com", Some("a secret"));
        let stored = serde_json::to_string(&team).unwrap();
        assert!(!stored.contains("a secret"), "only its hash is kept");
        assert_eq!(serde_json::from_str::<Team>(&stored).unwrap(), team);
    }
}
