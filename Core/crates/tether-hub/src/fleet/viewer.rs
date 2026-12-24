//! Who looks at the devices of the fleet: a device token, or a person signed in on the page, who
//! sees what their own device tokens see together.

use super::Shared;
use crate::accounts::Team;

/// A caller of the lists a device token reads. It says what may be seen and gives no right to
/// hold anything: a claim always needs the token itself.
#[derive(Clone, Copy)]
pub(crate) enum Viewer<'a> {
    /// A device token, by the hash of its secret.
    Token(&'a str),
    /// A person, by the key of their account.
    Person(&'a str),
}

impl<'a> From<&'a str> for Viewer<'a> {
    fn from(hash: &'a str) -> Self {
        Self::Token(hash)
    }
}

impl<'a> From<&'a String> for Viewer<'a> {
    fn from(hash: &'a String) -> Self {
        Self::Token(hash)
    }
}

/// The tokens a viewer sees through, by their ids and hashes.
pub(super) struct Seeing(Vec<(String, String)>);

impl Viewer<'_> {
    /// The tokens to ask the pools about. None for a token that does nothing any more, and for a
    /// person who left or may only look on.
    pub(super) fn seeing(self, team: &Team) -> Option<Seeing> {
        Some(Seeing(match self {
            Self::Token(hash) => vec![(team.device_token_id(hash)?.to_owned(), hash.to_owned())],
            Self::Person(key) => (team.own_device_tokens(key)?.into_iter())
                .map(|token| (token.id.to_owned(), token.hash.to_owned()))
                .collect(),
        }))
    }

    /// The key of the account whose view of the devices applies.
    pub(crate) fn account(self, team: &Team) -> Option<&str> {
        match self {
            Self::Token(hash) => team.device_key(hash),
            Self::Person(key) => team.own_key(key),
        }
    }
}

/// A working device token of a person, for that person.
pub(crate) struct Own {
    pub id: String,
    pub hash: String,
    pub name: String,
}

impl Shared {
    /// The device tokens of the person with account `key`. Empty as well for somebody who may
    /// have none.
    pub(crate) fn own_tokens(&self, key: &str) -> Vec<Own> {
        let fleet = self.fleet();
        let tokens = fleet.team.own_device_tokens(key).unwrap_or_default();
        (tokens.into_iter())
            .map(|token| Own {
                id: token.id.to_owned(),
                hash: token.hash.to_owned(),
                name: token.name.to_owned(),
            })
            .collect()
    }
}

impl Seeing {
    /// Whether `allows` one of the tokens. A person without a device token is asked about as the
    /// token they could make: one that no pool names yet.
    pub(super) fn any(&self, allows: impl Fn(&str) -> bool) -> bool {
        self.0.iter().any(|(id, _)| allows(id)) || (self.0.is_empty() && allows(""))
    }

    /// The first answer `find` has for one of the tokens.
    pub(super) fn find<T>(&self, find: impl Fn(&str) -> Option<T>) -> Option<T> {
        self.0.iter().find_map(|(id, _)| find(id))
    }

    /// Whether one of the tokens is the one with this hash.
    pub(super) fn has(&self, wanted: impl Fn(&str) -> bool) -> bool {
        self.0.iter().any(|(_, hash)| wanted(hash))
    }
}
