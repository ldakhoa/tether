//! What a Mac and a browser see when they break the hub's rules, and that the hub keeps serving
//! everyone else: a first frame that is not the hello, a hello for another protocol number, a
//! frame the hub cannot read, an unknown route and a request the hub cannot finish.

mod support;

use std::time::Duration;

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http::StatusCode;
use support::*;
use tether_hub_link::LinkStatus;
use tether_hub_link::protocol::{
    CLOSE_PROTOCOL_ERROR, CLOSE_UNSUPPORTED_PROTOCOL, CONTROL_PATH, HostMessage, PROTOCOL_VERSION,
};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{WebSocketStream, client_async};

type Control = WebSocketStream<TcpStream>;

async fn dial(fleet: &Fleet, token: &str) -> Result<Control, WsError> {
    let stream = TcpStream::connect(fleet.address).await.unwrap();
    let mut request = format!("ws://{}{CONTROL_PATH}", fleet.host())
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    client_async(request, stream)
        .await
        .map(|(socket, _)| socket)
}

fn hello(protocol: u32) -> Message {
    Message::text(
        serde_json::to_string(&HostMessage::Hello {
            protocol,
            tether_version: "0.0.0".into(),
            features: Vec::new(),
            machine: None,
        })
        .unwrap(),
    )
}

/// The next frame the hub sends that is not a ping, as the close code and reason, or the text.
#[derive(Debug, PartialEq)]
enum Heard {
    Closed(u16, String),
    Text(serde_json::Value),
    Gone,
}

async fn hear(control: &mut Control) -> Heard {
    loop {
        match tokio::time::timeout(WAIT, control.next())
            .await
            .expect("the hub answered")
        {
            Some(Ok(Message::Close(Some(frame)))) => {
                return Heard::Closed(u16::from(frame.code), frame.reason.to_string());
            }
            Some(Ok(Message::Text(text))) => {
                return Heard::Text(serde_json::from_str(&text).unwrap());
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            Some(Ok(Message::Close(None))) | None | Some(Err(_)) => return Heard::Gone,
            Some(Ok(_)) => {}
        }
    }
}

/// Joins as a Mac with `token`: hello, then the welcome.
async fn join(fleet: &Fleet, token: &str) -> Control {
    let mut control = dial(fleet, token).await.unwrap();
    control.send(hello(PROTOCOL_VERSION)).await.unwrap();
    match hear(&mut control).await {
        Heard::Text(welcome) => assert_eq!(welcome["type"], "welcome", "{welcome}"),
        other => panic!("{other:?}"),
    }
    control
}

async fn connected(fleet: &Fleet, cookie: &str) -> Vec<String> {
    let hosts = fleet.get("/api/fleet", cookie).await.json()["hosts"].clone();
    hosts
        .as_array()
        .unwrap()
        .iter()
        .filter(|host| host["connected"] == true)
        .map(|host| host["id"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_first_frame_that_is_not_the_hello_is_refused_and_the_next_mac_joins() {
    let fleet = Fleet::start("first-frame").await;
    let (stray, steady) = (fleet.add_mac("Stray Mac"), fleet.add_mac("Steady Mac"));
    let cookie = fleet.join().await;

    let frames = [
        // A message a Mac may send, but not first.
        Message::text(serde_json::json!({"type": "devices", "devices": []}).to_string()),
        // Text that is no message at all, and a message of a type nobody knows.
        Message::text("not json at all"),
        Message::text(serde_json::json!({"type": "from-a-later-version"}).to_string()),
        // A frame that is not text.
        Message::binary(vec![0, 1, 2]),
    ];
    for frame in frames {
        let mut control = dial(&fleet, &stray).await.unwrap();
        let sent = format!("{frame:?}");
        control.send(frame).await.unwrap();
        assert_eq!(
            hear(&mut control).await,
            Heard::Closed(CLOSE_PROTOCOL_ERROR, "Expected hello.".into()),
            "{sent}"
        );
        assert_eq!(connected(&fleet, &cookie).await, Vec::<String>::new());
    }

    // The hub carries on: another Mac joins, and so does the same Mac with a proper hello.
    let _steady = join(&fleet, &steady).await;
    let _stray = join(&fleet, &stray).await;
    eventually("both Macs are listed as connected", async || {
        let mut ids = connected(&fleet, &cookie).await;
        ids.sort();
        ids == ["steady-mac", "stray-mac"]
    })
    .await;
}

#[tokio::test]
async fn a_hello_for_another_protocol_number_is_refused_with_both_numbers() {
    let fleet = Fleet::start("protocol-number").await;
    let (old, current) = (fleet.add_mac("Old Mac"), fleet.add_mac("Current Mac"));
    let cookie = fleet.join().await;

    for protocol in [0, PROTOCOL_VERSION + 1, u32::MAX] {
        let mut control = dial(&fleet, &old).await.unwrap();
        control.send(hello(protocol)).await.unwrap();
        assert_eq!(
            hear(&mut control).await,
            Heard::Closed(
                CLOSE_UNSUPPORTED_PROTOCOL,
                format!(
                    "This hub speaks version {PROTOCOL_VERSION} of the link and the Mac version {protocol}; update the older one."
                )
            )
        );
    }
    assert_eq!(connected(&fleet, &cookie).await, Vec::<String>::new());
    let _current = join(&fleet, &current).await;
    eventually("the Mac of the right version is connected", async || {
        connected(&fleet, &cookie).await == ["current-mac"]
    })
    .await;
}

#[tokio::test]
async fn a_frame_the_hub_cannot_read_ends_that_link_only() {
    let fleet = Fleet::start("unreadable").await;
    let (broken, steady) = (fleet.add_mac("Broken Mac"), fleet.add_mac("Steady Mac"));
    let cookie = fleet.join().await;
    let mut broken = join(&fleet, &broken).await;
    let mut steady = join(&fleet, &steady).await;
    eventually("both are connected", async || {
        connected(&fleet, &cookie).await.len() == 2
    })
    .await;

    // A message from a later version, and a second hello, are not errors.
    for harmless in [
        serde_json::json!({"type": "from-a-later-version", "field": 1}).to_string(),
        serde_json::to_string(&HostMessage::Hello {
            protocol: PROTOCOL_VERSION,
            tether_version: "0.0.0".into(),
            features: Vec::new(),
            machine: None,
        })
        .unwrap(),
    ] {
        broken.send(Message::text(harmless)).await.unwrap();
    }
    // A report sent after them arrives on the same link, so the hub read past both.
    let report = serde_json::json!({"type": "devices", "devices": [{
        "id": "sim-1", "name": "Test iPhone", "kind": "simulator",
        "platform": "iOS", "state": "shutdown",
    }]});
    broken
        .send(Message::text(report.to_string()))
        .await
        .unwrap();
    eventually("the link still carries reports", async || {
        fleet
            .get("/api/fleet", &cookie)
            .await
            .text()
            .contains("Test iPhone")
    })
    .await;
    assert_eq!(connected(&fleet, &cookie).await.len(), 2);

    // Text that is not a message, and a known message with a field of the wrong type, are.
    broken.send(Message::text("{not json")).await.unwrap();
    assert_eq!(
        hear(&mut broken).await,
        Heard::Closed(CLOSE_PROTOCOL_ERROR, "Unreadable message.".into())
    );
    eventually("only the Mac that sent the frame left", async || {
        connected(&fleet, &cookie).await == ["steady-mac"]
    })
    .await;

    steady
        .send(Message::text(
            serde_json::json!({"type": "devices", "devices": "not a list"}).to_string(),
        ))
        .await
        .unwrap();
    assert_eq!(
        hear(&mut steady).await,
        Heard::Closed(CLOSE_PROTOCOL_ERROR, "Unreadable message.".into())
    );
    eventually("the second Mac left too", async || {
        connected(&fleet, &cookie).await.is_empty()
    })
    .await;

    // Both can come back, and a browser is served throughout.
    let _again = join(&fleet, &fleet.add_mac("Third Mac")).await;
    assert_eq!(
        fleet.get("/api/fleet", &cookie).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn an_unknown_route_is_a_404_with_one_sentence_and_the_hub_keeps_serving() {
    let fleet = Fleet::start("unknown-route").await;
    let cookie = fleet.join().await;
    let origin = fleet.origin();
    // A change that does not say where it comes from is refused before the route is looked at.
    let unsigned = fleet
        .send(
            "POST",
            "/api/nothing-here",
            &[("cookie", &cookie)],
            Bytes::new(),
        )
        .await;
    assert_eq!(unsigned.status, StatusCode::FORBIDDEN);
    for (method, path) in [
        ("GET", "/api/nothing-here"),
        ("POST", "/api/nothing-here"),
        ("GET", "/api/v1/nothing-here"),
        ("GET", "/api/fleet/nothing-here"),
        ("GET", "/h/"),
    ] {
        let answer = fleet
            .send(
                method,
                path,
                &[("cookie", &cookie), ("origin", &origin)],
                Bytes::new(),
            )
            .await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{method} {path}");
        assert_eq!(
            answer.json(),
            serde_json::json!({"error": "Nothing here.", "code": "not_found", "retryable": false}),
            "{method} {path}"
        );
    }
    // A person's browser gets a page it can read instead of JSON.
    let page = fleet
        .send(
            "GET",
            "/api/nothing-here",
            &[("cookie", &cookie), ("accept", "text/html")],
            Bytes::new(),
        )
        .await;
    assert_eq!(page.status, StatusCode::NOT_FOUND);
    assert!(
        page.header("content-type")
            .unwrap()
            .starts_with("text/html")
    );
    // A method the hub never takes.
    let method = fleet
        .send(
            "DELETE",
            "/api/nothing-here",
            &[("cookie", &cookie), ("origin", &origin)],
            Bytes::new(),
        )
        .await;
    assert_eq!(method.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        method.json(),
        serde_json::json!({
            "error": "The hub does not take this method.",
            "code": "method_not_allowed",
            "retryable": false,
        })
    );
    assert_eq!(
        fleet.get("/api/fleet", &cookie).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_hub_that_is_stopped_tells_each_mac_that_it_is_shutting_down() {
    let mut fleet = Fleet::start("stopping").await;
    let page = PageServer::start("stopping-page").await;
    let token = fleet.add_mac("Studio Mac");
    let connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let mut status = connector.subscribe();
    tokio::time::timeout(
        WAIT,
        status.wait_for(|status| matches!(status, LinkStatus::Connected { .. })),
    )
    .await
    .expect("the Mac joined")
    .unwrap();

    fleet.stop().await;

    let after = tokio::time::timeout(
        WAIT,
        status.wait_for(|status| matches!(status, LinkStatus::Disconnected { .. })),
    )
    .await
    .expect("the Mac noticed")
    .unwrap()
    .clone();
    let LinkStatus::Disconnected { reason, retry_in } = after else {
        unreachable!();
    };
    assert_eq!(reason, "The hub is shutting down.");
    assert!(retry_in <= Duration::from_secs(30), "{retry_in:?}");
    connector.stop().await;
}
