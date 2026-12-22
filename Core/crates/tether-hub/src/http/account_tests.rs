//! Account changes through the hub's own route, `POST /api/account`.

use std::collections::HashSet;

use bytes::Bytes;
use http_body_util::Full;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::*;
use crate::fleet::{FleetRules, now};
use crate::history::History;
use crate::origin::OriginPolicy;
use crate::store::StateDir;

const ORIGIN: &str = "http://127.0.0.1:8080";

/// A hub with one administrator, and that administrator's key.
fn hub() -> (tempfile::TempDir, Arc<Shared>, String) {
    let folder = tempfile::tempdir().unwrap();
    let state = StateDir::open(folder.path()).unwrap();
    let key = accounts::initialize(
        &state,
        "Test Admin",
        "admin@example.com",
        "correct horse battery staple",
    )
    .unwrap();
    let shared = Shared::new(
        state,
        History::open(folder.path(), now()).unwrap(),
        OriginPolicy::new(None),
        HashSet::new(),
        None,
        FleetRules::default(),
    )
    .unwrap();
    (folder, Arc::new(shared), key)
}

/// Renames the person signed in with `cookie` to their own name, a change that needs no password,
/// over a connection of its own. Answers the status and the `Retry-After` header.
fn rename(shared: &Arc<Shared>, cookie: &str) -> JoinHandle<(StatusCode, Option<String>)> {
    let shared = shared.clone();
    let request = Request::post("/api/account")
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            header::COOKIE,
            format!("{}={cookie}", shared.policy.cookie_name()),
        )
        .body(Full::new(Bytes::from(
            r#"{"action":"profile","name":"Test Admin"}"#,
        )))
        .unwrap();
    tokio::spawn(async move {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let service = hyper::service::service_fn(move |request| {
            handle(shared.clone(), request, IpAddr::from([127, 0, 0, 1]), false)
        });
        tokio::spawn(
            hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(server), service),
        );
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(client))
            .await
            .unwrap();
        tokio::spawn(connection);
        let response = sender.send_request(request).await.unwrap();
        let retry = response
            .headers()
            .get(header::RETRY_AFTER)
            .map(|value| value.to_str().unwrap().to_owned());
        (response.status(), retry)
    })
}

/// The sessions of one person share that person's one turn at account changes, so signing in
/// again does not get them more. While the turn is taken, four of their changes wait for it,
/// whichever sessions they come from, and the next is refused at once with a time to try again.
#[tokio::test(start_paused = true)]
async fn one_persons_sessions_share_one_queue_and_a_full_queue_is_refused_at_once() {
    let (_folder, shared, key) = hub();
    let cookies: Vec<String> = (0..4)
        .map(|_| shared.open_session(key.clone(), accounts::LIFETIME, ACCOUNT_SESSIONS))
        .collect();
    let person = shared.member(&cookies[0]).unwrap().key;
    let held = shared.sign_ins.member_turn(&person).await.unwrap();

    let waiting: Vec<_> = cookies
        .iter()
        .map(|cookie| rename(&shared, cookie))
        .collect();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        waiting.iter().all(|change| !change.is_finished()),
        "a change from another session of the same person did not wait for the person's turn"
    );

    let started = Instant::now();
    let (status, retry) = rename(&shared, &cookies[1]).await.unwrap();
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(retry.as_deref(), Some("1"));
    assert_eq!(started.elapsed(), Duration::ZERO, "the refusal waited");

    drop(held);
    for change in waiting {
        assert_eq!(change.await.unwrap().0, StatusCode::OK);
    }
}
