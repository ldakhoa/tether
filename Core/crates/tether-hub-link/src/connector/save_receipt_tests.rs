//! Read literal frames from a real connector, including reconnects with the same pool spool.
use super::*;
use crate::protocol::{HostEvent, HostEventKind, More};
use crate::spool::Spool;
use serde_json::{Value, json};
use tokio::net::TcpListener;

const BOTH: &[&str] = &["events_v1", "save_receipts_v1"];
const LIMIT: Duration = Duration::from_secs(15);
type Socket = WebSocketStream<TcpStream>;

struct Worker;

#[async_trait::async_trait]
impl HostActions for Worker {
    fn allows_agents(&self) -> bool {
        true
    }

    fn agents_only(&self) -> bool {
        true
    }

    fn single_use(&self) -> bool {
        true
    }

    fn saves_baselines(&self) -> bool {
        true
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        Vec::new()
    }

    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        Err("No pairing on a worker.".into())
    }
}

fn saved() -> HostEvent {
    HostEvent {
        reason: Some("saved".into()),
        more: Some(Box::new(More {
            save: Some("test-save".into()),
            baseline: Some("shop@1".into()),
            digest: Some("ab".repeat(32)),
            ..More::default()
        })),
        ..HostEvent::new(HostEventKind::BaselineSaveEnded, 1_700_000_001)
    }
}

async fn start(reports: bool) -> (TcpListener, Connector) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = ConnectorConfig::new(
        format!("http://{}", listener.local_addr().unwrap()),
        "test-worker",
        "127.0.0.1:0".parse().unwrap(),
    );
    config.sessions = true;
    config.load_source = None;
    config.device_poll_interval = None;
    config.reports_events = reports;
    let worker = Connector::start(config, Arc::new(Worker)).unwrap();
    (listener, worker)
}

async fn receive(socket: &mut Socket, kind: &str) -> Value {
    loop {
        let frame = socket.next().await.expect("worker link").unwrap();
        if let Message::Text(text) = frame {
            let value: Value = serde_json::from_str(&text).unwrap();
            if value["type"] != "devices" {
                assert_eq!(value["type"], kind);
                return value;
            }
        }
    }
}

async fn send(socket: &mut Socket, message: Value) {
    socket
        .send(Message::text(message.to_string()))
        .await
        .unwrap();
}

async fn welcome(listener: &TcpListener, features: &[&str]) -> (Socket, Value) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    let hello = receive(&mut socket, "hello").await;
    send(
        &mut socket,
        json!({
            "type":"welcome", "protocol":PROTOCOL_VERSION, "features":features,
            "host_id":"worker", "host_name":"Worker"
        }),
    )
    .await;
    (socket, hello)
}

// The connector reads this after any preceding receipt on the same control stream.
async fn barrier(socket: &mut Socket) {
    send(
        socket,
        json!({"type":"start_pairing","request":9,"requester":"fixture"}),
    )
    .await;
    assert_eq!(receive(socket, "pairing_failed").await["request"], 9);
}

#[tokio::test]
async fn save_receipts_need_event_reporting_on_both_ends() {
    timeout(LIMIT, async {
        for reports in [false, true] {
            let (listener, worker) = start(reports).await;
            worker.report_event(saved());
            let features = if reports {
                &["save_receipts_v1"][..]
            } else {
                BOTH
            };
            let (mut socket, hello) = welcome(&listener, features).await;
            for feature in BOTH {
                assert_eq!(
                    hello["features"]
                        .as_array()
                        .unwrap()
                        .contains(&json!(feature)),
                    reports,
                    "{feature}"
                );
            }
            barrier(&mut socket).await;
            assert_eq!(worker.event_outbox().len(), 1);
            worker.stop().await;
        }
    })
    .await
    .expect("event negotiation completed");
}

#[tokio::test]
async fn save_receipts_keep_the_batch_across_disconnect_and_ignore_a_wrong_id() {
    timeout(LIMIT, async {
        use std::os::unix::fs::PermissionsExt;
        let pool = tempfile::tempdir().unwrap();
        std::fs::set_permissions(pool.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let spool = Spool::of_pool(pool.path());
        spool
            .add(&[HostEvent::new(HostEventKind::Warmed, 1_700_000_000)])
            .unwrap();
        // A busy main queue sends the save to the retry file first. Move it back
        // into the mixed batch before trying real connections to the fixture hub.
        let lock = std::fs::File::open(pool.path().join(".tether-events/lock")).unwrap();
        lock.try_lock().unwrap();
        let mut answer = saved();
        answer.more.as_mut().unwrap().id = Some(crate::spool::save_event_id("test-save"));
        spool.save_ends(&[answer]).unwrap();
        let retry = pool.path().join(".tether-save-ends/events.json");
        assert!(retry.exists());
        drop(lock);
        spool.save_ends(&[]).unwrap();
        assert!(!retry.exists());
        // The count has no event ID. Replaying it would inflate the hub's total.
        spool.add_after(7, &[]).unwrap();
        let pending = spool.oldest(3).0;
        assert_eq!(pending.len(), 2);
        let (listener, worker) = start(true).await;
        let outbox = worker.event_outbox();
        outbox.carry(spool.clone());

        // First the hub reads the entire message but drops the connection without replying.
        // Then it acknowledges a different batch. Only the third connection confirms this one.
        for attempt in 1..=3 {
            let (mut socket, _) = welcome(&listener, BOTH).await;
            let batch = receive(&mut socket, "events").await;
            assert_eq!(batch["events"], json!(pending));
            assert!(batch.get("dropped").is_none());
            assert_eq!(spool.oldest(3).1, 7);
            let receipt = batch["receipt"].as_u64().expect("save receipt number");
            assert_ne!(receipt, 0);
            if attempt == 3 {
                assert_eq!(spool.oldest(3).0, pending);
                send(
                    &mut socket,
                    json!({"type":"save_receipt","receipt":receipt}),
                )
                .await;
                let counts = receive(&mut socket, "events").await;
                assert_eq!(counts["events"], json!([]));
                assert_eq!(counts["dropped"], 7);
                assert!(counts.get("receipt").is_none());
                assert!(outbox.drained(Duration::from_secs(5)).await);
                assert_eq!(spool.oldest(3), (Vec::new(), 0));
                break;
            }
            if attempt == 2 {
                let wrong = if receipt == 1 { 2 } else { 1 };
                send(&mut socket, json!({"type":"save_receipt","receipt":wrong})).await;
            }
            barrier(&mut socket).await;
            assert!(!outbox.drained(Duration::ZERO).await);
            assert_eq!(spool.oldest(3).0, pending);
            socket.close(None).await.unwrap();
        }
        worker.stop().await;
    })
    .await
    .expect("the same pool events came back until confirmed");
}

#[tokio::test]
async fn save_receipts_leave_legacy_hubs_and_ordinary_events_on_write_confirmation() {
    timeout(LIMIT, async {
        for (features, event) in [
            (&["events_v1"][..], saved()),
            (BOTH, HostEvent::new(HostEventKind::Warmed, 1_700_000_000)),
        ] {
            let pool = tempfile::tempdir().unwrap();
            let spool = Spool::of_pool(pool.path());
            spool.add(&[event]).unwrap();
            let pending = spool.oldest(2).0;
            let (listener, worker) = start(true).await;
            let outbox = worker.event_outbox();
            outbox.carry(spool.clone());
            let (mut socket, _) = welcome(&listener, features).await;
            let batch = receive(&mut socket, "events").await;
            assert_eq!(batch["events"], json!(pending));
            assert!(batch.get("receipt").is_none());
            assert!(outbox.drained(Duration::from_secs(5)).await);
            assert!(spool.oldest(2).0.is_empty());
            worker.stop().await;
        }
    })
    .await
    .expect("the write alone confirmed delivery");
}

#[tokio::test(start_paused = true)]
async fn retry_keeps_the_same_receipt_without_blocking_ordinary_reports() {
    let outbox = crate::outbox::EventOutbox::default();
    outbox.push(saved());
    assert!(outbox.take().is_some());
    let frame = Message::text("first report");
    let mut receipts = SaveReceipts {
        enabled: true,
        number: 4,
        pending: Some((Instant::now(), frame.clone())),
    };
    outbox.push(HostEvent::new(HostEventKind::Warmed, 10));
    outbox.push(saved());
    let Some(HostMessage::Events { events, .. }) = outbox.take() else {
        panic!("ordinary report");
    };
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event, HostEventKind::Warmed);
    outbox.delivered(false);
    assert!(outbox.take().is_none());
    receipts.confirm(3, &outbox);
    assert!(receipts.retry().is_none());
    tokio::time::advance(HEARTBEAT_TIMEOUT).await;
    assert_eq!(receipts.retry(), Some(frame));
    assert!(receipts.retry().is_none());
    assert!(outbox.take().is_none());

    receipts.confirm(4, &outbox);
    assert!(outbox.take().is_some());
    // The next save cannot be released by a duplicate of the earlier receipt.
    receipts.confirm(4, &outbox);
    assert!(!outbox.drained(Duration::ZERO).await);
    tokio::time::advance(HEARTBEAT_TIMEOUT).await;
    assert!(receipts.retry().is_none());
    outbox.delivered(true);
    assert!(outbox.drained(Duration::ZERO).await);
}
