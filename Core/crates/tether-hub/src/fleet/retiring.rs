//! Macs that stay away leave the list, when the operator sets `host-retention`.
//!
//! A Mac nobody saw for that many days, and that holds nothing, is removed as `host remove` does
//! it: its token ends, and a machine that comes back is told to join again. It is kept while it is
//! paused, while a booking names it, and when it went away with a hold whose end the hub never
//! heard of; the operator decides about those.
//!
//! Days on which the hub itself was off count for the Macs too. So that they get a chance to come
//! back first, a hub that was away, or whose clock moved ahead, removes nobody for as long as it
//! was away, up to a day.

use std::collections::HashSet;
use std::io;
use std::path::Path;

use super::{LiveHost, Shared, lock, member_holds, now, pools};
use crate::admin::{self, AdminError};
use crate::journal::{Detail, Event};
use crate::store::{Fleet, HostRecord};

const DAY: i64 = 24 * 60 * 60;
/// A hub that looked at the list this long ago was not away: it looks once a minute.
const LOOKS_WITHIN: i64 = 10 * 60;

/// Why a Mac stays on the list although it was away for as long as the setting allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    Paused,
    UnconfirmedHold,
    InUse,
}

impl Kept {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Paused => "paused",
            Self::UnconfirmedHold => "unconfirmed_hold",
            Self::InUse => "in_use",
        }
    }
}

/// The sentence for a reason as the listing names it.
pub(crate) fn why(kept: &str) -> &'static str {
    match kept {
        "paused" => "it is paused for agents",
        "in_use" => "a booking names it",
        _ => "it went away with a hold, and the hub never heard how that ended",
    }
}

/// When the hub looked last, and until when it removes nobody.
pub(super) struct Looks {
    last: i64,
    until: i64,
}

impl Looks {
    /// For a hub that starts at `at`. When it heard last of any Mac counts as its last look.
    pub(super) fn starting(heard: impl IntoIterator<Item = i64>, at: i64) -> Self {
        let mut looks = Self {
            last: heard.into_iter().max().unwrap_or(at),
            until: 0,
        };
        looks.look(at);
        looks
    }

    fn look(&mut self, at: i64) {
        let away = at - std::mem::replace(&mut self.last, at);
        if away > LOOKS_WITHIN {
            self.until = at + away.min(DAY);
        }
    }
}

/// What decides about each Mac that is away.
pub(super) struct Rules {
    seconds: i64,
    until: i64,
    /// The Macs with a booking that is not over.
    booked: HashSet<String>,
    /// The Macs that went away with a hold.
    holding: HashSet<String>,
}

/// What becomes of a Mac that is away.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Fate {
    /// It leaves the list at this time, unless it comes back.
    Leaves(i64),
    Stays(Kept),
    /// Its days are not over, and something would keep it now.
    Open,
}

impl Rules {
    /// `seen` is when Mac `record` was last connected. It may be from an earlier Mac of that name.
    pub(super) fn fate(&self, record: &HostRecord, seen: Option<i64>, at: i64) -> Fate {
        let own = seen.filter(|seen| *seen >= record.created_at);
        let due = own.unwrap_or(record.created_at) + self.seconds;
        let kept = if record.drain_agents {
            Some(Kept::Paused)
        } else if own.is_some() && self.holding.contains(&record.id) {
            Some(Kept::UnconfirmedHold)
        } else if self.booked.contains(&record.id) {
            Some(Kept::InUse)
        } else {
            None
        };
        match kept {
            None => Fate::Leaves(due.max(self.until)),
            Some(kept) if at >= due => Fate::Stays(kept),
            Some(_) => Fate::Open,
        }
    }
}

impl LiveHost {
    /// Whether an agent or a member holds one of its devices.
    fn holds(&self) -> bool {
        !self.agent_leases.is_empty() || member_holds(&self.devices).next().is_some()
    }

    /// Whether it leaves with a hold whose end is unknown. A single-use worker closes its link
    /// when its one job is done.
    pub(super) fn leaves_a_hold(&self, reason: Option<&str>) -> bool {
        self.holds() && !(self.single_use && reason == Some("closed"))
    }
}

impl Shared {
    /// Notes every connected Mac as seen now, and whether somebody holds a device there. The hub
    /// calls it once a minute.
    pub fn mark_connected_seen(&self) {
        let time = now();
        for (id, host) in lock(&self.hosts).iter() {
            self.history.seen(id, time);
            self.history.holds(id, host.holds());
        }
    }

    /// The rules in force; None while every Mac is kept. Reads the live bookings, so it comes
    /// before the registry and the hosts.
    pub(super) fn retention(&self) -> Option<Rules> {
        let days = self.limits().host_retention?;
        Some(Rules {
            seconds: i64::try_from(days).ok()?.checked_mul(DAY)?,
            until: lock(&self.looks).until,
            booked: (self.bookings.listed().into_iter())
                .map(|booking| booking.facts.host)
                .collect(),
            holding: self.history.holding(),
        })
    }

    /// Takes the Macs off the list that stayed away for as long as `host-retention` allows. The
    /// hub calls it once a minute, from a task that may block: it changes `hub.json`.
    pub(crate) fn retire_hosts(&self) {
        self.retire_hosts_at(now());
    }

    pub(super) fn retire_hosts_at(&self, at: i64) {
        // Also while the setting is off: turning it on is not a return from anywhere.
        lock(&self.looks).look(at);
        let Some(rules) = self.retention() else {
            return;
        };
        self.refresh();
        let last_seen = self.history.last_seen();
        let fleet = self.fleet();
        let pools = self.pools();
        for record in &fleet.hosts {
            let seen = last_seen.get(&record.id).copied();
            let leaves = matches!(rules.fate(record, seen, at), Fate::Leaves(due) if at >= due);
            if !leaves || lock(&self.hosts).contains_key(&record.id) {
                continue;
            }
            let row = (fleet.every_pool_mac())
                .any(|(hash, id)| hash == record.token_hash && pools.has_row(id));
            match admin::retire_host(&self.state, record) {
                Ok(()) => {
                    // Whoever connects with the token from now on is refused.
                    self.refresh();
                    let since = seen.unwrap_or(0).max(record.created_at);
                    let mut detail = Detail::mac(&record.id, Some(&record.name));
                    detail.number = Some((at - since) / DAY);
                    detail.reason = row.then(|| "pool-row".to_owned());
                    (self.notices.events).record_detail(Event::HostRetired, None, detail);
                    crate::log_open(
                        crate::LogLevel::Info,
                        "a Mac that stayed away left the list (host-retention)",
                    );
                }
                // Changed or removed a moment ago: the next look decides again.
                Err(AdminError::Missing { .. }) => {}
                Err(error) => {
                    crate::log_error(&format!("could not take a Mac off the list: {error}"));
                    return;
                }
            }
        }
    }
}

/// What `config check` says of rows of `device-pools.json` whose Mac is not in the fleet, such as
/// one that `host-retention` took off the list. An error is what would stop the hub from starting.
pub(crate) fn rows_without_a_mac(root: &Path, fleet: &Fleet) -> io::Result<Vec<String>> {
    let pools = pools::Pools::load(root, false)?;
    let macs: HashSet<&str> = (fleet.every_pool_mac())
        .filter(|(hash, _)| fleet.hosts.iter().any(|host| host.token_hash == *hash))
        .map(|(_, id)| id)
        .collect();
    let gone = |mac: &str| !macs.contains(mac);
    let mut lines: Vec<String> = (pools.rows().into_iter())
        .filter(|mac| gone(mac))
        .map(|mac| {
            format!(
                "device-pools.json has a row for the Mac {mac}, which is not in the fleet, so \
                 nobody gets a device through it. Remove the row, or put the new ID in it once \
                 that machine has joined again."
            )
        })
        .collect();
    for name in pools.names() {
        if pools.macs_named(&name).iter().all(|mac| gone(mac)) {
            lines.push(format!(
                "The pool name {name} in device-pools.json has no Mac left."
            ));
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::circuit_tests::{agent_host, agent_hub};
    use super::*;
    use crate::settings::Limits;

    /// Puts Mac `id` in `hub.json`, enrolled at `created` and last seen at `seen`.
    fn enrol(shared: &Shared, id: &str, created: i64, seen: Option<i64>) {
        let record = HostRecord {
            device_tags: Default::default(),
            drain_agents: false,
            id: id.into(),
            name: format!("Mac {id}"),
            token_hash: id.into(),
            created_at: created,
        };
        let add = |fleet: &mut Fleet| -> io::Result<()> {
            fleet.hosts.push(record);
            Ok(())
        };
        shared.state.update(add).unwrap();
        shared.refresh();
        if let Some(seen) = seen {
            shared.history.seen(id, seen);
        }
    }

    fn keep_for(shared: &Shared, host_retention: Option<u64>) {
        shared.set_limits(Limits {
            host_retention,
            ..Default::default()
        });
    }

    /// The look of a hub that has been running all along.
    fn look(shared: &Shared, at: i64) {
        lock(&shared.looks).last = at - 60;
        shared.retire_hosts_at(at);
    }

    fn listed(shared: &Shared) -> Vec<String> {
        let hosts = shared.fleet().hosts;
        hosts.into_iter().map(|host| host.id).collect()
    }

    fn row(shared: &Shared, id: &str) -> Value {
        let listing = shared.operator_listing();
        listing.into_iter().find(|row| row["id"] == id).unwrap()
    }

    fn retired(shared: &Shared) -> Vec<Value> {
        let noted = shared.notices.events.kept();
        (noted.into_iter())
            .filter(|noted| noted.0 == Event::HostRetired)
            .map(|noted| serde_json::to_value(&noted.2).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn a_mac_leaves_exactly_at_the_limit_and_only_when_the_setting_is_on() {
        let (_folder, shared) = agent_hub();
        let at = now();
        enrol(&shared, "due", at - 90 * DAY, Some(at - 30 * DAY));
        enrol(&shared, "almost", at - 90 * DAY, Some(at - 30 * DAY + 5));
        enrol(&shared, "never-came", at - 30 * DAY, None);
        enrol(&shared, "new", at - DAY, None);
        // A Mac of this name was seen long ago; this one joined last week.
        enrol(&shared, "again", at - 7 * DAY, Some(at - 60 * DAY));
        let _receiver = agent_host(&shared, "here");

        look(&shared, at);
        assert_eq!(listed(&shared).len(), 6, "off unless somebody turns it on");
        assert!(row(&shared, "due").get("retires_at").is_none());

        keep_for(&shared, Some(30));
        assert_eq!(row(&shared, "almost")["retires_at"], at + 5);
        assert_eq!(row(&shared, "again")["retires_at"], at + 23 * DAY);
        assert!(row(&shared, "here").get("retires_at").is_none());
        look(&shared, at);
        let left = listed(&shared);
        for gone in ["due", "never-came"] {
            assert!(!left.iter().any(|id| id == gone), "{gone}: {left:?}");
        }
        for stays in ["almost", "new", "again"] {
            assert!(left.iter().any(|id| id == stays), "{stays}: {left:?}");
        }
        let told = retired(&shared);
        assert_eq!(told.len(), 2);
        let due = told.iter().find(|event| event["mac"] == "due").unwrap();
        assert_eq!(due["label"], "Mac due");
        assert_eq!(due["number"], 30);

        look(&shared, at + 5);
        assert!(!listed(&shared).iter().any(|id| id == "almost"));
        // Its token means nothing from now on, so the machine has to join again.
        assert!(!super::super::host_current(
            &shared.fleet(),
            "almost",
            "almost"
        ));
    }

    #[tokio::test]
    async fn a_connected_mac_and_a_paused_one_stay() {
        let (_folder, shared) = agent_hub();
        let at = now();
        let _receiver = agent_host(&shared, "here");
        enrol(&shared, "here", at - 90 * DAY, None);
        enrol(&shared, "paused", at - 90 * DAY, Some(at - 60 * DAY));
        enrol(&shared, "soon", at - 90 * DAY, Some(at - 10 * DAY));
        for id in ["paused", "soon"] {
            admin::drain_agents(&shared.state, id, true).unwrap();
        }
        shared.refresh();
        keep_for(&shared, Some(30));
        // However long ago the hub noted it: it is here.
        look(&shared, at + 90 * DAY);
        assert_eq!(listed(&shared), ["here", "paused", "soon"]);
        assert_eq!(row(&shared, "paused")["kept_because"], "paused");
        assert!(row(&shared, "paused").get("retires_at").is_none());
        // Not over the limit yet, and it would not leave as it is.
        let soon = row(&shared, "soon");
        assert!(soon.get("kept_because").is_none() && soon.get("retires_at").is_none());

        admin::drain_agents(&shared.state, "paused", false).unwrap();
        look(&shared, at);
        assert_eq!(listed(&shared), ["here", "soon"]);
    }

    #[tokio::test]
    async fn a_mac_that_went_away_with_a_hold_stays_until_it_comes_back_without_one() {
        let (folder, shared) = agent_hub();
        let (_receiver, revisions) = agent_host(&shared, "one");
        enrol(&shared, "one", now() - 90 * DAY, None);
        keep_for(&shared, Some(30));
        let held = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
        let connection = lock(&shared.hosts)["one"].connection;
        shared.disconnect_host("one", connection);
        look(&shared, now() + 40 * DAY);
        assert_eq!(listed(&shared), ["one"]);
        // A hub that starts again still knows it.
        shared.history.flush_all().unwrap();
        let again = crate::history::History::open(folder.path(), now()).unwrap();
        assert!(again.holding().contains("one"));
        drop((held, again));

        // It comes back, and leaves again with nothing held.
        lock(&shared.registry).fleet.hosts.clear();
        let _receiver = agent_host(&shared, "one");
        let connection = lock(&shared.hosts)["one"].connection;
        shared.disconnect_host("one", connection);
        assert!(shared.history.holding().is_empty());
        look(&shared, now() + 40 * DAY);
        assert!(listed(&shared).is_empty());
    }

    #[test]
    fn a_booking_and_an_unconfirmed_hold_are_reasons_of_their_own() {
        let at = 1_000 * DAY;
        let record = HostRecord {
            device_tags: Default::default(),
            drain_agents: false,
            id: "one".into(),
            name: "One".into(),
            token_hash: "one".into(),
            created_at: at - 90 * DAY,
        };
        let rules = |booked: &[&str], holding: &[&str]| Rules {
            seconds: 30 * DAY,
            until: 0,
            booked: booked.iter().map(|id| (*id).into()).collect(),
            holding: holding.iter().map(|id| (*id).into()).collect(),
        };
        let seen = Some(at - 30 * DAY);
        let fate = |rules: Rules, seen| rules.fate(&record, seen, at);
        assert_eq!(fate(rules(&[], &["two"]), seen), Fate::Leaves(at));
        assert_eq!(fate(rules(&["one"], &[]), seen), Fate::Stays(Kept::InUse));
        assert_eq!(
            fate(rules(&[], &["one"]), seen),
            Fate::Stays(Kept::UnconfirmedHold)
        );
        assert_eq!(fate(rules(&["one"], &[]), Some(at - DAY)), Fate::Open);
        // The hold was an earlier Mac's of the same name.
        let earlier = Some(record.created_at - 1);
        assert_eq!(
            fate(rules(&[], &["one"]), earlier),
            Fate::Leaves(at - 60 * DAY)
        );
    }

    #[tokio::test]
    async fn a_hub_that_was_away_gives_the_macs_as_long_to_come_back() {
        let at = 1_000 * DAY;
        let until = |heard: Option<i64>| Looks::starting(heard, at).until;
        assert_eq!(until(None), 0, "a new hub");
        assert_eq!(until(Some(at - 300)), 0, "a restart");
        assert_eq!(until(Some(at - 7200)), at + 7200);
        assert_eq!(until(Some(at - 40 * DAY)), at + DAY);
        // Looking every minute, it waits no longer than that; a clock set back changes nothing.
        let mut looks = Looks::starting([at - 7200, at - 90 * DAY], at);
        looks.look(at + 60);
        assert_eq!(looks.until, at + 7200);
        looks.look(at - 9000);
        assert_eq!(looks.until, at + 7200);

        let (_folder, shared) = agent_hub();
        let at = now();
        enrol(&shared, "one", at - 90 * DAY, Some(at - 60 * DAY));
        keep_for(&shared, Some(30));
        *lock(&shared.looks) = Looks::starting([at - 60 * DAY], at);
        assert_eq!(row(&shared, "one")["retires_at"], at + DAY);
        shared.retire_hosts_at(at);
        look(&shared, at + DAY - 1);
        assert_eq!(listed(&shared), ["one"]);
        look(&shared, at + DAY);
        assert!(listed(&shared).is_empty());
    }

    #[test]
    fn rows_of_the_pool_file_without_a_mac_are_named() {
        let folder = tempfile::tempdir().unwrap();
        let fleet = Fleet::default();
        assert!(
            rows_without_a_mac(folder.path(), &fleet)
                .unwrap()
                .is_empty()
        );
        let id = "a".repeat(22);
        let row = json!({"mac": id, "mode": "agents_only", "tokens": []});
        let file = json!({"pools": [row], "names": {"rack": [id]}});
        std::fs::write(folder.path().join("device-pools.json"), file.to_string()).unwrap();
        let said = rows_without_a_mac(folder.path(), &fleet).unwrap();
        assert_eq!(said.len(), 2);
        assert!(said[0].contains(&id) && said[0].contains("not in the fleet"));
        assert!(said[1].contains("The pool name rack"));

        // A Mac that no account owns goes by its id in the fleet.
        let state = crate::store::StateDir::open(folder.path()).unwrap();
        crate::admin::add_host(&state, "Attic Mac").unwrap();
        let row = |mac: &str| json!({"mac": mac, "mode": "agents_only", "tokens": []});
        let file = json!([row("attic-mac"), row("cellar-mac")]);
        std::fs::write(folder.path().join("device-pools.json"), file.to_string()).unwrap();
        let said = rows_without_a_mac(folder.path(), &state.load().unwrap()).unwrap();
        assert_eq!(said.len(), 1);
        assert!(said[0].contains("cellar-mac"));

        std::fs::write(folder.path().join("device-pools.json"), "[{}]").unwrap();
        assert!(rows_without_a_mac(folder.path(), &fleet).is_err());
    }
}
