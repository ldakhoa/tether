//! The hub, its connector and stand-in Macs together, in one process.

mod support;

use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http::StatusCode;
use support::*;
use tether_hub_link::LinkStatus;
use tether_hub_link::protocol::{
    CIRCUIT_PATH_PREFIX, CONTROL_PATH, HostMessage, HubMessage, PROTOCOL_VERSION,
};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{WebSocketStream, client_async};

fn pseudo_random(length: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect()
}

#[tokio::test]
async fn lists_macs_and_devices_to_members_only() {
    let fleet = Fleet::start("listing").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    fleet.add_mac("Spare Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;

    let anonymous = fleet.send("GET", "/api/fleet", &[], Bytes::new()).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    let cookie = fleet.join().await;
    let mut hosts = serde_json::Value::Null;
    eventually("the devices are reported", async || {
        let answer = fleet.get("/api/fleet", &cookie).await;
        assert_eq!(answer.status, StatusCode::OK);
        assert_eq!(answer.json()["member"], "Test team");
        hosts = answer.json()["hosts"].clone();
        hosts[0]["devices"]
            .as_array()
            .is_some_and(|d| !d.is_empty())
    })
    .await;
    assert_eq!(hosts[0]["id"], "studio-mac");
    assert_eq!(hosts[0]["name"], "Studio Mac");
    assert_eq!(hosts[0]["connected"], true);
    assert_eq!(hosts[0]["devices"][0]["name"], "Test iPhone");
    assert_eq!(hosts[0]["devices"][0]["platform"], "iOS");
    assert_eq!(hosts[1]["id"], "spare-mac");
    assert_eq!(hosts[1]["connected"], false);

    // The hub's own pages carry its policy.
    let page = fleet.send("GET", "/", &[], Bytes::new()).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.header("content-security-policy")
            .unwrap()
            .contains("default-src 'none'")
    );
    assert_eq!(page.header("x-frame-options").unwrap(), "DENY");
}

#[tokio::test]
async fn passes_a_page_request_on_without_the_prefix_or_the_members_credentials() {
    let fleet = Fleet::start("proxy").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;

    let answer = fleet
        .send(
            "GET",
            "/h/studio-mac/config.json?x=1",
            &[
                ("cookie", &cookie),
                ("authorization", "Bearer something"),
                ("x-forwarded-for", "192.0.2.4"),
            ],
            Bytes::new(),
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
    assert_eq!(answer.json()["hostId"], "host-a");
    // Cookies a Mac sets never reach the hub's origin.
    assert_eq!(answer.header("set-cookie"), None);
    // The page's WebSocket source is the hub's address now.
    let policy = answer.header("content-security-policy").unwrap();
    assert_eq!(
        policy,
        format!(
            "default-src 'self'; connect-src 'self' ws://{}",
            fleet.host()
        )
    );

    let seen = page.last();
    assert_eq!(seen.path, "/config.json?x=1");
    assert_eq!(seen.headers["host"], "localhost");
    assert!(!seen.headers.contains_key("cookie"));
    assert!(!seen.headers.contains_key("authorization"));
    assert!(!seen.headers.contains_key("x-forwarded-for"));

    // `/h/<id>` gains its slash; the root is the page.
    let bare = fleet.get("/h/studio-mac?device=A", &cookie).await;
    assert_eq!(bare.status, StatusCode::PERMANENT_REDIRECT);
    assert_eq!(bare.header("location").unwrap(), "/h/studio-mac/?device=A");
    let root = fleet.get("/h/studio-mac/", &cookie).await;
    assert_eq!(root.text(), "<!doctype html>page");
    assert_eq!(page.last().path, "/");

    // Paths that could leave the folder are refused before they reach the Mac.
    let before = page.seen.lock().unwrap().len();
    for path in [
        "/h/studio-mac/../x",
        "/h/studio-mac/a/%2e%2e/b",
        "/h/studio-mac/a%2fb",
    ] {
        assert_eq!(
            fleet.get(path, &cookie).await.status,
            StatusCode::BAD_REQUEST,
            "{path}"
        );
    }
    assert_eq!(page.seen.lock().unwrap().len(), before);
    let post = fleet
        .send(
            "POST",
            "/h/studio-mac/config.json",
            &[("cookie", &cookie), ("origin", &fleet.origin())],
            Bytes::new(),
        )
        .await;
    assert_eq!(post.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn carries_a_websocket_both_ways_with_large_messages() {
    let fleet = Fleet::start("socket").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;

    let mut socket = fleet
        .socket("/h/studio-mac/ws", Some(&cookie), None)
        .await
        .unwrap();
    let seen = page.last();
    assert_eq!(seen.path, "/ws");
    assert_eq!(seen.headers["origin"], "http://localhost");
    assert!(!seen.headers.contains_key("cookie"));
    for (index, size) in [1usize, 1000, 64 * 1024, 1 << 20, (4 << 20) + 3]
        .into_iter()
        .enumerate()
    {
        let payload = pseudo_random(size, index as u64 + 1);
        socket
            .send(Message::Binary(payload.clone().into()))
            .await
            .unwrap();
        let echoed = socket.next().await.unwrap().unwrap();
        assert_eq!(
            echoed.into_data().as_ref(),
            payload.as_slice(),
            "{size} bytes"
        );
    }
    socket.send(Message::Text("hello".into())).await.unwrap();
    assert_eq!(
        socket.next().await.unwrap().unwrap(),
        Message::Text("hello".into())
    );
    socket.close(None).await.unwrap();
}

#[tokio::test]
async fn holds_back_a_mac_that_sends_faster_than_the_browser_reads() {
    let fleet = Fleet::start("slow").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;

    let mut socket = fleet
        .socket("/h/studio-mac/flood", Some(&cookie), None)
        .await
        .unwrap();
    socket.next().await.unwrap().unwrap();
    // The browser stops reading. What the Mac managed to send stalls at what the sockets on the
    // way hold, instead of growing in the hub's or the connector's memory.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let stalled = page.flooded.load(std::sync::atomic::Ordering::Relaxed);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let later = page.flooded.load(std::sync::atomic::Ordering::Relaxed);
    println!(
        "slow reader: the Mac sent {:.1} MiB before stalling",
        stalled as f64 / (1 << 20) as f64
    );
    assert!(
        later - stalled <= 1 << 20,
        "still sending: {stalled} then {later}"
    );
    assert!(stalled < 64 << 20, "{stalled} bytes in flight");
    // And it flows again once the browser reads.
    for _ in 0..64 {
        socket.next().await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn refuses_strangers_bad_tokens_and_what_was_removed() {
    let mut fleet = Fleet::start("refusals").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;

    // No cookie: no page, no socket, no pairing.
    assert_eq!(
        fleet
            .send("GET", "/h/studio-mac/config.json", &[], Bytes::new())
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        fleet
            .get("/h/studio-mac/config.json", "tether-hub=forged")
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    match fleet.socket("/h/studio-mac/ws", None, None).await {
        Err(WsError::Http(response)) => assert_eq!(response.status(), StatusCode::UNAUTHORIZED),
        other => panic!("{other:?}"),
    }
    let pairing = fleet
        .send(
            "POST",
            "/api/hosts/studio-mac/pairing",
            &[("origin", &fleet.origin())],
            "{}",
        )
        .await;
    assert_eq!(pairing.status, StatusCode::UNAUTHORIZED);

    // A wrong invite.
    let wrong = fleet
        .send(
            "POST",
            "/api/join",
            &[("origin", &fleet.origin())],
            r#"{"secret":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}"#,
        )
        .await;
    assert_eq!(wrong.status, StatusCode::FORBIDDEN);

    // A bad token is refused, and the connector says why and waits long.
    let other_page = PageServer::start("host-b").await;
    let refused = tether_hub_link::Connector::start(
        tether_hub_link::ConnectorConfig::new(
            fleet.origin(),
            "thub_host_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            other_page.address,
        ),
        StandIn::new("Other"),
    )
    .unwrap();
    match wait_for(&refused, |status| {
        matches!(status, LinkStatus::Rejected { .. })
    })
    .await
    {
        LinkStatus::Rejected { reason, retry_in } => {
            assert!(reason.contains("token"), "{reason}");
            assert!(retry_in >= Duration::from_secs(60));
        }
        _ => unreachable!(),
    }
    refused.stop().await;

    // Removing the invite ends the member's socket and session.
    let cookie = fleet.join().await;
    let mut socket = fleet
        .socket("/h/studio-mac/ws", Some(&cookie), None)
        .await
        .unwrap();
    socket.send(Message::Text("before".into())).await.unwrap();
    assert_eq!(
        socket.next().await.unwrap().unwrap(),
        Message::Text("before".into())
    );
    tether_hub::admin::remove_invite(&fleet.state, "Test team").unwrap();
    let ended = tokio::time::timeout(WAIT, async {
        loop {
            match socket.next().await {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
                Some(Ok(_)) => {}
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "the socket ended");
    assert_eq!(
        fleet.get("/api/fleet", &cookie).await.status,
        StatusCode::UNAUTHORIZED
    );

    // Removing the Mac disconnects it, and its token stops working.
    tether_hub::admin::remove_host(&fleet.state, "studio-mac").unwrap();
    match wait_for(&connector, |status| {
        matches!(status, LinkStatus::Rejected { .. })
    })
    .await
    {
        LinkStatus::Rejected { reason, .. } => assert!(reason.contains("removed"), "{reason}"),
        _ => unreachable!(),
    }
    connector.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn refuses_other_origins_and_host_names() {
    let fleet = Fleet::start("origins").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;
    let before = page.seen.lock().unwrap().len();

    for origin in ["https://evil.example.com", "http://localhost:1", "null"] {
        match fleet
            .socket("/h/studio-mac/ws", Some(&cookie), Some(origin))
            .await
        {
            Err(WsError::Http(response)) => {
                assert_eq!(response.status(), StatusCode::FORBIDDEN, "{origin}")
            }
            other => panic!("{origin}: {other:?}"),
        }
    }
    // Joining and pairing need the hub's own origin too.
    let join = fleet
        .send(
            "POST",
            "/api/join",
            &[("origin", "https://evil.example.com")],
            format!(r#"{{"secret":"{}"}}"#, fleet.invite),
        )
        .await;
    assert_eq!(join.status, StatusCode::FORBIDDEN);
    let pairing = fleet
        .send(
            "POST",
            "/api/hosts/studio-mac/pairing",
            &[("cookie", &cookie)],
            "{}",
        )
        .await;
    assert_eq!(pairing.status, StatusCode::FORBIDDEN);

    // A name the hub does not serve under (DNS rebinding) gets nothing.
    for host in ["evil.example.com", "evil.example.com:80", "192.0.2.4"] {
        let answer = fleet
            .send(
                "GET",
                "/h/studio-mac/config.json",
                &[("host", host), ("cookie", &cookie)],
                Bytes::new(),
            )
            .await;
        assert_eq!(answer.status, StatusCode::MISDIRECTED_REQUEST, "{host}");
        let answer = fleet
            .send("GET", "/", &[("host", host)], Bytes::new())
            .await;
        assert_eq!(answer.status, StatusCode::MISDIRECTED_REQUEST, "{host}");
    }
    // Any loopback name works, as for the Mac's own page.
    let local = fleet
        .send(
            "GET",
            "/h/studio-mac/config.json",
            &[
                ("host", &format!("localhost:{}", fleet.address.port())),
                ("cookie", &cookie),
            ],
            Bytes::new(),
        )
        .await;
    assert_eq!(local.status, StatusCode::OK);
    assert_eq!(page.seen.lock().unwrap().len(), before + 1);
}

// MARK: Circuits, with a hand-driven Mac

/// A Mac that speaks the link protocol by hand, to test what the connector never does.
struct HandMac {
    control: WebSocketStream<TcpStream>,
    token: String,
}

async fn dial(
    fleet: &Fleet,
    path: &str,
    token: &str,
) -> Result<WebSocketStream<TcpStream>, WsError> {
    let stream = TcpStream::connect(fleet.address).await.unwrap();
    let mut request = format!("ws://{}{path}", fleet.host())
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    client_async(request, stream)
        .await
        .map(|(socket, _)| socket)
}

impl HandMac {
    async fn connect(fleet: &Fleet, token: &str) -> Self {
        let mut control = dial(fleet, CONTROL_PATH, token).await.unwrap();
        let hello = HostMessage::Hello {
            protocol: PROTOCOL_VERSION,
            tether_version: "0.0.0".into(),
        };
        control
            .send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
            .await
            .unwrap();
        let mut mac = Self {
            control,
            token: token.to_owned(),
        };
        assert!(matches!(mac.next().await, HubMessage::Welcome { .. }));
        mac
    }

    async fn next(&mut self) -> HubMessage {
        loop {
            match tokio::time::timeout(WAIT, self.control.next())
                .await
                .unwrap()
            {
                Some(Ok(Message::Text(text))) => return serde_json::from_str(&text).unwrap(),
                Some(Ok(_)) => {}
                other => panic!("{other:?}"),
            }
        }
    }

    async fn circuit_request(&mut self) -> String {
        match self.next().await {
            HubMessage::OpenCircuit { circuit } => circuit,
            other => panic!("{other:?}"),
        }
    }

    async fn claim(
        &self,
        fleet: &Fleet,
        circuit: &str,
    ) -> Result<WebSocketStream<TcpStream>, WsError> {
        dial(
            fleet,
            &format!("{CIRCUIT_PATH_PREFIX}{circuit}"),
            &self.token,
        )
        .await
    }
}

/// Answers the request on a claimed circuit with `body`.
async fn answer(mut circuit: WebSocketStream<TcpStream>, body: &str) {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        match circuit.next().await {
            Some(Ok(Message::Binary(bytes))) => request.extend_from_slice(&bytes),
            other => panic!("{other:?}"),
        }
    }
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    circuit
        .send(Message::Binary(reply.into_bytes().into()))
        .await
        .unwrap();
    circuit.send(Message::Binary(Bytes::new())).await.unwrap();
}

fn refused(result: Result<WebSocketStream<TcpStream>, WsError>) -> StatusCode {
    match result {
        Err(WsError::Http(response)) => response.status(),
        Ok(_) => panic!("the claim was accepted"),
        Err(other) => panic!("{other:?}"),
    }
}

/// Behind a reverse proxy every member and Mac comes from the proxy's address, so wrong secrets
/// from an address must never turn a right one from it away.
#[tokio::test]
async fn lets_a_right_secret_in_after_many_wrong_ones() {
    let mut fleet = Fleet::start("wrong-secrets").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    for _ in 0..40 {
        let wrong = fleet
            .send(
                "POST",
                "/api/join",
                &[("origin", &fleet.origin())],
                r#"{"secret":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}"#,
            )
            .await;
        assert_eq!(wrong.status, StatusCode::FORBIDDEN);
        let wrong = dial(
            &fleet,
            CONTROL_PATH,
            "thub_host_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        )
        .await;
        assert_eq!(refused(wrong), StatusCode::UNAUTHORIZED);
    }

    let connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;
    let answer = fleet.get("/h/studio-mac/config.json", &cookie).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
    connector.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn takes_each_circuit_once_and_only_from_its_own_mac() {
    let fleet = Fleet::start("circuits").await;
    let token_a = fleet.add_mac("Mac A");
    let token_b = fleet.add_mac("Mac B");
    let mut mac_a = HandMac::connect(&fleet, &token_a).await;
    let mac_b = HandMac::connect(&fleet, &token_b).await;
    let cookie = fleet.join().await;

    let request = tokio::spawn({
        let address = fleet.address;
        let cookie = cookie.clone();
        async move {
            support::Fleet::view(address)
                .get("/h/mac-a/config.json", &cookie)
                .await
        }
    });
    let circuit = mac_a.circuit_request().await;
    assert!(
        circuit.len() >= 43,
        "circuit ids are unguessable: {circuit}"
    );
    // Mac B's token cannot take Mac A's circuit, and trying does not spend it.
    assert_eq!(
        refused(mac_b.claim(&fleet, &circuit).await),
        StatusCode::NOT_FOUND
    );
    // Neither can a made-up one.
    assert_eq!(
        refused(mac_a.claim(&fleet, "made-up").await),
        StatusCode::NOT_FOUND
    );
    let claimed = mac_a.claim(&fleet, &circuit).await.unwrap();
    // Once taken it is gone.
    assert_eq!(
        refused(mac_a.claim(&fleet, &circuit).await),
        StatusCode::NOT_FOUND
    );
    answer(claimed, "from A").await;
    let response = request.await.unwrap();
    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(response.text(), "from A");
}

#[tokio::test]
async fn forgets_a_circuit_nobody_claimed_in_time() {
    let fleet = Fleet::start("expiry").await;
    let token = fleet.add_mac("Mac A");
    let mut mac = HandMac::connect(&fleet, &token).await;
    let cookie = fleet.join().await;
    let started = Instant::now();
    let request = tokio::spawn({
        let address = fleet.address;
        let cookie = cookie.clone();
        async move {
            support::Fleet::view(address)
                .get("/h/mac-a/config.json", &cookie)
                .await
        }
    });
    let circuit = mac.circuit_request().await;
    let response = request.await.unwrap();
    assert_eq!(response.status, StatusCode::GATEWAY_TIMEOUT);
    assert!(started.elapsed() >= Duration::from_secs(9));
    assert_eq!(
        refused(mac.claim(&fleet, &circuit).await),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn keeps_two_macs_apart() {
    let fleet = Fleet::start("two").await;
    let page_a = PageServer::start("host-a").await;
    let page_b = PageServer::start("host-b").await;
    let token_a = fleet.add_mac("Mac A");
    let token_b = fleet.add_mac("Mac B");
    let actions_a = StandIn::new("iPhone A");
    let actions_b = StandIn::new("iPhone B");
    let _a = fleet.connect(&token_a, &page_a, actions_a.clone()).await;
    let _b = fleet.connect(&token_b, &page_b, actions_b.clone()).await;
    let cookie = fleet.join().await;

    for _ in 0..3 {
        assert_eq!(
            fleet.get("/h/mac-a/config.json", &cookie).await.json()["hostId"],
            "host-a"
        );
        assert_eq!(
            fleet.get("/h/mac-b/config.json", &cookie).await.json()["hostId"],
            "host-b"
        );
    }
    let mut socket_a = fleet
        .socket("/h/mac-a/ws", Some(&cookie), None)
        .await
        .unwrap();
    let mut socket_b = fleet
        .socket("/h/mac-b/ws", Some(&cookie), None)
        .await
        .unwrap();
    socket_a.send(Message::Text("a".into())).await.unwrap();
    socket_b.send(Message::Text("b".into())).await.unwrap();
    assert_eq!(
        socket_a.next().await.unwrap().unwrap(),
        Message::Text("a".into())
    );
    assert_eq!(
        socket_b.next().await.unwrap().unwrap(),
        Message::Text("b".into())
    );
    assert!(
        page_a
            .seen
            .lock()
            .unwrap()
            .iter()
            .all(|seen| seen.path != "/ws" || seen.headers["origin"] == "http://localhost")
    );
    assert_eq!(page_a.seen.lock().unwrap().len(), 4);
    assert_eq!(page_b.seen.lock().unwrap().len(), 4);

    // Pairing asks the right Mac.
    let code = fleet
        .send(
            "POST",
            "/api/hosts/mac-b/pairing",
            &[("cookie", &cookie), ("origin", &fleet.origin())],
            r#"{"browser":"Chrome on Mac"}"#,
        )
        .await;
    assert_eq!(code.status, StatusCode::OK, "{}", code.text());
    assert_eq!(code.json()["code"], "123456");
    assert!(actions_a.requesters.lock().unwrap().is_empty());
    assert_eq!(
        *actions_b.requesters.lock().unwrap(),
        ["Test team (Chrome on Mac)"]
    );

    // A Mac that is not connected, or not in the fleet, answers nothing.
    assert_eq!(
        fleet.get("/h/mac-c/config.json", &cookie).await.status,
        StatusCode::SERVICE_UNAVAILABLE
    );
    let unknown = fleet
        .send(
            "POST",
            "/api/hosts/mac-c/pairing",
            &[("cookie", &cookie), ("origin", &fleet.origin())],
            "{}",
        )
        .await;
    assert_eq!(unknown.status, StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn reconnects_after_the_hub_restarts() {
    let mut fleet = Fleet::start("restart").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;

    fleet.restart().await;
    wait_for(&connector, |status| {
        matches!(
            status,
            LinkStatus::Disconnected { .. } | LinkStatus::Connecting
        )
    })
    .await;
    wait_for(&connector, |status| {
        matches!(status, LinkStatus::Connected { .. })
    })
    .await;
    // The session outlived the restart too.
    let answer = fleet.get("/h/studio-mac/config.json", &cookie).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.json()["hostId"], "host-a");
    connector.stop().await;
    fleet.stop().await;
}

// MARK: Measurements, reported rather than checked

fn median(values: &mut [Duration]) -> Duration {
    values.sort();
    values[values.len() / 2]
}

async fn direct_socket(page: &PageServer) -> WebSocketStream<TcpStream> {
    let stream = TcpStream::connect(page.address).await.unwrap();
    stream.set_nodelay(true).unwrap();
    let mut request = "ws://localhost/ws".into_client_request().unwrap();
    request
        .headers_mut()
        .insert("origin", "http://localhost".parse().unwrap());
    tokio_tungstenite::client_async_with_config(request, stream, Some(page_socket_config()))
        .await
        .unwrap()
        .0
}

async fn throughput(socket: WebSocketStream<TcpStream>) -> f64 {
    const MESSAGE: usize = 256 * 1024;
    const COUNT: usize = 256;
    let (mut sink, mut stream) = socket.split();
    let payload = Bytes::from(pseudo_random(MESSAGE, 9));
    let started = Instant::now();
    let writer = tokio::spawn(async move {
        for _ in 0..COUNT {
            sink.send(Message::Binary(payload.clone())).await.unwrap();
        }
        sink
    });
    let mut received = 0;
    while received < MESSAGE * COUNT {
        received += stream.next().await.unwrap().unwrap().into_data().len();
    }
    let elapsed = started.elapsed();
    drop(writer.await.unwrap());
    // Bytes carried each way per second.
    (MESSAGE * COUNT) as f64 / elapsed.as_secs_f64() / (1 << 20) as f64
}

async fn round_trips(socket: &mut WebSocketStream<TcpStream>) -> Duration {
    let mut times = Vec::new();
    for _ in 0..300 {
        let started = Instant::now();
        socket
            .send(Message::Binary(Bytes::from_static(&[1; 32])))
            .await
            .unwrap();
        socket.next().await.unwrap().unwrap();
        times.push(started.elapsed());
    }
    median(&mut times[50..].to_vec())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn measures_a_circuit_on_loopback() {
    let fleet = Fleet::start("measure").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;

    let direct = throughput(direct_socket(&page).await).await;
    let hub = throughput(
        fleet
            .socket("/h/studio-mac/ws", Some(&cookie), None)
            .await
            .unwrap(),
    )
    .await;
    let direct_trip = round_trips(&mut direct_socket(&page).await).await;
    let hub_trip = round_trips(
        &mut fleet
            .socket("/h/studio-mac/ws", Some(&cookie), None)
            .await
            .unwrap(),
    )
    .await;
    let started = Instant::now();
    fleet.get("/h/studio-mac/config.json", &cookie).await;
    let request = started.elapsed();
    println!(
        "loopback, debug build: echo throughput {direct:.0} MiB/s direct, {hub:.0} MiB/s through the hub; \
         median round trip {direct_trip:?} direct, {hub_trip:?} through the hub (+{:?}); \
         one page request through a new circuit {request:?}",
        hub_trip.saturating_sub(direct_trip)
    );
}
