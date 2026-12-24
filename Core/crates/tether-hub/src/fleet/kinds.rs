//! The kinds of device that bookings ask for and nobody offers, counted for the pools of
//! disposable workers that learn from them (`learn_kinds` in a workers file).
//!
//! Only numbers: a kind of device and when it was asked for, never by whom. A booking counts for
//! the pools its token may use, and for each apart, so two tokens with different pools never see
//! each other's kinds. Everything is in memory and a day old at most: a hub that starts again
//! begins to count anew.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;

use tether_hub_link::baseline::kinds::{AskedKind, DAY, DeviceKind, ENOUGH, MOST};
use tether_hub_link::choice::Match;
use tether_hub_link::protocol::HubMessage;

use super::{Shared, lock, now};

/// The most pools the hub counts for.
const POOLS: usize = 256;
/// The most bookings of one kind that are counted.
const TIMES: usize = 99;
/// How many bookings the hub remembers to have counted. One request can come several times: a
/// client sends it again, and the operator's admission program has it checked twice.
const COUNTED: usize = 1024;

/// One kind and when it was asked for, the latest last.
struct Count {
    kind: DeviceKind,
    asked: VecDeque<i64>,
}

#[derive(Default)]
struct Counts {
    /// By the word of the pool.
    pools: HashMap<String, Vec<Count>>,
    counted: VecDeque<String>,
}

#[derive(Default)]
pub(super) struct Kinds(Mutex<Counts>);

/// A kind that a booking asked for in vain, and the pools that may learn it.
pub(crate) struct Missing {
    kind: DeviceKind,
    pools: Vec<String>,
}

impl Counts {
    /// Drops what is older than a day.
    fn forget_old(&mut self, now: i64) {
        self.pools.retain(|_, counts| {
            counts.retain_mut(|count| {
                count.asked.retain(|at| now - at < DAY.as_secs() as i64);
                !count.asked.is_empty()
            });
            !counts.is_empty()
        });
    }

    /// Counts one booking, once. False when it was counted before.
    fn count(&mut self, missing: &Missing, request: &str, now: i64) -> bool {
        if self.counted.iter().any(|one| one == request) {
            return false;
        }
        if self.counted.len() >= COUNTED {
            self.counted.pop_front();
        }
        self.counted.push_back(request.to_owned());
        self.forget_old(now);
        for pool in &missing.pools {
            if !self.pools.contains_key(pool) && self.pools.len() >= POOLS {
                // The one nobody asked anything of for the longest time.
                let quiet = (self.pools.iter())
                    .min_by_key(|(_, counts)| {
                        (counts.iter())
                            .filter_map(|one| one.asked.back().copied())
                            .max()
                    })
                    .map(|(word, _)| word.clone());
                if let Some(word) = quiet {
                    self.pools.remove(&word);
                }
            }
            let counts = self.pools.entry(pool.clone()).or_default();
            let index = match counts.iter().position(|one| one.kind == missing.kind) {
                Some(index) => index,
                None => {
                    if counts.len() >= MOST {
                        let least = (counts.iter().enumerate())
                            .min_by_key(|(_, one)| (one.asked.len(), one.asked.back().copied()))
                            .map(|(index, _)| index);
                        if let Some(index) = least {
                            counts.swap_remove(index);
                        }
                    }
                    counts.push(Count {
                        kind: missing.kind.clone(),
                        asked: VecDeque::new(),
                    });
                    counts.len() - 1
                }
            };
            let asked = &mut counts[index].asked;
            if asked.len() >= TIMES {
                asked.pop_front();
            }
            asked.push_back(now);
        }
        true
    }

    /// The kinds that were asked for often enough of `pool`, within the last day.
    fn often(&mut self, pool: &str, now: i64) -> Vec<AskedKind> {
        self.forget_old(now);
        (self.pools.get(pool).into_iter().flatten())
            .filter_map(|count| {
                let enough = count.asked.len().checked_sub(ENOUGH as usize)?;
                Some(AskedKind {
                    kind: count.kind.clone(),
                    times: count.asked.len() as u32,
                    ago: u64::try_from(now - count.asked[enough]).unwrap_or(0),
                })
            })
            .collect()
    }
}

impl Shared {
    /// The kind `criteria` asks for, when a pool that this token may use learns kinds. Reads the
    /// registry, so it runs before anything that holds the live bookings.
    pub(crate) fn missing_kind(&self, hash: &str, criteria: &Match) -> Option<Missing> {
        let kind = DeviceKind::asked(criteria)?;
        let fleet = self.fleet();
        let token = fleet.team.device_token_id(hash)?;
        let macs: HashMap<_, _> = fleet.pool_macs().collect();
        let rules = self.pools();
        let hosts = lock(&self.hosts);
        let pools: HashSet<_> = (fleet.hosts.iter())
            .filter_map(|record| {
                let host = (hosts.get(&record.id)).filter(|host| {
                    host.token_hash == record.token_hash
                        && !host.cancel.is_cancelled()
                        && host.device_agent
                })?;
                let word = host.baselines.as_ref()?.learns.as_ref()?;
                let mac = macs.get(host.token_hash.as_str()).copied();
                let named = criteria
                    .pool
                    .as_ref()
                    .is_none_or(|name| rules.names_of(mac).iter().any(|own| own == name));
                (named && rules.allows(mac, token, host.pool_mode()) && self.routes_agents(host))
                    .then(|| word.clone())
            })
            .collect();
        (!pools.is_empty()).then(|| Missing {
            kind,
            pools: pools.into_iter().collect(),
        })
    }

    /// Counts the booking `request` that asked for `missing`, and tells each pool that may learn
    /// it once the kind was asked for often enough.
    pub(crate) fn asked_in_vain(&self, missing: &Missing, request: &str) {
        let told: Vec<_> = {
            let mut counts = lock(&self.kinds.0);
            let now = now();
            if !counts.count(missing, request, now) {
                return;
            }
            (missing.pools.iter())
                .map(|pool| (pool, counts.often(pool, now)))
                .filter(|(_, kinds)| kinds.iter().any(|one| one.kind == missing.kind))
                .collect()
        };
        for (pool, kinds) in told {
            // Any worker of the pool leaves the list for the supervisor. When none takes it now,
            // the next booking of such a kind or the next worker brings it along.
            for host in lock(&self.hosts).values().filter(|host| {
                (host.baselines.as_ref()).is_some_and(|own| own.learns.as_ref() == Some(pool))
            }) {
                let kinds = kinds.clone();
                if (host.sender.try_send(HubMessage::AskedKinds { kinds })).is_ok() {
                    break;
                }
            }
        }
    }

    /// Tells the worker `id`, which has just said that its pool `pool` learns, what was counted
    /// while no worker of the pool heard it.
    pub(super) fn tell_kinds(&self, id: &str, connection: u64, pool: &str) {
        let kinds = lock(&self.kinds.0).often(pool, now());
        if kinds.is_empty() {
            return;
        }
        if let Some(host) = lock(&self.hosts).get(id)
            && host.connection == connection
        {
            let _ = host.sender.try_send(HubMessage::AskedKinds { kinds });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn missing(model: &str, pools: &[&str]) -> Missing {
        let criteria = serde_json::json!({"platform": "ios", "model": model});
        Missing {
            kind: DeviceKind::asked(&serde_json::from_value(criteria).unwrap()).unwrap(),
            pools: pools.iter().map(|&pool| pool.to_owned()).collect(),
        }
    }

    #[test]
    fn a_kind_counts_once_for_each_booking_and_only_for_the_pools_of_its_token() {
        let mut counts = Counts::default();
        let phone = missing("iPhone 17", &["one", "both"]);
        let tablet = missing("iPad Air 13-inch (M3)", &["two", "both"]);
        for (n, request) in ["a", "b", "b", "c"].iter().enumerate() {
            assert_eq!(counts.count(&phone, request, 100 + n as i64), n != 2);
        }
        assert!(counts.count(&tablet, "d", 110));
        let often = counts.often("one", 113);
        assert_eq!(often.len(), 1);
        assert_eq!((often[0].times, often[0].ago), (3, 13));
        assert_eq!(often[0].kind, phone.kind);
        assert!(counts.often("two", 113).is_empty(), "asked for only once");
        for request in ["e", "f"] {
            counts.count(&tablet, request, 120);
        }
        assert_eq!(counts.often("two", 120)[0].kind, tablet.kind);
        assert_eq!(counts.often("one", 120).len(), 1);
        assert_eq!(counts.often("both", 120).len(), 2);
        assert!(counts.often("three", 120).is_empty());
    }

    #[test]
    fn a_booking_counts_for_a_day() {
        let mut counts = Counts::default();
        let phone = missing("iPhone 17", &["one"]);
        let day = DAY.as_secs() as i64;
        for (request, at) in [("a", 0), ("b", 10), ("c", 20)] {
            counts.count(&phone, request, at);
        }
        assert_eq!(counts.often("one", day - 1).len(), 1);
        assert!(counts.often("one", day).is_empty());
        counts.count(&phone, "d", day + 1);
        let often = counts.often("one", day + 1);
        assert_eq!((often[0].times, often[0].ago), (3, day as u64 - 9));
        counts.often("one", 3 * day);
        assert!(counts.pools.is_empty());
    }

    #[test]
    fn a_kind_asked_for_often_stays_when_many_others_come() {
        let mut counts = Counts::default();
        let often = missing("iPhone 17", &["one"]);
        for n in 0..3 {
            counts.count(&often, &format!("often-{n}"), 1);
        }
        for n in 0..MOST * 2 {
            let other = missing(&format!("iPhone {}", 100 + n), &["one"]);
            counts.count(&other, &format!("other-{n}"), 2);
        }
        assert_eq!(counts.pools["one"].len(), MOST);
        let kept = counts.often("one", 3);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].kind, often.kind);
    }

    #[test]
    fn everything_that_is_kept_is_bounded() {
        let mut counts = Counts::default();
        for n in 0..COUNTED + 5 {
            let pool = format!("pool-{}", n % (POOLS + 3));
            counts.count(&missing("iPhone 17", &[&pool]), &format!("r{n}"), n as i64);
        }
        assert_eq!(counts.counted.len(), COUNTED);
        assert_eq!(counts.pools.len(), POOLS);
        for n in 0..TIMES + 5 {
            counts.count(&missing("iPhone 16", &["pool-0"]), &format!("s{n}"), 2_000);
        }
        let often = counts.often("pool-0", 2_000);
        assert!(often.iter().any(|one| one.times == TIMES as u32));
    }
}
