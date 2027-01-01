use std::collections::VecDeque;
use std::sync::Mutex;

use base64::{Engine, engine::general_purpose::STANDARD};
use tether_hub_link::{
    WsByteStream,
    agent::{self, Admission, Reply, Request},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream as Socket};
use tokio::sync::{Barrier, oneshot};
use tokio::time::timeout;

use super::*;

#[path = "finish.rs"]
mod finish;

const CONTROL: &str = "test-fleet-device-token";
const REPORT: &str = "test-fleet-report-token";
const RUN: &str = "00000000-0000-4000-8000-00000000a001";
const WATCH: &str = "00000000-0000-4000-8000-00000000a002";
const PRIVATE: &str = "private-input-never-echo";
const BUSY_RESPONSE: &[u8] = b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 0\r\nX-Tether-Hub: busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const MOVIE: &[u8] = b"\x00\x00\x00\x0cftypisom";

fn row(letter: &str) -> Value {
    json!({"sessionId":letter.repeat(43),"name":format!("Phone {letter}"),"displayName":format!("Test {letter}"),
        "kind":"simulator","platform":"iOS","osVersion":"18.5","state":"booted","busy":false,"hidden":false})
}

struct Hub {
    listener: Option<Arc<TcpListener>>,
    initial: Option<Vec<Value>>,
    listed: std::sync::atomic::AtomicBool,
    devices: Vec<Value>,
    build: Value,
    /// A synthetic reservation to check before the client can attach it.
    reserved: Option<Value>,
    /// The `items` of the hub's launch defaults; none when null.
    launch_defaults: Value,
    /// Lists no launch defaults, and gives an app a variable from this launch on, counted from 1.
    variables_from: Option<usize>,
    /// Those launches fail on the Mac.
    fails_with_variables: bool,
    /// Those launches wait for another device's first `back`, which waits for their release.
    beside_another: bool,
    /// The hub adds variables while the other device's result awaits acknowledgement.
    expose_during_result: bool,
    elements: Vec<Value>,
    switch: Option<bool>,
    edit_on_release: Option<PathBuf>,
    /// The screen is empty in every hold after this many.
    elements_in_holds: usize,
    refuse: &'static str,
    /// The HTTP status the hub answers `refuse` with.
    refuse_status: u16,
    refusal: &'static str,
    /// Says that it stored the results sent with a new run.
    stores_results: bool,
    close: &'static str,
    no_keyframe: bool,
    delay_video_until_finish: Option<Barrier>,
    interrupt: Option<(&'static str, i32, bool)>,
    gate: Option<Barrier>,
    gate_tool: &'static str,
    waits: Mutex<VecDeque<(&'static str, Admission)>>,
    /// The hub's answer to a booking when no device is left; the token names no feature when null.
    /// A device is held once and is busy from then on.
    booking_refusal: Value,
    /// A reserved replacement disappears from this caller's list before attach.
    withdraw_reserved: bool,
    log: Mutex<Vec<(String, Value)>>,
}

impl Default for Hub {
    fn default() -> Self {
        Self {
            listener: None,
            initial: None,
            listed: false.into(),
            devices: vec![row("A")],
            elements: Vec::new(),
            switch: None,
            edit_on_release: None,
            elements_in_holds: usize::MAX,
            build: json!({"id":7,"platform":"ios","bundle_id":"com.example.Notes","bytes":512,"status_label":null}),
            reserved: None,
            launch_defaults: Value::Null,
            variables_from: None,
            fails_with_variables: false,
            beside_another: false,
            expose_during_result: false,
            refuse: "",
            refuse_status: 403,
            refusal: PRIVATE,
            stores_results: false,
            close: "",
            no_keyframe: false,
            delay_video_until_finish: None,
            interrupt: None,
            gate: None,
            gate_tool: "type_text",
            waits: Mutex::default(),
            booking_refusal: Value::Null,
            withdraw_reserved: false,
            log: Mutex::default(),
        }
    }
}

impl Hub {
    fn waiting(entries: impl IntoIterator<Item = (&'static str, Admission)>) -> Self {
        Self {
            waits: Mutex::new(entries.into_iter().collect()),
            ..Self::default()
        }
    }

    fn pressure(&self, letter: &str, tool: &str) -> Option<Reply> {
        if letter != "A" {
            return None;
        }
        let mut waits = self.waits.lock().unwrap();
        if waits.front()?.0 != tool {
            return None;
        }
        Some(Reply::Waiting {
            reason: waits.pop_front()?.1,
        })
    }

    fn log(&self, action: &str, value: Value) {
        self.log.lock().unwrap().push((action.into(), value));
    }

    fn count(&self, action: &str) -> usize {
        let log = self.log.lock().unwrap();
        log.iter()
            .filter(|(path, _)| path.ends_with(action))
            .count()
    }

    fn holds(&self) -> usize {
        self.count(":hold")
    }

    fn used(&self, row: &Value) -> bool {
        let letter = &row["sessionId"].as_str().unwrap()[..1];
        self.count(&format!("{letter}:hold")) > 0
    }

    async fn seen(&self, action: &str) {
        timeout(Duration::from_secs(5), async {
            while self.count(action) == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("missing {action}"));
    }

    async fn device(&self, socket: Socket, path: &str) {
        let pin = path.split_once("&filters=").map_or(path, |(pin, _)| pin);
        // Pick the last offered candidate so the test also checks which worker gets the steps.
        let queued = pin.rsplit_once("&candidate=");
        let (id, revision) = if let Some((_, pair)) = queued {
            let (id, revision) = pair.split_once('.').unwrap();
            (id, Some(revision))
        } else {
            pin.split_once("?revision=")
                .map_or((pin, None), |(id, value)| (id, Some(value)))
        };
        // An already selected session must never be rebound to a later revision.
        let selected = self
            .initial
            .iter()
            .flatten()
            .chain(&self.devices)
            .find(|entry| entry["sessionId"] == id)
            .unwrap();
        assert_eq!(revision, selected["revision"].as_str());
        let letter = &id[..1];
        let mut stream = WsByteStream::new(tokio_tungstenite::accept_async(socket).await.unwrap());
        self.log(&format!("{letter}:hold"), json!(path));
        let denial = || Reply::Failed {
            message: self.refusal.into(),
        };
        if self.refuse == "ask_for_addition" && queued.is_some() {
            agent::send(&mut stream, &Reply::QueueRefresh, agent::MAX_REPLY)
                .await
                .unwrap();
            let addition: Option<(String, String)> =
                agent::receive(&mut stream, 256).await.unwrap();
            self.log("queue:added", json!(addition));
        }
        let first = if self.refuse == "withdraw_baseline" {
            // The report changed while the device kept its revision. Check only what the
            // actual claim asked the hub to check.
            let (_, filter) = tether_hub_link::device_filter::split_grant(
                path.split_once('?').map(|(_, query)| query),
            )
            .unwrap();
            let now = self
                .devices
                .iter()
                .find(|row| row["sessionId"] == id)
                .unwrap();
            if filter.is_some_and(|filter| !filter.matches(now)) {
                denial()
            } else {
                Reply::Ready
            }
        } else if self.refuse == "retire_first" && letter == "A" && queued.is_some() {
            Reply::QueueInvalidated
        } else if let Some(wait) = self.pressure(letter, "hold") {
            wait
        } else if self.refuse == "hold"
            || (self.refuse == "first_hold" && letter == "A")
            || (self.refuse == "contested_pair" && matches!(letter, "A" | "B"))
        {
            denial()
        } else if queued.is_some() {
            Reply::Selected {
                session: id.to_owned(),
                revision: revision.unwrap().to_owned(),
                cold: false,
                routing: None,
            }
        } else {
            Reply::Ready
        };
        agent::send(&mut stream, &first, agent::MAX_REPLY)
            .await
            .unwrap();
        if matches!(first, Reply::Waiting { .. }) {
            self.log(&format!("{letter}:waiting"), Value::Null);
            if let Some(gate) = &self.gate {
                gate.wait().await;
            }
        }
        if !matches!(first, Reply::Ready | Reply::Selected { .. }) {
            return;
        }
        let mut gate = self.gate.as_ref();
        let mut switch = self.switch;
        while let Ok(request) = agent::receive::<Request>(&mut stream, agent::MAX_REQUEST).await {
            let tool = request.tool.as_str();
            self.log(&format!("{letter}:{tool}"), json!(request.arguments));
            if self.interrupt.is_some_and(|(wait, _, _)| wait == tool) {
                assert!(stream.read_u8().await.is_err());
                self.log(&format!("{letter}:closed"), Value::Null);
                return;
            }
            if tool == self.gate_tool
                && let Some(gate) = gate.take()
            {
                gate.wait().await;
            }
            if letter == "A" && tool == self.close {
                return;
            }
            let reply = if let Some(wait) = self.pressure(letter, tool) {
                wait
            } else if letter == "A" && self.refuse == tool {
                denial()
            } else {
                match tool {
                    "check_flow" if request.arguments.contains_key("requireInstalled") => {
                        assert_eq!(
                            json!(request.arguments),
                            json!({"buildId":7,"bundle_id":"com.example.Notes","requireInstalled":true})
                        );
                        Reply::Done {
                            text: if self.refuse == "unproven" {
                                "flow-ready"
                            } else {
                                "build-ready"
                            }
                            .into(),
                        }
                    }
                    "check_flow" => Reply::Done {
                        text: "flow-ready".into(),
                    },
                    "launch_app" if !self.launch_defaults.is_null() => Reply::Done {
                        text: format!("Launched.\n{HUB_ADDED}"),
                    },
                    "launch_app"
                        if (self.variables_from)
                            .is_some_and(|first| self.count(":launch_app") >= first) =>
                    {
                        if self.beside_another {
                            self.seen(":go_back").await;
                        }
                        if self.expose_during_result {
                            self.seen("/flows/1").await;
                        }
                        if self.fails_with_variables {
                            Reply::Failed {
                                message: format!("{PRIVATE}\n{HUB_ADDED_TO_FAILED}"),
                            }
                        } else {
                            Reply::Done {
                                text: format!("Launched.\n{HUB_ADDED}"),
                            }
                        }
                    }
                    "go_back" if self.beside_another => {
                        self.seen(":disconnect_device").await;
                        Reply::Done {
                            text: PRIVATE.into(),
                        }
                    }
                    "go_back" if self.expose_during_result => {
                        self.seen(":launch_app").await;
                        Reply::Done { text: PRIVATE.into() }
                    }
                    agent::PREPARE_NETWORK => {
                        assert!(request.arguments.is_empty());
                        Reply::Done {
                            text: agent::NETWORK_READY.into(),
                        }
                    }
                    agent::FLOW_NETWORK => Reply::Done {
                        text: match request.flow_network().unwrap() {
                            None => agent::NETWORK_CONTROL_READY,
                            Some(true) => agent::NETWORK_OFFLINE,
                            Some(false) => agent::NETWORK_ONLINE,
                        }
                        .into(),
                    },
                    agent::PREPARE_CAPTURE => {
                        assert!(request.arguments.is_empty());
                        Reply::Done {
                            text: agent::CAPTURE_READY.into(),
                        }
                    }
                    agent::VIDEO_START if self.refuse == "next-video"
                        && self.count(":start_flow_video") == 2 => {
                        // Keep the previous clip in flight until the runner sees this reply.
                        self.seen("/flows/0/video/open").await;
                        denial()
                    }
                    agent::VIDEO_START => {
                        assert!(request.arguments.is_empty());
                        Reply::Done {
                            text: if self.no_keyframe {
                                "video-no-keyframe"
                            } else {
                                "video-started"
                            }
                            .into(),
                        }
                    }
                    agent::VIDEO_STOP if self.refuse == "wrong-stop" => Reply::Released,
                    agent::VIDEO_STOP => {
                        assert!(request.arguments.is_empty());
                        Reply::FlowVideo {
                            bytes: MOVIE.len() as u64,
                            limited: false,
                        }
                    }
                    agent::VIDEO_READ => {
                        assert_eq!(json!(request.arguments), json!({"seq":0}));
                        Reply::VideoChunk {
                            data: STANDARD.encode(MOVIE),
                        }
                    }
                    "disconnect_device" => {
                        if let Some(path) = &self.edit_on_release {
                            std::fs::write(path, "# changed during replay").unwrap();
                        }
                        Reply::Released
                    }
                    "share_live" => Reply::Watching {
                        id: WATCH.into(),
                        origin: None,
                    },
                    "watch_activity" => {
                        assert!(
                            tether_hub_link::watch::Activity::parse(
                                &json!(request.arguments).to_string()
                            )
                            .is_some()
                        );
                        Reply::Done {
                            text: String::new(),
                        }
                    }
                    "rotate" => Reply::Done {
                        text: json!({"before":"portrait","orientation":request.arguments["orientation"]})
                            .to_string(),
                    },
                    "screenshot" => Reply::Image {
                        mime: "image/png".into(),
                        data: STANDARD.encode(TINY_PNG),
                    },
                    "query_ui_tree" if switch.is_some() => Reply::Done {
                        text: json!({"checkedTap":true, "screen":{"width":320,"height":480},
                            "elements":[{"ref":"@e1","identifier":"sound","role":"Switch", "enabled":true,
                                "center":{"x":50,"y":40},"checked":switch}]}).to_string(),
                    },
                    "tap" if switch.is_some() => {
                        assert_eq!(json!(request.arguments),json!({"ref":"@e1","if_checked":switch}));
                        switch = switch.map(|value| !value);
                        Reply::Done {text:json!({"reach":"verified","point":[50,40]}).to_string()}
                    }
                    "query_ui_tree" => {
                        let elements: &[Value] = if self.holds() > self.elements_in_holds {
                            &[]
                        } else {
                            &self.elements
                        };
                        Reply::Done {
                            text: json!({"screen":{"width":320,"height":480},"elements":elements})
                                .to_string(),
                        }
                    }
                    _ => {
                        assert!(request.operation().is_some() || request.build_id().is_some());
                        Reply::Done {
                            text: PRIVATE.into(),
                        }
                    }
                }
            };
            agent::send(&mut stream, &reply, agent::MAX_REPLY)
                .await
                .unwrap();
            if letter == "A" && tool == "go_back" && self.close == "after-first-flow" {
                return;
            }
            if tool == "screenshot" && matches!(self.close, "during-result" | "during-screenshot") {
                let path = if self.close == "during-result" {
                    "/flows/0"
                } else {
                    "/flows/0/screenshot"
                };
                self.seen(path).await;
                drop(stream);
                self.log("hold ended", Value::Null);
                return;
            }
            if request.disconnect() {
                return;
            }
        }
    }

    async fn serve(&self, mut socket: Socket) {
        let mut buffer = [0; 8192];
        let header = loop {
            let size = socket.peek(&mut buffer).await.unwrap();
            if size == 0 {
                // A worker that no file is left for gives up its request at once, sometimes
                // between connecting and sending it. That asked the hub for nothing.
                return;
            }
            assert!(size < buffer.len());
            if let Some(end) = buffer[..size]
                .windows(4)
                .position(|part| part == b"\r\n\r\n")
            {
                break std::str::from_utf8(&buffer[..end + 4]).unwrap();
            }
            tokio::task::yield_now().await;
        };
        let path = header.split_whitespace().nth(1).unwrap();
        let headers = header.to_ascii_lowercase();
        let token = if path.starts_with("/api/v1/runs") {
            REPORT
        } else {
            CONTROL
        };
        assert!(headers.contains(&format!("authorization: bearer {token}\r\n")));
        if let Some(id) = path.strip_prefix("/api/v1/devices/") {
            self.device(socket, id).await;
            return;
        }
        if let Some((_, device)) = path.split_once("/attach?sessionId=") {
            self.device(socket, &device.replacen("&revision=", "?revision=", 1))
                .await;
            return;
        }
        // A run that launches an app asks what the hub adds to it. The traces leave this out.
        if path == "/api/v1/launch-defaults" {
            let items = if self.launch_defaults.is_null() {
                json!([])
            } else {
                self.launch_defaults.clone()
            };
            let data = json!({ "items": items }).to_string();
            socket.write_all(format!("HTTP/1.1 200 Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",data.len()).as_bytes()).await.unwrap();
            return;
        }
        let length = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .unwrap_or("0")
            .parse::<usize>()
            .unwrap();
        let mut bytes = vec![0; header.len() + length];
        socket.read_exact(&mut bytes).await.unwrap();
        let body = &bytes[header.len()..];
        let payload = if path.ends_with("/screenshot") {
            assert_eq!(body, TINY_PNG);
            Value::Null
        } else if path.ends_with("/video/chunks/0") {
            assert_eq!(body, MOVIE);
            assert!(headers.contains("content-type: application/octet-stream\r\n"));
            assert!(headers.contains("x-start-ms: 0\r\n"));
            assert!(headers.contains("x-keyframe: 1\r\n"));
            Value::Null
        } else if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(body).unwrap()
        };
        self.log(path, payload);
        if self.close == "during-result" && path.ends_with("/flows/0") {
            self.seen("hold ended").await;
        }
        if self.refuse == "busy-screenshot"
            && path.ends_with("/flows/0/screenshot")
            && self.count(path) == 1
        {
            // Let the client see the end of the hold before it can retry the refused bytes.
            if self.close == "during-screenshot" {
                self.seen("hold ended").await;
            }
            socket.write_all(BUSY_RESPONSE).await.unwrap();
            return;
        }
        if self.refuse == "next-video" {
            if path.ends_with("/flows/0/video/open") {
                self.seen("/flows/1").await;
            } else if path.ends_with("/finish") {
                self.seen("/flows/0/video/end").await;
            }
        }
        if self.expose_during_result && path.ends_with("/flows/1") {
            self.seen(":disconnect_device").await;
        }
        if let Some((at, _, _)) = self.interrupt.filter(|(at, _, _)| at.starts_with('/')) {
            if path.ends_with(at) && self.count(at) == 1 {
                // Answer the request only after the CLI has handled its signal.
                self.seen("signal handled").await;
                if at.ends_with("/screenshot")
                    || at.ends_with("/chunks/0")
                    || self.refuse == "busy-result"
                {
                    socket.write_all(BUSY_RESPONSE).await.unwrap();
                    return;
                }
            } else if at.contains("/video/") && path.ends_with("/flows/1") {
                // Keep /finish from ending the upload thread before it can close the first clip.
                self.seen("/flows/0/video/end").await;
            }
        }
        if let Some(barrier) = &self.delay_video_until_finish
            && (path.ends_with("/flows/0/video/chunks/0") || path.ends_with("/finish"))
        {
            timeout(Duration::from_secs(5), barrier.wait())
                .await
                .expect("video blocked the report");
        }
        if path.ends_with("/finish") && self.interrupt.is_some_and(|(_, _, second)| second) {
            assert!(socket.read_u8().await.is_err());
            return;
        }
        let (status, response) = if path == "/api/v1/token" {
            let features = if self.devices.iter().any(|row| row["keepsNothing"] == true) {
                json!(["booking-retention"])
            } else if self.booking_refusal.is_null() {
                json!([])
            } else {
                json!(["booking-match"])
            };
            (
                200,
                json!({"kind":"device","scope":"control","hub":{"features":features}}),
            )
        } else if let Some(booking) = path.strip_prefix("/api/v1/bookings/") {
            if booking.ends_with("/cancel") {
                (200, json!({"status":"cancelled"}))
            } else if let Some(receipt) = &self.reserved {
                (200, receipt.clone())
            } else if let Some(device) = self.devices.iter().find(|row| !self.used(row)) {
                let mut receipt = json!({"status":"reserved","sessionId":device["sessionId"],"revision":device["revision"]});
                if device["keepsNothing"] == true {
                    receipt["retention"] = json!("none");
                }
                (200, receipt)
            } else {
                (409, self.booking_refusal.clone())
            }
        } else if self.refuse == "storage-full" && path.ends_with("/video/chunks/0") {
            (507, json!({"error":PRIVATE}))
        } else if path == self.refuse
            || (self.refuse.starts_with("/video/") && path.ends_with(self.refuse))
        {
            (self.refuse_status, json!({"error":PRIVATE}))
        } else {
            match path {
                "/api/v1/devices" => {
                    let initial = if self.listed.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        None
                    } else {
                        self.initial.as_ref()
                    };
                    if initial.is_none() && self.refuse == "contested_pair" {
                        // Both workers see the same two new targets before either claims one.
                        self.gate.as_ref().unwrap().wait().await;
                    }
                    if initial.is_none() && self.close == "stall_refresh" {
                        assert!(
                            timeout(Duration::from_secs(3), socket.read_u8())
                                .await
                                .unwrap()
                                .is_err()
                        );
                        return;
                    }
                    let mut items = initial.unwrap_or(&self.devices).clone();
                    if self.withdraw_reserved
                        && self
                            .log
                            .lock()
                            .unwrap()
                            .iter()
                            .any(|(path, _)| path.starts_with("/api/v1/bookings/"))
                    {
                        items.retain(|item| item["sessionId"] != "B".repeat(43));
                    }
                    if !self.booking_refusal.is_null() {
                        for row in &mut items {
                            row["busy"] = json!(self.used(row));
                        }
                    }
                    (200, json!({ "items": items }))
                }
                "/api/v1/builds/7" => (200, self.build.clone()),
                "/api/v1/runs" if self.stores_results => {
                    (201, json!({"id":RUN,"resultsStored":true}))
                }
                "/api/v1/runs" => (201, json!({"id":RUN})),
                _ if path.ends_with("/video/open") => (201, json!({"ok":true,"nextSeq":0})),
                _ if path.ends_with("/video/chunks/0") => (200, json!({"ok":true,"nextSeq":1})),
                _ => {
                    assert!(path.starts_with(&format!("/api/v1/runs/{RUN}/")));
                    (200, json!({"ok":true}))
                }
            }
        };
        let data = response.to_string();
        socket.write_all(format!("HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",data.len()).as_bytes()).await.unwrap();
    }

    fn run(self, world: &World, args: &[&str], env: &[(&str, &str)]) -> (Ran, Trace) {
        self.command(world, "run", args, env)
    }

    fn listen(world: &World) -> Arc<TcpListener> {
        Arc::new(
            world
                .runtime
                .block_on(TcpListener::bind("127.0.0.1:0"))
                .unwrap(),
        )
    }

    fn command(
        self,
        world: &World,
        verb: &str,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> (Ran, Trace) {
        let hub = Arc::new(self);
        let server = hub.clone();
        let listener = hub.listener.clone().unwrap_or_else(|| Self::listen(world));
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (stop, mut done) = oneshot::channel();
        let task = world.runtime.spawn(async move {
            let mut jobs = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    _ = &mut done => break,
                    result = listener.accept() => {
                        let socket = result.unwrap().0;
                        let server = server.clone();
                        jobs.spawn(async move {
                            timeout(Duration::from_secs(8),server.serve(socket)).await.unwrap();
                        });
                    }
                }
            }
            while let Some(job) = jobs.join_next().await {
                job.unwrap();
            }
        });
        let mut words = vec!["flow", verb, "--hub", &origin, "--verbose", "--json"];
        words.extend_from_slice(args);
        let mut vars = vec![
            ("TETHER_HUB_API_TOKEN", CONTROL),
            ("TETHER_DEVICE", "not a fleet device"),
        ];
        vars.extend_from_slice(env);
        let ran = if let Some((tool, signal, second)) = hub.interrupt {
            let mut child = cli(&world.socket, &words)
                .envs(vars)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let until = Instant::now() + Duration::from_secs(6);
            let diagnostics = tool.starts_with('/').then(|| {
                let mut reader = BufReader::new(child.stderr.take().unwrap());
                let server = hub.clone();
                std::thread::spawn(move || {
                    let mut text = String::new();
                    while reader.read_line(&mut text).unwrap() > 0 {
                        if text.contains("cancelling the run") {
                            server.log("signal handled", Value::Null);
                            break;
                        }
                    }
                    reader.read_to_string(&mut text).unwrap();
                    text
                })
            });
            let mut interrupt_after = |suffix: &str, number| {
                while hub.count(suffix) == 0
                    || (suffix.contains("/video/") && hub.count("/flows/1") == 0)
                {
                    assert!(child.try_wait().unwrap().is_none());
                    assert!(Instant::now() < until, "missing {suffix}");
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(unsafe { libc::kill(child.id() as libc::pid_t, number) }, 0);
            };
            interrupt_after(tool, signal);
            if second {
                interrupt_after("/finish", libc::SIGTERM);
            }
            while child.try_wait().unwrap().is_none() {
                if Instant::now() >= until {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("runner did not respond to cancellation");
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let result = child.wait_with_output().unwrap();
            Ran {
                code: result.status.code().expect("signal was not handled"),
                stdout: String::from_utf8(result.stdout).unwrap(),
                stderr: match diagnostics {
                    Some(reader) => reader.join().unwrap(),
                    None => String::from_utf8(result.stderr).unwrap(),
                },
            }
        } else {
            run(&world.socket, &words, &vars)
        };
        stop.send(()).unwrap();
        world.runtime.block_on(task).unwrap();
        for secret in [PRIVATE, CONTROL, REPORT] {
            assert!(!ran.stdout.contains(secret) && !ran.stderr.contains(secret));
        }
        assert!(world.events().is_empty(), "fell back to local MCP");
        (ran, Trace(hub.log.lock().unwrap().clone()))
    }
}

#[derive(Debug)]
struct Trace(Vec<(String, Value)>);

#[test]
fn cancellation_during_setup_or_input_closes_all_holds_and_aborts_the_record() {
    let world = allow();
    file(&world, "private.yml", "steps: [{type: example},back]");
    for (tool, signal, second) in [
        ("install_app", libc::SIGTERM, false),
        ("type_text", libc::SIGINT, false),
        ("type_text", libc::SIGINT, true),
    ] {
        let hub = Hub {
            devices: vec![row("A"), row("B")],
            interrupt: Some((tool, signal, second)),
            ..Hub::default()
        };
        let (ran, trace) = hub.run(
            &world,
            &[
                "private.yml",
                "private.yml",
                "private.yml",
                "--parallel",
                "2",
                "--build",
                "7",
                "--junit",
                "cancelled.xml",
                "--retries",
                "3",
            ],
            &[("TETHER_HUB_RUN_TOKEN", REPORT)],
        );
        assert_eq!(ran.code, if second { 143 } else { 128 + signal });
        assert_eq!(trace.payload("/finish")["exitCode"], 128 + signal);
        assert_eq!(trace.payload("/finish")["status"], "aborted");
        assert!(trace.payload("/finish").get("failureKind").is_none());
        assert!(
            !trace
                .actions()
                .iter()
                .any(|action| action.ends_with("go_back"))
        );
        let sent = trace
            .actions()
            .iter()
            .filter(|action| action.ends_with(tool))
            .count();
        assert!((1..=2).contains(&sent));
        assert_eq!(
            trace
                .actions()
                .iter()
                .filter(|action| action.ends_with(":closed"))
                .count(),
            sent
        );
        assert!(
            !trace
                .paths()
                .iter()
                .any(|path| path.ends_with("/flows/2/start"))
        );
        if !second {
            assert_eq!(ran.json()["exit_code"], ran.code);
            assert!(ran.stderr.contains("cancelling the run"));
            let xml = std::fs::read_to_string(world.folder().join("cancelled.xml")).unwrap();
            assert_eq!(ran.json()["release_unconfirmed"], true);
            assert!(xml.contains("Fleet device release"));
            assert_eq!(xml.matches("<testcase ").count(), 4);
        }
    }
}

impl Trace {
    fn paths(&self) -> Vec<&str> {
        self.0.iter().map(|(path, _)| path.as_str()).collect()
    }

    fn actions(&self) -> Vec<&str> {
        self.paths()
            .into_iter()
            .filter(|path| !path.starts_with('/'))
            .collect()
    }

    fn payload(&self, suffix: &str) -> &Value {
        &self
            .0
            .iter()
            .find(|(path, _)| path.ends_with(suffix))
            .unwrap()
            .1
    }
}

fn file(world: &World, name: &str, source: &str) {
    std::fs::write(world.folder().join(name), source).unwrap();
}

#[test]
fn emulator_network_is_checked_per_file_before_inputs_and_never_retried_on_failure() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    for failure in ["", "refuse", "close"] {
        let mut hub = Hub::default();
        hub.devices[0]["kind"] = json!("emulator");
        hub.devices[0]["platform"] = json!("Android");
        match failure {
            "refuse" => hub.refuse = agent::PREPARE_NETWORK,
            "close" => hub.close = agent::PREPARE_NETWORK,
            _ => {}
        }
        let (ran, trace) = hub.run(
            &world,
            &["run.yml", "run.yml"],
            &[("TETHER_HUB_RUN_TOKEN", REPORT)],
        );
        let mut actions = vec!["A:hold", "A:check_flow", "A:prepare_flow_network"];
        if failure.is_empty() {
            assert_eq!(ran.code, 0, "{trace:?}");
            actions.extend(["A:go_back", "A:prepare_flow_network", "A:go_back"]);
        } else {
            assert_eq!(ran.code, 2);
            assert!(!ran.stdout.contains(PRIVATE) && !ran.stderr.contains(PRIVATE));
            assert!(ran.json()["flows"].as_array().unwrap().iter().all(|case| {
                case["steps"] == json!([]) && case["problem"]["kind"] == "environment"
            }));
            assert_eq!(trace.payload("/finish")["failureKind"], "environment");
        }
        if failure != "close" {
            actions.push("A:disconnect_device");
        }
        assert_eq!(trace.actions(), actions);
    }
}

#[test]
fn fleet_launch_settings_check_ios_before_install_and_hide_the_entire_run() {
    let world = allow();
    file(
        &world,
        "launch.yaml",
        &format!(
            "app_id: com.example.Notes\nsteps: [{{launch: {{env: {{QA_FIXTURE: {PRIVATE}, APP_EMPTY: true}}}}}}]"
        ),
    );
    let (ran, trace) = Hub::default().run(
        &world,
        &[
            "launch.yaml",
            "--device",
            "Test A",
            "--build",
            "7",
            "--share-live",
            "--share-video",
            "--share-screenshots",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 0, "{} {}", ran.stdout, ran.stderr);
    assert_eq!(
        trace.actions(),
        [
            "A:hold",
            "A:check_flow",
            "A:install_app",
            "A:check_flow",
            "A:launch_app",
            "A:disconnect_device"
        ]
    );
    assert_eq!(
        trace.payload(":check_flow"),
        &json!({"buildId":7,"bundle_id":"com.example.Notes","requiresIos":true})
    );
    assert_eq!(
        trace.payload(":launch_app"),
        &json!({"bundle_id":"com.example.Notes","terminate_running":true,"environment":{"QA_FIXTURE":PRIVATE,"APP_EMPTY":true}})
    );
    assert!(!ran.stdout.contains(PRIVATE) && !ran.stderr.contains(PRIVATE));
    for (path, payload) in &trace.0 {
        if !path.ends_with(":launch_app") {
            assert!(!payload.to_string().contains(PRIVATE));
        }
    }
    let mut hub = Hub::default();
    hub.devices[0]["kind"] = json!("emulator");
    hub.devices[0]["platform"] = json!("Android");
    let (refused, trace) = hub.run(
        &world,
        &["launch.yaml", "--device", "Test A", "--no-record"],
        &[],
    );
    assert_eq!(refused.code, 2);
    assert!(trace.actions().is_empty());
    assert!(!refused.stdout.contains(PRIVATE) && !refused.stderr.contains(PRIVATE));
}

const HUB_ADDED: &str = "Launch defaults from the hub: variables APP_TOKEN.";
const HUB_ADDED_TO_FAILED: &str =
    "Launch defaults from the hub were part of this launch: variables APP_TOKEN.";

#[test]
fn a_launch_the_hub_gives_variables_is_private_and_its_record_names_them() {
    let world = allow();
    file(&world, "launch.yaml", "steps: [launchApp]");
    let hub = Hub {
        launch_defaults: json!([{
            "app": "com.example.Notes",
            "arguments": [],
            "environment": ["APP_TOKEN"],
        }]),
        ..Hub::default()
    };
    let (ran, trace) = hub.run(
        &world,
        &[
            "launch.yaml",
            "--device",
            "Test A",
            "--build",
            "7",
            "--share-screenshots",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 0, "{} {} {trace:?}", ran.stdout, ran.stderr);
    assert_eq!(trace.payload("/flows/0")["steps"][0]["message"], HUB_ADDED);
    // Variables may show on screen: no screen leaves the device, asked for or not.
    assert!(
        !trace.paths().iter().any(|path| path.contains("screenshot")),
        "{trace:?}"
    );
}

/// What the hub got of `trace` after its last launch of an app.
fn after_the_last_launch(trace: &Trace) -> &[(String, Value)] {
    let launch = (trace.0.iter())
        .rposition(|(path, _)| path.ends_with(":launch_app"))
        .unwrap();
    &trace.0[launch + 1..]
}

#[test]
fn a_variable_the_hub_adds_during_a_run_ends_it_and_nothing_more_is_shared() {
    let world = allow();
    file(&world, "first.yaml", "steps: [launchApp, back]");
    file(&world, "second.yaml", "steps: [launchApp, {button: home}]");
    file(&world, "third.yaml", "steps: [{button: home}]");
    let hub = Hub {
        variables_from: Some(2),
        ..Hub::default()
    };
    let (ran, trace) = hub.run(
        &world,
        &[
            "first.yaml",
            "second.yaml",
            "third.yaml",
            "--device",
            "Test A",
            "--build",
            "7",
            "--retries",
            "2",
            "--share-live",
            "--share-screenshots",
            "--share-video",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 2, "{} {} {trace:?}", ran.stdout, ran.stderr);
    // The first flow began before the variable was there and is shared as asked.
    assert!(trace.actions().contains(&"A:screenshot"), "{trace:?}");
    assert!(trace.actions().contains(&"A:share_live"), "{trace:?}");
    assert_eq!(trace.payload("/flows/0")["status"], "passed");
    let later = after_the_last_launch(&trace);
    let paths: Vec<&str> = later
        .iter()
        .map(|(path, _)| path.as_str())
        // The upload of the first flow's video may have been under way.
        .filter(|path| !path.contains("/flows/0/video/"))
        .collect();
    let report = |suffix: &str| format!("/api/v1/runs/{RUN}/{suffix}");
    assert_eq!(
        paths,
        [
            "A:disconnect_device",
            &report("flows/1"),
            &report("flows/2"),
            &report("finish"),
        ],
        "{trace:?}"
    );
    let result = trace.payload("/flows/1");
    assert_eq!(result["failureKind"], "environment");
    assert_eq!(result["steps"].as_array().unwrap().len(), 1);
    let reason = result["steps"][0]["message"].as_str().unwrap();
    assert!(reason.contains("private from its first step"), "{reason}");
    for (path, payload) in later {
        let text = payload.to_string();
        for part in ["deviceId", "deviceName", "screenshot", "videoPending"] {
            assert!(!text.contains(part), "{path}: {text}");
        }
    }
    let finish = trace.payload("/finish");
    assert_eq!(finish["status"], "aborted");
    assert_eq!(finish["exitCode"], 2);
    assert_eq!(finish["errorMessage"], reason);
    let flows = ran.json()["flows"].clone();
    assert_eq!(flows[1]["steps"][0]["note"], HUB_ADDED);
    assert_eq!(flows[2]["steps"], json!([]));
    for flow in [&flows[1], &flows[2]] {
        assert_eq!(flow["problem"]["kind"], "environment");
        let message = flow["problem"]["message"].as_str().unwrap();
        assert!(message.ends_with(reason), "{message}");
        assert!(flow.get("attempts").is_none(), "{flow}");
    }
}

#[test]
fn a_variable_on_one_device_ends_the_flows_of_the_others_before_their_next_step() {
    let world = allow();
    file(&world, "launch.yaml", "steps: [launchApp, {button: home}]");
    file(&world, "other.yaml", "steps: [back, {button: home}]");
    let hub = Hub {
        devices: vec![row("A"), row("B")],
        variables_from: Some(1),
        beside_another: true,
        ..Hub::default()
    };
    let (ran, trace) = hub.run(
        &world,
        &[
            "launch.yaml",
            "other.yaml",
            "--parallel",
            "2",
            "--build",
            "7",
            "--share-live",
            "--share-screenshots",
            "--junit",
            "interrupted.xml",
            "--summary",
            "interrupted.md",
            "--dashboard-origin",
            "https://dashboard.example.com",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 2, "{} {} {trace:?}", ran.stdout, ran.stderr);
    let sent = |tool: &str| {
        (trace.actions().iter())
            .filter(|action| action.ends_with(tool))
            .count()
    };
    assert_eq!(sent(":press_button"), 0, "{trace:?}");
    assert_eq!(sent(":screenshot"), 0, "{trace:?}");
    assert_eq!(sent(":disconnect_device"), 2, "{trace:?}");
    let launch = trace.payload("/flows/0");
    assert_eq!(launch["steps"][0]["status"], "failed");
    assert_eq!(launch["failureMessage"], "Step 1 (launch) failed");
    let other = trace.payload("/flows/1");
    assert_eq!(other["steps"].as_array().unwrap().len(), 1);
    assert_eq!(other["steps"][0]["name"], "back");
    assert_eq!(other["steps"][0]["status"], "passed");
    assert_eq!(other["failureKind"], "environment");
    assert_eq!(other["failureMessage"], "Flow interrupted");
    let result = ran.json();
    let reason = launch["steps"][0]["message"].as_str().unwrap();
    assert!(reason.starts_with("The hub added variables"));
    assert_eq!(
        result["flows"][0]["problem"]["message"],
        format!("step 1 (launch): {reason}")
    );
    assert_eq!(result["flows"][1]["problem"]["message"], reason);
    let xml = std::fs::read_to_string(world.folder().join("interrupted.xml")).unwrap();
    assert!(xml.contains(
        r#"<error type="environment" message="step 1 (launch): The hub added variables"#
    ));
    assert!(xml.contains(r#"<error type="environment" message="The hub added variables"#));
    let summary = std::fs::read_to_string(world.folder().join("interrupted.md")).unwrap();
    let run = format!("https://dashboard.example.com/?run={RUN}");
    assert_eq!(
        result["first_failure_url"],
        format!("{run}&case=1&step=1#runs")
    );
    assert!(summary.contains(&format!("{run}&case=2#runs")));
    assert!(!xml.contains(PRIVATE) && !summary.contains(PRIVATE));
    for suffix in ["/flows/0", "/flows/1"] {
        assert!(trace.payload(suffix).get("deviceId").is_none(), "{trace:?}");
    }
}

#[test]
fn a_failed_launch_with_a_variable_of_the_hub_ends_the_run_too() {
    let world = allow();
    file(&world, "launch.yaml", "steps: [launchApp, back]");
    file(&world, "next.yaml", "steps: [back]");
    let hub = Hub {
        devices: vec![row("A"), row("B")],
        variables_from: Some(1),
        fails_with_variables: true,
        ..Hub::default()
    };
    let (ran, trace) = hub.run(
        &world,
        &[
            "launch.yaml",
            "next.yaml",
            "--device",
            "Test A",
            "--build",
            "7",
            "--share-live",
            "--share-screenshots",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 2, "{} {} {trace:?}", ran.stdout, ran.stderr);
    assert_eq!(trace.actions().last(), Some(&"A:disconnect_device"));
    assert!(!trace.actions().contains(&"A:go_back"), "{trace:?}");
    assert!(!trace.actions().contains(&"A:screenshot"), "{trace:?}");
    let flow = ran.json()["flows"][0].clone();
    assert_eq!(flow["steps"][0]["note"], HUB_ADDED_TO_FAILED);
    let message = flow["problem"]["message"].as_str().unwrap();
    assert!(
        message.contains("may have reached the device")
            && message.contains("The hub added variables"),
        "{message}"
    );
}

#[test]
fn resolves_the_build_boots_once_installs_once_and_reports_in_order() {
    let world = allow();
    file(&world, "plain.yaml", "steps: [launchApp, {button: home}]");
    file(
        &world,
        "args.yaml",
        "steps: [{launch: {arguments: {count: 4, enabled: true, languages: [en, de]}}}]",
    );
    let mut hub = Hub::default();
    hub.devices[0]["state"] = json!("shutdown");
    let (ran, trace) = hub.run(
        &world,
        &[
            "plain.yaml",
            "args.yaml",
            "--device",
            "Test A",
            "--build",
            "7",
            "--share-screenshots",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 0, "{} {} {trace:?}", ran.stdout, ran.stderr);
    assert_eq!(
        trace.actions(),
        [
            "A:hold",
            "A:boot_device",
            "A:check_flow",
            "A:install_app",
            "A:check_flow",
            "A:launch_app",
            "A:press_button",
            "A:screenshot",
            "A:launch_app",
            "A:screenshot",
            "A:disconnect_device"
        ]
    );
    assert_eq!(trace.payload("/runs")["buildId"], 7);
    assert_eq!(trace.payload("/device")["cold"], true);
    assert_eq!(
        trace.payload(":check_flow"),
        &json!({"buildId":7,"bundle_id":"com.example.Notes"})
    );
    assert_eq!(trace.payload(":install_app"), &json!({"buildId":7}));
    assert_eq!(
        trace.payload(":launch_app"),
        &json!({"bundle_id":"com.example.Notes"})
    );
    let last = &trace
        .0
        .iter()
        .rfind(|(path, _)| path.ends_with(":launch_app"))
        .unwrap()
        .1;
    assert_eq!(
        last,
        &json!({"bundle_id":"com.example.Notes","terminate_running":true,"arguments":{"count":4,"enabled":true,"languages":["en","de"]}})
    );
    assert_eq!(
        trace.payload("/flows/1/start")["sessionId"],
        format!("{RUN}-0")
    );
    assert_eq!(trace.payload("/flows/1")["status"], "passed");
    assert_eq!(trace.payload("/finish")["exitCode"], 0);
    assert_eq!(
        trace
            .paths()
            .iter()
            .filter(|path| path.ends_with("/screenshot"))
            .count(),
        2
    );
}

#[test]
fn service_tiers_go_to_supported_simulators_before_any_install_and_to_run_metadata() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let tier = json!({"name":"slim","keep":["contacts","push"]});
    for (platform, version, state, eligible) in [
        ("iOS", "18.5", "booted", true),
        ("iPadOS", "26.3.1", "shutdown", true),
        ("iOS", "18.4.9", "booted", false),
        ("iOS", "17.0", "shutdown", false),
        ("Android", "35.0", "booted", false),
        ("android", "36.0", "shutdown", false),
        // Its Mac offers tiers, and an emulator has no contacts or push to keep.
        ("Android", "15", "shutdown", false),
    ] {
        let mut hub = Hub::default();
        if platform.eq_ignore_ascii_case("android") {
            hub.devices[0]["kind"] = json!("emulator");
            hub.build["platform"] = json!("android");
        }
        if version == "15" {
            hub.devices[0]["serviceTiers"] = json!(["stock", "lean", "slim"]);
        }
        hub.devices[0]["platform"] = json!(platform);
        hub.devices[0]["osVersion"] = json!(version);
        hub.devices[0]["state"] = json!(state);
        let (ran, trace) = hub.run(
            &world,
            &[
                "run.yml",
                "--device",
                "Test A",
                "--build",
                "7",
                "--service-tier",
                "slim",
                "--keep",
                "push, contacts",
            ],
            &[("TETHER_HUB_RUN_TOKEN", REPORT)],
        );
        assert_eq!(ran.code, 0, "{platform} {} {trace:?}", ran.stderr);
        assert_eq!(trace.payload("/runs")["serviceTier"], tier);
        if eligible || state == "shutdown" {
            assert_eq!(trace.actions()[1], "A:boot_device");
            let expected = if eligible {
                json!({"admission":"immediate","serviceTier":tier})
            } else {
                json!({"admission":"immediate"})
            };
            assert_eq!(trace.payload(":boot_device"), &expected);
        } else {
            assert!(!trace.actions().contains(&"A:boot_device"));
        }
        assert!(trace.actions().contains(&"A:install_app"));
        assert!(!trace.actions().contains(&"A:restart_device"));
    }
}

#[test]
fn a_service_tier_goes_to_an_emulator_whose_mac_offers_it() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let hub = |offered: bool| {
        let mut hub = Hub::default();
        hub.devices[0]["kind"] = json!("emulator");
        hub.build["platform"] = json!("android");
        hub.devices[0]["platform"] = json!("Android");
        hub.devices[0]["osVersion"] = json!("15");
        hub.devices[0]["state"] = json!("shutdown");
        if offered {
            hub.devices[0]["serviceTiers"] = json!(["stock", "lean", "slim"]);
        }
        hub
    };
    for offered in [true, false] {
        let args = [
            "run.yml",
            "--device",
            "Test A",
            "--build",
            "7",
            "--service-tier",
            "lean",
            "--keep",
            "youtube",
        ];
        let (ran, trace) = hub(offered).run(&world, &args, &[]);
        assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
        let expected = if offered {
            json!({"admission":"immediate","serviceTier":{"name":"lean","keep":["youtube"]}})
        } else {
            json!({"admission":"immediate"})
        };
        assert_eq!(trace.payload(":boot_device"), &expected);
        assert_eq!(ran.stderr.contains("has no service tiers"), !offered);
        if !offered {
            // Asked to insist, the run takes no device that cannot.
            let strict = [&args[..], &["--strict-tier"]].concat();
            let (ran, trace) = hub(offered).run(&world, &strict, &[]);
            assert_ne!(ran.code, 0);
            assert!(!trace.actions().contains(&"A:boot_device"));
        }
    }
}

#[test]
fn service_tier_refusal_or_lost_result_never_installs_or_retries() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    for (refuse, close) in [("boot_device", ""), ("", "boot_device")] {
        let hub = Hub {
            refuse,
            close,
            ..Hub::default()
        };
        let (ran, trace) = hub.run(
            &world,
            &["run.yml", "--build", "7", "--service-tier", "stock"],
            &[],
        );
        assert_eq!(ran.code, 2, "{trace:?}");
        let actions = trace.actions();
        assert_eq!(
            actions
                .iter()
                .filter(|action| **action == "A:boot_device")
                .count(),
            1
        );
        assert!(!actions.contains(&"A:install_app"));
        assert!(!actions.contains(&"A:go_back"));
    }
}

#[test]
fn a_macs_refusal_of_a_service_tier_reaches_the_person_with_its_reason() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let hub = Hub {
        refuse: "boot_device",
        refusal: agent::SERVICE_TIER_UNAVAILABLE,
        ..Hub::default()
    };
    let (ran, trace) = hub.run(&world, &["run.yml", "--service-tier", "slim"], &[]);
    assert_eq!(ran.code, 2, "{trace:?}");
    assert!(
        ran.stderr.contains("service_tier_unavailable"),
        "{}",
        ran.stderr
    );
    assert!(!trace.actions().contains(&"A:go_back"));
}

#[test]
fn preflight_rejects_conflicts_unsafe_targets_and_unsupported_late_steps() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let id = "A".repeat(43);
    for flags in [
        vec!["--admission-timeout", "NaN"],
        vec!["--keep", "push"],
        vec!["--service-tier", "off"],
        vec!["--service-tier", "lean", "--service-tier", "slim"],
        vec!["--service-tier", "stock", "--keep", "push"],
        vec!["--service-tier", "lean", "--keep", "push,push"],
        vec!["--service-tier", "lean", "--keep", "siri, ,news"],
        vec!["--service-tier", "lean", "--keep", "siri,unknown"],
        vec![
            "--service-tier",
            "slim",
            "--keep",
            "siri",
            "--keep",
            "wallet",
        ],
        vec!["--admission-timeout", "inf"],
        vec!["--admission-timeout", "-1"],
        vec!["--admission-timeout", "0.0001"],
        vec!["--admission-timeout", "86401"],
        vec!["--admission-timeout", "2", "--admission-timeout", "3"],
        vec!["--parallel", "0", "--platform", "ios"],
        vec!["--parallel", "17", "--platform", "ios"],
        vec!["--parallel", "2"],
        vec!["--parallel", "1", "--platform", "ios", "--build", "7"],
        vec!["--platform", "ios"],
        vec!["--device", "Phone A", "--session", &id],
        vec!["--device", "Phone A", "--device", "Phone B"],
        vec!["--session", "../private"],
        vec!["--parallel", "2", "--platform", "ios", "--session", &id],
        vec!["--build", "0"],
        vec!["--build", "7", "--build", "8"],
        vec!["--no-install"],
        vec!["--secret", "TETHER_HUB_RUN_TOKEN"],
        vec!["--secret", "TETHER_HUB_API_TOKEN"],
        vec!["--no-record", "--share-selectors"],
        vec!["--share-video"],
        vec!["--no-record", "--share-video"],
        vec!["--share-screenshots"],
        vec!["--ci-branch", "main"],
        vec!["--build-id", "7"],
        vec!["--auth-token", "unused"],
        vec!["--url", "https://hub.example.com"],
        vec!["--socket", "unused"],
        vec!["--record-hub", "https://hub.example.com"],
        vec!["--hub", "https://hub.example.com"],
        vec!["--timeout", "1", "--within", "2"],
        vec!["--reset", "phone"],
        vec!["--reset", "device", "--reset", "app"],
        vec!["--reset", "device", "--retries", "1"],
    ] {
        let mut args = vec!["run.yml"];
        args.extend_from_slice(&flags);
        let (ran, trace) = Hub::default().run(&world, &args, &[]);
        assert_eq!(ran.code, 2, "{flags:?}");
        assert!(trace.0.is_empty(), "{flags:?}: {trace:?}");
    }
    for step in [
        "{open_url: 'file:///etc/hosts'}",
        "{launch: {bundle_id: com.example.Notes, arguments: [test]}}",
        "{launch: {bundle_id: com.example.Notes, env: {KEY: value}}}",
        "{clear_state: com.example.Notes}",
        "{type: {secret: NOT_GRANTED}}",
    ] {
        file(&world, "late.yml", &format!("steps: [back, {step}]"));
        let (ran, trace) = Hub::default().run(&world, &["run.yml", "late.yml"], &[]);
        assert_eq!(ran.code, 2, "{step}");
        assert!(trace.0.is_empty());
    }
    for args in [
        vec!["--admission-timeout", "10"],
        vec!["--service-tier", "lean"],
        vec!["--keep", "news"],
        vec!["--session", &id],
        vec!["--parallel", "1"],
        vec!["--reset", "device"],
        vec!["--hub", "http://example.com"],
        vec!["--hub", "http://127.0.0.1/private"],
    ] {
        let mut words = vec!["flow", "run", "run.yml"];
        words.extend_from_slice(&args);
        assert_eq!(
            run(&world.socket, &words, &[("TETHER_HUB_API_TOKEN", CONTROL)]).code,
            2
        );
    }
    for env in [
        vec![("TETHER_HUB_API_TOKEN", "")],
        vec![("TETHER_HUB_RUN_TOKEN", CONTROL)],
        vec![("TETHER_HUB_RUN_TOKEN", "invalid token")],
    ] {
        let (ran, trace) = Hub::default().run(&world, &["run.yml"], &env);
        assert_eq!(ran.code, 2);
        assert!(trace.0.is_empty());
    }
}

#[test]
fn rejects_invalid_build_metadata_without_listing_devices() {
    let world = allow();
    file(&world, "run.yml", "steps: [launch]");
    for (field, value) in [
        ("id", json!(8)),
        ("bytes", json!(0)),
        ("bytes", json!(500 * 1024 * 1024 + 1)),
        ("platform", json!("iOS")),
        ("bundle_id", Value::Null),
        ("bundle_id", json!("../private")),
        ("status_label", json!("Done")),
        ("status_label", json!(true)),
    ] {
        let mut hub = Hub::default();
        hub.build[field] = value;
        let (ran, trace) = hub.run(&world, &["run.yml", "--build", "7", "--no-install"], &[]);
        assert_eq!(ran.code, 2, "{field}");
        assert_eq!(trace.paths(), ["/api/v1/builds/7"]);
    }
}

#[test]
fn skips_before_reading_secrets_and_never_infers_a_clear_target() {
    let world = allow();
    file(
        &world,
        "private.yml",
        "app_id: com.example.Other\nsteps: [launch, {type: {secret: NOT_GRANTED}}]",
    );
    file(
        &world,
        "explicit.yml",
        "steps: [{launch: com.example.Other}]",
    );
    file(&world, "tag.yml", "tags: [slow]\nsteps: [launch]");
    file(&world, "clear.yml", "steps: [clear_state]");
    let (ran, trace) = Hub::default().run(
        &world,
        &[
            "private.yml",
            "explicit.yml",
            "tag.yml",
            "--exclude-tags",
            "slow",
            "--build",
            "7",
        ],
        &[],
    );
    assert_eq!(ran.code, 2);
    assert!(
        ran.json()["flows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|case| case["status"] == "skipped")
    );
    assert_eq!(trace.paths(), ["/api/v1/builds/7"]);
    let (ran, trace) = Hub::default().run(
        &world,
        &["clear.yml", "--build", "7", "--allow-clear-state"],
        &[],
    );
    assert_eq!(ran.code, 2);
    assert_eq!(trace.paths(), ["/api/v1/builds/7"]);
    let (ran, trace) = Hub::default().run(
        &world,
        &[
            "private.yml",
            "tag.yml",
            "--build",
            "7",
            "--no-install",
            "--no-record",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 0);
    assert_eq!(
        trace.paths(),
        [
            "/api/v1/builds/7",
            "/api/v1/devices",
            "A:hold",
            "A:check_flow",
            "A:launch_app",
            "A:disconnect_device"
        ]
    );
}

#[test]
fn never_takes_over_or_guesses_a_target() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let mut busy = row("B");
    busy["busy"] = json!(true);
    busy["displayName"] = json!("Phone A");
    let mut hidden = row("H");
    hidden["hidden"] = json!(true);
    let mut physical = row("P");
    physical["kind"] = json!("physical");
    let mut android = row("D");
    android["kind"] = json!("emulator");
    android["platform"] = json!("Android");
    let mut malformed = row("F");
    malformed["sessionId"] = json!("/".repeat(43));
    let mut stopped = row("S");
    stopped["state"] = json!("shutdown");
    let mut unknown = row("U");
    unknown.as_object_mut().unwrap().remove("busy");
    let mut untrusted = row("T");
    untrusted["name"] = json!("Phone\nOther");
    for (devices, selection) in [
        (vec![], vec![]),
        (vec![row("A"), busy.clone()], vec!["--device", "Phone A"]),
        (vec![row("A"), row("B")], vec![]),
        (
            vec![row("A"), row("A")],
            vec!["--parallel", "1", "--platform", "ios"],
        ),
        (vec![busy.clone()], vec![]),
        (vec![busy.clone()], vec!["--device", "Phone B"]),
        (vec![stopped.clone()], vec![]),
        (vec![unknown], vec![]),
        (vec![malformed], vec![]),
        (vec![untrusted], vec![]),
        (vec![hidden.clone(), physical.clone()], vec![]),
        (vec![android.clone()], vec!["--build", "7"]),
        (vec![physical.clone()], vec!["--device", "Phone P"]),
    ] {
        let mut args = vec!["run.yml"];
        args.extend_from_slice(&selection);
        let (ran, trace) = Hub {
            devices,
            ..Hub::default()
        }
        .run(&world, &args, &[]);
        assert_eq!(ran.code, 2, "{selection:?}");
        assert!(trace.actions().is_empty());
    }
    let hub = Hub {
        devices: vec![stopped, busy, physical, android.clone(), hidden, row("A")],
        ..Hub::default()
    };
    let (ran, trace) = hub.run(
        &world,
        &["run.yml", "--parallel", "16", "--platform", "ios"],
        &[],
    );
    assert_eq!(ran.code, 0);
    assert_eq!(
        trace.actions(),
        ["A:hold", "A:check_flow", "A:go_back", "A:disconnect_device"]
    );
    let hub = Hub {
        devices: vec![row("A"), android],
        ..Hub::default()
    };
    let (ran, trace) = hub.run(
        &world,
        &["run.yml", "--parallel", "1", "--platform", "android"],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 0);
    assert_eq!(trace.payload("/device")["platform"], "android");
    assert_eq!(trace.actions()[0], "D:hold");
}

const MODEL_KEY: &str = "apple/iphone-17-pro";

fn model_devices() -> Hub {
    let mut hub = disposables(&["A", "B"]);
    hub.devices[0]["model"] = json!(MODEL_KEY);
    hub.devices[1]["model"] = json!("iPhone 17 Pro");
    hub.devices[1]["traits"] = json!({"modelKey": MODEL_KEY});
    hub
}

#[test]
fn grant_model_key_selects_only_the_measured_device() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let (ran, trace) = model_devices().run(&world, &["run.yml", "--model", MODEL_KEY], &[]);
    assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
    assert_eq!(
        trace.actions(),
        ["B:hold", "B:check_flow", "B:go_back", "B:disconnect_device"]
    );
    let pin = format!("{}?revision={}", "B".repeat(43), "b".repeat(43));
    assert_eq!(
        trace.payload("B:hold"),
        &json!(format!("{pin}&filters=1&model={MODEL_KEY}"))
    );
}

#[test]
fn grant_model_key_never_moves_a_pin_or_claims_a_label_alone() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let id = "A".repeat(43);
    for (option, value, traits) in [
        ("--session", id.as_str(), json!({})),
        ("--device", "Test A", json!({"modelKey": "apple/iphone-17"})),
    ] {
        let mut hub = model_devices();
        hub.devices[0]["traits"] = traits;
        let (ran, trace) = hub.run(
            &world,
            &["run.yml", "--model", MODEL_KEY, option, value],
            &[],
        );
        assert_eq!(ran.code, 2, "{} {trace:?}", ran.stderr);
        assert!(trace.actions().is_empty(), "{trace:?}");
    }
}

#[test]
fn grant_model_labels_still_work_without_a_measured_key() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let mut hub = disposables(&["A"]);
    hub.devices[0]["model"] = json!("iPhone 17 Pro");
    let (ran, trace) = hub.run(&world, &["run.yml", "--model", "iPhone 17 Pro"], &[]);
    assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
    let pin = format!("{}?revision={}", "A".repeat(43), "a".repeat(43));
    assert_eq!(trace.payload("A:hold"), &json!(pin));
}

#[test]
fn device_capabilities_require_all_features_and_a_revision_without_moving_a_pin() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let hub = || {
        let devices = ["A", "B", "C", "D"].map(|letter| {
            let mut device = row(letter);
            device["model"] = json!("Example Phone");
            if letter != "C" {
                device["revision"] = json!(letter.repeat(43));
            }
            if letter != "A" {
                device["capabilities"] = if letter == "B" {
                    json!(["end_session", "ui_tree"])
                } else {
                    json!(["end_session", "logs", "ui_tree"])
                };
            }
            device
        });
        Hub {
            devices: devices.into(),
            ..Hub::default()
        }
    };
    let flags = [
        "run.yml",
        "--platform",
        "ios",
        "--model",
        "Example Phone",
        "--min-os",
        "18.4",
        "--max-os",
        "18.5",
        "--capabilities",
        "ui_tree,end_session,logs",
    ];
    let (ran, trace) = hub().run(&world, &[&flags[..], &["--parallel", "1"]].concat(), &[]);
    assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
    assert_eq!(trace.actions()[0], "D:hold");
    for letter in ["A", "B", "C"] {
        let session = letter.repeat(43);
        for arg in [
            ["--session", session.as_str()],
            ["--device", &format!("Test {letter}")],
        ] {
            let (ran, trace) = hub().run(&world, &[&flags[..], &arg].concat(), &[]);
            assert_eq!(ran.code, 2);
            assert!(trace.actions().is_empty());
        }
    }
}

fn filtered_devices() -> Hub {
    let mut hub = disposables(&["A", "B"]);
    for row in &mut hub.devices {
        row["tags"] = json!(["fast", "ci"]);
        row["pools"] = json!(["other", "mobile"]);
    }
    hub
}

const GRANT_FILTERS: [&str; 4] = ["--tag", "fast,ci", "--pool", "mobile"];

#[test]
fn grant_filters_follow_a_direct_pin_and_require_a_revision() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let flags = ["run.yml", "--device", "Test A", "--no-record"];
    let pin = format!("{}?revision={}", "A".repeat(43), "a".repeat(43));
    for (extra, suffix) in [
        (&[][..], ""),
        (&GRANT_FILTERS[..], "&filters=1&tag=fast,ci&pool=mobile"),
    ] {
        let (ran, trace) = filtered_devices().run(&world, &[&flags[..], extra].concat(), &[]);
        assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
        assert_eq!(trace.payload("A:hold"), &json!(format!("{pin}{suffix}")));
        assert_eq!(
            trace.actions(),
            ["A:hold", "A:check_flow", "A:go_back", "A:disconnect_device"]
        );
    }
    let mut hub = filtered_devices();
    hub.devices[0]["revision"] = Value::Null;
    let (ran, trace) = hub.run(&world, &[&flags[..], &GRANT_FILTERS].concat(), &[]);
    assert_eq!(ran.code, 2, "{} {trace:?}", ran.stderr);
    assert!(trace.actions().is_empty(), "{trace:?}");
}

fn from_baseline(letter: &str, version: u32) -> Value {
    let mut device = disposable(letter);
    device["baseline"] = json!({"name":"shop","version":version,"kind":"image",
        "platform":"ios","digest":"0".repeat(64)});
    device
}

#[test]
fn grant_baseline_checks_the_named_devices_version_and_never_reopens_it() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let flags = ["run.yml", "--device", "Test A", "--no-record"];
    let pin = format!("{}?revision={}", "A".repeat(43), "a".repeat(43));
    for (args, status, suffix) in [
        (&[][..], 0, ""),
        (&["--baseline", "shop"][..], 2, "&filters=1&baseline=shop@3"),
        (
            &["--baseline", "shop@3"][..],
            2,
            "&filters=1&baseline=shop@3",
        ),
    ] {
        let hub = Hub {
            initial: Some(vec![from_baseline("A", 3), from_baseline("B", 4)]),
            devices: vec![from_baseline("A", 4), from_baseline("B", 3)],
            refuse: "withdraw_baseline",
            ..Hub::default()
        };
        let (ran, trace) = hub.run(&world, &[&flags[..], args].concat(), &[]);
        assert_eq!(ran.code, status, "{} {trace:?}", ran.stderr);
        assert_eq!(trace.payload("A:hold"), &json!(format!("{pin}{suffix}")));
        if status != 0 {
            assert_eq!(trace.actions(), ["A:hold"]);
        }
    }
}

#[test]
fn grant_baseline_pins_the_newest_eligible_version_for_all_candidates_and_bookings() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let flags = [
        "run.yml",
        "--parallel",
        "1",
        "--platform",
        "ios",
        "--queue-seconds",
        "9",
        "--baseline",
        "shop",
    ];
    for unkept in [false, true] {
        let mut android = from_baseline("D", 4);
        android["kind"] = json!("emulator");
        android["platform"] = json!("Android");
        android["baseline"]["platform"] = json!("android");
        let mut hub = Hub {
            devices: vec![
                from_baseline("A", 3),
                from_baseline("B", 3),
                from_baseline("C", 2),
                android,
            ],
            ..Hub::default()
        };
        for device in &mut hub.devices {
            device["keepsNothing"] = json!(true);
            device["traits"] = json!({"retention":"discarded"});
        }
        let extra = if unkept {
            &["--retention", "none"][..]
        } else {
            &["--no-record"][..]
        };
        let (ran, trace) = hub.run(&world, &[&flags[..], extra].concat(), &[]);
        assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
        if unkept {
            let (_, body) = trace
                .0
                .iter()
                .find(|(path, _)| path.starts_with("/api/v1/bookings/"))
                .unwrap();
            assert_eq!(body["filters"], json!({"baseline":"shop@3"}));
            assert_eq!(
                body["candidates"],
                json!([
                    {"sessionId":"A".repeat(43),"revision":"a".repeat(43)},
                    {"sessionId":"B".repeat(43),"revision":"b".repeat(43)}
                ])
            );
        } else {
            let query = trace
                .payload("B:hold")
                .as_str()
                .unwrap()
                .split_once('&')
                .unwrap()
                .1;
            assert_eq!(
                query,
                format!(
                    "candidate={}.{}&candidate={}.{}&filters=1&baseline=shop@3",
                    "A".repeat(43),
                    "a".repeat(43),
                    "B".repeat(43),
                    "b".repeat(43)
                )
            );
        }
    }
}

#[test]
fn grant_baseline_keeps_the_first_version_on_refresh_and_predispatch_reselection() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let flags = [
        "run.yml",
        "--parallel",
        "1",
        "--platform",
        "ios",
        "--baseline",
        "shop",
        "--no-record",
    ];
    for (mode, matching) in [
        ("ask_for_addition", false),
        ("ask_for_addition", true),
        ("first_hold", false),
        ("first_hold", true),
        ("retire_first", true),
    ] {
        let mut hub = Hub {
            initial: Some(vec![from_baseline("A", 3)]),
            devices: vec![from_baseline("B", 4), from_baseline("D", 2)],
            refuse: mode,
            refusal: agent::RESERVED,
            ..Hub::default()
        };
        if matching {
            hub.devices.push(from_baseline("C", 3));
        }
        let extra = if mode == "first_hold" {
            &[][..]
        } else {
            &["--queue-seconds", "9"][..]
        };
        let (ran, trace) = hub.run(&world, &[&flags[..], extra].concat(), &[]);
        let denied = mode == "first_hold" && !matching;
        assert_eq!(
            ran.code,
            if denied { 2 } else { 0 },
            "{mode}: {} {trace:?}",
            ran.stderr
        );
        assert!(
            !trace
                .actions()
                .iter()
                .any(|action| action.starts_with("B:") || action.starts_with("D:")),
            "{trace:?}"
        );
        if mode == "ask_for_addition" {
            let expected = if matching {
                json!(["C".repeat(43), "c".repeat(43)])
            } else {
                Value::Null
            };
            assert_eq!(trace.payload("queue:added"), &expected);
        } else if denied {
            assert_eq!(trace.actions(), ["A:hold"]);
        } else {
            assert!(trace.actions().contains(&"C:go_back"), "{trace:?}");
        }
        for (path, request) in &trace.0 {
            if path.ends_with(":hold") {
                assert!(
                    request
                        .as_str()
                        .unwrap()
                        .ends_with("&filters=1&baseline=shop@3"),
                    "{trace:?}"
                );
            }
        }
    }
}

#[test]
fn grant_filters_carry_pool_dependent_features_with_one_selected_revision() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let mut hub = filtered_devices();
    for row in &mut hub.devices {
        row["capabilities"] = json!(["single_use", "screen", "screen_h264"]);
    }
    let (ran, trace) = hub.run(
        &world,
        &[
            "run.yml",
            "--device",
            "Test A",
            "--pool",
            "mobile",
            "--capabilities",
            "screen,screen_h264",
            "--no-record",
        ],
        &[],
    );
    assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
    let pin = format!("{}?revision={}", "A".repeat(43), "a".repeat(43));
    assert_eq!(
        trace.payload("A:hold"),
        &json!(format!(
            "{pin}&filters=1&pool=mobile&capabilities=screen,screen_h264"
        ))
    );
}

#[test]
fn grant_filters_follow_every_queued_candidate_without_an_unfiltered_retry() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let flags = [
        "run.yml",
        "--parallel",
        "1",
        "--platform",
        "ios",
        "--queue-seconds",
        "9",
        "--no-record",
    ];
    for refuse in [false, true] {
        let mut hub = filtered_devices();
        if refuse {
            hub.refuse = "hold";
        }
        let (ran, trace) = hub.run(&world, &[&flags[..], &GRANT_FILTERS].concat(), &[]);
        let request = trace.payload("B:hold").as_str().unwrap();
        let (wait, query) = request
            .strip_prefix("any?wait=")
            .unwrap()
            .split_once('&')
            .unwrap();
        assert!((1..=9).contains(&wait.parse::<u64>().unwrap()));
        assert_eq!(
            query,
            format!(
                "candidate={}.{}&candidate={}.{}&filters=1&tag=fast,ci&pool=mobile",
                "A".repeat(43),
                "a".repeat(43),
                "B".repeat(43),
                "b".repeat(43)
            )
        );
        if refuse {
            assert_eq!(ran.code, 2, "{} {trace:?}", ran.stderr);
            assert_eq!(trace.actions(), ["B:hold"]);
        } else {
            assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
            assert_eq!(
                trace.actions(),
                ["B:hold", "B:check_flow", "B:go_back", "B:disconnect_device"]
            );
        }
    }
}

#[test]
fn grant_baseline_checks_an_unkept_reservation_before_attaching_it() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let flags = [
        "run.yml",
        "--parallel",
        "1",
        "--platform",
        "ios",
        "--queue-seconds",
        "9",
        "--baseline",
        "shop",
        "--retention",
        "none",
    ];
    for (change, accepted) in [
        // A hub that omits the optional starting version still checks the exact filter.
        (json!({"retention":"none"}), true),
        (
            json!({"retention":"none","device":{"baselineId":"shop@3"}}),
            true,
        ),
        (json!({}), false),
        (json!({"retention":"kept"}), false),
        (
            json!({"retention":"none","device":{"baselineId":"shop@4"}}),
            false,
        ),
        (
            json!({"retention":"none","device":{"baselineId":null}}),
            false,
        ),
        // The revision of another candidate cannot authorize this session.
        (json!({"retention":"none","revision":"a".repeat(43)}), false),
    ] {
        let mut receipt =
            json!({"status":"reserved","sessionId":"B".repeat(43),"revision":"b".repeat(43)});
        receipt
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        let mut hub = Hub {
            devices: vec![from_baseline("A", 3), from_baseline("B", 3)],
            reserved: Some(receipt),
            ..Default::default()
        };
        for row in &mut hub.devices {
            row["keepsNothing"] = json!(true);
            row["traits"] = json!({"retention":"discarded"});
        }
        let (ran, trace) = hub.run(&world, &flags, &[]);
        let bookings: Vec<_> = trace
            .paths()
            .into_iter()
            .filter(|path| path.starts_with("/api/v1/bookings/"))
            .collect();
        if accepted {
            assert_eq!(ran.code, 0, "{change} {trace:?}");
            assert_eq!(bookings.len(), 1);
            assert_eq!(
                trace.actions(),
                ["B:hold", "B:check_flow", "B:go_back", "B:disconnect_device"]
            );
        } else {
            assert_eq!(ran.code, 2, "{change} {trace:?}");
            assert!(trace.actions().is_empty(), "{change} {trace:?}");
            assert_eq!(bookings.len(), 2, "{change} {trace:?}");
            assert_eq!(bookings[1], format!("{}/cancel", bookings[0]));
        }
    }
}

#[test]
fn grant_filters_are_part_of_the_unkept_candidate_booking_only_when_requested() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let flags = [
        "run.yml",
        "--parallel",
        "1",
        "--platform",
        "ios",
        "--queue-seconds",
        "9",
        "--retention",
        "none",
    ];
    for extra in [&[][..], &GRANT_FILTERS[..]] {
        let mut hub = filtered_devices();
        for row in &mut hub.devices {
            row["keepsNothing"] = json!(true);
            row["traits"] = json!({"retention":"discarded"});
        }
        let expected = hub
            .devices
            .iter()
            .map(|row| {
                json!({
                    "sessionId":row["sessionId"], "revision":row["revision"]
                })
            })
            .collect::<Vec<_>>();
        let (ran, trace) = hub.run(&world, &[&flags[..], extra].concat(), &[]);
        assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
        let asks: Vec<_> = trace
            .0
            .iter()
            .filter(|(path, _)| path.starts_with("/api/v1/bookings/"))
            .collect();
        assert_eq!(asks.len(), 1, "{trace:?}");
        let mut asked = json!({"candidates":expected, "retention":"none", "leaseSeconds":3600, "waitSeconds":9});
        if !extra.is_empty() {
            asked["filters"] = json!({"tag":"fast,ci", "pool":"mobile"});
        }
        assert_eq!(asks[0].1, asked);
        assert_eq!(
            trace.actions(),
            ["A:hold", "A:check_flow", "A:go_back", "A:disconnect_device"]
        );
    }
}

#[test]
fn disposable_jobs_exclude_shared_reusable_and_unversioned_targets() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let mut reusable = row("B");
    reusable["capabilities"] = json!(["agents_only"]);
    reusable["revision"] = json!("B".repeat(43));
    let mut unversioned = row("C");
    unversioned["capabilities"] = json!(["agents_only", "single_use"]);
    let mut private = row("D");
    private["capabilities"] = unversioned["capabilities"].clone();
    private["revision"] = json!("R".repeat(43));
    let hub = || Hub {
        devices: vec![
            row("A"),
            reusable.clone(),
            unversioned.clone(),
            private.clone(),
        ],
        ..Hub::default()
    };
    let flags = [
        "run.yml",
        "--capabilities",
        "single_use",
        "--platform",
        "ios",
    ];
    let (ran, trace) = hub().run(&world, &[&flags[..], &["--parallel", "1"]].concat(), &[]);
    assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
    assert_eq!(trace.actions()[0], "D:hold");
    for pin in ["Test A", "Test B", "Test C"] {
        let (ran, trace) = hub().run(&world, &[&flags[..], &["--device", pin]].concat(), &[]);
        assert_eq!(ran.code, 2);
        assert!(trace.actions().is_empty());
    }
}

#[test]
fn parallel_refreshes_once_after_contention_without_reusing_sessions_or_moving_pins() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let parallel = ["run.yml", "--parallel", "1", "--platform", "ios"];
    let mut changed = row("A");
    changed["revision"] = json!("R".repeat(43));
    let mut busy = row("B");
    busy["busy"] = json!(true);
    let mut hidden = row("C");
    hidden["hidden"] = json!(true);
    let hub = || Hub {
        initial: Some(vec![row("A")]),
        devices: vec![changed.clone(), busy.clone(), hidden.clone(), row("D")],
        refuse: "first_hold",
        refusal: agent::RESERVED,
        ..Hub::default()
    };
    let listings = |trace: &Trace| {
        trace
            .paths()
            .into_iter()
            .filter(|path| *path == "/api/v1/devices")
            .count()
    };
    let (ran, trace) = hub().run(&world, &parallel, &[]);
    assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
    assert_eq!(listings(&trace), 2);
    assert_eq!(
        trace.actions(),
        [
            "A:hold",
            "D:hold",
            "D:check_flow",
            "D:go_back",
            "D:disconnect_device"
        ]
    );

    for flags in [
        &["run.yml", "--device", "Test A"][..],
        &[
            "run.yml",
            "--parallel",
            "1",
            "--platform",
            "ios",
            "--admission-timeout",
            "0",
        ][..],
    ] {
        let (ran, trace) = hub().run(&world, flags, &[]);
        assert_eq!(ran.code, 2);
        assert_eq!(listings(&trace), 1);
        assert_eq!(trace.actions(), ["A:hold"]);
    }

    let mut invalid = hub();
    invalid.devices.push(row("A"));
    let (ran, trace) = invalid.run(&world, &parallel, &[]);
    assert_eq!(ran.code, 2);
    assert_eq!(listings(&trace), 2);
    assert_eq!(trace.actions(), ["A:hold"]);
}

#[test]
fn simultaneous_refreshes_cannot_assign_the_same_session_twice() {
    let world = allow();
    file(&world, "one.yml", "steps: [{type: One}]");
    file(&world, "two.yml", "steps: [{type: Two}]");
    let hub = Hub {
        initial: Some(vec![row("A"), row("B")]),
        devices: vec![row("A"), row("B"), row("C"), row("D")],
        refuse: "contested_pair",
        refusal: agent::RESERVED,
        gate: Some(Barrier::new(2)),
        ..Hub::default()
    };
    let (ran, trace) = hub.run(
        &world,
        &["one.yml", "two.yml", "--parallel", "2", "--platform", "ios"],
        &[],
    );
    assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
    let mut holds: Vec<_> = trace
        .actions()
        .into_iter()
        .filter(|action| action.ends_with(":hold"))
        .collect();
    holds.sort();
    assert_eq!(holds, ["A:hold", "B:hold", "C:hold", "D:hold"]);
    let mut inputs: Vec<_> = trace
        .actions()
        .into_iter()
        .filter(|action| action.ends_with(":type_text"))
        .collect();
    inputs.sort();
    assert_eq!(inputs, ["C:type_text", "D:type_text"]);
}

#[test]
fn stalled_refresh_closes_at_admission_deadline() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let hub = Hub {
        initial: Some(vec![row("A")]),
        refuse: "first_hold",
        refusal: agent::RESERVED,
        close: "stall_refresh",
        ..Hub::default()
    };
    let (ran, trace) = hub.run(
        &world,
        &[
            "run.yml",
            "--parallel",
            "1",
            "--platform",
            "ios",
            "--admission-timeout",
            "0.5",
        ],
        &[],
    );
    assert_eq!(ran.code, 2);
    assert!(ran.stderr.contains("admission timed out"), "{}", ran.stderr);
    assert_eq!(trace.actions(), ["A:hold"]);
    assert_eq!(
        trace
            .paths()
            .iter()
            .filter(|path| **path == "/api/v1/devices")
            .count(),
        2
    );
}

#[test]
fn parallel_reselects_only_before_the_first_grant_and_reports_the_actual_worker() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let args = ["run.yml", "--parallel", "1", "--platform", "ios"];
    let hub = Hub {
        devices: vec![row("A"), row("B")],
        ..Hub::waiting([("hold", Admission::Load)])
    };
    let (ran, trace) = hub.run(&world, &args, &[("TETHER_HUB_RUN_TOKEN", REPORT)]);
    assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
    assert_eq!(
        trace.actions(),
        [
            "A:hold",
            "A:waiting",
            "B:hold",
            "B:check_flow",
            "B:go_back",
            "B:disconnect_device"
        ]
    );
    assert!(
        ran.json()["flows"][0]["device"]
            .as_str()
            .unwrap()
            .contains("Test B")
    );
    assert_eq!(trace.payload("/device")["deviceId"], "B".repeat(43));

    for (flags, expected) in [
        (args.as_slice(), 0),
        (&["run.yml", "--device", "Test A"][..], 2),
        (
            &[
                "run.yml",
                "--parallel",
                "1",
                "--platform",
                "ios",
                "--admission-timeout",
                "0",
            ][..],
            2,
        ),
    ] {
        let mut a = row("A");
        let mut b = row("B");
        a["host"] = json!("first");
        b["host"] = json!("second");
        let hub = Hub {
            devices: vec![a, b],
            refuse: "first_hold",
            refusal: agent::RESERVED,
            ..Hub::default()
        };
        let (ran, trace) = hub.run(&world, flags, &[]);
        assert_eq!(ran.code, expected, "{trace:?}");
        assert_eq!(trace.actions().contains(&"B:go_back"), expected == 0);
        assert!(!trace.actions().contains(&"A:go_back"));
    }
    let hub = Hub {
        devices: vec![row("A"), row("B")],
        close: "go_back",
        ..Hub::default()
    };
    let (ran, trace) = hub.run(&world, &args, &[]);
    assert_eq!(ran.code, 2, "{trace:?}");
    assert_eq!(trace.actions(), ["A:hold", "A:check_flow", "A:go_back"]);
}

#[test]
fn admission_retries_only_before_dispatch_releasing_each_hold_before_reconnecting() {
    let world = allow();
    file(&world, "run.yml", "steps: [launch,back]");
    let mut hub = Hub::waiting([
        ("hold", Admission::Load),
        ("boot_device", Admission::AnotherStarting),
    ]);
    hub.devices[0]["state"] = json!("shutdown");
    let (ran, trace) = hub.run(
        &world,
        &[
            "run.yml",
            "--build",
            "7",
            "--device",
            "Test A",
            "--admission-timeout",
            "12",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
    assert!(ran.stderr.contains("CPU or memory"));
    assert!(ran.stderr.contains("Another device"));
    assert_eq!(
        trace.payload(":boot_device"),
        &json!({"admission":"immediate"})
    );
    assert_eq!(
        trace.actions(),
        [
            "A:hold",
            "A:waiting",
            "A:hold",
            "A:boot_device",
            "A:disconnect_device",
            "A:hold",
            "A:boot_device",
            "A:check_flow",
            "A:install_app",
            "A:check_flow",
            "A:launch_app",
            "A:go_back",
            "A:disconnect_device",
        ]
    );
    assert_eq!(
        trace
            .paths()
            .iter()
            .filter(|path| path.ends_with("/start"))
            .count(),
        1
    );
}

#[test]
fn admission_deadline_is_shared_across_reasons_and_expires_without_starting_a_flow() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let mut hub = Hub::waiting([
        ("boot_device", Admission::LowMemory),
        ("boot_device", Admission::Capacity),
    ]);
    hub.devices[0]["state"] = json!("shutdown");
    let (ran, trace) = hub.run(
        &world,
        &[
            "run.yml",
            "--device",
            "Test A",
            "--admission-timeout",
            "3",
            "--junit",
            "expired.xml",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 2, "{} {trace:?}", ran.stderr);
    assert!(ran.stderr.contains("critically short"));
    assert!(ran.stderr.contains("limit for agent devices"));
    assert!(ran.stderr.contains("admission timed out"));
    assert_eq!(ran.json()["flows"][0]["problem"]["kind"], "environment");
    assert_eq!(trace.payload("/finish")["exitCode"], 2);
    assert!(!trace.paths().iter().any(|path| path.ends_with("/start")));
    assert_eq!(
        trace.actions(),
        ["A:hold", "A:boot_device", "A:disconnect_device"].repeat(2)
    );
    let xml = std::fs::read_to_string(world.folder().join("expired.xml")).unwrap();
    assert!(xml.contains("admission timed out"));
}

#[test]
fn zero_wait_allows_one_attempt_and_only_private_safe_labels() {
    let world = allow();
    file(
        &world,
        "run.yml",
        "steps: [{type: {secret: PRIVATE_VALUE}}]",
    );
    for limit in ["0", "0.025"] {
        let hub = Hub::waiting([("hold", Admission::Load)]);
        let (ran, trace) = hub.run(
            &world,
            &[
                "run.yml",
                "--secret",
                "PRIVATE_VALUE",
                "--admission-timeout",
                limit,
            ],
            &[("PRIVATE_VALUE", PRIVATE)],
        );
        assert_eq!(ran.code, 2);
        assert!(ran.stderr.contains("admission timed out"));
        assert!(!ran.stderr.contains("Test A"));
        assert_eq!(trace.actions(), ["A:hold", "A:waiting"]);
    }
    let (ran, trace) = Hub::default().run(
        &world,
        &[
            "run.yml",
            "--secret",
            "PRIVATE_VALUE",
            "--admission-timeout",
            "0",
        ],
        &[("PRIVATE_VALUE", PRIVATE)],
    );
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(
        trace.actions(),
        [
            "A:hold",
            "A:check_flow",
            "A:type_text",
            "A:disconnect_device"
        ]
    );
}

#[test]
fn failed_release_ambiguous_boot_and_pressure_after_setup_never_replay_input() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    for (pressure, close, refuse) in [
        ("boot_device", "disconnect_device", ""),
        ("boot_device", "", "disconnect_device"),
        ("", "boot_device", ""),
        ("install_app", "", ""),
        ("go_back", "", ""),
    ] {
        let mut hub = Hub {
            close,
            refuse,
            ..Hub::waiting([(pressure, Admission::Load)])
        };
        hub.devices[0]["state"] = json!("shutdown");
        let (ran, trace) = hub.run(
            &world,
            &["run.yml", "--device", "Test A", "--build", "7"],
            &[],
        );
        assert_eq!(ran.code, 2, "{trace:?}");
        let actions = trace.actions();
        for tool in [
            "A:hold",
            "A:boot_device",
            "A:disconnect_device",
            "A:install_app",
            "A:go_back",
        ] {
            assert!(
                actions.iter().filter(|name| **name == tool).count() <= 1,
                "{trace:?}"
            );
        }
        assert_eq!(actions.contains(&"A:go_back"), pressure == "go_back");
        assert!(!ran.stderr.contains("waiting for admission"));
    }
}

#[test]
fn waiting_workers_retire_on_timeout_or_when_the_queue_empties() {
    let world = allow();
    file(&world, "run.yml", "steps: [{type: Test}]");
    for limit in ["0", "600"] {
        let hub = Hub {
            devices: vec![row("A"), row("B")],
            gate: Some(Barrier::new(2)),
            ..Hub::waiting([("hold", Admission::Load)])
        };
        let (ran, trace) = hub.run(
            &world,
            &[
                "run.yml",
                "run.yml",
                "run.yml",
                "--parallel",
                "2",
                "--platform",
                "ios",
                "--admission-timeout",
                limit,
            ],
            &[],
        );
        assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
        assert_eq!(
            trace
                .actions()
                .iter()
                .filter(|action| **action == "B:type_text")
                .count(),
            3
        );
        assert_eq!(
            trace
                .actions()
                .into_iter()
                .filter(|action| action.starts_with("A:"))
                .collect::<Vec<_>>(),
            ["A:hold", "A:waiting"]
        );
        assert!(!ran.stderr.contains("timed out") || limit == "0");
    }
}

#[test]
fn cancelling_an_admission_wait_does_not_reconnect_or_run_pending_files() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    for signal in [libc::SIGINT, libc::SIGTERM] {
        let hub = Hub {
            interrupt: Some((":waiting", signal, false)),
            ..Hub::waiting([("hold", Admission::Load)])
        };
        let (ran, trace) = hub.run(
            &world,
            &["run.yml", "run.yml"],
            &[("TETHER_HUB_RUN_TOKEN", REPORT)],
        );
        assert_eq!(ran.code, 128 + signal);
        assert_eq!(trace.payload("/finish")["status"], "aborted");
        assert_eq!(trace.actions(), ["A:hold", "A:waiting"]);
        assert!(!trace.paths().iter().any(|path| path.ends_with("/start")));
    }
}

#[test]
fn every_setup_refusal_stops_input_and_releases_a_claimed_device() {
    let world = allow();
    file(&world, "run.yml", "steps: [launch,back]");
    for refuse in [
        "/api/v1/devices",
        "/api/v1/builds/7",
        "hold",
        "boot_device",
        "check_flow",
        "install_app",
        "launch_app",
    ] {
        let mut hub = Hub {
            refuse,
            ..Hub::default()
        };
        hub.devices[0]["state"] = json!("shutdown");
        let (ran, trace) = hub.run(
            &world,
            &[
                "run.yml",
                "run.yml",
                "--build",
                "7",
                "--session",
                &"A".repeat(43),
            ],
            &[],
        );
        assert_eq!(ran.code, 2, "{refuse}: {trace:?}");
        assert!(
            ran.json()["flows"]
                .as_array()
                .unwrap()
                .iter()
                .all(|case| case["problem"]["kind"] == "environment")
        );
        let actions = trace.actions();
        if refuse.starts_with('/') {
            assert!(actions.is_empty());
            continue;
        }
        let sequence = [
            "A:hold",
            "A:boot_device",
            "A:check_flow",
            "A:install_app",
            "A:check_flow",
            "A:launch_app",
        ];
        let end = sequence
            .iter()
            .position(|tool| tool.ends_with(refuse))
            .unwrap();
        let mut expected = sequence[..=end].to_vec();
        if end > 0 {
            expected.push("A:disconnect_device");
        }
        assert_eq!(actions, expected);
    }
}

#[test]
fn an_install_acknowledgement_without_proof_never_starts_ci_or_clears_data() {
    let world = allow();
    file(
        &world,
        "fresh.yml",
        "app_id: com.example.Notes\nsteps: [clear_state,launch]",
    );
    let (denied, log) = Hub::default().run(
        &world,
        &[
            "fresh.yml",
            "--device",
            "Test A",
            "--build",
            "7",
            "--allow-clear-state",
            "--no-install",
        ],
        &[],
    );
    assert_eq!(denied.code, 2);
    assert!(log.actions().is_empty());
    for (refuse, code) in [("unproven", 2), ("", 0)] {
        let (ran, trace) = Hub {
            refuse,
            ..Hub::default()
        }
        .run(
            &world,
            &[
                "fresh.yml",
                "--device",
                "Test A",
                "--build",
                "7",
                "--allow-clear-state",
            ],
            &[],
        );
        assert_eq!(ran.code, code, "{} {trace:?}", ran.stderr);
        let mut expected = vec!["A:hold", "A:check_flow", "A:install_app", "A:check_flow"];
        if code == 0 {
            expected.extend(["A:prepare_flow_capture", "A:clear_app_data", "A:launch_app"]);
        }
        expected.push("A:disconnect_device");
        assert_eq!(trace.actions(), expected);
    }
}

#[test]
fn clear_always_needs_explicit_consent_and_denial_never_falls_through() {
    let world = allow();
    file(
        &world,
        "fresh.yml",
        "app_id: com.example.Notes\nsteps: [clear_state, launch]",
    );
    let id = "A".repeat(43);
    for selection in [
        vec!["--session", &id],
        vec!["--device", "Phone A", "--allow-clear-state"],
    ] {
        let mut args = vec!["fresh.yml"];
        args.extend_from_slice(&selection);
        let (ran, trace) = Hub {
            refuse: "clear_app_data",
            ..Hub::default()
        }
        .run(&world, &args, &[]);
        assert_eq!(ran.code, 2);
        assert_eq!(
            trace.actions(),
            [
                "A:hold",
                "A:check_flow",
                "A:prepare_flow_capture",
                "A:clear_app_data",
                "A:disconnect_device"
            ]
        );
        assert_eq!(
            trace.payload(":clear_app_data"),
            &json!({"bundle_id":"com.example.Notes"})
        );
    }
}

#[test]
fn parallel_workers_pull_files_once_keep_order_and_retire_on_disconnect() {
    let world = allow();
    let mut second = row("B");
    second["displayName"] = json!("Test <B> & Other");
    let hub = Hub {
        devices: vec![row("A"), second],
        close: "type_text",
        gate: Some(Barrier::new(2)),
        stores_results: true,
        ..Hub::default()
    };
    let mut args = vec![
        "--parallel",
        "2",
        "--build",
        "7",
        "--junit",
        "results.xml",
        "--exclude-tags",
        "slow",
    ];
    file(&world, "skip.yml", "tags: [slow]\nsteps: [back]");
    args.push("skip.yml");
    let files: Vec<_> = (0..7).map(|index| format!("test-{index}.yaml")).collect();
    for name in &files {
        file(&world, name, &format!("steps: [{{type: '{name}'}}]"));
        args.push(name);
    }
    let (ran, trace) = hub.run(&world, &args, &[("TETHER_HUB_RUN_TOKEN", REPORT)]);
    assert_eq!(ran.code, 2, "{} {} {trace:?}", ran.stdout, ran.stderr);
    let report = ran.json();
    let cases = report["flows"].as_array().unwrap();
    assert_eq!(cases[0]["status"], "skipped");
    let sent = &trace.payload("/runs")["flows"];
    assert_eq!(sent[0]["result"]["skipReason"], "tag-filter");
    assert!(sent[1].get("result").is_none());
    let alone = |path: &&str| path.ends_with("/flows/0") || path.ends_with("/flows/0/start");
    assert!(!trace.paths().iter().any(alone));
    assert!(trace.paths().iter().any(|path| path.ends_with("/flows/1")));
    assert_eq!(
        cases
            .iter()
            .filter(|case| case["status"] == "failed")
            .count(),
        1
    );
    for (index, name) in files.iter().enumerate() {
        assert_eq!(cases[index + 1]["file"], *name);
        assert_eq!(
            trace
                .0
                .iter()
                .filter(|(_, payload)| payload["text"] == *name)
                .count(),
            1
        );
    }
    for letter in ["A", "B"] {
        assert_eq!(
            trace
                .actions()
                .iter()
                .filter(|action| **action == format!("{letter}:install_app"))
                .count(),
            1
        );
    }
    assert_eq!(
        trace
            .actions()
            .iter()
            .filter(|action| **action == "A:type_text")
            .count(),
        1
    );
    assert_eq!(
        trace
            .actions()
            .iter()
            .filter(|action| **action == "B:type_text")
            .count(),
        6
    );
    assert_eq!(trace.payload("/finish")["status"], "aborted");
    let xml = std::fs::read_to_string(world.folder().join("results.xml")).unwrap();
    assert_eq!(ran.json()["release_unconfirmed"], true);
    assert_eq!(xml.matches("<testsuite ").count(), 4);
    assert_eq!(xml.matches("<testcase ").count(), 9);
    assert_eq!(
        xml.matches("<testcase name=\"Fleet device release\"")
            .count(),
        1
    );
    assert!(xml.contains("Test &lt;B&gt; &amp; Other"));
    assert!(xml.contains("<error type=\"environment\""));
}

#[test]
fn sixteen_ready_slots_have_distinct_assignments_and_keep_duplicate_names_separate() {
    let world = allow();
    file(&world, "same.yml", "steps: [{type: sample}]");
    let devices = ('A'..='Q')
        .map(|letter| {
            let mut entry = row(&letter.to_string());
            entry["displayName"] = json!("Same");
            entry
        })
        .collect();
    let hub = Hub {
        devices,
        gate: Some(Barrier::new(16)),
        ..Hub::default()
    };
    let mut args = vec![
        "--parallel",
        "16",
        "--platform",
        "ios",
        "--junit",
        "full.xml",
    ];
    args.extend(["same.yml"; 16]);
    let (ran, trace) = hub.run(&world, &args, &[("TETHER_HUB_RUN_TOKEN", REPORT)]);
    assert_eq!(ran.code, 0, "{} {}", ran.stderr, ran.stdout);
    let slots = trace
        .0
        .iter()
        .filter(|(path, _)| path.ends_with("/start"))
        .map(|(_, payload)| payload["sessionId"].as_str().unwrap())
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(slots.len(), 16);
    assert!(slots.contains(format!("{RUN}-15").as_str()));
    assert!(!trace.actions().contains(&"Q:hold"));
    for letter in 'A'..='P' {
        let actions = trace
            .actions()
            .into_iter()
            .filter_map(|action| action.strip_prefix(letter))
            .collect::<Vec<_>>();
        assert_eq!(
            actions,
            [":hold", ":check_flow", ":type_text", ":disconnect_device"]
        );
    }
    let xml = std::fs::read_to_string(world.folder().join("full.xml")).unwrap();
    assert_eq!(xml.matches("<testsuite ").count(), 16);
    assert_eq!(xml.matches("<testcase ").count(), 16);
}

#[test]
fn one_install_denial_leaves_unstarted_flows_for_other_workers() {
    let world = allow();
    file(&world, "run.yml", "steps: [launch]");
    let hub = Hub {
        devices: vec![row("A"), row("B")],
        refuse: "install_app",
        // B could otherwise finish every flow before A gets to ask for an install.
        gate: Some(Barrier::new(2)),
        gate_tool: "install_app",
        ..Hub::default()
    };
    let (ran, trace) = hub.run(
        &world,
        &[
            "run.yml",
            "run.yml",
            "run.yml",
            "--parallel",
            "2",
            "--build",
            "7",
        ],
        &[],
    );
    let actions = trace.actions();
    assert_eq!(ran.code, 0, "{} {actions:?}", ran.stderr);
    let count = |name: &str| actions.iter().filter(|action| **action == name).count();
    assert_eq!(count("A:install_app"), 1, "{actions:?}");
    assert_eq!(count("B:install_app"), 1, "{actions:?}");
    assert_eq!(count("A:launch_app"), 0, "{actions:?}");
    assert_eq!(count("B:launch_app"), 3, "{actions:?}");
    assert_eq!(count("A:disconnect_device"), 1, "{actions:?}");
    assert_eq!(count("B:disconnect_device"), 1, "{actions:?}");
}

#[test]
fn fleet_disconnect_preserves_only_completed_checks_and_never_repeats_input() {
    for close in ["query_ui_tree", "tap", "screenshot"] {
        let world = allow();
        file(&world, "tap.yml", "steps: [{tap: [0.2, 0.3]}]");
        let hub = Hub {
            close,
            ..Hub::default()
        };
        let (ran, trace) = hub.run(
            &world,
            &["tap.yml", "--retries", "2", "--share-screenshots"],
            &[("TETHER_HUB_RUN_TOKEN", REPORT)],
        );
        let report = ran.json();
        let case = &report["flows"][0];
        let upload = trace.payload("/flows/0");
        let actions = trace.actions();
        assert_eq!(actions.last().unwrap(), &format!("A:{close}"));
        assert_eq!(
            actions.iter().filter(|item| **item == "A:tap").count(),
            usize::from(close != "query_ui_tree")
        );
        assert!(case.get("attempts").is_none());
        assert_eq!(report["release_unconfirmed"], true);
        assert_eq!(ran.code, 2);
        assert_eq!(trace.payload("/finish")["status"], "aborted");
        if close == "screenshot" {
            // The action succeeded but the release acknowledgement was lost.
            assert_eq!(case["status"], "passed");
            assert_eq!(upload["screenshotMissed"], "connection-lost");
        } else {
            assert_eq!(case["problem"]["kind"], "environment");
            assert_eq!(upload["failureKind"], "environment");
            assert!(
                upload["steps"][0]["message"]
                    .as_str()
                    .unwrap()
                    .starts_with("Fleet connection lost.")
            );
            assert!(upload.get("screenshotMissed").is_none());
        }
    }
}

#[test]
fn screenshot_disconnect_stops_retries_but_a_refusal_keeps_the_hold() {
    for disconnected in [true, false] {
        let world = allow();
        file(&world, "missing.yml", "steps: [{visible: Missing}]");
        file(&world, "next.yml", "steps: [back]");
        let hub = Hub {
            close: if disconnected { "screenshot" } else { "" },
            refuse: if disconnected { "" } else { "screenshot" },
            ..Hub::default()
        };
        let (ran, trace) = hub.run(
            &world,
            &[
                "missing.yml",
                "next.yml",
                "--retries",
                "2",
                "--within",
                "0.001",
                "--share-screenshots",
            ],
            &[("TETHER_HUB_RUN_TOKEN", REPORT)],
        );
        assert_eq!(ran.code, 1, "{} {trace:?}", ran.stdout);
        let report = ran.json();
        let first = &report["flows"][0];
        assert_eq!(first["problem"]["kind"], "product");
        assert_eq!(first.get("attempts").is_none(), disconnected);
        let uploaded = trace.payload("/flows/0");
        assert_eq!(uploaded.get("attempts").is_none(), disconnected);
        assert_eq!(trace.actions().contains(&"A:go_back"), !disconnected);
        if disconnected {
            assert_eq!(first["screenshot_missed"], "connection-lost");
            assert_eq!(uploaded["screenshotMissed"], "connection-lost");
            assert_eq!(report["flows"][1]["problem"]["kind"], "environment");
            assert_eq!(trace.actions().last(), Some(&"A:screenshot"));
        } else {
            assert_eq!(uploaded["screenshotMissed"], "not-taken");
            assert_eq!(first["attempts"].as_array().unwrap().len(), 3);
            assert_eq!(report["flows"][1]["status"], "passed");
        }
    }
}

#[test]
fn lost_video_stop_withholds_only_the_unsent_screenshot() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    for (close, refuse, refusal, lost) in [
        ("", "", PRIVATE, false),
        ("", agent::VIDEO_STOP, PRIVATE, false),
        (agent::VIDEO_READ, "", PRIVATE, true),
        (agent::VIDEO_STOP, "", PRIVATE, true),
        ("", "wrong-stop", PRIVATE, true),
        ("", agent::VIDEO_STOP, agent::DEVICE_STOPPED, true),
        (
            "",
            agent::VIDEO_STOP,
            "An administrator ended this hold.",
            true,
        ),
        (
            "",
            agent::VIDEO_STOP,
            "An administrator ended this hold: private-input-never-echo",
            true,
        ),
    ] {
        let hub = Hub {
            close,
            refuse,
            refusal,
            ..Hub::default()
        };
        let (ran, trace) = hub.run(
            &world,
            &[
                "run.yml",
                "--session",
                &"A".repeat(43),
                "--share-screenshots",
                "--share-video",
                "--retries",
                "2",
            ],
            &[("TETHER_HUB_RUN_TOKEN", REPORT)],
        );
        let report = ran.json();
        assert_eq!(ran.code, if lost { 2 } else { 0 }, "{trace:?}");
        assert_eq!(report["release_unconfirmed"] == true, lost);
        assert_eq!(report["flows"][0]["status"], "passed");
        assert_eq!(
            trace
                .actions()
                .iter()
                .filter(|action| **action == "A:go_back")
                .count(),
            1
        );
        let sent = |suffix: &str| trace.paths().iter().any(|path| path.ends_with(suffix));
        // The result and screen precede VIDEO_READ. A later loss cannot undo that upload.
        let withheld = lost && close != agent::VIDEO_READ;
        assert_eq!(sent("/flows/0/screenshot"), !withheld, "{trace:?}");
        assert_eq!(sent("/video/open"), close.is_empty() && refuse.is_empty());
        if withheld {
            assert_eq!(
                trace.payload("/flows/0")["screenshotMissed"],
                "connection-lost"
            );
            assert_eq!(report["flows"][0]["screenshot_missed"], "connection-lost");
            assert_eq!(trace.actions().last(), Some(&"A:stop_flow_video"));
        } else {
            assert!(trace.payload("/flows/0").get("screenshotMissed").is_none());
        }
    }
}

#[test]
fn lost_hold_during_result_withholds_the_staged_screenshot() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let (ran, trace) = Hub {
        close: "during-result",
        ..Hub::default()
    }
    .run(
        &world,
        &[
            "run.yml",
            "--session",
            &"A".repeat(43),
            "--share-screenshots",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 2, "{trace:?}");
    assert_eq!(ran.json()["release_unconfirmed"], true);
    assert_eq!(
        ran.json()["flows"][0]["screenshot_missed"],
        "connection-lost"
    );
    assert_eq!(trace.payload("/flows/0")["status"], "passed");
    assert_eq!(trace.payload("/finish")["status"], "aborted");
    assert!(trace.actions().contains(&"A:screenshot"));
    assert!(
        !trace
            .paths()
            .iter()
            .any(|path| path.ends_with("/screenshot")),
        "{trace:?}"
    );
}

#[test]
fn a_busy_screenshot_upload_retries_only_while_the_original_hold_is_live() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    for (close, uploads, code, status) in
        [("", 2, 0, "passed"), ("during-screenshot", 1, 2, "aborted")]
    {
        let (ran, trace) = Hub {
            refuse: "busy-screenshot",
            close,
            ..Hub::default()
        }
        .run(
            &world,
            &[
                "run.yml",
                "--session",
                &"A".repeat(43),
                "--share-screenshots",
            ],
            &[("TETHER_HUB_RUN_TOKEN", REPORT)],
        );
        let count = |suffix: &str| {
            trace
                .paths()
                .into_iter()
                .filter(|path| path.ends_with(suffix))
                .count()
        };
        assert_eq!(count("/flows/0/screenshot"), uploads, "{trace:?}");
        assert_eq!(count("/flows/0"), 1);
        assert_eq!(count("A:hold"), 1);
        assert_eq!(count("A:go_back"), 1);
        assert_eq!(count("A:screenshot"), 1);
        assert_eq!(ran.code, code, "{trace:?}");
        assert_eq!(trace.payload("/flows/0")["status"], "passed");
        assert_eq!(trace.payload("/finish")["status"], status);
        let report = ran.json();
        assert_eq!(report["release_unconfirmed"] == true, !close.is_empty());
        if close.is_empty() {
            assert_eq!(count("A:disconnect_device"), 1);
            assert!(report["flows"][0].get("screenshot_missed").is_none());
        } else {
            assert_eq!(count("hold ended"), 1);
            assert_eq!(report["flows"][0]["screenshot_missed"], "connection-lost");
        }
    }
}

#[test]
fn ended_hold_cancels_the_previous_flows_open_clip() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let (ran, trace) = Hub {
        refuse: "next-video",
        refusal: agent::DEVICE_STOPPED,
        ..Hub::default()
    }
    .run(
        &world,
        &[
            "run.yml",
            "run.yml",
            "--session",
            &"A".repeat(43),
            "--share-video",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 2, "{trace:?}");
    assert_eq!(ran.json()["release_unconfirmed"], true);
    assert_eq!(trace.payload("/flows/0")["status"], "passed");
    assert_eq!(trace.payload("/finish")["status"], "aborted");
    assert!(trace.actions().contains(&"A:read_flow_video"));
    assert!(
        !trace
            .paths()
            .iter()
            .any(|path| path.contains("/video/chunks/")),
        "{trace:?}"
    );
    assert_eq!(
        trace.payload("/flows/0/video/end"),
        &json!({"reason":"cancelled","lastSeq":-1})
    );
    assert!(
        !trace
            .paths()
            .iter()
            .any(|path| path.contains("/flows/1/video/"))
    );
}

#[test]
fn ended_video_holds_do_not_run_another_step_or_send_a_clip() {
    let world = allow();
    file(&world, "one.yml", "steps: [back]");
    file(&world, "two.yml", "steps: [back]");
    for (refuse, refusal, dispatched) in [
        (agent::VIDEO_START, agent::DEVICE_STOPPED, 0),
        ("go_back", agent::DEVICE_STOPPED, 1),
        (
            agent::VIDEO_READ,
            "An administrator ended this hold: private-input-never-echo",
            1,
        ),
    ] {
        let (ran, trace) = Hub {
            refuse,
            refusal,
            ..Hub::default()
        }
        .run(
            &world,
            &[
                "one.yml",
                "two.yml",
                "--session",
                &"A".repeat(43),
                "--share-video",
                "--retries",
                "2",
                "--junit",
                "stopped.xml",
                "--summary",
                "stopped.md",
                "--dashboard-origin",
                "https://dashboard.example.com",
            ],
            &[("TETHER_HUB_RUN_TOKEN", REPORT)],
        );
        assert_eq!(ran.code, 2, "{trace:?}");
        let report = ran.json();
        assert_eq!(report["release_unconfirmed"], true);
        assert_eq!(trace.payload("/finish")["status"], "aborted");
        let result = trace.payload("/flows/0");
        assert_eq!(result["steps"].as_array().unwrap().len(), dispatched);
        assert_eq!(
            report["flows"][0]["steps"].as_array().unwrap().len(),
            dispatched
        );
        let failed = match refuse {
            agent::VIDEO_START => {
                assert_eq!(result["failureKind"], "environment");
                assert_eq!(result["failureMessage"], "Device setup failed");
                let xml = std::fs::read_to_string(world.folder().join("stopped.xml")).unwrap();
                assert!(xml.contains("Fleet connection lost."));
                assert!(xml.contains("Fleet device release"));
                assert!(!xml.contains("step 1"));
                "case=1"
            }
            "go_back" => "case=1&step=1",
            _ => "case=2",
        };
        assert_eq!(
            report["first_failure_url"],
            format!("https://dashboard.example.com/?run={RUN}&{failed}#runs")
        );
        let actions = trace.actions();
        assert_eq!(
            actions
                .iter()
                .filter(|action| **action == "A:go_back")
                .count(),
            dispatched
        );
        assert_eq!(
            actions.last().copied(),
            Some(format!("A:{refuse}").as_str())
        );
        assert!(!trace.paths().iter().any(|path| path.contains("/video/")));
    }
}

#[test]
fn a_refused_flow_result_does_not_start_a_video_upload() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let (ran, trace) = Hub {
        refuse: "/api/v1/runs/00000000-0000-4000-8000-00000000a001/flows/0",
        ..Hub::default()
    }
    .run(
        &world,
        &[
            "run.yml",
            "--session",
            &"A".repeat(43),
            "--share-video",
            "--share-screenshots",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 0, "{trace:?}");
    assert_eq!(ran.json()["reporting"], "incomplete");
    assert_eq!(trace.payload("/flows/0")["videoPending"], true);
    assert!(!trace.actions().contains(&"A:read_flow_video"));
    assert!(
        !trace
            .paths()
            .iter()
            .any(|path| path.contains("/video/") || path.ends_with("/screenshot"))
    );
}

#[test]
fn lost_video_stop_keeps_the_other_slots_uploads() {
    let world = allow();
    file(&world, "first.yml", "steps: [back]");
    file(&world, "second.yml", "steps: [back]");
    let hub = Hub {
        devices: vec![row("A"), row("B")],
        close: agent::VIDEO_STOP,
        gate: Some(Barrier::new(2)),
        gate_tool: agent::VIDEO_STOP,
        ..Hub::default()
    };
    let (ran, trace) = hub.run(
        &world,
        &[
            "first.yml",
            "second.yml",
            "--parallel",
            "2",
            "--platform",
            "ios",
            "--share-screenshots",
            "--share-video",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 2, "{trace:?}");
    assert_eq!(trace.payload("/finish")["status"], "aborted");
    assert_eq!(
        trace
            .actions()
            .iter()
            .filter(|action| action.ends_with(":go_back"))
            .count(),
        2
    );
    for index in 0..2 {
        let base = format!("/flows/{index}");
        let result = trace.payload(&base);
        let healthy = result["deviceId"] == "B".repeat(43);
        assert_eq!(result["status"], "passed");
        assert_eq!(result["screenshotMissed"] == "connection-lost", !healthy);
        for part in ["screenshot", "video/open"] {
            let suffix = format!("{base}/{part}");
            assert_eq!(
                trace.paths().iter().any(|path| path.ends_with(&suffix)),
                healthy,
                "{trace:?}"
            );
        }
    }
}

#[test]
fn unchanged_paste_is_actionable_without_leaking_or_retrying_private_input() {
    check_unchanged_field(
        "The focused field did not change after Paste. Check the field before trying again.",
        "The focused field did not change after Paste. Check the field before trying again. private-input-never-echo",
    );
    check_unchanged_field(
        "The focused field did not change after typing. Check the field before trying again.",
        "The focused field did not change after typing. Check the field before trying again. private-input-never-echo",
    );
}

fn check_unchanged_field(warning: &'static str, unsafe_message: &'static str) {
    for refusal in [warning, unsafe_message] {
        let world = allow();
        file(
            &world,
            "type.yml",
            "steps: [{type: {secret: TEST_INPUT}}, back]",
        );
        let hub = Hub {
            refuse: "type_text",
            refusal,
            ..Hub::default()
        };
        let (ran, trace) = hub.run(
            &world,
            &["type.yml", "--secret", "TEST_INPUT", "--retries", "2"],
            &[("TETHER_HUB_RUN_TOKEN", REPORT), ("TEST_INPUT", PRIVATE)],
        );
        assert_eq!(ran.code, 2);
        let case = &ran.json()["flows"][0];
        assert_eq!(case["problem"]["kind"], "environment");
        assert_eq!(
            case["problem"]["message"] == format!("step 1 (type): {warning}"),
            refusal == warning
        );
        let upload = trace.payload("/flows/0");
        assert_eq!(upload["steps"][0]["message"] == warning, refusal == warning);
        assert!(!upload.to_string().contains(PRIVATE));
        assert_eq!(
            trace
                .actions()
                .iter()
                .filter(|item| **item == "A:type_text")
                .count(),
            1
        );
        assert!(!trace.actions().contains(&"A:go_back"));
        world
            .backend
            .fake_session("FAKE-IPHONE")
            .unwrap()
            .set_typing_failure(Some(refusal));
        let local = run(
            &world.socket,
            &[
                "flow",
                "run",
                "type.yml",
                "--secret",
                "TEST_INPUT",
                "--json",
            ],
            &[("TEST_INPUT", PRIVATE)],
        );
        assert_eq!(local.code, 2);
        assert_eq!(local.stdout.contains(warning), refusal == warning);
        assert!(!local.stdout.contains(PRIVATE) && !local.stderr.contains(PRIVATE));
    }
}

#[test]
fn product_failure_wins_over_later_device_and_reporting_errors() {
    let world = allow();
    file(&world, "missing.yml", "steps: [{visible: Missing}]");
    file(&world, "next.yml", "steps: [back]");
    let hub = Hub {
        refuse: "go_back",
        ..Hub::default()
    };
    let (ran, trace) = hub.run(
        &world,
        &[
            "missing.yml",
            "next.yml",
            "next.yml",
            "--retries",
            "2",
            "--timeout",
            "0.001",
            "--share-screenshots",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 1, "{} {} {trace:?}", ran.stderr, ran.stdout);
    assert_eq!(trace.payload("/finish")["failureKind"], "product");
    let cases = &ran.json()["flows"];
    assert_eq!(cases[0]["problem"]["kind"], "product");
    assert_eq!(
        trace.payload("/flows/0")["attempts"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(cases[1].get("attempts").is_none());
    let folder = world.folder().join(cases[0]["artifacts"].as_str().unwrap());
    assert_eq!(std::fs::read(folder.join("screen.png")).unwrap(), TINY_PNG);
    assert_eq!(cases[1]["problem"]["kind"], "environment");
    assert_eq!(cases[2]["steps"], json!([]));
    assert_eq!(
        trace
            .actions()
            .iter()
            .filter(|action| **action == "A:go_back")
            .count(),
        1
    );
    assert_eq!(
        trace
            .paths()
            .iter()
            .filter(|path| path.ends_with("/screenshot"))
            .count(),
        1
    );
    for refuse in [
        "/api/v1/runs",
        "/api/v1/runs/00000000-0000-4000-8000-00000000a001/flows/0",
        "/api/v1/runs/00000000-0000-4000-8000-00000000a001/finish",
    ] {
        let (ran, trace) = Hub {
            refuse,
            ..Hub::default()
        }
        .run(&world, &["next.yml"], &[("TETHER_HUB_RUN_TOKEN", REPORT)]);
        assert_eq!(ran.code, 0);
        assert!(ran.stderr.contains("hub reporting failed"));
        assert!(trace.actions().contains(&"A:go_back"));
        let expected = if refuse == "/api/v1/runs" {
            "token_not_allowed"
        } else {
            "incomplete"
        };
        assert_eq!(ran.json()["reporting"], expected, "{refuse}");
        assert!(
            ran.stderr
                .contains("The flows' own result is unchanged: passed."),
            "{}",
            ran.stderr
        );
    }
}

#[test]
fn a_refused_run_token_is_never_taken_for_a_recorded_run_and_leaves_the_result_alone() {
    let world = allow();
    file(&world, "next.yml", "steps: [back]");
    file(&world, "missing.yml", "steps: [{visible: Missing}]");
    for (flow, code, outcome) in [
        ("next.yml", 0, "passed"),
        ("missing.yml", 1, "product failure"),
    ] {
        let (ran, trace) = Hub {
            refuse: "/api/v1/runs",
            refuse_status: 401,
            ..Hub::default()
        }
        .run(
            &world,
            &[flow, "--timeout", "0.001", "--summary", "summary.md"],
            &[("TETHER_HUB_RUN_TOKEN", REPORT)],
        );
        assert_eq!(ran.code, code, "{} {trace:?}", ran.stderr);
        let report = ran.json();
        assert_eq!(report["reporting"], "token_refused");
        assert!(report.get("run_id").is_none());
        assert!(report.get("run_url").is_none());
        assert!(
            ran.stderr.contains(
                "The hub did not record this run: it did not accept TETHER_HUB_RUN_TOKEN"
            )
        );
        assert!(ran.stderr.contains("Build write token"));
        assert!(
            ran.stderr
                .contains(&format!("The flows' own result is unchanged: {outcome}.")),
            "{}",
            ran.stderr
        );
        let summary = std::fs::read_to_string(world.folder().join("summary.md")).unwrap();
        assert!(
            summary.contains("did not accept TETHER_HUB_RUN_TOKEN"),
            "{summary}"
        );
        for text in [&ran.stdout, &ran.stderr, &summary] {
            for secret in [PRIVATE, CONTROL, REPORT] {
                assert!(!text.contains(secret));
            }
        }
    }
}

#[test]
fn a_run_without_a_run_token_says_it_is_not_recorded_unless_asked_not_to_record() {
    let world = allow();
    file(&world, "next.yml", "steps: [back]");
    let note = "this run is not recorded on the hub because TETHER_HUB_RUN_TOKEN is not set";
    for (args, env, said) in [
        (vec!["next.yml"], vec![], true),
        (vec!["next.yml", "--no-record"], vec![], false),
        (
            vec!["next.yml"],
            vec![("TETHER_HUB_RUN_TOKEN", REPORT)],
            false,
        ),
    ] {
        let (ran, trace) = Hub::default().run(&world, &args, &env);
        assert_eq!(ran.code, 0, "{}", ran.stderr);
        assert_eq!(ran.stderr.contains(note), said, "{args:?}: {}", ran.stderr);
        assert!(!ran.stdout.contains("not recorded"), "{}", ran.stdout);
        assert!(trace.actions().contains(&"A:go_back"));
        if said {
            assert!(ran.stderr.contains("--no-record"), "{}", ran.stderr);
            assert!(!trace.paths().contains(&"/api/v1/runs"));
        }
    }
}

#[test]
fn secret_inputs_are_bounded_and_disable_all_capture_for_every_file() {
    let world = allow();
    file(
        &world,
        "private.yml",
        "name: Private Signin\nsteps: [{type: {secret: TEST_INPUT}}]",
    );
    file(&world, "missing.yml", "steps: [{visible: Missing}]");
    let args = [
        "private.yml",
        "missing.yml",
        "--secret",
        "TEST_INPUT",
        "--within",
        "0.001",
        "--share-live",
        "--share-video",
        "--share-selectors",
        "--share-screenshots",
        "--parallel",
        "1",
        "--platform",
        "ios",
    ];
    let (ran, trace) = Hub::default().run(
        &world,
        &args,
        &[
            ("TETHER_HUB_RUN_TOKEN", REPORT),
            ("TEST_INPUT", &"x".repeat(agent::MAX_REQUEST)),
        ],
    );
    assert_eq!(ran.code, 2);
    assert!(trace.0.is_empty());
    let (ran, trace) = Hub::default().run(
        &world,
        &args,
        &[("TETHER_HUB_RUN_TOKEN", REPORT), ("TEST_INPUT", PRIVATE)],
    );
    assert_eq!(ran.code, 1);
    assert_eq!(trace.payload(":type_text"), &json!({"text":PRIVATE}));
    assert_eq!(ran.json()["flows"][0]["device"], "Device 1");
    assert!(!trace.actions().contains(&"A:screenshot"));
    assert!(!trace.actions().contains(&"A:share_live"));
    assert!(!trace.actions().contains(&"A:start_flow_video"));
    assert!(!trace.paths().iter().any(|path| path.contains("/video/")));
    for (action, payload) in &trace.0 {
        if !action.starts_with("/api/v1/runs") {
            continue;
        }
        for secret in [
            "private.yml",
            "Private Signin",
            PRIVATE,
            "Test A",
            "deviceId",
            "suggestions",
            "screenshot",
        ] {
            assert!(!payload.to_string().contains(secret));
        }
    }
    let failure = world
        .folder()
        .join(ran.json()["flows"][1]["artifacts"].as_str().unwrap());
    assert!(!failure.join("screen.png").exists());
    assert!(
        !std::fs::read_to_string(failure.join("failure.json"))
            .unwrap()
            .contains(PRIVATE)
    );
}

#[test]
fn video_is_opt_in_and_preserves_report_priority_and_privacy() {
    let world = allow();
    file(&world, "run.yml", "steps: [{type: SyntheticOnly},back]");
    let id = "A".repeat(43);
    let env = [("TETHER_HUB_RUN_TOKEN", REPORT)];
    let mut args = vec!["run.yml", "--session", &id, "--share-live"];
    let (ran, trace) = Hub::default().run(&world, &args, &env);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert!(!trace.paths().iter().any(|path| path.contains("video")));
    args.push("--share-video");
    let (ran, trace) = Hub::default().run(&world, &args, &env);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let paths = trace.paths();
    let position = |suffix: &str| {
        paths
            .iter()
            .position(|path| path.ends_with(suffix))
            .unwrap()
    };
    assert!(position(":start_flow_video") < position(":type_text"));
    assert!(position(":go_back") < position(":stop_flow_video"));
    assert!(position(":stop_flow_video") < position("/flows/0"));
    assert_eq!(trace.payload("/flows/0")["videoPending"], true);
    assert!(ran.json()["flows"][0].get("video_pending").is_none());
    assert!(position("/flows/0") < position(":read_flow_video"));
    let meta = trace.payload("/flows/0/video/open");
    assert_eq!(meta["formatVersion"], 1);
    assert_eq!(meta["stepStartsMs"].as_array().unwrap().len(), 2);
    assert!(!meta.to_string().contains("SyntheticOnly"));
    assert_eq!(
        trace.payload("/video/end"),
        &json!({"reason":"done","lastSeq":0})
    );
    assert_eq!(trace.payload("/finish")["status"], "passed");
    args.push("--no-record");
    let (ran, trace) = Hub::default().run(&world, &args, &env);
    assert_eq!(ran.code, 2);
    assert!(trace.0.is_empty());
}

#[test]
fn queued_video_does_not_block_the_next_flow_or_final_report() {
    let world = allow();
    file(&world, "first.yml", "steps: [back]");
    file(&world, "second.yml", "steps: [back,back]");
    let hub = Hub {
        delay_video_until_finish: Some(Barrier::new(2)),
        ..Hub::default()
    };
    let (ran, trace) = hub.run(
        &world,
        &[
            "first.yml",
            "second.yml",
            "--session",
            &"A".repeat(43),
            "--share-video",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(trace.payload("/finish")["status"], "passed");
    for index in 0..2 {
        let path = format!("/flows/{index}/video");
        assert_eq!(
            trace.payload(&format!("{path}/open"))["stepStartsMs"]
                .as_array()
                .unwrap()
                .len(),
            index + 1
        );
        assert_eq!(trace.payload(&format!("{path}/end"))["reason"], "done");
    }
}

#[test]
fn filtered_secret_disables_video_even_for_selected_public_files() {
    let world = allow();
    file(
        &world,
        "secret.yml",
        "tags: [private]\nsteps: [{type: {secret: NEVER_REQUEST}}]",
    );
    file(&world, "public.yml", "steps: [back]");
    let (ran, trace) = Hub::default().run(
        &world,
        &[
            "secret.yml",
            "public.yml",
            "--session",
            &"A".repeat(43),
            "--exclude-tags",
            "private",
            "--share-video",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(ran.json()["flows"][0]["status"], "skipped");
    assert_eq!(ran.json()["flows"][1]["status"], "passed");
    assert!(!trace.paths().iter().any(|path| path.contains("video")));
    assert!(ran.stderr.contains("video sharing disabled"));
}

#[test]
fn unavailable_or_refused_video_warns_once_without_changing_results() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    file(&world, "failure.yml", "steps: [{visible: Missing}]");
    for refuse in [
        agent::VIDEO_START,
        agent::VIDEO_STOP,
        agent::VIDEO_READ,
        "/video/open",
        "/video/chunks/0",
        "storage-full",
        "/video/end",
        "no-keyframe",
    ] {
        let no_keyframe = refuse == "no-keyframe";
        let hub = Hub {
            refuse,
            no_keyframe,
            ..Hub::default()
        };
        let (ran, trace) = hub.run(
            &world,
            &[
                "run.yml",
                "failure.yml",
                "--session",
                &"A".repeat(43),
                "--share-video",
                "--within",
                "0.001",
            ],
            &[("TETHER_HUB_RUN_TOKEN", REPORT)],
        );
        assert_eq!(ran.code, 1, "{refuse}: {}", ran.stderr);
        assert_eq!(
            ran.stderr
                .matches("flow videos could not be shared")
                .count(),
            1,
            "{refuse}: {}",
            ran.stderr
        );
        assert_eq!(trace.payload("/flows/0")["status"], "passed");
        assert_eq!(trace.payload("/flows/1")["failureKind"], "product");
        assert_eq!(trace.payload("/finish")["exitCode"], 1);
        if refuse == "storage-full" {
            assert!(ran.stderr.contains("disk reserve"));
            assert!(!ran.stderr.contains(PRIVATE));
            assert!(
                !trace
                    .paths()
                    .iter()
                    .any(|path| path.ends_with("/video/end"))
            );
        }
        if refuse == "/video/chunks/0" {
            assert_eq!(
                trace.payload("/video/end"),
                &json!({"lastSeq":-1,"reason":"truncated"})
            );
        }
        if no_keyframe {
            assert_eq!(trace.payload("/video/open")["notRecorded"], "no-keyframe");
            assert_eq!(trace.payload("/video/end")["lastSeq"], -1);
            assert!(!trace.actions().contains(&"A:stop_flow_video"));
        }
    }
}

#[test]
fn withholding_during_the_result_acknowledgement_drops_the_other_devices_staged_image() {
    let world = allow();
    file(&world, "launch.yml", "steps: [launchApp]");
    file(&world, "other.yml", "steps: [back]");
    let hub = Hub {
        devices: vec![row("A"), row("B")],
        variables_from: Some(1),
        expose_during_result: true,
        ..Hub::default()
    };
    let (ran, trace) = hub.run(
        &world,
        &[
            "launch.yml",
            "other.yml",
            "--parallel",
            "2",
            "--build",
            "7",
            "--share-screenshots",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 2, "{}", ran.stderr);
    assert_eq!(trace.payload("/flows/1")["status"], "passed");
    assert!(trace.actions().iter().any(|p| p.ends_with(":screenshot")));
    assert!(!trace.paths().iter().any(|p| p.ends_with("/screenshot")));
    assert_eq!(trace.payload("/finish")["status"], "aborted");
    assert_eq!(trace.payload("/finish")["exitCode"], 2);
}

#[test]
fn cancellation_while_reporting_skips_staged_screenshots_and_their_retries() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    for (at, expected, refuse) in [
        ("/flows/0", 0, ""),
        ("/flows/0", 0, "busy-result"),
        ("/flows/0/screenshot", 1, ""),
    ] {
        let hub = Hub {
            refuse,
            interrupt: Some((at, libc::SIGINT, false)),
            ..Hub::default()
        };
        let (ran, trace) = hub.run(
            &world,
            &[
                "run.yml",
                "--session",
                &"A".repeat(43),
                "--share-screenshots",
            ],
            &[("TETHER_HUB_RUN_TOKEN", REPORT)],
        );
        assert_eq!(ran.code, 130, "{}", ran.stderr);
        assert_eq!(
            trace
                .paths()
                .iter()
                .filter(|path| path.ends_with("/flows/0"))
                .count(),
            1
        );
        assert_eq!(trace.payload("/flows/0")["status"], "passed");
        assert!(trace.actions().contains(&"A:screenshot"));
        assert!(trace.actions().contains(&"A:disconnect_device"));
        assert_eq!(trace.payload("/finish")["status"], "aborted");
        assert_eq!(trace.payload("/finish")["exitCode"], 130);
        assert_eq!(
            trace
                .paths()
                .iter()
                .filter(|p| p.ends_with("/screenshot"))
                .count(),
            expected,
            "{trace:?}"
        );
    }
}

#[test]
fn cancellation_while_reporting_closes_open_video_without_new_or_retried_chunks() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    for (at, expected) in [("/flows/0/video/open", 0), ("/flows/0/video/chunks/0", 1)] {
        let hub = Hub {
            interrupt: Some((at, libc::SIGTERM, false)),
            ..Hub::default()
        };
        let (ran, trace) = hub.run(
            &world,
            &[
                "run.yml",
                "run.yml",
                "--session",
                &"A".repeat(43),
                "--share-video",
            ],
            &[("TETHER_HUB_RUN_TOKEN", REPORT)],
        );
        assert_eq!(ran.code, 143, "{}", ran.stderr);
        assert_eq!(trace.payload("/flows/1")["status"], "passed");
        assert_eq!(trace.payload("/finish")["status"], "aborted");
        assert_eq!(trace.payload("/finish")["exitCode"], 143);
        assert!(trace.actions().contains(&"A:disconnect_device"));
        assert_eq!(
            trace
                .paths()
                .iter()
                .filter(|p| p.contains("/video/chunks/"))
                .count(),
            expected,
            "{trace:?}"
        );
        assert_eq!(
            trace.payload("/flows/0/video/end"),
            &json!({"reason":"cancelled","lastSeq":-1})
        );
        assert!(!trace.paths().iter().any(|p| p.contains("/flows/1/video/")));
    }
}

#[test]
fn cancelled_video_read_releases_device_and_leaves_no_upload() {
    let world = allow();
    file(&world, "run.yml", "steps: [back]");
    let hub = Hub {
        interrupt: Some((agent::VIDEO_READ, libc::SIGTERM, false)),
        ..Hub::default()
    };
    let (ran, trace) = hub.run(
        &world,
        &["run.yml", "--session", &"A".repeat(43), "--share-video"],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 143, "{}", ran.stderr);
    assert!(trace.actions().contains(&"A:closed"));
    assert_eq!(trace.payload("/finish")["status"], "aborted");
    assert!(!trace.paths().iter().any(|path| path.contains("/video/")));
}

#[test]
fn live_activity_has_only_metadata_and_ci_does_not_print_links() {
    let world = allow();
    file(
        &world,
        "run.yml",
        "app_id: com.example.Notes\nsteps: [clear_state,launch,{type: example}]",
    );
    let (ran, trace) = Hub::default().run(
        &world,
        &[
            "run.yml",
            "--session",
            &"A".repeat(43),
            "--share-live",
            "--ci-provider",
            "test-ci",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 0, "{} {}", ran.stdout, ran.stderr);
    assert!(!ran.stderr.contains(WATCH));
    assert_eq!(trace.payload("/device")["watchId"], WATCH);
    assert!(!ran.stderr.contains("http://"));
    assert!(trace.actions().contains(&"A:share_live"));
    let events = trace
        .0
        .iter()
        .filter(|(path, _)| path.ends_with("watch_activity"))
        .map(|(_, args)| args)
        .collect::<Vec<_>>();
    assert_eq!(events.len(), 6);
    assert_eq!(events[0]["action"], "clear_state");
    assert_eq!(
        events[5],
        &json!({"flow":1,"step":3,"status":"passed","action":"type","characters":7})
    );
    assert!(!json!(events).to_string().contains("example"));
}

#[test]
fn unconfirmed_final_release_is_a_run_error_without_replaying_or_rewriting_flows() {
    let world = allow();
    file(&world, "pass.yml", "steps: [back]");
    file(&world, "missing.yml", "steps: [{visible: Missing}]");
    for (name, close, refuse, code, kind) in [
        ("pass.yml", "disconnect_device", "", 2, "environment"),
        ("pass.yml", "", "disconnect_device", 2, "environment"),
        ("missing.yml", "disconnect_device", "", 1, "product"),
    ] {
        let hub = Hub {
            close,
            refuse,
            ..Hub::default()
        };
        let (ran, trace) = hub.run(
            &world,
            &[name, "--timeout", "0.001", "--junit", "release.xml"],
            &[("TETHER_HUB_RUN_TOKEN", REPORT)],
        );
        assert_eq!(ran.code, code, "{trace:?}");
        assert_eq!(ran.json()["release_unconfirmed"], true);
        let finish = trace.payload("/finish");
        assert_eq!(finish["failureKind"], kind);
        assert_eq!(finish["exitCode"], code);
        assert!(finish["errorMessage"].as_str().unwrap().contains("release"));
        let xml = std::fs::read_to_string(world.folder().join("release.xml")).unwrap();
        assert!(xml.contains("Fleet device release"));
        assert!(xml.contains("errors=\"1\""));
        if code == 2 {
            assert_eq!(ran.json()["flows"][0]["status"], "passed");
            assert_eq!(finish["status"], "aborted");
            assert_eq!(
                trace.actions(),
                ["A:hold", "A:check_flow", "A:go_back", "A:disconnect_device"]
            );
        }
    }
}

#[test]
fn a_swift_case_needs_the_reviewed_source_its_build_and_a_confirmed_release() {
    const SWIFT: &str = r#"import XCTest

final class HomeTests: XCTestCase {
    @MainActor
    func testHome() throws {
        let app = XCUIApplication(bundleIdentifier: "com.example.Notes")
        app.launch()
        app.buttons["open"].tap()
        XCTAssertTrue(app.staticTexts["home"].waitForExistence(timeout: 0.5))
    }
}
"#;
    const REPORT: &str = ".tether/import/HomeTests.report.json";
    const VERIFIED: &str = ".tether/verified/HomeTests.yaml";
    for (scenario, expected) in [
        ("pass", 0),
        ("unreviewed", 2),
        ("another-build", 2),
        ("changed-source", 2),
        ("release-lost", 2),
        ("check-failed", 1),
    ] {
        let world = allow();
        file(&world, "HomeTests.swift", SWIFT);
        let imported = world.tether(&[
            "flow",
            "import",
            "--from",
            "xcuitest",
            "HomeTests.swift",
            "--json",
        ]);
        assert_eq!(imported.code, 1, "{}", imported.stderr);
        assert_eq!(imported.json()["complete"], false);
        assert!(!world.folder().join(".tether/flows/HomeTests.yaml").exists());
        let before = std::fs::read_to_string(world.folder().join(REPORT)).unwrap();
        let review: Value = serde_json::from_str(&before).unwrap();
        assert_eq!(
            review["draft"]["steps"],
            json!([{"launch":{"bundle_id":"com.example.Notes"}}, {"tap":{"id":"open"}}, {"visible":{"id":"home","within":0.5}}])
        );
        let mut hub = Hub::default();
        hub.devices[0]["revision"] = json!("R".repeat(43));
        hub.devices[0]["capabilities"] = json!(["agents_only", "single_use"]);
        for id in ["open", "home"] {
            if id == "home" && scenario == "check-failed" {
                continue;
            }
            hub.elements.push(json!({"ref":format!("@{id}"),"identifier":id,"label":id,
                "role":if id == "home" { "Text" } else { "Button" },"enabled":true,"center":{"x":100,"y":200}}));
        }
        match scenario {
            "another-build" => hub.build["bundle_id"] = json!("com.example.Other"),
            "changed-source" => file(&world, "HomeTests.swift", &SWIFT.replace("open", "other")),
            "release-lost" => hub.close = "disconnect_device",
            _ => {}
        }
        let mut flags = vec![
            REPORT,
            "--promote-import",
            "HomeTests.swift",
            "--build",
            "7",
            "--capabilities",
            "single_use",
            "--parallel",
            "1",
            "--within",
            "0.1",
        ];
        if scenario != "unreviewed" {
            flags.extend(["--reviewed-import", review["checksum"].as_str().unwrap()]);
        }
        let (run, trace) = hub.run(&world, &flags, &[]);
        assert_eq!(
            run.code, expected,
            "{scenario}: {} {} {trace:?}",
            run.stdout, run.stderr
        );
        assert_eq!(world.folder().join(VERIFIED).exists(), expected == 0);
        if expected == 0 {
            assert_eq!(run.json()["promoted"], VERIFIED);
            assert!(trace.actions().contains(&"A:tap"));
            assert_eq!(trace.actions().last(), Some(&"A:disconnect_device"));
            let saved = std::fs::read_to_string(world.folder().join(VERIFIED)).unwrap();
            for present in ["com.example.Notes", "open", "home", "within: 0.5"] {
                assert!(saved.contains(present), "{saved}");
            }
        }
        if matches!(scenario, "unreviewed" | "another-build" | "changed-source") {
            assert!(trace.actions().is_empty(), "{scenario}: {trace:?}");
        }
    }
}

#[test]
fn a_swift_report_approves_only_the_selected_method_and_the_original_revision() {
    const SOURCE: &str = r#"import XCTest
final class Notes: XCTestCase {
    let app = XCUIApplication()
    func testOpen() {
        app.launch()
        XCTAssertTrue(app.buttons["open"].exists)
    }
    func testOther() {
        app.launch()
        XCTAssertTrue(app.buttons["other"].exists)
    }
    func testManual() {
        app.launch()
        login()
        XCTAssertTrue(app.buttons["open"].exists)
    }
}
"#;
    let world = allow();
    let review = || {
        let imported = world.tether(&[
            "flow",
            "import",
            "--from",
            "xcuitest",
            "Suite.swift",
            "--resume",
            "--json",
        ]);
        assert_eq!(imported.code, 1);
        imported.json()
    };
    let first = SOURCE.split_once("    func testOther(").unwrap().0;
    file(&world, "Suite.swift", &format!("{first}}}\n"));
    let single = review();
    let old = single["flows"][0]["report"].as_str().unwrap();
    assert_eq!(old, ".tether/import/Suite.report.json");
    file(&world, "Suite.swift", SOURCE);
    let entries = review();
    let path = |i: usize| entries["flows"][i]["report"].as_str().unwrap();
    let checksum = |path: &str| {
        let saved = std::fs::read_to_string(world.folder().join(path)).unwrap();
        let report: Value = serde_json::from_str(&saved).unwrap();
        report["checksum"].as_str().unwrap().to_owned()
    };
    let replay = |chosen: &str, reviewed: &str, expected| {
        let mut hub = Hub::default();
        hub.devices[0]["revision"] = json!("R".repeat(43));
        hub.devices[0]["capabilities"] = json!(["agents_only", "single_use"]);
        hub.elements.push(json!({"ref":"@e1","identifier":"open","role":"Button","enabled":true,"center":{"x":100,"y":200}}));
        let (run, trace) = hub.run(
            &world,
            &[
                chosen,
                "--promote-import",
                "Suite.swift",
                "--reviewed-import",
                &checksum(reviewed),
                "--build",
                "7",
                "--capabilities",
                "single_use",
                "--parallel",
                "1",
                "--within",
                "0.1",
            ],
            &[],
        );
        assert_eq!(
            run.code, expected,
            "{} {} {trace:?}",
            run.stdout, run.stderr
        );
        if expected != 0 {
            assert!(trace.actions().is_empty(), "{trace:?}");
        }
    };
    // The old one-method report still exists, but no longer describes this file.
    replay(old, old, 2);
    replay(path(0), path(1), 2);
    replay(path(2), path(2), 2);
    file(&world, "Suite.swift", &SOURCE.replace("other", "changed"));
    replay(path(0), path(0), 2);
    file(&world, "Suite.swift", SOURCE);
    replay(path(0), path(0), 0);
    let verified = world.folder().join(".tether/verified");
    let flow = std::fs::read_to_string(verified.join("Suite.Notes.testOpen.yaml")).unwrap();
    assert!(flow.contains("open") && !flow.contains("other"));
    assert_eq!(std::fs::read_dir(verified).unwrap().count(), 1);
}

#[test]
fn only_a_reviewed_proposal_can_be_replayed_and_promoted_for_its_build() {
    use std::os::unix::fs::PermissionsExt;
    const REVIEW: &str = ".tether/import/main.report.json";
    const VERIFIED: &str = ".tether/verified/main.yaml";
    for (format, source, check) in [
        (
            "appium",
            "main.py",
            "assert driver.find_element(AppiumBy.ID, 'home').is_displayed()",
        ),
        (
            "espresso",
            "main.kt",
            "onView(withId(R.id.home)).check(matches(isDisplayed()))",
        ),
        (
            "xcuitest",
            "main.swift",
            "XCTAssertTrue(app.staticTexts[\"home\"].exists)",
        ),
    ] {
        for (scenario, expected) in [
            ("pass", 0),
            ("changed-effect", 1),
            ("no-approval", 2),
            ("changed-source", 2),
            ("edited-proposal", 2),
            ("unconfirmed-release", 2),
            ("changed-during-replay", 2),
            ("again", 2),
            ("platform", 2),
        ] {
            if scenario == "platform" && format == "appium" {
                continue;
            }
            let world = allow();
            file(&world, source, check);
            let exe = world.folder().join("adapter");
            file(
                &world,
                "adapter",
                r#"#!/bin/sh
IFS= read -r line
case "$line" in *home*|*main.*) exit 4 ;; *'"canStage":true'*) ;; *) exit 5 ;; esac
echo '{"decisions":[{"item":1,"action":"stage"}]}'
"#,
            );
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
            let imported = world.tether(&[
                "flow",
                "import",
                "--from",
                format,
                source,
                "--repair-agent",
                exe.to_str().unwrap(),
                "--yes",
                "--resume",
            ]);
            assert_eq!(
                imported.code, 1,
                "{format}: {} {}",
                imported.stdout, imported.stderr
            );
            let report = world.folder().join(REVIEW);
            let before = std::fs::read_to_string(&report).unwrap();
            let data: Value = serde_json::from_str(&before).unwrap();
            let approved = data["checksum"].as_str().unwrap();
            let mut hub = Hub::default();
            if (format == "espresso") != (scenario == "platform") {
                hub.build["platform"] = json!("android");
                hub.devices[0]["kind"] = json!("emulator");
                hub.devices[0]["platform"] = json!("Android");
            }
            hub.devices[0]["revision"] = json!("R".repeat(43));
            hub.devices[0]["capabilities"] = json!(["agents_only", "single_use"]);
            if scenario != "changed-effect" {
                hub.elements.push(json!({"ref":"@e1","identifier":"home","label":"Welcome","role":"Text","enabled":true,"center":{"x":100,"y":200}}));
            }
            let target = world.folder().join(VERIFIED);
            match scenario {
                "changed-source" => file(&world, source, "assert false"),
                "edited-proposal" => file(&world, REVIEW, &before.replace("home", "other")),
                "changed-during-replay" => hub.edit_on_release = Some(report.clone()),
                "unconfirmed-release" => hub.close = "disconnect_device",
                "again" => {
                    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                    file(&world, VERIFIED, "keep previous");
                }
                _ => {}
            }
            let wrong = "0".repeat(64);
            let flags = [
                REVIEW,
                "--promote-import",
                source,
                "--reviewed-import",
                if scenario == "no-approval" {
                    &wrong
                } else {
                    approved
                },
                "--build",
                "7",
                "--capabilities",
                "single_use",
                "--parallel",
                "1",
                "--within",
                "0.05",
            ];
            let (ran, trace) = hub.run(&world, &flags, &[]);
            assert_eq!(
                ran.code, expected,
                "{format} {scenario}: {} {} {trace:?}",
                ran.stdout, ran.stderr
            );
            match scenario {
                "pass" => {
                    assert_eq!(ran.json()["promoted"], VERIFIED);
                    let yaml = std::fs::read_to_string(&target).unwrap();
                    assert!(
                        yaml.contains("com.example.Notes")
                            && yaml.contains("home")
                            && yaml.contains("visible")
                    );
                    assert_eq!(trace.actions().last(), Some(&"A:disconnect_device"));
                    assert_eq!(std::fs::read_to_string(report).unwrap(), before);
                }
                "again" => assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep previous"),
                _ => assert!(!target.exists()),
            }
            if scenario == "platform" {
                assert!(trace.actions().is_empty());
            }
            if matches!(
                scenario,
                "no-approval" | "changed-source" | "edited-proposal" | "again"
            ) {
                assert!(trace.0.is_empty(), "{scenario}: {trace:?}");
            }
        }
    }
}

#[test]
fn promotion_requires_an_unchanged_import_a_fresh_grant_and_confirmed_release() {
    const FLOW: &str = ".tether/flows/main.yaml";
    const VERIFIED: &str = ".tether/verified/main.yaml";
    let flags = [
        FLOW,
        "--promote-import",
        "main.yml",
        "--build",
        "7",
        "--capabilities",
        "single_use",
        "--parallel",
        "1",
        "--within",
        "0.05",
    ];
    for (scenario, result) in [
        ("passed", 0),
        ("recorded", 0),
        ("interrupt", 130),
        ("terminate", 143),
        ("release", 2),
        ("during", 2),
        ("changed", 2),
        ("edited", 2),
        ("missing", 1),
        ("shared", 2),
        ("empty", 2),
        ("exists", 2),
    ] {
        let world = allow();
        let assertion = match scenario {
            "missing" => "- extendedWaitUntil: {visible: Missing, timeout: 100}",
            "empty" => "",
            _ => "- assertVisible: Welcome",
        };
        file(
            &world,
            "main.yml",
            &format!("appId: com.example.Notes\n---\n- launchApp\n{assertion}\n"),
        );
        let imported = world.tether(&["flow", "import", "--from", "maestro", "main.yml"]);
        assert_eq!(imported.code, 0, "{} {}", imported.stdout, imported.stderr);
        let mut hub = Hub::default();
        hub.devices[0]["revision"] = json!("R".repeat(43));
        hub.devices[0]["capabilities"] = json!(["agents_only", "single_use"]);
        hub.elements.push(json!({"ref":"e1","label":"Welcome","role":"Text","enabled":true,"center":{"x":100,"y":200}}));
        let target = world.folder().join(VERIFIED);
        match scenario {
            "changed" => file(
                &world,
                "main.yml",
                "appId: com.example.Notes\n---\n- launchApp\n- assertVisible: Changed\n",
            ),
            "edited" => file(&world, FLOW, "steps: [back]"),
            "during" => hub.edit_on_release = Some(world.folder().join("main.yml")),
            "release" => hub.close = "disconnect_device",
            "interrupt" => hub.interrupt = Some(("/finish", libc::SIGINT, false)),
            "terminate" => hub.interrupt = Some(("/finish", libc::SIGTERM, false)),
            "exists" => {
                std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                file(&world, VERIFIED, "existing");
            }
            "shared" => hub.devices[0]["capabilities"] = json!(["agents_only"]),
            _ => {}
        }
        let record = matches!(scenario, "recorded" | "interrupt" | "terminate");
        let tokens = [("TETHER_HUB_RUN_TOKEN", REPORT)];
        let (ran, trace) = hub.run(&world, &flags, if record { &tokens } else { &[] });
        assert_eq!(
            ran.code, result,
            "{scenario} {} {} {trace:?}",
            ran.stdout, ran.stderr
        );
        if record {
            // The CLI has already sent a passing result when the signal arrives.
            // Do not send a second finish or repeat the action to change that record.
            assert_eq!(ran.json()["exit_code"], result);
            assert_eq!(ran.json()["flows"][0]["status"], "passed");
            assert_eq!(ran.json().get("promoted").is_some(), result == 0);
            assert_eq!(trace.payload("/finish")["status"], "passed");
            assert_eq!(trace.payload("/finish")["exitCode"], 0);
            for suffix in [":launch_app", ":disconnect_device", "/finish"] {
                assert_eq!(
                    trace
                        .paths()
                        .iter()
                        .filter(|path| path.ends_with(suffix))
                        .count(),
                    1,
                    "{trace:?}"
                );
            }
        }
        match scenario {
            "passed" | "recorded" => {
                assert_eq!(ran.json()["promoted"], VERIFIED);
                assert_eq!(
                    std::fs::read(&target).unwrap(),
                    std::fs::read(world.folder().join(FLOW)).unwrap()
                );
                assert_eq!(trace.actions().last(), Some(&"A:disconnect_device"));
            }
            "exists" => assert_eq!(std::fs::read_to_string(&target).unwrap(), "existing"),
            _ => assert!(!target.exists()),
        }
        if !record && !matches!(scenario, "passed" | "missing" | "release" | "during") {
            assert!(trace.actions().is_empty(), "{scenario}");
        }
    }
}

#[test]
fn switch_steps_do_not_retry_a_lost_press_or_turn_the_switch_back_on_a_second_run() {
    let world = allow();
    for (action, wanted) in [("turnOn", true), ("turnOff", false)] {
        let step = format!("{{{action}: {{id: sound}}}}");
        file(
            &world,
            "intent.yaml",
            &format!("steps: [{step}, {step}, {{visible: {{id: sound, checked: {wanted}}}}}]"),
        );
        for (close, live) in [("", false), ("tap", false), ("", true), ("tap", true)] {
            let hub = Hub {
                switch: Some(!wanted),
                close,
                ..Hub::default()
            };
            let mut args = vec!["intent.yaml", "--device", "Test A"];
            if live {
                args.extend(["--share-live", "--junit", "switch.xml"]);
            }
            let (ran, trace) = hub.run(&world, &args, &[]);
            assert_eq!(
                ran.code,
                if close.is_empty() { 0 } else { 2 },
                "{} {}",
                ran.stdout,
                ran.stderr
            );
            if live {
                let name = if wanted { "turn_on" } else { "turn_off" };
                let steps = &ran.json()["flows"][0]["steps"];
                assert_eq!(steps[0]["name"], name);
                let events: Vec<_> = trace
                    .0
                    .iter()
                    .filter(|(path, _)| path.ends_with(":watch_activity"))
                    .map(|(_, event)| event)
                    .collect();
                assert_eq!(
                    events[0],
                    &json!({"flow":1,"step":1,"action":name,"status":"running"})
                );
                let xml = std::fs::read_to_string(world.folder().join("switch.xml")).unwrap();
                if close.is_empty() {
                    assert_eq!(steps[0]["state_change"], "changed");
                    assert_eq!(steps[1]["state_change"], "already_satisfied");
                    assert_eq!(events.len(), 6);
                    assert_eq!(
                        events[3],
                        &json!({"flow":1,"step":2,"action":name,"status":"passed"})
                    );
                    assert_eq!(events[5]["action"], "visible");
                    assert!(!xml.contains("<error"));
                } else {
                    assert_eq!(steps[0]["state_change"], "uncertain");
                    assert_eq!(events.len(), 1);
                    assert!(xml.contains(&format!("step 1 ({name})")));
                }
                assert!(!json!(events).to_string().contains("sound"));
            }
            let count = |name: &str| {
                trace
                    .actions()
                    .iter()
                    .filter(|path| path.ends_with(name))
                    .count()
            };
            assert_eq!(count(":tap"), 1);
            assert_eq!(count(":hold"), 1);
            assert_eq!(
                count(":query_ui_tree"),
                if close.is_empty() { 8 } else { 2 }
            );
        }
    }
}

#[test]
fn a_checked_visibility_step_reads_the_held_device_without_pressing_the_switch() {
    let world = allow();
    file(
        &world,
        "state.yaml",
        "steps: [{assertVisible: {id: sound, checked: false}}]",
    );
    for checked in [Some(false), None] {
        let mut item = json!({"ref":"@e1","identifier":"sound","role":"Switch",
            "enabled":true,"center":{"x":50,"y":40}});
        if let Some(state) = checked {
            item["checked"] = json!(state);
        }
        let hub = Hub {
            elements: vec![item],
            ..Hub::default()
        };
        let (ran, trace) = hub.run(&world, &["state.yaml", "--device", "Test A"], &[]);
        assert_eq!(
            ran.code == 0,
            checked.is_some(),
            "{} {}",
            ran.stdout,
            ran.stderr
        );
        let mut expected = vec!["A:hold", "A:check_flow", "A:query_ui_tree"];
        if checked.is_some() {
            expected.push("A:query_ui_tree");
        }
        expected.push("A:disconnect_device");
        assert_eq!(trace.actions(), expected);
    }
}

#[test]
fn held_links_and_app_ends_are_checked_first_and_sent_as_device_requests() {
    let world = allow();
    file(
        &world,
        "links.yaml",
        "appId: com.example.Notes\nsteps:\n  - launchApp: {wait_seconds: 60}\n  - openUrl: 'notes://new'\n  - setOrientation: landscape\n  - terminate: com.example.Notes\n",
    );
    let (ran, trace) = Hub::default().run(&world, &["links.yaml", "--device", "Test A"], &[]);
    assert_eq!(ran.code, 0, "{} {}", ran.stdout, ran.stderr);
    assert_eq!(
        trace.actions(),
        [
            "A:hold",
            "A:check_flow",
            "A:launch_app",
            "A:open_url",
            "A:rotate",
            "A:terminate_app",
            "A:disconnect_device"
        ]
    );
    assert_eq!(trace.payload(":check_flow"), &json!({"appControl":true}));
    assert_eq!(
        trace.payload(":launch_app"),
        &json!({"bundle_id":"com.example.Notes","wait_seconds":60})
    );
    assert_eq!(trace.payload(":open_url"), &json!({"url":"notes://new"}));
    assert_eq!(
        trace.payload(":terminate_app"),
        &json!({"bundle_id":"com.example.Notes"})
    );
}

#[test]
fn an_older_hub_or_mac_is_named_before_any_step_and_a_file_address_before_any_hold() {
    let world = allow();
    file(
        &world,
        "links.yaml",
        "steps:\n  - openUrl: 'notes://new'\n  - back\n",
    );
    let sentence = tether_hub_link::protocol::APP_CONTROL_FLOW_REFUSED;
    for (refusal, wants) in [(sentence, sentence), (PRIVATE, "may be too old")] {
        let hub = Hub {
            refuse: "check_flow",
            refusal,
            ..Hub::default()
        };
        let (ran, trace) = hub.run(&world, &["links.yaml", "--device", "Test A"], &[]);
        assert_eq!(ran.code, 2, "{} {}", ran.stdout, ran.stderr);
        let text = format!("{}{}", ran.stdout, ran.stderr);
        assert!(text.contains(wants), "{text}");
        assert!(text.contains("open_url") || refusal == sentence, "{text}");
        assert!(!text.contains(PRIVATE), "the Mac's own text is never shown");
        assert_eq!(
            trace.actions(),
            ["A:hold", "A:check_flow", "A:disconnect_device"]
        );
    }
    for url in ["file:///etc/hosts", "FILE:/etc/hosts"] {
        file(
            &world,
            "file.yaml",
            &format!("steps:\n  - openUrl: '{url}'\n"),
        );
        let (ran, trace) = Hub::default().run(&world, &["file.yaml", "--device", "Test A"], &[]);
        assert_eq!(ran.code, 2);
        assert!(format!("{}{}", ran.stdout, ran.stderr).contains("file:"));
        assert!(trace.actions().is_empty(), "no device was held");
    }
}

#[test]
fn a_flow_takes_its_held_device_offline_and_brings_it_back_after_a_failure_too() {
    let world = allow();
    file(
        &world,
        "offline.yaml",
        "steps:\n  - network: offline\n  - back\n",
    );
    for fails in [false, true] {
        let hub = Hub {
            refuse: if fails { "go_back" } else { "" },
            ..Hub::default()
        };
        let (ran, trace) = hub.run(&world, &["offline.yaml", "--device", "Test A"], &[]);
        assert_eq!(ran.code == 0, !fails, "{} {}", ran.stdout, ran.stderr);
        assert_eq!(
            trace.actions(),
            [
                "A:hold",
                "A:check_flow",
                "A:flow_network",
                "A:flow_network",
                "A:go_back",
                "A:flow_network",
                "A:disconnect_device"
            ]
        );
        assert_eq!(trace.payload(":check_flow"), &json!({"network":true}));
        let asked: Vec<_> = (trace.0.iter())
            .filter(|(path, _)| path == "A:flow_network")
            .map(|(_, arguments)| arguments.clone())
            .collect();
        assert_eq!(
            asked,
            [json!({}), json!({"offline":true}), json!({"offline":false})]
        );
    }
}

/// A device that its Mac makes for a hold and deletes after it.
fn disposable(letter: &str) -> Value {
    let mut row = row(letter);
    row["revision"] = json!(letter.to_lowercase().repeat(43));
    row["capabilities"] = json!(["single_use"]);
    row
}

/// A hub with disposable devices, which has no other one when each was held.
fn disposables(letters: &[&str]) -> Hub {
    Hub {
        devices: letters.iter().map(|letter| disposable(letter)).collect(),
        booking_refusal: json!({"error":"The device is busy.","code":"device_busy","retryable":true}),
        ..Hub::default()
    }
}

#[test]
fn a_device_reset_gives_each_flow_a_new_device_before_the_last_one_goes() {
    let world = allow();
    for name in ["one.yml", "two.yml", "three.yml"] {
        file(&world, name, "steps: [back]");
    }
    let (ran, trace) = disposables(&["A", "B", "C"]).run(
        &world,
        &[
            "one.yml",
            "two.yml",
            "three.yml",
            "--device",
            "Test A",
            "--build",
            "7",
            "--reset",
            "device",
            "--no-record",
        ],
        &[],
    );
    assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
    let mut expected = Vec::new();
    for (letter, last) in [("A", None), ("B", Some("A")), ("C", Some("B"))] {
        for action in ["hold", "check_flow", "install_app", "check_flow"] {
            expected.push(format!("{letter}:{action}"));
        }
        // The build was proven on the new device, so the last one may go.
        expected.extend(last.map(|last| format!("{last}:disconnect_device")));
        expected.push(format!("{letter}:go_back"));
    }
    expected.push("C:disconnect_device".into());
    assert_eq!(trace.actions(), expected);
    assert_eq!(
        ran.stderr.matches("a new device for the next flow").count(),
        2
    );
    let bookings: Vec<_> = (trace.0.iter())
        .filter(|(path, _)| path.starts_with("/api/v1/bookings/"))
        .collect();
    assert_eq!(bookings.len(), 2, "{bookings:?}");
    for (_, asked) in bookings {
        assert_eq!(
            asked["match"],
            json!({"platform":"ios","kind":"simulator","osVersion":"18.5","capabilities":"single_use"})
        );
        assert_eq!(asked["waitSeconds"], 0);
    }
}

#[test]
fn runner_filters_refuse_to_reset_an_unversioned_pin_before_the_first_flow() {
    let world = allow();
    file(&world, "one.yml", "steps: [back]");
    let mut hub = disposables(&["A", "B"]);
    hub.devices[0]["revision"] = Value::Null;
    let (ran, trace) = hub.run(
        &world,
        &[
            "one.yml",
            "--device",
            "Test A",
            "--reset",
            "device",
            "--no-record",
        ],
        &[],
    );
    assert_ne!(ran.code, 0, "{trace:?}");
    assert!(trace.actions().is_empty(), "{trace:?}");
    assert!(
        !trace
            .paths()
            .iter()
            .any(|path| path.starts_with("/api/v1/bookings/"))
    );
}

#[test]
fn runner_filters_keep_the_requested_pool_across_device_resets() {
    let world = allow();
    for name in ["one.yml", "two.yml"] {
        file(&world, name, "steps: [back]");
    }
    // The first group in the listing is not the one the caller chose.
    for (other, available) in [("mobile", false), ("nightly", true)] {
        let mut hub = disposables(&["A", "B"]);
        hub.devices[0]["pools"] = json!(["mobile", "nightly"]);
        hub.devices[1]["pools"] = json!([other]);
        let (ran, trace) = hub.run(
            &world,
            &[
                "one.yml",
                "two.yml",
                "--device",
                "Test A",
                "--pool",
                "nightly",
                "--reset",
                "device",
                "--admission-timeout",
                "0",
                "--no-record",
            ],
            &[],
        );
        let bookings: Vec<_> = trace
            .0
            .iter()
            .filter(|(path, _)| path.starts_with("/api/v1/bookings/"))
            .collect();
        if available {
            assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
            assert_eq!(bookings.len(), 1, "{trace:?}");
            assert_eq!(bookings[0].1["match"]["pool"], "nightly");
            assert!(trace.actions().contains(&"B:go_back"));
        } else {
            assert_eq!(ran.code, 2, "{} {trace:?}", ran.stderr);
            assert!(bookings.is_empty(), "{trace:?}");
            assert!(ran.stderr.contains("No other disposable device"));
            assert!(!trace.actions().iter().any(|a| a.starts_with("B:")));
            assert_eq!(
                trace
                    .actions()
                    .into_iter()
                    .filter(|a| *a == "A:go_back")
                    .count(),
                1
            );
        }
    }
}

#[test]
fn runner_filters_reject_a_booking_for_a_different_pool_before_attach() {
    let world = allow();
    for name in ["one.yml", "two.yml"] {
        file(&world, name, "steps: [back]");
    }
    // This hub hands out the first free device (B), ignoring the request for C's group.
    let mut hub = disposables(&["A", "B", "C"]);
    for (row, pool) in hub.devices.iter_mut().zip(["nightly", "mobile", "nightly"]) {
        row["pools"] = json!([pool]);
    }
    let (ran, trace) = hub.run(
        &world,
        &[
            "one.yml",
            "two.yml",
            "--device",
            "Test A",
            "--pool",
            "nightly",
            "--reset",
            "device",
            "--admission-timeout",
            "0",
            "--no-record",
        ],
        &[],
    );
    assert_eq!(ran.code, 2, "{} {trace:?}", ran.stderr);
    assert_eq!(
        trace
            .0
            .iter()
            .filter(|(path, _)| path.ends_with("/cancel"))
            .count(),
        1
    );
    assert!(
        !trace
            .actions()
            .iter()
            .any(|a| a.starts_with("B:") || a.starts_with("C:"))
    );
    assert_eq!(
        trace
            .actions()
            .into_iter()
            .filter(|a| *a == "A:go_back")
            .count(),
        1
    );
    assert!(trace.actions().contains(&"A:disconnect_device"));
}

#[test]
fn runner_filters_stop_if_a_reserved_replacement_disappears() {
    let world = allow();
    for name in ["one.yml", "two.yml"] {
        file(&world, name, "steps: [back]");
    }
    let mut hub = disposables(&["A", "B", "C"]);
    hub.withdraw_reserved = true;
    let (ran, trace) = hub.run(
        &world,
        &[
            "one.yml",
            "two.yml",
            "--device",
            "Test A",
            "--reset",
            "device",
            "--admission-timeout",
            "6",
            "--no-record",
        ],
        &[],
    );
    assert_eq!(ran.code, 2, "{} {trace:?}", ran.stderr);
    let paths: Vec<_> = trace
        .paths()
        .into_iter()
        .filter(|path| path.starts_with("/api/v1/bookings/"))
        .collect();
    assert_eq!(paths.len(), 2, "{trace:?}");
    assert_eq!(paths[1], format!("{}/cancel", paths[0]));
    assert!(
        ran.stderr.contains("No replacement was attached"),
        "{} {trace:?}",
        ran.stderr
    );
    assert!(
        !trace
            .actions()
            .iter()
            .any(|a| a.starts_with("B:") || a.starts_with("C:"))
    );
    assert!(trace.actions().contains(&"A:disconnect_device"));
}

#[test]
fn runner_filters_use_the_listed_form_for_the_first_device_and_its_replacement() {
    let world = allow();
    for name in ["one.yml", "two.yml"] {
        file(&world, name, "steps: [back]");
    }
    let mut hub = disposables(&["A", "B"]);
    hub.devices[0]["traits"] = json!({"form":"tablet"});
    hub.devices[1]["declared"] = json!({"form":"tablet"});
    let (ran, trace) = hub.run(
        &world,
        &[
            "one.yml",
            "two.yml",
            "--device",
            "Test A",
            "--form",
            "tablet",
            "--reset",
            "device",
            "--admission-timeout",
            "0",
            "--no-record",
        ],
        &[],
    );
    assert_eq!(ran.code, 0, "{} {trace:?}", ran.stderr);
    assert!(trace.actions().contains(&"B:go_back"));
    let (_, asked) = trace
        .0
        .iter()
        .find(|(path, _)| path.starts_with("/api/v1/bookings/"))
        .unwrap();
    assert_eq!(asked["match"]["form"], "tablet");
}

#[test]
fn a_device_reset_stops_if_the_old_connection_ended_during_setup() {
    unconfirmed_reset("after-first-flow", "");
}

#[test]
fn a_device_reset_stops_if_the_previous_release_is_not_acknowledged() {
    unconfirmed_reset("disconnect_device", "");
    unconfirmed_reset("", "disconnect_device");
}

fn unconfirmed_reset(close: &'static str, refuse: &'static str) {
    let world = allow();
    for name in ["one.yml", "two.yml", "three.yml"] {
        file(&world, name, "steps: [back]");
    }
    let hub = Hub {
        close,
        refuse,
        ..disposables(&["A", "B", "C"])
    };
    let (ran, trace) = hub.run(
        &world,
        &[
            "one.yml",
            "two.yml",
            "three.yml",
            "--device",
            "Test A",
            "--reset",
            "device",
        ],
        &[("TETHER_HUB_RUN_TOKEN", REPORT)],
    );
    assert_eq!(ran.code, 2, "{} {trace:?}", ran.stderr);
    let report = ran.json();
    assert_eq!(report["release_unconfirmed"], true);
    assert_eq!(report["flows"][0]["status"], "passed");
    assert_eq!(trace.payload("/flows/0")["status"], "passed");
    for index in [1, 2] {
        assert_eq!(report["flows"][index]["problem"]["kind"], "environment");
        assert_eq!(report["flows"][index]["steps"], json!([]));
        assert_eq!(
            trace.payload(&format!("/flows/{index}"))["status"],
            "failed"
        );
    }
    let finish = trace.payload("/finish");
    assert_eq!(finish["status"], "aborted");
    assert_eq!(finish["exitCode"], 2);
    assert!(finish["errorMessage"].as_str().unwrap().contains("release"));

    // The replacement was prepared, but must be released without running any step.
    let mut expected = vec![
        "A:hold",
        "A:check_flow",
        "A:go_back",
        "B:hold",
        "B:check_flow",
    ];
    if close != "after-first-flow" {
        expected.push("A:disconnect_device");
    }
    expected.push("B:disconnect_device");
    assert_eq!(trace.actions(), expected);
}

#[test]
fn a_flow_without_a_new_device_runs_no_step_on_the_used_one() {
    let world = allow();
    for name in ["one.yml", "two.yml", "three.yml"] {
        file(&world, name, "steps: [back]");
    }
    let too_old = Hub {
        booking_refusal: Value::Null,
        ..disposables(&["A", "B"])
    };
    for (hub, said) in [
        (
            disposables(&["A"]),
            "No other disposable device like the held one is free",
        ),
        (too_old, "This hub does not know"),
    ] {
        let (ran, trace) = hub.run(
            &world,
            &[
                "one.yml",
                "two.yml",
                "three.yml",
                "--device",
                "Test A",
                "--reset",
                "device",
                "--admission-timeout",
                "0",
                "--no-record",
            ],
            &[],
        );
        assert_eq!(ran.code, 2, "{} {trace:?}", ran.stderr);
        assert_eq!(
            trace.actions(),
            ["A:hold", "A:check_flow", "A:go_back", "A:disconnect_device"]
        );
        assert!(ran.stderr.contains(said), "{}", ran.stderr);
        let report = ran.json();
        let status: Vec<_> = (report["flows"].as_array().unwrap().iter())
            .map(|flow| flow["status"].as_str().unwrap())
            .collect();
        assert_eq!(status, ["passed", "failed", "failed"]);
    }

    // A device that stays after its hold cannot be reset this way: nothing is held.
    let mut stays = Hub::default();
    stays.devices[0]["revision"] = json!("a".repeat(43));
    let (ran, trace) = stays.run(
        &world,
        &["one.yml", "--device", "Test A", "--reset", "device"],
        &[],
    );
    assert_ne!(ran.code, 0);
    assert!(
        ran.stdout.contains("needs disposable simulators"),
        "{}",
        ran.stdout
    );
    assert!(trace.actions().is_empty(), "{trace:?}");

    // The app reset is what a run does without the option.
    let (ran, trace) = Hub::default().run(
        &world,
        &["one.yml", "two.yml", "--reset", "app", "--no-record"],
        &[],
    );
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    assert_eq!(
        trace.actions(),
        [
            "A:hold",
            "A:check_flow",
            "A:go_back",
            "A:go_back",
            "A:disconnect_device"
        ]
    );
}

#[test]
fn a_device_that_cannot_go_offline_is_said_before_any_step() {
    let world = allow();
    file(
        &world,
        "offline.yaml",
        "steps:\n  - back\n  - network: offline\n",
    );
    let unavailable = agent::NETWORK_UNAVAILABLE;
    let too_old = agent::NETWORK_TOO_OLD;
    for (tool, refusal, wants) in [
        (agent::FLOW_NETWORK, unavailable, unavailable),
        ("check_flow", too_old, too_old),
        ("check_flow", PRIVATE, "This flow uses network."),
    ] {
        let hub = Hub {
            refuse: tool,
            refusal,
            ..Hub::default()
        };
        let (ran, trace) = hub.run(&world, &["offline.yaml", "--device", "Test A"], &[]);
        assert_eq!(ran.code, 2, "{} {}", ran.stdout, ran.stderr);
        let text = format!("{}{}", ran.stdout, ran.stderr);
        assert!(text.contains(wants), "{text}");
        assert!(!text.contains(PRIVATE), "the Mac's own text is never shown");
        let refused = format!("A:{tool}");
        let mut expected = vec!["A:hold", "A:check_flow"];
        expected.extend((tool != "check_flow").then_some(&*refused));
        expected.push("A:disconnect_device");
        assert_eq!(trace.actions(), expected);
    }
}

const DEFAULTS: &str = "com.example.Notes:\n  arguments: {demo: true}\n  environment: {QA_FIXTURE: empty}\n  environment_from: {APP_TOKEN: STAGING_TOKEN}\n";
const TOKEN: &str = "env-derived-token-value";

#[test]
fn launch_defaults_reach_an_ios_launch_and_their_values_never_show() {
    let world = allow();
    file(
        &world,
        "launch.yaml",
        "app_id: com.example.Notes\nsteps: [launch]",
    );
    file(&world, "launch-defaults.yaml", DEFAULTS);
    // The shell hands over every file of a glob, the defaults file too: it is not a flow.
    let (ran, trace) = Hub::default().run(
        &world,
        &[
            "launch.yaml",
            "launch-defaults.yaml",
            "--device",
            "Test A",
            "--no-record",
        ],
        &[("STAGING_TOKEN", TOKEN)],
    );
    assert_eq!(ran.code, 0, "{} {}", ran.stdout, ran.stderr);
    assert_eq!(
        trace.actions(),
        [
            "A:hold",
            "A:check_flow",
            "A:launch_app",
            "A:disconnect_device"
        ]
    );
    // The flow has no variables of its own, so it asks for no iOS simulator.
    assert_eq!(trace.payload(":check_flow"), &json!({}));
    assert_eq!(
        trace.payload(":launch_app"),
        &json!({
            "bundle_id":"com.example.Notes",
            "arguments":{"demo":true},
            "environment":{"QA_FIXTURE":"empty","APP_TOKEN":TOKEN},
            "terminate_running":true
        })
    );
    assert!(!ran.stdout.contains(TOKEN) && !ran.stderr.contains(TOKEN));
    for (path, payload) in &trace.0 {
        if !path.ends_with(":launch_app") {
            assert!(!payload.to_string().contains(TOKEN), "{path}");
        }
    }
}

#[test]
fn an_android_launch_gets_the_arguments_and_one_line_names_what_it_went_without() {
    let world = allow();
    file(
        &world,
        "launch.yaml",
        "app_id: com.example.Notes\nsteps: [launch]",
    );
    file(&world, "launch-defaults.yaml", DEFAULTS);
    let mut hub = Hub::default();
    hub.devices[0]["kind"] = json!("emulator");
    hub.devices[0]["platform"] = json!("Android");
    let (ran, trace) = hub.run(
        &world,
        &["launch.yaml", "--device", "Test A", "--no-record"],
        &[("STAGING_TOKEN", TOKEN)],
    );
    assert_eq!(ran.code, 0, "{} {}", ran.stdout, ran.stderr);
    assert_eq!(
        trace.payload(":launch_app"),
        &json!({"bundle_id":"com.example.Notes","arguments":{"demo":true}})
    );
    let lines: Vec<_> = ran
        .stderr
        .lines()
        .filter(|line| line.contains("com.example.Notes") && line.contains("iOS simulator only"))
        .collect();
    assert_eq!(lines.len(), 1, "{}", ran.stderr);
    assert!(lines[0].contains("QA_FIXTURE") && lines[0].contains("APP_TOKEN"));
    assert!(!ran.stdout.contains(TOKEN) && !ran.stderr.contains(TOKEN));
    for (_, payload) in &trace.0 {
        assert!(!payload.to_string().contains(TOKEN));
    }
}

#[test]
fn a_flow_the_tags_leave_out_needs_none_of_the_variables_and_does_not_make_the_run_private() {
    let world = allow();
    file(
        &world,
        "slow.yaml",
        "app_id: com.example.Notes\ntags: [slow]\nsteps: [launch]",
    );
    file(
        &world,
        "fast.yaml",
        "app_id: com.example.Other\nsteps: [back]",
    );
    file(&world, "launch-defaults.yaml", DEFAULTS);
    // STAGING_TOKEN is not set: the flow that needs it is not selected.
    let (ran, trace) = Hub::default().run(
        &world,
        &[
            "slow.yaml",
            "fast.yaml",
            "--exclude-tags",
            "slow",
            "--device",
            "Test A",
            "--no-record",
        ],
        &[],
    );
    assert_eq!(ran.code, 0, "{} {}", ran.stdout, ran.stderr);
    assert!(
        !trace.actions().contains(&"A:launch_app"),
        "{:?}",
        trace.actions()
    );
    // The flow that runs keeps its step details: the run is not private.
    assert!(ran.stdout.contains("\"back\""), "{}", ran.stdout);
    // Selected, it needs the variable.
    let (ran, trace) = Hub::default().run(
        &world,
        &["slow.yaml", "--device", "Test A", "--no-record"],
        &[],
    );
    assert_eq!(ran.code, 2);
    assert!(format!("{}{}", ran.stdout, ran.stderr).contains("STAGING_TOKEN"));
    assert!(trace.actions().is_empty());
}

#[test]
fn the_defaults_file_is_never_a_flow_and_check_reads_it_as_defaults() {
    let world = allow();
    file(&world, "a.yaml", "app_id: com.example.Notes\nsteps: [back]");
    file(&world, "launch-defaults.yaml", DEFAULTS);
    let (ran, _) = Hub::default().run(
        &world,
        &["launch-defaults.yaml", "--device", "Test A", "--no-record"],
        &[],
    );
    assert_eq!(ran.code, 2, "a run of the defaults file alone has no flow");
    assert!(format!("{}{}", ran.stdout, ran.stderr).contains("launch defaults"));

    for files in [
        &["launch-defaults.yaml"][..],
        &["a.yaml", "launch-defaults.yaml"][..],
    ] {
        let ran = world.tether(&[&["flow", "check"][..], files].concat());
        assert_eq!(ran.code, 0, "{}{}", ran.stdout, ran.stderr);
        assert!(
            ran.stderr
                .contains("launch-defaults.yaml is valid as launch defaults")
        );
    }
    file(
        &world,
        "launch-defaults.yaml",
        "com.example.Notes: {environment: hunter2}",
    );
    // Named among the inputs, or only lying beside a flow: a broken file is refused either way,
    // without repeating what it holds.
    for name in ["launch-defaults.yaml", "a.yaml"] {
        let ran = world.tether(&["flow", "check", name]);
        let said = format!("{}{}", ran.stdout, ran.stderr);
        assert_eq!(ran.code, 2, "{said}");
        assert!(said.contains("environment has the wrong shape"), "{said}");
        assert!(!said.contains("hunter2"), "{said}");
    }
}

#[test]
fn flow_schema_prints_json_and_takes_nothing_else() {
    let world = allow();
    let ran = world.tether(&["flow", "schema"]);
    assert_eq!(ran.code, 0, "{}", ran.stderr);
    let schema: serde_json::Value = serde_json::from_str(&ran.stdout).unwrap();
    assert_eq!(schema["type"], "object");
    for extra in [
        &["flow", "schema", "a.yaml"][..],
        &["flow", "schema", "--device", "Test A"][..],
    ] {
        let ran = world.tether(extra);
        assert_eq!(ran.code, 2, "{extra:?}");
        assert!(
            ran.stderr.contains("flow schema takes no files or options"),
            "{extra:?}"
        );
    }
}
