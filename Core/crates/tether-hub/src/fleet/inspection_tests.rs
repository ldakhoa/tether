//! Inspections through the hub's own route, `GET /api/v1/sessions/<id>/screenshot`, with Macs
//! that never join their circuits and one that answers.

use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use http::{StatusCode, header};
use http_body_util::Empty;
use tether_hub_link::WsByteStream;
use tether_hub_link::agent::{self, MAX_REPLY, MAX_REQUEST, Reply};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::protocol::Role;

use super::*;
use crate::accounts::{self, Action, Client};

const DEVICES: [&str; 5] = ["d0", "d1", "d2", "d3", "d4"];

struct Hub {
    _folder: tempfile::TempDir,
    shared: Arc<Shared>,
    token: String,
}

/// A hub with an administrator and a device control token of theirs.
fn hub() -> Hub {
    let folder = tempfile::tempdir().unwrap();
    let state = StateDir::open(folder.path()).unwrap();
    let key = accounts::initialize(
        &state,
        "Test Admin",
        "admin@example.com",
        "correct horse battery staple",
    )
    .unwrap();
    let shared = Arc::new(
        Shared::new(
            state,
            History::open(folder.path(), now()).unwrap(),
            OriginPolicy::new(None),
            HashSet::new(),
            None,
            FleetRules::default(),
        )
        .unwrap(),
    );
    let cookie = shared.open_session(key, accounts::LIFETIME, 4);
    let action = Action::Token {
        name: "Inspections".into(),
        days: None,
        host: false,
        write: false,
        devices: true,
    };
    let Ok(accounts::Reply::Changed(reply)) =
        accounts::apply(&shared, action, Some(&cookie), false, Client::Unknown)
    else {
        panic!("the token was refused");
    };
    let token = reply["token"].as_str().unwrap().to_owned();
    Hub {
        _folder: folder,
        shared,
        token,
    }
}

/// Connects Mac `id` with five booted simulators. Its messages are only read by the test, so the
/// Mac joins a circuit only when the test does it for the Mac.
fn mac(shared: &Shared, id: &str) -> mpsc::Receiver<HubMessage> {
    let (sender, receiver) = mpsc::channel(16);
    let record = HostRecord {
        id: id.into(),
        name: id.into(),
        token_hash: id.into(),
        created_at: now(),
    };
    lock(&shared.registry).fleet.hosts.push(record.clone());
    let connection = shared.attach_host(
        &record,
        sender,
        "test".into(),
        HostFeatures {
            sessions: true,
            admission: true,
            device_agent: true,
            ..Default::default()
        },
        CancellationToken::new(),
        Default::default(),
    );
    let devices = DEVICES.map(|device| DeviceSummary {
        id: device.into(),
        name: device.into(),
        kind: "simulator".into(),
        platform: "iOS".into(),
        os_version: None,
        service_tier: None,
        capabilities: Default::default(),
        state: "booted".into(),
        session: None,
        start: None,
        model: None,
        unavailable_reason: None,
    });
    shared.set_devices(id, connection, devices.into());
    receiver
}

/// Asks for a screenshot of `device` on Mac `host` over a connection of its own. Aborting the
/// task closes the connection, as a client that gives up does.
fn screenshot(hub: &Hub, host: &str, device: &str) -> JoinHandle<StatusCode> {
    let shared = hub.shared.clone();
    let session = secrets::hash(&format!("fleet-device:{host}/{device}"));
    let request = http::Request::get(format!("/api/v1/sessions/{session}/screenshot"))
        .header(header::HOST, "127.0.0.1")
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .body(Empty::<Bytes>::new())
        .unwrap();
    tokio::spawn(async move {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let service = hyper::service::service_fn(move |request| {
            crate::http::handle(shared.clone(), request, IpAddr::from([127, 0, 0, 1]))
        });
        tokio::spawn(
            hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(server), service),
        );
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(client))
            .await
            .unwrap();
        tokio::select! {
            response = sender.send_request(request) => response.unwrap().status(),
            _ = connection => panic!("the hub closed the connection"),
        }
    })
}

/// The circuit the hub asks the Mac of `receiver` for on behalf of `request`, which shows that
/// the request has a turn of that Mac. Fails if the request is answered first.
async fn asked(
    receiver: &mut mpsc::Receiver<HubMessage>,
    request: &mut JoinHandle<StatusCode>,
) -> String {
    tokio::select! {
        message = receiver.recv() => match message {
            Some(HubMessage::OpenAgentCircuit { circuit, .. }) => circuit,
            _ => panic!("the hub did not ask the Mac for a circuit"),
        },
        status = request => panic!("the inspection was answered {status:?} without a turn"),
    }
}

/// Joins `circuit` as Mac `host` and answers the screenshot it carries.
async fn answer(shared: &Shared, host: &str, circuit: &str) {
    let deliver = shared.claim_circuit(circuit, host).unwrap();
    let (socket, mac) = upgraded().await;
    let socket = WebSocketStream::from_raw_socket(TokioIo::new(socket), Role::Server, None).await;
    let _ = deliver.send(Circuit {
        socket,
        permit: None,
    });
    let mac = WebSocketStream::from_raw_socket(TokioIo::new(mac), Role::Client, None).await;
    let mut mac = WsByteStream::new(mac);
    agent::send(&mut mac, &Reply::Ready, MAX_REQUEST)
        .await
        .unwrap();
    let request: agent::Request = agent::receive(&mut mac, MAX_REQUEST).await.unwrap();
    assert_eq!(request.tool, "screenshot");
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.resize(64, 0);
    png.extend_from_slice(b"\0\0\0\0IEND\xaeB`\x82");
    let image = Reply::Image {
        mime: "image/png".into(),
        data: STANDARD.encode(png),
    };
    agent::send(&mut mac, &image, MAX_REPLY).await.unwrap();
    let close: agent::Request = agent::receive(&mut mac, MAX_REQUEST).await.unwrap();
    assert_eq!(close.tool, "disconnect_device");
    agent::send(&mut mac, &Reply::Released, MAX_REQUEST)
        .await
        .unwrap();
}

/// Both ends of an upgraded HTTP/1 connection, the hub's first.
async fn upgraded() -> (Upgraded, Upgraded) {
    let (client, server) = tokio::io::duplex(64 * 1024);
    let (hub_end, hub_upgraded) = oneshot::channel();
    let hub_end = Mutex::new(Some(hub_end));
    let service = hyper::service::service_fn(move |request: http::Request<_>| {
        let hub_end = lock(&hub_end).take();
        async move {
            tokio::spawn(async move {
                let upgraded = hyper::upgrade::on(request).await.unwrap();
                let _ = hub_end.unwrap().send(upgraded);
            });
            http::Response::builder()
                .status(StatusCode::SWITCHING_PROTOCOLS)
                .header(header::CONNECTION, "upgrade")
                .header(header::UPGRADE, "websocket")
                .body(Empty::<Bytes>::new())
        }
    });
    tokio::spawn(
        hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(server), service)
            .with_upgrades(),
    );
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(client))
        .await
        .unwrap();
    tokio::spawn(connection.with_upgrades());
    let request = http::Request::get("/")
        .header(header::CONNECTION, "upgrade")
        .header(header::UPGRADE, "websocket")
        .body(Empty::<Bytes>::new())
        .unwrap();
    let response = sender.send_request(request).await.unwrap();
    let mac = hyper::upgrade::on(response).await.unwrap();
    (hub_upgraded.await.unwrap(), mac)
}

/// Waits until the hub has let go of `device` on Mac `host`, as it does when an inspection ends.
async fn released(shared: &Shared, host: &str, device: &str) {
    for _ in 0..1000 {
        if !lock(&shared.hosts)[host].agent_leases.contains_key(device) {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the inspection of {device} on {host} went on");
}

/// Inspections are shared out by the device's Mac. Macs that never join their circuits hold none
/// of the hub's turns, however many there are, and once one of their inspections has run out of
/// time they hold one turn of their own each until an inspection succeeds. A turn comes back when
/// its inspection runs out of time and when its client goes away.
#[tokio::test(start_paused = true)]
async fn stalled_macs_leave_inspections_to_the_macs_that_answer() {
    let hub = hub();
    let shared = &hub.shared;
    let mut first = mac(shared, "first-stalled");
    let mut second = mac(shared, "second-stalled");
    let mut healthy = mac(shared, "healthy");
    let started = tokio::time::Instant::now();

    // Each stalled Mac takes its full share, and a fifth inspection of the same Mac is refused at
    // once, whatever its device.
    let mut stalled = Vec::new();
    for (host, receiver) in [
        ("first-stalled", &mut first),
        ("second-stalled", &mut second),
    ] {
        for device in &DEVICES[..INSPECTIONS_EACH_MAC] {
            let mut request = screenshot(&hub, host, device);
            asked(receiver, &mut request).await;
            stalled.push(request);
        }
        assert_eq!(
            screenshot(&hub, host, DEVICES[4]).await.unwrap(),
            StatusCode::SERVICE_UNAVAILABLE,
        );
    }
    assert_eq!(
        stalled.len(),
        INSPECTIONS,
        "every turn of the hub, counted per Mac"
    );

    // The Mac that answers still gets its full share.
    let inspect_healthy = async |healthy: &mut mpsc::Receiver<HubMessage>| {
        let mut requests = Vec::new();
        for device in &DEVICES[..INSPECTIONS_EACH_MAC] {
            let mut request = screenshot(&hub, "healthy", device);
            let circuit = asked(healthy, &mut request).await;
            requests.push(request);
            let shared = shared.clone();
            tokio::spawn(async move { answer(&shared, "healthy", &circuit).await });
        }
        for request in requests {
            assert_eq!(request.await.unwrap(), StatusCode::OK);
        }
    };
    inspect_healthy(&mut healthy).await;

    // Every stalled inspection runs out of time and gives its turn back.
    for request in stalled {
        assert_eq!(request.await.unwrap(), StatusCode::GATEWAY_TIMEOUT);
    }
    assert_eq!(started.elapsed(), Duration::from_secs(10));

    // Now each stalled Mac has one turn, and the Mac that answers still has all of its own.
    let mut waiting = Vec::new();
    for (host, receiver) in [
        ("first-stalled", &mut first),
        ("second-stalled", &mut second),
    ] {
        let mut request = screenshot(&hub, host, DEVICES[0]);
        asked(receiver, &mut request).await;
        waiting.push(request);
        assert_eq!(
            screenshot(&hub, host, DEVICES[1]).await.unwrap(),
            StatusCode::SERVICE_UNAVAILABLE,
            "a stalled Mac has more than one turn",
        );
    }
    inspect_healthy(&mut healthy).await;

    // A client that gives up gives the turn back.
    waiting.remove(0).abort();
    released(shared, "first-stalled", DEVICES[0]).await;
    let mut again = screenshot(&hub, "first-stalled", DEVICES[1]);
    let circuit = asked(&mut first, &mut again).await;

    // One success gives the Mac its full share again.
    answer(shared, "first-stalled", &circuit).await;
    assert_eq!(again.await.unwrap(), StatusCode::OK);
    for device in &DEVICES[..INSPECTIONS_EACH_MAC] {
        let mut request = screenshot(&hub, "first-stalled", device);
        asked(&mut first, &mut request).await;
        waiting.push(request);
    }
    assert_eq!(
        screenshot(&hub, "first-stalled", DEVICES[4]).await.unwrap(),
        StatusCode::SERVICE_UNAVAILABLE,
    );
    for request in waiting {
        request.abort();
    }
}
