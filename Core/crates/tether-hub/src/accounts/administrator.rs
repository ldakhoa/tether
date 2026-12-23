//! Administrator tokens, and every token of the workspace as an administrator sees them.
//!
//! An administrator token does from another computer a named part of what its owner does on the
//! fleet page (see `crate::administration::Action::for_token`), and nothing else. It works only
//! while the `admin-tokens` setting is on and its owner is an administrator, for at most
//! [`MAX_TOKEN_DAYS`].

use serde_json::Value;
use tether_hub_link::administration::MAX_TOKEN_DAYS;

use super::{Error, OPERATIONS_HASH, Role, Scope, Team, Token, add_token, identifier, label};
use crate::fleet::now;
use crate::secrets;
use crate::store::HostRecord;

/// What an administrator token stores in front of its hash. As with [`OPERATIONS_HASH`], the kind
/// lives in the hash, so that a hub from before it never matches the hash and refuses the token.
pub(super) const ADMINISTRATOR_HASH: &str = "administrator:";
/// What its secret begins with.
const PREFIX: &str = "thub_admin_";

/// One token of the workspace, without anything of its secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Listed {
    pub id: String,
    pub label: String,
    /// `administrator`, `mac`, `operations`, `devices`, `builds` or `read`.
    pub kind: &'static str,
    /// The person it belongs to: id and name.
    pub person: String,
    pub person_name: String,
    pub created: Option<i64>,
    pub expires: Option<i64>,
    /// The Mac it connects.
    pub host: Option<String>,
}

/// A new administrator token. Its secret is shown once.
#[derive(Debug)]
pub(crate) struct Created {
    pub id: String,
    pub secret: String,
    pub person: String,
    pub expires: i64,
}

impl Token {
    pub(super) fn administrator(&self) -> bool {
        self.hash.starts_with(ADMINISTRATOR_HASH)
    }

    fn kind(&self) -> &'static str {
        if self.administrator() {
            "administrator"
        } else if self.host.is_some() {
            "mac"
        } else if self.hash.starts_with(OPERATIONS_HASH) {
            "operations"
        } else if self.devices {
            "devices"
        } else if self.write {
            "builds"
        } else {
            "read"
        }
    }
}

/// The hash of `bearer` if it is written like an administrator token.
pub(crate) fn hash_of(bearer: &str) -> Option<String> {
    let secret = bearer.strip_prefix(PREFIX)?;
    secrets::well_formed(secret).then(|| secrets::hash(bearer))
}

impl Team {
    /// The id of administrator token `hash` if it works now: not expired, and its owner is still
    /// an administrator. Whether such tokens work at all is a setting.
    pub(crate) fn admin_token(&self, hash: &str) -> Option<&str> {
        (self.people.iter())
            .filter(|owner| owner.role == Role::Admin)
            .flat_map(|owner| owner.tokens.iter())
            .find(|token| {
                token.host.is_none()
                    && (token.hash.strip_prefix(ADMINISTRATOR_HASH))
                        .is_some_and(|stored| stored == hash)
                    // One without an end would be damaged, not everlasting.
                    && token.expires.is_some_and(|until| until > now())
            })
            .map(|token| token.id.as_str())
    }

    /// Every token of everyone.
    pub(crate) fn listed_tokens(&self) -> Vec<Listed> {
        (self.people.iter())
            .flat_map(|owner| owner.tokens.iter().map(move |token| (owner, token)))
            .map(|(owner, token)| Listed {
                id: token.id.clone(),
                label: token.name.clone(),
                kind: token.kind(),
                person: owner.id.clone(),
                person_name: owner.name.clone(),
                created: token.created,
                expires: token.expires,
                host: token.host.clone(),
            })
            .collect()
    }

    pub(crate) fn has_person(&self, id: &str) -> bool {
        self.people.iter().any(|person| person.id == id)
    }

    /// The id of the person `wanted` names by id or address; without it, the only administrator.
    pub(crate) fn administrator_named(&self, wanted: Option<&str>) -> Result<String, Error> {
        let mut administrators = (self.people.iter()).filter(|person| person.role == Role::Admin);
        let found = match wanted {
            Some(wanted) => administrators
                .find(|person| person.id == wanted || person.email.eq_ignore_ascii_case(wanted))
                .ok_or(Error::Invalid("No administrator has this id or address."))?,
            None => match (administrators.next(), administrators.next()) {
                (Some(only), None) => only,
                (None, _) => {
                    return Err(Error::Invalid(
                        "The workspace has no administrator yet. Set it up on the fleet page first.",
                    ));
                }
                _ => {
                    return Err(Error::Invalid(
                        "Several people are administrators. Say whose token it is with person: an id or an address.",
                    ));
                }
            },
        };
        Ok(found.id.clone())
    }

    /// The id of the person `wanted` names by id or address.
    pub(crate) fn member_named(&self, wanted: &str) -> Result<String, Error> {
        (self.people.iter())
            .find(|person| person.id == wanted || person.email.eq_ignore_ascii_case(wanted))
            .map(|person| person.id.clone())
            .ok_or(Error::Invalid(
                "Nobody in the workspace has this id or address.",
            ))
    }

    /// Makes a token of `person` for the hub's own computer, with the checks and limits of the
    /// fleet page. Returns its id, its secret and when it ends.
    pub(crate) fn add_token_for(
        &mut self,
        hosts: &mut Vec<HostRecord>,
        person: &str,
        name: &str,
        days: Option<u32>,
        scope: Scope,
    ) -> Result<(String, String, Option<i64>), Error> {
        let owner = (self.people.iter_mut())
            .find(|owner| owner.id == person)
            .ok_or(Error::Forbidden)?;
        let (id, secret) = add_token(owner, hosts, name, days, scope)?;
        let expires = (owner.tokens.iter())
            .find(|token| token.id == id)
            .and_then(|token| token.expires);
        Ok((id, secret, expires))
    }

    /// Makes an administrator token for administrator `person`.
    pub(crate) fn add_administrator_token(
        &mut self,
        person: &str,
        name: &str,
        days: &Value,
    ) -> Result<Created, Error> {
        let days = (days.as_u64())
            .and_then(|days| u32::try_from(days).ok())
            .filter(|days| (1..=MAX_TOKEN_DAYS).contains(days))
            .ok_or(Error::Invalid(
                "An administrator token needs a lifetime of 1 to 90 days.",
            ))?;
        let name = label(name)?;
        let owner = (self.people.iter_mut())
            .find(|owner| owner.id == person && owner.role == Role::Admin)
            .ok_or(Error::Forbidden)?;
        if owner.tokens.len() >= 100 {
            return Err(Error::Invalid("Revoke an old token before adding another."));
        }
        let secret = format!("{PREFIX}{}", secrets::random_secret());
        let created = now();
        let token = Token {
            id: identifier(),
            name,
            created: Some(created),
            hash: format!("{ADMINISTRATOR_HASH}{}", secrets::hash(&secret)),
            host: None,
            write: false,
            devices: false,
            expires: Some(created + i64::from(days) * 86400),
        };
        let made = Created {
            id: token.id.clone(),
            secret,
            person: owner.id.clone(),
            expires: created + i64::from(days) * 86400,
        };
        owner.tokens.push(token);
        Ok(made)
    }

    /// Revokes the tokens with these ids, a Mac's together with the Mac's entry, as the button on
    /// the page does. Returns the ids that were there.
    pub(crate) fn revoke_tokens(
        &mut self,
        hosts: &mut Vec<HostRecord>,
        ids: &[String],
    ) -> Vec<String> {
        let mut gone = Vec::new();
        for person in &mut self.people {
            person.revoke(hosts, |token| {
                let chosen = ids.contains(&token.id);
                if chosen {
                    gone.push(token.id.clone());
                }
                chosen
            });
        }
        gone
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::{Password, Person};
    use super::*;

    fn team() -> Team {
        let mut team = Team::default();
        for (name, role) in [("Test admin", Role::Admin), ("Test viewer", Role::Viewer)] {
            let email = format!("{}@example.com", name.replace(' ', "-").to_lowercase());
            (team.add(
                name.into(),
                email,
                role,
                Password::derive("a test password"),
            ))
            .unwrap();
        }
        team
    }

    fn admin(team: &mut Team) -> &mut Person {
        &mut team.people[0]
    }

    #[test]
    fn an_administrator_token_works_until_it_ends_or_its_owner_is_no_administrator() {
        let mut team = team();
        let owner = team.administrator_named(None).unwrap();
        let made = (team.add_administrator_token(&owner, "Night shift", &json!(90))).unwrap();
        let hash = hash_of(&made.secret).unwrap();
        assert_eq!(team.admin_token(&hash), Some(made.id.as_str()));
        assert!(
            team.admin_token(&format!("{ADMINISTRATOR_HASH}{hash}"))
                .is_none()
        );
        let stored = serde_json::to_string(&team).unwrap();
        assert!(!stored.contains(&made.secret), "only its hash is kept");

        // Nothing else takes it for one of its own.
        assert!(team.operations_token(&hash).is_none());
        assert!(team.token_status(&hash).is_none());
        let kept = format!("{ADMINISTRATOR_HASH}{hash}");
        for given in [&hash, &kept] {
            assert!(team.api_key_hash(given, false).is_none());
            assert!(team.device_key(given).is_none());
            assert!(team.token_status(given).is_none());
        }
        assert!(team.api_key(&made.secret, false).is_none());

        admin(&mut team).role = Role::Developer;
        assert!(team.admin_token(&hash).is_none());
        admin(&mut team).role = Role::Admin;
        admin(&mut team).tokens[0].expires = Some(now() - 1);
        assert!(team.admin_token(&hash).is_none(), "it ended");
        admin(&mut team).tokens[0].expires = None;
        assert!(team.admin_token(&hash).is_none(), "one always ends");
    }

    #[test]
    fn an_administrator_token_needs_an_administrator_and_a_short_life() {
        let mut team = team();
        let viewer = team.people[1].id.clone();
        let owner = team
            .administrator_named(Some("TEST-ADMIN@example.com"))
            .unwrap();
        assert!(team.administrator_named(Some(&viewer)).is_err());
        for days in [
            json!(0),
            json!(91),
            json!(null),
            json!("30"),
            json!(1.5),
            json!(-1),
        ] {
            assert!(
                team.add_administrator_token(&owner, "Night shift", &days)
                    .is_err(),
                "{days}"
            );
        }
        assert!(matches!(
            team.add_administrator_token(&viewer, "Night shift", &json!(1)),
            Err(Error::Forbidden)
        ));
        team.people[1].role = Role::Admin;
        assert!(
            team.administrator_named(None).is_err(),
            "with two of them the token's owner has to be named"
        );
        for number in 0..100 {
            (team.add_administrator_token(&owner, &format!("Token {number}"), &json!(1))).unwrap();
        }
        assert!(
            team.add_administrator_token(&owner, "One more", &json!(1))
                .is_err()
        );
    }

    #[test]
    fn revoking_takes_the_macs_entry_with_its_token() {
        let mut team = team();
        let token = |id: &str, host: Option<&str>| Token {
            id: id.into(),
            name: id.into(),
            created: Some(1),
            hash: format!("hash-{id}"),
            host: host.map(Into::into),
            write: false,
            devices: false,
            expires: None,
        };
        team.people[0].tokens = vec![token("a", Some("studio-mac")), token("b", None)];
        team.people[1].tokens = vec![token("c", None)];
        let mut hosts = vec![HostRecord {
            device_tags: Default::default(),
            drain_agents: false,
            id: "studio-mac".into(),
            name: "Studio Mac".into(),
            token_hash: "hash-a".into(),
            created_at: 1,
        }];
        let kinds: Vec<_> = team
            .listed_tokens()
            .iter()
            .map(|token| token.kind)
            .collect();
        assert_eq!(kinds, ["mac", "read", "read"]);
        let gone = team.revoke_tokens(&mut hosts, &["a".into(), "c".into(), "x".into()]);
        assert_eq!(gone, ["a", "c"]);
        assert!(hosts.is_empty());
        let left: Vec<_> = team
            .listed_tokens()
            .into_iter()
            .map(|token| token.id)
            .collect();
        assert_eq!(left, ["b"]);
    }
}
