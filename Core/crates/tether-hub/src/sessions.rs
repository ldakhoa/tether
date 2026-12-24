//! Who holds a device now, for `GET /api/account/sessions`: bookings come from the booking table,
//! and this module keeps the other two kinds, a hold an agent took without a booking and a person's
//! session in the browser. When one ends it becomes a row beside the finished bookings (see
//! [`crate::operations::usage`]), marked with its kind so that the usage figures stay the bookings'.
//!
//! People's sessions are read from what each Mac reports about its devices. The hub does not ask
//! for anything more, and it never learns who holds a device that was paired at the Mac itself.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use tether_hub_link::DeviceSummary;
use tether_hub_link::protocol::HOLDER_MEMBER;

use crate::fleet::{Shared, now};
use crate::operations::bookings::{Facts, Kind};

/// How long a Mac may be away before the sessions people held on it count as over. A Mac that
/// comes back earlier with the same session goes on with it.
const AWAY: i64 = 15 * 60;
/// The most people's sessions followed at once, over every Mac.
const PEOPLE: usize = 4096;

/// A session that has not ended.
#[derive(Clone, Debug)]
pub(crate) struct Live {
    pub facts: Facts,
    /// In seconds since 1970.
    pub started: i64,
    /// Seconds until it ends unless its holder renews it, when it has an end.
    pub left: Option<u64>,
}

/// A person's session that is over.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Ended {
    pub facts: Facts,
    pub started: i64,
    pub ended: i64,
    pub reason: &'static str,
}

struct Person {
    facts: Facts,
    /// The Mac's id for the session. A Mac from before session ids has none, and its sessions are
    /// told apart by when they began.
    session: Option<String>,
    since: i64,
    /// When its Mac went away, while it is away.
    away: Option<i64>,
}

impl Person {
    fn over(self, ended: i64, reason: &'static str) -> Ended {
        Ended {
            started: self.since.min(ended),
            facts: self.facts,
            ended,
            reason,
        }
    }
}

struct Direct {
    facts: Facts,
    started: i64,
    until: Option<tokio::time::Instant>,
}

impl Direct {
    fn live(&self, clock: tokio::time::Instant) -> Live {
        Live {
            facts: self.facts.clone(),
            started: self.started,
            left: self
                .until
                .map(|until| until.saturating_duration_since(clock).as_secs()),
        }
    }
}

#[derive(Default)]
struct State {
    next: u64,
    direct: HashMap<u64, Direct>,
    /// By Mac and device.
    people: HashMap<(String, String), Person>,
}

#[derive(Default)]
pub(crate) struct Sessions(Mutex<State>);

fn text(value: &str) -> Option<String> {
    (!value.is_empty() && value.len() <= 128).then(|| value.to_owned())
}

impl Sessions {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Takes the devices Mac `host` reports at `at`, and returns the people's sessions that ended
    /// since its last report.
    pub(crate) fn observe(
        &self,
        host: &str,
        label: &str,
        devices: &[DeviceSummary],
        at: i64,
    ) -> Vec<Ended> {
        let mut state = self.state();
        let mut ended = Vec::new();
        let mine: Vec<_> = state
            .people
            .keys()
            .filter(|(mac, _)| mac == host)
            .cloned()
            .collect();
        for key in mine {
            let row = devices.iter().find(|device| device.id == key.1);
            let goes_on = row
                .and_then(|device| device.session.as_ref())
                .is_some_and(|session| {
                    let person = &state.people[&key];
                    session.holder == HOLDER_MEMBER
                        && session.member.as_ref().map(|member| &member.id)
                            == person.facts.member.as_ref()
                        && session.id == person.session
                        && (session.id.is_some() || session.since == person.since)
                });
            if goes_on {
                if let Some(person) = state.people.get_mut(&key) {
                    person.away = None;
                }
            } else if let Some(person) = state.people.remove(&key) {
                let reason = if row.is_some() {
                    "ended"
                } else {
                    "device-absent"
                };
                ended.push(person.over(at, reason));
            }
        }
        for device in devices {
            let Some(session) = device
                .session
                .as_ref()
                .filter(|session| session.holder == HOLDER_MEMBER)
            else {
                continue;
            };
            let Some(member) = &session.member else {
                continue;
            };
            let key = (host.to_owned(), device.id.clone());
            if state.people.contains_key(&key) || state.people.len() >= PEOPLE {
                continue;
            }
            state.people.insert(
                key,
                Person {
                    facts: Facts {
                        kind: Kind::Person,
                        host: host.to_owned(),
                        label: text(label),
                        device: device.id.clone(),
                        name: text(&device.name),
                        model: device.model.as_deref().and_then(text),
                        platform: text(&device.platform),
                        member: Some(member.id.clone()),
                        ..Facts::default()
                    },
                    session: session.id.clone(),
                    since: session.since,
                    away: None,
                },
            );
        }
        ended
    }

    /// Mac `host` went away at `at`. What people held on it goes on if it comes back soon.
    pub(crate) fn away(&self, host: &str, at: i64) {
        for ((mac, _), person) in &mut self.state().people {
            if mac == host {
                person.away.get_or_insert(at);
            }
        }
    }

    /// What people hold now, for an administrator: each with the Mac's id for the session, and
    /// whether the Mac is away.
    pub(crate) fn of_people(&self) -> Vec<(Facts, Option<String>, i64, bool)> {
        (self.state().people.values())
            .map(|person| {
                let away = person.away.is_some();
                (
                    person.facts.clone(),
                    person.session.clone(),
                    person.since,
                    away,
                )
            })
            .collect()
    }

    /// The people's sessions whose Mac stayed away too long.
    pub(crate) fn lost(&self, at: i64) -> Vec<Ended> {
        self.state()
            .people
            .extract_if(|_, person| person.away.is_some_and(|since| at - since >= AWAY))
            .map(|(_, person)| {
                let since = person.away.unwrap_or(at);
                person.over(since, "mac-lost")
            })
            .collect()
    }

    /// The devices device token `token` took without a booking, oldest first.
    pub(crate) fn taken_by(&self, token: &str) -> Vec<Live> {
        let clock = tokio::time::Instant::now();
        let state = self.state();
        let mut taken: Vec<_> = (state.direct.iter())
            .filter(|(_, hold)| hold.facts.token.as_deref() == Some(token))
            .collect();
        taken.sort_by_key(|(id, _)| **id);
        taken
            .into_iter()
            .map(|(_, hold)| hold.live(clock))
            .collect()
    }

    /// What is held now without a booking. The member of a person's session is the id their Macs
    /// know them by.
    pub(crate) fn live(&self) -> Vec<Live> {
        let clock = tokio::time::Instant::now();
        let state = self.state();
        let direct = state.direct.values().map(|hold| hold.live(clock));
        let people = state.people.values().map(|person| Live {
            facts: person.facts.clone(),
            started: person.since,
            left: None,
        });
        direct.chain(people).collect()
    }
}

/// A device an agent holds without a booking. Dropping it records the finished session, with the
/// reason `why` gives then.
pub(crate) struct DirectHold<'a, F: Fn() -> &'static str> {
    shared: &'a Shared,
    id: u64,
    why: F,
}

pub(crate) fn direct<F: Fn() -> &'static str>(
    shared: &Shared,
    facts: Facts,
    until: Option<tokio::time::Instant>,
    why: F,
) -> DirectHold<'_, F> {
    // What the Mac says of the device from now on belongs to no booking.
    let reports = &shared.operations.reports;
    reports.held(&facts.host, &facts.device, None, now());
    let mut state = shared.device_sessions.state();
    state.next += 1;
    let id = state.next;
    state.direct.insert(
        id,
        Direct {
            facts,
            started: now(),
            until,
        },
    );
    drop(state);
    DirectHold { shared, id, why }
}

impl<F: Fn() -> &'static str> Drop for DirectHold<'_, F> {
    fn drop(&mut self) {
        let hold = self.shared.device_sessions.state().direct.remove(&self.id);
        if let Some(hold) = hold {
            self.shared
                .operations
                .session(hold.facts, hold.started, now(), (self.why)());
        }
    }
}

#[cfg(test)]
mod tests {
    use tether_hub_link::MemberRef;
    use tether_hub_link::protocol::SessionSummary;

    use super::*;

    fn device(id: &str, session: Option<(&str, &str)>) -> DeviceSummary {
        let mut device: DeviceSummary = serde_json::from_value(serde_json::json!({
            "id": id, "name": "Test iPhone", "kind": "simulator", "platform": "iOS",
            "os_version": "27.0", "state": "booted"
        }))
        .unwrap();
        device.session = session.map(|(member, session)| SessionSummary {
            installation: None,
            installation_event: None,
            id: Some(session.into()),
            state: "held".into(),
            holder: HOLDER_MEMBER.into(),
            member: Some(MemberRef {
                id: member.into(),
                name: "Someone".into(),
            }),
            since: 100,
            until: None,
        });
        device
    }

    #[test]
    fn a_persons_session_lasts_until_its_mac_reports_another_or_none() {
        let sessions = Sessions::default();
        let held = [device("a", Some(("m_1", "s1"))), device("b", None)];
        assert!(sessions.observe("mac", "Mac", &held, 110).is_empty());
        assert!(sessions.observe("mac", "Mac", &held, 120).is_empty());
        assert_eq!(sessions.live().len(), 1);
        // The same person again, in another session.
        let next = [device("a", Some(("m_1", "s2"))), device("b", None)];
        let over = sessions.observe("mac", "Mac", &next, 130);
        assert_eq!(over.len(), 1);
        assert_eq!((over[0].started, over[0].ended), (100, 130));
        assert_eq!(over[0].reason, "ended");
        // The device is gone. Another Mac's report changes nothing here.
        assert!(sessions.observe("other", "Other", &[], 135).is_empty());
        let over = sessions.observe("mac", "Mac", &[], 140);
        assert_eq!(over[0].reason, "device-absent");
        assert!(sessions.live().is_empty());
    }

    #[test]
    fn a_mac_that_comes_back_soon_goes_on_with_its_sessions() {
        let sessions = Sessions::default();
        let held = [device("a", Some(("m_1", "s1")))];
        sessions.observe("mac", "Mac", &held, 110);
        sessions.away("mac", 200);
        assert!(sessions.lost(200 + AWAY - 1).is_empty());
        assert!(sessions.observe("mac", "Mac", &held, 300).is_empty());
        assert!(sessions.lost(200 + AWAY).is_empty());
        sessions.away("mac", 1000);
        sessions.away("mac", 1100);
        let over = sessions.lost(1000 + AWAY);
        assert_eq!((over[0].ended, over[0].reason), (1000, "mac-lost"));
        assert!(sessions.live().is_empty());
    }

    #[test]
    fn no_more_than_the_limit_is_followed() {
        let sessions = Sessions::default();
        let many: Vec<_> = (0..PEOPLE + 5)
            .map(|n| device(&format!("d{n}"), Some(("m_1", "s"))))
            .collect();
        sessions.observe("mac", "Mac", &many, 110);
        assert_eq!(sessions.live().len(), PEOPLE);
    }
}
