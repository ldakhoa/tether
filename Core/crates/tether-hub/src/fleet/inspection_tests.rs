//! Inspections through the hub's own routes, `GET /api/v1/sessions/<id>/screenshot` and
//! `.../ui-tree`, with Macs that never join their circuits, Macs that join them and then go quiet,
//! and Macs that answer.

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

/// What the hub answered an inspection.
#[derive(Debug)]
struct Answered {
    status: StatusCode,
    retry_after: Option<String>,
}

/// Asks for a screenshot of `device` on Mac `host` over a connection of its own. Aborting the
/// task closes the connection, as a client that gives up does.
fn screenshot(hub: &Hub, host: &str, device: &str) -> JoinHandle<Answered> {
    inspection(hub, host, device, "screenshot")
}

/// Asks for the element tree of `device`, which the hub gives 15 seconds rather than 10.
fn tree(hub: &Hub, host: &str, device: &str) -> JoinHandle<Answered> {
    inspection(hub, host, device, "ui-tree")
}

fn inspection(hub: &Hub, host: &str, device: &str, what: &str) -> JoinHandle<Answered> {
    let shared = hub.shared.clone();
    let session = secrets::hash(&format!("fleet-device:{host}/{device}"));
    let request = http::Request::get(format!("/api/v1/sessions/{session}/{what}"))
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
            response = sender.send_request(request) => {
                let response = response.unwrap();
                Answered {
                    status: response.status(),
                    retry_after: response
                        .headers()
                        .get(header::RETRY_AFTER)
                        .map(|value| value.to_str().unwrap().to_owned()),
                }
            }
            _ = connection => panic!("the hub closed the connection"),
        }
    })
}

/// The status the hub answered `request` with.
async fn status(request: JoinHandle<Answered>) -> StatusCode {
    request.await.unwrap().status
}

/// The circuit the hub asks the Mac of `receiver` for on behalf of `request`, which shows that
/// the request has a turn of that Mac. Fails if the request is answered first.
async fn asked(
    receiver: &mut mpsc::Receiver<HubMessage>,
    request: &mut JoinHandle<Answered>,
) -> String {
    tokio::select! {
        message = receiver.recv() => match message {
            Some(HubMessage::OpenAgentCircuit { circuit, .. }) => circuit,
            _ => panic!("the hub did not ask the Mac for a circuit"),
        },
        status = request => panic!("the inspection was answered {status:?} without a turn"),
    }
}

/// The Mac's end of a circuit.
type MacEnd = WsByteStream<TokioIo<Upgraded>>;

/// Joins `circuit` as Mac `host` and says the device is ready.
async fn join(shared: &Shared, host: &str, circuit: &str) -> MacEnd {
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
    mac
}

/// What the hub asks of the Mac next on `mac`, which shows the hub has let the inspection in.
async fn request(mac: &mut MacEnd) -> String {
    let request: agent::Request = agent::receive(mac, MAX_REQUEST).await.unwrap();
    request.tool
}

/// Joins `circuit` as Mac `host` and answers the screenshot it carries.
async fn answer(shared: &Shared, host: &str, circuit: &str) {
    let mut mac = join(shared, host, circuit).await;
    assert_eq!(request(&mut mac).await, "screenshot");
    serve(&mut mac).await;
}

/// Answers the screenshot the hub has asked for on `mac`, and lets the device go.
async fn serve(mac: &mut MacEnd) {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.resize(64, 0);
    png.extend_from_slice(b"\0\0\0\0IEND\xaeB`\x82");
    let image = Reply::Image {
        mime: "image/png".into(),
        data: STANDARD.encode(png),
    };
    agent::send(mac, &image, MAX_REPLY).await.unwrap();
    assert_eq!(request(mac).await, "disconnect_device");
    agent::send(mac, &Reply::Released, MAX_REQUEST)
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

/// Lets every task run until all of them wait. Time is paused and the runtime has one thread,
/// so the clock moves on (by this millisecond) only once nothing else can run.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(1)).await;
}

/// Whether the hub keeps `device` on Mac `host` for an inspection.
fn held(shared: &Shared, host: &str, device: &str) -> bool {
    lock(&shared.hosts)[host].agent_leases.contains_key(device)
}

/// Inspections are shared out by the device's Mac. Macs that never join their circuits hold none
/// of the hub's turns, however many there are, and once one of their inspections has run out of
/// time they hold one turn of their own each, and one more for each inspection that succeeds. A
/// turn comes back when its inspection runs out of time and when its client goes away.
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
            status(screenshot(&hub, host, DEVICES[4])).await,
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
            assert_eq!(status(request).await, StatusCode::OK);
        }
    };
    inspect_healthy(&mut healthy).await;

    // Every stalled inspection runs out of time and gives its turn back.
    for request in stalled {
        assert_eq!(status(request).await, StatusCode::GATEWAY_TIMEOUT);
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
            status(screenshot(&hub, host, DEVICES[1])).await,
            StatusCode::SERVICE_UNAVAILABLE,
            "a stalled Mac has more than one turn",
        );
    }
    inspect_healthy(&mut healthy).await;

    // A client that gives up gives the turn back.
    waiting.remove(0).abort();
    settle().await;
    assert!(!held(shared, "first-stalled", DEVICES[0]));
    let mut again = screenshot(&hub, "first-stalled", DEVICES[1]);
    let circuit = asked(&mut first, &mut again).await;

    // One success gives the Mac one more turn, not all of them.
    answer(shared, "first-stalled", &circuit).await;
    assert_eq!(status(again).await, StatusCode::OK);
    for device in &DEVICES[..2] {
        let mut request = screenshot(&hub, "first-stalled", device);
        asked(&mut first, &mut request).await;
        waiting.push(request);
    }
    assert_eq!(
        status(screenshot(&hub, "first-stalled", DEVICES[2])).await,
        StatusCode::SERVICE_UNAVAILABLE,
    );
    for request in waiting {
        request.abort();
    }
}

/// Takes a turn of Mac `host` for each device in `devices` with an inspection that the Mac joins,
/// says ready for, is asked and never answers. Each holds a turn of the hub.
async fn wedge(
    hub: &Hub,
    host: &str,
    receiver: &mut mpsc::Receiver<HubMessage>,
    devices: &[&str],
    ask: fn(&Hub, &str, &str) -> JoinHandle<Answered>,
) -> Vec<(JoinHandle<Answered>, MacEnd)> {
    let mut wedged = Vec::new();
    for device in devices {
        let mut inspection = ask(hub, host, device);
        let circuit = asked(receiver, &mut inspection).await;
        let mut end = join(&hub.shared, host, &circuit).await;
        request(&mut end).await;
        wedged.push((inspection, end));
    }
    wedged
}

/// A Mac that joins its circuits, says its device is ready and then goes quiet holds turns of the
/// hub. Whether the hub's time limit ends such an inspection or its client gives up first, the
/// Mac has stalled and keeps a single turn, so the other Macs get the hub's turns back.
#[tokio::test(start_paused = true)]
async fn macs_that_go_quiet_after_saying_ready_lose_their_turns() {
    let hub = hub();
    let shared = &hub.shared;
    let mut a = mac(shared, "quiet-a");
    let mut b = mac(shared, "quiet-b");
    let mut healthy = mac(shared, "healthy");
    let started = tokio::time::Instant::now();
    let mut wedged = wedge(&hub, "quiet-a", &mut a, &DEVICES[..4], screenshot).await;
    wedged.extend(wedge(&hub, "quiet-b", &mut b, &DEVICES[..4], screenshot).await);

    // Every turn of the hub is taken: another Mac's inspection is refused at once, and told when
    // to ask again.
    let refused = screenshot(&hub, "healthy", DEVICES[0]).await.unwrap();
    assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refused.retry_after.as_deref(), Some("2"));

    // A client gives up while its Mac has the request. The hub closes the circuit, which is how
    // the Mac learns to end the request and let the device go, and keeps the device for the five
    // seconds the Mac gives itself to do that.
    let (inspection, mut end) = wedged.remove(0);
    inspection.abort();
    assert!(
        agent::receive::<agent::Request>(&mut end, MAX_REQUEST)
            .await
            .is_err(),
        "the hub closed the circuit"
    );
    assert!(held(shared, "quiet-a", DEVICES[0]));
    tokio::time::sleep(Duration::from_secs(5)).await;
    settle().await;
    assert!(!held(shared, "quiet-a", DEVICES[0]));

    // The Mac stalled, and the turn of the hub went to the healthy Mac.
    assert_eq!(
        status(screenshot(&hub, "quiet-a", DEVICES[4])).await,
        StatusCode::SERVICE_UNAVAILABLE,
        "a Mac whose client gave up after it said ready has all of its turns",
    );
    let mut inspection = screenshot(&hub, "healthy", DEVICES[0]);
    let circuit = asked(&mut healthy, &mut inspection).await;
    answer(shared, "healthy", &circuit).await;
    assert_eq!(status(inspection).await, StatusCode::OK);

    // The hub's time limit ends the rest, and the other Mac has stalled too.
    for (inspection, _end) in wedged {
        assert_eq!(status(inspection).await, StatusCode::GATEWAY_TIMEOUT);
    }
    assert_eq!(started.elapsed(), Duration::from_secs(10));
    // Their devices are kept while the Macs let them go.
    tokio::time::sleep(Duration::from_secs(5)).await;
    settle().await;
    for (host, receiver) in [("quiet-a", &mut a), ("quiet-b", &mut b)] {
        let mut one = screenshot(&hub, host, DEVICES[4]);
        asked(receiver, &mut one).await;
        assert_eq!(
            status(screenshot(&hub, host, DEVICES[3])).await,
            StatusCode::SERVICE_UNAVAILABLE,
            "{host} stalled",
        );
        one.abort();
    }
}

/// An inspection whose Mac has said its device is ready waits for a turn of the hub, within its
/// own time limit, instead of being refused. Whether a turn comes or not, the session the Mac
/// started ends with the release exchange, and the device stays out of anyone else's hands until
/// the Mac says it has let it go.
#[tokio::test(start_paused = true)]
async fn an_inspection_waits_for_a_turn_of_the_hub_once_its_mac_is_ready() {
    let hub = hub();
    let shared = &hub.shared;
    let mut a = mac(shared, "quiet-a");
    let mut b = mac(shared, "quiet-b");
    let mut healthy = mac(shared, "healthy");
    let started = tokio::time::Instant::now();

    // Seven element trees take seven turns of the hub until they run out at 15 seconds. Two
    // screenshots of the healthy Mac get turns of their Mac, the first now and the second six
    // seconds later, and an eighth tree then takes the last turn of the hub before the healthy
    // Mac says its devices are ready.
    let mut wedged = wedge(&hub, "quiet-a", &mut a, &DEVICES[..4], tree).await;
    wedged.extend(wedge(&hub, "quiet-b", &mut b, &DEVICES[..3], tree).await);
    let mut first = screenshot(&hub, "healthy", DEVICES[0]);
    let first_circuit = asked(&mut healthy, &mut first).await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    let mut second = screenshot(&hub, "healthy", DEVICES[1]);
    let second_circuit = asked(&mut healthy, &mut second).await;
    let last = wedge(&hub, "quiet-b", &mut b, &DEVICES[3..4], tree).await;
    let mut first_end = join(shared, "healthy", &first_circuit).await;
    let mut second_end = join(shared, "healthy", &second_circuit).await;

    // No turn comes free within the first screenshot's 10 seconds. The Mac is asked to let the
    // device go rather than having its circuit dropped, and the client is told when to ask again.
    assert_eq!(request(&mut first_end).await, "disconnect_device");
    assert_eq!(started.elapsed(), Duration::from_secs(10));
    let refused = first.await.unwrap();
    assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refused.retry_after.as_deref(), Some("2"));
    settle().await;
    assert!(
        held(shared, "healthy", DEVICES[0]),
        "the device is kept until the Mac has let it go"
    );
    agent::send(&mut first_end, &Reply::Released, MAX_REQUEST)
        .await
        .unwrap();
    settle().await;
    assert!(!held(shared, "healthy", DEVICES[0]));

    // The seven trees run out at 15 seconds, within the second screenshot's 16, which then gets
    // its turn and its answer.
    let asked_for = tokio::select! {
        tool = request(&mut second_end) => tool,
        _ = &mut second => panic!("answered without a turn of the hub"),
    };
    assert_eq!(asked_for, "screenshot");
    assert_eq!(started.elapsed(), Duration::from_secs(15));
    serve(&mut second_end).await;
    assert_eq!(status(second).await, StatusCode::OK);
    for (inspection, _end) in wedged {
        assert_eq!(status(inspection).await, StatusCode::GATEWAY_TIMEOUT);
    }

    // Waiting for the hub is no stall: the healthy Mac still has all of its turns.
    let mut four = Vec::new();
    for device in &DEVICES[..4] {
        let mut inspection = screenshot(&hub, "healthy", device);
        asked(&mut healthy, &mut inspection).await;
        four.push(inspection);
    }
    assert_eq!(
        status(screenshot(&hub, "healthy", DEVICES[4])).await,
        StatusCode::SERVICE_UNAVAILABLE,
    );
    for inspection in four {
        inspection.abort();
    }
    for (inspection, _end) in last {
        assert_eq!(status(inspection).await, StatusCode::GATEWAY_TIMEOUT);
    }
}

/// A Mac that stalled is short of turns for a minute, unless its inspections succeed: each success
/// gives back one turn, and four in a row give it back all of them.
#[tokio::test(start_paused = true)]
async fn a_stalled_mac_gets_its_turns_back_one_success_at_a_time_or_after_a_minute() {
    let hub = hub();
    let shared = &hub.shared;
    let mut slow = mac(shared, "slow");

    // How many inspections the Mac may have at once now. The ones asked for are given up before
    // the Mac answers, which neither stalls the Mac nor gives a turn back.
    let turns = async |slow: &mut mpsc::Receiver<HubMessage>| {
        let mut taken = Vec::new();
        for device in DEVICES {
            let mut inspection = screenshot(&hub, "slow", device);
            tokio::select! {
                biased;
                message = slow.recv() => {
                    assert!(matches!(message, Some(HubMessage::OpenAgentCircuit { .. })));
                    taken.push(inspection);
                }
                answered = &mut inspection => {
                    assert_eq!(answered.unwrap().status, StatusCode::SERVICE_UNAVAILABLE);
                    break;
                }
            }
        }
        let count = taken.len();
        for inspection in taken {
            inspection.abort();
        }
        settle().await;
        count
    };
    let succeed = async |slow: &mut mpsc::Receiver<HubMessage>| {
        let mut inspection = screenshot(&hub, "slow", DEVICES[0]);
        let circuit = asked(slow, &mut inspection).await;
        answer(shared, "slow", &circuit).await;
        assert_eq!(status(inspection).await, StatusCode::OK);
    };
    let stall = async |slow: &mut mpsc::Receiver<HubMessage>| {
        let mut inspection = screenshot(&hub, "slow", DEVICES[0]);
        asked(slow, &mut inspection).await;
        assert_eq!(status(inspection).await, StatusCode::GATEWAY_TIMEOUT);
        settle().await;
    };

    assert_eq!(turns(&mut slow).await, 4);
    stall(&mut slow).await;
    assert_eq!(turns(&mut slow).await, 1);
    for back in 2..=4 {
        succeed(&mut slow).await;
        assert_eq!(turns(&mut slow).await, back);
    }

    // Another stall takes the Mac down to one turn; a minute later it has all of them again.
    succeed(&mut slow).await;
    stall(&mut slow).await;
    assert_eq!(turns(&mut slow).await, 1);
    tokio::time::sleep(Duration::from_secs(58)).await;
    assert_eq!(turns(&mut slow).await, 1, "still within the minute");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(turns(&mut slow).await, 4);
}

/// A Mac that drops the circuit after saying its device is ready has stalled, as has one that
/// answers but never says it has let the device go. The hub keeps that device until the Mac does,
/// or for 10 seconds at most.
#[tokio::test(start_paused = true)]
async fn a_mac_that_drops_its_circuit_or_keeps_the_device_has_stalled() {
    let hub = hub();
    let shared = &hub.shared;
    let mut dropping = mac(shared, "dropping");
    let mut keeping = mac(shared, "keeping");
    let started = tokio::time::Instant::now();

    let mut inspection = screenshot(&hub, "dropping", DEVICES[0]);
    let circuit = asked(&mut dropping, &mut inspection).await;
    let mut end = join(shared, "dropping", &circuit).await;
    assert_eq!(request(&mut end).await, "screenshot");
    drop(end);
    assert_eq!(status(inspection).await, StatusCode::BAD_GATEWAY);

    let mut inspection = screenshot(&hub, "keeping", DEVICES[0]);
    let circuit = asked(&mut keeping, &mut inspection).await;
    let mut end = join(shared, "keeping", &circuit).await;
    assert_eq!(request(&mut end).await, "screenshot");
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.resize(64, 0);
    png.extend_from_slice(b"\0\0\0\0IEND\xaeB`\x82");
    let image = Reply::Image {
        mime: "image/png".into(),
        data: STANDARD.encode(png),
    };
    agent::send(&mut end, &image, MAX_REPLY).await.unwrap();
    assert_eq!(request(&mut end).await, "disconnect_device");
    assert_eq!(status(inspection).await, StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(started.elapsed(), Duration::from_secs(10));
    settle().await;
    assert!(
        held(shared, "keeping", DEVICES[0]),
        "the device is kept while the Mac may still let it go"
    );
    agent::send(&mut end, &Reply::Released, MAX_REQUEST)
        .await
        .unwrap();
    settle().await;
    assert!(!held(shared, "keeping", DEVICES[0]));

    for (host, receiver) in [("dropping", &mut dropping), ("keeping", &mut keeping)] {
        let mut one = screenshot(&hub, host, DEVICES[1]);
        asked(receiver, &mut one).await;
        assert_eq!(
            status(screenshot(&hub, host, DEVICES[2])).await,
            StatusCode::SERVICE_UNAVAILABLE,
            "{host} stalled",
        );
        one.abort();
    }
}
