//! The owner of a hub that nobody has signed in to yet: what `tether lend` makes when it sets up a
//! hub without asking for an email address and a password.
//!
//! The hub has an owner from its first moment, so nobody can claim it on the fleet page. That owner
//! has no password, and nothing a person types is taken for one. Whoever works on the hub's own
//! computer gives the owner an address and a password with `admin init` or `init`. Its tokens stay.

use super::{Error, Password, Person, Role, Team, WORK, address};
use crate::secrets;
use crate::store::{Fleet, StateDir};

/// The address such an owner has until it gets a real one. The domain exists nowhere (RFC 2606),
/// so no mail and no sign-in service ever speaks for it.
const NO_ADDRESS: &str = "owner@tether-lend.invalid";
const NAME: &str = "Administrator";

impl Password {
    /// No password at all. A hub from before it finds no digest either and refuses every one.
    fn none() -> Self {
        Self {
            salt: secrets::random_secret(),
            digest: String::new(),
            iterations: WORK,
        }
    }

    pub(super) fn is_none(&self) -> bool {
        self.digest.is_empty()
    }
}

impl Team {
    fn open_owner(&mut self) -> Option<&mut Person> {
        (self.people.iter_mut())
            .find(|person| person.role == Role::Admin && person.password.is_none())
    }

    /// Whether the hub belongs to an owner who has no password yet.
    pub(crate) fn has_open_owner(&self) -> bool {
        (self.people.iter()).any(|person| person.role == Role::Admin && person.password.is_none())
    }

    #[cfg(test)]
    pub(crate) fn with_a_second_administrator(mut self) -> Self {
        let password = Password::derive("a test password");
        (self.add(
            "Ben".into(),
            "ben@example.com".into(),
            Role::Admin,
            password,
        ))
        .unwrap();
        self
    }

    pub(crate) fn has_token(&self, id: &str) -> bool {
        (self.people.iter()).any(|person| person.tokens.iter().any(|token| token.id == id))
    }

    /// Whether that owner is the only person, invited nobody and has no tokens but `tokens`.
    pub(crate) fn is_untouched(&self, tokens: &[String]) -> bool {
        match self.people.as_slice() {
            [owner] => {
                owner.password.is_none()
                    && self.links.is_empty()
                    && owner.tokens.iter().all(|token| tokens.contains(&token.id))
            }
            _ => false,
        }
    }
}

/// Gives a hub without accounts an owner who has no password.
pub(crate) fn hold(state: &StateDir) -> Result<(), Error> {
    state.update(|fleet| {
        if fleet.has_accounts() || !fleet.hosts.is_empty() || !fleet.invites.is_empty() {
            return Err(Error::Initialized);
        }
        let team = &mut fleet.team;
        team.add(
            NAME.into(),
            NO_ADDRESS.into(),
            Role::Admin,
            Password::none(),
        )
        .map(|_| ())
    })
}

/// Whether someone still has to set up an administrator who can sign in.
pub(crate) fn awaits_administrator(fleet: &Fleet) -> bool {
    !fleet.has_accounts() || fleet.team.has_open_owner()
}

/// Sets up the administrator who can sign in, for a command on the hub's own computer: the owner
/// without a password gets this address and password and keeps its tokens.
pub(crate) fn set_up(state: &StateDir, email: &str, password: &str) -> Result<(), Error> {
    state.update(prepare(state, email, password)?)
}

/// Derive the password before taking the roster lock. The caller may also publish the hub's
/// origin in this same update. Recheck under the lock that the owner can still be assigned.
pub(crate) fn prepare(
    state: &StateDir,
    email: &str,
    password: &str,
) -> Result<impl FnOnce(&mut Fleet) -> Result<(), Error>, Error> {
    let current = state.load()?;
    if !awaits_administrator(&current) {
        return Err(Error::Initialized);
    }
    let existing = current.team.has_open_owner();
    let email = address(email)?;
    let digest = Password::new(password)?;
    Ok(move |fleet: &mut Fleet| {
        if !existing {
            if fleet.has_accounts() {
                return Err(Error::Initialized);
            }
            return fleet
                .team
                .add(NAME.into(), email, Role::Admin, digest)
                .map(|_| ());
        }
        let team = &mut fleet.team;
        if (team.people.iter()).any(|person| person.email == email) {
            return Err(Error::Invalid(
                "Someone with that email is already on the team.",
            ));
        }
        let owner = team.open_owner().ok_or(Error::Initialized)?;
        owner.email = email;
        owner.password = digest;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Scope, initialize};
    use super::*;

    const EMAIL: &str = "ana@example.com";
    const PASSWORD: &str = "a password of tests";

    fn held() -> (tempfile::TempDir, StateDir) {
        let folder = tempfile::tempdir().unwrap();
        let state = StateDir::open(folder.path().join("hub")).unwrap();
        hold(&state).unwrap();
        (folder, state)
    }

    #[test]
    fn nobody_can_claim_the_hub_or_sign_in_as_its_owner() {
        let (_folder, state) = held();
        let fleet = state.load().unwrap();
        assert!(fleet.has_accounts() && awaits_administrator(&fleet));
        // What the fleet page does with its setup form.
        assert!(matches!(
            initialize(&state, "Someone", EMAIL, PASSWORD),
            Err(Error::Initialized)
        ));
        let owner = &fleet.team.people[0];
        for text in ["", " ", PASSWORD, &owner.password.salt] {
            assert!(!owner.password.matches(text), "“{text}”");
        }
        assert!(matches!(hold(&state), Err(Error::Initialized)));
    }

    #[test]
    fn the_owner_gets_an_address_and_a_password_and_keeps_its_tokens() {
        let (_folder, state) = held();
        let id = (state.update(|fleet| {
            let owner = fleet.team.administrator_named(None)?;
            let scope = Scope {
                devices: true,
                ..Scope::default()
            };
            (fleet.team).add_token_for(&mut fleet.hosts, &owner, "This Mac", None, scope)
        }))
        .map_err(|error: Error| error.to_string())
        .unwrap()
        .0;
        let before = state.load().unwrap();
        assert!(before.team.is_untouched(std::slice::from_ref(&id)));
        assert!(!before.team.is_untouched(&[]));

        assert!(set_up(&state, "no address", PASSWORD).is_err());
        assert!(set_up(&state, EMAIL, "short").is_err());
        assert!(awaits_administrator(&state.load().unwrap()));
        set_up(&state, EMAIL, PASSWORD).unwrap();
        let after = state.load().unwrap();
        assert!(!awaits_administrator(&after));
        assert!(!after.team.is_untouched(std::slice::from_ref(&id)));
        let (was, is) = (&before.team.people[0], &after.team.people[0]);
        assert_eq!((&was.id, &was.key), (&is.id, &is.key));
        assert_eq!(was.tokens, is.tokens);
        assert_eq!(is.email, EMAIL);
        assert!(is.password.matches(PASSWORD));
        // Once is enough: a second time is a hub that has its administrator.
        assert!(matches!(
            set_up(&state, "ben@example.com", PASSWORD),
            Err(Error::Initialized)
        ));
    }

    #[test]
    fn a_hub_that_is_in_use_gets_no_such_owner() {
        let folder = tempfile::tempdir().unwrap();
        let state = StateDir::open(folder.path().join("hub")).unwrap();
        crate::admin::add_host(&state, "Test Mac").unwrap();
        assert!(hold(&state).is_err());
        assert!(!state.load().unwrap().has_accounts());
        set_up(&state, EMAIL, PASSWORD).unwrap();
        assert!(!awaits_administrator(&state.load().unwrap()));
    }
}
