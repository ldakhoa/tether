//! Exercise the control link with literal messages so both sides cannot silently change the wire format.
use std::time::Duration;

use rusqlite::Connection;
use tokio::net::TcpStream;
use tokio_tungstenite::WebSocketStream;

use super::*;

type Link = WebSocketStream<TcpStream>;

async fn send_to_hub(link: &mut Link, message: Value) {
    link.send(Message::text(message.to_string())).await.unwrap();
}

async fn next_reply(link: &mut Link) -> Value {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match link.next().await {
                Some(Ok(Message::Text(text))) => return serde_json::from_str(&text).unwrap(),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                other => panic!("expected a control reply, got {other:?}"),
            }
        }
    })
    .await
    .expect("missing control reply")
}

fn ended(save: &str) -> Value {
    json!({"event":"baseline_save_ended", "at":chrono::Utc::now().timestamp(), "reason":"saved",
           "more":{"save":save, "baseline":"shop@3", "digest":"ab".repeat(32)}})
}

#[tokio::test]
async fn the_worker_gets_only_its_receipt_after_the_save_is_stored() {
    let mut fleet = Fleet::start("operations-save-receipt").await;
    let token = fleet.add_mac("Worker Mac");
    fleet.stop().await;
    // Restart with one unfinished save and one outside the hub's retention window.
    let path = fleet.state_dir.join("hub.sqlite3");
    let now = chrono::Utc::now().timestamp();
    Connection::open(&path)
        .unwrap()
        .execute(
            "INSERT INTO baseline_saves(save,request,name,asked,state) VALUES
                ('pending','one','shop@3',?1,'saving'), ('expired','two','shop@3',?2,'saving')",
            [now, now - 2 * 86_400],
        )
        .unwrap();
    fleet.restart().await;

    let offered = [
        "sessions",
        "admission",
        "device_agent_v1",
        "agents_only_v1",
        "single_use_v1",
        "save_baseline_v1",
        "events_v1",
        "save_receipts_v1",
    ];
    let (mut link, features) = hand_mac(&fleet, &token, &offered).await;
    for feature in ["events_v1", "save_receipts_v1"] {
        assert!(
            features.as_array().unwrap().contains(&json!(feature)),
            "{features}"
        );
    }
    assert_eq!(next_reply(&mut link).await["type"], "members");
    // The end can come anywhere in the batch. One receipt covers the whole message.
    send_to_hub(
        &mut link,
        json!({"type":"events", "receipt":1, "events":[
            {"event":"warmed", "at":now, "device":device(1)}, ended("pending")
        ]}),
    )
    .await;
    assert_eq!(
        next_reply(&mut link).await,
        json!({"type":"save_receipt", "receipt":1})
    );
    // No polling. The receipt allows the worker to discard its local copy now.
    let stored: (String, String) = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT state,digest FROM baseline_saves WHERE save='pending'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(stored, ("saved".into(), "ab".repeat(32)));

    // A duplicate, a forgotten id and one never issued get exactly the same answer.
    for (save, receipt) in [("pending", 2), ("expired", 3), ("unknown", u64::MAX)] {
        send_to_hub(
            &mut link,
            json!({"type":"events", "receipt":receipt, "events":[ended(save)]}),
        )
        .await;
        assert_eq!(
            next_reply(&mut link).await,
            json!({"type":"save_receipt", "receipt":receipt})
        );
    }
    let unexpected: i64 = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM baseline_saves WHERE save='unknown'
                    OR (save='expired' AND state<>'saving')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(unexpected, 0);
    drop(link);
    fleet.stop().await;
}

#[tokio::test]
async fn a_receipt_needs_both_features_a_save_end_and_a_positive_number() {
    let mut fleet = Fleet::start("operations-save-receipt-negotiation").await;
    for (name, events, receipts) in [
        ("Neither", false, false),
        ("Events", true, false),
        ("Receipts", false, true),
        ("Both", true, true),
    ] {
        let token = fleet.add_mac(name);
        let mut offered = vec!["sessions", "confirm_sessions_v1"];
        if events {
            offered.push("events_v1");
        }
        if receipts {
            offered.push("save_receipts_v1");
        }
        let (mut link, features) = hand_mac(&fleet, &token, &offered).await;
        let lists = |feature: &str| features.as_array().unwrap().contains(&json!(feature));
        assert_eq!(lists("events_v1"), events, "{name}: {features}");
        assert_eq!(
            lists("save_receipts_v1"),
            events && receipts,
            "{name}: {features}"
        );
        assert_eq!(next_reply(&mut link).await["type"], "members");

        if !(events && receipts) {
            send_to_hub(
                &mut link,
                json!({"type":"events", "receipt":7, "events":[ended("unknown")]}),
            )
            .await;
        }
        send_to_hub(
            &mut link,
            json!({"type":"events", "events":[ended("missing")]}),
        )
        .await;
        send_to_hub(
            &mut link,
            json!({"type":"events", "receipt":0, "events":[ended("zero")]}),
        )
        .await;
        send_to_hub(
            &mut link,
            json!({"type":"events", "receipt":8, "events":[
                {"event":"warmed", "at":chrono::Utc::now().timestamp(), "device":device(1)}
            ]}),
        )
        .await;

        // The same loop answers this next report. It proves the link stayed up and
        // no earlier message earned a receipt, without a timeout to infer silence.
        send_to_hub(&mut link, json!({"type":"devices", "devices":[]})).await;
        assert_eq!(
            next_reply(&mut link).await,
            json!({"type":"confirmed_sessions", "sessions":[]}),
            "{name}"
        );
    }
    fleet.stop().await;
}
