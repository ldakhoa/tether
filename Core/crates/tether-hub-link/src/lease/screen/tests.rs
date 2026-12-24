//! The screen of a hold through its registry, with a device that writes down what it was told.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};
use tokio::io::DuplexStream;
use tokio::sync::Notify;
use tokio::time::timeout;

use super::frames::{Frame, receive, send};
use super::*;
use crate::agent::{ClaimError, Reply, Request};
use crate::lease::scope::{LeaseConfig, Registry};
use crate::lease::server::{LeaseDevice, Outcome};
use crate::lease::{DeviceOperation, Feature, MIN_FREE_BYTES};

const SOON: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Phone {
    down: Mutex<BTreeSet<u8>>,
    log: Mutex<Vec<String>>,
    logged: Notify,
    pictures: Mutex<Option<Arc<Pictures>>>,
    /// Tool calls wait until they are let go.
    slow: AtomicBool,
    go_on: Notify,
}

impl Phone {
    fn write(&self, line: impl Into<String>) {
        self.log.lock().unwrap().push(line.into());
        self.logged.notify_waiters();
    }

    fn lines(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    async fn wrote(&self, line: &str) {
        timeout(SOON, async {
            loop {
                let logged = self.logged.notified();
                tokio::pin!(logged);
                logged.as_mut().enable();
                if self.lines().iter().any(|written| written == line) {
                    return;
                }
                logged.await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no {line} in {:?}", self.lines()));
    }

    fn pictures(&self) -> Arc<Pictures> {
        self.pictures.lock().unwrap().clone().unwrap()
    }
}

fn format(codec: Codec) -> Format {
    Format {
        codec,
        width: 400,
        height: 800,
        point_width: 200.0,
        point_height: 400.0,
        scale: 2.0,
        orientation: "portrait".into(),
    }
}

/// The parts of a [`Phone`] the hold sees.
struct Held(Arc<Phone>);

struct Running(Arc<Phone>);

impl Feed for Running {
    fn keyframe(&self) {
        self.0.write("keyframe");
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.write("stopped");
    }
}

#[async_trait::async_trait]
impl ScreenDevice for Held {
    async fn inputs(&self) -> Inputs {
        Inputs {
            features: vec!["touch", "key"],
            fingers: 2,
        }
    }

    async fn open(&self, options: Options, pictures: Arc<Pictures>) -> Result<Box<dyn Feed>, Code> {
        let codec = match options.jpeg_fps {
            Some(_) => Codec::Jpeg,
            None => Codec::H264,
        };
        pictures.format(format(codec));
        *self.0.pictures.lock().unwrap() = Some(pictures);
        Ok(Box::new(Running(self.0.clone())))
    }

    async fn touch(&self, touches: &[Touch]) -> Touched {
        let mut down = self.0.down.lock().unwrap();
        for touch in touches {
            match touch.phase {
                Phase::Begin => down.insert(touch.finger),
                Phase::Move => true,
                Phase::End => down.remove(&touch.finger),
            };
            self.0.write(format!("{:?} {}", touch.phase, touch.finger));
        }
        Touched {
            result: Ok(()),
            down: !down.is_empty(),
        }
    }

    async fn lift(&self) -> bool {
        self.0.down.lock().unwrap().clear();
        self.0.write("lifted");
        true
    }
}

#[async_trait::async_trait]
impl LeaseDevice for Held {
    async fn run(&self, _: DeviceOperation, _: CancellationToken) -> Outcome {
        crate::lease::Code::Ok.into()
    }

    fn screen(&self) -> Option<Arc<dyn ScreenDevice>> {
        Some(Arc::new(Held(self.0.clone())))
    }
}

#[async_trait::async_trait]
impl DeviceAgent for Held {
    async fn claim(&self) -> Result<(), ClaimError> {
        Ok(())
    }

    async fn renew(&self) -> bool {
        true
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        None
    }

    async fn call(&self, request: Request, _: CancellationToken) -> Reply {
        self.0.write(format!("call {}", request.tool));
        if self.0.slow.load(Ordering::SeqCst) {
            self.0.go_on.notified().await;
        }
        if request.arguments.get("key").is_some_and(|key| key == "no") {
            return Reply::Failed {
                message: "No such key.".into(),
            };
        }
        Reply::Done {
            text: "Done.".into(),
        }
    }

    async fn install(&self, _: &crate::agent::build::Staged, _: CancellationToken) -> Reply {
        panic!("nothing is installed on it")
    }

    async fn release(&self) {
        self.0.write("released");
    }

    fn lease_device(&self) -> Option<Arc<dyn LeaseDevice>> {
        Some(Arc::new(Held(self.0.clone())))
    }
}

struct World {
    _folder: tempfile::TempDir,
    registry: Arc<Registry>,
    phone: Arc<Phone>,
    agent: Arc<dyn DeviceAgent>,
}

const CIRCUIT: &str = "circuit";

async fn world(features: Vec<Feature>) -> World {
    let folder = tempfile::tempdir().unwrap();
    let config = LeaseConfig {
        folder: folder.path().join("Lease Files"),
        features,
        ports: None,
        keep_free: MIN_FREE_BYTES,
    };
    let free = Arc::new(|_: &Path| Ok(u64::MAX / 4));
    let registry = Registry::open_with(&config, free, crate::lease::STALL).unwrap();
    let phone = Arc::new(Phone::default());
    let held = Arc::new(Held(phone.clone()));
    let agent = registry
        .wrap(CIRCUIT.into(), "device".into(), held)
        .unwrap();
    agent.claim().await.unwrap();
    World {
        _folder: folder,
        registry,
        phone,
        agent,
    }
}

impl World {
    /// The client's end of a socket, after its hello.
    async fn connect(&self, jpeg_fps: Option<u8>) -> (Client, Value) {
        let screen = self.registry.screen(CIRCUIT).unwrap();
        let place = timeout(SOON, screen.place()).await.unwrap().unwrap();
        let (mac, client) = tokio::io::duplex(1024 * 1024);
        self.registry
            .serve_screen(CIRCUIT, Box::new(mac), Options { jpeg_fps }, place);
        let mut client = Client(client);
        let hello = client.message().await;
        (client, hello)
    }

    async fn call(&self) -> Reply {
        let request = Request {
            tool: "tap".into(),
            arguments: Default::default(),
        };
        self.agent.call(request, CancellationToken::new()).await
    }
}

struct Client(DuplexStream);

impl Client {
    async fn next(&mut self) -> Frame {
        timeout(SOON, receive(&mut self.0, MAX_TEXT, true))
            .await
            .unwrap()
            .unwrap()
    }

    async fn message(&mut self) -> Value {
        match self.next().await {
            Frame::Text(text) => serde_json::from_slice(&text).unwrap(),
            other => panic!("a message was expected, not {other:?}"),
        }
    }

    async fn send(&mut self, message: Value) {
        let frame = Frame::Text(message.to_string().into_bytes());
        send(&mut self.0, &frame).await.unwrap();
    }

    async fn ask(&mut self, message: Value) -> Value {
        self.send(message).await;
        self.message().await
    }
}

fn touch(seq: u64, phase: &str) -> Value {
    let touches = json!([{ "finger": 0, "phase": phase, "x": 0.5, "y": 0.5 }]);
    json!({ "type": "touch", "seq": seq, "touches": touches })
}

fn accepted(seq: u64) -> Value {
    json!({ "type": "accepted", "seq": seq })
}

#[tokio::test]
async fn a_client_sees_pictures_and_its_input_is_answered() {
    let world = world(vec![Feature::Screen]).await;
    let (mut client, hello) = world.connect(None).await;
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["version"], VERSION);
    assert_eq!(hello["codec"], "h264");
    assert_eq!(hello["point_width"], 200.0);
    assert_eq!(hello["features"], json!(["touch", "key"]));
    assert_eq!(hello["fingers"], 2);

    // Pictures alone do not keep the hold.
    world.phone.pictures().picture(true, 5, b"picture");
    assert!(matches!(client.next().await, Frame::Picture(bytes) if bytes.ends_with(b"picture")));
    world.phone.pictures().orientation("landscape_left".into());
    assert_eq!(client.message().await["orientation"], "landscape_left");
    let activity = world.agent.lease_activity().unwrap();
    assert!(activity.last().is_none());

    assert_eq!(client.ask(touch(1, "begin")).await, accepted(1));
    assert!(activity.last().is_some());
    assert_eq!(client.ask(touch(2, "end")).await, accepted(2));
    let key = json!({ "type": "key", "seq": 3, "key": "return" });
    assert_eq!(client.ask(key).await, accepted(3));
    let refused = client
        .ask(json!({ "type": "key", "seq": 4, "key": "no" }))
        .await;
    assert_eq!(refused["code"], "action_failed");
    assert_eq!(refused["message"], "No such key.");
    let again = client.ask(touch(4, "begin")).await;
    assert_eq!(again["code"], "old_sequence");
    assert_eq!(
        world.phone.lines(),
        ["Begin 0", "End 0", "call press_key", "call press_key"]
    );
}

#[tokio::test]
async fn a_tool_call_and_a_finger_exclude_each_other() {
    let world = world(vec![Feature::Screen]).await;
    let (mut client, _) = world.connect(None).await;
    client.ask(touch(1, "begin")).await;
    assert!(matches!(world.call().await, Reply::Failed { message } if message == INPUT_GOES_ON));
    let key = json!({ "type": "key", "seq": 2, "key": "return" });
    assert_eq!(client.ask(key).await["code"], "finger_down");
    client.ask(touch(3, "end")).await;

    world.phone.slow.store(true, Ordering::SeqCst);
    let call = world.call();
    tokio::pin!(call);
    tokio::select! {
        _ = &mut call => panic!("the call waits"),
        () = world.phone.wrote("call tap") => {}
    }
    assert_eq!(client.ask(touch(4, "begin")).await["code"], "busy");
    world.phone.go_on.notify_one();
    assert!(matches!(call.await, Reply::Done { .. }));
    assert_eq!(client.ask(touch(5, "begin")).await, accepted(5));
    assert_eq!(
        world.phone.lines(),
        ["Begin 0", "End 0", "call tap", "Begin 0"]
    );
}

#[tokio::test]
async fn a_lost_socket_lifts_every_finger_before_the_next_step_and_the_next_socket() {
    let world = world(vec![Feature::Screen]).await;
    let (mut client, _) = world.connect(None).await;
    client.ask(touch(1, "begin")).await;
    drop(client);
    // The place is free once the finger is up, and so is the turn.
    let (mut client, _) = world.connect(Some(3)).await;
    assert!(world.phone.lines().contains(&"lifted".to_owned()));
    assert!(matches!(world.call().await, Reply::Done { .. }));
    // Numbers start again with each socket.
    assert_eq!(client.ask(touch(1, "begin")).await, accepted(1));
}

#[tokio::test]
async fn the_end_of_the_hold_lifts_the_finger_before_the_device_is_released() {
    let world = world(vec![Feature::Screen]).await;
    let (mut client, _) = world.connect(None).await;
    client.ask(touch(1, "begin")).await;
    let pictures = world.phone.pictures();
    world.agent.release().await;
    let lines = world.phone.lines();
    let at = |line: &str| lines.iter().position(|written| written == line).unwrap();
    assert!(at("stopped") < at("released") && at("lifted") < at("released"));
    // Nothing follows the end, whatever the encoder still gives.
    pictures.picture(true, 9, b"late");
    let Frame::Last(last) = client.next().await else {
        panic!("the end was expected");
    };
    let last: Value = serde_json::from_slice(&last).unwrap();
    assert_eq!(last["code"], "hold_ended");
    let mut rest = Vec::new();
    tokio::io::AsyncReadExt::read_to_end(&mut client.0, &mut rest)
        .await
        .unwrap();
    assert!(rest.is_empty());
    // Neither a reconnect nor a circuit that was on its way finds the hold.
    assert!(world.registry.screen(CIRCUIT).is_none());
    let (mac, mut late) = tokio::io::duplex(1024);
    let options = Options { jpeg_fps: None };
    world
        .registry
        .serve_screen(CIRCUIT, Box::new(mac), options, ());
    assert!(receive(&mut late, MAX_TEXT, true).await.is_err());
}

#[tokio::test(start_paused = true)]
async fn a_reader_that_stops_loses_the_socket_and_its_finger() {
    let world = world(vec![Feature::Screen]).await;
    let (mut client, _) = world.connect(None).await;
    client.ask(touch(1, "begin")).await;
    // The hub still says that it is there, but nothing is read.
    let (mut reader, mut writer) = tokio::io::split(client.0);
    let alive = tokio::spawn(async move {
        while send(&mut writer, &Frame::Alive).await.is_ok() {
            tokio::time::sleep(ALIVE_INTERVAL).await;
        }
    });
    world
        .phone
        .pictures()
        .picture(true, 1, &vec![0; 2 * 1024 * 1024]);
    let started = tokio::time::Instant::now();
    world.phone.wrote("lifted").await;
    assert_eq!(started.elapsed().as_secs(), STALLED.as_secs());
    // The picture was cut off, and nothing is written behind it.
    let mut rest = Vec::new();
    tokio::io::AsyncReadExt::read_to_end(&mut reader, &mut rest)
        .await
        .unwrap();
    assert!(rest.len() < 2 * 1024 * 1024);
    alive.abort();
}

#[tokio::test(start_paused = true)]
async fn a_hub_that_falls_silent_loses_the_socket_and_its_finger() {
    let world = world(vec![Feature::Screen]).await;
    let (mut client, _) = world.connect(None).await;
    client.ask(touch(1, "begin")).await;
    let started = tokio::time::Instant::now();
    world.phone.wrote("lifted").await;
    assert_eq!(started.elapsed().as_secs(), STALLED.as_secs());
}

#[tokio::test]
async fn moves_that_wait_are_joined_and_each_is_answered() {
    let world = world(vec![Feature::Screen]).await;
    let (mut client, _) = world.connect(None).await;
    world.phone.slow.store(true, Ordering::SeqCst);
    client
        .send(json!({ "type": "key", "seq": 1, "key": "a" }))
        .await;
    world.phone.wrote("call press_key").await;
    client.send(touch(2, "begin")).await;
    for seq in 3..20 {
        client.send(touch(seq, "move")).await;
    }
    client.send(touch(20, "end")).await;
    world.phone.go_on.notify_one();
    for seq in 1..=20 {
        assert_eq!(client.message().await, accepted(seq));
    }
    let lines = world.phone.lines();
    assert_eq!(lines.first().unwrap(), "call press_key");
    assert_eq!(lines[1], "Begin 0");
    assert_eq!(lines.last().unwrap(), "End 0");
}

#[tokio::test]
async fn a_message_that_is_too_long_ends_the_socket() {
    let world = world(vec![Feature::Screen]).await;
    let (mut client, _) = world.connect(None).await;
    client.ask(touch(1, "begin")).await;
    let long = Frame::Text(vec![b' '; MAX_INPUT + 1]);
    let _ = send(&mut client.0, &long).await;
    world.phone.wrote("lifted").await;
}

#[tokio::test]
async fn a_mac_whose_owner_did_not_turn_it_on_has_no_screen() {
    let world = world(vec![Feature::Files]).await;
    assert!(world.registry.screen(CIRCUIT).is_none());
}
