//! End-to-end tests: real origins, real clients, the proxy in between.

mod common;

use std::time::{Duration, Instant};

use futures_util::future::join_all;
use http::{HeaderValue, Request as HttpRequest};
use http_body_util::BodyExt;
use tether_net::{
    Bind, BodyPart, CertificateTrust, Conditions, Engine, EngineConfig, Event, ProxyCredentials,
    RequestKind, RequestState,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use common::*;

fn completed(r: &tether_net::Request) -> bool {
    r.state == RequestState::Completed
}

fn failed(r: &tether_net::Request) -> bool {
    matches!(r.state, RequestState::Failed(_))
}

#[tokio::test]
async fn http_get_and_post_are_forwarded_and_recorded() {
    let pki = pki("http");
    let h = harness("http", &pki, |_| {}).await;
    let origin = http_origin().await;
    let mut client = proxy_client(h.port).await;

    let get = HttpRequest::get(format!("http://{origin}/echo?x=1"))
        .header("host", origin.to_string())
        .header("x-custom", "one")
        .body(full(""))
        .unwrap();
    let response = client.send_request(get).await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["x-method"], "GET");
    body_bytes(response).await;

    let post = HttpRequest::post(format!("http://{origin}/echo"))
        .header("host", origin.to_string())
        .header("content-type", "application/json")
        .header("proxy-connection", "keep-alive")
        .body(full(r#"{"hello":"world"}"#))
        .unwrap();
    let response = client.send_request(post).await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(body_bytes(response).await, r#"{"hello":"world"}"#);

    let r = h
        .wait_for("POST", |r| r.method == "POST" && completed(r))
        .await;
    assert_eq!(r.kind, RequestKind::Http);
    assert_eq!(r.url, format!("http://{origin}/echo"));
    assert_eq!(r.host, "127.0.0.1");
    assert_eq!(r.http_version.as_deref(), Some("HTTP/1.1"));
    assert_eq!(r.status, Some(200));
    assert_eq!(r.request_body_size, 17);
    assert_eq!(r.response_body_size, 17);
    assert!(r.responded_at.is_some() && r.finished_at.is_some());
    assert_eq!(r.request_header("Content-Type"), Some("application/json"));
    let body = h.engine.body(r.id, BodyPart::Request).unwrap();
    assert_eq!(body.data, br#"{"hello":"world"}"#);
    assert_eq!(body.content_type.as_deref(), Some("application/json"));
    let get = h
        .wait_for("GET", |r| r.method == "GET" && completed(r))
        .await;
    assert!(get.id < r.id);
    assert_eq!(get.request_header("x-custom"), Some("one"));
    assert!(h.engine.body(get.id, BodyPart::Request).is_none());
    assert!(h.engine.status(&h.device).has_seen_traffic);
}

#[tokio::test]
async fn https_http1_keeps_http1_both_ways() {
    let pki = pki("h1");
    let h = harness("h1", &pki, |_| {}).await;
    let origin = tls_origin(&pki, &[b"http/1.1"]).await;
    let authority = format!("localhost:{}", origin.port());
    let roots = [h.tether_root()];
    // The client offers h2 too; the server only speaks HTTP/1.1, so the client gets HTTP/1.1.
    let (mut client, alpn) = https_client(
        h.port,
        &authority,
        "localhost",
        &roots,
        &[b"h2", b"http/1.1"],
    )
    .await;
    assert_eq!(alpn.as_deref(), Some(&b"http/1.1"[..]));

    let req = https_request(&client, "GET", &authority, "/echo", b"");
    let response = client.send(req).await;
    assert_eq!(response.headers()["x-version"], "HTTP/1.1");
    body_bytes(response).await;
    let req = https_request(&client, "POST", &authority, "/echo", b"posted over tls");
    let response = client.send(req).await;
    assert_eq!(body_bytes(response).await, "posted over tls");

    let r = h
        .wait_for("POST", |r| r.method == "POST" && completed(r))
        .await;
    assert_eq!(r.url, format!("https://{authority}/echo"));
    assert_eq!(r.http_version.as_deref(), Some("HTTP/1.1"));
    assert_eq!(
        h.engine.body(r.id, BodyPart::Response).unwrap().data,
        b"posted over tls"
    );
    assert_eq!(
        h.engine.status(&h.device).certificate_trust,
        CertificateTrust::Trusted
    );
}

#[tokio::test]
async fn https_http2_stays_http2_and_http1_clients_stay_http1() {
    let pki = pki("h2");
    let h = harness("h2", &pki, |_| {}).await;
    let origin = tls_origin(&pki, &[b"h2", b"http/1.1"]).await;
    let authority = format!("localhost:{}", origin.port());
    let roots = [h.tether_root()];

    let (mut client, alpn) = https_client(
        h.port,
        &authority,
        "localhost",
        &roots,
        &[b"h2", b"http/1.1"],
    )
    .await;
    assert_eq!(alpn.as_deref(), Some(&b"h2"[..]));
    let req = https_request(&client, "POST", &authority, "/echo", b"h2 body");
    let response = client.send(req).await;
    assert_eq!(response.version(), http::Version::HTTP_2);
    assert_eq!(response.headers()["x-version"], "HTTP/2.0");
    assert_eq!(body_bytes(response).await, "h2 body");
    let r = h
        .wait_for("h2 POST", |r| r.method == "POST" && completed(r))
        .await;
    assert_eq!(r.http_version.as_deref(), Some("HTTP/2"));
    assert_eq!(r.url, format!("https://{authority}/echo"));
    assert_eq!(r.request_body_size, 7);

    // A client that only offers HTTP/1.1 to the same server gets HTTP/1.1 end to end.
    let (mut client, alpn) =
        https_client(h.port, &authority, "localhost", &roots, &[b"http/1.1"]).await;
    assert_eq!(alpn.as_deref(), Some(&b"http/1.1"[..]));
    let req = https_request(&client, "GET", &authority, "/echo", b"");
    let response = client.send(req).await;
    assert_eq!(response.headers()["x-version"], "HTTP/1.1");
    body_bytes(response).await;
}

#[tokio::test]
async fn http2_streams_run_concurrently() {
    let pki = pki("conc");
    let h = harness("conc", &pki, |_| {}).await;
    let origin = tls_origin(&pki, &[b"h2"]).await;
    let authority = format!("localhost:{}", origin.port());
    let (client, _) = https_client(
        h.port,
        &authority,
        "localhost",
        &[h.tether_root()],
        &[b"h2"],
    )
    .await;
    let Client::H2(sender) = client else {
        panic!("expected HTTP/2")
    };
    // Each /slow response takes about 1.4 seconds; ten in a row would take 14.
    let started = Instant::now();
    let requests = (0..10).map(|i| {
        let mut sender = sender.clone();
        let authority = authority.clone();
        async move {
            let req = HttpRequest::get(format!("https://{authority}/slow?i={i}"))
                .version(http::Version::HTTP_2)
                .body(full(""))
                .unwrap();
            let response = sender.send_request(req).await.unwrap();
            body_bytes(response).await
        }
    });
    let bodies = join_all(requests).await;
    assert!(bodies.iter().all(|b| b == "first\nsecond\nthird\n"));
    assert!(
        started.elapsed() < Duration::from_secs(6),
        "took {:?}",
        started.elapsed()
    );
    for i in 0..10 {
        h.wait_for("each stream", |r| {
            r.url.ends_with(&format!("/slow?i={i}")) && completed(r)
        })
        .await;
    }
}

#[tokio::test]
async fn chunked_and_encoded_bodies_are_decoded() {
    let pki = pki("enc");
    let h = harness("enc", &pki, |_| {}).await;
    let origin = tls_origin(&pki, &[b"h2", b"http/1.1"]).await;
    let authority = format!("localhost:{}", origin.port());
    for alpn in [&b"h2"[..], &b"http/1.1"[..]] {
        let (mut client, _) =
            https_client(h.port, &authority, "localhost", &[h.tether_root()], &[alpn]).await;
        for path in ["/gzip", "/br", "/chunked"] {
            let req = https_request(&client, "GET", &authority, path, b"");
            let response = client.send(req).await;
            assert_eq!(response.status(), 200);
            body_bytes(response).await;
        }
    }
    let gzip = h
        .wait_for("gzip", |r| r.url.ends_with("/gzip") && completed(r))
        .await;
    let body = h.engine.body(gzip.id, BodyPart::Response).unwrap();
    assert_eq!(body.data, b"hello gzip ".repeat(100));
    assert!(!body.is_truncated);
    assert!(
        gzip.response_body_size < 1100,
        "size counts the encoded bytes"
    );
    assert_eq!(body.content_type.as_deref(), Some("text/plain"));

    let br = h
        .wait_for("br", |r| r.url.ends_with("/br") && completed(r))
        .await;
    assert_eq!(
        h.engine.body(br.id, BodyPart::Response).unwrap().data,
        b"hello brotli ".repeat(100)
    );

    let chunked = h
        .wait_for("chunked h1", |r| {
            r.url.ends_with("/chunked")
                && completed(r)
                && r.http_version.as_deref() == Some("HTTP/1.1")
        })
        .await;
    assert_eq!(
        h.engine.body(chunked.id, BodyPart::Response).unwrap().data,
        b"chunk0;chunk1;chunk2;chunk3;chunk4;"
    );
    assert_eq!(chunked.response_body_size, 35);
}

#[tokio::test]
async fn bodies_over_the_limit_reach_the_client_whole_and_are_kept_truncated() {
    let pki = pki("limit");
    let h = harness("limit", &pki, |c| c.max_body_bytes = 1000).await;
    let origin = http_origin().await;
    let mut client = proxy_client(h.port).await;
    let req = HttpRequest::get(format!("http://{origin}/big?n=50000"))
        .header("host", origin.to_string())
        .body(full(""))
        .unwrap();
    let response = client.send_request(req).await.unwrap();
    let data = body_bytes(response).await;
    let expected: Vec<u8> = (0..50000usize).map(|i| (i % 251) as u8).collect();
    assert_eq!(&data[..], &expected[..]);

    let r = h.wait_for("big", completed).await;
    assert_eq!(r.response_body_size, 50000);
    let body = h.engine.body(r.id, BodyPart::Response).unwrap();
    assert!(body.is_truncated);
    assert_eq!(body.data, &expected[..1000]);
}

#[tokio::test]
async fn streaming_responses_flow_before_they_end() {
    let pki = pki("slow");
    let h = harness("slow", &pki, |_| {}).await;
    let mut events = h.engine.subscribe(&h.device);
    let origin = http_origin().await;
    let mut client = proxy_client(h.port).await;
    let req = HttpRequest::get(format!("http://{origin}/slow"))
        .header("host", origin.to_string())
        .body(full(""))
        .unwrap();
    let started = Instant::now();
    let response = client.send_request(req).await.unwrap();
    let mut body = response.into_body();
    let first = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert_eq!(first, "first\n");
    assert!(
        started.elapsed() < Duration::from_millis(600),
        "first chunk took {:?}",
        started.elapsed()
    );
    // While the body is still coming, the request is receiving.
    let r = h
        .wait_for("receiving", |r| r.state == RequestState::Receiving)
        .await;
    assert_eq!(r.status, Some(200));
    let rest = body.collect().await.unwrap().to_bytes();
    assert_eq!(rest, "second\nthird\n");
    h.wait_for("completed", completed).await;

    let mut states = Vec::new();
    while let Some(event) = events.try_next() {
        if let Event::Request(r) = event {
            states.push(r.state);
        }
    }
    assert_eq!(states.first(), Some(&RequestState::Pending));
    assert!(states.contains(&RequestState::Receiving));
    assert_eq!(states.last(), Some(&RequestState::Completed));
}

#[tokio::test]
async fn trailers_pass_through() {
    let pki = pki("trailers");
    let h = harness("trailers", &pki, |_| {}).await;
    let origin = tls_origin(&pki, &[b"h2"]).await;
    let authority = format!("localhost:{}", origin.port());
    let (mut client, _) = https_client(
        h.port,
        &authority,
        "localhost",
        &[h.tether_root()],
        &[b"h2"],
    )
    .await;
    let mut req = https_request(&client, "POST", &authority, "/trailers", b"");
    req.headers_mut()
        .insert("te", HeaderValue::from_static("trailers"));
    req.headers_mut()
        .insert("content-type", HeaderValue::from_static("application/grpc"));
    let response = client.send(req).await;
    let collected = response.into_body().collect().await.unwrap();
    let trailers = collected.trailers().cloned().expect("trailers");
    assert_eq!(trailers["grpc-status"], "0");
    assert_eq!(trailers["grpc-message"], "fine");
    assert_eq!(collected.to_bytes(), "payload");
    h.wait_for("trailers", completed).await;
}

#[tokio::test]
async fn unreachable_servers_get_502_and_a_failed_record() {
    let pki = pki("refused");
    let h = harness("refused", &pki, |_| {}).await;
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };

    let mut client = proxy_client(h.port).await;
    let req = HttpRequest::get(format!("http://127.0.0.1:{closed}/"))
        .header("host", format!("127.0.0.1:{closed}"))
        .body(full(""))
        .unwrap();
    let response = client.send_request(req).await.unwrap();
    assert_eq!(response.status(), 502);
    let text = body_bytes(response).await;
    assert!(
        String::from_utf8_lossy(&text).contains("refused the connection"),
        "{text:?}"
    );
    let r = h.wait_for("http failure", failed).await;
    assert!(matches!(&r.state, RequestState::Failed(reason) if reason.contains("refused")));

    // HTTPS: the client's handshake still completes, and the request gets the 502.
    let authority = format!("127.0.0.1:{closed}");
    let (mut client, _) = https_client(
        h.port,
        &authority,
        "127.0.0.1",
        &[h.tether_root()],
        &[b"h2", b"http/1.1"],
    )
    .await;
    let req = https_request(&client, "GET", &authority, "/x", b"");
    let response = client.send(req).await;
    assert_eq!(response.status(), 502);
    h.wait_for("https failure", |r| {
        failed(r) && r.url.starts_with("https://")
    })
    .await;
}

#[tokio::test]
async fn servers_with_untrusted_certificates_get_502() {
    let trusted = pki("trusted");
    let other = pki("other");
    let h = harness("untrusted", &trusted, |_| {}).await;
    let origin = tls_origin(&other, &[b"http/1.1"]).await;
    let authority = format!("localhost:{}", origin.port());
    let (mut client, _) = https_client(
        h.port,
        &authority,
        "localhost",
        &[h.tether_root()],
        &[b"http/1.1"],
    )
    .await;
    let req = https_request(&client, "GET", &authority, "/echo", b"");
    let response = client.send(req).await;
    assert_eq!(response.status(), 502);
    let text = String::from_utf8_lossy(&body_bytes(response).await).into_owned();
    assert!(text.contains("isn't trusted"), "{text}");
    let r = h.wait_for("failed", failed).await;
    assert_eq!(r.kind, RequestKind::Http);
    assert!(matches!(&r.state, RequestState::Failed(reason) if reason.contains("isn't trusted")));
}

#[tokio::test]
async fn a_client_that_refuses_the_certificate_leaves_a_tunnel_entry() {
    let pki = pki("reject");
    let h = harness("reject", &pki, |_| {}).await;
    let origin = tls_origin(&pki, &[b"http/1.1"]).await;
    let authority = format!("localhost:{}", origin.port());
    let mut status = h.engine.status_updates(&h.device);
    assert_eq!(
        status.next().await.unwrap().certificate_trust,
        CertificateTrust::Unknown
    );

    // Trusts only the test root, not Tether's.
    let result = tls_through(
        h.port,
        &authority,
        "localhost",
        std::slice::from_ref(&pki.root_der),
        &[b"http/1.1"],
    )
    .await;
    assert!(result.is_err());
    let r = h
        .wait_for("tunnel", |r| r.kind == RequestKind::Tunnel)
        .await;
    assert_eq!(r.method, "CONNECT");
    assert_eq!(r.url, format!("https://localhost:{}", origin.port()));
    assert!(
        matches!(&r.state, RequestState::Failed(reason) if reason.contains("refused Tether's certificate"))
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let s = tokio::time::timeout(Duration::from_secs(5), status.next())
            .await
            .unwrap()
            .unwrap();
        if s.certificate_trust == CertificateTrust::Rejected {
            assert!(s.has_seen_traffic);
            break;
        }
        assert!(Instant::now() < deadline);
    }
}

#[tokio::test]
async fn pinned_hosts_pass_through_once_the_device_trusts_tether() {
    let pki = pki("pin");
    let h = harness("pin", &pki, |_| {}).await;
    let origin = tls_origin(&pki, &[b"http/1.1"]).await;
    let port = origin.port();
    let roots_tether = [h.tether_root()];
    let roots_origin = [pki.root_der.clone()];

    // Before trust: refusals keep being intercepted.
    for _ in 0..2 {
        assert!(
            tls_through(
                h.port,
                &format!("127.0.0.1:{port}"),
                "127.0.0.1",
                &roots_origin,
                &[]
            )
            .await
            .is_err()
        );
    }
    // Trust established through another host name.
    let (mut client, _) = https_client(
        h.port,
        &format!("localhost:{port}"),
        "localhost",
        &roots_tether,
        &[],
    )
    .await;
    let req = https_request(&client, "GET", &format!("localhost:{port}"), "/echo", b"");
    body_bytes(client.send(req).await).await;
    assert_eq!(
        h.engine.status(&h.device).certificate_trust,
        CertificateTrust::Trusted
    );

    // An app that pins 127.0.0.1: two refusals in a row...
    for _ in 0..2 {
        assert!(
            tls_through(
                h.port,
                &format!("127.0.0.1:{port}"),
                "127.0.0.1",
                &roots_origin,
                &[]
            )
            .await
            .is_err()
        );
    }
    // ...and the next connection reaches the real server, unread.
    let (mut client, _) = https_client(
        h.port,
        &format!("127.0.0.1:{port}"),
        "127.0.0.1",
        &roots_origin,
        &[],
    )
    .await;
    let req = https_request(
        &client,
        "POST",
        &format!("127.0.0.1:{port}"),
        "/echo",
        b"pinned",
    );
    assert_eq!(body_bytes(client.send(req).await).await, "pinned");
    drop(client);
    let r = h
        .wait_for("pass-through tunnel", |r| {
            r.kind == RequestKind::Tunnel && completed(r)
        })
        .await;
    assert_eq!(r.host, "127.0.0.1");
    assert!(r.request_body_size > 0 && r.response_body_size > 0);
    let refusals = h
        .engine
        .requests(&h.device)
        .into_iter()
        .filter(|r| r.kind == RequestKind::Tunnel && failed(r))
        .count();
    assert_eq!(refusals, 4);

    // Starting capture again forgets the pin.
    h.engine.stop(&h.device).await;
    h.engine.start(&h.device, Bind::Loopback).await.unwrap();
    assert_eq!(
        h.engine.status(&h.device).certificate_trust,
        CertificateTrust::Unknown
    );
    assert!(
        tls_through(
            h.port,
            &format!("127.0.0.1:{port}"),
            "127.0.0.1",
            &roots_origin,
            &[]
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn pass_through_suffixes_are_never_intercepted() {
    let pki = pki("suffix");
    let h = harness("suffix", &pki, |c| {
        c.pass_through_suffixes.push("localhost".into())
    })
    .await;
    let origin = tls_origin(&pki, &[b"http/1.1"]).await;
    let authority = format!("localhost:{}", origin.port());
    // The client sees the origin's own certificate.
    let (mut client, _) = https_client(
        h.port,
        &authority,
        "localhost",
        std::slice::from_ref(&pki.root_der),
        &[b"http/1.1"],
    )
    .await;
    let req = https_request(&client, "GET", &authority, "/echo", b"");
    assert_eq!(client.send(req).await.status(), 200);
    drop(client);
    let r = h
        .wait_for("tunnel", |r| r.kind == RequestKind::Tunnel && completed(r))
        .await;
    assert_eq!(r.url, format!("https://{authority}"));
    assert!(r.response_body_size > 0);
    assert!(
        !h.engine
            .requests(&h.device)
            .iter()
            .any(|r| r.kind == RequestKind::Http)
    );
    // Apple hosts are on the default list.
    assert!(
        EngineConfig::new("/tmp")
            .pass_through_suffixes
            .contains(&"apple.com".to_owned())
    );
}

#[tokio::test]
async fn plain_http_inside_a_tunnel_is_read() {
    let pki = pki("plain-tunnel");
    let h = harness("plain-tunnel", &pki, |_| {}).await;
    let origin = http_origin().await;
    let tunnel = connect_tunnel(h.port, &origin.to_string()).await;
    let (mut sender, conn) =
        hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(tunnel))
            .await
            .unwrap();
    tokio::spawn(conn);
    let req = HttpRequest::post("/echo")
        .header("host", origin.to_string())
        .body(full("inside"))
        .unwrap();
    assert_eq!(
        body_bytes(sender.send_request(req).await.unwrap()).await,
        "inside"
    );
    let r = h.wait_for("http in tunnel", completed).await;
    assert_eq!(r.url, format!("http://{origin}/echo"));
    assert_eq!(r.kind, RequestKind::Http);
}

#[tokio::test]
async fn websockets_are_spliced_and_recorded() {
    let pki = pki("ws");
    let h = harness("ws", &pki, |_| {}).await;

    // ws:// as an absolute-form request to the proxy.
    let origin = ws_origin(None).await;
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", h.port))
        .await
        .unwrap();
    stream
        .write_all(
            format!(
                "GET http://{origin}/chat HTTP/1.1\r\nHost: {origin}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                 Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let head = read_head(&mut stream).await;
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");
    let mut ws = tokio_tungstenite::WebSocketStream::from_raw_socket(
        stream,
        tokio_tungstenite::tungstenite::protocol::Role::Client,
        None,
    )
    .await;
    assert_eq!(ws_round_trip(&mut ws, "hello").await, "hello");
    assert_eq!(ws_round_trip(&mut ws, "again").await, "again");
    let r = h
        .wait_for("ws open", |r| r.kind == RequestKind::WebSocket)
        .await;
    assert_eq!(r.url, format!("ws://{origin}/chat"));
    assert_eq!(r.status, Some(101));
    assert_eq!(r.state, RequestState::Receiving);
    drop(ws);
    h.wait_for("ws closed", |r| {
        r.kind == RequestKind::WebSocket && completed(r)
    })
    .await;

    // wss:// through a CONNECT tunnel that Tether decrypts.
    let origin = ws_origin(Some(&pki)).await;
    let authority = format!("localhost:{}", origin.port());
    let tls = tls_through(
        h.port,
        &authority,
        "localhost",
        &[h.tether_root()],
        &[b"http/1.1"],
    )
    .await
    .unwrap();
    let (mut ws, response) =
        tokio_tungstenite::client_async(format!("wss://{authority}/secure"), tls)
            .await
            .unwrap();
    assert_eq!(response.status(), 101);
    assert_eq!(ws_round_trip(&mut ws, "secret").await, "secret");
    h.wait_for("wss", |r| {
        r.url == format!("wss://{authority}/secure") && r.status == Some(101)
    })
    .await;
}

#[tokio::test]
async fn the_setup_page_serves_the_certificate() {
    let pki = pki("setup");
    let h = harness("setup", &pki, |_| {}).await;
    let mut client = proxy_client(h.port).await;
    let page = client
        .send_request(
            HttpRequest::get("/")
                .header("host", "x")
                .body(full(""))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(page.status(), 200);
    assert!(
        page.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    assert!(String::from_utf8_lossy(&body_bytes(page).await).contains("/tether-ca.cer"));

    let mut statuses = h.engine.status_updates(&h.device);
    assert!(!statuses.next().await.unwrap().has_downloaded_certificate);
    let cer = client
        .send_request(
            HttpRequest::get("/tether-ca.cer")
                .header("host", "x")
                .body(full(""))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cer.headers()["content-type"], "application/x-x509-ca-cert");
    let der = body_bytes(cer).await;
    assert_eq!(der.to_vec(), h.engine.root_certificate_der().unwrap());
    let after = tokio::time::timeout(Duration::from_secs(5), statuses.next())
        .await
        .unwrap()
        .unwrap();
    assert!(after.has_downloaded_certificate);
    let (_, cert) = x509_parser::parse_x509_certificate(&der).unwrap();
    assert!(cert.basic_constraints().unwrap().unwrap().value.ca);
    assert!(cert.is_ca());

    let pem = client
        .send_request(
            HttpRequest::get("/tether-ca.pem")
                .header("host", "x")
                .body(full(""))
                .unwrap(),
        )
        .await
        .unwrap();
    let pem = body_bytes(pem).await;
    assert!(pem.starts_with(b"-----BEGIN CERTIFICATE-----"));
    assert_eq!(
        std::fs::read(h.engine.root_certificate_path().unwrap()).unwrap(),
        pem.to_vec()
    );
    let missing = client
        .send_request(
            HttpRequest::get("/nope")
                .header("host", "x")
                .body(full(""))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);
    // None of it is recorded, and it is not device traffic.
    assert!(h.engine.requests(&h.device).is_empty());
    assert!(!h.engine.status(&h.device).has_seen_traffic);
    assert!(h.engine.status(&h.device).has_downloaded_certificate);
    // Starting capture again forgets the download.
    h.engine.stop(&h.device).await;
    assert!(h.engine.status(&h.device).has_downloaded_certificate);
    h.engine.start(&h.device, Bind::Loopback).await.unwrap();
    assert!(!h.engine.status(&h.device).has_downloaded_certificate);
}

#[tokio::test]
async fn the_ring_evicts_the_oldest_with_events() {
    let pki = pki("ring");
    let h = harness("ring", &pki, |c| c.max_requests_per_device = 3).await;
    let mut events = h.engine.subscribe(&h.device);
    let origin = http_origin().await;
    let mut client = proxy_client(h.port).await;
    for i in 0..5 {
        let req = HttpRequest::get(format!("http://{origin}/echo?i={i}"))
            .header("host", origin.to_string())
            .body(full(""))
            .unwrap();
        body_bytes(client.send_request(req).await.unwrap()).await;
        h.wait_for("done", |r| {
            r.url.ends_with(&format!("i={i}")) && completed(r)
        })
        .await;
    }
    let kept = h.engine.requests(&h.device);
    assert_eq!(kept.len(), 3);
    assert!(kept[0].url.ends_with("i=2"));
    let mut removed = Vec::new();
    let mut started = Vec::new();
    while let Some(event) = events.try_next() {
        match event {
            Event::Removed(ids) => removed.extend(ids),
            Event::Request(r) if r.state == RequestState::Pending => started.push(r.id),
            _ => {}
        }
    }
    assert_eq!(removed, started[..2].to_vec());
    assert!(h.engine.body(started[0], BodyPart::Response).is_none());
}

#[tokio::test]
async fn subscriptions_start_with_a_snapshot_and_clear_resends_it() {
    let pki = pki("subs");
    let h = harness("subs", &pki, |_| {}).await;
    let origin = http_origin().await;
    let mut client = proxy_client(h.port).await;
    let req = HttpRequest::get(format!("http://{origin}/echo?first"))
        .header("host", origin.to_string())
        .body(full(""))
        .unwrap();
    body_bytes(client.send_request(req).await.unwrap()).await;
    let first = h.wait_for("first", completed).await;

    let mut events = h.engine.subscribe(&h.device);
    match events.next().await.unwrap() {
        Event::Snapshot(requests) => assert_eq!(requests, vec![first.clone()]),
        other => panic!("expected a snapshot, got {other:?}"),
    }
    let req = HttpRequest::post(format!("http://{origin}/echo?second"))
        .header("host", origin.to_string())
        .body(full("abc"))
        .unwrap();
    body_bytes(client.send_request(req).await.unwrap()).await;
    let second = h
        .wait_for("second", |r| r.id != first.id && completed(r))
        .await;
    let mut seen = Vec::new();
    while let Some(event) = events.try_next() {
        match event {
            Event::Request(r) => {
                assert_eq!(r.id, second.id);
                seen.push(r.state);
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(seen.first(), Some(&RequestState::Pending));
    assert_eq!(seen.last(), Some(&RequestState::Completed));
    let receiving_at = seen
        .iter()
        .position(|s| *s == RequestState::Receiving)
        .unwrap();
    assert!(
        seen[..receiving_at]
            .iter()
            .all(|s| *s == RequestState::Pending)
    );

    h.engine.clear(&h.device);
    assert_eq!(events.next().await, Some(Event::Snapshot(Vec::new())));
    assert!(h.engine.requests(&h.device).is_empty());
    assert!(h.engine.request(second.id).is_none());
}

#[tokio::test]
async fn a_guests_proxy_does_not_lead_to_this_macs_loopback() {
    let pki = pki("guest");
    let h = harness("guest", &pki, |_| {}).await;
    let origin = http_origin().await;
    let port = h
        .engine
        .start_with_port(&h.device, Bind::Guest, Some(0))
        .await
        .unwrap();
    let mut client = proxy_client(port).await;
    let req = HttpRequest::get(format!("http://{origin}/"))
        .header("host", origin.to_string())
        .body(full(""))
        .unwrap();
    let response = client.send_request(req).await.unwrap();
    assert_eq!(response.status(), 502);
    let text = body_bytes(response).await;
    assert!(
        String::from_utf8_lossy(&text).contains("own loopback address"),
        "{text:?}"
    );
}

/// `Proxy-Authorization` for a user name and password.
fn basic(user: &str, password: &str) -> String {
    use base64::Engine as _;
    let pair = format!("{user}:{password}");
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(pair)
    )
}

#[tokio::test]
async fn a_proxy_with_a_password_serves_only_clients_that_send_it() {
    let pki = pki("password");
    let h = harness("password", &pki, |_| {}).await;
    let origin = http_origin().await;
    let credentials = ProxyCredentials::new("tether", "correct horse").unwrap();
    let port = h
        .engine
        .start_protected(&h.device, Bind::Lan, Some(0), credentials.clone())
        .await
        .unwrap();
    let get = |authorization: Option<String>| {
        let mut req =
            HttpRequest::get(format!("http://{origin}/chunked")).header("host", origin.to_string());
        if let Some(authorization) = authorization {
            req = req.header("proxy-authorization", authorization);
        }
        req.body(full("")).unwrap()
    };

    // Without the password, or with a wrong one, nothing is sent on or recorded.
    let mut client = proxy_client(port).await;
    for wrong in [None, Some(basic("tether", "wrong horse"))] {
        let response = client.send_request(get(wrong)).await.unwrap();
        assert_eq!(response.status(), 407);
        assert_eq!(
            response.headers()["proxy-authenticate"],
            "Basic realm=\"Tether\", charset=\"UTF-8\""
        );
        body_bytes(response).await;
    }
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    stream
        .write_all(format!("CONNECT {origin} HTTP/1.1\r\nHost: {origin}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let head = read_head(&mut stream).await;
    assert!(head.starts_with("HTTP/1.1 407"), "{head}");
    assert!(h.engine.requests(&h.device).is_empty());
    assert!(!h.engine.status(&h.device).has_seen_traffic);

    // The setup page hands out only the public certificate, so it needs no password.
    let page = HttpRequest::get("/tether-ca.pem")
        .header("host", format!("127.0.0.1:{port}"))
        .body(full(""))
        .unwrap();
    assert_eq!(client.send_request(page).await.unwrap().status(), 200);

    // With it, the same connection is served, and the password goes no further.
    let response = client
        .send_request(get(Some(basic("tether", "correct horse"))))
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    body_bytes(response).await;
    let recorded = h.wait_for("the request", completed).await;
    assert!(
        !recorded
            .request_headers
            .iter()
            .any(|h| h.name.eq_ignore_ascii_case("proxy-authorization")),
        "{:?}",
        recorded.request_headers
    );
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    stream
        .write_all(
            format!(
                "CONNECT {origin} HTTP/1.1\r\nHost: {origin}\r\nProxy-Authorization: {}\r\n\r\n",
                basic("tether", "correct horse")
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let head = read_head(&mut stream).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");

    // Starting again with the same password changes nothing; without one, the proxy is
    // reopened on its port and asks no more.
    let again = h
        .engine
        .start_protected(&h.device, Bind::Lan, None, credentials)
        .await
        .unwrap();
    assert_eq!(again, port);
    assert_eq!(client.send_request(get(None)).await.unwrap().status(), 407);

    // Offline, an attempt is put on record before the connection is reset, but only the
    // device's own: one without the password leaves nothing.
    let offline = Conditions {
        label: "Offline".into(),
        offline: true,
        ..Default::default()
    };
    h.engine
        .set_conditions(&h.device, Some(offline))
        .await
        .unwrap();
    h.engine.clear(&h.device);
    for authorization in [String::new(), basic("tether", "correct horse")] {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let head = format!(
            "GET http://{origin}/offline HTTP/1.1\r\nHost: {origin}\r\n\
             Proxy-Authorization: {authorization}\r\n\r\n"
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest).await;
        assert!(rest.is_empty(), "{rest:?}");
        if authorization.is_empty() {
            assert!(h.engine.requests(&h.device).is_empty());
        }
    }
    let attempt = h.wait_for("the offline attempt", failed).await;
    assert_eq!(h.engine.requests(&h.device).len(), 1);
    assert!(
        !attempt
            .request_headers
            .iter()
            .any(|h| h.name.eq_ignore_ascii_case("proxy-authorization")),
        "{:?}",
        attempt.request_headers
    );
    h.engine.set_conditions(&h.device, None).await.unwrap();

    let open = h.engine.start(&h.device, Bind::Lan).await.unwrap();
    assert_eq!(open, port);
    let mut client = proxy_client(port).await;
    assert_eq!(client.send_request(get(None)).await.unwrap().status(), 200);
}

#[tokio::test]
async fn ports_are_reused_after_stop_and_start() {
    let pki = pki("ports");
    let h = harness("ports", &pki, |_| {}).await;
    assert_eq!(
        h.engine.start(&h.device, Bind::Loopback).await.unwrap(),
        h.port,
        "idempotent"
    );
    let status = h.engine.status(&h.device);
    assert!(status.is_capturing);
    assert_eq!(status.port, Some(h.port));

    h.engine.stop(&h.device).await;
    assert!(!h.engine.status(&h.device).is_capturing);
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", h.port))
            .await
            .is_err()
    );
    assert_eq!(
        h.engine.start(&h.device, Bind::Loopback).await.unwrap(),
        h.port
    );
    h.engine.stop(&h.device).await;

    // A new engine on the same data directory remembers the port too.
    let mut config = EngineConfig::new(&h.dir);
    config.extra_root_certificates = vec![pki.root_der.to_vec()];
    let engine = Engine::new(config).unwrap();
    assert_eq!(
        engine.start(&h.device, Bind::Loopback).await.unwrap(),
        h.port
    );
    let other = engine
        .start("another-device", Bind::Loopback)
        .await
        .unwrap();
    assert_ne!(other, h.port);
    engine.stop_all().await;
}

#[tokio::test]
async fn stop_closes_open_connections_and_keeps_the_record() {
    let pki = pki("stop");
    let h = harness("stop", &pki, |_| {}).await;
    let origin = http_origin().await;
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", h.port))
        .await
        .unwrap();
    stream
        .write_all(
            format!("GET http://{origin}/hang HTTP/1.1\r\nHost: {origin}\r\n\r\n").as_bytes(),
        )
        .await
        .unwrap();
    let head = read_head(&mut stream).await;
    assert!(head.starts_with("HTTP/1.1 200"));
    h.wait_for("receiving", |r| r.state == RequestState::Receiving)
        .await;

    h.engine.stop(&h.device).await;
    let mut rest = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut rest)).await;
    assert!(read.is_ok(), "the connection stayed open");
    let r = h.wait_for("failed", failed).await;
    assert!(r.finished_at.is_some());
    assert_eq!(h.engine.requests(&h.device).len(), 1);
}

#[tokio::test]
async fn har_and_curl_exports() {
    let pki = pki("export");
    let h = harness("export", &pki, |_| {}).await;
    let origin = http_origin().await;
    let mut client = proxy_client(h.port).await;
    for (method, path, body) in [("GET", "/gzip", ""), ("POST", "/echo?a=1", "{\"k\":\"v\"}")] {
        let req = HttpRequest::builder()
            .method(method)
            .uri(format!("http://{origin}{path}"))
            .header("host", origin.to_string())
            .header("content-type", "application/json")
            .body(full(body))
            .unwrap();
        body_bytes(client.send_request(req).await.unwrap()).await;
    }
    let post = h
        .wait_for("post", |r| r.method == "POST" && completed(r))
        .await;
    let get = h
        .wait_for("get", |r| r.method == "GET" && completed(r))
        .await;

    let har = h.har(None);
    let entries = har["log"]["entries"].as_array().unwrap();
    assert_eq!(har["log"]["version"], "1.2");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["request"]["method"], "GET");
    assert_eq!(
        entries[0]["response"]["content"]["text"],
        "hello gzip ".repeat(100)
    );
    assert_eq!(entries[1]["request"]["postData"]["text"], "{\"k\":\"v\"}");
    assert_eq!(entries[1]["request"]["queryString"][0]["name"], "a");
    assert!(
        entries[1]["startedDateTime"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );
    let only = h.har(Some(&[post.id]));
    assert_eq!(only["log"]["entries"].as_array().unwrap().len(), 1);

    let curl = h.engine.curl_command(post.id).unwrap();
    assert!(
        curl.starts_with(&format!("curl -X 'POST' 'http://{origin}/echo?a=1'")),
        "{curl}"
    );
    assert!(curl.contains("-H 'content-type: application/json'"));
    assert!(curl.contains("--data-binary '{\"k\":\"v\"}'"));
    assert!(!h.engine.curl_command(get.id).unwrap().contains("-X"));
    assert!(h.engine.curl_command(999_999).is_err());
}
