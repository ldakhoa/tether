//! Accounts and the identities a sign-in proxy vouches for.
//!
//! An identity is the pair of issuer and subject. It is linked to one account the first time it
//! signs in and from then on only that pair counts: a changed or reused email address never
//! reaches another person's account. Links are kept in the account document (`hub.json`), with
//! the people they belong to.
//!
//! An administrator account is never reached by an identity nobody confirmed: its owner links it
//! with their password, the operator with `sign-in-proxy link`, or the operator's `admin` rule
//! for one exact email made it. A member who becomes an administrator loses the identities that
//! were linked by email, invitation or another rule. People who were removed stay out, by
//! identity and by email, until an administrator invites that email again.
//!
//! A new password is how an owner takes an account back, so it ends the links as well: a reset
//! drops them all, and a change keeps only the identity that came with that request. Otherwise
//! whoever linked their own sign-in with a password they had found out would stay.
//!
//! Until the hub has an administrator, the proxy opens nothing, except that the `admin` rule for
//! one exact email may make the first account.

use super::*;
use crate::sign_in_proxy::config::Rules;
use crate::sign_in_proxy::token::{Identity, Reason};

/// Identities one account may have, from all issuers together.
const IDENTITIES: usize = 8;
/// Removed people the hub remembers. When the list is full, nobody new joins through a rule
/// until an administrator invites them, rather than a removed person being forgotten.
pub(crate) const REMOVED: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProxyIdentity {
    issuer: String,
    subject: String,
    /// Seconds since 1970.
    linked: i64,
    /// Whether the owner (with their password) or the operator confirmed it, or the operator's
    /// `admin` rule for one exact email made the account with it. Only confirmed identities reach
    /// an administrator account.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    confirmed: bool,
}

impl ProxyIdentity {
    fn is(&self, identity: &Identity) -> bool {
        self.issuer == identity.issuer && self.subject == identity.subject
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Removed {
    #[serde(default)]
    people: Vec<RemovedPerson>,
    /// Whether a removal could not be remembered because the list was full.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    full: bool,
}

impl RemovedPerson {
    /// Whether the account had the address with [`email_hash`] `hash`, last or before.
    fn had(&self, hash: &str) -> bool {
        self.email == hash || self.former.iter().any(|former| former == hash)
    }
}

impl Removed {
    pub(crate) fn is_empty(&self) -> bool {
        self.people.is_empty() && !self.full
    }
}

/// A removed person, as hashes only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RemovedPerson {
    email: String,
    /// The addresses the account had before that one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    former: Vec<String>,
    #[serde(default)]
    identities: Vec<String>,
}

/// What the hub keeps of an identity where it need not know whose it is: with a removed person,
/// and in the session the identity opened.
pub(crate) fn identity_hash(issuer: &str, subject: &str) -> String {
    secrets::hash(&format!("tether-hub sign-in identity\n{issuer}\n{subject}"))
}

/// What the hub keeps of an address that reaches nobody any more.
pub(super) fn email_hash(email: &str) -> String {
    secrets::hash(&format!("tether-hub removed email\n{email}"))
}

/// What a first sign-in leads to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    /// The identity is linked to the account with this key.
    Existing(String),
    /// The account with this email gets the identity.
    Link {
        email: String,
    },
    /// A new account from a pending invitation, with its role.
    Invitation(Role),
    /// A new account from rule `number` (from 1) in `new_people`.
    Rule {
        number: usize,
        role: Role,
    },
    Refused(Reason),
}

impl Person {
    /// This person becomes an administrator: identities nobody confirmed no longer reach the
    /// account.
    pub(super) fn promoted(&mut self) {
        self.sign_in_proxy.retain(|own| own.confirmed);
    }

    /// This person has a new password: only `identity`, when it was linked before, still reaches
    /// the account.
    pub(super) fn keep_only_sign_in(&mut self, identity: Option<&Identity>) {
        self.sign_in_proxy
            .retain(|own| identity.is_some_and(|identity| own.is(identity)));
    }
}

impl Team {
    /// The key of the account `identity` is linked to.
    #[cfg(test)]
    pub(crate) fn linked_key(&self, identity: &Identity) -> Option<&str> {
        self.people
            .iter()
            .find(|person| person.sign_in_proxy.iter().any(|own| own.is(identity)))
            .map(|person| person.key.as_str())
    }

    /// Whether the identity with [`identity_hash`] `identity` still reaches the account with
    /// `key`, which the session it opened needs: it is linked, and confirmed for an
    /// administrator.
    pub(crate) fn sign_in_reaches(&self, key: &str, identity: &str) -> bool {
        self.person(key).is_ok_and(|person| {
            person.sign_in_proxy.iter().any(|own| {
                (own.confirmed || person.role != Role::Admin)
                    && identity_hash(&own.issuer, &own.subject) == identity
            })
        })
    }

    /// The sign-ins linked to the account with `key`, for its own person.
    pub(crate) fn own_sign_ins(&self, key: &str) -> Vec<Value> {
        self.person(key)
            .map(|person| {
                person
                    .sign_in_proxy
                    .iter()
                    .map(|own| {
                        json!({
                            "issuer": own.issuer, "subject": own.subject,
                            "linked": own.linked, "confirmed": own.confirmed,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Whether anyone on the team is an administrator.
    pub(crate) fn has_administrator(&self) -> bool {
        self.people.iter().any(|person| person.role == Role::Admin)
    }

    /// Who `identity` would be on this team, without changing anything.
    pub(crate) fn decide(&self, rules: &Rules, identity: &Identity, time: i64) -> Decision {
        if !self.has_administrator() {
            // The first administrator must be one the operator named, or `admin init` and the
            // setup page would answer that the hub is set up while nobody can run it.
            let taken = self
                .people
                .iter()
                .any(|person| person.email == identity.email);
            return match rules.admin_rule_for(identity) {
                Some(_) if !taken && !rules.trusts_email_of(identity) => {
                    Decision::Refused(Reason::EmailNotVerified)
                }
                Some(number) if !taken => Decision::Rule {
                    number,
                    role: Role::Admin,
                },
                _ => Decision::Refused(Reason::NotSetUp),
            };
        }
        if let Some(person) = self
            .people
            .iter()
            .find(|person| person.sign_in_proxy.iter().any(|own| own.is(identity)))
        {
            let confirmed = person
                .sign_in_proxy
                .iter()
                .any(|own| own.is(identity) && own.confirmed);
            if person.role == Role::Admin && !confirmed {
                return Decision::Refused(Reason::NeedsLink);
            }
            return Decision::Existing(person.key.clone());
        }
        let hash = identity_hash(&identity.issuer, &identity.subject);
        let emailed = email_hash(&identity.email);
        if self
            .removed_sign_ins
            .people
            .iter()
            .any(|removed| removed.identities.contains(&hash))
        {
            return Decision::Refused(Reason::Removed);
        }
        if let Some(person) = self.people.iter().find(|p| p.email == identity.email) {
            let another = person
                .sign_in_proxy
                .iter()
                .any(|own| own.issuer == identity.issuer);
            if person.role == Role::Admin || another || person.sign_in_proxy.len() >= IDENTITIES {
                return Decision::Refused(Reason::NeedsLink);
            }
            return Decision::Link {
                email: person.email.clone(),
            };
        }
        if self
            .removed_sign_ins
            .people
            .iter()
            .any(|removed| removed.had(&emailed))
        {
            return Decision::Refused(Reason::Removed);
        }
        if let Some(link) = self.invitation(&identity.email, time) {
            if link.role == Role::Admin {
                return Decision::Refused(Reason::NeedsLink);
            }
            return Decision::Invitation(link.role);
        }
        // Somebody on the team had this address before: a rule would make them a second account.
        if (self.people.iter()).any(|person| person.former_emails.contains(&emailed)) {
            return Decision::Refused(Reason::NeedsLink);
        }
        if self.removed_sign_ins.full {
            return Decision::Refused(Reason::NotInvited);
        }
        match rules.rule_for(identity) {
            // Not the next rule instead: that would make the person a member, whom the `admin`
            // rule no longer reaches.
            Some((_, rule)) if rule.role == Role::Admin && !rules.trusts_email_of(identity) => {
                Decision::Refused(Reason::EmailNotVerified)
            }
            Some((index, rule)) => Decision::Rule {
                number: index + 1,
                role: rule.role,
            },
            None => Decision::Refused(Reason::NotInvited),
        }
    }

    fn invitation(&self, email: &str, time: i64) -> Option<&Link> {
        self.links
            .iter()
            .find(|link| link.reset.is_none() && link.email == email && link.valid(self, time))
    }

    /// Remembers the person at `index`, who is being removed, so that neither their identities
    /// nor their email, nor one they had before, can make a new account through the proxy.
    pub(super) fn remember_removed(&mut self, index: usize) {
        let person = &self.people[index];
        let entry = RemovedPerson {
            email: email_hash(&person.email),
            former: person.former_emails.clone(),
            identities: person
                .sign_in_proxy
                .iter()
                .map(|own| identity_hash(&own.issuer, &own.subject))
                .collect(),
        };
        let removed = &mut self.removed_sign_ins;
        removed.people.retain(|other| other.email != entry.email);
        if removed.people.len() >= REMOVED {
            removed.full = true;
            crate::log_open(
                crate::LogLevel::Warn,
                "the list of people removed from the team is full: from now on nobody joins through a new_people rule of the sign-in proxy without an invitation",
            );
        } else {
            removed.people.push(entry);
        }
    }

    /// An administrator invited `email` again: a removed person with that email may come back.
    pub(super) fn invited_again(&mut self, email: &str) {
        let hash = email_hash(email);
        self.removed_sign_ins
            .people
            .retain(|removed| !removed.had(&hash));
    }

    /// The email of the account with `key`, for `sign-in-proxy test`.
    pub(crate) fn email_of(&self, key: &str) -> Option<&str> {
        self.person(key).ok().map(|person| person.email.as_str())
    }

    /// The linked identities, for `sign-in-proxy list`: email, role, issuer, subject and when.
    pub(crate) fn sign_in_links(&self) -> Vec<(&str, Role, &str, &str, i64)> {
        self.people
            .iter()
            .flat_map(|person| {
                person.sign_in_proxy.iter().map(|own| {
                    (
                        person.email.as_str(),
                        person.role,
                        own.issuer.as_str(),
                        own.subject.as_str(),
                        own.linked,
                    )
                })
            })
            .collect()
    }

    /// Whether person `id` is the only administrator without a linked sign-in: the only one the
    /// hub can be sure gets in with a password when the proxy does not answer.
    pub(crate) fn last_with_password_only(&self, id: &str) -> bool {
        let mut without = (self.people.iter())
            .filter(|person| person.role == Role::Admin && person.sign_in_proxy.is_empty());
        without.next().is_some_and(|person| person.id == id) && without.next().is_none()
    }

    pub(crate) fn removed_people(&self) -> (usize, bool) {
        (
            self.removed_sign_ins.people.len(),
            self.removed_sign_ins.full,
        )
    }

    /// Links `identity` to the person with `key`, when nobody else has it and the person has no
    /// other identity from that issuer.
    ///
    /// A `confirmed` link of an identity the person already has confirms it. Returns whether
    /// anything changed.
    fn link_identity(
        &mut self,
        key: &str,
        issuer: &str,
        subject: &str,
        confirmed: bool,
    ) -> Result<bool, Error> {
        if let Some(owner) = self.people.iter_mut().find(|person| {
            person
                .sign_in_proxy
                .iter()
                .any(|own| own.issuer == issuer && own.subject == subject)
        }) {
            if owner.key != key {
                return Err(Error::Invalid(
                    "This sign-in is already linked to another account. Unlink it there first.",
                ));
            }
            let own = owner
                .sign_in_proxy
                .iter_mut()
                .find(|own| own.issuer == issuer && own.subject == subject)
                .ok_or(Error::SignedOut)?;
            let confirms = confirmed && !own.confirmed;
            own.confirmed |= confirmed;
            return Ok(confirms);
        }
        let person = self
            .people
            .iter_mut()
            .find(|person| person.key == key)
            .ok_or(Error::SignedOut)?;
        if person.sign_in_proxy.iter().any(|own| own.issuer == issuer) {
            return Err(Error::Invalid(
                "This account is already linked to another sign-in from this proxy. Unlink that one first.",
            ));
        }
        if person.sign_in_proxy.len() >= IDENTITIES {
            return Err(Error::Invalid(
                "This account has as many linked sign-ins as it may have. Unlink one first.",
            ));
        }
        person.sign_in_proxy.push(ProxyIdentity {
            issuer: issuer.to_owned(),
            subject: subject.to_owned(),
            linked: now(),
            confirmed,
        });
        let hash = identity_hash(issuer, subject);
        for removed in &mut self.removed_sign_ins.people {
            removed.identities.retain(|other| *other != hash);
        }
        Ok(true)
    }
}

/// Why a sign-in through the proxy made no session.
#[derive(Debug)]
pub(crate) enum Refusal {
    Reason(Reason),
    Store(io::Error),
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        Self::Store(error)
    }
}

/// Finds or makes the account `identity` signs in to, under the state folder's lock, so that
/// two first sign-ins at once make one account. Returns the account's key.
pub(crate) fn sign_in(
    state: &StateDir,
    rules: &Rules,
    identity: &Identity,
) -> Result<String, Refusal> {
    let refused = |reason| Err(Refusal::Reason(reason));
    // Without the lock first: most sign-ins are of linked people and change nothing.
    match state.load()?.team.decide(rules, identity, now()) {
        Decision::Existing(key) => return Ok(key),
        Decision::Refused(reason) => return refused(reason),
        _ => {}
    }
    let name = identity
        .name
        .clone()
        .or_else(|| label(identity.email.split('@').next().unwrap_or_default()).ok())
        .unwrap_or_else(|| "Member".to_owned());
    // Made outside the lock: an unknown password nobody can use, until a reset gives one.
    let password = Password::derive(&secrets::random_secret());
    state.update(|fleet| {
        let team = &mut fleet.team;
        let decision = team.decide(rules, identity, now());
        // Only the operator's `admin` rule for one exact email makes an administrator here.
        let confirmed = matches!(
            decision,
            Decision::Rule {
                role: Role::Admin,
                ..
            }
        );
        let key = match decision {
            Decision::Existing(key) => return Ok(key),
            Decision::Refused(reason) => return refused(reason),
            Decision::Link { email } => team
                .people
                .iter()
                .find(|person| person.email == email)
                .map(|person| person.key.clone())
                .ok_or(Refusal::Reason(Reason::NotInvited))?,
            Decision::Invitation(role) => {
                let time = now();
                team.links.retain(|link| {
                    !(link.reset.is_none() && link.email == identity.email && link.expires > time)
                });
                team.add(name, identity.email.clone(), role, password)
                    .map_err(|_| Refusal::Reason(Reason::NotInvited))?
            }
            Decision::Rule { role, .. } => team
                .add(name, identity.email.clone(), role, password)
                .map_err(|_| Refusal::Reason(Reason::NotInvited))?,
        };
        team.link_identity(&key, &identity.issuer, &identity.subject, confirmed)
            .map_err(|_| Refusal::Reason(Reason::NeedsLink))?;
        Ok(key)
    })
}

/// The signed-in member with `key` links `identity` to their own account, with their password:
/// the only way, besides the operator, that an administrator account gets linked.
pub(crate) fn link_own(
    shared: &Shared,
    key: &str,
    password: &str,
    identity: &Identity,
    client: Client,
) -> Result<bool, Error> {
    check_password(shared, key, password, client)?;
    let linked = shared.state.update(|fleet| {
        fleet
            .team
            .link_identity(key, &identity.issuer, &identity.subject, true)
    })?;
    shared.refresh();
    Ok(linked)
}

/// The signed-in member with `key` unlinks their sign-ins from `issuer`, with their password.
pub(crate) fn unlink_own(
    shared: &Shared,
    key: &str,
    password: &str,
    issuer: &str,
    client: Client,
) -> Result<usize, Error> {
    check_password(shared, key, password, client)?;
    let removed = shared.state.update(|fleet| {
        let person = fleet
            .team
            .people
            .iter_mut()
            .find(|person| person.key == key)
            .ok_or(Error::SignedOut)?;
        let before = person.sign_in_proxy.len();
        person.sign_in_proxy.retain(|own| own.issuer != issuer);
        Ok::<_, Error>(before - person.sign_in_proxy.len())
    })?;
    shared.refresh();
    if removed > 0 {
        shared.end_unlinked_sessions();
    }
    Ok(removed)
}

fn check_password(shared: &Shared, key: &str, password: &str, client: Client) -> Result<(), Error> {
    let team = shared.fleet().team;
    let person = team.person(key)?;
    shared.sign_ins.attempt(client, &person.email)?;
    if !person.password.matches(password) {
        return Err(Error::Credentials);
    }
    shared.sign_ins.clear(client, &person.email);
    Ok(())
}

/// Whose sign-ins were linked or unlinked, and what that changed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Changed {
    /// The id of the person.
    pub person: String,
    /// How many sign-ins were linked, confirmed or unlinked.
    pub sign_ins: usize,
}

/// The operator links the account with `email` to the identity `subject` of `issuer`.
pub(crate) fn link(
    state: &StateDir,
    email: &str,
    issuer: &str,
    subject: &str,
) -> Result<Changed, Error> {
    link_if(state, email, issuer, subject, |_, _| Ok(()))
}

/// The same when `may` agrees to it, asked about the accounts as the file has them and the id of
/// the person with that address.
pub(crate) fn link_if<E: From<Error> + From<io::Error>>(
    state: &StateDir,
    email: &str,
    issuer: &str,
    subject: &str,
    may: impl FnOnce(&Team, &str) -> Result<(), E>,
) -> Result<Changed, E> {
    let email = address(email)?;
    if subject.is_empty() || subject.chars().count() > 120 || subject.chars().any(char::is_control)
    {
        return Err(Error::Invalid(
            "Give the subject of 1 to 120 characters the proxy's tokens carry.",
        )
        .into());
    }
    state.update(|fleet| {
        let (person, key) = with_email(&fleet.team, &email)?;
        may(&fleet.team, &person)?;
        let linked = fleet.team.link_identity(&key, issuer, subject, true)?;
        Ok(Changed {
            person,
            sign_ins: usize::from(linked),
        })
    })
}

/// The operator unlinks every sign-in of the account with `email`.
pub(crate) fn unlink(state: &StateDir, email: &str) -> Result<Changed, Error> {
    unlink_if(state, email, |_, _| Ok(()))
}

/// The same when `may` agrees to it, asked like the one of [`link_if`].
pub(crate) fn unlink_if<E: From<Error> + From<io::Error>>(
    state: &StateDir,
    email: &str,
    may: impl FnOnce(&Team, &str) -> Result<(), E>,
) -> Result<Changed, E> {
    let email = address(email)?;
    state.update(|fleet| {
        let (person, key) = with_email(&fleet.team, &email)?;
        may(&fleet.team, &person)?;
        let mut sign_ins = 0;
        if let Some(owner) = (fleet.team.people.iter_mut()).find(|person| person.key == key) {
            sign_ins = owner.sign_in_proxy.len();
            owner.sign_in_proxy.clear();
        }
        Ok(Changed { person, sign_ins })
    })
}

/// The id and the key of the person with this address.
fn with_email(team: &Team, email: &str) -> Result<(String, String), Error> {
    (team.people.iter())
        .find(|person| person.email == email)
        .map(|person| (person.id.clone(), person.key.clone()))
        .ok_or(Error::Invalid("Nobody on the team has that email."))
}

/// How a role reads in the commands' output.
pub(crate) fn role_name(role: Role) -> &'static str {
    match role {
        Role::Admin => "admin",
        Role::Developer => "developer",
        Role::Qa => "qa",
        Role::Viewer => "viewer",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rules() -> Rules {
        crate::sign_in_proxy::config::parse(
            json!({"version":1,"header":"x-auth-token","keys_url":"https://sso.example.com/keys",
                "issuer":"https://sso.example.com","audience":"fleet",
                "new_people":[{"email":"lead@example.com","role":"admin"},
                    {"claim":"groups","value":"mobile-qa","role":"qa"},
                    {"email_domain":"example.com","role":"viewer"}]})
            .to_string()
            .as_bytes(),
        )
        .unwrap()
    }

    fn identity(subject: &str, email: &str) -> Identity {
        Identity {
            issuer: "https://sso.example.com".into(),
            subject: subject.into(),
            email: email.into(),
            email_verified: true,
            name: None,
            expires: now() + 300,
            claims: Default::default(),
        }
    }

    fn scratch(name: &str) -> StateDir {
        let path = std::env::temp_dir().join(format!(
            "tether-hub-sign-in-{name}-{}-{}",
            std::process::id(),
            &secrets::random_secret()[..8]
        ));
        StateDir::open(path).unwrap()
    }

    fn role_of(state: &StateDir, key: &str) -> Role {
        state.load().unwrap().team.person(key).unwrap().role
    }

    #[test]
    fn new_people_follow_the_first_rule_and_never_get_in_without_one() {
        let state = scratch("rules");
        let rules = rules();
        let lead = sign_in(&state, &rules, &identity("1", "lead@example.com")).unwrap();
        assert_eq!(role_of(&state, &lead), Role::Admin);
        let mut tester = identity("2", "tester@example.com");
        tester.claims.insert("groups".into(), json!(["mobile-qa"]));
        let tester = sign_in(&state, &rules, &tester).unwrap();
        assert_eq!(role_of(&state, &tester), Role::Qa);
        let viewer = sign_in(&state, &rules, &identity("3", "viewer@example.com")).unwrap();
        assert_eq!(role_of(&state, &viewer), Role::Viewer);
        assert!(matches!(
            sign_in(&state, &rules, &identity("4", "someone@other.example")),
            Err(Refusal::Reason(Reason::NotInvited))
        ));
        // Linked: the same pair reaches the same account, whatever email it carries now.
        let renamed = sign_in(&state, &rules, &identity("3", "renamed@other.example")).unwrap();
        assert_eq!(renamed, viewer);
        assert_eq!(state.load().unwrap().team.people.len(), 3);
    }

    #[test]
    fn a_reused_email_never_reaches_the_account_of_its_old_owner() {
        let state = scratch("reused");
        let rules = rules();
        initialize(&state, "Admin", "admin@example.com", "correct horse").unwrap();
        let first = sign_in(&state, &rules, &identity("old", "dev@example.com")).unwrap();
        // Another subject with the same email: the account already has an identity from this
        // issuer, so it is not linked again.
        assert!(matches!(
            sign_in(&state, &rules, &identity("new", "dev@example.com")),
            Err(Refusal::Reason(Reason::NeedsLink))
        ));
        assert_eq!(state.load().unwrap().team.people.len(), 2);
        assert_eq!(
            state
                .load()
                .unwrap()
                .team
                .linked_key(&identity("old", "x@example.com")),
            Some(first.as_str())
        );
    }

    #[test]
    fn an_administrator_is_linked_only_on_purpose() {
        let state = scratch("admin");
        let rules = rules();
        let admin = initialize(&state, "Admin", "admin@example.com", "correct horse").unwrap();
        assert!(matches!(
            sign_in(&state, &rules, &identity("a", "admin@example.com")),
            Err(Refusal::Reason(Reason::NeedsLink))
        ));
        let linked = link(&state, "admin@example.com", &rules.issuer, "a").unwrap();
        assert_eq!(linked.sign_ins, 1);
        assert_eq!(
            sign_in(&state, &rules, &identity("a", "x@y.example")).unwrap(),
            admin
        );
        assert!(
            link(&state, "admin@example.com", &rules.issuer, "b").is_err(),
            "a second identity from the same issuer"
        );
        let unlinked = unlink(&state, "admin@example.com").unwrap();
        assert_eq!(unlinked, linked);
        assert!(matches!(
            sign_in(&state, &rules, &identity("a", "admin@example.com")),
            Err(Refusal::Reason(Reason::NeedsLink))
        ));
    }

    #[test]
    fn a_removed_member_stays_out_until_invited_again() {
        let state = scratch("removed");
        let rules = rules();
        initialize(&state, "Admin", "admin@example.com", "correct horse").unwrap();
        let viewer = sign_in(&state, &rules, &identity("v", "viewer@example.com")).unwrap();
        state
            .update(|fleet| {
                let index = fleet
                    .team
                    .people
                    .iter()
                    .position(|p| p.key == viewer)
                    .unwrap();
                fleet.team.remember_removed(index);
                fleet.team.people.remove(index);
                Ok::<_, io::Error>(())
            })
            .unwrap();
        for who in [
            identity("v", "viewer@example.com"),
            identity("v", "new@example.com"),
            identity("w", "viewer@example.com"),
        ] {
            assert!(
                matches!(
                    sign_in(&state, &rules, &who),
                    Err(Refusal::Reason(Reason::Removed))
                ),
                "{who:?}"
            );
        }
        state
            .update(|fleet| {
                fleet.team.invited_again("viewer@example.com");
                Ok::<_, io::Error>(())
            })
            .unwrap();
        sign_in(&state, &rules, &identity("v", "viewer@example.com")).unwrap();
    }

    #[test]
    fn an_address_from_before_a_change_makes_no_second_account() {
        let state = scratch("former");
        let rules = rules();
        initialize(&state, "Admin", "admin@example.com", "correct horse").unwrap();
        let change = |edit: &dyn Fn(&mut Team)| {
            state
                .update(|fleet| {
                    edit(&mut fleet.team);
                    Ok::<_, io::Error>(())
                })
                .unwrap();
        };
        change(&|team| {
            let password = Password::derive("a test password");
            team.add("M".into(), "m@example.com".into(), Role::Viewer, password)
                .unwrap();
            team.change_address("m@example.com", "m@other.example")
                .unwrap();
        });
        let before = identity("m", "m@example.com");
        assert!(matches!(
            sign_in(&state, &rules, &before),
            Err(Refusal::Reason(Reason::NeedsLink))
        ));
        change(&|team| {
            team.remember_removed(1);
            team.people.remove(1);
        });
        assert!(matches!(
            sign_in(&state, &rules, &before),
            Err(Refusal::Reason(Reason::Removed))
        ));
        change(&|team| team.invited_again("m@example.com"));
        sign_in(&state, &rules, &before).unwrap();
    }

    #[test]
    fn a_full_list_of_removed_people_stops_new_people_rather_than_forgetting_one() {
        let state = scratch("full");
        let rules = rules();
        state
            .update(|fleet| {
                fleet.team.removed_sign_ins.people = (0..REMOVED)
                    .map(|n| RemovedPerson {
                        email: n.to_string(),
                        former: vec![],
                        identities: vec![],
                    })
                    .collect();
                // A team always keeps its administrator.
                fleet.team.add(
                    "Admin".into(),
                    "admin@example.com".into(),
                    Role::Admin,
                    Password::derive("x"),
                )?;
                fleet.team.add(
                    "Gone".into(),
                    "gone@example.com".into(),
                    Role::Viewer,
                    Password::derive("x"),
                )?;
                fleet.team.remember_removed(1);
                fleet.team.people.remove(1);
                Ok::<_, Error>(())
            })
            .unwrap();
        let team = state.load().unwrap().team;
        assert_eq!(team.removed_people(), (REMOVED, true));
        assert_eq!(team.people.len(), 1);
        let result = sign_in(&state, &rules, &identity("g", "gone@example.com"));
        assert!(
            matches!(result, Err(Refusal::Reason(Reason::NotInvited))),
            "{result:?}"
        );
        assert_eq!(state.load().unwrap().team.removed_people(), (REMOVED, true));
    }

    #[test]
    fn two_first_sign_ins_at_once_make_one_account() {
        let state = scratch("race");
        initialize(&state, "Admin", "admin@example.com", "correct horse").unwrap();
        let rules = std::sync::Arc::new(rules());
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (state, rules) = (state.clone(), rules.clone());
                std::thread::spawn(move || {
                    sign_in(&state, &rules, &identity("r", "race@example.com")).unwrap()
                })
            })
            .collect();
        let keys: BTreeSet<String> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(keys.len(), 1);
        assert_eq!(state.load().unwrap().team.people.len(), 2);
    }

    #[test]
    fn until_there_is_an_administrator_only_the_admin_rule_s_email_gets_in() {
        let state = scratch("not-set-up");
        let rules = rules();
        for who in [
            identity("v", "viewer@example.com"),
            identity("x", "someone@other.example"),
        ] {
            assert!(
                matches!(
                    sign_in(&state, &rules, &who),
                    Err(Refusal::Reason(Reason::NotSetUp))
                ),
                "{who:?}"
            );
        }
        assert!(!state.load().unwrap().has_accounts());
        // A team that has people but no administrator (an older hub let a rule make one) is
        // refused new people too.
        state
            .update(|fleet| {
                fleet.team.add(
                    "Viewer".into(),
                    "first@example.com".into(),
                    Role::Viewer,
                    Password::derive("x"),
                )
            })
            .unwrap();
        assert!(matches!(
            sign_in(&state, &rules, &identity("v", "viewer@example.com")),
            Err(Refusal::Reason(Reason::NotSetUp))
        ));
        // The operator's admin rule for one exact email makes the administrator, confirmed.
        let lead = sign_in(&state, &rules, &identity("l", "lead@example.com")).unwrap();
        assert_eq!(role_of(&state, &lead), Role::Admin);
        assert_eq!(
            sign_in(&state, &rules, &identity("l", "lead@example.com")).unwrap(),
            lead
        );
    }

    #[test]
    fn the_admin_rule_needs_an_address_someone_verified() {
        let unverified = |subject: &str, email: &str| Identity {
            email_verified: false,
            ..identity(subject, email)
        };
        let refused = |state: &StateDir, rules: &Rules, who: &Identity| {
            matches!(
                sign_in(state, rules, who),
                Err(Refusal::Reason(Reason::EmailNotVerified))
            )
        };
        // Neither the first administrator, nor one more, nor a viewer by the later rule.
        let state = scratch("unverified");
        let mut rules = rules();
        assert!(refused(
            &state,
            &rules,
            &unverified("l", "lead@example.com")
        ));
        assert!(!state.load().unwrap().has_accounts());
        initialize(&state, "Admin", "admin@example.com", "correct horse").unwrap();
        assert!(refused(
            &state,
            &rules,
            &unverified("l", "lead@example.com")
        ));
        // Other rules stay as they are.
        let viewer = sign_in(&state, &rules, &unverified("v", "viewer@example.com")).unwrap();
        assert_eq!(role_of(&state, &viewer), Role::Viewer);
        // The operator says the provider checks every address.
        rules.provider_verifies_email = true;
        let lead = sign_in(&state, &rules, &unverified("l", "lead@example.com")).unwrap();
        assert_eq!(role_of(&state, &lead), Role::Admin);
    }

    #[test]
    fn a_promotion_drops_the_sign_ins_nobody_confirmed() {
        let state = scratch("promotion");
        let rules = rules();
        initialize(&state, "Admin", "admin@example.com", "correct horse").unwrap();
        let ruled = sign_in(&state, &rules, &identity("r", "ruled@example.com")).unwrap();
        let early = sign_in(&state, &rules, &identity("e", "early@example.com")).unwrap();
        // The operator confirms the second one while it is still a member's.
        for sign_ins in [1, 0] {
            let linked = link(&state, "early@example.com", &rules.issuer, "e").unwrap();
            assert_eq!(linked.sign_ins, sign_ins);
        }
        state
            .update(|fleet| {
                for person in &mut fleet.team.people {
                    if person.key == ruled || person.key == early {
                        person.role = Role::Admin;
                        person.promoted();
                    }
                }
                Ok::<_, io::Error>(())
            })
            .unwrap();
        assert!(matches!(
            sign_in(&state, &rules, &identity("r", "ruled@example.com")),
            Err(Refusal::Reason(Reason::NeedsLink))
        ));
        assert_eq!(
            sign_in(&state, &rules, &identity("e", "early@example.com")).unwrap(),
            early
        );
        let linked = link(&state, "ruled@example.com", &rules.issuer, "r").unwrap();
        assert_eq!(linked.sign_ins, 1);
        assert_eq!(
            sign_in(&state, &rules, &identity("r", "ruled@example.com")).unwrap(),
            ruled
        );
    }

    #[test]
    fn an_unconfirmed_sign_in_never_reaches_an_administrator() {
        let state = scratch("unconfirmed");
        let rules = rules();
        initialize(&state, "Admin", "admin@example.com", "correct horse").unwrap();
        let key = sign_in(&state, &rules, &identity("u", "later@example.com")).unwrap();
        // A role set without the promotion step, as an older hub could leave it.
        state
            .update(|fleet| {
                for person in &mut fleet.team.people {
                    if person.key == key {
                        person.role = Role::Admin;
                    }
                }
                Ok::<_, io::Error>(())
            })
            .unwrap();
        assert!(matches!(
            sign_in(&state, &rules, &identity("u", "later@example.com")),
            Err(Refusal::Reason(Reason::NeedsLink))
        ));
    }
}
