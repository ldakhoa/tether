//! Tests of alerts: the file, what is raised and cleared, the hourly limit, and delivery to fakes
//! on loopback through an injected resolver and connector.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use rusqlite::Connection;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::delivery::{self, Network, Stream};
use super::*;
use crate::history::{History, migrate};
use crate::origin::OriginPolicy;
use crate::store::StateDir;

fn database() -> Connection {
    let mut database = Connection::open_in_memory().unwrap();
    migrate(&mut database).unwrap();
    database
}

fn write(folder: &Path, name: &str, text: &str, mode: u32) {
    let path = folder.join(name);
    std::fs::write(&path, text).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
}

const SLACK: &str = r#"{"destinations": [
    {"name": "ops-slack", "type": "slack", "url": "https://hooks.example.com/services/secret-path", "events": ["*"]}
]}"#;

fn config(text: &str) -> Config {
    let folder = tempfile::tempdir().unwrap();
    write(folder.path(), CONFIG, text, 0o600);
    write(folder.path(), "hook.secret", "signing-secret\n", 0o600);
    load(folder.path()).unwrap()
}

#[test]
fn the_file_is_private_strict_and_bounded() {
    let folder = tempfile::tempdir().unwrap();
    assert!(load(folder.path()).unwrap().destinations.is_empty());

    write(folder.path(), CONFIG, SLACK, 0o644);
    let error = load(folder.path()).unwrap_err();
    assert!(error.contains("chmod 600"), "{error}");

    write(folder.path(), CONFIG, SLACK, 0o600);
    let loaded = load(folder.path()).unwrap();
    assert_eq!(loaded.destinations.len(), 1);
    assert_eq!(loaded.destinations[0].events.len(), Kind::ALL.len());
    // Neither the secret URL nor its path shows in what is printed.
    let shown = format!("{loaded:?}");
    assert!(!shown.contains("secret-path"), "{shown}");

    let refused = [
        r#"{"destinations": [], "extra": 1}"#,
        r#"{"destinations": [{"name": "a", "type": "slack", "url": "https://hooks.example.com/x", "events": ["*"], "colour": "red"}]}"#,
        r#"{"destinations": [{"name": "a b", "type": "slack", "url": "https://hooks.example.com/x", "events": ["*"]}]}"#,
        r#"{"destinations": [{"name": "a", "type": "email", "url": "https://hooks.example.com/x", "events": ["*"]}]}"#,
        r#"{"destinations": [{"name": "a", "type": "slack", "url": "http://hooks.example.com/x", "events": ["*"]}]}"#,
        r#"{"destinations": [{"name": "a", "type": "slack", "url": "https://localhost/x", "events": ["*"]}]}"#,
        r#"{"destinations": [{"name": "a", "type": "slack", "url": "https://hooks.example.com/x", "events": ["mac.exploded"]}]}"#,
        r#"{"destinations": [{"name": "a", "type": "slack", "url": "https://hooks.example.com/x", "events": []}]}"#,
        r#"{"destinations": [{"name": "a", "type": "slack", "url": "https://hooks.example.com/x", "events": ["*"], "secret_file": "hook.secret"}]}"#,
        r#"{"destinations": [{"name": "a", "type": "slack", "url": "https://hooks.example.com/x", "events": ["*"]},
                             {"name": "a", "type": "slack", "url": "https://hooks.example.com/y", "events": ["*"]}]}"#,
    ];
    write(folder.path(), "hook.secret", "signing-secret\n", 0o600);
    for text in refused {
        write(folder.path(), CONFIG, text, 0o600);
        let error = load(folder.path()).unwrap_err();
        assert!(!error.contains("hooks.example.com"), "{error}");
    }
    let many: Vec<String> = (0..=MAX_DESTINATIONS)
        .map(|n| format!(r#"{{"name": "d{n}", "type": "slack", "url": "https://hooks.example.com/{n}", "events": ["*"]}}"#))
        .collect();
    write(
        folder.path(),
        CONFIG,
        &format!(r#"{{"destinations": [{}]}}"#, many.join(",")),
        0o600,
    );
    assert!(load(folder.path()).is_err());

    // A secret file others may read is refused too.
    let hook = r#"{"destinations": [{"name": "hook", "type": "webhook", "url": "https://alerts.example.com/in", "events": ["mac.offline"], "secret_file": "hook.secret"}]}"#;
    write(folder.path(), CONFIG, hook, 0o600);
    assert!(load(folder.path()).is_ok());
    write(folder.path(), "hook.secret", "signing-secret\n", 0o640);
    assert!(load(folder.path()).unwrap_err().contains("chmod 600"));
}

fn mac(watch: &mut Watch, event: Event, at: i64, id: &str, reason: Option<&str>) {
    let mut detail = Detail::mac(id, Some("Studio Mac"));
    detail.reason = reason.map(str::to_owned);
    watch.event(event, at, &detail);
}

fn queued(database: &Connection) -> Vec<Value> {
    let mut query = database
        .prepare("SELECT body FROM alert_deliveries ORDER BY id")
        .unwrap();
    query
        .query_map([], |row| row.get::<_, Vec<u8>>(0))
        .unwrap()
        .map(|body| serde_json::from_slice(&body.unwrap()).unwrap())
        .collect()
}

const HOOK: &str = r#"{"destinations": [
    {"name": "hook", "type": "webhook", "url": "https://alerts.example.com/in", "events": ["*"], "secret_file": "hook.secret"}
]}"#;

const START: i64 = 1_800_000_000;

/// The fleet with one Mac, `studio`, last seen at `seen` and connected or not; the hub started
/// at `started`.
fn studio(seen: Option<i64>, connected: bool, started: i64) -> Live {
    Live {
        macs: vec![("studio".into(), "Studio Mac".into())],
        connected: if connected {
            HashSet::from(["studio".to_owned()])
        } else {
            HashSet::new()
        },
        last_seen: seen
            .map(|seen| ("studio".to_owned(), seen))
            .into_iter()
            .collect(),
        started,
        ..Live::default()
    }
}

/// A fleet of the Macs `ids`, none of them ever connected.
fn enrolled(ids: &[&str]) -> Live {
    Live {
        macs: ids
            .iter()
            .map(|id| ((*id).to_owned(), "Studio Mac".to_owned()))
            .collect(),
        ..Live::default()
    }
}

/// One round of the alert loop: decide, apply, and let go of the single events taken.
fn round(
    watch: &mut Watch,
    database: &mut Connection,
    config: &Config,
    budget: &mut Budget,
    now: i64,
    live: &Live,
) {
    let decided = watch.decide(now, live);
    let single = decided.single.len();
    apply(database, config, budget, now, decided, None).unwrap();
    watch.taken(single);
}

fn alerts(database: &Connection, alert: &str) -> Vec<Value> {
    queued(database)
        .into_iter()
        .filter(|body| body["alert"] == alert)
        .collect()
}

#[test]
fn an_offline_mac_is_reported_once_until_it_is_back_and_again_after_a_day() {
    let config = config(HOOK);
    let mut database = database();
    let mut budget = Budget::default();
    let mut watch = Watch::default();
    let gone = studio(Some(START), false, START - 1000);
    // Not yet two minutes.
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        START + 60,
        &gone,
    );
    assert!(queued(&database).is_empty());
    for later in [OFFLINE_AFTER, OFFLINE_AFTER + 5, OFFLINE_AFTER + 3600] {
        round(
            &mut watch,
            &mut database,
            &config,
            &mut budget,
            START + later,
            &gone,
        );
    }
    let sent = queued(&database);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["event"], "alert.raised");
    assert_eq!(sent[0]["alert"], "mac.offline");
    assert_eq!(sent[0]["mac"], "studio");
    assert_eq!(sent[0]["label"], "Studio Mac");

    // Still offline a day later: once more.
    let day = START + REPEAT_AFTER + OFFLINE_AFTER + 1;
    round(&mut watch, &mut database, &config, &mut budget, day, &gone);
    assert_eq!(queued(&database).len(), 2);

    // Back: one recovery, and a new loss is reported again.
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        day + 10,
        &studio(Some(day + 10), true, START),
    );
    let sent = queued(&database);
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[2]["event"], "alert.cleared");
    assert_eq!(sent[2]["label"], "Studio Mac");
    let later = day + 20 + OFFLINE_AFTER;
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        later,
        &studio(Some(day + 20), false, START),
    );
    assert_eq!(queued(&database).len(), 4);
}

#[test]
fn after_a_restart_a_mac_is_missed_from_its_last_sighting_or_the_start() {
    let config = config(HOOK);
    let mut database = database();
    let mut budget = Budget::default();
    // A fresh hub knows no event of the Mac going away, only when it was last seen.
    let mut watch = Watch::default();
    let restarted = START;
    let live = studio(Some(START - 86_400), false, restarted);
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        restarted + 60,
        &live,
    );
    assert!(
        queued(&database).is_empty(),
        "counted from the start, not the last sighting"
    );
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        restarted + OFFLINE_AFTER,
        &live,
    );
    assert_eq!(alerts(&database, "mac.offline").len(), 1);

    // A Mac never connected is not missed, nor is one the fleet no longer lists (removed, or
    // its token expired: `Shared::enrolled_hosts` leaves those out).
    let mut database = self::database();
    let never = studio(None, false, START);
    round(
        &mut Watch::default(),
        &mut database,
        &config,
        &mut budget,
        START + 86_400,
        &never,
    );
    let removed = Live {
        macs: Vec::new(),
        ..studio(Some(START), false, START)
    };
    round(
        &mut Watch::default(),
        &mut database,
        &config,
        &mut budget,
        START + 86_400,
        &removed,
    );
    assert!(queued(&database).is_empty());
}

#[test]
fn a_disposable_worker_that_finished_is_not_missed_even_after_a_restart() {
    let config = config(HOOK);
    let mut database = database();
    let mut budget = Budget::default();
    let mut watch = Watch::default();
    mac(
        &mut watch,
        Event::Connected,
        START,
        "studio",
        Some("single-use"),
    );
    mac(
        &mut watch,
        Event::Disconnected,
        START + 5,
        "studio",
        Some("closed"),
    );
    let gone = studio(Some(START + 5), false, START - 1000);
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        START + 1000,
        &gone,
    );
    assert!(queued(&database).is_empty());
    // A restarted hub reads the same from the database.
    round(
        &mut Watch::default(),
        &mut database,
        &config,
        &mut budget,
        START + 5000,
        &gone,
    );
    assert!(queued(&database).is_empty());

    // One that went away or stopped answering is missed.
    for reason in ["went-away", "unresponsive"] {
        let mut database = self::database();
        let mut watch = Watch::default();
        mac(
            &mut watch,
            Event::Connected,
            START,
            "studio",
            Some("single-use"),
        );
        mac(
            &mut watch,
            Event::Disconnected,
            START + 5,
            "studio",
            Some(reason),
        );
        round(
            &mut watch,
            &mut database,
            &config,
            &mut Budget::default(),
            START + 1000,
            &gone,
        );
        assert_eq!(alerts(&database, "mac.offline").len(), 1, "{reason}");
    }
    // A Mac that closed an ordinary connection is missed too.
    let mut database = self::database();
    let mut watch = Watch::default();
    mac(&mut watch, Event::Connected, START, "studio", None);
    mac(
        &mut watch,
        Event::Disconnected,
        START + 5,
        "studio",
        Some("closed"),
    );
    round(
        &mut watch,
        &mut database,
        &config,
        &mut Budget::default(),
        START + 1000,
        &gone,
    );
    assert_eq!(alerts(&database, "mac.offline").len(), 1);
}

#[test]
fn each_kind_is_raised_from_its_event_or_the_live_fleet() {
    let mut watch = Watch::default();
    mac(&mut watch, Event::Refused, 1, "a", Some("token-expired"));
    let mut device = Detail::mac("a", Some("Studio Mac"));
    device.device = Some("00000000-0000-0000-0000-00000000A001".into());
    watch.event(Event::DeviceQuarantined, 1, &device);
    watch.event(Event::DeviceAbsent, 1, &device);
    let mut disk = Detail::mac("a", Some("Studio Mac"));
    disk.number = Some(3);
    watch.event(Event::DiskPressure, PRESSURE_FOR - 60, &disk);
    mac(&mut watch, Event::MemoryPressure, 0, "b", Some("warning"));
    mac(&mut watch, Event::MemoryPressure, 60, "b", Some("critical"));
    let mut pool = Detail::mac("a", Some("Studio Mac")).number(2);
    pool.more.pool = Some("pool-1".into());
    pool.more.baseline = Some("shop@1".into());
    watch.event(Event::TargetMissed, 1, &pool);
    device.more.pool = Some("pool-1".into());
    device.more.slot = Some(3);
    watch.event(Event::DeviceForeignState, 1, &device);
    watch.event(
        Event::ReloadFailed,
        1,
        &Detail::default().reason("alerts-json"),
    );
    watch.event(Event::EventsFailed, 1, &Detail::default());
    let live = Live {
        waiting: vec![
            ("c".to_owned(), None, WAITING_FOR),
            ("d".to_owned(), None, WAITING_FOR - 1),
        ],
        certificate: Some(PRESSURE_FOR + 3 * 86_400),
        macs: ["studio", "a", "b"]
            .map(|id| (id.to_owned(), "Studio Mac".to_owned()))
            .to_vec(),
        ..studio(Some(0), false, 0)
    };
    let decided = watch.decide(PRESSURE_FOR, &live);
    let raised: Vec<_> = decided
        .lasting
        .iter()
        .chain(&decided.single)
        .cloned()
        .collect();
    let mut kinds: HashSet<Kind> = raised.iter().map(|(kind, ..)| *kind).collect();
    assert!(watch.history_failing());
    kinds.insert(Kind::HistoryFailing);
    assert_eq!(kinds, Kind::ALL.into_iter().collect());
    let waited: Vec<_> = raised
        .iter()
        .filter(|(kind, ..)| *kind == Kind::BookingWaiting)
        .map(|(_, subject, _)| subject.mac.clone())
        .collect();
    assert_eq!(waited, [Some("c".to_owned())]);
    assert!(raised.contains(&(Kind::Certificate, Subject::hub(), Some(3))));
    assert!(raised.contains(&(
        Kind::LowDisk,
        Subject::mac("a", Some("Studio Mac")),
        Some(3)
    )));
    assert!(raised.contains(&(
        Kind::SettingsRefused,
        Subject::hub().part("alerts.json"),
        None
    )));
    let lost = Subject::mac("a", Some("Studio Mac")).part("00000000-0000-0000-0000-00000000A001");
    assert!(raised.contains(&(Kind::DeviceLost, lost.clone(), None)));
    assert!(raised.contains(&(Kind::CleanupUnconfirmed, lost, None)));
}

/// The workers of a pool share its events, and any of them may bring one: the alert is about the
/// pool, and the same thing from another worker is no second alert.
#[test]
fn an_alert_about_a_pool_names_the_pool_the_slot_and_what_it_is_about() {
    let config = config(&format!(
        r#"{{"destinations": [{}, {}]}}"#,
        r#"{"name": "slack", "type": "slack", "url": "https://hooks.example.com/services/x", "events": ["*"]}"#,
        r#"{"name": "hook", "type": "webhook", "url": "https://alerts.example.com/in", "events": ["*"], "secret_file": "hook.secret"}"#
    ));
    let mut database = database();
    let mut watch = Watch::default();
    for worker in ["a", "b"] {
        let mut detail = Detail::mac(worker, Some("worker-1"));
        detail.more.pool = Some("pool-1".into());
        detail.more.baseline = Some("shop@1".into());
        watch.event(Event::TargetMissed, 1, &detail.clone().number(2));
        detail.more.baseline = None;
        detail.more.slot = Some(3);
        detail.device = Some("00000000-0000-0000-0000-00000000A001".into());
        watch.event(Event::PurgeFailed, 1, &detail);
        watch.event(Event::DeviceForeign, 1, &detail);
    }
    round(
        &mut watch,
        &mut database,
        &config,
        &mut Budget::default(),
        100,
        &studio(Some(0), true, 0),
    );
    let sent = queued(&database);
    assert_eq!(sent.len(), 6, "{sent:?}");
    let text: Vec<_> = sent.iter().filter_map(|m| m["text"].as_str()).collect();
    assert!(text.iter().any(|text| text.contains("shop@1")), "{text:?}");
    let slot = "slot 3 in the worker pool of worker-1";
    assert_eq!(text.iter().filter(|text| text.contains(slot)).count(), 2);
    let hook = |alert: &str| {
        let found = sent.iter().find(|m| m["alert"] == alert);
        found.unwrap_or_else(|| panic!("{alert}: {sent:?}")).clone()
    };
    let target = hook("pool.below-target");
    assert_eq!(target["baseline"], "shop@1");
    assert_eq!(
        (&target["count"], &target["pool"]),
        (&json!(2), &json!("pool-1"))
    );
    assert!(target["device"].is_null() && target["slot"].is_null());
    for alert in ["cleanup.unconfirmed", "device.foreign"] {
        assert_eq!(hook(alert)["slot"], 3);
        assert_eq!(
            hook(alert)["device"],
            "00000000-0000-0000-0000-00000000A001"
        );
    }
}

#[test]
fn memory_pressure_counts_from_the_first_report_above_normal_until_normal_or_a_disconnect() {
    let mut watch = Watch::default();
    let live = enrolled(&["b"]);
    let pressed = |watch: &mut Watch, now| {
        watch
            .decide(now, &live)
            .lasting
            .iter()
            .any(|(kind, ..)| *kind == Kind::MemoryPressure)
    };
    // One report of a level is enough: the Mac sends changes, not a stream.
    mac(&mut watch, Event::MemoryPressure, 0, "b", Some("warning"));
    assert!(!pressed(&mut watch, PRESSURE_FOR - 1));
    assert!(pressed(&mut watch, PRESSURE_FOR));
    // A change between warning and critical keeps the start.
    mac(
        &mut watch,
        Event::MemoryPressure,
        PRESSURE_FOR + 10,
        "b",
        Some("critical"),
    );
    assert!(pressed(&mut watch, PRESSURE_FOR + 20));
    mac(
        &mut watch,
        Event::MemoryPressure,
        PRESSURE_FOR + 30,
        "b",
        Some("normal"),
    );
    assert!(!pressed(&mut watch, PRESSURE_FOR * 3));
    mac(&mut watch, Event::MemoryPressure, 0, "b", Some("critical"));
    mac(&mut watch, Event::Disconnected, 10, "b", Some("went-away"));
    assert!(!pressed(&mut watch, PRESSURE_FOR * 3));
}

#[test]
fn lasting_alerts_clear_when_they_stop_holding_and_single_events_name_their_device() {
    let config = config(HOOK);
    let mut database = database();
    let mut budget = Budget::default();
    let mut watch = Watch::default();
    let waiting = |seconds| Live {
        waiting: vec![("c".to_owned(), Some("Lab Mac".to_owned()), seconds)],
        ..Live::default()
    };
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        START,
        &waiting(WAITING_FOR),
    );
    assert_eq!(alerts(&database, "booking.waiting").len(), 1);
    // The booking got its device: the alert clears without a message, and a new long wait is
    // reported again at once rather than a day later.
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        START + 5,
        &Live::default(),
    );
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        START + 10,
        &waiting(WAITING_FOR),
    );
    assert_eq!(alerts(&database, "booking.waiting").len(), 2);

    // Low disk lasts while the Mac keeps reporting it, and ends a quarter of an hour after.
    let mut disk = Detail::mac("a", Some("Studio Mac"));
    disk.number = Some(2);
    watch.event(Event::DiskPressure, START, &disk);
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        START + 20,
        &enrolled(&["a"]),
    );
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        START + DISK_STALE + 1,
        &enrolled(&["a"]),
    );
    watch.event(Event::DiskPressure, START + DISK_STALE + 2, &disk);
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        START + DISK_STALE + 3,
        &enrolled(&["a"]),
    );
    assert_eq!(alerts(&database, "disk.low").len(), 2);

    // Each refused file is its own alert, and loading the file clears only that one.
    watch.event(
        Event::ReloadFailed,
        START,
        &Detail::default().reason("hub-json"),
    );
    watch.event(
        Event::ReloadFailed,
        START,
        &Detail::default().reason("alerts-json"),
    );
    watch.event(
        Event::Reloaded,
        START,
        &Detail::default().reason("alerts-json"),
    );
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        START + 30,
        &Live::default(),
    );
    let refused = alerts(&database, "settings.refused");
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0]["file"], "hub.json");

    // Two devices lost on one Mac are two alerts; the same device again within a day is not.
    for (at, device) in [
        (1, "00000000-0000-0000-0000-00000000A001"),
        (2, "00000000-0000-0000-0000-00000000A002"),
        (3, "00000000-0000-0000-0000-00000000A001"),
    ] {
        let mut lost = Detail::mac("a", Some("Studio Mac"));
        lost.device = Some(device.into());
        watch.event(Event::DeviceAbsent, START + at, &lost);
    }
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        START + 40,
        &Live::default(),
    );
    let lost = alerts(&database, "device.lost");
    assert_eq!(lost.len(), 2);
    assert_eq!(lost[1]["device"], "00000000-0000-0000-0000-00000000A002");
}

#[test]
fn without_destinations_only_what_lasts_is_kept_and_single_events_are_bounded() {
    let mut watch = Watch::default();
    for n in 0..SINGLE_LIMIT * 4 {
        mac(
            &mut watch,
            Event::Refused,
            1,
            &format!("mac-{n}"),
            Some("token-expired"),
        );
    }
    let live = enrolled(&["b"]);
    assert_eq!(watch.decide(2, &live).single.len(), SINGLE_LIMIT);
    // The newest are kept.
    assert_eq!(
        watch
            .decide(2, &live)
            .single
            .last()
            .unwrap()
            .1
            .mac
            .as_deref(),
        Some(format!("mac-{}", SINGLE_LIMIT * 4 - 1).as_str())
    );
    watch.drop_single();
    mac(&mut watch, Event::MemoryPressure, 0, "b", Some("critical"));
    assert!(watch.decide(PRESSURE_FOR, &live).single.is_empty());
    assert!(
        watch
            .decide(PRESSURE_FOR, &live)
            .lasting
            .iter()
            .any(|(kind, ..)| *kind == Kind::MemoryPressure)
    );
}

#[test]
fn the_two_history_failures_clear_separately() {
    let mut watch = Watch::default();
    watch.event(Event::HistoryFailed, 1, &Detail::default());
    watch.event(Event::EventsFailed, 1, &Detail::default());
    watch.event(Event::EventsRecovered, 2, &Detail::default());
    assert!(watch.history_failing(), "samples still fail");
    watch.event(Event::HistoryRecovered, 3, &Detail::default());
    assert!(!watch.history_failing());
}

#[test]
fn a_round_the_database_refused_keeps_its_single_events_for_the_next() {
    let config = config(HOOK);
    let mut watch = Watch::default();
    mac(&mut watch, Event::Refused, 1, "a", Some("token-expired"));
    let decided = watch.decide(2, &Live::default());
    // A database without the tables, as one that fails would.
    let mut broken = Connection::open_in_memory().unwrap();
    assert!(
        apply(
            &mut broken,
            &config,
            &mut Budget::default(),
            2,
            decided,
            None
        )
        .is_err()
    );
    let mut database = database();
    round(
        &mut watch,
        &mut database,
        &config,
        &mut Budget::default(),
        3,
        &Live::default(),
    );
    assert_eq!(alerts(&database, "mac.refused").len(), 1);
    assert!(watch.decide(4, &Live::default()).single.is_empty());
}

#[test]
fn a_destination_gets_thirty_alerts_an_hour_and_then_a_summary() {
    let config = config(SLACK);
    let mut database = database();
    let mut budget = Budget::default();
    let mut watch = Watch::default();
    let hour = START / 3600 * 3600;
    // Forty Macs with a booking waiting, seen on every tick of the hour.
    let live = Live {
        waiting: (0..40)
            .map(|n| (format!("mac-{n}"), None, WAITING_FOR))
            .collect(),
        ..Live::default()
    };
    budget.roll(hour);
    for tick in 0..20 {
        round(
            &mut watch,
            &mut database,
            &config,
            &mut budget,
            hour + 10 + tick * 5,
            &live,
        );
    }
    assert_eq!(queued(&database).len(), PER_HOUR as usize);
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        hour + 3600,
        &Live::default(),
    );
    let sent = queued(&database);
    let summary = sent[PER_HOUR as usize]["text"].as_str().unwrap().to_owned();
    // Each held alert counts once, however many ticks it was raised on.
    assert!(
        summary.starts_with("Tether hub: 10 more alerts"),
        "{summary}"
    );
    assert!(summary.contains("10 booking.waiting"), "{summary}");
    assert!(summary.contains("`tether hub logs`"), "{summary}");
}

#[test]
fn one_mac_cannot_use_up_the_alerts_of_the_others() {
    let config = config(HOOK);
    let mut database = database();
    let mut budget = Budget::default();
    let mut watch = Watch::default();
    let hour = START / 3600 * 3600;
    budget.roll(hour);
    let quarantined = |watch: &mut Watch, id: &str, device: &str| {
        let detail = Detail::mac(id, Some("Studio Mac")).device(device);
        watch.event(Event::DeviceQuarantined, hour, &detail);
    };
    // The others report first, then one Mac more than the hub keeps for a round.
    quarantined(&mut watch, "mac-b", "device-1");
    for n in 0..SINGLE_LIMIT + 40 {
        quarantined(&mut watch, "mac-a", &format!("device-{n}"));
    }
    quarantined(&mut watch, "mac-c", "device-1");
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        hour + 10,
        &enrolled(&["mac-a", "mac-b", "mac-c"]),
    );
    let sent = queued(&database);
    let about = |id: &str| {
        sent.iter()
            .filter(|body| body["mac"] == id && body["alert"] == "cleanup.unconfirmed")
            .count()
    };
    assert_eq!(about("mac-a"), PER_MAC as usize, "{sent:?}");
    assert_eq!((about("mac-b"), about("mac-c")), (1, 1), "{sent:?}");
}

#[test]
fn an_alert_every_destination_held_back_is_sent_when_there_is_room() {
    let config = config(SLACK);
    let mut database = database();
    let mut budget = Budget::default();
    let mut watch = Watch::default();
    let hour = START / 3600 * 3600;
    budget.roll(hour);
    let live = Live {
        waiting: (0..31)
            .map(|n| (format!("mac-{n}"), None, WAITING_FOR))
            .collect(),
        ..Live::default()
    };
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        hour + 10,
        &live,
    );
    assert_eq!(queued(&database).len(), PER_HOUR as usize);
    // Next hour: the summary, then the one held back, which was not marked as sent.
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        hour + 3610,
        &live,
    );
    let sent = queued(&database);
    assert_eq!(sent.len(), PER_HOUR as usize + 2, "{sent:?}");
}

#[test]
fn the_queue_keeps_at_most_its_limit_in_the_migrated_schema() {
    let config = config(SLACK);
    // The schema as a hub's database has it after every migration.
    let folder = tempfile::tempdir().unwrap();
    let history = History::open(folder.path(), START).unwrap();
    let mut database = history.database();
    for n in 0..QUEUE_LIMIT + 25 {
        let mut watch = Watch::default();
        mac(
            &mut watch,
            Event::Refused,
            1,
            &format!("mac-{n}"),
            Some("token-expired"),
        );
        round(
            &mut watch,
            &mut database,
            &config,
            &mut Budget::default(),
            START + n,
            &Live::default(),
        );
    }
    let (count, first): (i64, i64) = database
        .query_row(
            "SELECT COUNT(*), MIN(id) FROM alert_deliveries",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(count, QUEUE_LIMIT);
    assert_eq!(first, 26, "the oldest went first");
}

#[test]
fn slack_text_escapes_the_label_and_names_a_mac_without_one() {
    let config = config(SLACK);
    let slack = &config.destinations[0];
    let subject = Subject::mac("a", Some("R&D <Mac>"));
    let text = body(
        slack,
        &Message::Raised(Kind::MacOffline, &subject, None),
        "id",
        1,
        None,
    );
    assert_eq!(
        text["text"],
        "Tether hub: R&amp;D &lt;Mac&gt; has been offline for over two minutes."
    );
    let anonymous = Subject::mac("a", None);
    let text = body(
        slack,
        &Message::Raised(Kind::MacRefused, &anonymous, None),
        "id",
        1,
        None,
    );
    assert_eq!(
        text["text"],
        "Tether hub: The hub refused a Mac whose token has expired."
    );
    let text = body(
        slack,
        &Message::Raised(Kind::BookingWaiting, &anonymous, None),
        "id",
        1,
        None,
    );
    assert!(
        text["text"]
            .as_str()
            .unwrap()
            .ends_with("for a device on a Mac."),
        "{text}"
    );
}

#[test]
fn a_change_of_mode_or_secret_reloads_the_file() {
    let folder = tempfile::tempdir().unwrap();
    write(folder.path(), "hook.secret", "signing-secret\n", 0o600);
    write(folder.path(), CONFIG, HOOK, 0o600);
    let config = load(folder.path()).unwrap();
    let first = stamp(folder.path(), &config);
    std::fs::set_permissions(
        folder.path().join(CONFIG),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let mode = stamp(folder.path(), &config);
    assert_ne!(first, mode);
    std::fs::set_permissions(
        folder.path().join(CONFIG),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let before = stamp(folder.path(), &config);
    // Same length, so only the secret file's identity or change time tells.
    let replacement = folder.path().join("hook.new");
    std::fs::write(&replacement, "other-secret!!\n").unwrap();
    std::fs::set_permissions(&replacement, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::rename(&replacement, folder.path().join("hook.secret")).unwrap();
    assert_ne!(before, stamp(folder.path(), &config));
}

/// A new secret file that others can read refuses the file. `chmod` on the secret alone, which
/// changes nothing about `alerts.json`, ends that, while the hub runs and from its start.
#[test]
fn a_refused_file_loads_once_its_secret_file_is_made_private() {
    for running in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let (hub, _record) = hub_with_studio(folder.path());
        let mut reload = Reload::default();
        let mut current = Config::default();
        if running {
            current = reload.look(&hub, folder.path(), &current).unwrap();
            assert!(reload.look(&hub, folder.path(), &current).is_none());
        }
        write(folder.path(), "hook.secret", "signing-secret\n", 0o644);
        write(folder.path(), CONFIG, HOOK, 0o600);
        let (_, lines) = crate::capture_log(|| {
            for _ in 0..3 {
                assert!(reload.look(&hub, folder.path(), &current).is_none());
            }
        });
        assert_eq!(lines.len(), 1, "{lines:?}");
        std::fs::set_permissions(
            folder.path().join("hook.secret"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        let loaded = reload.look(&hub, folder.path(), &current).unwrap();
        assert_eq!(loaded.destinations.len(), 1);
        assert!(reload.look(&hub, folder.path(), &loaded).is_none());
        let events: Vec<Event> = hub
            .notices
            .events
            .kept()
            .into_iter()
            .map(|(event, ..)| event)
            .filter(|event| matches!(event, Event::Reloaded | Event::ReloadFailed))
            .collect();
        assert_eq!(events, [Event::ReloadFailed, Event::Reloaded]);
    }
}

#[test]
fn alerts_carry_no_member_content_token_or_address() {
    let config = config(&format!(
        r#"{{"destinations": [{}, {}]}}"#,
        r#"{"name": "slack", "type": "slack", "url": "https://hooks.example.com/services/secret-path", "events": ["*"]}"#,
        r#"{"name": "hook", "type": "webhook", "url": "https://alerts.example.com/in", "events": ["*"], "secret_file": "hook.secret"}"#
    ));
    let mut database = database();
    let mut watch = Watch::default();
    // Details that could carry private values reach the watch; none of them may reach an alert.
    let detail = Detail {
        mac: Some("studio".into()),
        label: Some("Studio Mac".into()),
        booking: Some("MARK-booking".into()),
        device: Some("device-1".into()),
        actor: Some("MARK-member@example.com".into()),
        reason: Some("MARK-reason".into()),
        number: Some(2),
        ..Detail::default()
    };
    // Only an expired token is reported, so that event needs its real reason.
    let refused = detail.clone().reason("token-expired");
    watch.event(Event::Refused, 1, &refused);
    for event in [
        Event::DeviceQuarantined,
        Event::DiskPressure,
        Event::DeviceAbsent,
    ] {
        watch.event(event, 1, &detail);
    }
    round(
        &mut watch,
        &mut database,
        &config,
        &mut Budget::default(),
        10,
        &enrolled(&["studio"]),
    );
    let sent = queued(&database);
    assert_eq!(sent.len(), 8);
    let text = serde_json::to_string(&sent).unwrap();
    for private in [
        "MARK",
        "example.com/services",
        "signing-secret",
        "192.0.2",
        "@",
    ] {
        assert!(!text.contains(private), "{private} in {text}");
    }
}

/// A destination on loopback that records each request and answers with `status`, or never
/// answers when `status` is 0.
async fn destination(status: u16) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let log = log.clone();
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buffer = [0u8; 4096];
                loop {
                    let Ok(read) = socket.read(&mut buffer).await else {
                        return;
                    };
                    if read == 0 {
                        return;
                    }
                    request.extend_from_slice(&buffer[..read]);
                    let text = String::from_utf8_lossy(&request).to_string();
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let length = head
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length: ")
                                    .map(|n| n.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if body.len() >= length {
                            log.lock().unwrap().push(text.clone());
                            break;
                        }
                    }
                }
                if status == 0 {
                    tokio::time::sleep(Duration::from_secs(3600)).await;
                    return;
                }
                let answer = format!(
                    "HTTP/1.1 {status} X\r\nlocation: https://elsewhere.example.com/\r\ncontent-length: 0\r\n\r\n"
                );
                let _ = socket.write_all(answer.as_bytes()).await;
            });
        }
    });
    (address, seen)
}

/// Resolves every host to `resolved` and connects to the fake at `fake` over plain TCP.
struct Fake {
    resolved: SocketAddr,
    fake: SocketAddr,
}

impl Network for Fake {
    fn resolve<'a>(&'a self, _host: &'a str) -> delivery::Pending<'a, Vec<SocketAddr>> {
        let resolved = self.resolved;
        Box::pin(async move { Ok(vec![resolved]) })
    }

    fn connect<'a>(
        &'a self,
        _host: &'a str,
        _addresses: Vec<SocketAddr>,
    ) -> delivery::Pending<'a, Box<dyn Stream>> {
        let fake = self.fake;
        Box::pin(async move {
            Ok(Box::new(tokio::net::TcpStream::connect(fake).await?) as Box<dyn Stream>)
        })
    }
}

fn public_address() -> SocketAddr {
    // Not a documentation range the hub refuses: an address outside every private block.
    "8.8.8.8:443".parse().unwrap()
}

#[tokio::test]
async fn a_webhook_is_signed_and_a_server_error_is_retried() {
    let config = config(HOOK);
    let (fake, seen) = destination(200).await;
    let network = Fake {
        resolved: public_address(),
        fake,
    };
    let hook = &config.destinations[0];
    let sent = delivery::send(
        &network,
        hook,
        "alert-1-0",
        br#"{"event":"alert.test"}"#,
        1_700_000_000,
    )
    .await;
    assert_eq!(sent, Sent::Delivered);
    let request = seen.lock().unwrap()[0].to_ascii_lowercase();
    let signature = crate::webhooks::signature(
        b"signing-secret",
        1_700_000_000,
        br#"{"event":"alert.test"}"#,
    );
    assert!(request.starts_with("post /in http/1.1"), "{request}");
    assert!(
        request.contains(&format!("x-tether-signature: {signature}")),
        "{request}"
    );
    assert!(
        request.contains("x-tether-delivery: alert-1-0"),
        "{request}"
    );
    assert!(
        request.contains("x-tether-timestamp: 1700000000"),
        "{request}"
    );

    let (failing, _) = destination(503).await;
    let network = Fake {
        resolved: public_address(),
        fake: failing,
    };
    assert_eq!(
        delivery::send(&network, hook, "x", b"{}", 1).await,
        Sent::Retry
    );
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let config = config(HOOK);
    let (fake, seen) = destination(302).await;
    let network = Fake {
        resolved: public_address(),
        fake,
    };
    let sent = delivery::send(&network, &config.destinations[0], "x", b"{}", 1).await;
    assert_eq!(sent, Sent::Rejected);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_private_address_needs_the_opt_in() {
    let (fake, seen) = destination(200).await;
    let network = Fake {
        resolved: fake,
        fake,
    };
    let refused = config(HOOK);
    assert_eq!(
        delivery::send(&network, &refused.destinations[0], "x", b"{}", 1).await,
        Sent::Private
    );
    assert!(seen.lock().unwrap().is_empty());
    let allowed = config(&HOOK.replace(r#""secret_file""#, r#""private": true, "secret_file""#));
    assert_eq!(
        delivery::send(&network, &allowed.destinations[0], "x", b"{}", 1).await,
        Sent::Delivered
    );
}

#[tokio::test(start_paused = true)]
async fn a_destination_that_never_answers_times_out() {
    let config = config(HOOK);
    let (fake, _) = destination(0).await;
    let network = Fake {
        resolved: public_address(),
        fake,
    };
    let sent = delivery::send(&network, &config.destinations[0], "x", b"{}", 1).await;
    assert_eq!(sent, Sent::Retry);
}

fn shared(folder: &Path) -> Arc<Shared> {
    Arc::new(
        Shared::new(
            StateDir::open(folder).unwrap(),
            History::open(folder, crate::fleet::now()).unwrap(),
            OriginPolicy::new(None),
            HashSet::new(),
            None,
            crate::fleet::FleetRules::default(),
        )
        .unwrap(),
    )
}

fn enqueue_one(shared: &Shared, config: &Config, destination: &str) {
    let destination = config.named(destination).unwrap();
    let subject = Subject::mac("studio", Some("Studio Mac"));
    let message = Message::Raised(Kind::MacRefused, &subject, None);
    super::enqueue(
        &shared.history.database(),
        destination,
        &message,
        crate::fleet::now(),
        None,
    )
    .unwrap();
}

/// Connects each host to its own fake on loopback.
struct Routed(std::collections::HashMap<&'static str, SocketAddr>);

impl Network for Routed {
    fn resolve<'a>(&'a self, _host: &'a str) -> delivery::Pending<'a, Vec<SocketAddr>> {
        Box::pin(async move { Ok(vec![public_address()]) })
    }

    fn connect<'a>(
        &'a self,
        host: &'a str,
        _addresses: Vec<SocketAddr>,
    ) -> delivery::Pending<'a, Box<dyn Stream>> {
        let fake = self.0[host];
        Box::pin(async move {
            Ok(Box::new(tokio::net::TcpStream::connect(fake).await?) as Box<dyn Stream>)
        })
    }
}

async fn until(what: &str, check: impl Fn() -> bool) {
    for _ in 0..200 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{what}");
}

const TWO: &str = r#"{"destinations": [
    {"name": "dead", "type": "webhook", "url": "https://dead.example.com/in", "events": ["*"]},
    {"name": "hook", "type": "webhook", "url": "https://alerts.example.com/in", "events": ["*"], "secret_file": "hook.secret"}
]}"#;

#[tokio::test]
async fn a_dead_destination_holds_up_no_other_and_every_attempt_has_one_delivery_id() {
    let folder = tempfile::tempdir().unwrap();
    let shared = shared(folder.path());
    let (dead, stuck) = destination(0).await;
    let (alive, seen) = destination(200).await;
    let network: Arc<dyn Network> = Arc::new(Routed(
        [("dead.example.com", dead), ("alerts.example.com", alive)].into(),
    ));
    let config = super::tests::config(TWO);
    // The dead destination's message is first in the queue.
    enqueue_one(&shared, &config, "dead");
    enqueue_one(&shared, &config, "hook");
    let (_wake, woken) = tokio::sync::watch::channel(1u64);
    let task = tokio::spawn(delivery::run(
        shared.clone(),
        Arc::new(RwLock::new(config)),
        network,
        woken,
    ));
    until("the dead destination got its message", || {
        !stuck.lock().unwrap().is_empty()
    })
    .await;
    until("the other destination got its message", || {
        !seen.lock().unwrap().is_empty()
    })
    .await;
    // The id in the header is the one in the body and in the queue.
    let request = seen.lock().unwrap()[0].clone();
    let (head, body) = request.split_once("\r\n\r\n").unwrap();
    let body: Value = serde_json::from_str(body).unwrap();
    let id = body["delivery"].as_str().unwrap().to_owned();
    assert!(
        head.to_ascii_lowercase()
            .contains(&format!("x-tether-delivery: {id}")),
        "{head}"
    );
    let stored: String = shared
        .history
        .database()
        .query_row(
            "SELECT delivery FROM alert_deliveries WHERE destination='dead'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let dead_request = stuck.lock().unwrap()[0].to_ascii_lowercase();
    assert!(
        dead_request.contains(&format!("x-tether-delivery: {stored}")),
        "{dead_request}"
    );
    shared.shutdown.cancel();
    task.await.unwrap();
}

#[tokio::test]
async fn a_retried_message_keeps_its_delivery_id() {
    let folder = tempfile::tempdir().unwrap();
    let shared = shared(folder.path());
    let config = super::tests::config(HOOK);
    enqueue_one(&shared, &config, "hook");
    let mut database = shared.history.database();
    let now = crate::fleet::now();
    let (_, first) = delivery::claim(&mut database, "hook", now).unwrap();
    let (_, second) = delivery::claim(&mut database, "hook", now + 20).unwrap();
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(first.delivery, second.delivery);
    assert_eq!(second.attempts, 1);
}

#[tokio::test]
async fn history_failing_is_sent_from_memory_past_the_queue() {
    let folder = tempfile::tempdir().unwrap();
    let shared = shared(folder.path());
    let (fake, seen) = destination(200).await;
    let network: Arc<dyn Network> = Arc::new(Fake {
        resolved: public_address(),
        fake,
    });
    let config = super::tests::config(HOOK);
    // The queue's table is gone, as in a database that fails.
    shared
        .history
        .database()
        .execute("DROP TABLE alert_deliveries", [])
        .unwrap();
    super::history_failing(&shared, &config, &network, &mut Budget::default());
    until("the alert arrived", || !seen.lock().unwrap().is_empty()).await;
    assert!(seen.lock().unwrap()[0].contains(r#""alert":"history.failing""#));
    shared.shutdown.cancel();
}

#[tokio::test]
async fn giving_up_records_alert_failed_with_the_destination_name() {
    let folder = tempfile::tempdir().unwrap();
    let shared = shared(folder.path());
    let (fake, _) = destination(400).await;
    let network: Arc<dyn Network> = Arc::new(Fake {
        resolved: public_address(),
        fake,
    });
    let config = Arc::new(RwLock::new(super::tests::config(HOOK)));
    enqueue_one(&shared, &config.read().unwrap(), "hook");
    let (_wake, woken) = tokio::sync::watch::channel(1u64);
    let task = tokio::spawn(delivery::run(shared.clone(), config, network, woken));
    let mut failed = None;
    for _ in 0..100 {
        failed = shared
            .notices
            .events
            .kept()
            .into_iter()
            .find(|(event, ..)| *event == Event::AlertFailed);
        if failed.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (_, _, detail) = failed.expect("alert.failed was recorded");
    assert_eq!(detail.label.as_deref(), Some("hook"));
    assert_eq!(detail.reason.as_deref(), Some("rejected"));
    let left: i64 = shared
        .history
        .database()
        .query_row("SELECT COUNT(*) FROM alert_deliveries", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(left, 0);
    shared.shutdown.cancel();
    task.await.unwrap();
}

#[tokio::test]
async fn a_dead_destination_holds_up_neither_the_database_nor_the_shutdown() {
    let folder = tempfile::tempdir().unwrap();
    let shared = shared(folder.path());
    let (fake, seen) = destination(0).await;
    let network: Arc<dyn Network> = Arc::new(Fake {
        resolved: public_address(),
        fake,
    });
    let config = Arc::new(RwLock::new(super::tests::config(HOOK)));
    enqueue_one(&shared, &config.read().unwrap(), "hook");
    let (_wake, woken) = tokio::sync::watch::channel(1u64);
    let task = tokio::spawn(delivery::run(shared.clone(), config, network, woken));
    // Wait until the message is on its way and the destination sits on it.
    for _ in 0..100 {
        if !seen.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(seen.lock().unwrap().len(), 1);
    // What a booking, a release or a cleanup needs is free at once.
    let started = std::time::Instant::now();
    drop(shared.history.database());
    shared.notices.events.record(Event::BookingReleased, None);
    assert!(started.elapsed() < Duration::from_millis(100));
    // And the hub stops without waiting for the destination.
    let started = std::time::Instant::now();
    shared.shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[tokio::test]
async fn the_commands_show_hosts_never_urls() {
    use crate::command::{AlertsOperation, Command};
    assert_eq!(
        Command::parse(&["alerts", "test", "pager"]),
        Some(Command::Alerts(AlertsOperation::Test("pager".into())))
    );
    let folder = tempfile::tempdir().unwrap();
    let mut out = Vec::new();
    command(&AlertsOperation::List, folder.path(), &mut out)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&out).starts_with("No alert destinations."));
    write(folder.path(), CONFIG, SLACK, 0o600);
    let mut out = Vec::new();
    command(&AlertsOperation::Check, folder.path(), &mut out)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out),
        "alerts.json is valid: 1 destination.\n"
    );
    let mut out = Vec::new();
    command(&AlertsOperation::List, folder.path(), &mut out)
        .await
        .unwrap();
    let listed = String::from_utf8_lossy(&out).to_string();
    assert!(
        listed.starts_with("ops-slack\tslack\thooks.example.com\tmac.offline,"),
        "{listed}"
    );
    assert!(!listed.contains("secret-path"), "{listed}");
    let missing = command(
        &AlertsOperation::Test("pager".into()),
        folder.path(),
        &mut Vec::new(),
    )
    .await;
    assert!(missing.unwrap_err().contains("no destination named"));
    write(folder.path(), CONFIG, SLACK, 0o644);
    assert!(
        command(&AlertsOperation::Check, folder.path(), &mut Vec::new())
            .await
            .is_err()
    );
}

// The rounds below run the way the hub runs them: a real fleet with an enrolled Mac that
// connects and disconnects through the hub, events from the journal, and `Rounds::round`.

/// A hub whose fleet has one Mac, "Studio Mac", and the record it connects with.
fn hub_with_studio(folder: &Path) -> (Arc<Shared>, crate::store::HostRecord) {
    let (record, _token) =
        crate::admin::add_host(&StateDir::open(folder).unwrap(), "Studio Mac").unwrap();
    (shared(folder), record)
}

/// The same hub started again on the same state folder.
fn restarted(folder: &Path) -> Arc<Shared> {
    shared(folder)
}

/// Connects `record` the way a Mac's link does; returns the connection and its queue, which
/// must be kept for as long as the Mac stays.
fn attach(shared: &Shared, record: &crate::store::HostRecord) -> (u64, Queue) {
    let (sender, receiver) = tokio::sync::mpsc::channel(8);
    let connection = shared
        .connect_host(
            record,
            sender,
            "test".into(),
            crate::fleet::HostFeatures::default(),
            tokio_util::sync::CancellationToken::new(),
            Default::default(),
        )
        .expect("the Mac may connect");
    (connection, receiver)
}

/// A memory or disk report from `record`, as the hub records it.
fn report(
    shared: &Shared,
    record: &crate::store::HostRecord,
    event: Event,
    level: &str,
    gib: Option<i64>,
) {
    let mut detail = Detail::mac(&record.id, Some(&record.name));
    detail.reason = Some(level.to_owned());
    detail.number = gib;
    shared.notices.events.record_detail(event, None, detail);
}

fn stored(shared: &Shared) -> Vec<String> {
    let database = shared.history.database();
    let mut query = database
        .prepare("SELECT kind FROM alert_state ORDER BY kind")
        .unwrap();
    query
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn cleared(shared: &Shared) -> usize {
    queued(&shared.history.database())
        .iter()
        .filter(|body| body["event"] == "alert.cleared")
        .count()
}

/// A hub that raised `mac.offline` for Studio Mac and stopped: returns the folder's hub
/// started again, with a round that has not run yet, and the Mac's record.
async fn offline_then_restarted(
    folder: &Path,
    config: &Config,
) -> (Arc<Shared>, Rounds, crate::store::HostRecord) {
    let (first, record) = hub_with_studio(folder);
    let network = super::tests::network();
    let (connection, _queue) = attach(&first, &record);
    first.disconnect_host(&record.id, connection);
    let now = crate::fleet::now();
    let mut rounds = Rounds::new(now - 1000);
    rounds
        .round(&first, config, &network, None, now + OFFLINE_AFTER + 1)
        .await
        .unwrap();
    assert_eq!(alerts(&first.history.database(), "mac.offline").len(), 1);
    assert_eq!(stored(&first), ["mac.offline"]);
    drop(first);
    (restarted(folder), Rounds::new(crate::fleet::now()), record)
}

fn network() -> Arc<dyn Network> {
    Arc::new(Routed(std::collections::HashMap::new()))
}

#[tokio::test]
async fn after_a_restart_a_mac_still_away_keeps_its_alert_and_is_not_announced_back() {
    let folder = tempfile::tempdir().unwrap();
    let config = config(HOOK);
    let (hub, mut rounds, _) = offline_then_restarted(folder.path(), &config).await;
    let now = crate::fleet::now();
    for later in [1, 10, 60] {
        rounds
            .round(&hub, &config, &network(), None, now + later)
            .await
            .unwrap();
    }
    assert_eq!(cleared(&hub), 0);
    assert_eq!(stored(&hub), ["mac.offline"]);
}

#[tokio::test]
async fn after_a_restart_a_mac_that_is_back_is_announced_once() {
    let folder = tempfile::tempdir().unwrap();
    let config = config(HOOK);
    let (hub, mut rounds, record) = offline_then_restarted(folder.path(), &config).await;
    let (_connection, _queue) = attach(&hub, &record);
    let now = crate::fleet::now();
    for later in [1, 10] {
        rounds
            .round(&hub, &config, &network(), None, now + later)
            .await
            .unwrap();
    }
    assert_eq!(cleared(&hub), 1);
    assert!(stored(&hub).is_empty());
}

#[tokio::test]
async fn removing_an_offline_mac_ends_its_alert_without_saying_it_is_back() {
    let folder = tempfile::tempdir().unwrap();
    let config = config(HOOK);
    let (hub, mut rounds, record) = offline_then_restarted(folder.path(), &config).await;
    crate::admin::remove_host(&StateDir::open(folder.path()).unwrap(), &record.name).unwrap();
    hub.refresh();
    rounds
        .round(&hub, &config, &network(), None, crate::fleet::now() + 1)
        .await
        .unwrap();
    assert_eq!(cleared(&hub), 0);
    assert!(stored(&hub).is_empty());
}

#[tokio::test]
async fn a_refused_mac_is_reported_only_when_its_token_expired() {
    let folder = tempfile::tempdir().unwrap();
    let config = config(HOOK);
    let (hub, record) = hub_with_studio(folder.path());
    let mut rounds = Rounds::new(crate::fleet::now());
    let refused = |reason: &str| {
        let mut detail = Detail::mac(&record.id, Some(&record.name));
        detail.reason = Some(reason.to_owned());
        hub.notices
            .events
            .record_detail(Event::Refused, None, detail);
    };
    refused("removed");
    rounds
        .round(&hub, &config, &network(), None, crate::fleet::now())
        .await
        .unwrap();
    assert!(alerts(&hub.history.database(), "mac.refused").is_empty());
    refused("token-expired");
    rounds
        .round(&hub, &config, &network(), None, crate::fleet::now())
        .await
        .unwrap();
    assert_eq!(alerts(&hub.history.database(), "mac.refused").len(), 1);
}

#[tokio::test]
async fn refused_bookings_and_another_macs_reports_do_not_hide_an_alert() {
    let folder = tempfile::tempdir().unwrap();
    let config = config(HOOK);
    let (hub, record) = hub_with_studio(folder.path());
    let mut rounds = Rounds::new(crate::fleet::now());
    let journal = &hub.notices.events;
    let studio = || Detail::mac(&record.id, Some(&record.name));
    journal.record_detail(Event::DeviceQuarantined, None, studio().device("device-1"));
    // More than the events in memory, all before the alerts look the next time.
    for n in 0..600 {
        journal.record_detail(Event::BookingRejected, None, studio().number(n));
        let other = Detail::mac("other", Some("Other Mac")).number(n);
        journal.record_detail(Event::DiskPressure, None, other);
    }
    rounds
        .round(&hub, &config, &network(), None, crate::fleet::now())
        .await
        .unwrap();
    let sent = alerts(&hub.history.database(), "cleanup.unconfirmed");
    assert_eq!(sent.len(), 1, "{sent:?}");
}

type Queue = tokio::sync::mpsc::Receiver<tether_hub_link::protocol::HubMessage>;

/// A hub, started long enough ago that low disk is not kept for its start, that sent
/// `memory.pressure` and `disk.low` for Studio Mac, which is still connected.
async fn pressing(
    folder: &Path,
    config: &Config,
) -> (
    Arc<Shared>,
    Rounds,
    crate::store::HostRecord,
    i64,
    (u64, Queue),
) {
    let (hub, record) = hub_with_studio(folder);
    let now = crate::fleet::now();
    let mut rounds = Rounds::new(now - 2 * DISK_STALE);
    let link = attach(&hub, &record);
    report(&hub, &record, Event::MemoryPressure, "warning", None);
    report(&hub, &record, Event::DiskPressure, "low", Some(3));
    let raised = now + PRESSURE_FOR + 1;
    rounds
        .round(&hub, config, &network(), None, raised)
        .await
        .unwrap();
    assert_eq!(stored(&hub), ["disk.low", "memory.pressure"]);
    (hub, rounds, record, raised, link)
}

#[tokio::test]
async fn a_disconnect_keeps_the_memory_and_disk_alerts_that_were_sent() {
    let folder = tempfile::tempdir().unwrap();
    let config = config(HOOK);
    let (hub, mut rounds, record, raised, (connection, _queue)) =
        pressing(folder.path(), &config).await;
    hub.disconnect_host(&record.id, connection);
    assert!(hub.connected_hosts().is_empty());
    rounds
        .round(&hub, &config, &network(), None, raised + 5)
        .await
        .unwrap();
    // By the round's clock the Mac has also been away for over two minutes.
    assert_eq!(stored(&hub), ["disk.low", "mac.offline", "memory.pressure"]);
    // Back, still under pressure: the five minutes start again and nothing is sent twice.
    let (_connection, _queue) = attach(&hub, &record);
    report(&hub, &record, Event::MemoryPressure, "warning", None);
    rounds
        .round(&hub, &config, &network(), None, raised + 10)
        .await
        .unwrap();
    assert_eq!(stored(&hub), ["disk.low", "memory.pressure"]);
    assert_eq!(alerts(&hub.history.database(), "memory.pressure").len(), 1);
    // A report of normal ends it.
    report(&hub, &record, Event::MemoryPressure, "normal", None);
    rounds
        .round(&hub, &config, &network(), None, raised + 15)
        .await
        .unwrap();
    assert_eq!(stored(&hub), ["disk.low"]);
}

#[tokio::test]
async fn after_a_restart_memory_and_disk_alerts_stay_until_they_are_known_to_be_over() {
    let folder = tempfile::tempdir().unwrap();
    let config = config(HOOK);
    let (hub, _, record, _, _) = pressing(folder.path(), &config).await;
    drop(hub);
    let hub = restarted(folder.path());
    let started = crate::fleet::now();
    let mut rounds = Rounds::new(started);
    let (_connection, _queue) = attach(&hub, &record);
    // Connected again but no level reported yet, and the disk not reported for a while.
    rounds
        .round(&hub, &config, &network(), None, started + 10)
        .await
        .unwrap();
    assert_eq!(stored(&hub), ["disk.low", "memory.pressure"]);
    report(&hub, &record, Event::MemoryPressure, "normal", None);
    rounds
        .round(&hub, &config, &network(), None, started + 20)
        .await
        .unwrap();
    assert_eq!(stored(&hub), ["disk.low"]);
    // No disk report for fifteen minutes from the start: over.
    rounds
        .round(&hub, &config, &network(), None, started + DISK_STALE)
        .await
        .unwrap();
    assert_eq!(stored(&hub), ["disk.low"]);
    rounds
        .round(&hub, &config, &network(), None, started + DISK_STALE + 1)
        .await
        .unwrap();
    assert!(stored(&hub).is_empty());
    assert_eq!(cleared(&hub), 0);
}

#[tokio::test]
async fn removing_a_mac_ends_its_memory_and_disk_alerts() {
    let folder = tempfile::tempdir().unwrap();
    let config = config(HOOK);
    let (hub, mut rounds, record, raised, _link) = pressing(folder.path(), &config).await;
    crate::admin::remove_host(&StateDir::open(folder.path()).unwrap(), &record.name).unwrap();
    hub.refresh();
    rounds
        .round(&hub, &config, &network(), None, raised + 5)
        .await
        .unwrap();
    assert!(stored(&hub).is_empty());
}

#[tokio::test]
async fn a_round_the_database_refused_leaves_the_hours_count_as_it_was() {
    let folder = tempfile::tempdir().unwrap();
    let config = config(HOOK);
    let (hub, record) = hub_with_studio(folder.path());
    let mut rounds = Rounds::new(crate::fleet::now());
    // A second Mac: the first one's refusal is not said again within a day.
    let (other, _token) =
        crate::admin::add_host(&StateDir::open(folder.path()).unwrap(), "Desk Mac").unwrap();
    hub.refresh();
    let expired = |record: &crate::store::HostRecord| {
        let mut detail = Detail::mac(&record.id, Some(&record.name));
        detail.reason = Some("token-expired".into());
        hub.notices
            .events
            .record_detail(Event::Refused, None, detail);
    };
    let now = crate::fleet::now();
    expired(&record);
    assert_eq!(
        rounds.round(&hub, &config, &network(), None, now).await,
        Some(1)
    );
    assert_eq!(rounds.budget.sent["hook"], 1);
    hub.history
        .database()
        .execute("DROP TABLE alert_deliveries", [])
        .unwrap();
    // A new hour, with an alert to send: neither the hour nor the count may move.
    expired(&other);
    let next_hour = (now.div_euclid(3600) + 1) * 3600;
    assert_eq!(
        rounds
            .round(&hub, &config, &network(), None, next_hour)
            .await,
        None
    );
    assert_eq!(rounds.budget.hour, now.div_euclid(3600));
    assert_eq!(rounds.budget.sent["hook"], 1);
    assert!(rounds.unqueued);
}

#[tokio::test]
async fn a_hub_without_alerts_json_touches_no_alert_table() {
    let folder = tempfile::tempdir().unwrap();
    let (hub, record) = hub_with_studio(folder.path());
    let mut rounds = Rounds::new(crate::fleet::now());
    let (connection, _queue) = attach(&hub, &record);
    // The first round records that the Mac's connection is an ordinary one.
    rounds
        .round(
            &hub,
            &Config::default(),
            &network(),
            None,
            crate::fleet::now(),
        )
        .await
        .unwrap();
    // From then on, with the alert tables gone, a round that touched them would fail.
    hub.history
        .database()
        .execute_batch("DROP TABLE alert_deliveries; DROP TABLE alert_state;")
        .unwrap();
    report(&hub, &record, Event::MemoryPressure, "critical", None);
    let now = crate::fleet::now();
    for later in [5, PRESSURE_FOR + 5, REPEAT_AFTER] {
        let queued = rounds
            .round(&hub, &Config::default(), &network(), None, now + later)
            .await;
        assert_eq!(queued, Some(0));
    }
    hub.disconnect_host(&record.id, connection);
}

#[test]
fn stored_alerts_are_pruned_once_an_hour() {
    let config = config(HOOK);
    let mut database = database();
    let mut budget = Budget::default();
    let mut watch = Watch::default();
    let hour = START / 3600 * 3600;
    budget.roll(hour);
    database
        .execute(
            "INSERT INTO alert_state(kind,subject,raised_at,last_sent) VALUES('mac.refused','old',?1,?1)",
            [hour - 3 * REPEAT_AFTER],
        )
        .unwrap();
    let count = |database: &Connection| -> i64 {
        database
            .query_row("SELECT COUNT(*) FROM alert_state", [], |row| row.get(0))
            .unwrap()
    };
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        hour + 10,
        &Live::default(),
    );
    assert_eq!(count(&database), 1);
    round(
        &mut watch,
        &mut database,
        &config,
        &mut budget,
        hour + 3600,
        &Live::default(),
    );
    assert_eq!(count(&database), 0);
}

#[tokio::test]
async fn a_sender_wakes_for_a_new_message_and_queued_alerts_of_removed_destinations_go_after_a_load()
 {
    let folder = tempfile::tempdir().unwrap();
    let shared = shared(folder.path());
    let (fake, seen) = destination(200).await;
    let network: Arc<dyn Network> = Arc::new(Fake {
        resolved: public_address(),
        fake,
    });
    let two = super::tests::config(TWO);
    // A message for a destination the file will no longer name.
    enqueue_one(&shared, &two, "dead");
    let config = Arc::new(RwLock::new(Config::default()));
    let (wake, woken) = tokio::sync::watch::channel(0u64);
    let task = tokio::spawn(delivery::run(
        shared.clone(),
        config.clone(),
        network,
        woken,
    ));
    let left = |name: &str| -> i64 {
        shared
            .history
            .database()
            .query_row(
                "SELECT COUNT(*) FROM alert_deliveries WHERE destination=?1",
                [name],
                |row| row.get(0),
            )
            .unwrap()
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    // Nothing loaded yet: nothing is dropped.
    assert_eq!(left("dead"), 1);
    *config.write().unwrap() = super::tests::config(HOOK);
    wake.send_modify(|count| *count += 1);
    until("the removed destination's message was dropped", || {
        left("dead") == 0
    })
    .await;
    // The sender is resting now; a message queued and announced goes at once, long before
    // the sender would look by itself.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let hook = super::tests::config(HOOK);
    enqueue_one(&shared, &hook, "hook");
    wake.send_modify(|count| *count += 1);
    until("the new message was sent", || {
        !seen.lock().unwrap().is_empty()
    })
    .await;
    shared.shutdown.cancel();
    task.await.unwrap();
}

/// `hub.json` with an administrator whose Mac token is `record`'s and ends at `expires`.
fn give_token_an_end(folder: &Path, record: &crate::store::HostRecord, expires: i64) {
    let file = folder.join("hub.json");
    let mut fleet: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    fleet["team"] = json!({"people": [{
        "id": "member-1", "key": "key-1", "name": "Alex", "email": "alex@example.com",
        "role": "admin", "joined": 1,
        "password": {"salt": "", "digest": "", "iterations": 1},
        "tokens": [{"id": "token-1", "name": record.name, "created": 1,
                    "hash": record.token_hash, "host": record.id, "write": false,
                    "expires": expires}],
    }], "links": [], "workspace": ""});
    // Replace the file as the hub does. Both expiry values can have the same length and
    // two writes can fall within a single tick of the file system clock.
    let next = folder.join("hub.next");
    std::fs::write(&next, serde_json::to_vec(&fleet).unwrap()).unwrap();
    std::fs::rename(next, file).unwrap();
}

/// The token of a Mac that is away ends: its offline alert goes without a word, and what it last
/// said about its disk raises nothing more.
#[tokio::test]
async fn a_mac_whose_token_ended_while_away_is_no_longer_watched() {
    let folder = tempfile::tempdir().unwrap();
    let config = config(HOOK);
    let (hub, record) = hub_with_studio(folder.path());
    let now = crate::fleet::now();
    let mut rounds = Rounds::new(now - 2 * DISK_STALE);
    give_token_an_end(folder.path(), &record, now + 3600);
    hub.refresh();
    assert_eq!(hub.enrolled_hosts().len(), 1);
    let (connection, _queue) = attach(&hub, &record);
    hub.disconnect_host(&record.id, connection);
    rounds
        .round(&hub, &config, &network(), None, now + OFFLINE_AFTER + 1)
        .await
        .unwrap();
    assert_eq!(stored(&hub), ["mac.offline"]);

    // The Mac's last reports were still on their way when the token ended.
    report(&hub, &record, Event::DiskPressure, "low", Some(3));
    report(&hub, &record, Event::MemoryPressure, "critical", None);
    give_token_an_end(folder.path(), &record, now - 10);
    hub.refresh();
    assert!(hub.enrolled_hosts().is_empty());
    for later in [5, PRESSURE_FOR + 5] {
        rounds
            .round(&hub, &config, &network(), None, now + OFFLINE_AFTER + later)
            .await
            .unwrap();
    }
    assert!(stored(&hub).is_empty());
    assert_eq!(cleared(&hub), 0);
    for kind in ["disk.low", "memory.pressure"] {
        assert!(alerts(&hub.history.database(), kind).is_empty(), "{kind}");
    }
}

/// Moving a `hub.json` that cannot be read away and the one in force back changes nothing the
/// hub would load, and still ends the alert.
#[tokio::test]
async fn settings_refused_ends_when_the_file_in_force_is_put_back() {
    let folder = tempfile::tempdir().unwrap();
    let config = config(HOOK);
    let (hub, _record) = hub_with_studio(folder.path());
    let mut rounds = Rounds::new(crate::fleet::now());
    let (file, aside) = (
        folder.path().join("hub.json"),
        folder.path().join("hub.json.aside"),
    );
    std::fs::rename(&file, &aside).unwrap();
    std::fs::write(&file, "{").unwrap();
    hub.refresh();
    let now = crate::fleet::now();
    rounds
        .round(&hub, &config, &network(), None, now)
        .await
        .unwrap();
    assert_eq!(stored(&hub), ["settings.refused"]);
    std::fs::rename(&aside, &file).unwrap();
    hub.refresh();
    hub.refresh();
    rounds
        .round(&hub, &config, &network(), None, now + 5)
        .await
        .unwrap();
    assert!(stored(&hub).is_empty());
    assert_eq!(alerts(&hub.history.database(), "settings.refused").len(), 1);
}
