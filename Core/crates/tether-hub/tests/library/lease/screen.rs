//! The screen of a booked device, from a program at the hub to a Mac that writes down its touches.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::{SinkExt, StreamExt};
use tether_hub_link::dial::HubStream;
use tether_hub_link::lease::screen::{
    Code as End, Codec, Feed, Format, INPUT_GOES_ON, Inputs, MAX_PICTURE, Options, PICTURE_HEADER,
    Phase, Pictures, Touch, Touched,
};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use super::*;
use crate::support::Answer;

/// The screen of the Mac's one device.
#[derive(Default)]
pub(super) struct Glass {
    pub(super) refuse_start: AtomicBool,
    down: Mutex<Vec<u8>>,
    log: Mutex<Vec<String>>,
    pictures: Mutex<Option<Arc<Pictures>>>,
    /// Its device has no encoder for H.264.
    jpeg_only: AtomicBool,
}

impl Glass {
    pub(super) fn write(&self, line: String) {
        self.log.lock().unwrap().push(line);
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn pictures(&self) -> Arc<Pictures> {
        self.pictures.lock().unwrap().clone().unwrap()
    }
}

/// The glass as a hold has it.
pub(super) struct Shown(pub(super) Arc<Glass>);

struct Running;

impl Feed for Running {
    fn keyframe(&self) {}
}

#[async_trait]
impl ScreenDevice for Shown {
    async fn inputs(&self) -> Inputs {
        Inputs {
            features: vec!["touch"],
            fingers: 2,
        }
    }

    async fn open(&self, options: Options, pictures: Arc<Pictures>) -> Result<Box<dyn Feed>, End> {
        if options.jpeg_fps.is_none() && self.0.jpeg_only.load(Ordering::SeqCst) {
            return Err(End::H264NotOffered);
        }
        pictures.format(Format {
            codec: match options.jpeg_fps {
                Some(_) => Codec::Jpeg,
                None => Codec::H264,
            },
            width: 400,
            height: 800,
            point_width: 200.0,
            point_height: 400.0,
            scale: 2.0,
            orientation: "portrait".into(),
        });
        self.0.write(format!("open {:?}", options.jpeg_fps));
        *self.0.pictures.lock().unwrap() = Some(pictures);
        Ok(Box::new(Running))
    }

    async fn touch(&self, touches: &[Touch]) -> Touched {
        let mut down = self.0.down.lock().unwrap();
        for touch in touches {
            match touch.phase {
                Phase::Begin => down.push(touch.finger),
                Phase::Move => {}
                Phase::End => down.retain(|finger| *finger != touch.finger),
            }
            self.0.write(format!("{:?} {}", touch.phase, touch.finger));
        }
        Touched {
            result: Ok(()),
            down: !down.is_empty(),
        }
    }

    async fn lift(&self) -> bool {
        self.0.down.lock().unwrap().clear();
        self.0.write("lifted".into());
        true
    }
}

type Socket = WebSocketStream<HubStream>;

async fn open(hub: &Hub, path: &str, token: &str) -> Socket {
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_PICTURE))
        .max_frame_size(Some(MAX_PICTURE));
    (hub.dialer())
        .open_with_config(path, token, config)
        .await
        .unwrap()
}

/// The next message that is no ping, or None once the socket is over.
async fn next(socket: &mut Socket) -> Option<Message> {
    let read = async {
        loop {
            match socket.next().await?.ok()? {
                Message::Ping(_) | Message::Pong(_) => {}
                Message::Close(_) => return None,
                message => return Some(message),
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(60), read)
        .await
        .expect("the hub sent something in time")
}

async fn said(socket: &mut Socket) -> Value {
    match next(socket).await {
        Some(Message::Text(text)) => serde_json::from_str(&text).unwrap(),
        other => panic!("a text message was expected, not {other:?}"),
    }
}

async fn tell(socket: &mut Socket, message: Value) {
    let message = Message::Text(message.to_string().into());
    socket.send(message).await.unwrap();
}

fn finger(seq: u64, phase: &str) -> Value {
    json!({"type": "touch", "seq": seq, "touches": [{"finger": 0, "phase": phase, "x": 0.5, "y": 0.25}]})
}

/// The status and the code the hub answers a request for a screen with.
async fn answer(hub: &Hub, path: &str, token: &str) -> (u16, String) {
    let auth = format!("Bearer {token}");
    let headers = [
        ("authorization", auth.as_str()),
        ("connection", "Upgrade"),
        ("upgrade", "websocket"),
        ("sec-websocket-version", "13"),
        ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
    ];
    let answer = hub.fleet.send("GET", path, &headers, "").await;
    let body = serde_json::from_slice::<Value>(&answer.body).unwrap_or_default();
    let code = body["code"].as_str().unwrap_or_default().to_owned();
    (answer.status.as_u16(), code)
}

fn refusal(status: u16, code: &str) -> (u16, String) {
    (status, code.to_owned())
}

/// A hub with a Mac that offers `features`, and the token of an agent.
async fn started(
    name: &str,
    features: Vec<Feature>,
) -> (Hub, String, Arc<Glass>, impl Sized, tempfile::TempDir) {
    let hub = Hub::start(name).await;
    let (mac_token, _) = hub.token("Worker", true).await;
    let (token, _) = hub.token("Agent", false).await;
    let folder = tempfile::tempdir().unwrap();
    let mac = LeaseMac::offering(Some(folder.path().join("Lease Files")), features);
    let glass = mac.glass.clone();
    let connected = (hub.fleet)
        .connect_actions(&mac_token, &hub.page, mac, true)
        .await;
    (hub, token, glass, connected, folder)
}

#[tokio::test]
async fn pictures_and_touches_cross_the_hub_for_whoever_attached_the_booking() {
    let (hub, token, glass, _mac, _folder) = started("screen-cross", vec![Feature::Screen]).await;
    let (other, _) = hub.token("Other", false).await;
    let (path, attach) = hub.book(&token).await;
    let screen = format!("{path}/screen");
    let shown = hub.devices(&token).await[0]["capabilities"].clone();
    assert!(shown.as_array().unwrap().contains(&json!("screen")));

    assert_eq!(
        answer(&hub, &screen, &token).await,
        refusal(409, "not_ready")
    );
    let mut held = hub.attach(&attach, &token).await;
    // Another token does not learn that the booking exists.
    assert_eq!(answer(&hub, &screen, &other).await.0, 404);
    for query in [
        "fps=5",
        "codec=jpeg&fps=16",
        "codec=vp9",
        "codec=jpeg&codec=jpeg",
    ] {
        let path = format!("{screen}?{query}");
        assert_eq!(answer(&hub, &path, &token).await.0, 400, "{query}");
    }
    // Nothing of these reached the device.
    assert_eq!(glass.log(), Vec::<String>::new());

    let mut socket = open(&hub, &format!("{screen}?codec=jpeg&fps=3"), &token).await;
    let hello = said(&mut socket).await;
    assert_eq!(hello["type"], "hello");
    assert_eq!(
        (&hello["codec"], &hello["fingers"]),
        (&json!("jpeg"), &json!(2))
    );
    assert_eq!(glass.log(), ["open Some(3)"]);
    assert_eq!(
        answer(&hub, &screen, &token).await,
        refusal(409, "already_attached")
    );

    // Larger than a message between the hub and the Mac may be.
    let picture = vec![7; 300_000];
    glass.pictures().picture(true, 5, &picture);
    let Some(Message::Binary(bytes)) = next(&mut socket).await else {
        panic!("a picture was expected");
    };
    assert_eq!(
        bytes[..PICTURE_HEADER],
        [1, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5]
    );
    assert!(bytes[PICTURE_HEADER..] == picture[..]);

    // While a finger is down no tool runs, and afterwards it does.
    let request = Request {
        tool: "screenshot".into(),
        arguments: Default::default(),
    };
    for (seq, phase, refused) in [(1, "begin", true), (2, "end", false)] {
        tell(&mut socket, finger(seq, phase)).await;
        let accepted = json!({"type": "accepted", "seq": seq});
        assert_eq!(said(&mut socket).await, accepted);
        agent::send(&mut held, &request, MAX_REQUEST).await.unwrap();
        match agent::receive(&mut held, MAX_REPLY).await.unwrap() {
            Reply::Failed { message } => {
                assert!(refused && message == INPUT_GOES_ON, "{message}");
            }
            Reply::Done { .. } => assert!(!refused),
            _ => panic!("unexpected reply"),
        }
    }
    assert_eq!(glass.log()[1..], ["Begin 0", "End 0"]);
}

#[tokio::test]
async fn text_buttons_scrolls_and_rotations_from_the_socket_reach_the_device() {
    let (hub, token, glass, _mac, _folder) = started("screen-inputs", vec![Feature::Screen]).await;
    let (path, attach) = hub.book(&token).await;
    let _held = hub.attach(&attach, &token).await;
    let mut socket = open(&hub, &format!("{path}/screen"), &token).await;
    assert_eq!(said(&mut socket).await["type"], "hello");

    for (seq, message) in [
        json!({"type": "text", "text": "Lakeside"}),
        json!({"type": "key", "key": "return"}),
        json!({"type": "button", "button": "home"}),
        json!({"type": "scroll", "direction": "down", "distance": 0.5}),
        json!({"type": "orientation", "orientation": "landscape_left"}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut message = message;
        message["seq"] = json!(seq + 1);
        tell(&mut socket, message).await;
        let accepted = json!({"type": "accepted", "seq": seq + 1});
        assert_eq!(said(&mut socket).await, accepted);
    }
    let reached = [
        r#"type_text {"text":"Lakeside"}"#,
        r#"press_key {"key":"return"}"#,
        r#"press_button {"button":"home"}"#,
        r#"scroll {"direction":"down","distance":0.5}"#,
        r#"rotate {"orientation":"landscape_left"}"#,
    ];
    assert_eq!(glass.log()[1..], reached);

    // What names no button does not reach the device, and neither does anything typed while a
    // finger is down.
    tell(&mut socket, json!({"type": "button", "seq": 6})).await;
    assert_eq!(said(&mut socket).await["code"], "invalid_request");
    tell(&mut socket, finger(7, "begin")).await;
    assert_eq!(said(&mut socket).await["type"], "accepted");
    tell(
        &mut socket,
        json!({"type": "text", "seq": 8, "text": "late"}),
    )
    .await;
    let refused = said(&mut socket).await;
    assert_eq!(refused["code"], "finger_down", "{refused}");
    assert_eq!(glass.log()[1 + reached.len()..], ["Begin 0"]);
}

#[tokio::test]
async fn a_finger_that_is_down_is_lifted_when_the_socket_or_the_hold_ends() {
    let (hub, token, glass, _mac, _folder) = started("screen-lift", vec![Feature::Screen]).await;
    let (path, attach) = hub.book(&token).await;
    let screen = format!("{path}/screen");
    let held = hub.attach(&attach, &token).await;

    // The program goes away without a word.
    let mut socket = open(&hub, &screen, &token).await;
    assert_eq!(said(&mut socket).await["type"], "hello");
    tell(&mut socket, finger(1, "begin")).await;
    assert_eq!(said(&mut socket).await["type"], "accepted");
    drop(socket);
    let lifted = || glass.log().iter().filter(|line| *line == "lifted").count();
    eventually("the finger is lifted", async || lifted() == 1).await;

    // The hold itself goes on, and lets the program connect again.
    let mut socket = None;
    eventually("a socket after the last one", async || {
        socket = hub.dialer().open(&screen, &token).await.ok();
        socket.is_some()
    })
    .await;
    let mut socket = socket.unwrap();
    assert_eq!(said(&mut socket).await["type"], "hello");
    tell(&mut socket, finger(1, "begin")).await;
    assert_eq!(said(&mut socket).await["type"], "accepted");
    let pictures = glass.pictures();
    drop(held);
    let ended = said(&mut socket).await;
    assert_eq!(
        (&ended["type"], &ended["code"]),
        (&json!("ended"), &json!("hold_ended"))
    );
    pictures.picture(true, 9, b"late");
    assert!(next(&mut socket).await.is_none());
    eventually("the second finger is lifted", async || lifted() == 2).await;
    assert!(glass.down.lock().unwrap().is_empty());
    eventually("the screen of a hold that is over is refused", async || {
        answer(&hub, &screen, &token).await == refusal(409, "hold_ended")
    })
    .await;
}

#[tokio::test]
async fn whoever_got_the_booking_opens_its_screen_only_when_the_owner_said_so() {
    let (hub, token, _, _mac, _folder) = started("screen-guest", vec![Feature::Screen]).await;
    let auth = format!("Bearer {token}");
    let headers = [("authorization", auth.as_str())];
    for (allow, status) in [(json!([]), 403), (json!(["screen"]), 101)] {
        let (path, attach) = hub.book(&token).await;
        let made = ok(hub
            .fleet
            .send(
                "POST",
                &format!("{path}/handover"),
                &headers,
                json!({"allow": allow}).to_string(),
            )
            .await);
        assert_eq!(made["allow"], allow);
        let secret = made["secret"].as_str().unwrap();
        let held = hub.attach(&attach, secret).await;
        let screen = format!("{path}/screen");
        // The owner gave the device away, and does not look over the other's shoulder.
        assert_eq!(
            answer(&hub, &screen, &token).await,
            refusal(403, "forbidden")
        );
        assert_eq!(answer(&hub, &screen, secret).await.0, status, "{allow}");
        drop(held);
        eventually("the booking is over", async || {
            let receipt = ok(hub.fleet.send("GET", &path, &headers, "").await);
            receipt["status"] == "ended"
        })
        .await;
    }
}

#[tokio::test]
async fn a_mac_that_did_not_turn_it_on_and_a_pool_without_it_are_told_apart() {
    let (hub, token, glass, _mac, _folder) = started("screen-off", vec![Feature::Files]).await;
    let (path, attach) = hub.book(&token).await;
    let _held = hub.attach(&attach, &token).await;
    let refused = |answer: Answer| answer.json()["error"].as_str().unwrap().to_owned();
    let auth = format!("Bearer {token}");
    let headers = [
        ("authorization", auth.as_str()),
        ("connection", "Upgrade"),
        ("upgrade", "websocket"),
        ("sec-websocket-version", "13"),
        ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
    ];
    let screen = format!("{path}/screen");
    let said = refused(hub.fleet.send("GET", &screen, &headers, "").await);
    assert!(said.contains("--fleet-agent-screen"), "{said}");

    let mut pooled = Hub::start("screen-pool").await;
    let (mac_token, mac_id) = pooled.token("Worker", true).await;
    let (token, token_id) = pooled.token("Agent", false).await;
    std::fs::write(
        pooled.fleet.state_dir.join("device-pools.json"),
        json!([{"mac":mac_id,"mode":"shared","tokens":[token_id],"allow":["files"]}]).to_string(),
    )
    .unwrap();
    pooled.fleet.restart().await;
    let folder = tempfile::tempdir().unwrap();
    let mac = LeaseMac::offering(
        Some(folder.path().join("Lease Files")),
        vec![Feature::Files, Feature::Screen],
    );
    let _mac = (pooled.fleet)
        .connect_actions(&mac_token, &pooled.page, mac, true)
        .await;
    let (path, attach) = pooled.book(&token).await;
    let mut held = pooled.attach(&attach, &token).await;
    let auth = format!("Bearer {token}");
    let mut headers = headers;
    headers[0].1 = auth.as_str();
    let screen = format!("{path}/screen");
    let said = refused(pooled.fleet.send("GET", &screen, &headers, "").await);
    assert!(said.contains("allow list"), "{said}");
    // The lease channel knows nothing of the screen.
    let grant = ask_for_channel(&mut held).await.unwrap();
    assert_eq!(grant.allow, vec![Feature::Files]);
    assert_eq!(glass.log(), Vec::<String>::new());
}

fn words(device: &Value) -> Vec<&str> {
    let words = device["capabilities"].as_array().unwrap();
    words.iter().filter_map(Value::as_str).collect()
}

#[tokio::test]
async fn a_linux_worker_shows_its_emulator_once_its_operator_turned_it_on() {
    for offered in [false, true] {
        let hub = Hub::start(&format!("screen-linux-{offered}")).await;
        let (worker_token, _) = hub.token("Worker", true).await;
        let (token, _) = hub.token("Agent", false).await;
        let folder = tempfile::tempdir().unwrap();
        let features = offered.then_some(Feature::Screen);
        let worker = LeaseMac::linux_worker(
            folder.path().join("Leases"),
            features.into_iter().collect(),
            if offered { &[] } else { &["screen_h264"] },
        );
        worker.glass.jpeg_only.store(true, Ordering::SeqCst);
        let _worker = hub.connect_linux(&worker_token, worker).await;
        let android = json!({"platform": "android"});
        let (path, attach) = hub.book_match(&token, android).await;
        let mut held = hub.attach(&attach, &token).await;
        // What needs a Mac says so, whatever else the machine offers.
        assert_eq!(
            ask_for_channel(&mut held).await.unwrap_err(),
            lease::NOT_ON_LINUX
        );
        let listed = hub.devices(&token).await;
        // It says that this one has no H.264, and nothing about a screen that is not there.
        assert_eq!(words(&listed[0]).contains(&"screen"), offered);
        assert!(!words(&listed[0]).contains(&"screen_h264"));
        let screen = format!("{path}/screen");
        if !offered {
            let auth = format!("Bearer {token}");
            let headers = [
                ("authorization", auth.as_str()),
                ("connection", "Upgrade"),
                ("upgrade", "websocket"),
                ("sec-websocket-version", "13"),
                ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ];
            let answer = hub.fleet.send("GET", &screen, &headers, "").await;
            assert_eq!(answer.status, StatusCode::FORBIDDEN);
            let said = answer.json()["error"].as_str().unwrap().to_owned();
            assert!(said.contains("\"screen\" in limits.offer"), "{said}");
            continue;
        }
        let mut socket = open(&hub, &screen, &token).await;
        let ended = said(&mut socket).await;
        assert_eq!(
            (&ended["type"], &ended["code"]),
            (&json!("ended"), &json!("h264_not_offered"))
        );
        assert!(next(&mut socket).await.is_none());
        // The hold goes on, and JPEG is there.
        let mut socket = None;
        eventually("a socket for JPEG", async || {
            let path = format!("{screen}?codec=jpeg");
            socket = hub.dialer().open(&path, &token).await.ok();
            socket.is_some()
        })
        .await;
        assert_eq!(said(&mut socket.unwrap()).await["codec"], "jpeg");
    }
}

/// Every device of a Mac gives H.264, also of one that does not know the word yet.
#[tokio::test]
async fn a_program_can_ask_for_a_device_that_shows_h264() {
    let (hub, token, _, _mac, _folder) = started("screen-word", vec![Feature::Screen]).await;
    let wanted =
        |platform: &str| json!({"platform": platform, "capabilities": "screen,screen_h264"});
    hub.book_match(&token, wanted("ios")).await;
    let (worker_token, _) = hub.token("Linux", true).await;
    let folder = tempfile::tempdir().unwrap();
    let worker = LeaseMac::linux_worker(
        folder.path().join("Leases"),
        vec![Feature::Screen],
        &["screen_h264"],
    );
    let _worker = hub.connect_linux(&worker_token, worker).await;
    hub.book_match(&token, wanted("android")).await;
}

#[tokio::test]
async fn two_members_watch_two_emulators_and_a_removed_one_loses_theirs() {
    let hub = Hub::start("screen-members").await;
    let member = crate::colleague(&hub.fleet, &hub.cookie, "qa").await;
    let folder = tempfile::tempdir().unwrap();
    let mut workers = Vec::new();
    for name in ["One", "Two"] {
        let (worker_token, _) = hub.token(name, true).await;
        let worker = LeaseMac::linux_worker(
            folder.path().join(name),
            vec![Feature::Screen],
            &["screen_h264"],
        );
        let glass = worker.glass.clone();
        workers.push((glass, hub.connect_linux(&worker_token, worker).await));
    }
    let mut sockets = Vec::new();
    for (cookie, name) in [(&member, "Theirs"), (&hub.cookie, "Mine")] {
        let (token, _) = hub.token_of(cookie, name, false).await;
        let android = json!({"platform": "android"});
        let (path, attach) = hub.book_match(&token, android).await;
        let held = hub.attach(&attach, &token).await;
        let mut socket = open(&hub, &format!("{path}/screen"), &token).await;
        assert_eq!(said(&mut socket).await["type"], "hello");
        tell(&mut socket, finger(1, "begin")).await;
        assert_eq!(said(&mut socket).await["type"], "accepted");
        sockets.push((socket, held));
    }
    // Each has an emulator of their own.
    for (glass, _) in &workers {
        assert_eq!(glass.log(), ["open None", "Begin 0"]);
    }
    let account = ok(hub.fleet.get("/api/account", &hub.cookie).await);
    let members = account["members"].as_array().unwrap();
    let id = &members.iter().find(|one| one["name"] == "qa").unwrap()["id"];
    let removal = json!({"action": "remove", "id": id});
    ok(send(&hub.fleet, &hub.cookie, "POST", "/api/account", removal).await);
    let (mut mine, _held) = sockets.pop().unwrap();
    let (mut theirs, _) = sockets.pop().unwrap();
    assert_eq!(said(&mut theirs).await["code"], "hold_ended");
    assert!(next(&mut theirs).await.is_none());
    let lifted = || {
        let glasses = workers.iter();
        glasses
            .filter(|(glass, _)| glass.log().contains(&"lifted".to_owned()))
            .count()
    };
    eventually("their finger is lifted", async || lifted() == 1).await;
    // The other member's drag goes on.
    tell(&mut mine, finger(2, "end")).await;
    assert_eq!(said(&mut mine).await["type"], "accepted");
    assert_eq!(lifted(), 1);
}

/// A token that is revoked loses the picture at once, in the middle of a drag.
#[tokio::test]
async fn a_revoked_token_loses_the_screen_and_the_finger_goes_up() {
    let hub = Hub::start("screen-revoked").await;
    let (mac_token, _) = hub.token("Worker", true).await;
    let (token, token_id) = hub.token("Agent", false).await;
    let folder = tempfile::tempdir().unwrap();
    let mac = LeaseMac::offering(
        Some(folder.path().join("Lease Files")),
        vec![Feature::Screen],
    );
    let glass = mac.glass.clone();
    let _mac = (hub.fleet)
        .connect_actions(&mac_token, &hub.page, mac, true)
        .await;
    let (path, attach) = hub.book(&token).await;
    let _held = hub.attach(&attach, &token).await;
    let mut socket = open(&hub, &format!("{path}/screen"), &token).await;
    assert_eq!(said(&mut socket).await["type"], "hello");
    for (seq, phase) in [(1, "begin"), (2, "move")] {
        tell(&mut socket, finger(seq, phase)).await;
        assert_eq!(said(&mut socket).await["type"], "accepted");
    }
    hub.revoke(&token_id).await;
    assert_eq!(said(&mut socket).await["code"], "hold_ended");
    assert!(next(&mut socket).await.is_none());
    eventually("the finger is lifted", async || {
        glass.log().last().is_some_and(|line| line == "lifted")
    })
    .await;
}

#[tokio::test]
async fn dashboard_screen_takes_only_its_own_reserved_linux_emulator() {
    dashboard_screen("dashboard-screen", false).await;
}

#[tokio::test]
async fn dashboard_screen_explains_a_refused_cold_start() {
    dashboard_screen("dashboard-screen-refused", true).await;
}

async fn dashboard_screen(name: &str, refuse: bool) {
    let hub = Hub::start(name).await;
    let (worker_token, _) = hub.token("Worker", true).await;
    let (token, id) = hub.token("Developer", false).await;
    let folder = tempfile::tempdir().unwrap();
    let worker = LeaseMac::linux_worker(folder.path().join("Leases"), vec![Feature::Screen], &[]);
    let glass = worker.glass.clone();
    let _worker = hub.connect_linux(&worker_token, worker).await;
    eventually("the emulator is listed", async || {
        !hub.devices(&token).await.is_empty()
    })
    .await;
    let path = format!(
        "/api/account/bookings/{}-{}",
        chrono::Utc::now().timestamp(),
        uuid::Uuid::new_v4()
    );
    let body = json!({"tokenId": id, "device":"Test Phone", "platform":"android", "capabilities":"screen",
        "create":false, "allowDownload":false, "leaseSeconds":60, "waitSeconds":60});
    ok(send(&hub.fleet, &hub.cookie, "POST", &path, body).await);
    let mut row = Value::Null;
    eventually("the booking is ready", async || {
        row = ok(hub
            .fleet
            .get(&format!("{path}?tokenId={id}"), &hub.cookie)
            .await);
        row["status"] == "reserved"
    })
    .await;
    assert_eq!(row["browserScreen"], true, "{row}");
    let url = format!(
        "{path}/{id}/screen?sessionId={}&revision={}",
        row["sessionId"].as_str().unwrap(),
        row["revision"].as_str().unwrap()
    );
    let cookie = Some(hub.cookie.as_str());
    assert!(hub.fleet.socket(&url, None, None).await.is_err());
    assert!(
        hub.fleet
            .socket(&url, cookie, Some("https://example.com"))
            .await
            .is_err()
    );
    assert!(
        hub.fleet
            .socket(&format!("{url}0"), cookie, None)
            .await
            .is_err()
    );
    assert!(
        hub.fleet
            .socket(&url.replace(&id, "other"), cookie, None)
            .await
            .is_err()
    );
    assert!(glass.log().is_empty());
    glass.refuse_start.store(refuse, Ordering::SeqCst);
    let mut socket = hub.fleet.socket(&url, cookie, None).await.unwrap();
    assert!(hub.fleet.socket(&url, cookie, None).await.is_err());
    let hello = tokio::time::timeout(Duration::from_secs(15), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let hello: Value = serde_json::from_str(hello.to_text().unwrap()).unwrap();
    if refuse {
        assert_eq!(hello["type"], "ended");
        assert_eq!(hello["code"], "action_failed");
        assert_eq!(
            hello["message"],
            "The requested system image is unavailable."
        );
        assert!(glass.log().is_empty());
        return;
    }
    assert_eq!(hello["codec"], "jpeg");
    glass.pictures().picture(true, 1, &[1, 2, 3]);
    socket
        .send(Message::text(finger(1, "begin").to_string()))
        .await
        .unwrap();
    let mut picture = false;
    let mut touched = false;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !(picture && touched) {
            match socket.next().await.unwrap().unwrap() {
                Message::Binary(data) => picture = data[PICTURE_HEADER..] == [1, 2, 3],
                Message::Text(text) => {
                    touched = serde_json::from_str::<Value>(&text).unwrap()["type"] == "accepted"
                }
                Message::Ping(_) => (),
                other => panic!("{other:?}"),
            }
        }
    })
    .await
    .unwrap();
    assert!(glass.log().contains(&"Begin 0".into()));
    hub.revoke(&id).await;
    eventually("revocation lifts the finger", async || {
        glass.log().contains(&"lifted".into())
    })
    .await;
    assert!(hub.fleet.socket(&url, cookie, None).await.is_err());
}
