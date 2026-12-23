use std::convert::Infallible;

use http::Response;
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::service::service_fn;
use serde_json::Value;

use super::*;
use crate::accounts::Role;
use crate::archive::Metadata;
use crate::library::{Actor, Asset, Contributors, add_build, edit};
use crate::webhooks::{approve, destination, remove, save};

const URL: &str = "https://hooks.example.com/reviews";

fn database() -> Connection {
    let mut database = Connection::open_in_memory().unwrap();
    database.pragma_update(None, "foreign_keys", "ON").unwrap();
    crate::history::migrate(&mut database).unwrap();
    approve(&mut database, &[(URL.to_owned(), false)]).unwrap();
    save(
        &database,
        None,
        &json!({"url":URL,"secret":"test-signing-key"}),
        now(),
    )
    .unwrap();
    let actor = Actor {
        id: "test".into(),
        token_id: None,
        name: "Operator".into(),
        role: Role::Qa,
    };
    let asset = Asset {
        file: "test".into(),
        bytes: 12,
        mime: "application/zip",
        build: Some(Metadata {
            platform: "ios",
            name: None,
            bundle_id: None,
            process_name: None,
            version: None,
            number: None,
            abis: None,
            target: None,
            minimum_os: None,
        }),
    };
    add_build(
        &database,
        &actor,
        &json!({"status":"Done"}),
        &asset,
        now(),
        &Contributors::new(),
    )
    .unwrap();
    database
}

fn review(database: &Connection, status: &str) {
    edit(
        database,
        1,
        &json!({"status_label":status}),
        now(),
        &Contributors::new(),
    )
    .unwrap();
}

fn count(database: &Connection) -> i64 {
    database
        .query_row("SELECT COUNT(*) FROM review_deliveries", [], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn only_committed_review_changes_queue_a_snapshot() {
    let mut database = database();
    review(&database, "Done");
    edit(
        &database,
        1,
        &json!({"version_label":"QA"}),
        now(),
        &Contributors::new(),
    )
    .unwrap();
    review(&database, "In Progress");
    assert_eq!(count(&database), 0);
    let transaction = database.transaction().unwrap();
    review(&transaction, "Done");
    assert_eq!(count(&transaction), 1);
    transaction.rollback().unwrap();
    assert_eq!(count(&database), 0);
    for status in ["Done", "Done", "Rejected", "Backlog", "Rejected"] {
        review(&database, status);
    }
    assert_eq!(count(&database), 3);
    let time = now();
    let mut ids = std::collections::HashSet::new();
    for status in ["Done", "Rejected", "Rejected"] {
        let delivery = claim(&mut database, time).unwrap().unwrap();
        assert!(ids.insert(delivery.id.clone()));
        let payload: Value = serde_json::from_slice(&delivery.body).unwrap();
        assert_eq!(
            payload,
            json!({
                "id":delivery.id, "event":"build.reviewed", "occurred_at":payload["occurred_at"].as_i64().unwrap(),
                "build":{"id":1,"app_id":1,"status_label":status,"platform":"ios",
                    "version_name":null,"build_number":null}
            })
        );
        assert_eq!(delivery.secret.as_deref(), Some("test-signing-key"));
    }
    assert!(claim(&mut database, time).unwrap().is_none());
    save(&database, Some(1), &json!({"secret":"replacement"}), time).unwrap();
    assert_eq!(count(&database), 0);
    review(&database, "Done");
    save(&database, Some(1), &json!({"enabled":false}), time).unwrap();
    review(&database, "Rejected");
    assert_eq!(count(&database), 0);
    save(&database, Some(1), &json!({"enabled":true}), time).unwrap();
    review(&database, "Done");
    assert_eq!(count(&database), 1);
    remove(&database, 1).unwrap();
    assert_eq!(count(&database), 0);
}

#[test]
fn an_upload_that_already_sets_a_status_sends_no_review_event() {
    // `database` uploads a build marked Done with a webhook that is listening.
    let database = database();
    assert_eq!(count(&database), 0);
}

#[test]
fn a_notification_carries_the_version_at_the_time_of_the_review() {
    let mut database = database();
    let version = |database: &Connection, name: &str, number: &str| {
        edit(
            database,
            1,
            &json!({"version_name":name,"build_number":number}),
            now(),
            &Contributors::new(),
        )
        .unwrap();
    };
    version(&database, "2.1.0", "57");
    review(&database, "Rejected");
    version(&database, "2.2.0", "58");
    let delivery = claim(&mut database, now()).unwrap().unwrap();
    let payload: Value = serde_json::from_slice(&delivery.body).unwrap();
    assert_eq!(payload["build"]["version_name"], "2.1.0");
    assert_eq!(payload["build"]["build_number"], "57");
    assert_eq!(payload["build"]["platform"], "ios");
}

#[test]
fn a_delivery_queued_before_the_upgrade_keeps_its_body() {
    let mut database = database();
    database
        .execute(
            "INSERT INTO review_deliveries(webhook_id,build_id,app_id,status) VALUES(1,1,1,'Done')",
            [],
        )
        .unwrap();
    let delivery = claim(&mut database, now()).unwrap().unwrap();
    let payload: Value = serde_json::from_slice(&delivery.body).unwrap();
    assert_eq!(
        payload["build"],
        json!({"id":1,"app_id":1,"status_label":"Done"})
    );
}

#[test]
fn backoff_preserves_identity_and_stops_at_attempt_or_age_limit() {
    let mut database = database();
    review(&database, "Rejected");
    let mut time = now();
    let first = claim(&mut database, time).unwrap().unwrap();
    for delay in RETRIES {
        time += delay;
        assert!(claim(&mut database, time - 1).unwrap().is_none());
        let retry = claim(&mut database, time).unwrap().unwrap();
        assert_eq!(retry.id, first.id);
        assert_eq!(retry.body, first.body);
    }
    assert!(claim(&mut database, time + 1).unwrap().is_none());
    prune(&database, time).unwrap();
    assert_eq!(count(&database), 0);
    review(&database, "Done");
    let expired = now() + LIFETIME;
    assert!(claim(&mut database, expired).unwrap().is_none());
    prune(&database, expired).unwrap();
    assert_eq!(count(&database), 0);
}

#[test]
fn destinations_reject_ambiguous_urls_and_nonpublic_addresses() {
    assert_eq!(destination(URL), Some(("hooks.example.com", "/reviews")));
    for url in [
        "http://hooks.example.com/reviews",
        "https://example.com:443/path",
        "https://127.0.0.1/",
        "https://[::1]/",
        "https://user@hooks.example.com/",
        "https://example.com/path?key=private",
        "https://example.com/path#secret",
        "https://test.local/",
        "https://example.com/../login",
        "https://example.com/%2f",
        "https://example.com//other",
        "https://example.com/path\r\nHost:test",
    ] {
        assert!(destination(url).is_none());
    }
    for address in [
        "0.0.0.0",
        "10.1.2.3",
        "100.64.1.1",
        "127.0.0.1",
        "169.254.169.254",
        "172.31.0.1",
        "192.168.1.1",
        "192.0.2.1",
        "198.18.0.1",
        "224.0.0.1",
        "255.255.255.255",
        "::1",
        "fe80::1",
        "fc00::1",
        "::ffff:127.0.0.1",
        "64:ff9b::7f00:1",
        "2002:7f00:1::",
        "2001:db8::1",
        "ff02::1",
    ] {
        assert!(!public_https::public(address.parse().unwrap()), "{address}");
    }
}

#[test]
fn a_private_address_is_reached_only_by_a_destination_marked_private() {
    let inside = ["192.168.1.20:443".parse().unwrap()];
    let outside = ["198.51.99.1:443".parse().unwrap()];
    assert!(!public_https::allowed(false, &inside));
    assert!(public_https::allowed(true, &inside));
    assert!(public_https::allowed(false, &outside));
    // One private address among public ones is enough to refuse an unmarked destination.
    assert!(!public_https::allowed(false, &[inside[0], outside[0]]));

    let mut database = database();
    review(&database, "Rejected");
    assert!(!claim(&mut database, now()).unwrap().unwrap().private);
    database
        .execute("UPDATE approved_hooks SET private=1", [])
        .unwrap();
    review(&database, "Done");
    assert!(claim(&mut database, now() + 3600).unwrap().unwrap().private);
}

#[tokio::test]
async fn signs_the_exact_post_and_never_follows_redirects() {
    let mut delivery = Delivery {
        id: "test-delivery".into(),
        url: URL.into(),
        secret: Some("test-signing-key".into()),
        body: Bytes::from_static(br#"{"id":"test-delivery"}"#),
        attempts: 0,
        private: false,
    };
    let (host, path) = destination(URL).unwrap();
    for (status, expected) in [
        (StatusCode::NO_CONTENT, Outcome::Delivered),
        (StatusCode::TEMPORARY_REDIRECT, Outcome::Discard),
        (StatusCode::UNAUTHORIZED, Outcome::Discard),
        (StatusCode::TOO_MANY_REQUESTS, Outcome::Retry),
        (StatusCode::SERVICE_UNAVAILABLE, Outcome::Retry),
    ] {
        let (client, server) = tokio::io::duplex(4096);
        let receiver = service_fn(|received: Request<Incoming>| async move {
            assert_eq!(received.method(), "POST");
            assert_eq!(received.uri(), path);
            let headers = received.headers();
            assert_eq!(headers[header::HOST], host);
            assert_eq!(headers["x-tether-delivery"], "test-delivery");
            assert_eq!(headers["x-tether-timestamp"], "1700000000");
            assert_eq!(
                headers["x-tether-signature"],
                "sha256=06cfc55596e76f7dea14cb2a19b74d05e02130122a8ed47eb39173c630da0a2f"
            );
            assert!(!headers.contains_key(header::AUTHORIZATION));
            assert!(!headers.contains_key(header::COOKIE));
            let body = received.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(body.as_ref(), br#"{"id":"test-delivery"}"#);
            Ok::<_, Infallible>(
                Response::builder()
                    .status(status)
                    .header(header::LOCATION, "/unapproved")
                    .body(Full::new(Bytes::new()))
                    .unwrap(),
            )
        });
        let fake = hyper::server::conn::http1::Builder::new()
            .keep_alive(false)
            .serve_connection(TokioIo::new(server), receiver);
        let sending = exchange(client, request(&delivery, host, path, 1700000000).unwrap());
        let (sent, received) = tokio::join!(sending, fake);
        received.unwrap();
        assert!(sent == Some(expected));
    }
    delivery.secret = None;
    let unsigned = request(&delivery, host, path, 1700000000).unwrap();
    assert!(!unsigned.headers().contains_key("x-tether-signature"));
}
