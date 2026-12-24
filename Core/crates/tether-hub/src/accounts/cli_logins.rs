//! Command lines that wait for a member to agree to a token for them.
//!
//! What could go wrong, and what stands against it:
//!
//! - Somebody guesses a user code and approves or reads another person's request: a code is one
//!   of 20^8 and lasts ten minutes, and a member and an address have five wrong ones a minute.
//! - Somebody guesses a device code and fetches the token: it carries 256 random bits.
//! - Somebody starts a login and talks a member into typing the code: the page shows where the
//!   request came from and what it calls itself, no link carries the code, and the token has the
//!   kind and the days the member chose, never more than they could make in Settings.
//! - Somebody asks for pairings without end: 64 are open at once, 8 from one address.
//! - Somebody reads the hub's memory or files: codes are kept as hashes, nothing is written down,
//!   and the token is made when the command line fetches it, so none waits here.
//! - The member is removed, or changes their password, before the token is fetched: the key they
//!   agreed with is looked up again, and their role is asked again.

use std::sync::Mutex;

use tether_hub_link::cli_login::{INTERVAL, LIFETIME, LONGEST_INTERVAL};

use super::few::Few;
use super::{Client, Error, REMEMBERED, Role, Scope, label, lock, token_refusal};
use crate::secrets;

/// Pairings open at once, and those from one address.
const OPEN: usize = 64;
const OPEN_PER_ADDRESS: usize = 8;
/// Wrong user codes within [`WINDOW`] seconds, for a member and for an address.
const WRONG: usize = 5;
const WINDOW: i64 = 60;

/// What a member may choose, in the order the page offers it.
const KINDS: [&str; 3] = ["view", "build", "device"];
/// The longest a token made this way lasts. One without an end is made in Settings.
pub(crate) const DAYS: u32 = 365;

/// What a member agreed to.
#[derive(Debug, Clone)]
pub(crate) struct Grant {
    /// The member's key when they agreed.
    pub key: String,
    pub kind: &'static str,
    pub name: String,
    pub days: u32,
    /// The device pool the token is meant for, whose file the operator edits.
    pub pool: Option<String>,
}

#[derive(Debug, Clone)]
enum Decision {
    Waiting,
    Denied,
    Agreed(Grant),
}

#[derive(Debug)]
struct Pairing {
    /// Hashes of the two codes.
    device: String,
    user: String,
    asked: Asked,
    client: Client,
    /// When the command line asked last, and how long it is to wait between two questions.
    polled: i64,
    interval: u32,
    decision: Decision,
}

/// What a member is shown before they agree. All of it is what the command line said, or where
/// it said it from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Asked {
    pub name: String,
    pub address: Option<String>,
    pub asked: i64,
    pub expires: i64,
}

/// The two codes, which are here and with the command line only.
pub(crate) struct Started {
    pub device: String,
    pub user: String,
}

#[derive(Debug)]
pub(crate) enum Poll {
    /// Nobody decided yet. `early` when the command line did not wait as long as it was told.
    Waiting {
        interval: u32,
        early: bool,
    },
    Denied,
    /// Unknown, over or used.
    Gone,
    Agreed(Grant),
}

pub(crate) struct CliLogins {
    open: Mutex<Vec<Pairing>>,
    wrong: Few,
}

impl Default for CliLogins {
    fn default() -> Self {
        Self {
            open: Mutex::default(),
            wrong: Few::new(WRONG, WINDOW, REMEMBERED),
        }
    }
}

/// What a command line calls itself, as it may be shown. A name with characters that change the
/// direction of the text or cannot be seen could make a sentence of the page say something else.
pub(crate) fn name(raw: &str) -> Result<String, Error> {
    let hidden = |letter: char| {
        matches!(letter, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
            | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}')
    };
    let name = label(raw)?;
    if name.chars().any(hidden) {
        return Err(Error::Invalid("Enter a name of 1 to 60 characters."));
    }
    Ok(name)
}

/// The kinds of token a member with `role` may give a command line.
pub(crate) fn kinds(role: Role) -> Vec<&'static str> {
    KINDS
        .into_iter()
        .filter(|kind| allowed(role, kind).is_ok())
        .collect()
}

/// The kind called `word`, if a member with `role` may make such a token in Settings.
pub(crate) fn allowed(role: Role, word: &str) -> Result<&'static str, Error> {
    let kind = KINDS
        .into_iter()
        .find(|kind| *kind == word)
        .ok_or(Error::Invalid("Choose view, build or device."))?;
    let scope = Scope::of_kind(kind).unwrap_or_default();
    match token_refusal(role, scope.host, scope.write, scope.devices) {
        Some(refusal) => Err(Error::Refused(refusal)),
        None => Ok(kind),
    }
}

impl CliLogins {
    /// Opens a pairing, or says how many seconds to wait until there is room for one.
    pub(crate) fn start(
        &self,
        name: String,
        address: Option<String>,
        client: Client,
        now: i64,
    ) -> Result<Started, u32> {
        let client = client.queue();
        let mut open = lock(&self.open);
        open.retain(|pairing| pairing.asked.expires > now);
        let wait = |pairings: &mut dyn Iterator<Item = &Pairing>| {
            pairings
                .map(|pairing| pairing.asked.expires - now)
                .min()
                .and_then(|wait| u32::try_from(wait).ok())
                .unwrap_or(LIFETIME)
        };
        if open.len() >= OPEN {
            return Err(wait(&mut open.iter()));
        }
        // Addresses a proxy did not name cannot be told apart; the limit for all stays.
        let same = |pairing: &&Pairing| client != Client::Unknown && pairing.client == client;
        if open.iter().filter(same).count() >= OPEN_PER_ADDRESS {
            return Err(wait(&mut open.iter().filter(same)));
        }
        let device = secrets::random_secret();
        let (user, hash) = loop {
            let user = secrets::user_code();
            let hash = secrets::hash(&user);
            if !open.iter().any(|pairing| pairing.user == hash) {
                break (user, hash);
            }
        };
        open.push(Pairing {
            device: secrets::hash(&device),
            user: hash,
            asked: Asked {
                name,
                address,
                asked: now,
                expires: now + i64::from(LIFETIME),
            },
            client,
            polled: now,
            interval: INTERVAL,
            decision: Decision::Waiting,
        });
        Ok(Started { device, user })
    }

    /// The command line asks whether somebody agreed. A yes and a no are told once.
    pub(crate) fn poll(&self, device: &str, now: i64) -> Poll {
        let hash = secrets::hash(device);
        let mut open = lock(&self.open);
        open.retain(|pairing| pairing.asked.expires > now);
        let Some(index) = open.iter().position(|pairing| pairing.device == hash) else {
            return Poll::Gone;
        };
        let pairing = &mut open[index];
        if matches!(pairing.decision, Decision::Waiting) {
            let early = now < pairing.polled + i64::from(pairing.interval);
            if early {
                pairing.interval = (pairing.interval + INTERVAL).min(LONGEST_INTERVAL);
            }
            pairing.polled = now;
            return Poll::Waiting {
                interval: pairing.interval,
                early,
            };
        }
        match open.swap_remove(index).decision {
            Decision::Agreed(grant) => Poll::Agreed(grant),
            _ => Poll::Denied,
        }
    }

    /// The open pairing with the user code `typed`, for the member with the id `person`. A wrong
    /// code counts for both of them; one that is right does not.
    pub(crate) fn look(
        &self,
        typed: &str,
        person: &str,
        client: Client,
        now: i64,
    ) -> Result<Option<Asked>, Error> {
        self.with(typed, person, client, now, |pairing| pairing.asked.clone())
    }

    /// Settles the pairing with the user code `typed`: `grant`, or None for a no.
    pub(crate) fn decide(
        &self,
        typed: &str,
        person: &str,
        client: Client,
        now: i64,
        grant: Option<Grant>,
    ) -> Result<Option<Asked>, Error> {
        self.with(typed, person, client, now, |pairing| {
            pairing.decision = grant.map_or(Decision::Denied, Decision::Agreed);
            pairing.asked.clone()
        })
    }

    fn with<T>(
        &self,
        typed: &str,
        person: &str,
        client: Client,
        now: i64,
        act: impl FnOnce(&mut Pairing) -> T,
    ) -> Result<Option<T>, Error> {
        // The member first: they are known, so nobody fills the table with made-up addresses.
        let mut keys = vec![format!("member {person}")];
        if client != Client::Unknown {
            keys.push(format!("address {:?}", client.queue()));
        }
        for (index, key) in keys.iter().enumerate() {
            if let Err(wait) = self.wrong.take(key, now) {
                for taken in &keys[..index] {
                    self.wrong.give_back(taken);
                }
                return Err(Error::Busy(wait));
            }
        }
        let Some(hash) = tether_hub_link::cli_login::normal(typed).map(|code| secrets::hash(&code))
        else {
            return Ok(None);
        };
        let mut open = lock(&self.open);
        let found = open.iter_mut().find(|pairing| {
            pairing.user == hash
                && pairing.asked.expires > now
                && matches!(pairing.decision, Decision::Waiting)
        });
        let Some(pairing) = found else {
            return Ok(None);
        };
        for key in &keys {
            self.wrong.give_back(key);
        }
        Ok(Some(act(pairing)))
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};

    use super::*;

    fn at(last: u8) -> Client {
        Client::Network(IpAddr::V4(Ipv4Addr::new(192, 0, 2, last)))
    }

    fn start(logins: &CliLogins, client: Client, now: i64) -> Result<Started, u32> {
        logins.start("tether-fleet".into(), Some("192.0.2.4".into()), client, now)
    }

    fn grant() -> Grant {
        Grant {
            key: "key".into(),
            kind: "view",
            name: "Laptop".into(),
            days: 30,
            pool: None,
        }
    }

    #[test]
    fn a_pairing_is_agreed_to_once_and_fetched_once() {
        let logins = CliLogins::default();
        let started = start(&logins, at(4), 100).unwrap();
        assert!(matches!(
            logins.poll(&started.device, 105),
            Poll::Waiting {
                interval: 5,
                early: false
            }
        ));
        let look = |now| logins.look(&started.user, "p", at(5), now).unwrap();
        assert_eq!(look(106).unwrap().address.as_deref(), Some("192.0.2.4"));
        let decided = logins.decide(&started.user, "p", at(5), 107, Some(grant()));
        assert!(decided.unwrap().is_some());
        assert_eq!(look(107), None, "a code works once");
        assert!(
            matches!(logins.poll(&started.device, 107), Poll::Agreed(grant) if grant.days == 30)
        );
        assert!(matches!(logins.poll(&started.device, 112), Poll::Gone));

        let refused = start(&logins, at(4), 200).unwrap();
        let decided = logins.decide(&refused.user, "p", at(5), 201, None);
        assert!(decided.unwrap().is_some());
        assert!(matches!(logins.poll(&refused.device, 206), Poll::Denied));
        assert!(matches!(logins.poll(&refused.device, 211), Poll::Gone));

        let late = start(&logins, at(4), 300).unwrap();
        let end = 300 + i64::from(LIFETIME);
        assert_eq!(logins.look(&late.user, "p", at(5), end).unwrap(), None);
        assert!(matches!(logins.poll(&late.device, end), Poll::Gone));
        // The user code is no key to the token.
        let other = start(&logins, at(4), 300).unwrap();
        assert!(matches!(logins.poll(&other.user, 306), Poll::Gone));
    }

    #[test]
    fn a_command_line_that_asks_too_often_has_to_wait_longer() {
        let logins = CliLogins::default();
        let started = start(&logins, at(4), 0).unwrap();
        let poll = |now| match logins.poll(&started.device, now) {
            Poll::Waiting { interval, early } => (interval, early),
            other => panic!("{other:?}"),
        };
        assert_eq!(poll(1), (10, true));
        assert_eq!(poll(11), (10, false));
        for now in 12..40 {
            poll(now);
        }
        assert_eq!(poll(40), (LONGEST_INTERVAL, true));
        assert_eq!(poll(100), (LONGEST_INTERVAL, false));
    }

    #[test]
    fn pairings_are_few_for_an_address_and_for_all_and_make_room_with_time() {
        let logins = CliLogins::default();
        for _ in 0..OPEN_PER_ADDRESS {
            assert!(start(&logins, at(1), 100).is_ok());
        }
        assert_eq!(start(&logins, at(1), 130).err(), Some(LIFETIME - 30));
        for address in 2..=u8::try_from(OPEN / OPEN_PER_ADDRESS).unwrap() {
            for _ in 0..OPEN_PER_ADDRESS {
                assert!(start(&logins, at(address), 130).is_ok());
            }
        }
        assert_eq!(start(&logins, at(200), 140).err(), Some(LIFETIME - 40));
        assert_eq!(
            start(&logins, Client::Unknown, 140).err(),
            Some(LIFETIME - 40)
        );
        assert_eq!(lock(&logins.open).len(), OPEN);
        assert!(start(&logins, at(200), 100 + i64::from(LIFETIME)).is_ok());
    }

    #[test]
    fn a_member_and_an_address_have_five_wrong_codes_a_minute() {
        let logins = CliLogins::default();
        let started = start(&logins, at(4), 100).unwrap();
        for _ in 0..WRONG {
            assert!(logins.look("BCDF-GHJK", "p", at(5), 100).unwrap().is_none());
        }
        // Not even the right one, from the same member elsewhere or another member there.
        for (person, client) in [("p", at(6)), ("q", at(5))] {
            assert!(matches!(
                logins.look(&started.user, person, client, 101),
                Err(Error::Busy(59))
            ));
        }
        // Being turned away used up nothing of the one who had turns left.
        for _ in 0..WRONG {
            assert!(logins.look("no code", "q", at(6), 101).unwrap().is_none());
        }
        // Right codes do not count.
        for _ in 0..2 * WRONG {
            let found = logins.look(&started.user, "r", at(7), 102).unwrap();
            assert!(found.is_some());
        }
        assert!(
            logins
                .look(&started.user, "p", at(5), 160)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_member_gives_no_more_than_they_could_make_and_names_hide_nothing() {
        assert_eq!(kinds(Role::Viewer), ["view"]);
        assert_eq!(kinds(Role::Qa), KINDS);
        assert_eq!(kinds(Role::Admin), KINDS);
        assert!(matches!(
            allowed(Role::Viewer, "device"),
            Err(Error::Refused(_))
        ));
        for word in ["mac", "host", "admin", "operations", ""] {
            assert!(matches!(allowed(Role::Admin, word), Err(Error::Invalid(_))));
        }
        assert_eq!(
            name(" tether-fleet on Linux ").unwrap(),
            "tether-fleet on Linux"
        );
        for bad in ["", "a\nb", "abc\u{202e}def", "a\u{200b}b", &"x".repeat(61)] {
            assert!(name(bad).is_err(), "{bad:?}");
        }
    }
}
