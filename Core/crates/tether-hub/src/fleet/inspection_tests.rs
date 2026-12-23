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
use crate::inspections::STALL_FLOOR;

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
        operations: false,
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
    lock(&shared.registry).fleet.hosts.push(record(id));
    connect(shared, id, CancellationToken::new()).0
}

fn record(id: &str) -> HostRecord {
    HostRecord {
        device_tags: Default::default(),
        drain_agents: false,
        id: id.into(),
        name: id.into(),
        token_hash: id.into(),
        created_at: now(),
    }
}

/// Connects Mac `id`, already registered, as a new connection that `cancel` ends.
fn connect(
    shared: &Shared,
    id: &str,
    cancel: CancellationToken,
) -> (mpsc::Receiver<HubMessage>, u64) {
    let (sender, receiver) = mpsc::channel(16);
    let connection = shared.attach_host(
        &record(id),
        sender,
        "test".into(),
        HostFeatures {
            sessions: true,
            admission: true,
            device_agent: true,
            ..Default::default()
        },
        cancel,
        Default::default(),
    );
    inventory(shared, id, connection, "booted");
    (receiver, connection)
}

/// Mac `id` reports its devices, the first of them in `first`, the others booted.
fn inventory(shared: &Shared, id: &str, connection: u64, first: &str) {
    let devices = DEVICES.map(|device| DeviceSummary {
        id: device.into(),
        name: device.into(),
        kind: "simulator".into(),
        platform: "iOS".into(),
        os_version: None,
        worker_image: None,
        service_tier: None,
        capabilities: Default::default(),
        state: if device == DEVICES[0] {
            first
        } else {
            "booted"
        }
        .into(),
        session: None,
        start: None,
        model: None,
        unavailable_reason: None,
        lab: None,
        tags: Vec::new(),
        traits: Default::default(),
    });
    shared.set_devices(id, connection, devices.into());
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
            crate::http::handle(shared.clone(), request, IpAddr::from([127, 0, 0, 1]), false)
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
    let mut mac = join_quietly(shared, host, circuit).await;
    agent::send(&mut mac, &Reply::Ready, MAX_REQUEST)
        .await
        .unwrap();
    mac
}

/// Joins `circuit` as Mac `host` without saying anything yet.
async fn join_quietly(shared: &Shared, host: &str, circuit: &str) -> MacEnd {
    let deliver = shared.claim_circuit(circuit, host).unwrap();
    let (socket, mac) = upgraded().await;
    let socket = WebSocketStream::from_raw_socket(TokioIo::new(socket), Role::Server, None).await;
    let _ = deliver.send(Circuit {
        socket,
        permit: None,
    });
    let mac = WebSocketStream::from_raw_socket(TokioIo::new(mac), Role::Client, None).await;
    WsByteStream::new(mac)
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

/// How many inspections Mac `host` may have at once now, counted on the devices the hub is not
/// keeping. The ones asked for are given up before the Mac answers, which neither stalls the Mac
/// nor keeps a device.
async fn turns(hub: &Hub, host: &str, receiver: &mut mpsc::Receiver<HubMessage>) -> usize {
    let mut taken = Vec::new();
    for device in DEVICES
        .into_iter()
        .filter(|device| !held(&hub.shared, host, device))
    {
        let mut inspection = screenshot(hub, host, device);
        tokio::select! {
            biased;
            message = receiver.recv() => {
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
}

/// Starts an inspection of `device` on Mac `host` that the Mac joins, says ready for and is asked,
/// and returns it with the Mac's end.
async fn admitted(
    hub: &Hub,
    host: &str,
    receiver: &mut mpsc::Receiver<HubMessage>,
    device: &str,
) -> (JoinHandle<Answered>, MacEnd) {
    let mut inspection = screenshot(hub, host, device);
    let circuit = asked(receiver, &mut inspection).await;
    let mut end = join(&hub.shared, host, &circuit).await;
    assert_eq!(request(&mut end).await, "screenshot");
    (inspection, end)
}

/// Whether the hub has closed the Mac's end of the circuit.
async fn closed(end: &mut MacEnd) -> bool {
    agent::receive::<agent::Request>(end, MAX_REQUEST)
        .await
        .is_err()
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

    // A client gives up once its Mac has had the request for long enough. The hub closes the
    // circuit, which is how the Mac learns to end the request and let the device go, and keeps
    // the device for five seconds while it does.
    tokio::time::sleep(STALL_FLOOR).await;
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
        "a Mac whose client gave up after it had the request for a while has stalled",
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

    assert_eq!(turns(&hub, "slow", &mut slow).await, 4);
    stall(&mut slow).await;
    assert_eq!(turns(&hub, "slow", &mut slow).await, 1);
    for back in 2..=4 {
        succeed(&mut slow).await;
        assert_eq!(turns(&hub, "slow", &mut slow).await, back);
    }

    // Another stall takes the Mac down to one turn; a minute later it has all of them again.
    succeed(&mut slow).await;
    stall(&mut slow).await;
    assert_eq!(turns(&hub, "slow", &mut slow).await, 1);
    tokio::time::sleep(Duration::from_secs(58)).await;
    assert_eq!(
        turns(&hub, "slow", &mut slow).await,
        1,
        "still within the minute"
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(turns(&hub, "slow", &mut slow).await, 4);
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

/// A device the hub keeps after a client hangs up counts against its Mac's turns, so hanging up
/// again and again keeps no more of a Mac's devices than it has turns, and an inspection of a
/// device that is being let go is told when to ask again.
#[tokio::test(start_paused = true)]
async fn hang_ups_keep_no_more_devices_than_the_mac_has_turns() {
    let hub = hub();
    let shared = &hub.shared;
    let mut polled = mac(shared, "polled");
    for device in &DEVICES[..INSPECTIONS_EACH_MAC] {
        let (inspection, mut end) = admitted(&hub, "polled", &mut polled, device).await;
        inspection.abort();
        assert!(closed(&mut end).await);
        settle().await;
        assert!(held(shared, "polled", device));
    }
    let fifth = screenshot(&hub, "polled", DEVICES[4]).await.unwrap();
    assert_eq!(fifth.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(fifth.retry_after.as_deref(), Some("2"));
    let kept = screenshot(&hub, "polled", DEVICES[0]).await.unwrap();
    assert_eq!(kept.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(kept.retry_after.as_deref(), Some("2"));
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        turns(&hub, "polled", &mut polled).await,
        4,
        "nobody stalled"
    );

    // A Mac that stalled has one turn, and a device kept for it uses that turn up.
    let mut stalling = mac(shared, "stalling");
    let (inspection, mut end) = admitted(&hub, "stalling", &mut stalling, DEVICES[0]).await;
    tokio::time::sleep(STALL_FLOOR).await;
    inspection.abort();
    assert!(closed(&mut end).await);
    let given_up = tokio::time::Instant::now();
    assert_eq!(
        status(screenshot(&hub, "stalling", DEVICES[1])).await,
        StatusCode::SERVICE_UNAVAILABLE,
    );
    tokio::time::sleep_until(given_up + Duration::from_millis(4_999)).await;
    assert_eq!(
        status(screenshot(&hub, "stalling", DEVICES[1])).await,
        StatusCode::SERVICE_UNAVAILABLE,
    );
    tokio::time::sleep_until(given_up + Duration::from_secs(5)).await;
    settle().await;
    assert_eq!(turns(&hub, "stalling", &mut stalling).await, 1);
}

/// A Mac stalls only for requests it has had for a while: not when the hub lets an inspection in
/// with little of its time left, not when a client hangs up as soon as the Mac has the request,
/// and not when the inspection ends because the device changed on the Mac.
#[tokio::test(start_paused = true)]
async fn a_mac_is_not_stalled_for_time_it_did_not_have() {
    let hub = hub();
    let shared = &hub.shared;
    let mut a = mac(shared, "quiet-a");
    let mut b = mac(shared, "quiet-b");
    let mut healthy = mac(shared, "healthy");
    let started = tokio::time::Instant::now();

    // Seven trees take seven turns of the hub until 15 seconds. The healthy Mac's screenshot,
    // asked for at 6 seconds, waits for the hub and is let in at 15 with one second left. The Mac
    // needs a second and a half, so the hub gives up at 16.
    let wedged = wedge(&hub, "quiet-a", &mut a, &DEVICES[..4], tree).await;
    let mut wedged_b = wedge(&hub, "quiet-b", &mut b, &DEVICES[..3], tree).await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    let mut late = screenshot(&hub, "healthy", DEVICES[0]);
    let circuit = asked(&mut healthy, &mut late).await;
    wedged_b.extend(wedge(&hub, "quiet-b", &mut b, &DEVICES[3..4], tree).await);
    let mut end = join(shared, "healthy", &circuit).await;
    assert_eq!(request(&mut end).await, "screenshot");
    assert_eq!(started.elapsed(), Duration::from_secs(15));
    assert_eq!(status(late).await, StatusCode::GATEWAY_TIMEOUT);
    assert!(closed(&mut end).await);
    for (inspection, _end) in wedged.into_iter().chain(wedged_b.drain(..3)) {
        assert_eq!(status(inspection).await, StatusCode::GATEWAY_TIMEOUT);
    }
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(turns(&hub, "healthy", &mut healthy).await, 4, "let in late");

    // A client that hangs up as soon as the Mac has the request.
    let (inspection, mut end) = admitted(&hub, "healthy", &mut healthy, DEVICES[1]).await;
    inspection.abort();
    assert!(closed(&mut end).await);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        turns(&hub, "healthy", &mut healthy).await,
        4,
        "given up at once"
    );

    // The device stops being booted while the Mac has the request: the inspection ends, and the
    // device is no longer the hub's to keep.
    lock(&shared.registry).fleet.hosts.push(record("leaving"));
    let (mut leaving, connection) = connect(shared, "leaving", CancellationToken::new());
    let (inspection, _end) = admitted(&hub, "leaving", &mut leaving, DEVICES[0]).await;
    tokio::time::sleep(STALL_FLOOR).await;
    inventory(shared, "leaving", connection, "shutdown");
    assert_eq!(status(inspection).await, StatusCode::BAD_GATEWAY);
    inventory(shared, "leaving", connection, "booted");
    settle().await;
    assert_eq!(
        turns(&hub, "leaving", &mut leaving).await,
        4,
        "the device changed"
    );
    for (inspection, _end) in wedged_b {
        assert_eq!(status(inspection).await, StatusCode::GATEWAY_TIMEOUT);
    }
}

/// A success gives a stalled Mac a turn back only if the hub let its inspection in after the
/// Mac's latest stall: inspections that were already under way say nothing about whether the Mac
/// has recovered.
#[tokio::test(start_paused = true)]
async fn a_success_let_in_before_the_stall_gives_no_turn_back() {
    let hub = hub();
    let shared = &hub.shared;
    let mut flaky = mac(shared, "flaky");
    let (stalled, mut stalled_end) = admitted(&hub, "flaky", &mut flaky, DEVICES[0]).await;
    let (answered, mut answered_end) = admitted(&hub, "flaky", &mut flaky, DEVICES[1]).await;
    tokio::time::sleep(STALL_FLOOR).await;
    stalled.abort();
    assert!(closed(&mut stalled_end).await);
    serve(&mut answered_end).await;
    assert_eq!(status(answered).await, StatusCode::OK);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(turns(&hub, "flaky", &mut flaky).await, 1);
}

/// A Mac that answers but never says it has let the device go keeps the device for 10 seconds
/// after its inspection ends, and not a moment longer.
#[tokio::test(start_paused = true)]
async fn a_device_the_mac_never_says_it_let_go_is_kept_for_ten_seconds() {
    let hub = hub();
    let shared = &hub.shared;
    let mut keeping = mac(shared, "keeping");
    let started = tokio::time::Instant::now();
    let (inspection, mut end) = admitted(&hub, "keeping", &mut keeping, DEVICES[0]).await;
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
    let ended = started + Duration::from_secs(10);
    tokio::time::sleep_until(ended + Duration::from_millis(9_999)).await;
    assert!(held(shared, "keeping", DEVICES[0]), "kept at 9.999 seconds");
    tokio::time::sleep_until(ended + Duration::from_secs(10)).await;
    settle().await;
    assert!(!held(shared, "keeping", DEVICES[0]), "let go at 10 seconds");
    assert!(closed(&mut end).await);
}

/// When the Mac's connection ends while the hub keeps one of its devices, the hub stops waiting
/// at once, and the Mac finds the device free when it connects again.
#[tokio::test(start_paused = true)]
async fn a_kept_device_is_let_go_when_its_mac_disconnects() {
    let hub = hub();
    let shared = &hub.shared;
    lock(&shared.registry).fleet.hosts.push(record("leaving"));
    let cancel = CancellationToken::new();
    let (mut leaving, _) = connect(shared, "leaving", cancel.clone());
    let (inspection, mut end) = admitted(&hub, "leaving", &mut leaving, DEVICES[0]).await;
    serve_without_release(&mut end).await;
    inspection.abort();
    settle().await;
    assert!(
        held(shared, "leaving", DEVICES[0]),
        "kept while the Mac lets it go"
    );
    assert_eq!(
        turns(&hub, "leaving", &mut leaving).await,
        INSPECTIONS_EACH_MAC - 1,
        "the kept device uses one of the Mac's turns"
    );
    let cancelled = tokio::time::Instant::now();
    cancel.cancel();
    assert!(closed(&mut end).await);
    assert!(
        cancelled.elapsed() < Duration::from_secs(1),
        "the hub stopped waiting at once"
    );
    assert!(!held(shared, "leaving", DEVICES[0]));

    let (mut again, _) = connect(shared, "leaving", CancellationToken::new());
    let mut inspection = screenshot(&hub, "leaving", DEVICES[0]);
    asked(&mut again, &mut inspection).await;
    inspection.abort();
}

/// Answers the screenshot the hub has asked for on `mac` and takes the request to let the device
/// go, without answering it.
async fn serve_without_release(mac: &mut MacEnd) {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.resize(64, 0);
    png.extend_from_slice(b"\0\0\0\0IEND\xaeB`\x82");
    let image = Reply::Image {
        mime: "image/png".into(),
        data: STANDARD.encode(png),
    };
    agent::send(mac, &image, MAX_REPLY).await.unwrap();
    assert_eq!(request(mac).await, "disconnect_device");
}

/// A client that gives up while its inspection waits for a turn of the hub leaves the Mac to let
/// the device go, and the device keeps one of the Mac's turns until it has. Waiting for the hub
/// is no stall.
#[tokio::test(start_paused = true)]
async fn a_device_given_up_while_waiting_for_the_hub_keeps_its_turn_of_the_mac() {
    let hub = hub();
    let shared = &hub.shared;
    let mut a = mac(shared, "quiet-a");
    let mut b = mac(shared, "quiet-b");
    let mut healthy = mac(shared, "healthy");
    // The healthy Mac is asked while the hub still has a turn, which an eighth inspection of the
    // quiet Macs then takes before the healthy Mac says its device is ready.
    let mut wedged = wedge(&hub, "quiet-a", &mut a, &DEVICES[..4], screenshot).await;
    let _wedged_b = wedge(&hub, "quiet-b", &mut b, &DEVICES[..3], screenshot).await;
    let mut inspection = screenshot(&hub, "healthy", DEVICES[0]);
    let circuit = asked(&mut healthy, &mut inspection).await;
    let _last = wedge(&hub, "quiet-b", &mut b, &DEVICES[3..4], screenshot).await;
    let mut end = join(shared, "healthy", &circuit).await;
    settle().await;
    inspection.abort();
    assert_eq!(request(&mut end).await, "disconnect_device");
    settle().await;
    assert!(held(shared, "healthy", DEVICES[0]));
    // A turn of the hub comes free, so that the healthy Mac's own turns can be counted.
    wedged.pop().unwrap().0.abort();
    settle().await;
    assert_eq!(
        turns(&hub, "healthy", &mut healthy).await,
        INSPECTIONS_EACH_MAC - 1,
        "the kept device uses one of the Mac's turns"
    );
    agent::send(&mut end, &Reply::Released, MAX_REQUEST)
        .await
        .unwrap();
    settle().await;
    assert!(!held(shared, "healthy", DEVICES[0]));
    assert_eq!(
        turns(&hub, "healthy", &mut healthy).await,
        INSPECTIONS_EACH_MAC,
        "waiting for the hub is no stall"
    );
}

/// A Mac whose connection goes while the hub has let one of its inspections in has stalled, even
/// though the inspection ends the way it does when a device changes on the Mac.
#[tokio::test(start_paused = true)]
async fn a_mac_whose_connection_goes_during_an_inspection_has_stalled() {
    let hub = hub();
    let shared = &hub.shared;
    lock(&shared.registry).fleet.hosts.push(record("leaving"));
    let cancel = CancellationToken::new();
    let (mut leaving, _) = connect(shared, "leaving", cancel.clone());
    let (inspection, _end) = admitted(&hub, "leaving", &mut leaving, DEVICES[0]).await;
    cancel.cancel();
    assert_eq!(status(inspection).await, StatusCode::BAD_GATEWAY);
    let (mut again, _) = connect(shared, "leaving", CancellationToken::new());
    assert_eq!(turns(&hub, "leaving", &mut again).await, 1);
}

/// A Mac that drops the circuit before it says the device is ready has not stalled: it holds no
/// turn of the hub, and the hub has not let the inspection in.
#[tokio::test(start_paused = true)]
async fn a_mac_that_drops_its_circuit_before_the_device_is_ready_keeps_its_turns() {
    let hub = hub();
    let shared = &hub.shared;
    let mut dropping = mac(shared, "dropping");
    let mut inspection = screenshot(&hub, "dropping", DEVICES[0]);
    let circuit = asked(&mut dropping, &mut inspection).await;
    tokio::time::sleep(STALL_FLOOR).await;
    drop(join_quietly(shared, "dropping", &circuit).await);
    assert_eq!(status(inspection).await, StatusCode::BAD_GATEWAY);
    settle().await;
    assert_eq!(
        turns(&hub, "dropping", &mut dropping).await,
        INSPECTIONS_EACH_MAC
    );
}
