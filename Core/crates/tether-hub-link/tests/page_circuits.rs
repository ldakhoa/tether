//! How long a page circuit lasts.
//!
//! A page circuit is a spliced connection from the hub to the Mac's own page server, which carries
//! a paired browser's session. It lasts only as long as the control connection the hub asked for
//! it on, as the hub's own end of it does. When the hub revokes the Mac's token (`tether-hub host
//! remove`), replaces its link with another one on the same token, or the link drops, nothing the
//! hub opened on that connection keeps reaching the page server; circuits the hub asks for on the
//! next connection work as before.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tether_hub_link::protocol::{
    CIRCUIT_PATH_PREFIX, CLOSE_REPLACED, CLOSE_TOKEN_REVOKED, CONTROL_PATH,
};
use tether_hub_link::{
    Connector, ConnectorConfig, DeviceSummary, HostActions, LinkStatus, MemberRef, PROTOCOL_VERSION,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

/// How long a step the Mac takes on its own may take before the test gives up on it.
const STEP: Duration = Duration::from_secs(10);

type Socket = WebSocketStream<TcpStream>;

struct Quiet;

#[async_trait::async_trait]
impl HostActions for Quiet {
    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        Err("no pairing in this test".into())
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        Vec::new()
    }
}

/// What the Mac's page server saw on one of the connections it accepted, numbered from 0 in the
/// order they arrived. Empty bytes mean the connection closed.
#[derive(Debug)]
struct PageEvent {
    connection: usize,
    bytes: Vec<u8>,
}

/// A stand-in for the Mac's page server: reports every byte it is sent and answers `ok`.
async fn page_server() -> (SocketAddr, mpsc::UnboundedReceiver<PageEvent>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (events_tx, events) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        for connection in 0.. {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let events = events_tx.clone();
            tokio::spawn(async move {
                let mut buffer = [0u8; 1024];
                loop {
                    let bytes = match stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => Vec::new(),
                        Ok(read) => buffer[..read].to_vec(),
                    };
                    let closed = bytes.is_empty();
                    let _ = events.send(PageEvent { connection, bytes });
                    if closed || stream.write_all(b"ok").await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (address, events)
}

/// Accepts one WebSocket on `listener` and returns it with the path it asked for.
async fn accept(listener: &TcpListener) -> (String, Socket) {
    let (stream, _) = timeout(STEP, listener.accept())
        .await
        .expect("the Mac dialled the hub")
        .unwrap();
    let (path_tx, path_rx) = oneshot::channel();
    let socket =
        tokio_tungstenite::accept_hdr_async(stream, |request: &Request, response: Response| {
            let _ = path_tx.send(request.uri().path().to_owned());
            Ok(response)
        })
        .await
        .unwrap();
    (path_rx.await.unwrap(), socket)
}

/// Plays the hub's side of a new control connection up to the welcome.
async fn welcome(hub: &TcpListener) -> Socket {
    let (path, mut control) = accept(hub).await;
    assert_eq!(path, CONTROL_PATH);
    loop {
        let message = timeout(STEP, control.next())
            .await
            .expect("the Mac said hello")
            .expect("the control connection is open")
            .unwrap();
        let Message::Text(text) = message else {
            continue;
        };
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        if value["type"] == "hello" {
            break;
        }
    }
    let welcome = serde_json::json!({
        "type": "welcome", "protocol": PROTOCOL_VERSION,
        "host_id": "studio", "host_name": "Studio",
    });
    control
        .send(Message::text(welcome.to_string()))
        .await
        .unwrap();
    control
}

/// Asks the Mac for page circuit `id` on `control` and returns the hub's end of it.
async fn open_circuit(hub: &TcpListener, control: &mut Socket, id: &str) -> Socket {
    let open = serde_json::json!({ "type": "open_circuit", "circuit": id });
    control.send(Message::text(open.to_string())).await.unwrap();
    let (path, circuit) = accept(hub).await;
    assert_eq!(path, format!("{CIRCUIT_PATH_PREFIX}{id}"));
    circuit
}

/// Sends a request on `circuit` and waits until the page server's connection `connection` has
/// it and its answer has come back.
async fn reaches_page(
    circuit: &mut Socket,
    events: &mut mpsc::UnboundedReceiver<PageEvent>,
    connection: usize,
) {
    let request = b"GET /config.json HTTP/1.1\r\n\r\n".to_vec();
    circuit
        .send(Message::binary(request.clone()))
        .await
        .unwrap();
    let event = timeout(STEP, events.recv())
        .await
        .expect("the page server heard from the circuit")
        .unwrap();
    assert_eq!(event.connection, connection);
    assert_eq!(event.bytes, request);
    loop {
        let message = timeout(STEP, circuit.next())
            .await
            .expect("the page server's answer came back")
            .expect("the circuit is open")
            .unwrap();
        if let Message::Binary(bytes) = message {
            assert_eq!(&bytes[..], b"ok");
            return;
        }
    }
}

/// Waits until the Mac has ended `circuit`: the hub's end of it closes, and so does the page
/// server's connection `connection` that it was spliced with.
async fn ended(
    mut circuit: Socket,
    events: &mut mpsc::UnboundedReceiver<PageEvent>,
    connection: usize,
) {
    timeout(STEP, async {
        loop {
            match circuit.next().await {
                None | Some(Err(_) | Ok(Message::Close(_))) => return,
                Some(Ok(_)) => {}
            }
        }
    })
    .await
    .expect("the Mac closed the circuit");
    let event = timeout(STEP, events.recv())
        .await
        .expect("the Mac closed its connection to the page server")
        .unwrap();
    assert_eq!(event.connection, connection);
    assert!(event.bytes.is_empty(), "{event:?}");
    // Anything the hub still sends on its end has nowhere to go.
    let _ = circuit
        .send(Message::binary(
            b"GET /config.json HTTP/1.1\r\n\r\n".to_vec(),
        ))
        .await;
    assert!(
        events.try_recv().is_err(),
        "the page server heard from an ended circuit"
    );
}

async fn start(
    page: SocketAddr,
) -> (
    TcpListener,
    Connector,
    tokio::sync::watch::Receiver<LinkStatus>,
) {
    let hub = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = ConnectorConfig::new(
        format!("http://{}", hub.local_addr().unwrap()),
        "token",
        page,
    );
    config.load_source = None;
    let connector = Connector::start(config, Arc::new(Quiet)).unwrap();
    let status = connector.subscribe();
    (hub, connector, status)
}

/// Closes `control` the way the hub does when it no longer wants this Mac on it.
async fn reject(mut control: Socket, code: u16) {
    let _ = control
        .send(Message::Close(Some(CloseFrame {
            code: CloseCode::from(code),
            reason: "This Mac was removed from the fleet.".into(),
        })))
        .await;
    // Let the close frame go out before the connection does.
    let _ = timeout(STEP, control.next()).await;
}

async fn status_becomes(
    status: &mut tokio::sync::watch::Receiver<LinkStatus>,
    what: &str,
    matches: impl FnMut(&LinkStatus) -> bool,
) -> LinkStatus {
    timeout(STEP, status.wait_for(matches))
        .await
        .unwrap_or_else(|_| panic!("the link never became {what}"))
        .unwrap()
        .clone()
}

/// The hub closes the control connection with `code`, a rejection: the circuit opened on it ends.
async fn a_rejection_ends_the_circuit(code: u16) {
    let (page, mut events) = page_server().await;
    let (hub, connector, mut status) = start(page).await;
    let mut control = welcome(&hub).await;
    let mut circuit = open_circuit(&hub, &mut control, "c1").await;
    reaches_page(&mut circuit, &mut events, 0).await;

    reject(control, code).await;
    status_becomes(&mut status, "rejected", |status| {
        matches!(status, LinkStatus::Rejected { .. })
    })
    .await;
    ended(circuit, &mut events, 0).await;
    connector.stop().await;
}

#[tokio::test]
async fn a_page_circuit_ends_when_the_hub_revokes_the_macs_token() {
    a_rejection_ends_the_circuit(CLOSE_TOKEN_REVOKED).await;
}

#[tokio::test]
async fn a_page_circuit_ends_when_another_link_replaces_the_macs() {
    a_rejection_ends_the_circuit(CLOSE_REPLACED).await;
}

/// The control connection ends without a rejection, by `end`: the circuit opened on it ends, as
/// the hub ends its side of it, and the Mac comes back on its own and serves the next one.
async fn a_lost_link_ends_the_circuit_until_the_mac_returns(end: impl AsyncFnOnce(Socket)) {
    let (page, mut events) = page_server().await;
    let (hub, connector, mut status) = start(page).await;
    let mut control = welcome(&hub).await;
    let mut circuit = open_circuit(&hub, &mut control, "c1").await;
    reaches_page(&mut circuit, &mut events, 0).await;

    // The Mac reports the drop and comes back within a second, too soon to watch for in between.
    end(control).await;
    ended(circuit, &mut events, 0).await;

    let mut control = welcome(&hub).await;
    status_becomes(&mut status, "connected", |status| {
        matches!(status, LinkStatus::Connected { .. })
    })
    .await;
    let mut circuit = open_circuit(&hub, &mut control, "c2").await;
    reaches_page(&mut circuit, &mut events, 1).await;
    connector.stop().await;
}

#[tokio::test]
async fn a_page_circuit_ends_when_the_link_drops_and_the_next_link_opens_new_ones() {
    a_lost_link_ends_the_circuit_until_the_mac_returns(async |control| drop(control)).await;
}

#[tokio::test]
async fn a_page_circuit_ends_when_the_hub_restarts_and_the_next_link_opens_new_ones() {
    a_lost_link_ends_the_circuit_until_the_mac_returns(async |mut control: Socket| {
        let _ = control
            .send(Message::Close(Some(CloseFrame {
                code: CloseCode::Away,
                reason: "".into(),
            })))
            .await;
        let _ = timeout(STEP, control.next()).await;
    })
    .await;
}

#[tokio::test]
async fn a_mac_the_hub_takes_back_after_revoking_it_serves_new_page_circuits() {
    let (page, mut events) = page_server().await;
    let (hub, connector, mut status) = start(page).await;
    let mut control = welcome(&hub).await;
    let mut circuit = open_circuit(&hub, &mut control, "c1").await;
    reaches_page(&mut circuit, &mut events, 0).await;

    reject(control, CLOSE_TOKEN_REVOKED).await;
    let LinkStatus::Rejected { retry_in, .. } = status_becomes(&mut status, "rejected", |status| {
        matches!(status, LinkStatus::Rejected { .. })
    })
    .await
    else {
        unreachable!()
    };
    ended(circuit, &mut events, 0).await;

    // The Mac waits minutes before it tries again after a rejection. It set that wait before it
    // reported the rejection, so moving the clock past it is the same as waiting it out.
    tokio::time::pause();
    tokio::time::advance(retry_in + Duration::from_millis(1)).await;
    tokio::time::resume();

    let mut control = welcome(&hub).await;
    status_becomes(&mut status, "connected", |status| {
        matches!(status, LinkStatus::Connected { .. })
    })
    .await;
    let mut circuit = open_circuit(&hub, &mut control, "c2").await;
    reaches_page(&mut circuit, &mut events, 1).await;
    connector.stop().await;
}
