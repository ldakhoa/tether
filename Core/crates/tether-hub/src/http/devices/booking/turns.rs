//! Who is first in line, and who still stands there.
//!
//! A booking that waits until it is its turn (`untilMyTurn`) has no end of its own, so the hub has
//! to know that somebody still waits for it. The sign is that its owner asks for its status: that
//! needs nothing but a request now and then, passes every proxy, and a client that was killed
//! stops doing it, while an open event stream can outlive the computer at its other end.
//!
//! The order goes by when each booking was made. It is written down for these bookings, because a
//! restart of the hub ends every booking: a client that books again and names the one it had
//! (`follows`) has that one's turn.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::time::{Duration, Instant};

use super::preparing::Opening;
use super::{Bookings, Entry, Key, Shared, request_hash};
use crate::fleet::Rank;

/// A booking nobody asked about for so long is passed over: no Mac makes a device for it.
pub(super) const AWAY: Duration = Duration::from_secs(15);
/// And after so long it leaves the line.
pub(super) const GONE: Duration = Duration::from_secs(60);
/// How long `untilMyTurn` can wait. Nobody meets it: it keeps the timers finite.
pub(super) const UNTIL: u64 = 365 * 24 * 3600;
/// How long after its start the hub gives an earlier booking's turn to the one that follows it,
/// and how long the Macs have to be back before a request nothing fits is refused.
pub(super) const SETTLE: Duration = Duration::from_secs(60);
/// How long after its start the hub gives nobody a device before those who waited longer had time
/// to come back.
const FIRST_COME: Duration = Duration::from_secs(20);
/// A turn nobody claimed is forgotten when the hub has started so often.
const RESTARTS: i64 = 2;

/// Milliseconds since 1970.
pub(super) fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| {
        i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
    })
}

/// The place of a booking made at `turn` among all that wait.
pub(super) fn rank(priority: i32, turn: i64) -> Rank {
    let waited = u64::try_from(now().saturating_sub(turn)).unwrap_or(0);
    Rank::of_booking(priority, turn, Duration::from_millis(waited))
}

/// The turns of the bookings that waited when the hub ended, until they are claimed.
pub(super) struct Turns {
    /// By the hash of the request, as the database keeps it. The lock is a leaf.
    open: Mutex<HashMap<String, i64>>,
    /// The last place assigned, including turns that survived a restart.
    last: Mutex<i64>,
    started: Instant,
}

impl Turns {
    pub fn load(database: &rusqlite::Connection) -> rusqlite::Result<Self> {
        database.execute("UPDATE booking_turns SET restarts=restarts+1", [])?;
        database.execute("DELETE FROM booking_turns WHERE restarts>?1", [RESTARTS])?;
        let open: HashMap<String, i64> = database
            .prepare("SELECT request_hash, since FROM booking_turns")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self {
            last: Mutex::new(open.values().copied().max().unwrap_or_default()),
            open: Mutex::new(open),
            started: Instant::now(),
        })
    }

    /// The database records milliseconds. Two bookings made in the same millisecond
    /// must still have distinct turns when their clients return in reverse order.
    pub fn assign(&self, follows: Option<&Key>, made: i64) -> i64 {
        if let Some(turn) = follows.and_then(|key| self.claim(key)) {
            return turn;
        }
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        *last = made.max(last.saturating_add(1));
        *last
    }

    /// The turn of the earlier booking `key`, for the one that follows it. One booking gets it.
    fn claim(&self, key: &Key) -> Option<i64> {
        if self.settled() {
            return None;
        }
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        open.remove(&request_hash(key))
    }

    /// Whether the hub has run long enough for the Macs and the clients to be back.
    pub fn settled(&self) -> bool {
        self.started.elapsed() >= SETTLE
    }

    /// When that is.
    pub fn settles(&self) -> Instant {
        self.started + SETTLE
    }

    /// Whether somebody who waited before `turn` may still come back for the place in line.
    pub fn earlier(&self, turn: i64) -> bool {
        self.started.elapsed() < FIRST_COME
            && (self.open.lock().unwrap_or_else(|e| e.into_inner()))
                .values()
                .any(|&since| since < turn)
    }
}

/// Writes down that the booking `key` waits since `since`, in place of the one it follows.
pub(super) fn keep(
    database: &rusqlite::Connection,
    key: &Key,
    since: i64,
    follows: Option<&Key>,
) -> rusqlite::Result<()> {
    database.execute(
        "INSERT OR REPLACE INTO booking_turns(request_hash,since) VALUES(?1,?2)",
        rusqlite::params![request_hash(key), since],
    )?;
    if let Some(earlier) = follows {
        forget(database, earlier)?;
    }
    Ok(())
}

/// The booking `key` waits no more.
pub(super) fn forget(database: &rusqlite::Connection, key: &Key) -> rusqlite::Result<()> {
    database.execute(
        "DELETE FROM booking_turns WHERE request_hash=?1",
        [request_hash(key)],
    )?;
    Ok(())
}

/// [`forget`] from a task, which goes on. A row that stays is dropped when the hub has started
/// again twice.
pub(super) fn over(shared: &std::sync::Arc<Shared>, key: &Key) {
    let (hub, key) = (shared.clone(), key.clone());
    tokio::task::spawn_blocking(move || {
        let _ = forget(&hub.history.database(), &key);
    });
}

/// Ends when nobody asked about the waiting booking `key` for [`GONE`]. Never for one that waits
/// for a time it named, or that has its device.
pub(super) async fn gone(bookings: &Bookings, key: &Key) {
    loop {
        let left = {
            let entries = (bookings.live).lock().unwrap_or_else(|e| e.into_inner());
            entries
                .get(key)
                .filter(|entry| entry.selection.until_my_turn && entry.waits())
                .map(|entry| GONE.saturating_sub(entry.seen.elapsed()))
        };
        match left {
            Some(Duration::ZERO) => return,
            Some(left) => tokio::time::sleep(left).await,
            None => std::future::pending().await,
        }
    }
}

impl Entry {
    /// Its owner asked about it.
    pub(super) fn seen(&mut self) {
        self.seen = Instant::now();
    }

    /// Whether nobody asked lately about a booking that waits only as long as somebody does.
    pub(super) fn unattended(&self) -> bool {
        self.selection.until_my_turn && self.seen.elapsed() >= AWAY
    }

    /// Where it stands among the bookings a Mac could make a device for: a higher priority goes
    /// first, and of those with the same one whoever has waited longest. A slot has no queue of
    /// its own, so this is what keeps the order when one opens.
    pub(super) fn before(&self, other: &Self) -> bool {
        let place = |entry: &Self| (std::cmp::Reverse(entry.priority), entry.turn, entry.started);
        place(self) < place(other)
    }

    /// Whether it waits for this slot, or cannot know yet that it does. A used worker is replaced
    /// by a new one, whose slot everybody in line has yet to see. Without this the first to look
    /// would take it, wherever it stands.
    pub(super) fn wants_slot(&self, opening: &Opening) -> bool {
        self.openings.contains(&opening.host) || self.looked.is_some_and(|at| at < opening.since)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database() -> rusqlite::Connection {
        let database = rusqlite::Connection::open_in_memory().unwrap();
        (database.execute_batch(include_str!("../../../booking-turns.sql"))).unwrap();
        database
    }

    fn key(id: &str) -> Key {
        ("token".into(), id.into())
    }

    #[tokio::test(start_paused = true)]
    async fn same_millisecond_bookings_keep_their_order_when_the_second_returns_first() {
        let database = database();
        let hub = Turns::load(&database).unwrap();
        let first = hub.assign(None, 100);
        let second = hub.assign(None, 100);
        keep(&database, &key("one"), first, None).unwrap();
        keep(&database, &key("two"), second, None).unwrap();

        let hub = Turns::load(&database).unwrap();
        let back = hub.assign(Some(&key("two")), 100);
        assert_eq!(back, second);
        assert!(hub.earlier(back));
        let new = hub.assign(None, 100);
        assert!(new > back && hub.earlier(new));
        assert_eq!(hub.assign(Some(&key("one")), 101), first);
        assert!(first < back && !hub.earlier(back));
        assert!(hub.assign(Some(&key("two")), 101) > new);
    }

    #[tokio::test(start_paused = true)]
    async fn a_turn_outlives_a_restart_and_goes_to_one_booking() {
        let database = database();
        let hub = Turns::load(&database).unwrap();
        assert!(!hub.earlier(i64::MAX) && hub.claim(&key("one")).is_none());
        keep(&database, &key("one"), 100, None).unwrap();
        keep(&database, &key("two"), 200, None).unwrap();
        keep(&database, &key("done"), 50, None).unwrap();
        forget(&database, &key("done")).unwrap();

        let hub = Turns::load(&database).unwrap();
        // Whoever is new waits for both, the second only for the first.
        assert!(hub.earlier(300) && hub.earlier(200) && !hub.earlier(100));
        // Another token's booking of the same name is another booking.
        assert_eq!(hub.claim(&("other".into(), "one".into())), None);
        assert_eq!(hub.claim(&key("one")), Some(100));
        assert_eq!(hub.claim(&key("one")), None);
        assert!(!hub.earlier(200) && hub.earlier(300));
        keep(&database, &key("three"), 100, Some(&key("one"))).unwrap();
        // Nobody is held up by one that does not come back.
        tokio::time::advance(FIRST_COME).await;
        assert!(!hub.earlier(300));
        assert_eq!(hub.claim(&key("two")), Some(200));

        let hub = Turns::load(&database).unwrap();
        assert_eq!(hub.claim(&key("one")), None);
        assert_eq!(hub.claim(&key("three")), Some(100));
        tokio::time::advance(SETTLE).await;
        assert!(hub.settled());
        assert_eq!(hub.claim(&key("two")), None);
        // The third start since it was written.
        let hub = Turns::load(&database).unwrap();
        assert_eq!(hub.claim(&key("two")), None);
    }

    fn entry(asked: serde_json::Value) -> Entry {
        let mut entry = Entry::new(
            serde_json::from_value(asked).unwrap(),
            "account".into(),
            0,
            tokio_util::sync::CancellationToken::new(),
            String::new(),
            String::new(),
            60,
        );
        entry.turn = 100;
        entry
    }

    fn waiting() -> Entry {
        entry(serde_json::json!({"match": {}, "leaseSeconds": 60, "untilMyTurn": true}))
    }

    #[tokio::test(start_paused = true)]
    async fn a_booking_nobody_asks_about_is_passed_over_and_then_leaves_the_line() {
        let folder = tempfile::tempdir().unwrap();
        let history = crate::history::History::open(folder.path(), 1_800_000_000).unwrap();
        let bookings = Bookings::load(&history).unwrap();
        // One that named its wait has it, whether or not anybody asks.
        let named = serde_json::json!({"match": {}, "leaseSeconds": 60, "waitSeconds": 3600});
        {
            let mut live = bookings.live.lock().unwrap();
            live.insert(key("one"), waiting());
            live.insert(key("named"), entry(named));
        }
        let with = |id: &str, how: &dyn Fn(&mut Entry) -> bool| {
            how(bookings.live.lock().unwrap().get_mut(&key(id)).unwrap())
        };
        let started = Instant::now();
        let mine = key("one");
        let leaves = gone(&bookings, &mine);
        tokio::pin!(leaves);

        // It stays as long as somebody asks now and then.
        for _ in 0..10 {
            assert!(!with("one", &|entry| entry.unattended()));
            tokio::time::timeout(Duration::from_secs(14), &mut leaves)
                .await
                .unwrap_err();
            with("one", &|entry| {
                entry.seen();
                true
            });
        }
        tokio::time::timeout(AWAY, &mut leaves).await.unwrap_err();
        assert!(with("one", &|entry| entry.unattended()));
        assert!(!with("named", &|entry| entry.unattended()));
        leaves.await;
        assert_eq!(started.elapsed().as_secs(), 140 + GONE.as_secs());

        // The same while a Mac makes its device, and never for one that has it.
        with("one", &|entry| {
            entry.status = "preparing";
            true
        });
        gone(&bookings, &mine).await;
        with("one", &|entry| {
            entry.status = "reserved";
            true
        });
        let day = Duration::from_secs(24 * 3600);
        for id in ["one", "named"] {
            let key = key(id);
            let stays = tokio::time::timeout(day, gone(&bookings, &key)).await;
            assert!(stays.is_err(), "{id}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_returning_borrower_is_in_line_before_its_task_first_runs() {
        check_returning_borrowers(None);
        check_returning_borrowers(Some(false));
        check_returning_borrowers(Some(true));
    }

    /// With no Mac yet, or one already offering a slot that may be full for simulators.
    fn check_returning_borrowers(full: Option<bool>) {
        use super::super::{Asking, Decided, Step, create, preparing};
        use crate::fleet::{lab_tests, now};
        use serde_json::json;
        use std::sync::Arc;
        use tether_hub_link::creation::Report;

        let hub = lab_tests::lab_hub(None);
        let shared = &hub.shared;
        let mut slot = Opening::on("one", "iOS", None);
        slot.host = hub.mac.clone();
        let _mac = full.map(|full| {
            let mut features = lab_tests::lab_features();
            features.single_use = true;
            features.creates = true;
            let (mac, connection) = lab_tests::connect_with_id(&hub, features, vec![]);
            slot.entry.image = "com.apple.CoreSimulator.SimRuntime.iOS-26-4".into();
            let mut report = Report::default();
            report.entries.push(slot.entry.clone());
            report.kinds.entry("simulator".into()).or_default().full = full;
            shared.set_catalog(&hub.mac, connection, report);
            mac
        });
        let old = |n| format!("1800000000-00000000-0000-4000-8000-00000000a00{n}");
        let turns = &shared.bookings.turns;
        for n in [1, 2] {
            let previous = (hub.hash.clone(), old(n));
            turns
                .open
                .lock()
                .unwrap()
                .insert(request_hash(&previous), n);
        }
        // Admit both on the same runtime tick, the second borrower first. Neither booking
        // task gets to run before the later one checks who is ahead for a new slot.
        let claim = |n| {
            let id = format!("{}-{}", now(), uuid::Uuid::new_v4());
            let key = (hub.hash.clone(), id);
            let selection = serde_json::from_value(json!({
                "match": {"platform": "ios", "create": true}, "leaseSeconds": 60,
                "untilMyTurn": true, "follows": old(n),
            }))
            .unwrap();
            let decided = Decided {
                priority: None,
                metadata: None,
            };
            let asking = Arc::new(Asking {
                requirements: json!({}),
                metadata: None,
                owner: None,
            });
            let Step::Answer(answer) = create(
                shared.clone(),
                key.clone(),
                now(),
                selection,
                decided,
                false,
                asking,
            ) else {
                panic!("unexpected admission program")
            };
            assert_eq!(answer.status(), 200);
            key
        };
        let second = claim(2);
        assert!(turns.earlier(2));
        let first = claim(1);
        assert!(!turns.earlier(2));
        let ahead =
            |key: &Key, slot: &Opening| preparing::ahead(shared, key, std::slice::from_ref(slot));
        // At the same instant, only a known slot with room is taken.
        assert_eq!(
            ahead(&second, &slot).contains(&slot.host),
            full == Some(false)
        );
        // Both borrowers have yet to see a new slot.
        slot.since += Duration::from_millis(1);
        assert!(ahead(&first, &slot).is_empty());
        assert!(ahead(&second, &slot).contains(&slot.host));
    }

    #[tokio::test(start_paused = true)]
    async fn who_waited_longest_is_first_among_those_with_one_priority() {
        let (first, mut later, mut urgent) = (waiting(), waiting(), waiting());
        later.turn = 101;
        urgent.turn = 102;
        urgent.priority = 1;
        assert!(first.before(&later) && !later.before(&first));
        assert!(urgent.before(&first) && !first.before(&urgent));
        assert!(!first.before(&first));
    }
}
