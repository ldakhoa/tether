//! Tests of the event history, the usage figures and the writer that keeps them.

use std::collections::HashSet;

use rusqlite::Connection;

use super::bookings::{Ending, Facts, Requested};
use super::usage::{self, Grant, GroupBy};
use super::{LogLevel, Settings, events};
use crate::fleet::Shared;
use crate::history::{History, MIGRATIONS, migrate};
use crate::journal::{
    CSV_HEADER, Detail, EXPIRED_CURSOR, Event, FOREIGN_CURSOR, Journal, Options, QUEUE_LIMIT,
    Record, csv_line,
};
use crate::origin::OriginPolicy;
use crate::store::StateDir;

fn database() -> Connection {
    let mut database = Connection::open_in_memory().unwrap();
    migrate(&mut database).unwrap();
    database
}

fn record(at: i64, event: Event, detail: Detail) -> Record {
    Record {
        at,
        event,
        connection: None,
        detail,
        repeated: 0,
        origin: None,
    }
}

fn stream(database: &Connection) -> String {
    database
        .query_row("SELECT stream FROM ops_stream", [], |row| row.get(0))
        .unwrap()
}

fn options(after: Option<String>) -> Options {
    Options::parse(Some("2"), None, after.as_deref(), false).unwrap()
}

#[test]
fn journal_collapses_repeats_within_a_minute_into_one_row() {
    let journal = Journal::default();
    for _ in 0..5 {
        journal.record_detail(
            Event::Refused,
            None,
            Detail::mac("mac-1", None).reason("removed"),
        );
    }
    journal.record_detail(
        Event::Refused,
        None,
        Detail::mac("mac-2", None).reason("removed"),
    );
    // Before the minute is over only the first of each is written.
    let now = crate::fleet::now();
    let first = journal.take(Some(now));
    assert_eq!(first.len(), 2, "{first:?}");
    assert!(first.iter().all(|record| record.repeated == 0));
    // Once it is over, one row says how many more times it happened.
    let summary = journal.take(Some(now + super::super::journal::COLLAPSE_SECONDS));
    assert_eq!(summary.len(), 1, "{summary:?}");
    assert_eq!(summary[0].repeated, 4);
    assert_eq!(summary[0].detail.mac.as_deref(), Some("mac-1"));
    // As the hub stops, nothing is held back.
    journal.record_detail(
        Event::Refused,
        None,
        Detail::mac("mac-1", None).reason("removed"),
    );
    journal.record_detail(
        Event::Refused,
        None,
        Detail::mac("mac-1", None).reason("removed"),
    );
    let last = journal.take(None);
    assert_eq!(last.iter().map(|r| r.repeated).collect::<Vec<_>>(), [0, 1]);
}

#[test]
fn journal_queue_is_bounded_and_counts_what_did_not_fit() {
    let journal = Journal::default();
    for n in 0..QUEUE_LIMIT as i64 + 10 {
        journal.record_detail(Event::Connected, None, Detail::default().number(n));
    }
    let records = journal.take(Some(crate::fleet::now()));
    assert_eq!(records.len(), QUEUE_LIMIT + 1);
    let dropped = records.last().unwrap();
    assert_eq!(dropped.event, Event::Dropped);
    assert_eq!(dropped.detail.number, Some(10));
    // What could not be written goes back ahead of newer events, within the bound.
    journal.record_detail(Event::Stopping, None, Detail::default());
    journal.restore(records);
    let again = journal.take(Some(crate::fleet::now()));
    assert_eq!(again.len(), QUEUE_LIMIT + 1);
    assert_eq!(again[0].detail.number, Some(0));
    assert_eq!(again.last().unwrap().event, Event::Dropped);
    assert_eq!(again.last().unwrap().detail.number, Some(11));
}

#[test]
fn events_page_by_cursor_and_refuse_foreign_and_expired_cursors() {
    let database = database();
    let records: Vec<Record> = (0..5)
        .map(|n| {
            record(
                1_000 + n,
                Event::Connected,
                Detail::mac("mac-1", Some("Studio")).number(n),
            )
        })
        .collect();
    events::insert(&database, &records).unwrap();
    let (page, stream_id) = events::select(&database, &options(None)).unwrap();
    assert_eq!(stream_id, stream(&database));
    assert_eq!(page.entries.len(), 2);
    assert!(page.truncated);
    assert_eq!(page.cursor, format!("{stream_id}:5"));

    let (first, _) = events::select(&database, &options(Some(format!("{stream_id}:0")))).unwrap();
    assert_eq!(
        first
            .entries
            .iter()
            .map(|e| e.sequence())
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert!(first.more);
    let (next, _) = events::select(&database, &options(Some(first.cursor.clone()))).unwrap();
    assert_eq!(
        next.entries
            .iter()
            .map(|e| e.sequence())
            .collect::<Vec<_>>(),
        [3, 4]
    );

    let foreign = format!("{}:1", "0".repeat(16));
    assert_eq!(
        events::select(&database, &options(Some(foreign))).unwrap_err(),
        events::SelectError::Cursor(FOREIGN_CURSOR)
    );
    let ahead = format!("{stream_id}:99");
    assert_eq!(
        events::select(&database, &options(Some(ahead))).unwrap_err(),
        events::SelectError::Cursor(FOREIGN_CURSOR)
    );
    // Retention by age removes the first rows; a cursor before them has expired.
    events::prune(&database, 1_003 + 86_400, 1).unwrap();
    assert_eq!(
        events::select(&database, &options(Some(format!("{stream_id}:1")))).unwrap_err(),
        events::SelectError::Cursor(EXPIRED_CURSOR)
    );
    let (rest, _) = events::select(&database, &options(Some(format!("{stream_id}:3")))).unwrap();
    assert_eq!(rest.entries[0].sequence(), 4);
}

#[test]
fn events_filter_by_event_and_by_mac_id_or_label() {
    let database = database();
    events::insert(
        &database,
        &[
            record(10, Event::Connected, Detail::mac("mac-1", Some("Studio"))),
            record(
                11,
                Event::Disconnected,
                Detail::mac("mac-1", Some("Studio")),
            ),
            record(12, Event::Connected, Detail::mac("mac-2", Some("Desk"))),
            record(13, Event::Started, Detail::default()),
        ],
    )
    .unwrap();
    let select = |event: Option<&str>, host: Option<&str>| {
        let query = Options::default().filters(event, host, false).unwrap();
        events::select(&database, &query)
            .unwrap()
            .0
            .entries
            .iter()
            .map(|entry| entry.sequence())
            .collect::<Vec<_>>()
    };
    assert_eq!(select(Some("worker.connected"), None), [1, 3]);
    assert_eq!(select(None, Some("mac-1")), [1, 2]);
    assert_eq!(select(None, Some("Desk")), [3]);
    assert_eq!(select(Some("worker.connected"), Some("Studio")), [1]);
    assert!(
        Options::default()
            .filters(Some("no.such"), None, false)
            .is_err()
    );
    assert!(
        Options::default()
            .filters(Some("unknown"), None, false)
            .is_err()
    );
}

#[test]
fn events_keep_at_most_the_row_limit() {
    let database = database();
    database
        .execute(
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < ?1)
             INSERT INTO ops_events (at, event) SELECT x, 'worker.connected' FROM n",
            [events::MAX_ROWS + 1],
        )
        .unwrap();
    events::insert(&database, &[record(0, Event::Connected, Detail::default())]).unwrap();
    let count: i64 = database
        .query_row("SELECT count(*) FROM ops_events", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, events::MAX_ROWS);
    let oldest: i64 = database
        .query_row("SELECT min(id) FROM ops_events", [], |row| row.get(0))
        .unwrap();
    assert_eq!(oldest, 3);
}

#[test]
fn the_migration_keeps_older_data_and_starts_an_empty_history() {
    let mut database = Connection::open_in_memory().unwrap();
    let previous = MIGRATIONS
        .iter()
        .position(|step| step.contains("CREATE TABLE ops_stream"))
        .unwrap();
    for migration in &MIGRATIONS[..previous] {
        database.execute_batch(migration).unwrap();
    }
    database
        .pragma_update(None, "user_version", previous as i64)
        .unwrap();
    database
        .execute_batch("INSERT INTO apps(name, created_at) VALUES('Lakeside', 10);")
        .unwrap();
    migrate(&mut database).unwrap();
    migrate(&mut database).unwrap();
    let apps: i64 = database
        .query_row("SELECT count(*) FROM apps", [], |row| row.get(0))
        .unwrap();
    assert_eq!(apps, 1);
    assert!(crate::journal::valid_stream(&stream(&database)));
    let (page, _) = events::select(&database, &Options::default()).unwrap();
    assert!(page.entries.is_empty());
    assert!(!page.truncated);
}

#[test]
fn csv_cells_cannot_become_formulas() {
    let line = csv_line(&[
        "=SUM(A1)",
        "+1",
        "-2",
        "@cmd",
        "\tx",
        "\u{1b}]0;x\u{7}\u{9b}\n",
        "a,b",
        "say \"hi\"",
        "plain",
    ]);
    assert_eq!(
        line,
        "'=SUM(A1),'+1,'-2,'@cmd,?x,?]0;x???,\"a,b\",\"say \"\"hi\"\"\",plain"
    );
    assert_eq!(csv_line(CSV_HEADER).split(',').count(), CSV_HEADER.len());
}

fn request(hash: &str, pool: &str, platform: &str) -> Requested {
    Requested {
        hash: hash.into(),
        pool: Some(pool.into()),
        platform: Some(platform.into()),
    }
}

fn grant(ended: i64, host: &str, token: &str, queue: u64, ready: u64) -> Grant {
    Grant {
        started: ended - 60,
        ended,
        facts: Facts {
            booking: format!("{ended}-booking"),
            host: host.into(),
            device: "device-1".into(),
            model: Some("iPhone 17".into()),
            platform: Some("ios".into()),
            token: Some(token.into()),
            member: Some("member-1".into()),
            ..Facts::default()
        },
        outcome: "ended",
        reason: "ended",
        ending: Ending {
            outcome: "ended",
            queue_ms: Some(queue),
            ready_ms: Some(ready),
            ..Ending::default()
        },
        held_ms: 60_000,
    }
}

/// The journal tells a hold that ran out from one that its client ended.
#[test]
fn a_hold_that_ran_out_has_an_event_of_its_own() {
    let named = |outcome, granted| {
        let (event, code) = super::bookings::end_event(outcome, granted);
        (event.name(), code)
    };
    assert_eq!(
        named("expired", true),
        ("booking.expired".into(), "lease-expired")
    );
    assert_eq!(
        named("expired", false),
        ("booking.expired".into(), "queue-expired")
    );
    for outcome in ["ended", "cancelled", "revoked", "unavailable"] {
        assert_eq!(named(outcome, true), ("booking.released".into(), outcome));
    }
}

#[test]
fn percentiles_need_five_samples() {
    assert_eq!(usage::percentiles(vec![1, 2, 3, 4]).p50, None);
    let figures = usage::percentiles(vec![10, 50, 20, 40, 30, 60, 70, 80, 90, 100]);
    assert_eq!(
        (figures.samples, figures.p50, figures.p90),
        (10, Some(50), Some(90))
    );
}

#[test]
fn usage_groups_bookings_device_time_and_refusals() {
    let database = database();
    let grants: Vec<Grant> = (0..6)
        .map(|n| {
            grant(
                1_000 + n,
                if n < 5 { "mac-1" } else { "mac-2" },
                "token-1",
                n as u64 * 100,
                2_000,
            )
        })
        .collect();
    usage::insert(
        &database,
        &grants,
        &[
            ((0, "token-1".into(), "busy"), 3),
            ((0, "-".into(), "no-token"), 1),
        ],
    )
    .unwrap();
    let summary = usage::summary(&database, 0, GroupBy::Mac).unwrap();
    assert_eq!(summary["total"]["bookings"], 6);
    assert_eq!(summary["total"]["device_ms"], 360_000);
    assert_eq!(summary["total"]["refusals"], 4);
    assert_eq!(summary["refusalReasons"]["busy"], 3);
    // The total is nobody's: it names no Mac.
    assert_eq!(summary["total"]["key"], serde_json::Value::Null);
    let groups = summary["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0]["key"], "mac-1");
    assert_eq!(groups[0]["connect_ms"]["p50"], 2_000);
    // One sample is too few to say anything about.
    assert_eq!(groups[1]["connect_ms"]["p50"], serde_json::Value::Null);
    let csv = usage::csv(&summary, GroupBy::Mac);
    let row = csv.lines().nth(2).unwrap();
    let cells: std::collections::HashMap<_, _> = csv
        .lines()
        .next()
        .unwrap()
        .split(',')
        .zip(row.split(','))
        .collect();
    assert_eq!(
        cells["first frame p90 ms"], "",
        "an unknown figure is empty: {row}"
    );
    assert_eq!(cells["cleanup p50 ms"], "");

    let by_token = usage::summary(&database, 0, GroupBy::Token).unwrap();
    let keys: Vec<_> = by_token["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|group| (group["key"].clone(), group["refusals"].clone()))
        .collect();
    assert!(keys.contains(&(serde_json::json!("token-1"), serde_json::json!(3))));
    assert!(keys.contains(&(serde_json::Value::Null, serde_json::json!(1))));

    let history = usage::token_history(&database, "token-1", 0).unwrap();
    assert_eq!(history["grants"], 6);
    assert_eq!(history["refusals"]["busy"], 3);

    // Retention by age.
    usage::prune(&database, 1_003 + 86_400, 1).unwrap();
    assert_eq!(
        usage::summary(&database, 0, GroupBy::Mac).unwrap()["total"]["bookings"],
        3
    );
}

#[test]
fn usage_counts_each_request_once_and_keeps_stage_samples_separate() {
    use super::bookings::Cleanup;
    use serde_json::json;
    let database = database();
    let since = 1_800_000_000 - usage::DEFAULT_SINCE;
    // Five finished grants at the edge of the week. The first reply really did take 0 ms.
    let mut bookings: Vec<_> = (0..5)
        .map(|n| {
            let mut g = grant(since + n, "mac-1", "token-1", 100 * n as u64, 30);
            g.facts.request = Some(request(&format!("request-{n}"), "mobile", "ios"));
            if n == 0 {
                g.facts.platform = Some("iOS".into());
                g.ending.ready_ms = Some(0);
            } else if n == 1 {
                g.facts.platform = Some("iPadOS".into());
            }
            g.ending.attach_ms = Some(if n == 0 { 0 } else { 20 });
            g.ending.boot_reply_ms = (n > 0).then_some(40);
            g.ending.first_reply_ms = Some(50 * n as u64);
            g.ending.request_reply_ms = Some(500 * (n as u64 + 1));
            g.ending.first_reply_failed = Some(n == 0);
            g.ending.request_success_ms = Some(500 * (n as u64 + 1) + if n == 0 { 25 } else { 0 });
            g.ending.cleanup = Some(Cleanup::Confirmed(Some(25 * (n as u64 + 1))));
            g.ending.first_frame_ms = Some(100 * (n as u64 + 1));
            g
        })
        .collect();
    // Neither interruption reached a device reply. One timed out before attaching.
    for outcome in ["expired", "cancelled"] {
        let mut g = grant(since + 10, "mac-2", "token-1", 700, 0);
        g.facts.request = Some(request(&format!("request-{outcome}"), "lab", "android"));
        g.facts.platform = Some("Android".into());
        g.outcome = outcome;
        g.held_ms = if outcome == "expired" { 15_000 } else { 5_000 };
        g.ending.ready_ms = None;
        g.ending.attach_ms = (outcome == "cancelled").then_some(90);
        g.ending.cleanup = Some(if outcome == "expired" {
            Cleanup::Observed
        } else {
            Cleanup::Unconfirmed
        });
        bookings.push(g);
    }
    // A retry may turn an early refusal into a later grant, or time out in the queue.
    let failed = |id: &str, outcome, reason| usage::Attempt {
        request: request(id, "lab", "android"),
        ended: since + 20,
        token: Some("token-1".into()),
        outcome,
        reason,
        queued: outcome != "declined",
    };
    let mut pending = usage::Pending::default();
    for id in ["request-0", "decline", "wait", "cancel"] {
        pending.ungranted(failed(id, "declined", "busy"));
        pending.ungranted(failed(id, "declined", "changed"));
    }
    let batch = pending.take();
    assert_eq!(batch.attempts.len(), 4);
    batch.insert(&database).unwrap();
    let mut retry = bookings[0].clone();
    retry.ended += 20;
    retry.outcome = "expired";
    retry.ending.first_frame_ms = None;
    retry.ending.first_reply_failed = Some(false);
    retry.ending.cleanup = Some(Cleanup::Unconfirmed);
    bookings.push(retry.clone());
    bookings.push(grant(since - 1, "mac-1", "token-1", 1, 1));
    let mut direct = grant(since, "mac-1", "token-1", 2, 2);
    direct.facts.kind = super::bookings::Kind::Agent;
    bookings.push(direct);
    usage::insert(
        &database,
        &bookings,
        &[(
            (since.div_euclid(3600), "token-1".into(), "holder-limit"),
            1,
        )],
    )
    .unwrap();
    usage::insert(&database, &[retry], &[]).unwrap();
    pending.ungranted(failed("request-0", "declined", "busy"));
    pending.ungranted(failed("wait", "queue-expired", "queue-expired"));
    pending.ungranted(failed("cancel", "cancelled-before-grant", "cancelled"));
    let failed_write = pending.take();
    pending.ungranted(failed("wait", "declined", "busy"));
    pending.restore(failed_write);
    let retries = pending.take();
    retries.insert(&database).unwrap();
    retries.insert(&database).unwrap();
    let seq: i64 = database
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'usage_grants'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(seq, 9, "replays must not consume the row limit");
    let history = usage::token_history(&database, "token-1", since).unwrap();
    assert_eq!(history["grants"], 7);
    assert_eq!(history["requests"], 10);
    assert_eq!(history["unattributedRefusals"], 1);
    assert_eq!(
        history["noGrantOutcomes"],
        json!({"declined":1,"queue-expired":1,"cancelled-before-grant":1})
    );
    assert_eq!(
        history["refusals"],
        json!({"busy":1,"queue-expired":1,"holder-limit":1})
    );
    let other = usage::token_history(&database, "another-token", since).unwrap();
    assert_eq!(other["requests"], 0);
    assert_eq!(other["cleanupConfirmed"], 0);
    assert_eq!(other["requestSuccessMs"]["samples"], 0);
    assert_eq!(
        history["outcomes"],
        json!({"ended":5,"expired":1,"cancelled":1})
    );
    let (times, _) = usage::connect_times(&database, "mac-1", "iPhone 17", since + 1).unwrap();
    assert_eq!(times.len(), 4);
    assert_eq!(usage::percentiles(times).p90, None);
    for (by, key) in [
        ("pool", "mobile"),
        ("platform", "ios"),
        ("outcome", "ended"),
    ] {
        let by = GroupBy::parse(by).unwrap();
        let summary = usage::summary(&database, since, by).unwrap();
        let total = &summary["total"];
        assert_eq!(total["bookings"], 7);
        assert_eq!(total["device_ms"], 320_000);
        assert_eq!(total["requests"], 10);
        assert_eq!(total["expired"], 2);
        assert_eq!(total["missing_frames"], 2);
        assert_eq!(total["refusals"], 3);
        assert_eq!(summary["unattributedRefusals"], 1);
        assert_eq!(summary["refusalReasons"], history["refusals"]);
        let rows = summary["groups"].as_array().unwrap();
        assert_eq!(
            rows.iter()
                .map(|g| g["requests"].as_u64().unwrap())
                .sum::<u64>(),
            10
        );
        if by == GroupBy::Outcome {
            for name in ["declined", "queue-expired", "cancelled-before-grant"] {
                let row = rows.iter().find(|row| row["key"] == name).unwrap();
                assert_eq!(row["requests"], 1);
                assert_eq!(row["bookings"], 0);
                assert_eq!(row["queue_ms"]["samples"], 0);
                assert_eq!(row["missing_frames"], 0);
            }
        }
        assert_eq!(total["connect_ms"], json!({"samples":6,"p50":30,"p90":90}));
        assert_eq!(total["ready_ms"], json!({"samples":5,"p50":30,"p90":30}));
        assert_eq!(
            total["boot_reply_ms"],
            json!({"samples":4,"p50":null,"p90":null})
        );
        assert_eq!(total["first_reply_ms"], history["firstReplyMs"]);
        assert_eq!(total["request_reply_ms"], history["requestReplyMs"]);
        assert_eq!(total["request_success_ms"], history["requestSuccessMs"]);
        assert_eq!(total["cleanup_ms"], history["cleanupMs"]);
        for (field, name, expected) in [
            ("failed_first_replies", "failedFirstReplies", 1),
            ("unknown_first_replies", "unknownFirstReplies", 0),
            ("cleanup_confirmed", "cleanupConfirmed", 5),
            ("release_observed", "releaseObserved", 1),
            ("cleanup_pending", "cleanupPending", 0),
            ("cleanup_unconfirmed", "cleanupUnconfirmed", 1),
        ] {
            assert_eq!(total[field], expected);
            assert_eq!(total[field], history[name]);
        }
        assert_eq!(total["first_frame_ms"], history["firstFrameMs"]);
        let group = summary["groups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["key"] == key)
            .unwrap();
        assert_eq!(group["bookings"], 5);
        assert_eq!(group["queue_ms"], json!({"samples":5,"p50":200,"p90":400}));
        assert_eq!(
            group["first_reply_ms"],
            json!({"samples":5,"p50":100,"p90":200})
        );
        assert_eq!(
            group["request_reply_ms"],
            json!({"samples":5,"p50":1500,"p90":2500})
        );
        assert_eq!(
            group["request_success_ms"],
            json!({"samples":5,"p50":1500,"p90":2500})
        );
        assert_eq!(group["cleanup_ms"], json!({"samples":5,"p50":75,"p90":125}));
        assert_eq!(group["release_observed"], 0);
        assert_eq!(
            group["first_frame_ms"],
            json!({"samples":5,"p50":300,"p90":500})
        );
        let csv = usage::csv(&summary, by);
        let mut lines = csv.lines();
        let headings = lines.next().unwrap().split(',');
        let line = lines.find(|s| s.split(',').next() == Some(key)).unwrap();
        let cells: std::collections::HashMap<_, _> = headings.zip(line.split(',')).collect();
        assert_eq!(cells["requests"], "5");
        assert_eq!(cells["request to reply samples"], "5");
        assert_eq!(cells["request to reply p50 ms"], "1500");
        assert_eq!(cells["request to reply p90 ms"], "2500");
        assert_eq!(cells["request success p90 ms"], "2500");
        assert_eq!(cells["failed first replies"], "1");
        assert_eq!(cells["cleanup confirmed"], "5");
        assert_eq!(cells["cleanup p50 ms"], "75");
        assert_eq!(cells["cleanup p90 ms"], "125");
        assert_eq!(cells["boot reply p50 ms"], "");
        let mut table = Vec::new();
        usage::write_table(&summary, by, &mut table).unwrap();
        let table = String::from_utf8(table).unwrap();
        assert!(table.contains("1500") && table.contains("2500"));
        for text in [&csv, &table, &summary.to_string()] {
            assert!(!text.contains("request-") && !text.contains("token-1"));
        }
    }
    usage::prune(&database, since + 21 + 86_400, 1).unwrap();
    let after = usage::summary(&database, 0, GroupBy::Pool).unwrap();
    assert_eq!(after["total"]["requests"], 0);
}

#[test]
fn usage_worker_counts_and_idle_reconcile_without_attributing_unused_time_to_a_token() {
    use super::bookings::WorkerStart::{Cold, Warm};
    use serde_json::json;
    use tether_hub_link::protocol::WorkerBackend::{AndroidContainer, Avd, X86sim};

    let database = database();
    let since = 1_800_000_000 - usage::DEFAULT_SINCE;
    let starts = [
        Some(Cold { started: true }),
        Some(Cold { started: false }),
        Some(Cold { started: false }),
        Some(Warm(Avd)),
        Some(Warm(Avd)),
        Some(Warm(AndroidContainer)),
        Some(Warm(X86sim)),
        Some(Warm(X86sim)),
        None,
        None,
    ];
    let grants: Vec<_> = starts
        .into_iter()
        .enumerate()
        .map(|(index, worker)| {
            let mut g = grant(since, "mac-1", "token-1", 0, 50);
            let platform = if index < 6 { "android" } else { "ios" };
            g.facts.request = Some(request(&format!("worker-{index}"), "mobile", platform));
            g.facts.platform = Some(platform.into());
            g.ending.worker = worker;
            g
        })
        .collect();
    // Five warm intervals, one claimed worker and one unused cold worker.
    let reports: Vec<_> = [Some(0), Some(20), Some(60), Some(80), Some(120), None, None]
        .into_iter()
        .enumerate()
        .map(|(index, ms)| {
            let mut row = record(since, Event::DeviceDeleted, Detail::default());
            row.origin = Some(format!("worker:{}", uuid::Uuid::new_v4()));
            row.detail
                .more
                .counts
                .insert("worker_claimed".into(), u32::from(index == 5));
            if let Some(ms) = ms {
                row.detail.more.counts.insert("unused_warm_ms".into(), ms);
            }
            row
        })
        .collect();
    for _ in 0..2 {
        usage::insert(&database, &grants, &[]).unwrap();
        events::insert(&database, &reports).unwrap();
    }
    // An older hub took UUIDs and arbitrary counts. They prove no worker identity.
    let mut older = record(since, Event::DeviceDeleted, Detail::default());
    older.origin = Some(uuid::Uuid::new_v4().to_string());
    older.detail.more.counts =
        [("worker_claimed".into(), 0), ("unused_warm_ms".into(), 900)].into();
    let past = record(since - 1, Event::DeviceDeleted, Detail::default());
    events::insert(&database, &[older, past]).unwrap();

    let token = usage::token_history(&database, "token-1", since).unwrap();
    assert!(token.get("idle").is_none());
    for by in [GroupBy::Pool, GroupBy::Platform, GroupBy::Outcome] {
        let summary = usage::summary(&database, since, by).unwrap();
        let total = &summary["total"];
        assert_eq!(total["bookings"], 10);
        assert_eq!(
            total["idle"],
            json!({
                "retirements": 8, "unclassified": 1, "unused_ms": 280,
                "duration_ms": {"samples": 5, "p50": 60, "p90": 120}
            })
        );
        let rows = summary["groups"].as_array().unwrap();
        assert!(rows.iter().all(|row| row.get("idle").is_none()));
        let csv = usage::csv(&summary, by);
        let mut lines = csv.lines();
        let headings = lines.next().unwrap().split(',');
        let cells: std::collections::HashMap<_, _> = headings
            .zip(lines.next_back().unwrap().split(','))
            .collect();
        assert!(lines.all(|line| line.ends_with(",,,,,,")));
        assert_eq!(cells["unused warm samples"], "5");
        assert_eq!(cells["unused warm ms"], "280");
        assert_eq!(cells["unused warm p90 ms"], "120");
        for (field, name, expected) in [
            ("cold_grants", "coldGrants", 3u64),
            ("cold_starts", "coldStarts", 1),
            ("warm_avd_hits", "warmAvdHits", 2),
            ("warm_container_hits", "warmContainerHits", 1),
            ("warm_x86sim_hits", "warmX86simHits", 2),
            ("unknown_worker_starts", "unknownWorkerStarts", 2),
        ] {
            assert_eq!(total[field], expected);
            assert_eq!(token[name], expected);
            assert_eq!(cells[&field.replace('_', " ")[..]], expected.to_string());
            assert_eq!(
                rows.iter()
                    .map(|row| row[field].as_u64().unwrap())
                    .sum::<u64>(),
                expected
            );
        }
    }
    let next = usage::summary(&database, since + 1, GroupBy::Outcome).unwrap();
    assert_eq!(next["total"]["idle"]["duration_ms"]["samples"], 0);
    assert!(next["total"]["idle"]["unused_ms"].is_null());
}

#[test]
fn usage_reads_old_grants_before_and_after_the_pool_migration() {
    let mut database = Connection::open_in_memory().unwrap();
    let previous = MIGRATIONS
        .iter()
        .position(|step| step.contains("ADD COLUMN requested_pool"))
        .unwrap();
    for migration in &MIGRATIONS[..previous] {
        database.execute_batch(migration).unwrap();
    }
    database
        .pragma_update(None, "user_version", previous as i64)
        .unwrap();
    database
        .execute_batch(
            "INSERT INTO usage_grants (started, ended, host_id, outcome, first_reply_ms, platform)
             VALUES (100, 150, 'mac-1', 'ended', 0, 'unknown label'),
                    (100, 150, 'mac-1', 'ended', NULL, NULL)",
        )
        .unwrap();
    let before = usage::summary(&database, 150, GroupBy::Pool).unwrap();
    assert_eq!(before["total"]["unknown_worker_starts"], 2);
    assert_eq!(before["total"]["cold_grants"], 0);
    let results = MIGRATIONS
        .iter()
        .position(|step| step.contains("ADD COLUMN first_reply_failed"))
        .unwrap();
    for migration in &MIGRATIONS[previous..results] {
        database.execute_batch(migration).unwrap();
    }
    database
        .pragma_update(None, "user_version", results as i64)
        .unwrap();
    assert_eq!(
        before,
        usage::summary(&database, 150, GroupBy::Pool).unwrap()
    );
    migrate(&mut database).unwrap();
    assert_eq!(
        before,
        usage::summary(&database, 150, GroupBy::Pool).unwrap()
    );
    let platforms = usage::summary(&database, 150, GroupBy::Platform).unwrap();
    assert_eq!(platforms["groups"], before["groups"]);
    let group = &before["groups"][0];
    assert!(group["key"].is_null());
    assert_eq!(group["bookings"], 2);
    assert_eq!(group["missing_frames"], 2);
    assert_eq!(group["first_reply_ms"]["samples"], 1);
    assert_eq!(group["request_reply_ms"]["samples"], 0);
    assert!(group["request_reply_ms"]["p50"].is_null());
    assert_eq!(group["failed_first_replies"], 0);
    assert_eq!(group["unknown_first_replies"], 1);
    assert_eq!(group["request_success_ms"]["samples"], 0);
    assert_eq!(group["cleanup_ms"]["samples"], 0);
    assert_eq!(group["cleanup_pending"], 0);
}

#[test]
fn usage_cleanup_record_only_accepts_the_same_pending_grant_once() {
    use super::bookings::Cleanup;
    let database = database();
    let mut pending = usage::Pending::default();
    let generation = uuid::Uuid::new_v4();
    let result = Cleanup::Confirmed(Some(75));
    let totals = || usage::summary(&database, 0, GroupBy::Outcome).unwrap()["total"].clone();
    let mut first = grant(2_000, "mac-1", "token-1", 10, 0);
    first.facts.request = Some(request("a", "mobile", "ios"));
    first.ending.cleanup = Some(Cleanup::Pending(generation));
    // The same Mac and device can already be held for a different request.
    let mut second = first.clone();
    let newer = uuid::Uuid::new_v4();
    second.facts.request = Some(request("b", "mobile", "ios"));
    second.ending.cleanup = Some(Cleanup::Pending(newer));
    pending.grant(first.clone());
    pending.grant(second);
    pending.cleanup("a".into(), newer, result);
    pending.cleanup("b".into(), generation, result);
    pending.take().insert(&database).unwrap();
    assert_eq!(totals()["cleanup_pending"], 2);
    assert_eq!(totals()["cleanup_ms"]["samples"], 0);

    // Restore a failed transaction before newer reports. Replaying a terminal end
    // or a conflicting confirmation cannot replace the first matching result.
    pending.cleanup("a".into(), generation, result);
    let failed = pending.take();
    pending.cleanup("a".into(), generation, Cleanup::Observed);
    pending.restore(failed);
    pending.take().insert(&database).unwrap();
    pending.grant(first);
    pending.cleanup("a".into(), generation, Cleanup::Confirmed(Some(1)));
    pending.cleanup("b".into(), newer, Cleanup::Observed);
    pending.cleanup("b".into(), newer, result);
    pending.take().insert(&database).unwrap();
    let total = totals();
    assert_eq!(total["bookings"], 2);
    assert_eq!(total["cleanup_pending"], 0);
    assert_eq!(total["cleanup_confirmed"], 1);
    assert_eq!(total["release_observed"], 1);
    assert_eq!(
        total["cleanup_ms"],
        serde_json::json!({"samples":1,"p50":null,"p90":null})
    );
    let row: (i64, i64) = database
        .query_row(
            "SELECT sum(cleanup_ms), count(cleanup_generation) FROM usage_grants",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(row, (75, 0));

    // A reply may arrive before the grant reaches disk. No acknowledgement
    // should recreate a row pruned under the existing retention policy.
    let mut third = grant(2_001, "mac-1", "token-1", 10, 0);
    third.facts.request = Some(request("c", "mobile", "ios"));
    third.ending.cleanup = Some(Cleanup::Pending(newer));
    pending.grant(third);
    pending.cleanup("c".into(), newer, Cleanup::Unconfirmed);
    pending.take().insert(&database).unwrap();
    assert_eq!(totals()["cleanup_unconfirmed"], 1);
    usage::prune(&database, 2_002 + 86_400, 1).unwrap();
    pending.cleanup("c".into(), newer, result);
    pending.take().insert(&database).unwrap();
    assert_eq!(totals()["bookings"], 0);
}

#[test]
fn usage_waits_for_the_end_and_ignores_repeated_worker_reports() {
    use tether_hub_link::protocol::{HostEvent, HostEventKind};
    let folder = tempfile::tempdir().unwrap();
    let shared = shared(folder.path());
    let usage = || {
        super::write(&shared, None, false);
        usage::summary(&shared.history.database(), 0, GroupBy::Outcome).unwrap()["total"].clone()
    };
    let mut g = grant(1_700_000_000, "mac-1", "token-1", 50, 80);
    g.facts.request = Some(request("one-request", "mobile", "ios"));
    g.ending.granted_ms = Some(12_000);
    let report = HostEvent {
        event: HostEventKind::Provisioned,
        at: g.started,
        device: Some(g.facts.device.clone()),
        reason: None,
        count: None,
        more: None,
    };
    super::bookings::requested(&shared, &g.facts);
    super::bookings::queued(&shared, &g.facts, Some(1), 0);
    shared.operations.reports.receive(
        &shared.notices.events,
        &sender("mac-1", 1),
        vec![report; 3],
        0,
        tokio::time::Instant::now(),
    );
    super::bookings::granted(&shared, &g.facts, 50);
    assert_eq!(usage()["bookings"], 0);
    for _ in 0..2 {
        super::bookings::ended(&shared, &g.facts, g.ending);
        let total = usage();
        assert_eq!(total["bookings"], 1);
        assert_eq!(total["device_ms"], 12_000);
        assert_eq!(total["first_reply_ms"]["samples"], 0);
    }
}

#[test]
fn usage_keeps_each_queued_outcome_even_if_a_retry_is_rejected() {
    use super::bookings::{ended, rejected};
    use serde_json::json;
    let folder = tempfile::tempdir().unwrap();
    let shared = shared(folder.path());
    for _ in 0..2 {
        for outcome in ["busy", "cancelled", "expired"] {
            let selection = request(outcome, "mobile", "ios");
            rejected(&shared, "test", outcome, &selection, "admission-denied");
            if outcome != "busy" {
                let facts = Facts {
                    request: Some(selection),
                    booking: outcome.into(),
                    ..Default::default()
                };
                ended(
                    &shared,
                    &facts,
                    Ending {
                        outcome,
                        ..Default::default()
                    },
                );
            }
        }
        super::write(&shared, None, false);
        let snapshot = usage::summary(&shared.history.database(), 0, GroupBy::Outcome).unwrap();
        assert_eq!(snapshot["total"]["bookings"], 0);
        assert_eq!(snapshot["total"]["requests"], 3);
        assert_eq!(snapshot["total"]["refusals"], 2);
        assert_eq!(snapshot["total"]["expired"], 1);
        assert_eq!(
            snapshot["refusalReasons"],
            json!({"admission-denied":1,"queue-expired":1})
        );
        let groups = snapshot["groups"].as_array().unwrap();
        for name in ["declined", "queue-expired", "cancelled-before-grant"] {
            assert!(
                groups
                    .iter()
                    .any(|g| g["key"] == name && g["requests"] == 1)
            );
        }
    }
}

#[test]
fn usage_queue_and_refusal_keys_are_bounded() {
    let mut pending = usage::Pending::default();
    for n in 0..1100 {
        pending.grant(grant(n, "mac-1", "token-1", 1, 1));
        pending.refusal(n, Some("token-1"), "busy");
        pending.ungranted(usage::Attempt {
            request: request(&n.to_string(), "lab", "android"),
            ended: n,
            token: None,
            outcome: "declined",
            reason: "busy",
            queued: false,
        });
    }
    let batch = pending.take();
    assert_eq!(batch.grants.len(), 1024);
    assert_eq!(batch.refusals.len(), 1024);
    assert_eq!(batch.attempts.len(), 1024);
    assert_eq!(pending.dropped, 3 * 76);
}

#[test]
fn durations_and_settings_are_checked() {
    assert_eq!(usage::parse_since("90m"), Ok(5_400));
    assert_eq!(usage::parse_since("7d"), Ok(604_800));
    for bad in ["", "7", "0d", "401d", "1w", "-1h", "1.5h", "7д", "д"] {
        assert!(usage::parse_since(bad).is_err(), "{bad}");
    }
    assert!(Settings::parse(Some("0"), None, None).is_err());
    assert!(Settings::parse(Some("366"), None, None).is_err());
    assert!(Settings::parse(None, Some("401"), None).is_err());
    assert!(Settings::parse(None, None, Some("verbose")).is_err());
    let settings = Settings::parse(Some("365"), Some("400"), Some("debug")).unwrap();
    assert_eq!((settings.event_days, settings.usage_days), (365, 400));
}

fn shared(folder: &std::path::Path) -> Shared {
    Shared::new(
        StateDir::open(folder).unwrap(),
        History::open(folder, crate::fleet::now()).unwrap(),
        OriginPolicy::new(None),
        HashSet::new(),
        None,
        crate::fleet::FleetRules::default(),
    )
    .unwrap()
}

fn rows(shared: &Shared) -> Vec<String> {
    let database = shared.history.database();
    let mut query = database
        .prepare("SELECT event FROM ops_events ORDER BY id")
        .unwrap();
    query
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn a_failing_database_keeps_events_in_memory_and_says_so_once() {
    let folder = tempfile::tempdir().unwrap();
    let shared = shared(folder.path());
    let journal = &shared.notices.events;
    journal.record(Event::Started, None);
    super::write(&shared, Some(crate::fleet::now()), false);
    assert_eq!(rows(&shared), ["hub.started"]);

    shared
        .history
        .database()
        .execute_batch("ALTER TABLE ops_events RENAME TO ops_events_away")
        .unwrap();
    journal.record(Event::Connected, None);
    let (_, lines) = crate::capture_log(|| {
        super::write(&shared, Some(crate::fleet::now()), false);
        journal.record(Event::Disconnected, None);
        super::write(&shared, Some(crate::fleet::now()), false);
    });
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("could not write the event history"),
        "{lines:?}"
    );

    shared
        .history
        .database()
        .execute_batch("ALTER TABLE ops_events_away RENAME TO ops_events")
        .unwrap();
    let (_, lines) = crate::capture_log(|| {
        super::write(&shared, Some(crate::fleet::now()), false);
        super::write(&shared, Some(crate::fleet::now()), false);
    });
    assert_eq!(lines, ["writing the event history works again"]);
    assert_eq!(
        rows(&shared),
        [
            "hub.started",
            "worker.connected",
            "events.failed",
            "worker.disconnected",
            "events.recovered"
        ]
    );
}

/// `--log-level error` hides what the hub does, never what went wrong.
#[test]
fn failures_are_logged_at_every_level() {
    let folder = tempfile::tempdir().unwrap();
    let shared = shared(folder.path());
    let (_, lines) = crate::capture_log_at(LogLevel::Error, || {
        crate::log("the hub did something");
        std::fs::write(folder.path().join("hub.json"), "{").unwrap();
        shared.refresh();
        let _ = crate::library::Error::from(std::io::Error::other("disk full"));
    });
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0].starts_with("could not read the fleet"),
        "{lines:?}"
    );
    assert!(
        lines[1].starts_with("Could not access a library file"),
        "{lines:?}"
    );
}

#[test]
fn events_and_usage_outlive_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let cursor = {
        let shared = shared(folder.path());
        shared.notices.events.record(Event::Started, None);
        shared.operations.refused(Some("token-1"), "busy");
        super::write(&shared, None, false);
        let (page, _) = events::select(&shared.history.database(), &Options::default()).unwrap();
        page.cursor
    };
    let shared = shared(folder.path());
    shared.notices.events.record(Event::Stopping, None);
    super::write(&shared, None, false);
    let query = Options::parse(None, None, Some(&cursor), false).unwrap();
    let (page, _) = events::select(&shared.history.database(), &query).unwrap();
    assert_eq!(page.entries.len(), 1);
    let summary = usage::summary(&shared.history.database(), 0, GroupBy::Token).unwrap();
    assert_eq!(summary["total"]["refusals"], 1);
}

#[test]
fn events_and_usage_are_saved_together_and_never_twice() {
    let folder = tempfile::tempdir().unwrap();
    let shared = shared(folder.path());
    shared.notices.events.record(Event::Started, None);
    shared.operations.refused(Some("token-1"), "busy");
    let rename = |from: &str, to: &str| {
        shared
            .history
            .database()
            .execute_batch(&format!("ALTER TABLE {from} RENAME TO {to}"))
            .unwrap();
    };
    // The usage rows cannot be saved, after the events could have been.
    rename("usage_refusals", "usage_refusals_away");
    crate::capture_log(|| super::write(&shared, None, false));
    assert!(rows(&shared).is_empty());
    assert!(shared.operations.failing());
    rename("usage_refusals_away", "usage_refusals");
    crate::capture_log(|| {
        super::write(&shared, None, false);
        super::write(&shared, None, false);
    });
    assert_eq!(
        rows(&shared),
        ["hub.started", "events.failed", "events.recovered"]
    );
    let summary = usage::summary(&shared.history.database(), 0, GroupBy::Token).unwrap();
    assert_eq!(summary["total"]["refusals"], 1);
}

#[test]
fn a_failed_prune_is_reported_and_puts_nothing_back() {
    let folder = tempfile::tempdir().unwrap();
    let shared = shared(folder.path());
    shared.notices.events.record(Event::Started, None);
    shared.operations.refused(Some("token-1"), "busy");
    shared
        .history
        .database()
        .execute_batch(
            "CREATE TRIGGER refuse_delete BEFORE DELETE ON usage_grants
             BEGIN SELECT RAISE(ABORT, 'refused'); END;
             INSERT INTO usage_grants (started, ended, host_id, outcome, reason)
                 VALUES (0, 0, 'mac-1', 'ended', 'ended');",
        )
        .unwrap();
    let (_, lines) = crate::capture_log(|| super::write(&shared, None, true));
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(shared.operations.failing());
    shared
        .history
        .database()
        .execute_batch("DROP TRIGGER refuse_delete")
        .unwrap();
    crate::capture_log(|| {
        super::write(&shared, None, true);
        super::write(&shared, None, true);
    });
    assert_eq!(
        rows(&shared),
        ["hub.started", "events.failed", "events.recovered"]
    );
    let summary = usage::summary(&shared.history.database(), 0, GroupBy::Token).unwrap();
    assert_eq!(summary["total"]["refusals"], 1);
}

#[test]
fn refusals_with_ever_new_booking_ids_collapse_into_one_row() {
    let journal = Journal::default();
    for n in 0..3000 {
        journal.record_detail(
            Event::BookingRejected,
            None,
            Detail::default()
                .booking(&format!("1700000000-{n:08}"))
                .actor(Some("token-1"))
                .reason("limit-reached"),
        );
    }
    for seconds in [60, 120, 180] {
        journal.record_detail(
            Event::BookingRenewed,
            None,
            Detail::default().booking("1700000000-a").number(seconds),
        );
    }
    let now = crate::fleet::now();
    let first = journal.take(Some(now));
    assert_eq!(first.len(), 2, "{first:?}");
    // The first row keeps the ID and the number.
    assert_eq!(
        first[0].detail.booking.as_deref(),
        Some("1700000000-00000000")
    );
    assert_eq!(first[1].detail.number, Some(60));
    let summary = journal.take(Some(now + crate::journal::COLLAPSE_SECONDS));
    assert_eq!(summary.len(), 2, "{summary:?}");
    let rejected = summary
        .iter()
        .find(|record| record.event == Event::BookingRejected)
        .unwrap();
    assert_eq!(rejected.repeated, 2999);
    assert_eq!(rejected.detail.booking, None);
    assert_eq!(rejected.detail.actor.as_deref(), Some("token-1"));
    let renewed = summary
        .iter()
        .find(|record| record.event == Event::BookingRenewed)
        .unwrap();
    assert_eq!((renewed.repeated, renewed.detail.number), (2, None));
}

#[test]
fn recent_figures_and_token_history_read_the_newest_rows() {
    let database = database();
    // More rows than either query reads, the newest of them slow.
    let grants: Vec<Grant> = (0..10_005)
        .map(|n| {
            grant(
                n,
                "mac-1",
                "token-1",
                1,
                if n >= 10_000 { 9_000 } else { 1_000 },
            )
        })
        .collect();
    usage::insert(&database, &grants, &[]).unwrap();
    let (values, last) = usage::connect_times(&database, "mac-1", "iPhone 17", 0).unwrap();
    assert_eq!(values.len(), 10_000);
    assert_eq!(last, Some(9_000));
    assert_eq!(values.iter().filter(|value| **value == 9_000).count(), 5);
}

#[test]
fn status_says_when_the_event_history_is_failing() {
    let folder = tempfile::tempdir().unwrap();
    let shared = shared(folder.path());
    assert_eq!(super::history_warning(&serde_json::json!({})), None);
    shared
        .history
        .database()
        .execute_batch("ALTER TABLE ops_events RENAME TO ops_events_away")
        .unwrap();
    shared.notices.events.record(Event::Started, None);
    crate::capture_log(|| super::write(&shared, None, false));
    let status = serde_json::json!({"eventHistory": {"failing": shared.operations.failing()}});
    assert_eq!(
        super::history_warning(&status),
        Some(super::HISTORY_FAILING)
    );
}

#[test]
fn a_macs_event_keeps_its_own_time_within_the_time_it_was_away() {
    use super::host_events::dated;
    let now = 1_800_000_000;
    // Kept while away: its own time stands, from the end of the last connection on.
    assert_eq!(dated(now - 600, Some(now - 3600), now), now - 600);
    // Not before the last connection ended, nor in the future.
    assert_eq!(dated(now - 7200, Some(now - 3600), now), now - 3600);
    assert_eq!(dated(now + 60, Some(now - 3600), now), now);
    // At most a day back, and a Mac the hub never saw before gets now.
    assert_eq!(
        dated(now - 3 * 86_400, Some(now - 2 * 86_400), now),
        now - 86_400
    );
    assert_eq!(dated(now - 600, None, now), now);
}

/// Fills a history at its row limits: `events::MAX_ROWS` events, a few of them disconnections,
/// and `usage::MAX_GRANT_ROWS` bookings under one token.
fn full_history(folder: &std::path::Path) -> History {
    let history = History::open(folder, crate::fleet::now()).unwrap();
    {
        let mut database = history.database();
        let transaction = database.transaction().unwrap();
        for batch in 0..events::MAX_ROWS / 1000 {
            let records: Vec<Record> = (0..1000)
                .map(|n| {
                    let event = if n == 0 {
                        Event::Disconnected
                    } else {
                        Event::Connected
                    };
                    record(
                        batch * 1000 + n,
                        event,
                        Detail::mac("mac-1", Some("Studio")),
                    )
                })
                .collect();
            events::insert(&transaction, &records).unwrap();
        }
        for batch in 0..usage::MAX_GRANT_ROWS / 1000 {
            let grants: Vec<Grant> = (0..1000)
                .map(|n| grant(100 + batch * 1000 + n, "mac-1", "token-1", 10, 20))
                .collect();
            usage::insert(&transaction, &grants, &[]).unwrap();
        }
        transaction.commit().unwrap();
    }
    history
}

#[test]
fn a_long_read_leaves_the_database_free_for_bookings() {
    let folder = tempfile::tempdir().unwrap();
    let history = History::open(folder.path(), crate::fleet::now()).unwrap();
    let reader = history.reader();
    assert!(matches!(reader, crate::history::Reader::Own(_)));
    // The read holds its snapshot open the way a long page does.
    let _read = reader.unchecked_transaction().unwrap();
    let count: i64 = reader
        .query_row("SELECT count(*) FROM usage_grants", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
    // A booking ending meanwhile is written at once, on the connection bookings use.
    let history = &history;
    std::thread::scope(|scope| {
        let (done, finished) = std::sync::mpsc::channel();
        scope.spawn(move || {
            usage::insert(
                &history.database(),
                &[grant(500, "mac-1", "token-1", 1, 1)],
                &[],
            )
            .unwrap();
            done.send(()).unwrap();
        });
        finished
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("the booking waited for the read");
    });
    // The long-read connection cannot write.
    assert!(reader.execute("DELETE FROM usage_grants", []).is_err());
}

#[tokio::test]
async fn a_long_read_waits_for_the_one_before_it_without_a_thread() {
    use std::time::Duration;
    let folder = tempfile::tempdir().unwrap();
    let history = History::open(folder.path(), crate::fleet::now()).unwrap();
    let first = history.turn().await;
    let waiting = history.turn();
    tokio::pin!(waiting);
    assert!(
        tokio::time::timeout(Duration::from_millis(20), &mut waiting)
            .await
            .is_err()
    );
    drop(first);
    let second = tokio::time::timeout(Duration::from_secs(5), waiting).await;
    assert!(second.is_ok_and(|turn| turn.is_some()));
}

/// Measures the long reads at the row limits, and a booking written while each runs, through
/// the connection bookings use and through the separate reader. Run with
/// `cargo test -p tether-hub -- --ignored --nocapture long_reads_at_the_row_limits`.
#[test]
#[ignore = "a measurement, not a check"]
fn long_reads_at_the_row_limits() {
    use std::time::{Duration, Instant};
    let folder = tempfile::tempdir().unwrap();
    let history = full_history(folder.path());
    let filtered = Options::default()
        .filters(Some("worker.disconnected"), None, false)
        .unwrap();
    type Read = Box<dyn Fn(&Connection) + Sync>;
    let reads: [(&str, Read); 3] = [
        (
            "events::select, filter worker.disconnected",
            Box::new(move |database: &Connection| {
                events::select(database, &filtered).unwrap();
            }),
        ),
        (
            "usage::summary, all rows by token",
            Box::new(|database: &Connection| {
                usage::summary(database, 0, GroupBy::Token).unwrap();
            }),
        ),
        (
            "usage::token_history, all rows",
            Box::new(|database: &Connection| {
                usage::token_history(database, "token-1", 0).unwrap();
            }),
        ),
    ];
    let history = &history;
    let mut ended = 1_000_000;
    for (name, read) in &reads {
        for separate in [false, true] {
            ended += 1;
            let booking = grant(ended, "mac-2", "token-2", 1, 1);
            let (read_time, write_time) = std::thread::scope(|scope| {
                let started = Instant::now();
                let reading = scope.spawn(move || {
                    if separate {
                        read(&history.reader());
                    } else {
                        read(&history.database());
                    }
                    started.elapsed()
                });
                std::thread::sleep(Duration::from_millis(5));
                let writing = Instant::now();
                usage::insert(&history.database(), std::slice::from_ref(&booking), &[]).unwrap();
                let write_time = writing.elapsed();
                (reading.join().unwrap(), write_time)
            });
            println!(
                "{name} | {} | read {:.1} ms | booking written during it {:.1} ms",
                if separate {
                    "separate reader"
                } else {
                    "shared connection"
                },
                read_time.as_secs_f64() * 1000.0,
                write_time.as_secs_f64() * 1000.0,
            );
        }
    }
}

/// Reports of `mac`, as its connections number `connection` and up would send them.
fn sender(mac: &str, connection: u64) -> super::host_events::Sender<'_> {
    super::host_events::Sender {
        mac,
        label: "Studio Mac",
        connection,
        previous_end: None,
        worker: None,
    }
}

fn numbers(journal: &Journal, wanted: Event) -> Vec<Option<i64>> {
    journal
        .kept()
        .into_iter()
        .filter(|(event, ..)| *event == wanted)
        .map(|(_, _, detail)| detail.number)
        .collect()
}

#[test]
fn a_mac_that_reports_dropped_events_all_the_time_makes_two_events_a_minute() {
    let journal = Journal::default();
    let reports = super::host_events::Reports::default();
    let start = tokio::time::Instant::now();
    // A new connection every thousand reports, each report with a number of its own.
    for n in 0..10_000_u32 {
        let from = sender("mac-1", u64::from(n / 1000));
        reports.receive(&journal, &from, Vec::new(), n + 1, start);
    }
    assert_eq!(numbers(&journal, Event::WorkerDropped), [Some(1)]);
    reports.close(&journal, Some(start + std::time::Duration::from_secs(59)));
    assert_eq!(numbers(&journal, Event::WorkerDropped).len(), 1);
    // The rest of the minute is added up: 2 + 3 + … + 10,000.
    let over = start + std::time::Duration::from_secs(60);
    reports.close(&journal, Some(over));
    assert_eq!(
        numbers(&journal, Event::WorkerDropped),
        [Some(1), Some(50_004_999)]
    );
    // The next minute starts again, and a hub that stops writes what it counted so far.
    for _ in 0..3 {
        reports.receive(&journal, &sender("mac-1", 11), Vec::new(), 4, over);
    }
    reports.close(&journal, None);
    assert_eq!(
        numbers(&journal, Event::WorkerDropped)[2..],
        [Some(4), Some(8)]
    );
}

#[test]
fn connecting_again_does_not_let_a_mac_report_more_events_a_minute() {
    use tether_hub_link::protocol::{HostEvent, HostEventKind};
    let journal = Journal::default();
    let reports = super::host_events::Reports::default();
    let start = tokio::time::Instant::now();
    let report = |count: usize| -> Vec<HostEvent> {
        let event = HostEvent {
            event: HostEventKind::WorkerPressure,
            at: crate::fleet::now(),
            device: None,
            reason: Some("critical".into()),
            count: None,
            more: None,
        };
        vec![event; count]
    };
    for connection in 0..4 {
        reports.receive(&journal, &sender("mac-1", connection), report(50), 0, start);
    }
    // Another Mac has a minute of its own.
    reports.receive(&journal, &sender("mac-2", 9), report(50), 0, start);
    let taken = |mac: &str| {
        let kept = journal.kept();
        let of_mac = kept.iter().filter(|(event, _, detail)| {
            *event == Event::MemoryPressure && detail.mac.as_deref() == Some(mac)
        });
        of_mac.count()
    };
    assert_eq!((taken("mac-1"), taken("mac-2")), (120, 50));
    assert!(numbers(&journal, Event::WorkerLimited).is_empty());
    // The next report after the minute closes it, if the writer did not.
    let later = start + std::time::Duration::from_secs(61);
    reports.receive(&journal, &sender("mac-1", 5), report(1), 0, later);
    assert_eq!(numbers(&journal, Event::WorkerLimited), [Some(80)]);
    assert_eq!(taken("mac-1"), 121);
}

fn worker_sender(connection: u64, generation: uuid::Uuid) -> super::host_events::Sender<'static> {
    use tether_hub_link::protocol::{WorkerBackend, WorkerPreparation};
    let mut from = sender("mac-1", connection);
    from.worker = Some(WorkerPreparation {
        generation: generation.to_string(),
        device: "device-1".into(),
        backend: WorkerBackend::Avd,
        prestarted: true,
    });
    from
}

fn retirement(
    generation: uuid::Uuid,
    claimed: u32,
    unused: Option<u32>,
) -> tether_hub_link::protocol::HostEvent {
    use tether_hub_link::protocol::{HostEvent, HostEventKind, More};
    let mut more = More {
        id: Some(generation.to_string()),
        counts: [("worker_claimed".into(), claimed)].into(),
        ..Default::default()
    };
    if let Some(ms) = unused {
        more.counts.insert("unused_warm_ms".into(), ms);
    }
    HostEvent {
        device: Some("device-1".into()),
        more: Some(Box::new(more)),
        ..HostEvent::new(HostEventKind::Retired, crate::fleet::now())
    }
}

#[test]
fn worker_deletion_witness_needs_a_matching_live_worker_and_consistent_claim() {
    use super::host_events::{DeletionScope, ReleaseEvidence, Reports};
    let generation = uuid::Uuid::new_v4();
    let from = worker_sender(7, generation);
    let received = tokio::time::Instant::now();
    let observe = |source: &super::host_events::Sender<'_>, id: uuid::Uuid, claimed, unused| {
        let journal = Journal::default();
        let reports = Reports::default();
        let word = reports.deletion("mac-1", "device-1", DeletionScope::Worker(7, generation));
        let event = retirement(id, claimed, unused);
        reports.receive(&journal, source, vec![event.clone(), event], 0, received);
        let mut kept = journal.kept();
        assert_eq!(kept.len(), 1);
        let observed = *word.borrow();
        (observed, kept.remove(0).2.more.counts)
    };
    let (witness, counts) = observe(&from, generation, 1, None);
    assert_eq!(
        witness,
        Some(ReleaseEvidence::Deleted {
            connection: 7,
            generation,
            received
        })
    );
    assert_eq!(counts["worker_claimed"], 1);
    let (unused, counts) = observe(&from, generation, 0, Some(20));
    assert_eq!(unused, None);
    assert_eq!(counts["unused_warm_ms"], 20);
    for (observed, counts) in [
        observe(&from, generation, 1, Some(20)),
        observe(&from, generation, 0, None),
        observe(&from, uuid::Uuid::new_v4(), 1, None),
        observe(&sender("mac-1", 8), generation, 0, Some(20)),
    ] {
        assert_eq!(observed, None);
        assert!(counts.is_empty());
    }
}

#[test]
fn a_retirement_only_wakes_its_own_generation_and_connection_even_over_the_limit() {
    use super::host_events::{DeletionScope, PER_MINUTE, ReleaseEvidence, Reports};
    use tether_hub_link::protocol::{HostEvent, HostEventKind};

    let reports = Reports::default();
    let journal = Journal::default();
    let now = tokio::time::Instant::now();
    let watch = |connection, generation| {
        reports.deletion(
            "mac-1",
            "device-1",
            DeletionScope::Worker(connection, generation),
        )
    };
    let old = uuid::Uuid::new_v4();
    let new = uuid::Uuid::new_v4();
    let first = watch(7, old);
    let next = watch(7, new);
    let reconnected = watch(8, new);
    let expected = |connection, generation| {
        Some(ReleaseEvidence::Deleted {
            connection,
            generation,
            received: now,
        })
    };
    let tell = |source, events| reports.receive(&journal, &source, events, 0, now);
    let noise = HostEvent::new(HostEventKind::Provisioned, crate::fleet::now());
    tell(sender("mac-1", 7), vec![noise; PER_MINUTE as usize]);
    tell(worker_sender(7, old), vec![retirement(old, 1, None)]);
    assert_eq!(*first.borrow(), expected(7, old));
    assert_eq!(*next.borrow(), None);
    assert_eq!(*reconnected.borrow(), None);

    // A replay over the new connection, a legacy report and conflicting
    // counts all leave both later observers waiting.
    let mut legacy = retirement(new, 1, None);
    legacy.more = None;
    tell(sender("mac-1", 8), vec![legacy.clone()]);
    let mut failed = retirement(old, 1, None);
    failed.event = HostEventKind::CleanupUnconfirmed;
    tell(
        worker_sender(8, new),
        vec![
            retirement(old, 1, None),
            legacy,
            failed,
            retirement(new, 1, Some(10)),
        ],
    );
    assert_eq!(*next.borrow(), None);
    assert_eq!(*reconnected.borrow(), None);
    tell(worker_sender(7, new), vec![retirement(new, 1, None)]);
    assert_eq!(*next.borrow(), expected(7, new));
    assert_eq!(*reconnected.borrow(), None);
    tell(worker_sender(8, new), vec![retirement(new, 1, None)]);
    assert_eq!(*reconnected.borrow(), expected(8, new));
    assert_eq!(*first.borrow(), expected(7, old));
}

#[test]
fn a_worker_failure_and_retirement_with_the_same_id_are_distinct_in_the_journal() {
    use super::host_events::{DeletionScope, ReleaseEvidence, Reports};
    use tether_hub_link::protocol::HostEventKind;

    let reports = Reports::default();
    let journal = Journal::default();
    let generation = uuid::Uuid::new_v4();
    let from = worker_sender(7, generation);
    let word = reports.deletion("mac-1", "device-1", DeletionScope::Worker(7, generation));
    let now = tokio::time::Instant::now();
    let tell = |event: tether_hub_link::protocol::HostEvent| {
        reports.receive(&journal, &from, vec![event.clone(), event], 0, now);
    };
    let mut failed = retirement(generation, 1, None);
    failed.event = HostEventKind::CleanupUnconfirmed;
    failed.more.as_mut().unwrap().counts.clear();
    tell(failed);
    assert_eq!(*word.borrow(), Some(ReleaseEvidence::Unconfirmed));
    tell(retirement(generation, 1, None));
    assert_eq!(
        *word.borrow(),
        Some(ReleaseEvidence::Deleted {
            connection: 7,
            generation,
            received: now
        })
    );
    assert_eq!(numbers(&journal, Event::DeviceQuarantined).len(), 1);
    assert_eq!(numbers(&journal, Event::DeviceDeleted).len(), 1);
}

#[test]
fn a_deletion_is_told_to_who_waits_for_it_even_from_a_mac_over_its_limit() {
    use super::host_events::DeletionScope;
    use tether_hub_link::protocol::{HostEvent, HostEventKind};
    let journal = Journal::default();
    let reports = super::host_events::Reports::default();
    let now = tokio::time::Instant::now();
    let tell = |mac: &str, event: HostEventKind, device: &str, count: usize| {
        let event = HostEvent {
            event,
            at: crate::fleet::now(),
            device: Some(device.into()),
            reason: None,
            count: None,
            more: None,
        };
        reports.receive(&journal, &sender(mac, 1), vec![event; count], 0, now);
    };
    let word = reports.deletion("mac-1", "device-1", DeletionScope::Legacy);
    let other = reports.deletion("mac-1", "device-2", DeletionScope::Legacy);
    tell("mac-2", HostEventKind::Retired, "device-1", 1);
    assert_eq!(*word.borrow(), None, "another Mac's word");
    tell("mac-1", HostEventKind::Provisioned, "device-1", 500);
    assert_eq!(*word.borrow(), None, "another event");
    tell("mac-1", HostEventKind::CleanupUnconfirmed, "device-1", 1);
    assert_eq!(
        *word.borrow(),
        Some(super::host_events::ReleaseEvidence::Unconfirmed)
    );
    // A later attempt of the Mac may still delete it, and then it is gone for good.
    tell("mac-1", HostEventKind::Retired, "device-1", 1);
    tell("mac-1", HostEventKind::CleanupUnconfirmed, "device-1", 1);
    assert_eq!(
        *word.borrow(),
        Some(super::host_events::ReleaseEvidence::Observed)
    );
    assert_eq!(*other.borrow(), None);
}

#[test]
fn connect_figures_do_not_count_the_bookings_below_the_minimum() {
    let folder = tempfile::tempdir().unwrap();
    let shared = shared(folder.path());
    let now = crate::fleet::now();
    let read = |mac: &str, bookings: i64| {
        let grants: Vec<_> = (0..bookings)
            .map(|n| grant(now - n, mac, "token-1", 100, 1000))
            .collect();
        usage::insert(&shared.history.database(), &grants, &[]).unwrap();
        usage::connect_figures(&shared, mac, "iPhone 17")
    };
    // None and four look the same.
    let none = read("mac-0", 0);
    assert_eq!(none, read("mac-4", 4));
    assert!(none["recent"]["samples"].is_null() && none["week"]["samples"].is_null());
    assert_eq!(none["minimumSamples"], 5);
    let five = read("mac-5", 5);
    assert_eq!(five["recent"]["samples"], 5, "{five}");
    assert_eq!(five["week"]["samples"], 5, "{five}");
    assert!(five["week"]["p50"].is_number(), "{five}");
}

#[test]
fn a_baseline_event_keeps_the_name_and_version_and_no_other_event_may_carry_one() {
    use tether_hub_link::protocol::{HostEvent, HostEventKind};
    let journal = Journal::default();
    let reports = super::host_events::Reports::default();
    let long = format!("{}@4294967295", "a".repeat(48));
    let event = |event, reason: &str, count| HostEvent {
        event,
        at: crate::fleet::now(),
        device: None,
        reason: Some(reason.into()),
        count,
        more: None,
    };
    let sent = vec![
        event(HostEventKind::BaselineSaved, &long, None),
        event(HostEventKind::SettleEnded, "shop@1", Some(42)),
        event(HostEventKind::BaselineStale, "/Users/someone", None),
        event(HostEventKind::Crashed, "shop@1", None),
    ];
    let now = tokio::time::Instant::now();
    reports.receive(&journal, &sender("mac-1", 1), sent, 0, now);
    let kept: Vec<_> = journal
        .kept()
        .into_iter()
        .map(|(event, _, detail)| (event.name(), detail.reason, detail.number))
        .collect();
    let row = |name: &str, reason: Option<&str>, number| {
        (name.to_owned(), reason.map(str::to_owned), number)
    };
    assert_eq!(
        kept,
        [
            row("baseline.saved", Some(&long), None),
            row("seed.settle_ended", Some("shop@1"), Some(42)),
            row("baseline.stale", None, None),
            row("device.crash-detected", None, None),
        ]
    );
}

#[test]
fn a_removal_the_hub_passed_on_names_who_asked_and_a_made_up_word_names_nobody() {
    use tether_hub_link::protocol::{HostEvent, HostEventKind, More};
    let journal = Journal::default();
    let reports = super::host_events::Reports::default();
    let at = crate::fleet::now();
    reports.asked_to_remove("word-1", "token-1", at);
    let event = |event, asked: Option<&str>| HostEvent {
        event,
        at,
        device: None,
        reason: Some("shop@1".into()),
        count: None,
        more: Some(Box::new(More {
            asked: asked.map(str::to_owned),
            ..More::default()
        })),
    };
    let sent = vec![
        event(HostEventKind::BaselineRemoved, Some("word-1")),
        event(HostEventKind::BaselineRemoved, Some("token-1")),
        event(HostEventKind::BaselineRemoved, None),
        event(HostEventKind::BaselineSaved, Some("word-1")),
    ];
    let now = tokio::time::Instant::now();
    reports.receive(&journal, &sender("mac-1", 1), sent, 0, now);
    let actors: Vec<_> = (journal.kept().into_iter())
        .map(|(_, _, detail)| detail.actor)
        .collect();
    assert_eq!(actors, [Some("token-1".to_owned()), None, None, None]);
    // A day later nobody is remembered.
    reports.asked_to_remove("word-2", "token-2", at + 24 * 60 * 60);
    let late = vec![event(HostEventKind::BaselineRemoved, Some("word-1"))];
    reports.receive(&journal, &sender("mac-1", 1), late, 0, now);
    assert_eq!(journal.kept().last().unwrap().2.actor, None);
}

#[test]
fn how_a_device_settled_and_which_settings_changed_are_kept_as_codes_and_names() {
    use tether_hub_link::protocol::{HostEvent, HostEventKind, More};
    let journal = Journal::default();
    let reports = super::host_events::Reports::default();
    let event = |event, reason: Option<&str>, count, more: More| HostEvent {
        event,
        at: crate::fleet::now(),
        device: None,
        reason: reason.map(str::to_owned),
        count,
        more: Some(Box::new(more)),
    };
    let settled = More {
        baseline: Some("shop@2".into()),
        trigger: Some("warm".into()),
        ..More::default()
    };
    let changed = More {
        keys: vec![
            "ios-devices".into(),
            "/Users/someone".into(),
            "fleet-agent-files".into(),
        ],
        ..More::default()
    };
    let sent = vec![
        event(
            HostEventKind::SettleEnded,
            Some("limit"),
            Some(120),
            settled,
        ),
        event(HostEventKind::SettingsChanged, None, Some(2), changed),
        event(HostEventKind::SettleStarted, None, None, More::default()),
    ];
    let now = tokio::time::Instant::now();
    reports.receive(&journal, &sender("mac-1", 1), sent, 0, now);
    let kept = journal.kept();
    let [(ended, _, end), (settings, _, change), (_, _, plain)] = kept.as_slice() else {
        panic!("{} events", kept.len());
    };
    assert_eq!(ended.name(), "seed.settle_ended");
    assert_eq!(end.reason.as_deref(), Some("limit"));
    assert_eq!(end.number, Some(120));
    assert_eq!(end.more.baseline.as_deref(), Some("shop@2"));
    assert_eq!(end.more.trigger.as_deref(), Some("warm"));
    assert_eq!((&plain.reason, &plain.more.trigger), (&None, &None));
    assert_eq!(settings.name(), "settings.changed");
    assert_eq!(change.number, Some(2));
    assert_eq!(change.more.keys, ["ios-devices", "fleet-agent-files"]);
}

const ONE: &str = "00000000-0000-0000-0000-00000000A001";

fn device_event(
    event: tether_hub_link::protocol::HostEventKind,
    reason: &str,
    count: Option<u32>,
) -> tether_hub_link::protocol::HostEvent {
    tether_hub_link::protocol::HostEvent {
        event,
        at: crate::fleet::now(),
        device: Some(ONE.into()),
        reason: Some(reason.into()),
        count,
        more: None,
    }
}

#[test]
fn what_a_mac_says_of_a_device_is_a_typed_event_and_a_later_word_is_left_out() {
    use tether_hub_link::protocol::HostEventKind as Kind;
    let journal = Journal::default();
    let reports = super::host_events::Reports::default();
    let sent = [
        (Kind::Lost, "process_ended", None, "device.absence-detected"),
        (Kind::Stopped, "restart", Some(3), "device.stopped"),
        (Kind::Added, "simulator", None, "device.added"),
        (Kind::Removed, "physical", None, "device.removed"),
        (Kind::Tier, "slim-refused", None, "device.tier"),
        (
            Kind::CleanupRetried,
            "waiting-90m",
            Some(8),
            "cleanup.retried",
        ),
        (
            Kind::CleanupRecovered,
            "waiting-2h",
            Some(9),
            "cleanup.recovered",
        ),
        (
            Kind::CleanupAbandoned,
            "waiting-0m",
            Some(1),
            "cleanup.abandoned",
        ),
        (Kind::PhoneCleaned, "complete", None, "lab-phone.cleaned"),
        (Kind::HostRefused, "adb-server", None, "host.refused"),
        (
            Kind::HostRefusalEnded,
            "adb-server",
            None,
            "host.refusal_ended",
        ),
    ];
    let events = sent
        .iter()
        .map(|(kind, reason, count, _)| device_event(*kind, reason, *count))
        .chain([device_event(Kind::Unknown, "later", None)])
        .collect();
    let now = tokio::time::Instant::now();
    reports.receive(&journal, &sender("mac-1", 1), events, 0, now);
    let kept: Vec<_> = journal
        .kept()
        .into_iter()
        .map(|(event, _, detail)| (event.name(), detail.reason, detail.number, detail.device))
        .collect();
    let wanted: Vec<_> = sent
        .iter()
        .map(|(_, reason, count, name)| {
            (
                (*name).to_owned(),
                Some((*reason).to_owned()),
                count.map(i64::from),
                Some(ONE.to_owned()),
            )
        })
        .collect();
    assert_eq!(kept, wanted);
}

#[test]
fn a_rule_that_stopped_or_deleted_a_device_is_named_and_an_unknown_one_is_other() {
    use tether_hub_link::protocol::{HostEventKind as Kind, More};
    let journal = Journal::default();
    let reports = super::host_events::Reports::default();
    let with = |kind, reason, trigger: &str| {
        let mut event = device_event(kind, reason, None);
        event.more = Some(Box::new(More {
            trigger: Some(trigger.into()),
            ..More::default()
        }));
        event
    };
    let mut events: Vec<_> = tether_hub_link::device_events::STOPS
        .iter()
        .map(|word| device_event(Kind::Stopped, word, None))
        .collect();
    let stops = events.len();
    events.extend([
        device_event(Kind::Stopped, "a_later_rule", None),
        device_event(Kind::Retired, "memory_pressure", None),
        device_event(Kind::Retired, "a_later_rule", None),
        with(Kind::Removed, "simulator", "free_disk"),
        with(Kind::Removed, "simulator", "/Users/someone"),
        device_event(Kind::HostRefused, "device-set", None),
        device_event(Kind::HostRefused, "a_later_check", None),
        // An event without triggers has none.
        with(Kind::Added, "simulator", "free_disk"),
    ]);
    let now = tokio::time::Instant::now();
    reports.receive(&journal, &sender("mac-1", 1), events, 0, now);
    let kept: Vec<_> = (journal.kept().into_iter())
        .map(|(_, _, detail)| (detail.reason.unwrap(), detail.more.trigger))
        .collect();
    let told: Vec<_> = (kept[..stops].iter())
        .map(|(word, _)| word.as_str())
        .collect();
    assert_eq!(told, tether_hub_link::device_events::STOPS);
    let rest: Vec<_> = (kept[stops..].iter())
        .map(|(word, trigger)| (word.as_str(), trigger.as_deref()))
        .collect();
    assert_eq!(
        rest,
        [
            ("other", None),
            ("memory_pressure", None),
            ("other", None),
            ("simulator", Some("free_disk")),
            ("simulator", Some("other")),
            ("device-set", None),
            ("other", None),
            ("simulator", None),
        ]
    );
}

fn waiting_event(id: &str, at: i64) -> tether_hub_link::protocol::HostEvent {
    use tether_hub_link::protocol::{HostEvent, HostEventKind, More};
    HostEvent {
        reason: Some("start".into()),
        more: Some(Box::new(More {
            id: Some(id.into()),
            pool: Some("pool-1".into()),
            slot: Some(3),
            baseline: Some("shop@1".into()),
            counts: [("kept".to_owned(), 2), ("left".to_owned(), 0)].into(),
            keys: vec!["fleet-slots".into()],
            ..Default::default()
        })),
        ..HostEvent::new(HostEventKind::Reconciled, at)
    }
}

/// An event that waited in a file keeps its time, and comes once however often and over whichever
/// Mac it is sent, also after the hub started again.
#[test]
fn an_event_that_waited_in_a_file_is_kept_once_with_its_own_time() {
    let folder = tempfile::tempdir().unwrap();
    let now = crate::fleet::now();
    let start = tokio::time::Instant::now();
    let kept = |journal: &Journal| journal.kept().len();
    let recent = now - 3 * 86_400;
    {
        let shared = shared(folder.path());
        let (journal, reports) = (&shared.notices.events, &shared.operations.reports);
        // Alike within a minute, and still two things that happened.
        let events = vec![waiting_event("one", recent), waiting_event("two", recent)];
        reports.receive(journal, &sender("mac-1", 1), events, 0, start);
        let again = vec![waiting_event("one", recent)];
        reports.receive(journal, &sender("mac-2", 2), again, 0, start);
        assert_eq!(kept(journal), 2);
        super::write(&shared, None, false);
    }
    let shared = shared(folder.path());
    let database = shared.history.database();
    let (page, _) = events::select(&database, &Options::default()).unwrap();
    let page = serde_json::json!(page);
    assert_eq!(page["entries"].as_array().unwrap().len(), 2, "{page}");
    let first = &page["entries"][0];
    assert_eq!(first["at"], recent);
    assert_eq!(
        (&first["pool"], &first["slot"]),
        (&"pool-1".into(), &3.into())
    );
    assert_eq!(first["baseline"], "shop@1");
    assert_eq!(first["counts"], serde_json::json!({"kept": 2, "left": 0}));
    assert_eq!(first["keys"], serde_json::json!(["fleet-slots"]));
    // The hub that starts again knows the ids, and the table refuses them by itself too.
    let known = events::origins(&database, crate::journal::ORIGIN_LIMIT).unwrap();
    assert_eq!(known, ["two", "one"]);
    let mut twice = record(recent, Event::Reconciled, Detail::default());
    twice.origin = Some("one".into());
    events::insert(&database, &[twice]).unwrap();
    assert_eq!(events::origins(&database, 9).unwrap().len(), 2);
    let journal = Journal::default();
    journal.know(&known);
    let reports = super::host_events::Reports::default();
    let events = vec![waiting_event("one", recent), waiting_event("three", 5)];
    reports.receive(&journal, &sender("mac-1", 3), events, 0, start);
    let left = journal.kept();
    assert_eq!(left.len(), 1);
    assert!(left[0].1 >= now - 30 * 86_400, "a clock from 1970");
}

#[test]
fn the_rest_of_an_event_is_ids_numbers_and_codes_within_bounds() {
    use tether_hub_link::protocol::{COUNTS_LIMIT, KEYS_LIMIT};
    let journal = Journal::default();
    let reports = super::host_events::Reports::default();
    let mut event = waiting_event("one", crate::fleet::now());
    let more = event.more.as_mut().unwrap();
    more.pool = Some("/Users/someone/pool".into());
    more.slot = Some(17);
    more.baseline = Some("Some one".into());
    more.counts = (0..COUNTS_LIMIT as u32 + 5)
        .map(|n| (format!("count-{n:02}"), n))
        .chain([("a path/of".to_owned(), 1)])
        .collect();
    more.keys = (0..KEYS_LIMIT + 5)
        .map(|n| format!("key-{n}"))
        .chain(["/Users/someone".to_owned()])
        .collect();
    let now = tokio::time::Instant::now();
    reports.receive(&journal, &sender("mac-1", 1), vec![event], 0, now);
    let more = journal.kept().remove(0).2.more;
    assert_eq!(
        (&more.pool, more.slot, &more.baseline),
        (&None, None, &None)
    );
    assert_eq!(more.counts.len(), COUNTS_LIMIT);
    assert_eq!(more.keys.len(), KEYS_LIMIT);
    let text = serde_json::to_string(&more).unwrap();
    assert!(!text.contains('/'), "{text}");
}

#[test]
fn the_newest_ids_are_remembered_within_a_bound() {
    let journal = Journal::default();
    let limit = crate::journal::ORIGIN_LIMIT;
    let once = |id: usize| {
        let before = journal.take(None).len();
        assert!(before <= 1);
        let detail = Detail::default().number(id as i64);
        journal.record_once(Event::Reconciled, None, detail, 10, &id.to_string());
        !journal.take(None).is_empty()
    };
    for id in 0..=limit {
        assert!(once(id));
    }
    assert!(!once(limit) && !once(1));
    assert!(once(0), "the oldest made room");
}

/// `tether hub logs` of a newer version reads the table of the hub that still runs.
#[test]
fn a_table_from_before_the_newest_columns_is_read_without_them() {
    let mut database = Connection::open_in_memory().unwrap();
    let step = MIGRATIONS
        .iter()
        .position(|step| step.contains("ADD COLUMN origin"))
        .unwrap();
    for migration in &MIGRATIONS[..step] {
        database.execute_batch(migration).unwrap();
    }
    database
        .pragma_update(None, "user_version", step as i64)
        .unwrap();
    database
        .execute_batch("INSERT INTO ops_events(at, event) VALUES(10, 'hub.started');")
        .unwrap();
    let count = |database: &Connection| {
        let (page, _) = events::select(database, &Options::default()).unwrap();
        page.entries.len()
    };
    assert_eq!(count(&database), 1);
    migrate(&mut database).unwrap();
    assert_eq!(count(&database), 1);
}

#[test]
fn one_loss_is_one_event_whoever_sees_it_first() {
    use std::time::Duration;
    use tether_hub_link::protocol::HostEventKind as Kind;
    let journal = Journal::default();
    let reports = super::host_events::Reports::default();
    let start = tokio::time::Instant::now();
    let from = sender("mac-1", 1);
    let lost = || vec![device_event(Kind::Lost, "process_ended", None)];
    let count = || numbers(&journal, Event::DeviceAbsent).len();
    // The Mac's word is there, then the row goes: the hub has nothing to add.
    reports.receive(&journal, &from, lost(), 0, start);
    assert!(!reports.sees_lost("mac-1", ONE, start + Duration::from_secs(300)));
    assert_eq!(count(), 1);
    // Another Mac's device of the same ID is another device.
    assert!(reports.sees_lost("mac-2", ONE, start));
    // The hub was first: the Mac's word about the same loss makes no second event.
    let next = start + Duration::from_secs(3600);
    assert!(reports.sees_lost("mac-1", ONE, next));
    reports.receive(&journal, &from, lost(), 0, next + Duration::from_secs(5));
    assert_eq!(count(), 1);
    // A later loss is a new one, also when the Mac connected again since.
    let later = next + Duration::from_secs(3600);
    reports.receive(&journal, &sender("mac-1", 2), lost(), 0, later);
    assert_eq!(count(), 2);
    // A Mac that says nothing (an older one) leaves the word to the hub.
    assert!(reports.sees_lost("mac-1", "another", later));
}

#[test]
fn a_loss_and_the_stop_after_a_hold_name_its_booking_and_nothing_else_does() {
    use tether_hub_link::device_events::STOPPED_FOR_HOLD;
    use tether_hub_link::protocol::HostEventKind as Kind;
    let reports = super::host_events::Reports::default();
    let now = crate::fleet::now();
    let mut at = tokio::time::Instant::now();
    let mut said = |kind, reason: &str| {
        let journal = Journal::default();
        // Far enough apart for each loss to be one of its own.
        at += std::time::Duration::from_secs(3600);
        let event = device_event(kind, reason, None);
        reports.receive(&journal, &sender("mac-1", 1), vec![event], 0, at);
        let mut kept = journal.kept();
        assert_eq!(kept.len(), 1);
        kept.remove(0).2.booking
    };
    assert_eq!(said(Kind::Lost, "process_ended"), None);
    reports.held("mac-1", ONE, Some("booking-1"), now);
    assert_eq!(
        said(Kind::Lost, "process_ended").as_deref(),
        Some("booking-1")
    );
    assert_eq!(said(Kind::Stopped, "person"), None);
    assert_eq!(said(Kind::Tier, "slim"), None);
    // The device stops after its hold.
    reports.let_go("mac-1", ONE, "another", now - 300);
    reports.let_go("mac-1", ONE, "booking-1", now - 60);
    assert_eq!(
        said(Kind::Stopped, STOPPED_FOR_HOLD).as_deref(),
        Some("booking-1")
    );
    assert_eq!(said(Kind::Lost, "process_ended"), None);
    // The next hold came without a booking, so the old one has no part in it.
    reports.held("mac-1", ONE, None, now);
    assert_eq!(said(Kind::Lost, "process_ended"), None);
    assert_eq!(said(Kind::Stopped, STOPPED_FOR_HOLD), None);
}
