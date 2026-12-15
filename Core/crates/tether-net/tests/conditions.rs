//! Network conditions end to end: real origins and clients with the proxy slowing, failing or
//! cutting off the traffic in between. Timings use the real clock with sizes kept small, so
//! the bounds are generous where scheduling could add a little.

mod common;

use std::io::ErrorKind;
use std::time::{Duration, Instant, SystemTime};

use http::Request as HttpRequest;
use tether_net::{Conditions, Error, RequestKind, RequestState};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use common::*;

fn completed(r: &tether_net::Request) -> bool {
    r.state == RequestState::Completed
}

fn failed(r: &tether_net::Request) -> bool {
    matches!(r.state, RequestState::Failed(_))
}

fn conditions(label: &str) -> Conditions {
    Conditions {
        label: label.into(),
        ..Default::default()
    }
}

/// How long a request took from start to finish, as recorded.
fn recorded(r: &tether_net::Request) -> Duration {
    r.finished_at
        .unwrap()
        .duration_since(r.started_at)
        .unwrap_or_default()
}

/// The HAR entry's `time` and `timings.receive`, in milliseconds.
fn har_times(h: &Harness, id: u64) -> (f64, f64) {
    let har: serde_json::Value =
        serde_json::from_slice(&h.engine.export_har(&h.device, Some(&[id]))).unwrap();
    let entry = &har["log"]["entries"][0];
    (
        entry["time"].as_f64().unwrap(),
        entry["timings"]["receive"].as_f64().unwrap(),
    )
}

/// True when the stream ends in a reset or a close without a response, within a second.
async fn is_cut_off(stream: &mut TcpStream) -> bool {
    let mut buf = Vec::new();
    match tokio::time::timeout(Duration::from_secs(1), stream.read_to_end(&mut buf)).await {
        Ok(Ok(_)) => buf.is_empty(),
        Ok(Err(e)) => matches!(
            e.kind(),
            ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe
        ),
        Err(_) => false,
    }
}

/// A plain-HTTP GET through the proxy on a new connection: the bytes of the body, or the
/// connection error.
async fn get(port: u16, url: &str, host: &str) -> std::io::Result<usize> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    stream
        .write_all(
            format!("GET {url} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .await?;
    let mut all = Vec::new();
    stream.read_to_end(&mut all).await?;
    if all.is_empty() {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    let head_end = all
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map_or(all.len(), |p| p + 4);
    Ok(all.len() - head_end)
}

#[tokio::test]
async fn http_downloads_keep_to_the_download_limit() {
    let pki = pki("cond-http");
    let h = harness("cond-http", &pki, |_| {}).await;
    let origin = http_origin().await;
    h.engine
        .set_conditions(
            &h.device,
            Some(Conditions {
                download_kbps: Some(800), // 100 000 bytes per second
                ..conditions("Slow")
            }),
        )
        .await
        .unwrap();
    let before_request = SystemTime::now();
    let start = Instant::now();
    let got = get(
        h.port,
        &format!("http://{origin}/big?n=150000"),
        &origin.to_string(),
    )
    .await
    .unwrap();
    let took = start.elapsed();
    assert_eq!(got, 150_000);
    assert!(
        took >= Duration::from_millis(1_400) && took < Duration::from_millis(2_500),
        "150 kB at 100 kB/s took {took:?}"
    );
    let r = h.wait_for("download", completed).await;
    assert_eq!(
        r.conditions.as_deref(),
        Some("Slow, 800 down / unlimited up kbit/s")
    );
    // The recorded time is what the device waited for the last byte, not how long the proxy
    // took to read the response from the origin.
    // EOF can reach the client before the proxy publishes completion.
    // Bound both wall timestamps by observation, keeping the independent
    // monotonic check on client throughput above.
    assert!(before_request <= r.started_at);
    assert!(r.finished_at.unwrap() <= SystemTime::now());
    assert!(
        recorded(&r) >= Duration::from_millis(1_350),
        "{:?}",
        recorded(&r)
    );
    let (time, receive) = har_times(&h, r.id);
    assert!(
        time >= 1_350.0 && receive >= 1_300.0 && receive <= time,
        "{time} {receive}"
    );
    assert_eq!(
        h.engine
            .status(&h.device)
            .conditions
            .and_then(|c| c.download_kbps),
        Some(800)
    );
}

#[tokio::test]
async fn http_uploads_keep_to_the_upload_limit() {
    let pki = pki("cond-up");
    let h = harness("cond-up", &pki, |_| {}).await;
    let origin = http_origin().await;
    h.engine
        .set_conditions(
            &h.device,
            Some(Conditions {
                upload_kbps: Some(800),
                ..conditions("Slow up")
            }),
        )
        .await
        .unwrap();
    let mut client = proxy_client(h.port).await;
    let start = Instant::now();
    let post = HttpRequest::post(format!("http://{origin}/echo"))
        .header("host", origin.to_string())
        .body(full(vec![b'u'; 100_000]))
        .unwrap();
    let response = client.send_request(post).await.unwrap();
    assert_eq!(body_bytes(response).await.len(), 100_000);
    let took = start.elapsed();
    // The echo comes back unlimited; only the upload is held to 100 kB/s.
    assert!(
        took >= Duration::from_millis(850) && took < Duration::from_millis(1_800),
        "{took:?}"
    );
}

#[tokio::test]
async fn decrypted_https_is_limited_too() {
    let pki = pki("cond-https");
    let h = harness("cond-https", &pki, |_| {}).await;
    let origin = tls_origin(&pki, &[b"h2", b"http/1.1"]).await;
    let authority = format!("localhost:{}", origin.port());
    let (mut client, _) = https_client(
        h.port,
        &authority,
        "localhost",
        &[h.tether_root()],
        &[b"h2"],
    )
    .await;
    h.engine
        .set_conditions(
            &h.device,
            Some(Conditions {
                download_kbps: Some(800),
                ..conditions("Slow")
            }),
        )
        .await
        .unwrap();
    let before_request = SystemTime::now();
    let start = Instant::now();
    let req = https_request(&client, "GET", &authority, "/big?n=100000", b"");
    let body = body_bytes(client.send(req).await).await;
    let took = start.elapsed();
    assert_eq!(body.len(), 100_000);
    assert!(
        took >= Duration::from_millis(900) && took < Duration::from_millis(2_000),
        "{took:?}"
    );
    let r = h
        .wait_for("https", |r| r.kind == RequestKind::Http && completed(r))
        .await;
    assert!(r.conditions.is_some());
    // EOF can reach the client before the proxy publishes completion.
    // Bound both wall timestamps by observation, keeping the independent
    // monotonic check on client throughput above.
    assert!(before_request <= r.started_at);
    assert!(r.finished_at.unwrap() <= SystemTime::now());
    assert!(
        recorded(&r) >= Duration::from_millis(850),
        "{:?}",
        recorded(&r)
    );
    let (time, receive) = har_times(&h, r.id);
    assert!(
        time >= 850.0 && receive >= 800.0 && receive <= time,
        "{time} {receive}"
    );
}

#[tokio::test]
async fn pass_through_tunnels_are_limited_and_marked() {
    let pki = pki("cond-pass");
    let h = harness("cond-pass", &pki, |c| {
        c.pass_through_suffixes.push("localhost".into())
    })
    .await;
    h.engine
        .set_conditions(
            &h.device,
            Some(Conditions {
                download_kbps: Some(800),
                latency: Duration::from_millis(200),
                ..conditions("Edge")
            }),
        )
        .await
        .unwrap();
    let origin = tls_origin(&pki, &[b"http/1.1"]).await;
    let authority = format!("localhost:{}", origin.port());
    let start = Instant::now();
    let (mut client, _) = https_client(
        h.port,
        &authority,
        "localhost",
        std::slice::from_ref(&pki.root_der),
        &[b"http/1.1"],
    )
    .await;
    assert!(
        start.elapsed() >= Duration::from_millis(200),
        "the tunnel waits for its latency"
    );
    let start = Instant::now();
    let req = https_request(&client, "GET", &authority, "/big?n=100000", b"");
    assert_eq!(body_bytes(client.send(req).await).await.len(), 100_000);
    let took = start.elapsed();
    assert!(
        took >= Duration::from_millis(900) && took < Duration::from_millis(2_000),
        "{took:?}"
    );
    drop(client);
    let r = h
        .wait_for("tunnel", |r| r.kind == RequestKind::Tunnel && completed(r))
        .await;
    assert_eq!(
        r.conditions.as_deref(),
        Some("Edge, +200 ms, 800 down / unlimited up kbit/s")
    );
}

#[tokio::test]
async fn latency_is_added_once_per_request_and_shows_in_timings() {
    let pki = pki("cond-latency");
    let h = harness("cond-latency", &pki, |_| {}).await;
    let origin = http_origin().await;
    h.engine
        .set_conditions(
            &h.device,
            Some(Conditions {
                latency: Duration::from_millis(300),
                ..conditions("Laggy")
            }),
        )
        .await
        .unwrap();
    let mut client = proxy_client(h.port).await;
    for _ in 0..2 {
        let start = Instant::now();
        let req = HttpRequest::get(format!("http://{origin}/echo"))
            .header("host", origin.to_string())
            .body(full(""))
            .unwrap();
        body_bytes(client.send_request(req).await.unwrap()).await;
        let took = start.elapsed();
        assert!(
            took >= Duration::from_millis(300) && took < Duration::from_millis(900),
            "{took:?}"
        );
    }
    let r = h.wait_for("timed", completed).await;
    let recorded = r.finished_at.unwrap().duration_since(r.started_at).unwrap();
    assert!(recorded >= Duration::from_millis(300), "{recorded:?}");
    assert_eq!(r.conditions.as_deref(), Some("Laggy, +300 ms"));
}

#[tokio::test]
async fn a_failure_rate_resets_some_requests_and_records_why() {
    let pki = pki("cond-fail");
    let h = harness("cond-fail", &pki, |c| c.conditions_seed = Some(42)).await;
    let origin = http_origin().await;
    h.engine
        .set_conditions(
            &h.device,
            Some(Conditions {
                failure_percent: 50,
                ..conditions("Lossy")
            }),
        )
        .await
        .unwrap();
    let mut outcomes = Vec::new();
    for _ in 0..20 {
        let start = Instant::now();
        let outcome = get(
            h.port,
            &format!("http://{origin}/echo"),
            &origin.to_string(),
        )
        .await;
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "failures are quick"
        );
        outcomes.push(outcome.is_ok());
    }
    let ok = outcomes.iter().filter(|o| **o).count();
    assert!(
        (3..=17).contains(&ok),
        "{ok} of 20 got through: {outcomes:?}"
    );
    let dropped: Vec<_> = h
        .engine
        .requests(&h.device)
        .into_iter()
        .filter(failed)
        .collect();
    assert_eq!(dropped.len(), 20 - ok);
    let RequestState::Failed(reason) = &dropped[0].state else {
        unreachable!()
    };
    assert!(reason.contains("50% failure rate"), "{reason}");

    // The same seed fails the same requests.
    let again = harness("cond-fail-again", &pki, |c| c.conditions_seed = Some(42)).await;
    again
        .engine
        .set_conditions(
            &again.device,
            Some(Conditions {
                failure_percent: 50,
                ..conditions("Lossy")
            }),
        )
        .await
        .unwrap();
    let mut repeated = Vec::new();
    for _ in 0..20 {
        repeated.push(
            get(
                again.port,
                &format!("http://{origin}/echo"),
                &origin.to_string(),
            )
            .await
            .is_ok(),
        );
    }
    assert_eq!(repeated, outcomes);
}

#[tokio::test]
async fn offline_resets_new_connections_and_closes_open_ones_until_lifted() {
    let pki = pki("cond-offline");
    let h = harness("cond-offline", &pki, |_| {}).await;
    let origin = http_origin().await;
    // A tunnel that is open when the device goes offline.
    let mut open = connect_tunnel(h.port, &origin.to_string()).await;
    h.engine
        .set_conditions(
            &h.device,
            Some(Conditions {
                offline: true,
                ..conditions("Offline")
            }),
        )
        .await
        .unwrap();
    assert!(is_cut_off(&mut open).await, "the open tunnel was closed");

    // New plain requests fail at once.
    let start = Instant::now();
    let result = get(
        h.port,
        &format!("http://{origin}/echo"),
        &origin.to_string(),
    )
    .await;
    assert!(result.is_err(), "{result:?}");
    assert!(start.elapsed() < Duration::from_millis(500));

    // So do new tunnels.
    let mut stream = TcpStream::connect(("127.0.0.1", h.port)).await.unwrap();
    let _ = stream
        .write_all(format!("CONNECT {origin} HTTP/1.1\r\nHost: {origin}\r\n\r\n").as_bytes())
        .await;
    assert!(is_cut_off(&mut stream).await);

    // Lifting it restores traffic.
    h.engine.set_conditions(&h.device, None).await.unwrap();
    let got = get(
        h.port,
        &format!("http://{origin}/echo"),
        &origin.to_string(),
    )
    .await;
    assert_eq!(got.unwrap(), 0);
    assert!(h.engine.status(&h.device).conditions.is_none());
}

#[tokio::test]
async fn offline_for_some_hosts_leaves_the_others_untouched() {
    let pki = pki("cond-scoped");
    let h = harness("cond-scoped", &pki, |_| {}).await;
    let origin = http_origin().await;
    let port = origin.port();
    h.engine
        .set_conditions(
            &h.device,
            Some(Conditions {
                offline: true,
                hosts: vec!["localhost".into()],
                ..conditions("Offline")
            }),
        )
        .await
        .unwrap();
    // Covered: the request is recorded as failed and the connection reset.
    let start = Instant::now();
    let covered = get(
        h.port,
        &format!("http://localhost:{port}/echo"),
        &format!("localhost:{port}"),
    )
    .await;
    assert!(covered.is_err(), "{covered:?}");
    assert!(start.elapsed() < Duration::from_millis(500));
    let r = h.wait_for("offline", failed).await;
    let RequestState::Failed(reason) = &r.state else {
        unreachable!()
    };
    assert!(reason.starts_with("Offline"), "{reason}");
    assert_eq!(r.host, "localhost");

    // Not covered: passes as if nothing were set, and is not marked.
    let start = Instant::now();
    let other = get(
        h.port,
        &format!("http://127.0.0.1:{port}/big?n=200000"),
        &format!("127.0.0.1:{port}"),
    )
    .await;
    assert_eq!(other.unwrap(), 200_000);
    assert!(start.elapsed() < Duration::from_millis(500));
    let r = h
        .wait_for("unaffected", |r| r.host == "127.0.0.1" && completed(r))
        .await;
    assert_eq!(r.conditions, None);

    // A tunnel to a covered host is refused too.
    let mut stream = TcpStream::connect(("127.0.0.1", h.port)).await.unwrap();
    let _ = stream
        .write_all(
            format!("CONNECT localhost:{port} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes(),
        )
        .await;
    assert!(is_cut_off(&mut stream).await);
    let tunnel = h
        .wait_for("refused tunnel", |r| r.kind == RequestKind::Tunnel)
        .await;
    assert!(failed(&tunnel));
}

#[tokio::test]
async fn conditions_need_capture_and_end_with_it() {
    let pki = pki("cond-life");
    let h = harness("cond-life", &pki, |_| {}).await;
    let slow = Conditions {
        latency: Duration::from_millis(100),
        ..conditions("3G")
    };
    assert!(matches!(
        h.engine
            .set_conditions("someone-else", Some(slow.clone()))
            .await,
        Err(Error::NotCapturing)
    ));
    assert!(matches!(
        h.engine
            .set_conditions(
                &h.device,
                Some(Conditions {
                    failure_percent: 120,
                    ..slow.clone()
                })
            )
            .await,
        Err(Error::InvalidConditions(_))
    ));
    h.engine
        .set_conditions(&h.device, Some(slow.clone()))
        .await
        .unwrap();
    assert_eq!(h.engine.status(&h.device).conditions, Some(slow));
    // Conditions that change nothing are no conditions.
    h.engine
        .set_conditions(&h.device, Some(conditions("Wi-Fi")))
        .await
        .unwrap();
    assert_eq!(h.engine.status(&h.device).conditions, None);
    h.engine
        .set_conditions(
            &h.device,
            Some(Conditions {
                offline: true,
                ..conditions("Offline")
            }),
        )
        .await
        .unwrap();
    h.engine.stop(&h.device).await;
    assert_eq!(h.engine.status(&h.device).conditions, None);
    // Capture starts again with nothing applied.
    let port = h
        .engine
        .start_with_port(&h.device, tether_net::Bind::Loopback, Some(0))
        .await
        .unwrap();
    let origin = http_origin().await;
    assert!(
        get(port, &format!("http://{origin}/echo"), &origin.to_string())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn offline_for_every_host_records_what_was_attempted() {
    let pki = pki("cond-offline-log");
    let h = harness("cond-offline-log", &pki, |_| {}).await;
    h.engine
        .set_conditions(
            &h.device,
            Some(Conditions {
                offline: true,
                ..conditions("Offline")
            }),
        )
        .await
        .unwrap();

    // A tunnel is recorded by its host and port, and still fails fast.
    let start = Instant::now();
    let mut stream = TcpStream::connect(("127.0.0.1", h.port)).await.unwrap();
    let _ = stream
        .write_all(b"CONNECT api.example.test:8443 HTTP/1.1\r\nHost: api.example.test:8443\r\n\r\n")
        .await;
    assert!(is_cut_off(&mut stream).await);
    assert!(start.elapsed() < Duration::from_millis(500));
    let tunnel = h
        .wait_for("offline tunnel", |r| r.kind == RequestKind::Tunnel)
        .await;
    assert_eq!(tunnel.host, "api.example.test");
    assert_eq!(tunnel.url, "https://api.example.test:8443");
    let RequestState::Failed(reason) = &tunnel.state else {
        panic!("{tunnel:?}")
    };
    assert!(reason.starts_with("Offline"), "{reason}");
    assert_eq!(tunnel.conditions.as_deref(), Some("Offline"));
    assert!(tunnel.finished_at.is_some());

    // A plain request is recorded with its headers; its body is not read.
    let start = Instant::now();
    let mut stream = TcpStream::connect(("127.0.0.1", h.port)).await.unwrap();
    let _ = stream
        .write_all(
            b"POST http://shop.example.test/cart?x=1 HTTP/1.1\r\nHost: shop.example.test\r\nX-Trace: 7\r\nContent-Length: 5\r\n\r\nhello",
        )
        .await;
    assert!(is_cut_off(&mut stream).await);
    assert!(start.elapsed() < Duration::from_millis(500));
    let request = h
        .wait_for("offline request", |r| r.kind == RequestKind::Http)
        .await;
    assert_eq!(request.method, "POST");
    assert_eq!(request.url, "http://shop.example.test/cart?x=1");
    assert_eq!(request.host, "shop.example.test");
    assert_eq!(request.request_header("x-trace"), Some("7"));
    assert_eq!(request.request_body_size, 0);
    assert!(failed(&request));
    assert_eq!(request.conditions.as_deref(), Some("Offline"));

    // A client that says nothing is closed without a record, and quickly.
    let before = h.engine.requests(&h.device).len();
    let start = Instant::now();
    let mut silent = TcpStream::connect(("127.0.0.1", h.port)).await.unwrap();
    assert!(is_cut_off(&mut silent).await);
    assert!(start.elapsed() < Duration::from_millis(600));
    assert_eq!(h.engine.requests(&h.device).len(), before);
}
